import { useSyncExternalStore } from "react";
import type { FileTransferProgress } from "../types";

// Keep progress off the app's render path. A snapshot is immutable between
// publications, even when several IPC messages arrive before the next paint.
export function createTransferStore() {
  const current = new Map<string, FileTransferProgress>();
  const firstByPeer = new Map<string, FileTransferProgress>();
  const listeners = new Set<() => void>();
  let snapshot: readonly FileTransferProgress[] = [];
  let frame: number | undefined;

  function cancelFrame() {
    if (frame !== undefined) window.cancelAnimationFrame(frame);
    frame = undefined;
  }

  function publish() {
    cancelFrame();
    snapshot = Array.from(current.values()).sort(
      (a, b) => Number(a.stage === "queued") - Number(b.stage === "queued"),
    );
    firstByPeer.clear();
    for (const item of snapshot) {
      if (!firstByPeer.has(item.peerId)) firstByPeer.set(item.peerId, item);
    }
    listeners.forEach(notify => notify());
  }

  return {
    subscribe(notify: () => void) {
      listeners.add(notify);
      return () => { listeners.delete(notify); };
    },
    getSnapshot: () => snapshot,
    getFirstForPeer: (peerId: string) => firstByPeer.get(peerId),
    getCount: () => snapshot.length,
    update(progress: FileTransferProgress) {
      const previous = current.get(progress.transferId);
      current.set(progress.transferId, progress);
      // Stage changes must also be visible when the webview suspends frames.
      if (previous?.stage !== progress.stage) publish();
      else frame ??= window.requestAnimationFrame(publish);
    },
    finish(id: string) {
      if (current.delete(id)) publish();
    },
    cancelFrame,
  };
}

export type TransferStore = ReturnType<typeof createTransferStore>;

export function useTransfers(store: TransferStore) {
  return useSyncExternalStore(store.subscribe, store.getSnapshot);
}

export function usePeerTransfer(store: TransferStore, peerId: string) {
  return useSyncExternalStore(store.subscribe, () => store.getFirstForPeer(peerId));
}
