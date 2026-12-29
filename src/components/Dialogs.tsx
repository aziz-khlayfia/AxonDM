import { ReactNode, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { TriangleAlert } from "lucide-react";
import {
  categories, displayName, DownloadItem, findLinks, Settings, speedLimits, StartRequest, TempFolderInfo,
} from "../models";
import { friendlyError } from "../errors";
import { bytes, languageChoices, nameOf, number, rich, t } from "../i18n";
import { AppUpdate } from "../hooks/useAppUpdate";
import { Tools } from "../hooks/useTools";
import { Dialog, FolderField } from "./Dialog";
import { Segmented, Select } from "./Select";
import { ToolList } from "./ToolSetup";

type Browse = () => Promise<string | null>;

type AddDialogProps = {
  initialText: string;
  onBrowse: Browse;
  onClose: () => void;
  onSubmit: (links: string[], folder: string) => void;
};

export function AddDialog({ initialText, onBrowse, onClose, onSubmit }: AddDialogProps) {
  const [text, setText] = useState(initialText);
  const [folder, setFolder] = useState("");
  const links = findLinks(text);
  return (
    <Dialog
      title={t("action.add")}
      description={t("add.description")}
      onClose={onClose}
      onSubmit={() => links.length && onSubmit(links, folder)}
      footer={
        <>
          <button type="button" className="button" onClick={onClose}>{t("action.cancel")}</button>
          <button className="button primary" disabled={!links.length}>
            {links.length > 1 ? t("add.submit", { count: links.length }) : t("action.continue")}
          </button>
        </>
      }
    >
      <label className="field">
        <span className="field-label">{t("add.links")}</span>
        <textarea
          id="add-links"
          dir="ltr"
          data-autofocus
          rows={5}
          spellCheck={false}
          placeholder={"https://example.com/file.zip\nhttps://example.com/video.mp4"}
          value={text}
          onChange={(event) => setText(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) event.currentTarget.form?.requestSubmit();
          }}
        />
        <span className="hint" role="status">
          {text.trim() && !links.length
            ? t("add.noLink")
            : links.length > 1
              ? t("add.several")
              : t("add.onePerLine")}
        </span>
      </label>
      <FolderField
        label={t("field.saveTo")}
        value={folder}
        placeholder={t("add.automaticFolder")}
        onBrowse={() => void onBrowse().then((path) => path && setFolder(path))}
        onClear={() => setFolder("")}
      />
    </Dialog>
  );
}

type ConflictDialogProps = {
  request: StartRequest;
  onClose: () => void;
  onChoose: (choice: "replace" | "rename") => void;
};

export function ConflictDialog({ request, onClose, onChoose }: ConflictDialogProps) {
  return (
    <Dialog
      title={t("conflict.title")}
      onClose={onClose}
      onSubmit={() => onChoose("rename")}
      footer={
        <>
          <button type="button" className="button" onClick={onClose}>{t("action.cancel")}</button>
          <button type="button" className="button danger" onClick={() => onChoose("replace")}>{t("conflict.replace")}</button>
          <button className="button primary" data-autofocus>{t("conflict.keepBoth")}</button>
        </>
      }
    >
      <p>
        {rich("conflict.text", { name: <b><bdi>{request.filename || request.title || t("conflict.unnamed")}</bdi></b> })}
      </p>
    </Dialog>
  );
}

type RemoveDialogProps = {
  items: DownloadItem[];
  onClose: () => void;
  onConfirm: (deleteFiles: boolean) => void;
};

export function RemoveDialog({ items, onClose, onConfirm }: RemoveDialogProps) {
  const [deleteFiles, setDeleteFiles] = useState(false);
  const one = items.length === 1;
  return (
    <Dialog
      title={t("remove.title", { count: items.length })}
      onClose={onClose}
      onSubmit={() => onConfirm(deleteFiles)}
      footer={
        <>
          <button type="button" className="button" onClick={onClose} data-autofocus>{t("action.cancel")}</button>
          <button className="button danger-solid">{deleteFiles ? t("remove.withFiles") : t("remove.fromList")}</button>
        </>
      }
    >
      <p>
        {one ? rich("remove.textOne", { name: <b><bdi>{displayName(items[0].name)}</bdi></b> }) : t("remove.textMany")}
        {items.some((item) => item.status !== "Completed") && ` ${t("remove.unfinished")}`}
      </p>
      <label className="check">
        <input type="checkbox" checked={deleteFiles} onChange={(event) => setDeleteFiles(event.target.checked)} />
        {t("remove.alsoFiles", { count: items.length })}
      </label>
    </Dialog>
  );
}

function SettingRow({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <label className="setting">
      <span><b>{label}</b>{hint && <small>{hint}</small>}</span>
      {children}
    </label>
  );
}

export function NumberSelect({ value, options, onChange, label }: {
  value: number;
  options: Array<{ value: number; label: string }>;
  onChange: (value: number) => void;
  label?: string;
}) {
  // Keep a value that was set by hand in the settings file.
  const known = options.some((option) => option.value === value);
  const all = known ? options : [...options, { value, label: t("settings.custom", { value }) }];
  return (
    <Select label={label} value={value} options={all} onChange={onChange} />
  );
}

const themes = (): Array<{ value: Settings["theme"]; label: string }> => [
  { value: "system", label: t("settings.system") },
  { value: "light", label: t("settings.light") },
  { value: "dark", label: t("settings.dark") },
];

const counts = (values: number[]) => values.map((value) => ({ value, label: number(value) }));

function TempFolderField({ value, onBrowse, onClear }: { value: string; onBrowse: () => void; onClear: () => void }) {
  const [info, setInfo] = useState<TempFolderInfo | null>(null);
  useEffect(() => {
    let current = true;
    invoke<TempFolderInfo>("temp_folder_info", { directory: value })
      .then((found) => current && setInfo(found))
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [value]);
  return (
    <>
      <FolderField label={t("settings.parts")} value={value} placeholder={t("settings.systemTemp")} onBrowse={onBrowse} onClear={onClear} />
      {info && (
        <p className="hint">
          {rich("settings.partsHint", { folder: <bdi className="path">{info.path}</bdi> })}
          {info.free != null && ` ${t("settings.free", { size: bytes(info.free) })}`}
        </p>
      )}
      {info?.in_memory && (
        <div className="notice tone-warn">
          <TriangleAlert />
          <p>{t("settings.inMemory")}</p>
        </div>
      )}
    </>
  );
}

type SettingsDialogProps = {
  settings: Settings;
  tools: Tools;
  appUpdate: AppUpdate;
  onBrowse: Browse;
  onClose: () => void;
  onSave: (settings: Settings) => void;
};

export function SettingsDialog({ settings, tools, appUpdate, onBrowse, onClose, onSave }: SettingsDialogProps) {
  const [draft, setDraft] = useState(settings);
  const change = (part: Partial<Settings>) => setDraft((current) => ({ ...current, ...part }));
  const setCategory = (category: string, path: string) =>
    setDraft((current) => ({
      ...current,
      category_directories: { ...current.category_directories, [category]: path },
    }));

  return (
    <Dialog
      title={t("settings.title")}
      wide
      onClose={onClose}
      onSubmit={() => onSave(draft)}
      footer={
        <>
          <button type="button" className="button" onClick={onClose}>{t("action.cancel")}</button>
          <button className="button primary">{t("action.save")}</button>
        </>
      }
    >
      <section>
        <h3>{t("settings.general")}</h3>
        <SettingRow label={t("settings.language")}>
          <Select value={draft.language} options={[{ value: "system", label: t("settings.system") }, ...languageChoices]} onChange={(language) => change({ language })} />
        </SettingRow>
        <div className="setting">
          <span><b>{t("settings.appearance")}</b></span>
          <Segmented label={t("settings.appearance")} value={draft.theme} options={themes()} onChange={(theme) => change({ theme })} />
        </div>
        <SettingRow label={t("settings.startup")} hint={t("settings.startupHint")}>
          <input type="checkbox" role="switch" checked={draft.start_with_system} onChange={(event) => change({ start_with_system: event.target.checked })} />
        </SettingRow>
        <SettingRow label={t("settings.tray")} hint={t("settings.trayHint")}>
          <input type="checkbox" role="switch" checked={draft.close_to_tray} onChange={(event) => change({ close_to_tray: event.target.checked })} />
        </SettingRow>
      </section>
      <section>
        <h3>{t("settings.speed")}</h3>
        <SettingRow label={t("settings.connections")} hint={t("settings.connectionsHint")}>
          <NumberSelect value={draft.connections} options={counts([1, 2, 4, 8, 12, 16])} onChange={(connections) => change({ connections })} />
        </SettingRow>
        <SettingRow label={t("settings.parallel")} hint={t("settings.parallelHint")}>
          <NumberSelect value={draft.max_concurrent} options={counts([1, 2, 3, 4, 5, 8, 10])} onChange={(max_concurrent) => change({ max_concurrent })} />
        </SettingRow>
        <SettingRow label={t("settings.limit")} hint={t("settings.limitHint")}>
          <NumberSelect value={draft.speed_limit} options={speedLimits()} onChange={(speed_limit) => change({ speed_limit })} />
        </SettingRow>
      </section>
      <section>
        <h3>{t("settings.folders")}</h3>
        <FolderField label={t("settings.defaultFolder")} value={draft.default_directory} onBrowse={() => void onBrowse().then((path) => path && change({ default_directory: path }))} />
        {categories.map((category) => (
          <FolderField
            key={category}
            label={nameOf("category", category)}
            value={draft.category_directories[category] ?? ""}
            placeholder={t("settings.defaultFolder")}
            onBrowse={() => void onBrowse().then((path) => path && setCategory(category, path))}
            onClear={() => setCategory(category, "")}
          />
        ))}
        <TempFolderField
          value={draft.temp_directory}
          onBrowse={() => void onBrowse().then((path) => path && change({ temp_directory: path }))}
          onClear={() => change({ temp_directory: "" })}
        />
      </section>
      <section>
        <h3>{t("settings.tools")}</h3>
        <ToolList tools={tools} />
      </section>
      <section>
        <h3>{t("settings.about")}</h3>
        <div className="about-card">
          <div className="about-info">
            <b>AxonDM {appUpdate.info?.current ? t("about.version", { version: appUpdate.info.current }) : ""}</b>
            <small>{t("about.tagline")}</small>
            {appUpdate.checking ? (
              <small role="status">{t("update.checking")}</small>
            ) : appUpdate.error ? (
              <small className="error" role="status">{t("update.checkFailed", { reason: friendlyError(appUpdate.error) })}</small>
            ) : appUpdate.info?.latest ? (
              <small role="status">{t("update.available", { version: appUpdate.info.latest })}</small>
            ) : appUpdate.checked ? (
              <small role="status">{t("update.upToDate")}</small>
            ) : null}
          </div>
          <div className="about-actions">
            <button type="button" className="button" disabled={appUpdate.checking} onClick={() => void appUpdate.check(true)}>
              {appUpdate.checking ? t("update.checking") : t("update.check")}
            </button>
            {appUpdate.info?.latest && (
              <button type="button" className="button primary" onClick={appUpdate.openRelease}>
                {t("update.download")}
              </button>
            )}
          </div>
        </div>
      </section>
    </Dialog>
  );
}
