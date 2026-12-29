import { speedLimitLabel, t } from "./i18n";

export type DownloadItem = {
  id: string;
  name: string;
  url: string;
  path?: string;
  status: string;
  downloaded: number;
  total?: number;
  speed?: number;
  eta?: number;
  progress?: number;
  category: string;
  video_job?: boolean;
  media_url?: string;
  cookies_from_browser?: string;
  source_type?: string;
  audio_url?: string;
  error?: string;
  /** Folder of the parts until the download is complete. */
  temp_path?: string;
  /** All parts arrived and are being joined. */
  joining?: boolean;
  /** Finished and total stream fragments of a video. */
  fragments?: [number, number];
};

/** One part of a file; its number is also the number of its temporary file. */
export type DownloadPart = {
  /** Set when the video and the sound are separate files, each with its own parts. */
  track?: "video" | "audio" | null;
  number: number;
  start: number;
  written: number;
  end: number;
  active: boolean;
};

export type DownloadAction = "pause" | "resume" | "stop" | "prioritize";

/** A job is still working on these entries. */
export const isActive = (status: string) =>
  ["Queued", "Downloading", "Pausing", "Stopping"].includes(status);

export const canResume = (status: string) =>
  ["Paused", "Interrupted", "Failed", "Cancelled"].includes(status);

export const canPause = (status: string) =>
  ["Queued", "Downloading"].includes(status);

export const resumeLabel = (status: string) =>
  t(status === "Failed" ? "action.retry" : status === "Cancelled" ? "action.startAgain" : "action.resume");

/** Semantic colour of a status. */
export const statusTone = (status: string) =>
  ({
    Downloading: "accent",
    Completed: "ok",
    Failed: "danger",
    Paused: "warn",
    Interrupted: "warn",
  })[status] ?? "neutral";

export type VideoCapture = {
  url: string;
  title?: string;
  mediaUrl?: string;
  audioUrl?: string;
  format?: string;
  quality?: string;
  kind?: "video" | "file";
  qualities?: Array<{
    label: string;
    height?: number;
    width?: number;
    url?: string;
    format?: string;
    bandwidth?: number;
    size?: number;
  }>;
  captureId?: string;
  headers?: Record<string, string>;
  /** Picture taken in the browser, shown until the site's own one is known. */
  thumbnail?: string;
  sourceType?: "ytdlp" | "sniffer" | "element" | "page" | "manifest" | "direct";
  stale?: boolean;
};

/** A browser initiated file transfer waiting for the user to confirm its name and destination. */
export type FileCapture = {
  url: string;
  filename?: string;
  mime?: string;
  source?: string;
};

export type StartRequest = {
  kind: "video" | "file";
  url: string;
  title?: string;
  filename?: string;
  directory?: string;
  mediaUrl?: string;
  audioUrl?: string;
  format?: string;
  captureId?: string;
  cookiesFromBrowser?: string;
  headers?: Record<string, string>;
  sourceType?: string;
  formatId?: string;
};

export type VideoFormat = {
  format_id: string;
  ext: string;
  resolution?: string;
  width?: number;
  height?: number;
  filesize?: number;
  filesize_approx?: number;
  vcodec?: string;
  acodec?: string;
  fps?: number;
  tbr?: number;
  format_note?: string;
  has_video: boolean;
  has_audio: boolean;
};

export type FormatQueryResult = {
  source_type: string;
  title?: string;
  thumbnail?: string;
  duration?: number;
  formats: VideoFormat[];
  manifest_url?: string;
  page_url: string;
};

/** One row of the quality picker, already translated into engine options. */
export type QualityOption = {
  id: string;
  label: string;
  detail: string;
  size?: number;
  formatId?: string;
  mediaUrl?: string;
  /** The video track has no sound, so an audio track is added. */
  needsAudio?: boolean;
};

const formatSize = (format?: VideoFormat) =>
  format?.filesize ?? format?.filesize_approx;

const byBitrate = (a: VideoFormat, b: VideoFormat) => (b.tbr ?? 0) - (a.tbr ?? 0);

export const audioTracks = (result: FormatQueryResult | null) =>
  (result?.formats ?? [])
    .filter((format) => format.has_audio && !format.has_video)
    .sort(byBitrate);

/**
 * Turn raw formats into choices people understand: one row per resolution, unless
 * every format was requested. Captured streams offer the qualities of their manifest.
 */
export function qualityOptions(
  capture: VideoCapture,
  result: FormatQueryResult | null,
  everyFormat = false,
): QualityOption[] {
  const { mediaUrl } = capture;
  const auto: QualityOption = {
    id: "auto",
    label: t("quality.best"),
    detail: t("quality.recommended"),
    mediaUrl,
  };
  const formats = result?.source_type === "ytdlp" ? result.formats : [];
  const videos = formats
    .filter((format) => format.has_video)
    .sort((a, b) => (b.height ?? 0) - (a.height ?? 0) || byBitrate(a, b));

  if (!videos.length) {
    const captured = (capture.qualities ?? [])
      .filter((quality) => quality.height)
      .map((quality) => ({
        id: String(quality.height),
        label: quality.label || `${quality.height}p`,
        detail: t("quality.captured"),
        size: quality.size,
        // Only refine a stream that was captured for this video.
        mediaUrl: mediaUrl && (quality.url || mediaUrl),
        // Labels are not format IDs, so ask yt-dlp for a maximum height.
        formatId: `bestvideo*[height<=${quality.height}]+bestaudio/best[height<=${quality.height}]/best`,
      }));
    return [auto, ...captured];
  }

  const [bestAudio] = audioTracks(result);
  const seen = new Set<string>();
  const rows = videos.flatMap((format): QualityOption[] => {
    // An upright 720 × 1280 video is called 720p as well.
    const label = format.height
      ? `${Math.min(format.height, format.width || format.height)}p`
      : format.resolution || format.format_note || t("category.Video");
    if (!everyFormat && seen.has(label)) return [];
    seen.add(label);
    const video = formatSize(format);
    const audio = format.has_audio ? 0 : formatSize(bestAudio);
    return [
      {
        id: everyFormat ? format.format_id : String(format.height ?? format.format_id),
        label,
        detail: [
          format.ext.toUpperCase(),
          format.fps && format.fps > 30 ? `${Math.round(format.fps)} fps` : "",
          everyFormat ? format.vcodec?.split(".")[0] : "",
          everyFormat && !format.has_audio ? t("quality.separateAudio") : "",
        ]
          .filter(Boolean)
          .join(" · "),
        size: video && audio !== undefined ? video + audio : undefined,
        formatId: format.format_id,
        mediaUrl,
        needsAudio: !format.has_audio,
      },
    ];
  });
  const audioOnly: QualityOption[] = bestAudio
    ? [
        {
          id: "audio",
          label: t("quality.audioOnly"),
          detail: bestAudio.ext.toUpperCase(),
          size: formatSize(bestAudio),
          formatId: "bestaudio/best",
          mediaUrl,
        },
      ]
    : [];
  return [auto, ...rows, ...audioOnly];
}

/** The option for an ID or a label such as "720p", or the automatic choice. */
export const findOption = (options: QualityOption[], id: string) =>
  options.find((option) => option.id === id || option.label === id) ?? options[0];

export const optionFormat = (option: QualityOption, audioId: string) =>
  option.needsAudio ? `${option.formatId}+${audioId}/best` : option.formatId;

const videoSites =
  /(?:^|\.)(?:youtube\.com|youtu\.be|facebook\.com|fb\.watch|instagram\.com|tiktok\.com|twitter\.com|x\.com|vimeo\.com|reddit\.com|twitch\.tv|dailymotion\.com)$/i;
const videoFile = /\.(?:mp4|m4v|mov|webm|mkv|m3u8|mpd)$/i;

/** Decide whether a pasted link needs the video dialog; undefined means a plain file. */
export function videoCaptureFromUrl(value: string): VideoCapture | undefined {
  try {
    const url = new URL(value);
    if (videoFile.test(url.pathname))
      return {
        url: value,
        mediaUrl: value,
        title: suggestedFilename(value).replace(/\.[^.]+$/, ""),
        sourceType: "direct",
        kind: "video",
      };
    if (videoSites.test(url.hostname))
      return { url: value, sourceType: "ytdlp", kind: "video" };
  } catch {}
  return undefined;
}

export type Settings = {
  /** "system" or the code of a language in src/locales. */
  language: string;
  default_directory: string;
  category_directories: Record<string, string>;
  theme: "system" | "dark" | "light";
  close_to_tray: boolean;
  start_with_system: boolean;
  connections: number;
  max_concurrent: number;
  /** Bytes per second; zero means unlimited. */
  speed_limit: number;
  /** Empty means the temporary folder of the system. */
  temp_directory: string;
};

export type TempFolderInfo = { path: string; free?: number; in_memory: boolean };

export type ToolStatus = {
  name: string;
  ready: boolean;
  detail: string;
  /** Set when AxonDM can install this tool on this computer. */
  key: string | null;
  download_size: number | null;
};
export type ToolSetup = { downloaded: number; total: number | null; checking: boolean; error?: string };
export type AppUpdateInfo = { current: string; latest: string | null; url: string | null };

export const categories = ["Video", "Software", "Documents", "Archives", "Other"];

/** Limits offered in the settings and the status bar, in bytes per second. */
export const speedLimits = () =>
  [0, 0.5, 1, 2, 5, 10, 20, 50].map((mb) => ({ value: mb * 1024 ** 2, label: speedLimitLabel(mb * 1024 ** 2) }));

export const initialSettings: Settings = {
  language: "system",
  default_directory: "",
  category_directories: {},
  theme: "system",
  close_to_tray: true,
  start_with_system: true,
  connections: 8,
  max_concurrent: 3,
  speed_limit: 0,
  temp_directory: "",
};

/** IDs contain the creation time in nanoseconds, with a prefix or suffix. */
export const createdAt = (item: DownloadItem) =>
  Number(item.id.match(/\d{16,}/)?.[0].slice(0, 13) ?? 0);

export function hostOf(url: string): string {
  try {
    return new URL(url).hostname.replace(/^www\./, "");
  } catch {
    return url;
  }
}

/** Every distinct web link in pasted text. */
export const findLinks = (text: string) => [
  ...new Set(text.match(/https?:\/\/[^\s<>"']+/gi) ?? []),
];

/** A name for a video whose title is not known yet, such as "tiktok 7714762521525194017". */
export function placeholderName(url: string): string {
  const id = url.match(/[\w-]{5,}(?=(?:\.\w{2,5})?\/?$)/)?.[0];
  const site = hostOf(url).split(".").slice(-2)[0];
  return id && site ? `${site} ${id}` : "Video";
}

/** Without notification counts, or the view counts Facebook puts in front. */
export const displayName = (name: string) =>
  name
    .replace(/^(?:\(\d+\)\s*)+/, "")
    .replace(/^[\d.,]+[KMB]? views(?: · [\d.,]+[KMB]? reactions)? \| /, "");

/** Undefined means the size is unknown. */
export const progressPercent = (item: DownloadItem) =>
  item.total && item.total > 0
    ? Math.min(100, (item.downloaded / item.total) * 100)
    : item.video_job
      ? item.progress
      : undefined;

export function inferCategory(filenameOrUrl: string, mime?: string): string {
  if (mime?.startsWith("video/")) return "Video";
  if (mime?.startsWith("audio/")) return "Video";
  const name = filenameOrUrl.split(/[?#]/)[0].toLowerCase();
  if (/\.(mp4|m4v|mov|webm|mkv|m3u8|mpd|avi|flv|wmv|ts)$/.test(name)) return "Video";
  if (/\.(exe|msi|dmg|pkg|deb|rpm|appimage|apk)$/.test(name)) return "Software";
  if (/\.(pdf|doc|docx|xls|xlsx|ppt|pptx|txt|rtf|odt|epub|csv)$/.test(name)) return "Documents";
  if (/\.(zip|rar|7z|tar|gz|bz2|xz|iso)$/.test(name)) return "Archives";
  return "Other";
}

export function suggestedFilename(url: string, supplied?: string): string {
  let name = supplied?.split(/[\\/]/).pop() || "";
  try {
    name ||= new URL(url).pathname.split("/").pop() || "";
    name = decodeURIComponent(name);
  } catch {}
  return name.trim() || "download";
}

export const categoryFolder = (category: string, settings: Settings) =>
  settings.category_directories[category]?.trim() || settings.default_directory;
