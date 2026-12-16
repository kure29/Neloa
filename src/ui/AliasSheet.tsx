import { useEffect, useState, type FormEvent } from "react";

import { errorMessage, platformLabel } from "../lib/format";
import type { NeloaState } from "../lib/useNeloa";
import type { TrustedDevice } from "../types";
import { Button, DeviceAvatar, Sheet } from "./kit";

/**
 * Local-only alias editor for a trusted device. Unlike the pairing and
 * file-offer sheets this is not a security decision, so Escape and backdrop
 * click dismiss it and the input receives focus on open.
 */
export function AliasSheet({
  app,
  device,
  onClose,
}: {
  app: NeloaState;
  device: TrustedDevice | null;
  onClose: () => void;
}) {
  const [alias, setAlias] = useState("");
  const [error, setError] = useState("");

  useEffect(() => {
    setAlias(device?.alias?.trim() ?? "");
    setError("");
  }, [device]);

  if (!device || app.pairing || app.fileOffers.length > 0) return null;

  const busy = app.busyAction === "alias";
  const originalAlias = device.alias?.trim() ?? "";

  const handleSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const normalized = alias.trim();
    setError("");
    if ([...normalized].length > 32) {
      setError("设备备注最多 32 个字符");
      return;
    }
    if (/\p{Cc}/u.test(normalized)) {
      setError("设备备注不能包含控制字符");
      return;
    }
    try {
      await app.renameTrustedDevice(device.id, normalized);
      onClose();
    } catch (err) {
      setError(errorMessage(err));
    }
  };

  return (
    <Sheet
      labelledBy="alias-sheet-title"
      className="sheet-alias"
      onDismiss={busy ? undefined : onClose}
    >
      <div className="sheet-head">
        <DeviceAvatar platform={device.platform} size={42} />
        <div>
          <h2 id="alias-sheet-title">设备备注</h2>
          <p>{device.name} · {platformLabel(device.platform)}</p>
        </div>
      </div>

      <form
        className="alias-form"
        aria-busy={busy}
        onSubmit={(event) => void handleSubmit(event)}
      >
        <label className="setting-field">
          <span>在这台设备上显示为</span>
          <input
            data-autofocus
            value={alias}
            autoComplete="off"
            maxLength={32}
            placeholder={device.name}
            aria-describedby="alias-sheet-hint"
            aria-invalid={Boolean(error)}
            onChange={(event) => {
              setAlias(event.target.value);
              setError("");
            }}
          />
          <small id="alias-sheet-hint">设备离线时也可以修改；备注只保存在本机。</small>
          {error && (
            <small className="setting-field-error" role="alert">{error}</small>
          )}
        </label>

        {originalAlias && (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="alias-reset"
            disabled={busy || alias.length === 0}
            onClick={() => {
              setAlias("");
              setError("");
            }}
          >
            恢复原名称
          </Button>
        )}

        <div className="sheet-actions">
          <Button type="button" disabled={busy} onClick={onClose}>
            取消
          </Button>
          <Button
            type="submit"
            variant="primary"
            disabled={busy || alias.trim() === originalAlias}
          >
            {busy ? "保存中…" : "保存备注"}
          </Button>
        </div>
      </form>
    </Sheet>
  );
}
