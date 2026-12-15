import type { PeerDevice, SelectedFile, TransportPreference } from "../types";
import { formatBytes, peerIsCompatible } from "./format";

export interface PrimaryAction {
  label: string;
  disabled: boolean;
  /** One line under the composer explaining what the button will do, or why it can't. */
  hint: string;
  tone: "neutral" | "warn" | "ok";
}

/**
 * The send button has distinct states. Resolving them in one place keeps
 * the label, the disabled flag and the explanatory line from drifting apart.
 */
export function resolvePrimaryAction(input: {
  peer: PeerDevice | null;
  trusted: boolean;
  files: SelectedFile[];
  busyPairing: boolean;
  busyFile: boolean;
  transportPreference?: TransportPreference;
}): PrimaryAction {
  const { peer, trusted, files, busyPairing, busyFile, transportPreference } = input;

  if (busyPairing) {
    return { label: "建立通道…", disabled: true, hint: "正在与对方协商加密会话", tone: "neutral" };
  }
  if (busyFile) {
    return { label: "正在加入队列…", disabled: true, hint: "正在为所选文件建立加密传输", tone: "neutral" };
  }
  if (!peer) {
    return { label: "请选择设备", disabled: true, hint: "找到设备后，选择一台开始传输", tone: "neutral" };
  }
  if (!peerIsCompatible(peer)) {
    return {
      label: "版本不兼容",
      disabled: true,
      hint: `${peer.name} 的协议版本不兼容，请更新对方的 Neloa`,
      tone: "warn",
    };
  }
  if (!trusted) {
    if (transportPreference === "ask") {
      return {
        label: "请先选择连接方式",
        disabled: true,
        hint: `请先为 ${peer.name} 选择连接方式，再核对六位数字完成配对`,
        tone: "warn",
      };
    }
    return {
      label: "配对",
      disabled: false,
      hint: `先与 ${peer.name} 核对六位数字，配对后再选择文件`,
      tone: "warn",
    };
  }
  if (files.length === 0) {
    return {
      label: "选择文件",
      disabled: false,
      hint: transportPreference === "ask"
        ? `已与 ${peer.name} 配对，可先选择文件并在上方选择连接方式`
        : `已与 ${peer.name} 配对，下一步选择要发送的文件`,
      tone: transportPreference === "ask" ? "warn" : "ok",
    };
  }
  if (transportPreference === "ask") {
    return {
      label: "请先选择连接方式",
      disabled: true,
      hint: `请先为 ${peer.name} 选择连接方式后再发送`,
      tone: "warn",
    };
  }
  const totalSize = files.reduce((total, file) => total + file.size, 0);
  return {
    label: files.length === 1 ? "发送" : `发送 ${files.length} 个文件`,
    disabled: false,
    hint: `将向 ${peer.name} 发送 ${formatBytes(totalSize)}，端到端加密`,
    tone: "ok",
  };
}
