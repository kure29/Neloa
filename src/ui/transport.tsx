import type { NeloaState } from "../lib/useNeloa";
import type { PeerDevice, TransportPreference } from "../types";
import { Icon } from "./icons";
import { useState } from "react";
import { measureLan } from "../bridge";
import { formatBytes } from "../lib/format";
import { IconButton, cx } from "./kit";

const PEER_TO_PEER_CAPABILITY = "transport-peer-to-peer-wifi";
const BLUETOOTH_CAPABILITY = "transport-bluetooth";

export const TRANSPORT_LABELS: Record<TransportPreference, string> = {
  ask: "未选择",
  lan: "局域网",
  peerToPeer: "点对点 Wi-Fi",
  bluetooth: "蓝牙",
  relay: "中继",
};

/**
 * The per-device route picker. Neloa never chooses a route on the user's
 * behalf, so an unchosen route is drawn as needing attention rather than
 * defaulted.
 */
export function TransportSelect({
  app,
  peer,
  displayName,
  id,
  className,
}: {
  app: NeloaState;
  peer: PeerDevice;
  displayName: string;
  id: string;
  className?: string;
}) {
  const preference = app.transportPreferenceFor(peer.id);
  const peerToPeerAvailable = peer.capabilities.includes(PEER_TO_PEER_CAPABILITY)
    && peer.peerToPeerAvailable;
  const bluetoothAvailable = peer.capabilities.includes(BLUETOOTH_CAPABILITY)
    && peer.bluetoothAvailable;

  return (
    <label
      className={cx("peer-transport-control", preference === "ask" && "needs-choice", className)}
      title="选择这台设备的连接方式"
    >
      <span className="sr-only">{displayName} 的连接方式</span>
      <select
        id={id}
        value={preference}
        aria-label={`${displayName} 的连接方式`}
        disabled={app.busyAction !== null}
        onClick={(event) => event.stopPropagation()}
        onChange={(event) => {
          event.stopPropagation();
          void app.configureTransportPreference(peer.id, event.target.value as TransportPreference);
        }}
      >
        <option value="ask" disabled>选择连接方式</option>
        <option value="lan" disabled={peer.addresses.length === 0}>局域网</option>
        <option value="peerToPeer" disabled={!peerToPeerAvailable}>
          {peerToPeerAvailable ? "点对点 Wi-Fi" : "点对点 Wi-Fi（不可用）"}
        </option>
        <option value="bluetooth" disabled={!bluetoothAvailable}>
          {bluetoothAvailable ? "蓝牙" : "蓝牙（不可用）"}
        </option>
        <option value="relay" disabled={!peer.relayAvailable}>中继</option>
      </select>
      <Icon name="chevron" size={13} />
    </label>
  );
}

export function LanSpeedButton({ app, peer }: { app: NeloaState; peer: PeerDevice }) {
  const [running, setRunning] = useState(false);
  if (app.transportPreferenceFor(peer.id) !== "lan" || !peer.addresses.length ||
      !peer.capabilities.includes("lan-speed-v1")) return null;

  async function measure() {
    setRunning(true);
    app.showToast(`正在向 ${peer.name} 发送 12 MiB 测速数据…`);
    try {
      const rate = await measureLan(peer.id);
      app.showToast(`发往 ${peer.name} 的局域网速度约为 ${formatBytes(rate)}/s`, "ok");
    } catch (error) {
      app.showToast(error instanceof Error ? error.message : String(error), "danger");
    } finally {
      setRunning(false);
    }
  }

  return (
    <IconButton
      label={running ? "正在测速" : "局域网测速（发送 12 MiB）"}
      icon={running ? "clock" : "pulse"}
      disabled={running}
      onClick={(event) => {
        event.stopPropagation();
        void measure();
      }}
    />
  );
}
