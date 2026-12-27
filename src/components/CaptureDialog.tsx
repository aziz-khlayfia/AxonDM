import { useMemo, useRef, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { TriangleAlert } from "lucide-react";
import {
  audioTracks, categoryFolder, displayName, findOption, hostOf, inferCategory, optionFormat, placeholderName, qualityOptions,
  Settings, StartRequest, suggestedFilename, VideoCapture,
} from "../models";
import { friendlyError } from "../errors";
import { bytes, t } from "../i18n";
import { useFormatQuery } from "../hooks/useFormatQuery";
import { Tools } from "../hooks/useTools";
import { Dialog, FolderField } from "./Dialog";
import { Select } from "./Select";
import { ToolsNotice } from "./ToolSetup";

const browsers = ["Chrome", "Chromium", "Edge", "Firefox", "Brave", "Vivaldi"];

const formatDuration = (seconds: number) =>
  `${Math.floor(seconds / 60)}:${String(Math.floor(seconds % 60)).padStart(2, "0")}`;

type CaptureDialogProps = {
  capture: VideoCapture;
  settings: Settings;
  tools: Tools;
  onBrowse: () => Promise<string | null>;
  onClose: () => void;
  onStart: (request: StartRequest) => void;
};

/** Confirms the name, folder, and (for videos) quality before anything is downloaded. */
export function CaptureDialog({ capture, settings, tools, onBrowse, onClose, onStart }: CaptureDialogProps) {
  const isVideo = capture.kind !== "file";
  const [name, setName] = useState(() =>
    isVideo ? displayName(capture.title?.trim() || placeholderName(capture.url)) : capture.title || suggestedFilename(capture.url),
  );
  const nameEdited = useRef(false);
  const [folder, setFolder] = useState("");
  const [optionId, setOptionId] = useState(capture.quality || "auto");
  const [audioId, setAudioId] = useState("bestaudio");
  const [everyFormat, setEveryFormat] = useState(false);
  // Reading browser cookies always needs an explicit choice for each download.
  const [cookies, setCookies] = useState(false);
  const [browser, setBrowser] = useState("chrome");
  const cookieBrowser = cookies ? browser : null;
  const { result, loading, error } = useFormatQuery(capture, cookieBrowser, tools.tools?.filter((tool) => tool.ready).length ?? 0);

  // Sites sign their pictures for a short time, so one may fail to load.
  const [brokenImages, setBrokenImages] = useState<string[]>([]);
  const thumbnail = [result?.thumbnail, capture.thumbnail].find(
    (image) => image && /^(?:https:|data:image\/jpeg;)/.test(image) && !brokenImages.includes(image),
  );

  const options = useMemo(() => qualityOptions(capture, result, everyFormat), [capture, result, everyFormat]);
  const option = findOption(options, optionId);
  const audio = audioTracks(result);
  const category = isVideo ? "Video" : inferCategory(name);
  const directory = folder || categoryFolder(category, settings);

  // Replace a placeholder name once the real one is known, unless the user typed one.
  useEffect(() => {
    if (capture.title || isVideo) return;
    let current = true;
    invoke<string | null>("resolve_download_filename", { url: capture.url })
      .then((found) => current && found && !nameEdited.current && setName(found))
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [capture, isVideo]);
  useEffect(() => {
    if (!capture.title && result?.title && !nameEdited.current) setName(displayName(result.title));
  }, [capture, result]);

  function start() {
    onStart({
      kind: isVideo ? "video" : "file",
      url: capture.url,
      mediaUrl: option.mediaUrl,
      formatId: optionFormat(option, audioId),
      audioUrl: capture.audioUrl,
      format: capture.format,
      captureId: capture.captureId,
      title: name.trim(),
      filename: isVideo ? undefined : name.trim(),
      directory,
      cookiesFromBrowser: cookieBrowser ?? undefined,
      headers: capture.headers,
      sourceType: result?.source_type ?? capture.sourceType,
    });
  }

  return (
    <Dialog
      title={isVideo ? t("capture.video") : t("capture.file")}
      description={t("capture.from", { site: hostOf(capture.url) })}
      onClose={onClose}
      onSubmit={start}
      footer={
        <>
          <button type="button" className="button" onClick={onClose}>{t("action.cancel")}</button>
          <button className="button primary" disabled={!name.trim() || !directory}>{t("action.download")}</button>
        </>
      }
    >
      {capture.stale && (
        <div className="notice tone-warn">
          <TriangleAlert />
          <p>{t("capture.stale")}</p>
        </div>
      )}
      {isVideo && <ToolsNotice tools={tools} />}
      {thumbnail && (
        <div className="preview">
          <img
            src={thumbnail}
            alt=""
            referrerPolicy="no-referrer"
            onError={() => setBrokenImages((broken) => [...broken, thumbnail])}
          />
          {!!result?.duration && <span>{formatDuration(result.duration)}</span>}
        </div>
      )}
      <label className="field">
        <span className="field-label">{t("field.name")}</span>
        <input
          id="file-title"
          dir="auto"
          data-autofocus
          value={name}
          onChange={(event) => {
            nameEdited.current = true;
            setName(event.target.value);
          }}
        />
      </label>

      {isVideo && (
        <fieldset className="field">
          <legend className="field-label">{t("capture.quality")}</legend>
          <div className="options">
            {options.map((entry) => (
              <label key={entry.id} className="option">
                <input type="radio" name="quality" checked={entry === option} onChange={() => setOptionId(entry.id)} />
                <b>{entry.label}</b>
                <span>{entry.detail}</span>
                <small>{entry.size ? bytes(entry.size) : ""}</small>
              </label>
            ))}
          </div>
          {loading && <p className="hint" role="status"><i className="spinner" />{t("capture.searching")}</p>}
          {error && !tools.missing.length && <p className="hint">{t("capture.noQualities", { reason: friendlyError(error) })}</p>}
          {result?.source_type === "ytdlp" && result.formats.length > 0 && (
            <label className="check">
              <input type="checkbox" checked={everyFormat} onChange={(event) => setEveryFormat(event.target.checked)} />
              {t("capture.everyFormat")}
            </label>
          )}
        </fieldset>
      )}

      {everyFormat && option.needsAudio && audio.length > 0 && (
        <label className="field">
          <span className="field-label">{t("capture.audioTrack")}</span>
          <Select
            value={audioId}
            onChange={setAudioId}
            options={[
              { value: "bestaudio", label: t("quality.best") },
              ...audio.map((track) => ({
                value: track.format_id,
                label: [track.ext.toUpperCase(), track.format_note, track.tbr && `${Math.round(track.tbr)} kb/s`].filter(Boolean).join(" · "),
              })),
            ]}
          />
        </label>
      )}

      <FolderField label={t("field.saveTo")} value={directory} onBrowse={() => void onBrowse().then((path) => path && setFolder(path))} />

      {isVideo && (
        <div className="field">
          <label className="check">
            <input type="checkbox" checked={cookies} onChange={(event) => setCookies(event.target.checked)} />
            {t("capture.signIn")}
          </label>
          {cookies && (
            <div className="inline-field">
              <Select label={t("capture.browser")} value={browser} onChange={setBrowser} options={browsers.map((label) => ({ value: label.toLowerCase(), label }))} />
              <p className="hint">{t("capture.cookies")}</p>
            </div>
          )}
        </div>
      )}
    </Dialog>
  );
}
