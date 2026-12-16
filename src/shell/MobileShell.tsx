import { useEffect, useState } from "react";

import type { NeloaState } from "../lib/useNeloa";
import { Icon } from "../ui/icons";
import { StatusDot, cx } from "../ui/kit";
import { Overlays } from "../ui/overlays";
import { CurrentView, TABS } from "../views";

/**
 * Same views, same state — only the frame changes: a safe-area header instead
 * of a title bar, and a bottom tab bar instead of a tab strip. There are no
 * window controls, because there is no window.
 */
export function MobileShell({ app }: { app: NeloaState }) {
  const [refreshing, setRefreshing] = useState(false);

  useEffect(() => {
    if (!refreshing) return;
    const timer = window.setTimeout(() => setRefreshing(false), 650);
    return () => window.clearTimeout(timer);
  }, [refreshing]);

  // The device page already counts online peers, so the header describes this
  // device's own reachability instead of repeating that number.
  const presence = app.discovery.error
    ? "发现服务异常"
    : !app.discovery.active
      ? "正在启动"
      : app.relay.connected
        ? "可被附近设备发现 · 中继已连接"
        : "可被附近设备发现";
  const activeTransfers = app.transfers.length;

  return (
    <div className={cx("app", "shell-mobile", `platform-${app.platform}`)}>
      <a className="skip-link" href="#main">
        跳到主要内容
      </a>

      <header className="mobile-header">
        <button
          type="button"
          className="mobile-header-me"
          aria-label={`${app.deviceName}，${presence}，点击打开设置`}
          onClick={() => app.setView("settings")}
        >
          <span className="row-body">
            <strong className="truncate">{app.deviceName}</strong>
            <span className="truncate">
              <StatusDot tone={app.discovery.error ? "danger" : app.discovery.active ? "ok" : "warn"} />
              {presence}
            </span>
          </span>
        </button>
        {app.view === "radar" && (
          <button
            type="button"
            className="icon-btn"
            aria-label="重新查找设备"
            title="重新查找设备"
            onClick={() => {
              setRefreshing(true);
              void app.refreshDiscovery(true);
            }}
          >
            <Icon className={refreshing ? "spin" : undefined} name="scan" />
          </button>
        )}
      </header>

      <main className="content" id="main" tabIndex={-1}>
        <CurrentView app={app} />
      </main>

      <nav className="tabbar" aria-label="主导航">
        {TABS.map((tab) => (
          <button
            key={tab.id}
            type="button"
            className={cx("tabbar-item", app.view === tab.id && "active")}
            aria-current={app.view === tab.id ? "page" : undefined}
            onClick={() => app.setView(tab.id)}
          >
            <span className="tabbar-icon-wrap">
              <Icon name={tab.icon} size={21} />
              {tab.id === "history" && activeTransfers > 0 && (
                <span className="tabbar-badge" aria-label={`${activeTransfers} 个传输进行中`}>
                  {activeTransfers}
                </span>
              )}
            </span>
            <span>{tab.short}</span>
          </button>
        ))}
      </nav>

      <Overlays app={app} />
    </div>
  );
}
