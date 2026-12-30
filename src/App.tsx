import { ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ArrowDownToLine, FolderInput, LayoutGrid, List, Pause, Play, Plus, Trash2, TriangleAlert, X } from "lucide-react";
import { CaptureDialog } from "./components/CaptureDialog";
import { DetailsPanel } from "./components/DetailsPanel";
import { AddDialog, ConflictDialog, NumberSelect, RemoveDialog, SettingsDialog } from "./components/Dialogs";
import { DownloadList } from "./components/DownloadList";
import { SearchBox } from "./components/SearchBox";
import { Select } from "./components/Select";
import { Sidebar } from "./components/Sidebar";
import { ToolsNotice } from "./components/ToolSetup";
import { UpdateNotice } from "./components/UpdateNotice";
import {
  canPause, categoryFolder, DownloadItem, FileCapture, findLinks, inferCategory, initialSettings, isActive, Settings,
  speedLimits, suggestedFilename, VideoCapture, videoCaptureFromUrl,
} from "./models";
import { friendlyError } from "./errors";
import { currentLanguage, rich, setLanguage, speedStr, t } from "./i18n";
import { sortOrders, useDownloadFilters } from "./hooks/useDownloadFilters";
import { Notify, useDownloads } from "./hooks/useDownloads";
import { useAppUpdate } from "./hooks/useAppUpdate";
import { useTools } from "./hooks/useTools";
import { useTransferDetails } from "./hooks/useTransferDetails";

type OpenDialog =
  | { type: "add"; text: string }
  | { type: "capture"; capture: VideoCapture }
  | { type: "remove"; ids: string[] }
  | { type: "settings" };

const modKey = navigator.userAgent.includes("Mac") ? "⌘" : "Ctrl+";

const isTyping = (target: EventTarget | null) =>
  target instanceof Element && !!target.closest("input:not([type=checkbox]), textarea, select, dialog");

function showWindow() {
  const main = getCurrentWindow();
  void main.unminimize().then(() => main.show()).then(() => main.setFocus()).catch(() => {});
}

function captureFromFile(data: FileCapture): VideoCapture {
  const name = suggestedFilename(data.url, data.filename);
  const mime = data.mime?.toLowerCase();
  const isVideo = mime?.startsWith("video/") || (!mime?.startsWith("audio/") && !!videoCaptureFromUrl(`https://file/${encodeURIComponent(name)}`));
  return {
    url: data.url,
    mediaUrl: data.url,
    sourceType: "direct",
    kind: isVideo ? "video" : "file",
    // Without a title the dialog looks the name up on the server.
    title: isVideo ? name.replace(/\.[^.]+$/, "") : data.filename && name,
  };
}

/** Apply the theme to the document, following the system while asked to. */
function useTheme(theme: Settings["theme"]) {
  useEffect(() => {
    const light = window.matchMedia("(prefers-color-scheme: light)");
    const apply = () => {
      document.documentElement.dataset.theme = theme === "system" ? (light.matches ? "light" : "dark") : theme;
    };
    apply();
    light.addEventListener("change", apply);
    return () => light.removeEventListener("change", apply);
  }, [theme]);
}

export default function App() {
  const [settings, setSettings] = useState(initialSettings);
  const applySettings = useCallback((saved: Settings) => {
    const next = { ...initialSettings, ...saved };
    setLanguage(next.language);
    setSettings(next);
    // The engine passes it on to the tray menu and to the browser extension.
    void invoke("announce_language", { language: currentLanguage(), open: t("tray.open"), quit: t("tray.quit") }).catch(() => {});
  }, []);
  const [notice, setNotice] = useState<{ message: string; tone?: string } | null>(null);
  const notify = useCallback<Notify>((message, tone) => setNotice({ message, tone }), []);
  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), notice.tone === "danger" ? 8000 : 4000);
    return () => window.clearTimeout(timer);
  }, [notice]);

  const [dialog, setDialog] = useState<OpenDialog | null>(null);
  const [view, setView] = useState<"list" | "grid">("list");
  const [currentId, setCurrentId] = useState<string | null>(null);
  const [menuId, setMenuId] = useState<string | null>(null);
  const [selection, setSelection] = useState<Set<string>>(new Set());
  const [toolsHidden, setToolsHidden] = useState(false);
  const search = useRef<HTMLInputElement>(null);

  const { items, conflictRequest, setConflictRequest, launchDownload, action, remove, move } = useDownloads({ onNotice: notify });
  const { filter, setFilter, query, setQuery, sortOrder, setSortOrder, visible, counts } = useDownloadFilters(items);
  const { parts, speeds } = useTransferDetails(items, currentId);
  useTheme(settings.theme);
  const tools = useTools();
  const appUpdate = useAppUpdate();
  const captureOff = tools.tools?.some((tool) => tool.name === "Browser capture" && !tool.ready);

  const current = items.find((item) => item.id === currentId);
  // Only what is on screen counts as selected, so hidden rows are never changed by accident.
  const selected = visible.filter((item) => selection.has(item.id));
  const pausable = items.filter((item) => canPause(item.status));
  const paused = items.filter((item) => ["Paused", "Interrupted"].includes(item.status));
  const totalSpeed = items.reduce((sum, item) => sum + (item.status === "Downloading" ? (item.speed ?? 0) : 0), 0);
  const running = items.filter((item) => item.status === "Downloading").length;
  const queued = items.filter((item) => item.status === "Queued").length;

  useEffect(() => {
    invoke<Settings>("get_settings")
      .then(applySettings)
      .catch((error) => notify(t("notice.loadSettings", { reason: friendlyError(error) }), "danger"));
  }, [notify, applySettings]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const key = event.key.toLowerCase();
      const command = event.ctrlKey || event.metaKey;
      // An open dialog keeps the keyboard to itself.
      if (document.querySelector("dialog[open]")) return;
      if (command && key === "n") {
        event.preventDefault();
        setDialog({ type: "add", text: "" });
      } else if (command && key === "k") {
        event.preventDefault();
        search.current?.focus();
      } else if (key === "escape" && !document.querySelector(".menu-list, .select-list")) {
        setCurrentId(null);
        setSelection(new Set());
      }
    };
    const onPaste = (event: ClipboardEvent) => {
      const text = event.clipboardData?.getData("text") ?? "";
      if (!isTyping(event.target) && findLinks(text).length) setDialog({ type: "add", text });
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("paste", onPaste);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("paste", onPaste);
    };
  }, []);

  // Captures sent by the browser extension.
  useEffect(() => {
    const open = (capture: VideoCapture) => {
      showWindow();
      setDialog({ type: "capture", capture });
    };
    const listeners = [
      listen<VideoCapture>("video-download", ({ payload }) => open({ ...payload, kind: "video" })),
      listen<string>("browser-download", ({ payload }) => {
        try {
          const data = JSON.parse(payload) as FileCapture;
          if (data.url) open(captureFromFile(data));
        } catch {
          notify(t("notice.unreadable"), "danger");
        }
      }),
    ];
    return () => listeners.forEach((listener) => void listener.then((stop) => stop()));
  }, [notify]);

  const browse = useCallback(async () => {
    try {
      return await invoke<string | null>("choose_download_directory", { title: t("field.folderDialog") });
    } catch (error) {
      notify(t("notice.chooseFolder", { reason: friendlyError(error) }), "danger");
      return null;
    }
  }, [notify]);

  const saveSettings = async (next: Settings) => {
    try {
      applySettings(await invoke<Settings>("save_settings", { settings: next }));
      return true;
    } catch (error) {
      notify(t("notice.saveSettings", { reason: friendlyError(error) }), "danger");
      return false;
    }
  };

  async function addLinks(links: string[], folder: string) {
    const [first] = links;
    if (links.length === 1) {
      const video = videoCaptureFromUrl(first);
      if (video) {
        setDialog({ type: "capture", capture: video });
        return;
      }
    }
    setDialog(null);
    for (const url of links) {
      const video = videoCaptureFromUrl(url);
      const directory = folder || categoryFolder(video ? "Video" : inferCategory(url), settings);
      // Nobody can answer a question per link, so a batch keeps both files on a conflict.
      const conflict = links.length > 1 ? "rename" : undefined;
      await launchDownload(video ? { ...video, kind: "video", directory } : { kind: "file", url, directory }, conflict);
    }
  }

  const openPath = (command: string) => (item: DownloadItem) =>
    void invoke(command, { id: item.id }).catch((error) => notify(friendlyError(error), "danger"));

  /** Asks for a folder first; false when the user cancels. */
  const moveTo = async (ids: string[]) => {
    const target = await browse();
    if (!target) return false;
    await move(ids, target);
    return true;
  };

  const handlers = {
    onAction: (id: string, kind: Parameters<typeof action>[1]) => void action(id, kind),
    onOpen: openPath("open_download_file"),
    onOpenFolder: openPath("open_download_folder"),
    onMove: (id: string) => void moveTo([id]),
    onRemove: (ids: string[]) => setDialog({ type: "remove", ids }),
  };

  const toggle = (id: string) =>
    setSelection((previous) => {
      const next = new Set(previous);
      if (!next.delete(id)) next.add(id);
      return next;
    });

  const otherView = t(view === "list" ? "toolbar.grid" : "toolbar.list");
  const removable = selected.filter((item) => !isActive(item.status));
  const empty: ReactNode = items.length ? (
    <>
      <h2>{t("empty.filterTitle")}</h2>
      <p>{query ? t("empty.noMatch", { query }) : t("empty.noneInGroup")}</p>
      <button className="button" onClick={() => { setQuery(""); setFilter("All"); }}>{t("empty.showAll")}</button>
    </>
  ) : (
    <>
      <span className="empty-mark"><ArrowDownToLine /></span>
      <h2>{t("empty.title")}</h2>
      <p>{t("empty.text", { keys: `${modKey}V` })}</p>
      <button className="button primary" onClick={() => setDialog({ type: "add", text: "" })}><Plus />{t("action.add")}</button>
    </>
  );

  return (
    <div className="shell" data-details={current ? "open" : undefined}>
      <Sidebar filter={filter} counts={counts} onFilter={setFilter} onSettings={() => setDialog({ type: "settings" })} />

      <main>
        <header className="toolbar">
          {selected.length ? (
            <>
              <b className="selection-count">{t("toolbar.selected", { count: selected.length })}</b>
              <button className="button quiet" onClick={() => setSelection(new Set(visible.map((item) => item.id)))}>{t("action.selectAll")}</button>
              <span className="spacer" />
              <button className="button" disabled={!removable.length} onClick={async () => {
                if (await moveTo(removable.map((item) => item.id))) setSelection(new Set());
              }}><FolderInput />{t("action.move")}</button>
              <button className="button danger" disabled={!removable.length} onClick={() => handlers.onRemove(removable.map((item) => item.id))}><Trash2 />{t("action.remove")}</button>
              <button className="icon-button" aria-label={t("toolbar.clearSelection")} title={t("toolbar.clearSelection")} onClick={() => setSelection(new Set())}><X /></button>
            </>
          ) : (
            <>
              <SearchBox inputRef={search} label={t("toolbar.search")} shortcut={modKey === "⌘" ? "⌘K" : "Ctrl K"} value={query} onChange={setQuery} />
              <Select label={t("toolbar.sort")} value={sortOrder} onChange={setSortOrder} options={sortOrders.map((order) => ({ value: order, label: t(`sort.${order}`) }))} />
              <button className="icon-button" aria-label={otherView} title={otherView} onClick={() => setView(view === "list" ? "grid" : "list")}>
                {view === "list" ? <LayoutGrid /> : <List />}
              </button>
              <span className="spacer" />
              <button className="button primary" title={`${modKey}N`} onClick={() => setDialog({ type: "add", text: "" })}><Plus />{t("action.add")}</button>
            </>
          )}
        </header>

        <div className="scroll">
          <UpdateNotice update={appUpdate} />
          {!toolsHidden && <ToolsNotice tools={tools} onDismiss={() => setToolsHidden(true)} />}
          <DownloadList
            items={visible}
            view={view}
            selectedIds={selection}
            currentId={currentId}
            menuId={menuId}
            onMenu={setMenuId}
            onToggle={toggle}
            onShow={(id) => setCurrentId((shown) => (shown === id ? null : id))}
            empty={empty}
            {...handlers}
          />
        </div>

        <footer className="statusbar">
          <span>
            {running ? rich("bar.running", { speed: <b>{speedStr(totalSpeed)}</b> }, running) : t("bar.idle")}
            {queued > 0 && ` · ${t("bar.waiting", { count: queued })}`}
          </span>
          {captureOff && (
            <button className="button quiet capture-off" title={t("bar.captureOff")} onClick={() => setDialog({ type: "settings" })}><TriangleAlert /><span>{t("bar.captureOff")}</span></button>
          )}
          <span className="spacer" />
          {pausable.length > 0 && <button className="button quiet" title={t("action.pauseAll")} onClick={() => pausable.forEach((item) => void action(item.id, "pause"))}><Pause /><span>{t("action.pauseAll")}</span></button>}
          {paused.length > 0 && <button className="button quiet" title={t("action.resumeAll")} onClick={() => paused.forEach((item) => void action(item.id, "resume"))}><Play /><span>{t("action.resumeAll")}</span></button>}
          <label>
            {t("settings.limit")}
            <NumberSelect value={settings.speed_limit} options={speedLimits()} onChange={(speed_limit) => void saveSettings({ ...settings, speed_limit })} />
          </label>
        </footer>
      </main>

      {current && (
        <DetailsPanel
          key={current.id}
          item={current}
          parts={parts}
          speeds={speeds}
          onClose={() => setCurrentId(null)}
          onCopy={(text) => void navigator.clipboard.writeText(text).then(() => notify(t("notice.linkCopied")), () => notify(t("notice.copyFailed"), "danger"))}
          {...handlers}
        />
      )}

      {conflictRequest ? (
        <ConflictDialog request={conflictRequest} onClose={() => setConflictRequest(null)} onChoose={(choice) => void launchDownload(conflictRequest, choice)} />
      ) : dialog?.type === "add" ? (
        <AddDialog initialText={dialog.text} onBrowse={browse} onClose={() => setDialog(null)} onSubmit={(links, folder) => void addLinks(links, folder)} />
      ) : dialog?.type === "capture" ? (
        <CaptureDialog
          key={`${dialog.capture.url}:${dialog.capture.captureId ?? ""}`}
          capture={dialog.capture}
          settings={settings}
          tools={tools}
          onBrowse={browse}
          onClose={() => setDialog(null)}
          onStart={(request) => {
            setDialog(null);
            void launchDownload(request);
          }}
        />
      ) : dialog?.type === "remove" ? (
        <RemoveDialog
          items={items.filter((item) => dialog.ids.includes(item.id))}
          onClose={() => setDialog(null)}
          onConfirm={(deleteFiles) => {
            setDialog(null);
            setSelection(new Set());
            void remove(dialog.ids, deleteFiles);
          }}
        />
      ) : dialog?.type === "settings" ? (
        <SettingsDialog
          settings={settings}
          tools={tools}
          appUpdate={appUpdate}
          onBrowse={browse}
          onClose={() => setDialog(null)}
          onSave={(next) => void saveSettings(next).then((saved) => saved && setDialog(null))}
        />
      ) : null}

      <div className="toast-region" role="status">
        {notice && (
          <div className={`toast tone-${notice.tone ?? "neutral"}`}>
            <span>{notice.message}</span>
            <button className="icon-button" aria-label={t("action.dismiss")} onClick={() => setNotice(null)}><X /></button>
          </div>
        )}
      </div>
    </div>
  );
}
