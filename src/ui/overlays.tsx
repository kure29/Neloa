import { useEffect, useState } from "react";

import { formatBytes, transferPercent, transferStageLabel } from "../lib/format";
import type { NeloaState, ToastTone } from "../lib/useNeloa";
import { Icon, deviceIcon } from "./icons";
import { Button, IconButton, Sheet, cx, useShell } from "./kit";

/**
 * Six-digit short-authentication-string confirmation. Both sides must read the
 * same number aloud, so the code is the largest thing on the surface and the
 * decline button is a peer of the accept button rather than a quiet link.
 */
export function PairingSheet({ app }: { app: NeloaState }) {
  const request = app.pairing;
  if (!request) return null;
  const busy = app.busyAction === "pair";

  return (
    <Sheet labelledBy="pairing-title" className="sheet-pairing">
      <div className="sheet-head">
        <span className="sheet-icon">
          <Icon name={deviceIcon(request.peer.platform)} size={20} />
        </span>
        <div>
          <h2 id="pairing-title">与 {request.peer.name} 配对</h2>
          <p>请确认两台设备显示同一组数字。不一致说明连接被中间人篡改，请立即取消。</p>
        </div>
      </div>

      <div className="sas-code selectable" aria-label={`验证码 ${request.code}`}>
        <span>{request.code.slice(0, 3)}</span>
        <span>{request.code.slice(3, 6)}</span>
      </div>

      <div className="sheet-detail">
        <span>对端密钥指纹</span>
        <code className="selectable">{request.peer.fingerprint}</code>
      </div>

      <div className="sheet-actions">
        <Button disabled={busy} onClick={() => void app.submitPairing(false)}>
          数字不同
        </Button>
        <Button variant="primary" disabled={busy} onClick={() => void app.submitPairing(true)}>
          {busy ? "正在确认…" : "一致，建立信任"}
        </Button>
      </div>
    </Sheet>
  );
}

/** Incoming file consent. Accept is not auto-focused — see `Sheet`. */
export function FileOfferSheet({ app }: { app: NeloaState }) {
  const offer = app.fileOffers[0];
  if (!offer) return null;

  return (
    <Sheet labelledBy="offer-title" className="sheet-offer">
      <div className="sheet-head">
        <span className="sheet-icon">
          <Icon name="download" size={20} />
        </span>
        <div>
          <h2 id="offer-title">{offer.peerName} 想发送文件</h2>
          <p>接受后保存到下载目录的 Neloa 文件夹；校验通过前不会出现最终文件。</p>
          {app.fileOffers.length > 1 && (
            <p className="offer-queue-status" role="status">
              另有 {app.fileOffers.length - 1} 个文件请求等待处理
            </p>
          )}
        </div>
      </div>

      <div className="offer-file">
        <span className="offer-file-icon">
          <Icon name="file" size={18} />
        </span>
        <div className="row-body">
          <strong className="truncate">{offer.name}</strong>
          <span>{formatBytes(offer.size)}</span>
        </div>
      </div>

      <div className="sheet-detail">
        <span>SHA-256</span>
        {offer.sha256 ? (
          <code className="selectable" title={offer.sha256}>
            {offer.sha256.slice(0, 18)}…{offer.sha256.slice(-8)}
          </code>
        ) : (
          <span>传输完成后校验</span>
        )}
      </div>

      <div className="sheet-actions">
        <Button onClick={() => void app.submitFileOffer(false)}>拒绝</Button>
        <Button variant="primary" onClick={() => void app.submitFileOffer(true)}>
          接受并保存
        </Button>
      </div>
    </Sheet>
  );
}

/**
 * Live transfers. Floating panel on desktop, a strip above the tab bar on
 * mobile — same rows, positioned by CSS.
 */
export function TransferTray({ app }: { app: NeloaState }) {
  const shell = useShell();
  const [expanded, setExpanded] = useState(false);
  const [collapsed, setCollapsed] = useState(false);
  // The desktop device page shows the selected device's transfers inline.
  const inlinePeerId = shell === "desktop" && app.view === "radar" ? app.selectedPeerId : null;
  const transfers = app.transfers.filter((transfer) => transfer.peerId !== inlinePeerId);
  const limit = shell === "mobile" ? 2 : 3;

  useEffect(() => {
    if (transfers.length <= limit) setExpanded(false);
    if (transfers.length === 0) setCollapsed(false);
  }, [transfers.length, limit]);

  if (transfers.length === 0) return null;

  if (shell === "mobile" && collapsed) {
    const primary = transfers[0];
    const totalBytes = transfers.reduce((sum, item) => sum + item.size, 0);
    const doneBytes = transfers.reduce((sum, item) => sum + item.transferred, 0);
    const overallPercent = totalBytes > 0
      ? Math.min(100, Math.round((doneBytes / totalBytes) * 100))
      : transferPercent(primary);
    return (
      <aside className="transfer-tray transfer-tray-collapsed" aria-label="进行中的文件传输">
        <button
          type="button"
          className="transfer-pill"
          onClick={() => setCollapsed(false)}
          aria-expanded={false}
        >
          <span className={cx("transfer-direction", primary.direction)}>
            <Icon name={primary.direction === "sent" ? "sent" : "received"} size={14} />
          </span>
          <span className="truncate">
            {transfers.length === 1
              ? `${primary.name} · ${overallPercent}%`
              : `${transfers.length} 个传输进行中 · ${overallPercent}%`}
          </span>
          <span className="transfer-pill-action">
            展开
            <Icon name="chevron" size={13} />
          </span>
        </button>
      </aside>
    );
  }

  const visible = expanded ? transfers : transfers.slice(0, limit);
  const hiddenCount = transfers.length - visible.length;

  return (
    <aside className="transfer-tray" aria-label="进行中的文件传输">
      {shell === "mobile" && (
        <div className="transfer-tray-bar">
          <span>{transfers.length} 个传输进行中</span>
          <button
            type="button"
            className="row-action"
            onClick={() => setCollapsed(true)}
            aria-expanded={true}
          >
            收起
          </button>
        </div>
      )}
      {visible.map((transfer) => {
        const percent = transferPercent(transfer);
        const stage = transferStageLabel(transfer);
        const indeterminate = transfer.stage !== "transferring";
        const subtitle = `${stage} · ${transfer.peerName}`;

        return (
          <article className="transfer" key={transfer.transferId}>
            <div className="transfer-head">
              <span className={cx("transfer-direction", transfer.direction)}>
                <Icon name={transfer.direction === "sent" ? "sent" : "received"} size={15} />
              </span>
              <div className="row-body">
                <strong className="truncate" title={transfer.name}>{transfer.name}</strong>
                <span className="truncate" title={subtitle}>
                  {subtitle}
                </span>
              </div>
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

            <div className="progress-meta mono">
              <span>
                {percent}% · {formatBytes(transfer.transferred)} / {formatBytes(transfer.size)}
              </span>
              <span>
                {transfer.bytesPerSecond > 0
                  ? `${formatBytes(transfer.bytesPerSecond)}/s`
                  : "端到端加密"}
              </span>
            </div>
          </article>
        );
      })}
      {(hiddenCount > 0 || expanded) && (
        <button
          type="button"
          className="transfer-tray-more"
          onClick={() => setExpanded((current) => !current)}
        >
          {expanded ? "收起多余任务" : `展开另外 ${hiddenCount} 个进行中的传输`}
        </button>
      )}
    </aside>
  );
}

export function Toast({
  message,
  tone,
  onDismiss,
}: {
  message: string;
  tone: ToastTone;
  onDismiss: () => void;
}) {
  const icon = tone === "ok" ? "check" : tone === "neutral" ? "pulse" : "alert";
  return (
    <div
      className={cx("toast", `tone-${tone}`, message && "visible")}
      role={tone === "danger" ? "alert" : "status"}
      aria-live={tone === "danger" ? "assertive" : "polite"}
    >
      <span className="toast-icon" aria-hidden="true">
        <Icon name={icon} size={14} />
      </span>
      <span className="toast-message">{message}</span>
      {message && (
        <IconButton
          className="toast-close"
          icon="close"
          label="关闭通知"
          onClick={onDismiss}
        />
      )}
    </div>
  );
}

export function FileDropOverlay({ app }: { app: NeloaState }) {
  if (!app.fileDrop.active) return null;
  const count = Math.max(1, app.fileDrop.count);

  return (
    <div className="file-drop-overlay" role="status" aria-live="polite" aria-atomic="true">
      <div className="file-drop-message">
        <span className="file-drop-icon" aria-hidden="true">
          <Icon name="download" size={24} />
        </span>
        <strong>释放以添加 {count} 个文件</strong>
        <span>文件会进入待发送列表，不会立即发送</span>
      </div>
    </div>
  );
}

function DecisionSheet({ app }: { app: NeloaState }) {
  const [activeKey, setActiveKey] = useState<string | null>(null);
  const pairingKey = app.pairing ? `pairing:${app.pairing.sessionId}` : null;
  const offerKey = app.fileOffers[0] ? `offer:${app.fileOffers[0].transferId}` : null;
  const activeStillExists = activeKey !== null
    && (activeKey === pairingKey || activeKey === offerKey);
  const displayedKey = activeStillExists ? activeKey : pairingKey ?? offerKey;

  useEffect(() => {
    if (displayedKey !== activeKey) setActiveKey(displayedKey);
  }, [activeKey, displayedKey]);

  if (displayedKey?.startsWith("pairing:")) return <PairingSheet app={app} />;
  if (displayedKey?.startsWith("offer:")) return <FileOfferSheet app={app} />;
  return null;
}

/** Every overlay layer, so both shells mount the same set in the same order. */
export function Overlays({ app }: { app: NeloaState }) {
  return (
    <>
      <FileDropOverlay app={app} />
      <TransferTray app={app} />
      <DecisionSheet app={app} />
      <Toast message={app.toast} tone={app.toastTone} onDismiss={app.dismissToast} />
    </>
  );
}
