import { ReactNode, useEffect, useRef } from "react";
import {
  ChevronsUp, FileInput, FolderInput, FolderOpen, MoreHorizontal, Pause, Play, RotateCw, Trash2, X,
} from "lucide-react";
import {
  canPause, canResume, createdAt, displayName, DownloadAction, DownloadItem, hostOf, isActive, progressPercent,
  resumeLabel, statusTone,
} from "../models";
import { friendlyError } from "../errors";
import { bytes, formatDate, formatEta, nameOf, speedStr, t } from "../i18n";
import { categoryIcons } from "./Sidebar";

export function StatusLabel({ status }: { status: string }) {
  return <span className={`status tone-${statusTone(status)}`}>{nameOf("status", status)}</span>;
}

export function ProgressBar({ item }: { item: DownloadItem }) {
  const percent = progressPercent(item);
  // An empty bar on a stopped download says nothing.
  if (!percent && !isActive(item.status)) return null;
  return (
    <div
      // A new element per state keeps the animated width from bleeding into the next one.
      key={String(percent === undefined)}
      className={`progress tone-${statusTone(item.status)} ${percent === undefined && isActive(item.status) ? "indeterminate" : ""}`}
      role="progressbar"
      aria-label={t("row.progress", { name: displayName(item.name) })}
      aria-valuenow={percent === undefined ? undefined : Math.round(percent)}
    >
      <i style={{ width: `${percent ?? 0}%` }} />
    </div>
  );
}

export type ItemHandlers = {
  onAction: (id: string, action: DownloadAction) => void;
  onOpen: (item: DownloadItem) => void;
  onOpenFolder: (item: DownloadItem) => void;
  onMove: (id: string) => void;
  onRemove: (ids: string[]) => void;
};

/** The one action most likely to be wanted next. */
export function PrimaryAction({ item, onAction, onOpen, labelled }: ItemHandlers & { item: DownloadItem; labelled?: boolean }) {
  const [label, icon, run]: [string, ReactNode, () => void] = canPause(item.status)
    ? [t("action.pause"), <Pause />, () => onAction(item.id, "pause")]
    : canResume(item.status)
      ? [
          resumeLabel(item.status),
          item.status === "Failed" ? <RotateCw /> : <Play />,
          () => onAction(item.id, "resume"),
        ]
      : [t("action.open"), <FileInput />, () => onOpen(item)];
  const busy = isActive(item.status) && !canPause(item.status);
  return (
    <button
      className={labelled ? "button primary" : "icon-button"}
      disabled={busy}
      title={labelled ? undefined : label}
      aria-label={t("row.actionFor", { action: label, name: displayName(item.name) })}
      onClick={(event) => {
        event.stopPropagation();
        run();
      }}
    >
      {icon}
      {labelled && label}
    </button>
  );
}

function summary(item: DownloadItem) {
  if (item.status === "Completed") return bytes(item.total || item.downloaded);
  if (item.status === "Failed") return friendlyError(item.error) || t("row.failed");
  if (item.joining) return t("row.joining");
  if (item.status === "Queued") return t("row.queued");
  const size = item.total ? t("row.sizeOf", { done: bytes(item.downloaded), total: bytes(item.total) }) : bytes(item.downloaded);
  if (item.downloaded || item.total) return size;
  return isActive(item.status) ? t("row.connecting") : "";
}

type RowProps = ItemHandlers & {
  item: DownloadItem;
  selected: boolean;
  current: boolean;
  menuOpen: boolean;
  onMenu: (open: boolean) => void;
  onToggle: () => void;
  onShow: () => void;
};

function DownloadRow({ item, selected, current, menuOpen, onMenu, onToggle, onShow, ...handlers }: RowProps) {
  const name = displayName(item.name);
  const Icon = categoryIcons[item.category] ?? categoryIcons.Other;
  const running = item.status === "Downloading";
  const done = item.status === "Completed";
  const menuItem = (label: string, icon: ReactNode, run: () => void, danger = false) => (
    <button role="menuitem" className={danger ? "danger" : ""} onClick={() => { onMenu(false); run(); }}>
      {icon}{label}
    </button>
  );
  return (
    <li
      className="row"
      data-current={current || undefined}
      data-selected={selected || undefined}
      onClick={onShow}
      onDoubleClick={() => done && handlers.onOpen(item)}
    >
      <input
        type="checkbox"
        aria-label={t("row.select", { name })}
        checked={selected}
        onClick={(event) => event.stopPropagation()}
        onDoubleClick={(event) => event.stopPropagation()}
        onChange={onToggle}
      />
      <span className={`file-icon category-${item.category.toLowerCase()}`}><Icon /></span>
      <div className="row-name">
        <button className="link-button literal" title={name} aria-expanded={current} onClick={(event) => { event.stopPropagation(); onShow(); }}>
          {name}
        </button>
        <small className="literal">{hostOf(item.url)}</small>
      </div>
      <div className="row-state">
        <div className="row-state-line">
          <StatusLabel status={item.status} />
          <span title={item.error}>{summary(item)}</span>
        </div>
        {!done && item.status !== "Cancelled" && <ProgressBar item={item} />}
      </div>
      <div className="row-rate">
        {running ? <><b>{speedStr(item.speed)}</b><small>{formatEta(item.eta)}</small></> : <small>{formatDate(createdAt(item))}</small>}
      </div>
      <div className="row-actions" onClick={(event) => event.stopPropagation()} onDoubleClick={(event) => event.stopPropagation()}>
        <PrimaryAction item={item} {...handlers} />
        <div className="menu">
          <button className="icon-button" aria-label={t("row.more", { name })} aria-haspopup="menu" aria-expanded={menuOpen} onClick={() => onMenu(!menuOpen)}>
            <MoreHorizontal />
          </button>
          {menuOpen && (
            <div className="menu-list" role="menu">
              {item.status === "Queued" && menuItem(t("action.startNext"), <ChevronsUp />, () => handlers.onAction(item.id, "prioritize"))}
              {menuItem(t("action.openFolder"), <FolderOpen />, () => handlers.onOpenFolder(item))}
              {!isActive(item.status) && menuItem(t("action.move"), <FolderInput />, () => handlers.onMove(item.id))}
              {(isActive(item.status) || item.status === "Paused") && menuItem(t("action.stop"), <X />, () => handlers.onAction(item.id, "stop"), true)}
              {!isActive(item.status) && menuItem(t("action.remove"), <Trash2 />, () => handlers.onRemove([item.id]), true)}
            </div>
          )}
        </div>
      </div>
    </li>
  );
}

type DownloadListProps = ItemHandlers & {
  items: DownloadItem[];
  view: "list" | "grid";
  selectedIds: Set<string>;
  currentId: string | null;
  menuId: string | null;
  onMenu: (id: string | null) => void;
  onToggle: (id: string) => void;
  onShow: (id: string) => void;
  empty: ReactNode;
};

export function DownloadList({ items, view, selectedIds, currentId, menuId, onMenu, onToggle, onShow, empty, ...handlers }: DownloadListProps) {
  const list = useRef<HTMLUListElement>(null);
  useEffect(() => {
    if (!menuId) return;
    const menu = list.current?.querySelector(".menu-list");
    menu?.querySelector("button")?.focus();
    const close = (event: Event) => {
      const inside = event.target instanceof Element && event.target.closest(".menu");
      if (event instanceof KeyboardEvent ? event.key === "Escape" : !inside) onMenu(null);
    };
    document.addEventListener("pointerdown", close);
    document.addEventListener("keydown", close);
    return () => {
      document.removeEventListener("pointerdown", close);
      document.removeEventListener("keydown", close);
    };
  }, [menuId, onMenu]);

  if (!items.length) return <div className="empty">{empty}</div>;
  return (
    <ul className={`list ${view}`} ref={list} aria-label={t("nav.label")}>
      {items.map((item) => (
        <DownloadRow
          key={item.id}
          item={item}
          selected={selectedIds.has(item.id)}
          current={currentId === item.id}
          menuOpen={menuId === item.id}
          onMenu={(open) => onMenu(open ? item.id : null)}
          onToggle={() => onToggle(item.id)}
          onShow={() => onShow(item.id)}
          {...handlers}
        />
      ))}
    </ul>
  );
}
