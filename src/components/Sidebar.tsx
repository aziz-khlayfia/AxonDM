import {
  Archive, ArrowDownToLine, CircleCheck, CirclePause, File, FileText, Film, Inbox, Package, Settings2, Activity,
} from "lucide-react";
import { nameOf, t } from "../i18n";
import { categories } from "../models";
import { libraryFilters } from "../hooks/useDownloadFilters";

export const categoryIcons: Record<string, typeof File> = {
  Video: Film,
  Software: Package,
  Documents: FileText,
  Archives: Archive,
  Other: File,
};

const libraryIcons: Record<string, typeof File> = {
  All: Inbox,
  Active: Activity,
  Unfinished: CirclePause,
  Completed: CircleCheck,
};

type SidebarProps = {
  filter: string;
  counts: Record<string, number>;
  onFilter: (filter: string) => void;
  onSettings: () => void;
};

export function Sidebar({ filter, counts, onFilter, onSettings }: SidebarProps) {
  const group = (kind: "filter" | "category", label: string, names: string[], icons: Record<string, typeof File>) => (
    <div role="group" aria-label={label}>
      <h2>{label}</h2>
      {names.map((name) => {
        const Icon = icons[name];
        return (
          <button
            key={name}
            className="nav-item"
            title={nameOf(kind, name)}
            aria-current={filter === name ? "page" : undefined}
            onClick={() => onFilter(name)}
          >
            <Icon />
            <span>{nameOf(kind, name)}</span>
            {counts[name] > 0 && <small>{counts[name]}</small>}
          </button>
        );
      })}
    </div>
  );
  return (
    <nav className="sidebar" aria-label={t("nav.label")}>
      <div className="brand">
        <span className="brand-mark"><ArrowDownToLine /></span>
        AxonDM
      </div>
      {group("filter", t("nav.library"), libraryFilters, libraryIcons)}
      {group("category", t("nav.categories"), categories, categoryIcons)}
      <button className="nav-item settings" title={t("nav.settings")} onClick={onSettings}>
        <Settings2 />
        <span>{t("nav.settings")}</span>
      </button>
    </nav>
  );
}
