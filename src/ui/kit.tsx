import {
  createContext,
  useContext,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type ButtonHTMLAttributes,
  type ReactNode,
} from "react";

import type { TransferStore } from "../lib/transferStore";
import type { Shell } from "../types";
import { Icon, deviceIcon, type IconName } from "./icons";

const ShellContext = createContext<Shell>("desktop");
export const ShellProvider = ShellContext.Provider;
export const useShell = () => useContext(ShellContext);

export type Tone = "neutral" | "ok" | "warn" | "danger" | "relay";

/* ---------- buttons ---------- */

interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: "primary" | "secondary" | "danger" | "ghost";
  size?: "md" | "sm";
}

export function Button({ variant = "secondary", size = "md", className, ...rest }: ButtonProps) {
  return <button className={cx("btn", `btn-${variant}`, `btn-${size}`, className)} {...rest} />;
}

export function IconButton({
  icon,
  label,
  className,
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { icon: IconName; label: string }) {
  return (
    <button className={cx("icon-btn", className)} aria-label={label} title={label} {...rest}>
      <Icon name={icon} />
    </button>
  );
}

export function DiscoveryRefresh({ refresh, className }: {
  refresh: (announce: boolean) => Promise<void>;
  className?: string;
}) {
  const [busy, setBusy] = useState(false);
  return (
    <IconButton
      icon="scan"
      label="重新查找设备"
      className={cx(className, busy && "refreshing")}
      disabled={busy}
      onClick={async () => {
        setBusy(true);
        try {
          await Promise.all([refresh(true), new Promise(resolve => setTimeout(resolve, 500))]);
        } finally {
          setBusy(false);
        }
      }}
    />
  );
}

/* ---------- state indicators ---------- */

export function TransferCount({ store }: { store: TransferStore }) {
  const count = useSyncExternalStore(store.subscribe, store.getCount);
  const mobile = useShell() === "mobile";
  if (!count) return null;
  return (
    <span className={mobile ? "tabbar-badge" : "sidebar-nav-badge"} aria-label={`${count} 个传输进行中`}>
      {mobile && count > 99 ? "99+" : count}
    </span>
  );
}

export function Badge({ tone = "neutral", children }: { tone?: Tone; children: ReactNode }) {
  return <span className={cx("badge", `tone-${tone}`)}>{children}</span>;
}

export function StatusDot({ tone = "neutral", className }: { tone?: Tone; className?: string }) {
  return <span className={cx("status-dot", `tone-${tone}`, className)} aria-hidden="true" />;
}

export function Switch({
  checked,
  onChange,
  label,
  disabled,
}: {
  checked: boolean;
  onChange: () => void;
  label: string;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      className={cx("switch", checked && "on")}
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={onChange}
    >
      <span className="switch-knob" />
    </button>
  );
}

/* ---------- structure ---------- */

export function SectionTitle({
  title,
  meta,
  action,
}: {
  title: string;
  meta?: ReactNode;
  action?: ReactNode;
}) {
  return (
    <div className="section-title">
      <h2>{title}</h2>
      {meta !== undefined && <span className="section-meta">{meta}</span>}
      {action}
    </div>
  );
}

/**
 * The heading every view opens with, so the three tabs share one title size,
 * one subtitle line and one place for a view-level action.
 */
export function PageHeader({
  id,
  title,
  subtitle,
  aside,
}: {
  id?: string;
  title: string;
  subtitle?: ReactNode;
  aside?: ReactNode;
}) {
  return (
    <header className="page-header">
      <div className="page-header-copy">
        <h1 id={id}>{title}</h1>
        {subtitle !== undefined && <p>{subtitle}</p>}
      </div>
      {aside}
    </header>
  );
}

/** The app icon, drawn inline so it follows the window's scale and theme. */
export function BrandMark({ size = 20 }: { size?: number }) {
  return (
    <svg
      className="brand-mark"
      width={size}
      height={size}
      viewBox="0 0 512 512"
      aria-hidden="true"
      focusable="false"
    >
      <rect width="512" height="512" rx="120" fill="#FFFFFF" />
      <circle cx="196" cy="256" r="112" fill="#0A7CFF" />
      <circle cx="316" cy="256" r="112" fill="#8EC3FF" />
      <path d="M256 161.4A112 112 0 0 1 256 350.6A112 112 0 0 1 256 161.4z" fill="#0050C8" />
    </svg>
  );
}

export function Card({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cx("card", className)}>{children}</div>;
}

export function EmptyState({
  icon,
  title,
  description,
  children,
}: {
  children?: ReactNode;
  icon: IconName;
  title: string;
  description: string;
}) {
  return (
    <div className="empty-state">
      <span className="empty-state-icon">
        <Icon name={icon} size={22} />
      </span>
      <strong>{title}</strong>
      <p>{description}</p>
      {children}
    </div>
  );
}

/**
 * A rounded device tile. `online`, `trusted` and `incompatible` are drawn as
 * small marks on the corner rather than by recolouring the whole tile, so the
 * device stays recognisable in every state.
 */
export function DeviceAvatar({
  platform,
  size = 44,
  online,
  trusted,
  incompatible,
}: {
  platform: string;
  size?: number;
  online?: boolean;
  trusted?: boolean;
  incompatible?: boolean;
}) {
  const normalizedPlatform = platform.toLowerCase();
  const platformClass = [
    "macos",
    "ios",
    "windows",
    "android",
    "linux",
    "debian",
    "ubuntu",
    "fedora",
    "arch",
    "manjaro",
    "opensuse",
    "linuxmint",
    "redhat",
  ].includes(normalizedPlatform)
    ? `platform-${normalizedPlatform}`
    : "platform-other";

  return (
    <span
      className={cx(
        "device-avatar",
        platformClass,
        incompatible && "incompatible",
        trusted && "trusted",
      )}
      style={{ width: size, height: size }}
    >
      <Icon name={deviceIcon(platform)} size={Math.round(size * 0.48)} />
      {online && <i className="device-online" aria-hidden="true" />}
      {trusted && (
        <i className="device-trusted" aria-hidden="true">
          <Icon name="check" size={10} />
        </i>
      )}
      {incompatible && (
        <i className="device-incompatible" aria-hidden="true">
          <Icon name="alert" size={10} />
        </i>
      )}
    </span>
  );
}

/**
 * Modal surface. Centred dialog on desktop, bottom sheet on mobile — same
 * markup, same children, so the pairing and file-offer flows have one
 * implementation across all three platforms.
 *
 * Security-decision sheets omit `onDismiss` so they must be answered
 * explicitly; form sheets (such as alias editing) pass `onDismiss` to allow
 * Escape and backdrop dismissal.
 */
export function Sheet({
  labelledBy,
  className,
  onDismiss,
  children,
}: {
  labelledBy: string;
  className?: string;
  onDismiss?: () => void;
  children: ReactNode;
}) {
  const shell = useShell();
  const cardRef = useRef<HTMLDivElement>(null);
  const dismissRef = useRef(onDismiss);
  dismissRef.current = onDismiss;

  useLayoutEffect(() => {
    const card = cardRef.current;
    if (!card) return;

    const previousFocus = document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null;
    const scrim = card.parentElement;
    const appRoot = scrim?.closest(".app");
    const background: HTMLElement[] = [];
    let modalBranch = scrim;
    while (appRoot && modalBranch && modalBranch !== appRoot) {
      const parent = modalBranch.parentElement;
      if (!parent) break;
      background.push(...Array.from(parent.children).filter(
        (element): element is HTMLElement => (
          element instanceof HTMLElement && element !== modalBranch
        ),
      ));
      modalBranch = parent;
    }
    const previousInert = background.map((element) => element.inert);

    background.forEach((element) => {
      element.inert = true;
    });
    const autoFocusTarget = card.querySelector<HTMLElement>("[data-autofocus]:not(:disabled)");
    (autoFocusTarget ?? card).focus();

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && dismissRef.current) {
        event.preventDefault();
        event.stopPropagation();
        dismissRef.current();
        return;
      }
      if (event.key !== "Tab") return;
      const focusable = Array.from(card.querySelectorAll<HTMLElement>(
        "button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), a[href], [tabindex]:not([tabindex='-1'])",
      )).filter((element) => !element.inert && element.getAttribute("aria-hidden") !== "true");

      if (focusable.length === 0) {
        event.preventDefault();
        card.focus();
        return;
      }

      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;
      if (event.shiftKey && (active === first || active === card || !card.contains(active))) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus();
      }
    };

    card.addEventListener("keydown", handleKeyDown);
    return () => {
      card.removeEventListener("keydown", handleKeyDown);
      background.forEach((element, index) => {
        element.inert = previousInert[index];
      });
      const restoreTarget = previousFocus && previousFocus !== document.body && previousFocus.isConnected
        ? previousFocus
        : appRoot?.querySelector<HTMLElement>("#main");
      restoreTarget?.focus();
    };
  }, []);

  return (
    <div
      className={cx("scrim", shell === "mobile" && "scrim-bottom")}
      onClick={(event) => {
        if (onDismiss && event.target === event.currentTarget) onDismiss();
      }}
    >
      <div
        ref={cardRef}
        className={cx("sheet", className)}
        role="dialog"
        aria-modal="true"
        aria-labelledby={labelledBy}
        tabIndex={-1}
      >
        {shell === "mobile" && <span className="sheet-grip" aria-hidden="true" />}
        {children}
      </div>
    </div>
  );
}

export function cx(...values: Array<string | false | null | undefined>): string {
  return values.filter(Boolean).join(" ");
}
