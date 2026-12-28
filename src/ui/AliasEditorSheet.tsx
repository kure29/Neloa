import { useState, type FormEvent } from "react";

import { errorMessage, platformLabel } from "../lib/format";
import type { NeloaState } from "../lib/useNeloa";
import type { TrustedDevice } from "../types";
import { Button, DeviceAvatar, Sheet } from "./kit";

export function AliasEditorSheet({
  app,
  device,
  onClose,
}: {
  app: NeloaState;
  device: TrustedDevice;
  onClose: () => void;
}) {
  const [alias, setAlias] = useState(device.alias?.trim() ?? "");
  const [error, setError] = useState("");
  const busy = app.busyAction === "alias";

  const handleDismiss = () => {
    if (!busy) onClose();
  };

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
    <Sheet labelledBy="alias-sheet-title" className="sheet-alias" onDismiss={handleDismiss}>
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
            data-autofocus=""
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
        {device.alias?.trim() && (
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
          <Button type="button" disabled={busy} onClick={handleDismiss}>
            取消
          </Button>
          <Button
            type="submit"
            variant="primary"
            disabled={busy || alias.trim() === (device.alias?.trim() ?? "")}
          >
            {busy ? "保存中…" : "保存备注"}
          </Button>
        </div>
      </form>
    </Sheet>
  );
}
