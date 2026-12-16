import { useEffect, useMemo, useState } from "react";

import { TRANSFER_STATUS_LABELS, formatTime } from "../lib/format";
import { groupHistoryByDay, type HistoryFilter } from "../lib/historyGroups";
import type { NeloaState } from "../lib/useNeloa";
import type { TransferRecord } from "../types";
import { Icon } from "../ui/icons";
import { Badge, Button, EmptyState, IconButton, PageHeader, cx } from "../ui/kit";

function statusTone(record: TransferRecord) {
  if (record.kind !== "file" || !record.status) return "ok" as const;
  if (record.status === "completed") return "ok" as const;
  if (record.status === "failed") return "danger" as const;
  return "warn" as const;
}

const FILTERS: Array<{ id: HistoryFilter; label: string }> = [
  { id: "all", label: "全部" },
  { id: "sent", label: "发送" },
  { id: "received", label: "接收" },
];

export function HistoryView({ app }: { app: NeloaState }) {
  const [filter, setFilter] = useState<HistoryFilter>("all");
  const [query, setQuery] = useState("");
  const [confirmClear, setConfirmClear] = useState(false);

  const trimmedQuery = query.trim().toLowerCase();
  const matchingRecords = useMemo(() => {
    if (!trimmedQuery) return app.history;
    return app.history.filter((record) => (
      record.name.toLowerCase().includes(trimmedQuery)
      || record.peer.toLowerCase().includes(trimmedQuery)
    ));
  }, [app.history, trimmedQuery]);

  const groups = useMemo(
    () => groupHistoryByDay(matchingRecords, filter),
    [matchingRecords, filter],
  );

  const counts: Record<HistoryFilter, number> = {
    all: matchingRecords.length,
    sent: matchingRecords.filter((record) => record.direction === "sent").length,
    received: matchingRecords.filter((record) => record.direction === "received").length,
  };

  // Clearing is irreversible, so the first press only arms it for a moment.
  useEffect(() => {
    if (!confirmClear) return;
    const timer = window.setTimeout(() => setConfirmClear(false), 3000);
    return () => window.clearTimeout(timer);
  }, [confirmClear]);

  return (
    <div className="page">
      <PageHeader
        title="传输记录"
        subtitle={app.history.length > 0
          ? `共 ${app.history.length} 条，只保存在这台设备`
          : "记录只保存在这台设备"}
        aside={app.history.length > 0 ? (
          <Button
            variant={confirmClear ? "danger" : "ghost"}
            size="sm"
            className={cx(confirmClear && "btn-danger-armed")}
            onClick={() => {
              if (!confirmClear) {
                setConfirmClear(true);
                return;
              }
              setConfirmClear(false);
              setQuery("");
              app.clearHistory();
            }}
          >
            <Icon name="trash" size={14} />
            {confirmClear ? "再点一次清空全部" : "清空"}
          </Button>
        ) : undefined}
      />

      {app.history.length > 0 && (
        <div className="history-toolbar">
          <div className="segmented" role="group" aria-label="按方向筛选记录">
            {FILTERS.map((option) => (
              <button
                key={option.id}
                type="button"
                className={cx("segment", filter === option.id && "active")}
                aria-pressed={filter === option.id}
                onClick={() => setFilter(option.id)}
              >
                {option.label}
                <span className="segment-count">{counts[option.id]}</span>
              </button>
            ))}
          </div>

          <label className="search-field">
            <Icon className="search-field-icon" name="search" size={15} />
            <span className="sr-only">搜索文件名或设备名称</span>
            <input
              type="search"
              value={query}
              placeholder="搜索文件名或设备…"
              autoComplete="off"
              spellCheck={false}
              onChange={(event) => setQuery(event.target.value)}
            />
            {query && (
              <button
                type="button"
                className="icon-btn search-field-clear"
                aria-label="清除搜索"
                onClick={() => setQuery("")}
              >
                <Icon name="close" size={14} />
              </button>
            )}
          </label>
        </div>
      )}

      {app.history.length === 0 ? (
        <EmptyState
          icon="clock"
          title="还没有传输记录"
          description="与设备配对后发送文件，记录会出现在这里。"
          action={(
            <Button variant="primary" size="sm" onClick={() => app.setView("radar")}>
              前往设备页
            </Button>
          )}
        />
      ) : groups.length === 0 ? (
        <div className="card-empty">
          <p>
            {trimmedQuery
              ? `没有匹配“${query.trim()}”的记录。`
              : filter === "sent"
                ? "还没有发送过文件。"
                : "还没有接收过文件。"}
          </p>
          {trimmedQuery && (
            <Button size="sm" variant="ghost" onClick={() => setQuery("")}>
              清除搜索
            </Button>
          )}
        </div>
      ) : groups.map((group) => (
        <section className="record-group" key={group.key} aria-labelledby={`history-day-${group.key}`}>
          <h2 className="record-group-title" id={`history-day-${group.key}`}>
            {group.label}
            <span>{group.records.length} 条</span>
          </h2>
          <ul className="record-list">
            {group.records.map((record) => {
              const retryable = record.kind === "file"
                && record.status
                && record.status !== "completed"
                && record.direction === "sent"
                && Boolean(record.path);
              const revealable = app.shell === "desktop"
                && record.kind === "file"
                && record.status === "completed"
                && record.direction === "received"
                && Boolean(record.path);
              const tone = statusTone(record);
              const meta = `${formatTime(record.atMs)} · ${record.direction === "sent" ? "发给" : "来自"} ${record.peer} · ${record.detail}`;

              return (
                <li className="record" key={record.id}>
                  <span className={cx("record-direction", record.direction, tone !== "ok" && `tone-${tone}`)}>
                    <Icon name={record.direction === "sent" ? "sent" : "received"} />
                  </span>
                  <div className="record-body">
                    <strong className="truncate" title={record.name}>{record.name}</strong>
                    <span className="truncate" title={meta}>{meta}</span>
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
                    <Badge tone={tone}>
                      {record.kind === "file" && record.status
                        ? TRANSFER_STATUS_LABELS[record.status]
                        : "已加密"}
                    </Badge>
                    <IconButton
                      icon="trash"
                      className="record-delete"
                      label={`删除 ${record.name} 的记录`}
                      onClick={() => app.removeHistoryRecord(record.id)}
                    />
                  </div>
                </li>
              );
            })}
          </ul>
        </section>
      ))}
    </div>
  );
}
