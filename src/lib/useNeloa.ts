import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  beginPairing,
  cancelFileTransfer,
  setFilePaused,
  chooseFiles,
  decideFileOffer,
  decidePairing,
  detectShell,
  getClipboardSnapshot,
  getDiagnosticsSnapshot,
  getDiscoverySnapshot,
  getLocalDevice,
  getRelaySnapshot,
  getSecuritySnapshot,
  inspectFilePaths,
  isDesktopRuntime,
  onClipboardSettingsChanged,
  onClipboardSyncEvent,
  onFileDragDrop,
  onFileOffer,
  onFileTransferProgress,
  onFileTransferResult,
  onLocalDeviceChanged,
  onNetworkError,
  onPairingRequest,
  onPairingResult,
  onPeersChanged,
  onRelayStatusChanged,
  onShellChange,
  onTestMessageReceived,
  onTrustedDevicesChanged,
  setTrustedDeviceTransport,
  previewPlatform,
  revealFileInFolder,
  revokeTrustedDevice,
  setClipboardEnabled,
  setDeviceName,
  setRelayConfig,
  setTrustedDeviceAlias,
  startFileTransfer,
} from "../bridge";
import type {
  ClipboardSnapshot,
  ClipboardSyncEvent,
  DiagnosticsSnapshot,
  DiscoverySnapshot,
  FileOffer,
  FileTransferProgress,
  RelaySnapshot,
  SecuritySnapshot,
  SelectedFile,
  TransferRecord,
  TrustedDevice,
  TransportPreference,
} from "../types";
import { errorMessage, fileTransferRecord, transferRecord } from "./format";
import {
  loadTransferHistory,
  prependTransferRecord,
  saveTransferHistory,
} from "./historyStorage";
import { resolvePrimaryAction } from "./primaryAction";
import {
  applyThemePreference,
  loadThemePreference,
  saveThemePreference,
  type ThemePreference,
} from "./theme";

export type ViewName = "radar" | "history" | "settings";
export type BusyAction = "pair" | "file" | "clipboard" | "deviceName" | "alias" | "route" | "relay" | "diagnostics" | null;
export type ToastTone = "neutral" | "ok" | "warn" | "danger";

const EMPTY_DISCOVERY: DiscoverySnapshot = { active: false, error: null, peers: [] };
const EMPTY_SECURITY: SecuritySnapshot = {
  network: { active: false, error: null, port: 48631, identityFingerprint: "读取中…" },
  trustedDevices: [],
};
const EMPTY_CLIPBOARD: ClipboardSnapshot = {
  enabled: false,
  maxBytes: 8 * 1024,
  protectSensitive: true,
  pollIntervalMs: 450,
};
const EMPTY_RELAY: RelaySnapshot = {
  enabled: false,
  url: "",
  hasToken: false,
  connected: false,
  onlineDevices: 0,
  error: null,
};
const EMPTY_DIAGNOSTICS: DiagnosticsSnapshot = {
  generatedAtMs: 0,
  appVersion: "0.1.14",
  platform: "macos",
  protocolVersion: 1,
  minProtocolVersion: 1,
  deviceIdPrefix: "读取中",
  checks: [],
  peers: [],
  firewallGuidance: "正在读取本机网络建议…",
};
const MAX_QUEUED_FILES = 20;

interface QueuedFileResult {
  added: number;
  duplicates: number;
  overflow: number;
}

/**
 * Every piece of application state, so the desktop and mobile shells render the
 * same data and share every action. The shells differ only in layout.
 */
export function useNeloa() {
  const [platform, setPlatform] = useState(previewPlatform());
  const [shell, setShell] = useState(detectShell());
  const [local, setLocal] = useState<Awaited<ReturnType<typeof getLocalDevice>> | null>(null);
  const [discovery, setDiscovery] = useState(EMPTY_DISCOVERY);
  const [security, setSecurity] = useState(EMPTY_SECURITY);
  const [clipboard, setClipboard] = useState(EMPTY_CLIPBOARD);
  const [relay, setRelay] = useState(EMPTY_RELAY);
  const [diagnostics, setDiagnostics] = useState(EMPTY_DIAGNOSTICS);
  const [lastClipboardEvent, setLastClipboardEvent] = useState<ClipboardSyncEvent | null>(null);
  const [view, setView] = useState<ViewName>("radar");
  const [selectedPeerId, setSelectedPeerId] = useState<string | null>(null);
  const [untrustedTransportPreferences, setUntrustedTransportPreferences] = useState<Record<string, TransportPreference>>({});
  const [selectedFiles, setSelectedFiles] = useState<SelectedFile[]>([]);
  const selectedFilesRef = useRef<SelectedFile[]>([]);
  const [fileDrop, setFileDrop] = useState({ active: false, count: 0 });
  const [pairing, setPairing] = useState<Awaited<ReturnType<typeof beginPairing>> | null>(null);
  const [fileOffers, setFileOffers] = useState<FileOffer[]>([]);
  const [fileTransfers, setFileTransfers] = useState<Record<string, FileTransferProgress>>({});
  const [busyAction, setBusyAction] = useState<BusyAction>(null);
  const [toast, setToast] = useState("");
  const [toastTone, setToastTone] = useState<ToastTone>("neutral");
  const [history, setHistory] = useState<TransferRecord[]>(loadTransferHistory);
  const [theme, setThemeState] = useState<ThemePreference>(loadThemePreference);
  const toastTimer = useRef<number | undefined>(undefined);
  const historyStorageFailed = useRef(false);

  const setTheme = useCallback((next: ThemePreference) => {
    setThemeState(next);
    saveThemePreference(next);
    applyThemePreference(next);
  }, []);

  useEffect(() => {
    applyThemePreference(theme);
  }, [theme]);

  const dismissToast = useCallback(() => {
    window.clearTimeout(toastTimer.current);
    setToast("");
  }, []);

  const showToast = useCallback((message: string, tone: ToastTone = "neutral") => {
    window.clearTimeout(toastTimer.current);
    setToastTone(tone);
    setToast(message);
    toastTimer.current = window.setTimeout(
      () => setToast(""),
      tone === "danger" ? 10_000 : 4_000,
    );
  }, []);

  useEffect(() => {
    try {
      saveTransferHistory(history);
      historyStorageFailed.current = false;
    } catch {
      if (!historyStorageFailed.current) {
        historyStorageFailed.current = true;
        showToast("无法保存传输记录；本次关闭应用后记录会丢失", "danger");
      }
    }
  }, [history, showToast]);

  // Rust binds the key to the authenticated sender and the exact manifest.
  const decisions = useRef(new Map<string, { accepted: boolean; expires: number; remaining: Set<number> }>());
  const decideBatchItem = useCallback((offer: FileOffer) => {
    const batch = offer.batch;
    if (!batch) return false;
    const key = JSON.stringify([batch.id, offer.destination]);
    const decision = decisions.current.get(key);
    if (!decision || decision.expires <= Date.now() || !decision.remaining.delete(batch.index)) return false;
    if (!decision.remaining.size) decisions.current.delete(key);
    void decideFileOffer(offer.transferId, decision.accepted).catch(error => showToast(errorMessage(error), "warn"));
    return true;
  }, [showToast]);

  const replaceSelectedFiles = useCallback((files: SelectedFile[]) => {
    selectedFilesRef.current = files;
    setSelectedFiles(files);
  }, []);

  const queueSelectedFiles = useCallback((files: SelectedFile[]): QueuedFileResult => {
    const next = [...selectedFilesRef.current];
    const knownPaths = new Set(next.map((file) => file.path));
    let duplicates = 0;
    let overflow = 0;

    for (const file of files) {
      if (knownPaths.has(file.path)) {
        duplicates += 1;
      } else if (next.length >= MAX_QUEUED_FILES) {
        overflow += 1;
      } else {
        knownPaths.add(file.path);
        next.push(file);
      }
    }

    const added = next.length - selectedFilesRef.current.length;
    if (added > 0) replaceSelectedFiles(next);
    return { added, duplicates, overflow };
  }, [replaceSelectedFiles]);

  const reportQueuedFiles = useCallback((
    queued: QueuedFileResult,
    rejected: number,
    omitted: number,
  ) => {
    const unreadable = rejected + omitted;
    const skipped = queued.duplicates + queued.overflow + unreadable;
    if (queued.added > 0) {
      showToast(
        skipped > 0
          ? `已添加 ${queued.added} 个文件，${skipped} 个未添加`
          : `已添加 ${queued.added} 个文件`,
        skipped > 0 ? "warn" : "ok",
      );
      return;
    }
    if (selectedFilesRef.current.length >= MAX_QUEUED_FILES || queued.overflow > 0) {
      showToast(`发送列表已满，最多 ${MAX_QUEUED_FILES} 个文件`, "warn");
    } else if (unreadable > 0) {
      showToast("未添加：文件夹或文件不可读取", "danger");
    } else if (queued.duplicates > 0) {
      showToast("所选文件已在发送列表中", "warn");
    } else {
      showToast("没有可添加的文件", "warn");
    }
  }, [showToast]);

  useEffect(() => onShellChange(setShell), []);

  useEffect(() => {
    if (shell !== "desktop" || !isDesktopRuntime) {
      setFileDrop({ active: false, count: 0 });
      return;
    }

    let disposed = false;
    let stop = () => {};
    void onFileDragDrop((event) => {
      if (disposed) return;
      if (event.type === "enter") {
        setFileDrop({ active: true, count: event.paths.length });
      } else if (event.type === "over") {
        setFileDrop((current) => current.active ? current : { active: true, count: 1 });
      } else if (event.type === "leave") {
        setFileDrop({ active: false, count: 0 });
      } else {
        setFileDrop({ active: false, count: 0 });
        setView("radar");
        void inspectFilePaths(event.paths)
          .then((result) => {
            if (disposed) return;
            reportQueuedFiles(queueSelectedFiles(result.files), result.rejected, result.omitted);
          })
          .catch((error) => {
            if (!disposed) showToast(`无法读取拖入的文件：${errorMessage(error)}`, "danger");
          });
      }
    }).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    }).catch((error) => {
      if (!disposed) showToast(`无法启用文件拖放：${errorMessage(error)}`, "danger");
    });

    return () => {
      disposed = true;
      stop();
    };
  }, [queueSelectedFiles, reportQueuedFiles, shell, showToast]);

  const refreshDiscovery = useCallback(async (announce = false) => {
    if (announce) showToast("正在重新扫描…");
    try {
      setDiscovery(await getDiscoverySnapshot());
    } catch (error) {
      setDiscovery({ active: false, peers: [], error: errorMessage(error) });
    }
  }, [showToast]);

  const refreshSecurity = useCallback(async () => {
    try {
      setSecurity(await getSecuritySnapshot());
    } catch (error) {
      setSecurity((current) => ({
        ...current,
        network: { ...current.network, active: false, error: errorMessage(error) },
      }));
    }
  }, []);

  const refreshDiagnostics = useCallback(async (announce = false) => {
    if (announce) setBusyAction("diagnostics");
    try {
      const snapshot = await getDiagnosticsSnapshot();
      setDiagnostics(snapshot);
      if (announce) showToast("连接检查已完成", "ok");
    } catch (error) {
      if (announce) showToast(errorMessage(error), "danger");
    } finally {
      if (announce) setBusyAction(null);
    }
  }, [showToast]);

  useEffect(() => {
    let disposed = false;
    const cleanups: Array<() => void> = [];

    Promise.all([
      getLocalDevice(),
      getDiscoverySnapshot(),
      getSecuritySnapshot(),
      getClipboardSnapshot(),
      getRelaySnapshot(),
      getDiagnosticsSnapshot(),
    ])
      .then(([
        device,
        snapshot,
        securitySnapshot,
        clipboardSnapshot,
        relaySnapshot,
        diagnosticsSnapshot,
      ]) => {
        if (disposed) return;
        setLocal(device);
        setPlatform(device.platform);
        setDiscovery(snapshot);
        setSecurity(securitySnapshot);
        setClipboard(clipboardSnapshot);
        setRelay(relaySnapshot);
        setDiagnostics(diagnosticsSnapshot);
      })
      .catch((error) => {
        if (!disposed) showToast(errorMessage(error), "danger");
      });

    const listeners = [
      onLocalDeviceChanged((device) => {
        if (!disposed) setLocal(device);
      }),
      onPeersChanged((snapshot) => {
        if (!disposed) setDiscovery(snapshot);
      }),
      onRelayStatusChanged((snapshot) => {
        if (disposed) return;
        setRelay(snapshot);
        void refreshDiscovery();
      }),
      onPairingRequest((request) => {
        if (!disposed) {
          setBusyAction(null);
          setPairing(request);
        }
      }),
      onPairingResult((result) => {
        if (disposed) return;
        setBusyAction(null);
        setPairing((current) => (current?.sessionId === result.sessionId ? null : current));
        showToast(result.message, result.accepted ? "ok" : "warn");
        if (result.accepted) void refreshSecurity();
      }),
      onTrustedDevicesChanged((trustedDevices) => {
        if (!disposed) setSecurity((current) => ({ ...current, trustedDevices }));
      }),
      onTestMessageReceived((message) => {
        if (disposed) return;
        setHistory((current) => prependTransferRecord(current, transferRecord(message)));
        showToast(`收到 ${message.peerName} 的加密文本`);
      }),
      onNetworkError((message) => {
        if (!disposed) showToast(message, "danger");
      }),
      onClipboardSettingsChanged((snapshot) => {
        if (!disposed) setClipboard(snapshot);
      }),
      onClipboardSyncEvent((event) => {
        if (disposed) return;
        setLastClipboardEvent(event);
        if (event.status === "waiting") return;
        if (event.status === "synced") {
          showToast(
            event.direction === "received"
              ? `已从 ${event.peerName} 同步剪贴板`
              : `剪贴板已同步至 ${event.peerName}`,
            "ok",
          );
        } else {
          showToast(event.message, event.status === "failed" ? "danger" : "warn");
        }
      }),
      onFileOffer((offer) => {
        if (!disposed && !decideBatchItem(offer)) setFileOffers((current) => [...current, offer]);
      }),
      onFileTransferProgress((progress) => {
        if (!disposed) {
          setFileTransfers((current) => ({ ...current, [progress.transferId]: progress }));
        }
      }),
      onFileTransferResult((result) => {
        if (disposed) return;
        setFileTransfers((current) => {
          const next = { ...current };
          delete next[result.transferId];
          return next;
        });
        setFileOffers((current) => current.filter((offer) => offer.transferId !== result.transferId));
        setHistory((current) => prependTransferRecord(current, fileTransferRecord(result)));
        showToast(
          result.message,
          result.status === "completed" ? "ok" : result.status === "failed" ? "danger" : "warn",
        );
      }),
    ];

    Promise.all(listeners).then((unlisteners) => {
      if (disposed) unlisteners.forEach((stop) => stop());
      else cleanups.push(...unlisteners);
    });

    return () => {
      disposed = true;
      cleanups.forEach((stop) => stop());
      window.clearTimeout(toastTimer.current);
    };
  }, [refreshDiscovery, refreshSecurity, showToast, decideBatchItem]);

  useEffect(() => {
    if (view === "settings") void refreshDiagnostics();
  }, [view, refreshDiagnostics]);

  const trustedDevicesById = useMemo(
    () => new Map(security.trustedDevices.map((device) => [device.id, device])),
    [security.trustedDevices],
  );
  const trustedIds = useMemo(
    () => new Set(trustedDevicesById.keys()),
    [trustedDevicesById],
  );

  useEffect(() => {
    if (
      selectedPeerId
      && !discovery.peers.some((peer) => peer.id === selectedPeerId)
      && !trustedIds.has(selectedPeerId)
    ) {
      setSelectedPeerId(null);
    }
  }, [discovery.peers, selectedPeerId, trustedIds]);

  const selectedPeer = useMemo(
    () => discovery.peers.find((peer) => peer.id === selectedPeerId) ?? null,
    [discovery.peers, selectedPeerId],
  );
  const selectedTrustedDevice = useMemo(
    () => (selectedPeerId ? trustedDevicesById.get(selectedPeerId) ?? null : null),
    [selectedPeerId, trustedDevicesById],
  );
  const selectedPeerTrusted = selectedPeer ? trustedIds.has(selectedPeer.id) : false;
  const transportPreferenceFor = useCallback((peerId: string): TransportPreference => (
    trustedDevicesById.get(peerId)?.transportPreference
      ?? untrustedTransportPreferences[peerId]
      ?? "ask"
  ), [trustedDevicesById, untrustedTransportPreferences]);
  const selectedPeerForAction = useMemo(() => {
    if (!selectedPeer) return null;
    const alias = trustedDevicesById.get(selectedPeer.id)?.alias?.trim();
    return alias ? { ...selectedPeer, name: alias } : selectedPeer;
  }, [selectedPeer, trustedDevicesById]);
  const selectedTransportPreference = selectedPeer ? transportPreferenceFor(selectedPeer.id) : undefined;

  const primaryAction = useMemo(
    () => resolvePrimaryAction({
      peer: selectedPeerForAction,
      trusted: selectedPeerTrusted,
      files: selectedFiles,
      busyPairing: busyAction === "pair",
      busyFile: busyAction === "file",
      transportPreference: selectedTransportPreference,
    }),
    [selectedPeerForAction, selectedPeerTrusted, selectedFiles, busyAction, selectedTransportPreference],
  );

  const pickFiles = useCallback(async (folder = false) => {
    const selection = await chooseFiles(folder);
    if (!selection) {
      if (!isDesktopRuntime) showToast("桌面应用中会打开系统文件选择器");
      return;
    }
    reportQueuedFiles(
      queueSelectedFiles(selection.files),
      selection.rejected,
      selection.omitted,
    );
  }, [queueSelectedFiles, reportQueuedFiles, showToast]);

  const removeSelectedFile = useCallback((path: string) => {
    replaceSelectedFiles(selectedFilesRef.current.filter((file) => file.path !== path));
  }, [replaceSelectedFiles]);

  const clearSelectedFiles = useCallback(() => {
    replaceSelectedFiles([]);
  }, [replaceSelectedFiles]);

  const startPairing = useCallback(async (peerId: string) => {
    if (!security.network.active) {
      showToast(security.network.error ?? "加密网络服务正在启动，请稍后再试", "warn");
      return;
    }
    if (transportPreferenceFor(peerId) === "ask") {
      showToast("请先为这台设备选择连接方式", "warn");
      return;
    }
    setBusyAction("pair");
    try {
      setPairing(await beginPairing(peerId, transportPreferenceFor(peerId)));
    } catch (error) {
      showToast(errorMessage(error), "danger");
    } finally {
      setBusyAction(null);
    }
  }, [security.network, showToast, transportPreferenceFor]);

  const configureTransportPreference = useCallback(async (
    peerId: string,
    transportPreference: TransportPreference,
  ) => {
    const trusted = trustedDevicesById.has(peerId);
    if (!trusted) {
      setUntrustedTransportPreferences((current) => ({
        ...current,
        [peerId]: transportPreference,
      }));
      return;
    }
    setBusyAction("route");
    try {
      const device = await setTrustedDeviceTransport(peerId, transportPreference);
      setSecurity((current) => ({
        ...current,
        trustedDevices: current.trustedDevices.map((item) => (
          item.id === device.id ? device : item
        )),
      }));
      const label = transportPreference === "lan"
        ? "局域网直连"
        : transportPreference === "peerToPeer"
          ? "点对点 Wi-Fi"
          : transportPreference === "bluetooth"
            ? "蓝牙"
            : transportPreference === "relay"
              ? "中继"
              : "等待选择";
      showToast(`传输方式已设为${label}`, "ok");
    } catch (error) {
      showToast(errorMessage(error), "danger");
    } finally {
      setBusyAction(null);
    }
  }, [showToast, trustedDevicesById]);

  const beginFileTransfers = useCallback(async (
    peerId: string,
    files: SelectedFile[],
    removeStartedFromQueue = true,
  ) => {
    const peer = discovery.peers.find((item) => item.id === peerId);
    if (!peer) {
      showToast("目标设备已离线，请重新扫描", "warn");
      return;
    }
    if (transportPreferenceFor(peerId) === "ask") {
      showToast("请先为这台设备选择连接方式", "warn");
      return;
    }
    setBusyAction("file");
    const startedPaths = new Set<string>();
    let lastError = "";
    try {
      // Folder sizes are estimates until ZIP finalization. Never authorize an estimated manifest.
      const manifest = files.length > 1 && !files.some(file => file.folder)
        ? {
            id: Array.from(crypto.getRandomValues(new Uint8Array(16)), b => b.toString(16).padStart(2, "0")).join(""),
            files: files.map(({ name, size }) => ({ name, size })),
          }
        : undefined;
      for (const [index, file] of files.entries()) {
        try {
          // Progress and terminal events own transfer state: they can arrive
          // before this command response, including for an immediate failure.
          await startFileTransfer(peerId, file.path, manifest && { ...manifest, index }, file.folder);
          startedPaths.add(file.path);
        } catch (error) {
          lastError = errorMessage(error);
        }
      }

      if (removeStartedFromQueue && startedPaths.size > 0) {
        replaceSelectedFiles(
          selectedFilesRef.current.filter((file) => !startedPaths.has(file.path)),
        );
      }
      if (startedPaths.size === files.length) {
        showToast(
          files.length === 1 ? "文件已加入发送队列" : `${files.length} 个文件已加入发送队列`,
          "ok",
        );
      } else if (startedPaths.size > 0) {
        showToast(
          `已开始 ${startedPaths.size} 个文件，${files.length - startedPaths.size} 个启动失败`,
          "warn",
        );
      } else {
        showToast(lastError || "无法开始文件传输", "danger");
      }
    } finally {
      setBusyAction(null);
    }
  }, [discovery.peers, replaceSelectedFiles, showToast, transportPreferenceFor]);

  const runPrimaryAction = useCallback(() => {
    if (primaryAction.disabled) {
      showToast(primaryAction.hint, "warn");
      return;
    }
    if (!selectedPeer) return;
    if (!selectedPeerTrusted) {
      void startPairing(selectedPeer.id);
      return;
    }
    if (selectedFiles.length === 0) {
      void pickFiles();
      return;
    }
    void beginFileTransfers(selectedPeer.id, [...selectedFiles]);
  }, [
    primaryAction,
    selectedPeer,
    selectedFiles,
    selectedPeerTrusted,
    startPairing,
    pickFiles,
    beginFileTransfers,
    showToast,
  ]);

  const submitPairing = useCallback(async (accepted: boolean) => {
    if (!pairing) return;
    const request = pairing;
    setBusyAction("pair");
    try {
      await decidePairing(request.sessionId, accepted);
      setPairing(null);
      showToast(
        accepted ? "本机已确认，等待对方…" : "已取消配对",
        accepted ? "ok" : "neutral",
      );
    } catch (error) {
      showToast(errorMessage(error), "danger");
    } finally {
      setBusyAction(null);
    }
  }, [pairing, showToast]);

  const submitFileOffer = useCallback(async (accepted: boolean) => {
    const offer = fileOffers[0];
    if (!offer) return;
    if (offer.batch) {
      const { id, files } = offer.batch;
      const now = Date.now();
      for (const [key, value] of decisions.current) {
        if (value.expires <= now) decisions.current.delete(key);
      }
      if (decisions.current.size >= 64) decisions.current.clear();
      decisions.current.set(JSON.stringify([id, offer.destination]), {
        accepted, expires: now + 30 * 60_000, remaining: new Set(files.map((_, i) => i)),
      });
      const handled = new Set(fileOffers.filter(item => item.batch?.id === id && item.destination === offer.destination && decideBatchItem(item))
        .map(item => item.transferId));
      setFileOffers(current => current.filter(item => !handled.has(item.transferId)));
      return;
    }
    try {
      await decideFileOffer(offer.transferId, accepted);
      setFileOffers((current) => current.filter((item) => item.transferId !== offer.transferId));
      if (!accepted) {
        showToast("已拒绝接收", "neutral");
      }
    } catch (error) {
      showToast(errorMessage(error), "danger");
    }
  }, [fileOffers, showToast, decideBatchItem]);

  const pauseTransfer = useCallback(async (transferId: string, paused: boolean) => {
    try {
      if (!await setFilePaused(transferId, paused)) showToast("该传输已结束", "neutral");
    } catch (error) {
      showToast(errorMessage(error), "danger");
    }
  }, [showToast]);

  const cancelTransfer = useCallback(async (transferId: string) => {
    try {
      const cancelled = await cancelFileTransfer(transferId);
      showToast(cancelled ? "正在取消…" : "该传输已结束", "warn");
    } catch (error) {
      showToast(errorMessage(error), "danger");
    }
  }, [showToast]);

  const retryTransfer = useCallback((record: TransferRecord) => {
    if (!record.peerId || !record.path) {
      showToast("缺少重试所需的文件信息", "danger");
      return;
    }
    void beginFileTransfers(record.peerId, [{
      path: record.path,
      name: record.name,
      size: record.size ?? 0,
    }], false);
  }, [beginFileTransfers, showToast]);

  const revealHistoryItem = useCallback(async (record: TransferRecord) => {
    if (!record.path) {
      showToast("找不到该文件的保存位置", "danger");
      return;
    }
    try {
      await revealFileInFolder(record.path);
    } catch (error) {
      showToast(`无法在文件管理器中显示：${errorMessage(error)}`, "danger");
    }
  }, [showToast]);

  const removeHistoryRecord = useCallback((recordId: string) => {
    setHistory((current) => current.filter((record) => record.id !== recordId));
    showToast("已删除记录");
  }, [showToast]);

  const clearHistory = useCallback(() => {
    setHistory([]);
    showToast("已清空传输记录");
  }, [showToast]);

  const revoke = useCallback(async (device: TrustedDevice) => {
    try {
      const removed = await revokeTrustedDevice(device.id);
      if (removed) {
        setSecurity((current) => ({
          ...current,
          trustedDevices: current.trustedDevices.filter((item) => item.id !== device.id),
        }));
        showToast(`已撤销对 ${device.alias?.trim() || device.name} 的信任`, "warn");
      }
    } catch (error) {
      showToast(errorMessage(error), "danger");
    }
  }, [showToast]);

  const toggleClipboard = useCallback(async () => {
    setBusyAction("clipboard");
    try {
      const snapshot = await setClipboardEnabled(!clipboard.enabled);
      setClipboard(snapshot);
      showToast(
        snapshot.enabled
          ? "已开启；当前剪贴板内容不会发送，等待下一次复制"
          : "剪贴板同步已暂停",
        snapshot.enabled ? "ok" : "neutral",
      );
    } catch (error) {
      showToast(errorMessage(error), "danger");
    } finally {
      setBusyAction(null);
    }
  }, [clipboard.enabled, showToast]);

  const configureRelay = useCallback(async (enabled: boolean, url: string, token: string) => {
    setBusyAction("relay");
    try {
      const snapshot = await setRelayConfig(enabled, url, token);
      setRelay(snapshot);
      showToast(
        enabled ? "中继设置已保存，正在连接…" : "中继已关闭，继续使用局域网直连",
        "ok",
      );
      void refreshDiagnostics();
    } catch (error) {
      showToast(errorMessage(error), "danger");
      throw error;
    } finally {
      setBusyAction(null);
    }
  }, [refreshDiagnostics, showToast]);

  const configureDeviceName = useCallback(async (name: string) => {
    setBusyAction("deviceName");
    try {
      const device = await setDeviceName(name);
      setLocal(device);
      showToast("设备名称已更新", "ok");
      void refreshDiagnostics();
      return device;
    } catch (error) {
      showToast(errorMessage(error), "danger");
      throw error;
    } finally {
      setBusyAction(null);
    }
  }, [refreshDiagnostics, showToast]);

  const renameTrustedDevice = useCallback(async (peerId: string, alias: string) => {
    setBusyAction("alias");
    try {
      const device = await setTrustedDeviceAlias(peerId, alias);
      setSecurity((current) => ({
        ...current,
        trustedDevices: current.trustedDevices.map((item) => (
          item.id === device.id ? device : item
        )),
      }));
      showToast(
        device.alias?.trim() ? `已备注为 ${device.alias.trim()}` : "已恢复设备原名称",
        "ok",
      );
      return device;
    } catch (error) {
      showToast(errorMessage(error), "danger");
      throw error;
    } finally {
      setBusyAction(null);
    }
  }, [showToast]);

  const deviceName = local?.name ?? "读取设备…";
  const statusLabel = relay.connected
    ? `${discovery.peers.length} 台设备在线 · 中继已连接`
    : discovery.error
      ? "发现服务异常"
      : discovery.active
        ? `${discovery.peers.length} 台设备在线`
        : "正在启动";

  return {
    platform,
    shell,
    local,
    deviceName,
    statusLabel,
    discovery,
    security,
    clipboard,
    relay,
    diagnostics,
    lastClipboardEvent,
    view,
    setView,
    selectedPeerId,
    setSelectedPeerId,
    selectedPeer,
    selectedTrustedDevice,
    selectedPeerTrusted,
    trustedDevicesById,
    trustedIds,
    transportPreferenceFor,
    configureTransportPreference,
    selectedFiles,
    pickFiles,
    removeSelectedFile,
    clearSelectedFiles,
    fileDrop,
    pairing,
    submitPairing,
    fileOffers,
    submitFileOffer,
    transfers: Object.values(fileTransfers).sort(
      (a, b) => Number(a.stage === "queued") - Number(b.stage === "queued"),
    ),
    cancelTransfer,
    pauseTransfer,
    history,
    retryTransfer,
    revealHistoryItem,
    removeHistoryRecord,
    clearHistory,
    busyAction,
    toast,
    toastTone,
    dismissToast,
    showToast,
    primaryAction,
    runPrimaryAction,
    pairPeer: startPairing,
    refreshDiscovery,
    refreshDiagnostics,
    revoke,
    toggleClipboard,
    configureDeviceName,
    renameTrustedDevice,
    configureRelay,
    theme,
    setTheme,
  };
}

export type NeloaState = ReturnType<typeof useNeloa>;
