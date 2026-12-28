import { memo, useEffect, useState } from "react";

import { TRANSFER_STATUS_LABELS, createTimeFormatter } from "../lib/format";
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
  const groups = groupHistoryByDay(app.history, filter, undefined, query);
  // Share one formatter across rows while picking up time zone changes on re-render.
  const formatTime = createTimeFormatter();
  const counts: Record<HistoryFilter, number> = {
    all: app.history.length,
    sent: app.history.filter((record) => record.direction === "sent").length,
    received: app.history.filter((record) => record.direction === "received").length,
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
            onClick={() => {
              if (!confirmClear) {
                setConfirmClear(true);
                return;
              }
              setConfirmClear(false);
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

          <label className="history-search">
            <Icon name="search" size={15} />
            <span className="sr-only">搜索传输记录</span>
            <input
              type="search"
              value={query}
              placeholder="搜索文件名、设备或状态"
              onChange={(event) => setQuery(event.target.value)}
            />
            {query && (
              <IconButton
                type="button"
                className="history-search-clear"
                icon="close"
                label="清除搜索"
                onClick={() => setQuery("")}
              />
            )}
          </label>
        </div>
      )}

      {app.history.length === 0 ? (
        <EmptyState
          icon="clock"
          title="还没有传输记录"
          description="与设备配对后发送文件，记录会出现在这里。"
        >
          <Button size="sm" onClick={() => app.setView("radar")}>前往设备页</Button>
        </EmptyState>
      ) : groups.length === 0 ? (
        <div className="card-empty">
          {query.trim() ? (
            <>
              <p>没有找到与“{query.trim()}”匹配的记录。</p>
              <Button variant="ghost" size="sm" onClick={() => setQuery("")}>
                清除搜索条件
              </Button>
            </>
          ) : (
            <p>{filter === "sent" ? "还没有发送过文件。" : "还没有接收过文件。"}</p>
          )}
        </div>
      ) : groups.map((group) => (
        <section className="record-group" key={group.key} aria-labelledby={`history-day-${group.key}`}>
          <h2 className="record-group-title" id={`history-day-${group.key}`}>
            {group.label}
            <span>{group.records.length} 条</span>
          </h2>
          <ul className="record-list">
            {group.records.map(record => (
              <HistoryRow
                key={record.id}
                record={record}
                time={formatTime(record.atMs)}
                shell={app.shell}
                retryTransfer={app.retryTransfer}
                revealHistoryItem={app.revealHistoryItem}
                removeHistoryRecord={app.removeHistoryRecord}
              />
            ))}
          </ul>
        </section>
      ))}
    </div>
  );
}

type HistoryRowProps = Pick<NeloaState, "shell" | "retryTransfer" | "revealHistoryItem" | "removeHistoryRecord"> & {
  record: TransferRecord;
  time: string;
};

const HistoryRow = memo(function HistoryRow({
  record, time, shell, retryTransfer, revealHistoryItem, removeHistoryRecord,
}: HistoryRowProps) {
  const detailLine = `${time} · ${record.direction === "sent" ? "发给" : "来自"} ${record.peer} · ${record.detail}`;
  const retryable = record.kind === "file"
    && record.status
    && record.status !== "completed"
    && record.direction === "sent"
    && Boolean(record.path);
  const revealable = shell === "desktop"
    && record.kind === "file"
    && record.status === "completed"
    && record.direction === "received"
    && Boolean(record.path);

  return (
    <li className="record">
      <span className={cx("record-direction", record.direction, record.status)}>
        <Icon name={record.direction === "sent" ? "sent" : "received"} />
      </span>
      <div className="record-body">
        <strong className="truncate" title={record.name}>{record.name}</strong>
        <span className="truncate" title={detailLine}>{detailLine}</span>
      </div>
      <div className="record-actions">
        {retryable && (
          <Button size="sm" onClick={() => retryTransfer(record)}>
            重试
          </Button>
        )}
        {revealable && (
          <Button
            size="sm"
            aria-label={`在文件管理器中显示 ${record.name}`}
            onClick={() => void revealHistoryItem(record)}
          >
            <Icon name="folder" size={14} />
            显示
          </Button>
        )}
        <Badge tone={statusTone(record)}>
          {record.kind === "file" && record.status
            ? TRANSFER_STATUS_LABELS[record.status]
            : "已加密"}
        </Badge>
        <IconButton
          icon="trash"
          className="record-delete"
          label={`删除 ${record.name} 的记录`}
          onClick={() => removeHistoryRecord(record.id)}
        />
      </div>
    </li>
  );
});
