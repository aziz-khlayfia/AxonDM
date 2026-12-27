import { Copy, FolderOpen, Trash2, X } from "lucide-react";
import {
  createdAt, displayName, DownloadItem, DownloadPart, hostOf, isActive, progressPercent,
} from "../models";
import { friendlyError } from "../errors";
import { bytes, formatDate, formatEta, percentage, speedStr, t } from "../i18n";
import { ItemHandlers, PrimaryAction, ProgressBar, StatusLabel } from "./DownloadList";

function SpeedGraph({ speeds }: { speeds: number[] }) {
  if (speeds.length < 2) return <p className="hint">{t("details.collecting")}</p>;
  const peak = Math.max(...speeds, 1);
  const width = speeds.length - 1;
  const points = speeds.map((speed, index) => `${index},${38 - (speed / peak) * 34}`).join(" ");
  const caption = t("details.graph", { count: speeds.length, speed: speedStr(peak) });
  return (
    <figure className="graph">
      <svg viewBox={`0 0 ${width} 40`} preserveAspectRatio="none" role="img" aria-label={caption}>
        <polygon points={`0,40 ${points} ${width},40`} />
        <polyline points={points} vectorEffect="non-scaling-stroke" />
      </svg>
      <figcaption>{caption}</figcaption>
    </figure>
  );
}

const partPercent = (part: DownloadPart) =>
  part.end > part.start ? ((part.written - part.start) / (part.end - part.start)) * 100 : 100;

function partState(part: DownloadPart, running: boolean) {
  if (part.written >= part.end) return { label: t("parts.stateDone"), tone: "ok" };
  if (part.active && running) return { label: t("parts.stateReceiving"), tone: "accent" };
  return { label: running ? t("parts.stateWaiting") : t("parts.stateStopped"), tone: "neutral" };
}

/** The video and the sound may be separate files, which are joined at the end. */
function Parts({ parts, running }: { parts: DownloadPart[]; running: boolean }) {
  const tracks = [
    { title: t("parts.title"), parts: parts.filter((part) => !part.track) },
    { title: t("parts.video"), parts: parts.filter((part) => part.track === "video") },
    { title: t("parts.audio"), parts: parts.filter((part) => part.track === "audio") },
  ];
  return tracks
    .filter((track) => track.parts.length)
    .map((track) => <Track key={track.title} {...track} running={running} />);
}

function Track({ title, parts, running }: { title: string; parts: DownloadPart[]; running: boolean }) {
  const done = parts.filter((part) => part.written >= part.end).length;
  const inFileOrder = [...parts].sort((a, b) => a.start - b.start);
  return (
    <section>
      <h3>{title} <small>{t("parts.done", { done, total: parts.length })}</small></h3>
      <div className="part-map" role="img" aria-label={t("parts.map")}>
        {inFileOrder.map((part) => (
          <span key={part.number} title={t("parts.part", { number: part.number })} style={{ flexGrow: part.end - part.start }}>
            <i className={`tone-${partState(part, running).tone}`} style={{ width: `${partPercent(part)}%` }} />
          </span>
        ))}
      </div>
      <ol className="parts">
        {parts.map((part) => {
          const { label, tone } = partState(part, running);
          const percent = Math.floor(partPercent(part));
          return (
            <li key={part.number} className={`tone-${tone}`}>
              <b>{part.number}</b>
              <div className="progress" role="progressbar" aria-label={t("parts.part", { number: part.number })} aria-valuenow={percent}>
                <i style={{ width: `${percent}%` }} />
              </div>
              <span>{percentage(percent)}</span>
              <small>{bytes(part.end - part.start)}</small>
              <small className="part-state">{label}</small>
            </li>
          );
        })}
      </ol>
    </section>
  );
}

type DetailsPanelProps = ItemHandlers & {
  item: DownloadItem;
  parts: DownloadPart[];
  speeds: number[];
  onCopy: (text: string) => void;
  onClose: () => void;
};

export function DetailsPanel({ item, parts, speeds, onCopy, onClose, ...handlers }: DetailsPanelProps) {
  const percent = progressPercent(item);
  const running = item.status === "Downloading";
  const done = item.status === "Completed";
  const facts: Array<[string, string]> = [
    [t("details.size"), item.total ? bytes(item.total) : done ? bytes(item.downloaded) : t("details.unknown")],
    ...(done || !item.downloaded ? [] : ([[t("details.downloaded"), bytes(item.downloaded)]] as Array<[string, string]>)),
    [t("details.source"), hostOf(item.url)],
    [t("details.savedTo"), item.path ?? ""],
    ...(!done && item.temp_path ? ([[t("details.partsIn"), item.temp_path]] as Array<[string, string]>) : []),
    [t("details.added"), formatDate(createdAt(item)) || t("details.unknown")],
  ];
  return (
    <aside className="details" aria-label={t("details.label")}>
      <header>
        <StatusLabel status={item.status} />
        <button className="icon-button" aria-label={t("details.close")} onClick={onClose}><X /></button>
      </header>
      <h2 className="literal">{displayName(item.name)}</h2>

      {(isActive(item.status) || (!done && item.downloaded > 0)) && (
        <section>
          <div className="big-progress">
            <b>{percent === undefined ? bytes(item.downloaded) : percentage(Math.floor(percent))}</b>
            {running && <span>{item.joining ? t("row.joining") : <>{speedStr(item.speed)}<br />{formatEta(item.eta)}</>}</span>}
          </div>
          <ProgressBar item={item} />
        </section>
      )}

      {item.status === "Failed" && (
        <div className="notice tone-danger" role="alert">
          <b>{t("details.wrong")}</b>
          <p>{friendlyError(item.error) || t("details.unknownReason")}</p>
        </div>
      )}

      <div className="button-row">
        {(!isActive(item.status) || running || item.status === "Queued") && <PrimaryAction item={item} labelled {...handlers} />}
        <button className="button" onClick={() => handlers.onOpenFolder(item)}><FolderOpen />{t("details.folder")}</button>
        {!isActive(item.status) && (
          <button className="icon-button danger" title={t("action.remove")} aria-label={t("row.actionFor", { action: t("action.remove"), name: displayName(item.name) })} onClick={() => handlers.onRemove([item.id])}><Trash2 /></button>
        )}
      </div>

      {running && <section><h3>{t("details.speed")}</h3><SpeedGraph speeds={speeds} /></section>}
      {!done && parts.length > 0 && <Parts parts={parts} running={running} />}
      {!done && !parts.length && item.fragments && (
        <section>
          <h3>{t("parts.title")} <small>{t("parts.done", { done: item.fragments[0], total: item.fragments[1] })}</small></h3>
          <p className="hint">{t("parts.fragments")}</p>
        </section>
      )}

      <section>
        <h3>{t("details.title")}</h3>
        <dl>{facts.map(([term, value]) => <div key={term}><dt>{term}</dt><dd className="literal" title={value}>{value}</dd></div>)}</dl>
        <button className="button quiet" onClick={() => onCopy(item.url)}><Copy />{t("action.copyLink")}</button>
      </section>
    </aside>
  );
}
