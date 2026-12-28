import { useEffect, useState } from "react";

import {
  TRANSFER_STATUS_LABELS,
  formatBytes,
  formatTime,
  peerIsCompatible,
  platformLabel,
  transferEta,
  transferPercent,
  transferStageLabel,
} from "../lib/format";
import { formatRecordMoment } from "../lib/historyGroups";
import { usePeerTransfer, useTransfers } from "../lib/transferStore";
import type { NeloaState } from "../lib/useNeloa";
import type { FileTransferProgress, PeerDevice, TransferRecord, TrustedDevice } from "../types";
import { AliasEditorSheet } from "../ui/AliasEditorSheet";
import { Icon } from "../ui/icons";
import { Badge, Button, DeviceAvatar, DiscoveryRefresh, IconButton, cx } from "../ui/kit";
import { LanSpeedButton, TRANSPORT_LABELS, TransportSelect } from "../ui/transport";

const detailSelectId = (peerId: string) => `transport-detail-${peerId}`;

function peerDisplayName(app: NeloaState, peer: PeerDevice) {
  return app.trustedDevicesById.get(peer.id)?.alias?.trim() || peer.name;
}

function recordTone(record: TransferRecord) {
  if (record.kind !== "file" || !record.status || record.status === "completed") return "ok" as const;
  return record.status === "failed" ? "danger" as const : "warn" as const;
}

/** Selects an unpaired device and pairs it, or points at the route picker first. */
function startPairingFlow(app: NeloaState, peerId: string) {
  app.setView("radar");
  app.setSelectedPeerId(peerId);
  if (app.transportPreferenceFor(peerId) === "ask") {
    requestAnimationFrame(() => document.getElementById(detailSelectId(peerId))?.focus());
    return;
  }
  void app.pairPeer(peerId);
}

function DeviceRow({ app, peer }: { app: NeloaState; peer: PeerDevice }) {
  const trusted = app.trustedIds.has(peer.id);
  const compatible = peerIsCompatible(peer);
  const selected = app.view === "radar" && peer.id === app.selectedPeerId;
  const displayName = peerDisplayName(app, peer);
  const transfer = usePeerTransfer(app.transferStore, peer.id);
  const subtitle = !compatible
    ? "版本不兼容"
    : transfer
      ? transfer.stage !== "transferring"
        ? transferStageLabel(transfer)
        : `${transfer.direction === "sent" ? "正在发送" : "正在接收"} ${transferPercent(transfer)}%`
      : trusted
        ? `${TRANSPORT_LABELS[app.transportPreferenceFor(peer.id)]} · 在线`
        : `${platformLabel(peer.platform)} · 未配对`;

  return (
    <li className={cx("drow", selected && "selected", !compatible && "incompatible")}>
      <button
        type="button"
        className="drow-main"
        aria-current={selected ? "page" : undefined}
        aria-label={`${displayName}，${platformLabel(peer.platform)}，${subtitle}`}
        onClick={() => {
          app.setView("radar");
          app.setSelectedPeerId(peer.id);
        }}
      >
        <DeviceAvatar
          platform={peer.platform}
          size={34}
          online
          trusted={trusted}
          incompatible={!compatible}
        />
        <span className="drow-copy">
          <strong className="truncate" title={displayName}>{displayName}</strong>
          <span className={cx("drow-sub truncate", !compatible && "warn")} title={subtitle}>
            {subtitle}
          </span>
          {compatible && transfer?.stage === "transferring" && (
            <progress className="peer-progress" aria-hidden="true" value={transferPercent(transfer)} max={100} />
          )}
        </span>
      </button>
      {!trusted && compatible && !selected && (
        <button
          type="button"
          className="drow-pair"
          disabled={app.busyAction === "pair"}
          onClick={() => startPairingFlow(app, peer.id)}
        >
          配对
        </button>
      )}
    </li>
  );
}

/** The sidebar's device section: discovery state and the grouped device rows. */
export function DeviceList({ app }: { app: NeloaState }) {
  const peers = app.discovery.peers;
  const onlineIds = new Set(peers.map((peer) => peer.id));
  const trustedPeers = peers.filter((peer) => app.trustedIds.has(peer.id));
  const newPeers = peers.filter((peer) => !app.trustedIds.has(peer.id));
  const offlineTrusted = app.security.trustedDevices.filter((device) => !onlineIds.has(device.id));
  const discoveryLive = app.discovery.active && !app.discovery.error;
  const discoveryTone = app.discovery.error ? "danger" : discoveryLive ? "ok" : "neutral";
  const discoveryLabel = app.discovery.error ? "发现异常" : discoveryLive ? "搜索中" : "启动中";

  const renderRow = (peer: PeerDevice) => <DeviceRow key={peer.id} app={app} peer={peer} />;

  const renderOfflineRow = (device: TrustedDevice) => {
    const selected = app.view === "radar" && device.id === app.selectedPeerId;
    const displayName = device.alias?.trim() || device.name;
    const subtitle = `离线 · ${formatTime(device.lastVerifiedMs)}`;

    return (
      <li key={device.id} className={cx("drow", "offline", selected && "selected")}>
        <button
          type="button"
          className="drow-main"
          aria-current={selected ? "page" : undefined}
          aria-label={`${displayName}，${platformLabel(device.platform)}，${subtitle}`}
          onClick={() => {
            app.setView("radar");
            app.setSelectedPeerId(device.id);
          }}
        >
          <DeviceAvatar platform={device.platform} size={34} trusted />
          <span className="drow-copy">
            <strong className="truncate" title={displayName}>{displayName}</strong>
            <span className="drow-sub truncate" title={subtitle}>{subtitle}</span>
          </span>
        </button>
      </li>
    );
  };

  return (
    <section className="sidebar-devices" aria-labelledby="devices-title">
      <header className="sidebar-devices-head">
        <h2 id="devices-title">
          {app.view === "radar" ? "设备" : (
            <button className="row-action" title="返回设备页" onClick={() => app.setView("radar")}>
              设备
            </button>
          )}
        </h2>
        <span
          className={cx("discovery-state", `tone-${discoveryTone}`, discoveryLive && "live")}
          aria-hidden="true"
        >
          <span className="discovery-state-dot" />
          {discoveryLabel}
        </span>
        <DiscoveryRefresh className="sidebar-refresh" refresh={app.refreshDiscovery} />
      </header>

      <div className="sidebar-scroll">
        {peers.length === 0 && offlineTrusted.length === 0 ? (
          <p className="sidebar-empty">
            {app.discovery.error
              ? "设备发现暂不可用"
              : "还没有发现其他设备。请在另一台设备上打开 Neloa。"}
            {app.view !== "radar" && (
              <button className="row-action" onClick={() => app.setView("radar")}>返回设备页</button>
            )}
          </p>
        ) : (
          <>
            {trustedPeers.length > 0 && (
              <>
                <h3 className="sidebar-group">已配对 {trustedPeers.length}</h3>
                <ul className="sidebar-rows">{trustedPeers.map(renderRow)}</ul>
              </>
            )}
            {newPeers.length > 0 && (
              <>
                <h3 className="sidebar-group">附近的新设备 {newPeers.length}</h3>
                <ul className="sidebar-rows">{newPeers.map(renderRow)}</ul>
              </>
            )}
            {offlineTrusted.length > 0 && (
              <>
                <h3 className="sidebar-group">离线 {offlineTrusted.length}</h3>
                <ul className="sidebar-rows">{offlineTrusted.map(renderOfflineRow)}</ul>
              </>
            )}
          </>
        )}
      </div>
    </section>
  );
}

/**
 * The desktop device page: everything about the device chosen in the sidebar
 * — its route, the drop target, the send queue, its live transfers and its
 * recent history — so choosing a device and sending to it happen in one place.
 * Phones keep the single-column RadarView.
 */
export function DevicePane({ app }: { app: NeloaState }) {
  const { setSelectedPeerId } = app;
  const [aliasDevice, setAliasDevice] = useState<TrustedDevice | null>(null);

  useEffect(() => {
    const deselect = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || document.querySelector('[aria-modal="true"]')) return;
      const target = event.target;
      if (target instanceof Element && target.closest("input, textarea, select")) return;
      setSelectedPeerId(null);
    };
    window.addEventListener("keydown", deselect);
    return () => window.removeEventListener("keydown", deselect);
  }, [setSelectedPeerId]);

  return (
    <section className="split-detail" aria-label="设备详情">
      {app.selectedPeer ? (
        <PeerDetail
          key={app.selectedPeer.id}
          app={app}
          peer={app.selectedPeer}
          onPair={() => startPairingFlow(app, app.selectedPeer!.id)}
          onEditAlias={setAliasDevice}
        />
      ) : app.selectedTrustedDevice ? (
        <OfflinePeerDetail
          key={app.selectedTrustedDevice.id}
          app={app}
          device={app.selectedTrustedDevice}
          onEditAlias={setAliasDevice}
        />
      ) : (
        <NoSelection app={app} />
      )}

      {aliasDevice && !app.pairing && app.fileOffers.length === 0 && (
        <AliasEditorSheet
          app={app}
          device={aliasDevice}
          onClose={() => setAliasDevice(null)}
        />
      )}
    </section>
  );
}

function RevokeAction({
  device,
  onRevoke,
}: {
  device: TrustedDevice;
  onRevoke: () => void;
}) {
  const [armed, setArmed] = useState(false);

  useEffect(() => {
    if (!armed) return;
    const timer = window.setTimeout(() => setArmed(false), 3000);
    return () => window.clearTimeout(timer);
  }, [armed]);

  if (armed) {
    return (
      <Button
        variant="danger"
        size="sm"
        onClick={() => {
          setArmed(false);
          onRevoke();
        }}
      >
        <Icon name="trash" size={14} />
        确认移除
      </Button>
    );
  }

  return (
    <IconButton
      icon="trash"
      className="detail-revoke"
      label={`移除 ${device.alias?.trim() || device.name} 的信任`}
      onClick={() => setArmed(true)}
    />
  );
}

function PeerDetail({
  app,
  peer,
  onPair,
  onEditAlias,
}: {
  app: NeloaState;
  peer: PeerDevice;
  onPair: () => void;
  onEditAlias: (device: TrustedDevice) => void;
}) {
  const trustedDevice = app.trustedDevicesById.get(peer.id) ?? null;
  const trusted = Boolean(trustedDevice);
  const compatible = peerIsCompatible(peer);
  const displayName = peerDisplayName(app, peer);
  const preference = app.transportPreferenceFor(peer.id);
  const records = app.history
    .filter((record) => (record.peerId ? record.peerId === peer.id : record.peer === peer.name))
    .slice(0, 4);
  const pairBusy = app.busyAction === "pair";

  return (
    <>
      <header className="detail-head">
        <DeviceAvatar
          platform={peer.platform}
          size={52}
          online
          trusted={trusted}
          incompatible={!compatible}
        />
        <div className="detail-title">
          <h2 className="truncate" title={displayName}>{displayName}</h2>
          <p>
            {displayName !== peer.name && <>{peer.name} · </>}
            {platformLabel(peer.platform)} · {!compatible ? "版本不兼容" : trusted ? "已配对" : "未配对"}
            {trusted && compatible && (
              <>
                {" · 端到端加密 "}
                <Icon name="lock" size={13} />
              </>
            )}
          </p>
        </div>
        <div className="detail-actions">
          {trusted && compatible && <LanSpeedButton app={app} peer={peer} />}
          {trusted && compatible && (
            <TransportSelect
              app={app}
              peer={peer}
              displayName={displayName}
              id={detailSelectId(peer.id)}
            />
          )}
          {trustedDevice && (
            <>
              <IconButton
                icon="pencil"
                label={`修改 ${displayName} 的备注`}
                onClick={() => onEditAlias(trustedDevice)}
              />
              <RevokeAction
                device={trustedDevice}
                onRevoke={() => void app.revoke(trustedDevice)}
              />
            </>
          )}
          <IconButton icon="close" label="取消选择这台设备" onClick={() => app.setSelectedPeerId(null)} />
        </div>
      </header>

      {!compatible ? (
        <div className="detail-note tone-warn" role="status">
          <Icon name="alert" size={18} />
          <div>
            <strong>版本不兼容</strong>
            <p>{displayName} 的 Neloa 版本（{peer.version}）与本机不兼容，请更新对方后再连接。</p>
          </div>
        </div>
      ) : !trusted ? (
        <div className="card pair-card">
          <div className="pair-card-body">
            <span className="pair-card-icon" aria-hidden="true"><Icon name="shield" size={20} /></span>
            <div>
              <strong>先与这台设备配对</strong>
              <p>选择连接方式后开始配对。两台设备会显示同一组六位数字，核对一致后才会建立信任，之后就可以直接发送文件。</p>
            </div>
          </div>
          <div className="pair-card-actions">
            <TransportSelect
              app={app}
              peer={peer}
              displayName={displayName}
              id={detailSelectId(peer.id)}
            />
            <Button variant="primary" disabled={preference === "ask" || pairBusy} onClick={onPair}>
              {pairBusy ? <><Icon className="spin" name="scan" size={14} />配对中…</> : "开始配对"}
            </Button>
          </div>
          {preference === "ask" && <p className="pair-card-hint">请先选择连接方式</p>}
        </div>
      ) : (
        <DropTarget app={app} routeMissing={preference === "ask"} />
      )}

      {app.selectedFiles.length > 0 && (
        <SendQueue
          app={app}
          footnote={!trusted || !compatible
            ? "配对完成后才能发送"
            : preference === "ask"
              ? "请先选择连接方式"
              : `将通过${TRANSPORT_LABELS[preference]}发送，端到端加密`}
          canSend={trusted && compatible}
        />
      )}

      <PeerTransfers app={app} peerId={peer.id} />

      {trusted && (
        <RecentRecords app={app} records={records} canRetry />
      )}
    </>
  );
}

function OfflinePeerDetail({
  app,
  device,
  onEditAlias,
}: {
  app: NeloaState;
  device: TrustedDevice;
  onEditAlias: (device: TrustedDevice) => void;
}) {
  const displayName = device.alias?.trim() || device.name;
  const records = app.history
    .filter((record) => (record.peerId ? record.peerId === device.id : record.peer === device.name))
    .slice(0, 4);

  return (
    <>
      <header className="detail-head">
        <DeviceAvatar platform={device.platform} size={52} trusted />
        <div className="detail-title">
          <h2 className="truncate" title={displayName}>{displayName}</h2>
          <p>
            {displayName !== device.name && <>{device.name} · </>}
            {platformLabel(device.platform)} · 离线 · 最近连接 {formatTime(device.lastVerifiedMs)}
          </p>
        </div>
        <div className="detail-actions">
          <IconButton
            icon="pencil"
            label={`修改 ${displayName} 的备注`}
            onClick={() => onEditAlias(device)}
          />
          <RevokeAction
            device={device}
            onRevoke={() => {
              void app.revoke(device);
              app.setSelectedPeerId(null);
            }}
          />
          <IconButton icon="close" label="取消选择这台设备" onClick={() => app.setSelectedPeerId(null)} />
        </div>
      </header>

      <div className="detail-note tone-neutral" role="status">
        <Icon name="info" size={18} />
        <div>
          <strong>设备当前离线</strong>
          <p>请在 {displayName} 上打开 Neloa；若不在同一局域网，请确认两端都已连接同一个自建中继。</p>
        </div>
      </div>

      {app.selectedFiles.length > 0 && (
        <SendQueue app={app} footnote="设备上线后即可发送，或先选择左侧其他在线设备" canSend={false} />
      )}

      <RecentRecords app={app} records={records} canRetry={false} />
    </>
  );
}

function RecentRecords({
  app,
  records,
  canRetry,
}: {
  app: NeloaState;
  records: TransferRecord[];
  canRetry: boolean;
}) {
  return (
    <>
      <div className="detail-label-row">
        <h3 className="detail-label">与这台设备的最近记录</h3>
        {app.history.length > 0 && (
          <button type="button" className="row-action" onClick={() => app.setView("history")}>
            全部记录<Icon name="chevron" size={14} />
          </button>
        )}
      </div>
      {records.length === 0 ? (
        <p className="detail-empty">还没有和这台设备的传输记录。</p>
      ) : (
        <ul className="record-list">
          {records.map((record) => {
            const detailLine = `${formatRecordMoment(record.atMs)} · ${record.detail}`;
            const retryable = canRetry
              && record.kind === "file"
              && record.status
              && record.status !== "completed"
              && record.direction === "sent"
              && Boolean(record.path);
            const revealable = app.shell === "desktop"
              && record.kind === "file"
              && record.status === "completed"
              && record.direction === "received"
              && Boolean(record.path);

            return (
              <li className="record" key={record.id}>
                <span className={cx("record-direction", record.direction, record.status)}>
                  <Icon name={record.direction === "sent" ? "sent" : "received"} />
                </span>
                <div className="record-body">
                  <strong className="truncate" title={record.name}>{record.name}</strong>
                  <span className="truncate" title={detailLine}>{detailLine}</span>
                </div>
                <div className="record-actions">
                  {retryable && (
                    <Button size="sm" onClick={() => app.retryTransfer(record)}>
                      重试
                    </Button>
                  )}
                  {revealable && (
                    <Button
                      size="sm"
                      aria-label={`在文件管理器中显示 ${record.name}`}
                      onClick={() => void app.revealHistoryItem(record)}
                    >
                      <Icon name="folder" size={14} />
                      显示
                    </Button>
                  )}
                  <Badge tone={recordTone(record)}>
                    {record.kind === "file" && record.status ? TRANSFER_STATUS_LABELS[record.status] : "已加密"}
                  </Badge>
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </>
  );
}

function DropTarget({ app, routeMissing }: { app: NeloaState; routeMissing: boolean }) {
  const busy = app.busyAction === "file";
  return (
    <div className="drop-target-row">
      <button
        type="button"
        className={cx("drop-target", app.fileDrop.active && "active")}
        disabled={busy}
        onClick={() => void app.pickFiles()}
      >
        <span className="drop-target-icon" aria-hidden="true"><Icon name="upload" size={20} /></span>
        <span className="drop-target-copy">
          <strong>拖入文件或文件夹，或点击选择文件</strong>
          <span>{routeMissing ? "发送前请先在右上角选择连接方式" : "文件会先进入待发送列表，确认后再发送"}</span>
        </span>
        <span className="btn btn-secondary btn-sm drop-target-cta" aria-hidden="true">
          <Icon name="plus" size={14} />
          选择文件
        </span>
      </button>
      <Button size="sm" disabled={busy} onClick={() => void app.pickFiles(true)}>
        <Icon name="folder" size={14} />
        选择文件夹
      </Button>
    </div>
  );
}

function SendQueue({
  app,
  footnote,
  canSend,
}: {
  app: NeloaState;
  footnote: string;
  canSend: boolean;
}) {
  const total = app.selectedFiles.reduce((sum, file) => sum + file.size, 0);
  const busy = app.busyAction === "file";

  return (
    <section className="send-queue" aria-label="待发送文件">
      {app.selectedFiles.some(file => file.folder) && (
        <p className="detail-empty">文件夹将打包为 ZIP，包含隐藏文件。所示为打包前大小，接收方需自行解压。</p>
      )}
      <ul>
        {app.selectedFiles.map((file) => (
          <li key={file.path}>
            <Icon name="file" size={16} />
            <span className="truncate" title={file.name}>{file.name}</span>
            <small>{formatBytes(file.size)}</small>
            <IconButton
              icon="close"
              label={`移除 ${file.name}`}
              disabled={busy}
              onClick={() => app.removeSelectedFile(file.path)}
            />
          </li>
        ))}
      </ul>
      <footer>
        <span>
          <Icon name="lock" size={13} />
          共 {app.selectedFiles.length} 个文件，{formatBytes(total)}；{footnote}
        </span>
        {!canSend && (
          <Button variant="ghost" size="sm" disabled={busy} onClick={() => void app.pickFiles()}>
            <Icon name="plus" size={14} />
            添加
          </Button>
        )}
        <Button variant="ghost" size="sm" disabled={busy} onClick={app.clearSelectedFiles}>
          清空
        </Button>
        {canSend && (
          <Button variant="primary" disabled={app.primaryAction.disabled} onClick={app.runPrimaryAction}>
            {app.primaryAction.label}
          </Button>
        )}
      </footer>
      <span className="sr-only" role="status" aria-live="polite" aria-atomic="true">
        待发送列表共 {app.selectedFiles.length} 个文件
      </span>
    </section>
  );
}

function PeerTransfers({ app, peerId }: { app: NeloaState; peerId: string }) {
  const transfers = useTransfers(app.transferStore).filter(item => item.peerId === peerId);
  if (!transfers.length) return null;
  return (
    <>
      <h3 className="detail-label">进行中</h3>
      <TransferList app={app} transfers={transfers} />
    </>
  );
}

function TransferList({ app, transfers }: { app: NeloaState; transfers: FileTransferProgress[] }) {
  return (
    <ul className="detail-transfers">
      {transfers.map((transfer) => {
        const percent = transferPercent(transfer);
        const stage = transferStageLabel(transfer);
        const indeterminate = transfer.stage !== "transferring" && transfer.stage !== "paused";
        const eta = transferEta(transfer);
        const detail = `${stage} · ${percent}%${eta ? ` · ${eta}` : ""} · ${formatBytes(transfer.transferred)} / ${formatBytes(transfer.size)}${
          transfer.bytesPerSecond > 0 ? ` · ${formatBytes(transfer.bytesPerSecond)}/s` : ""
        }`;
        return (
          <li key={transfer.transferId}>
            <div className="detail-transfer-head">
              <span className={cx("transfer-direction", transfer.direction)}>
                <Icon name={transfer.direction === "sent" ? "sent" : "received"} size={15} />
              </span>
              <div className="row-body">
                <strong className="truncate" title={transfer.name}>{transfer.name}</strong>
                <span className="truncate" title={detail}>{detail}</span>
              </div>
              {transfer.canPause && (
                <IconButton
                  icon={transfer.stage === "paused" ? "play" : "pause"}
                  label={`${transfer.stage === "paused" ? "继续" : "暂停"}传输 ${transfer.name}`}
                  onClick={() => void app.pauseTransfer(transfer.transferId, transfer.stage !== "paused")}
                />
              )}
              <IconButton
                icon="close"
                label={`取消传输 ${transfer.name}`}
                onClick={() => void app.cancelTransfer(transfer.transferId)}
              />
            </div>
            <div
              className={cx("progress-track", indeterminate && "indeterminate")}
              role="progressbar"
              aria-label={`${transfer.name} ${stage}`}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={indeterminate ? undefined : percent}
            >
              <span style={indeterminate ? undefined : { transform: `scaleX(${percent / 100})` }} />
            </div>
          </li>
        );
      })}
    </ul>
  );
}

function NoSelection({ app }: { app: NeloaState }) {
  const peers = app.discovery.peers;
  const hasTrusted = peers.some((peer) => app.trustedIds.has(peer.id));
  const hasFiles = app.selectedFiles.length > 0;
  const live = app.discovery.active && !app.discovery.error;

  return (
    <>
      <div className="detail-empty-state">
        <span className={cx("device-empty-icon", live && "live")} aria-hidden="true">
          <Icon name={app.discovery.error ? "alert" : "radio"} size={22} />
        </span>
        <strong>
          {app.discovery.error
            ? "无法发现设备"
            : peers.length === 0
              ? "正在查找设备"
              : "选择左侧的一台设备"}
        </strong>
        <p>
          {app.discovery.error
            ?? (peers.length === 0
              ? "请在另一台设备上打开 Neloa；跨网络时请确认中继已连接。"
              : hasTrusted
                ? "已配对的设备可以直接发送；新设备需要先选择连接方式，再核对六位数字完成配对。"
                : "新设备需要先选择连接方式，再核对六位数字完成配对。")}
        </p>
        <ol className="dock-steps" aria-label="发送步骤">
          <li className="current">
            <span className="dock-step-index" aria-hidden="true">1</span>
            选择设备
          </li>
          <li className={cx(hasFiles && "done")}>
            <span className="dock-step-index" aria-hidden="true">
              {hasFiles ? <Icon name="check" size={11} /> : "2"}
            </span>
            添加文件
          </li>
          <li>
            <span className="dock-step-index" aria-hidden="true">3</span>
            加密发送
          </li>
        </ol>
        {!hasFiles && (
          <Button size="sm" onClick={() => void app.pickFiles()}>
            <Icon name="plus" size={14} />
            先选择文件
          </Button>
        )}
      </div>
      {hasFiles && (
        <SendQueue app={app} footnote="选择左侧的设备后发送" canSend={false} />
      )}
    </>
  );
}
