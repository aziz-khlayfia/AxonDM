import { t } from "./i18n";
import { MessageKey } from "./locales/en";

type Rule = [RegExp, MessageKey];

/** Texts the engine writes itself. Named groups become the {placeholders} of the message. */
const known: Rule[] = [
  // These reasons say more than the step that failed.
  [/no space left|not enough space on the disk|quota exceeded/i, "error.diskFull"],
  [/^Could not .+(?:permission denied|access is denied)/i, "error.permission"],
  [/^Ready for the browser extension$/, "tools.captureReady"],
  [/^Another AxonDM or app uses port/, "tools.portInUse"],
  [/^Could not open port 17321: (?<reason>.+)/, "tools.portFailed"],
  [/^Set up by AxonDM$/, "tools.managed"],
  [/^Version (?<version>\S+)$/, "tools.version"],
  [/^Finds videos on YouTube/, "tools.aboutYtdlp"],
  [/^Joins picture and sound$/, "tools.aboutFfmpeg"],
  [/^Finds every YouTube quality/, "tools.aboutDeno"],
  [/^Only the installed app can start/, "error.startupDev"],
  [/^Could not change the start with the computer: (?<reason>.+)/, "error.startup"],
  [/^Not enough space in (?<folder>.+): this needs (?<needed>.+?) and (?<free>.+?) is free\. Free/, "error.space"],
  [/^Not enough space in (?<folder>.+): this needs (?<needed>.+?) and (?<free>.+?) is free\. Choose/, "error.spaceTemp"],
  [/^Another unfinished download uses/, "error.sameName"],
  [/^(?:Cannot create destination|Could not create [^:]*(?::\\[^:]*)?): (?<reason>.+)/, "error.createFolder"],
  [/^Could not (?:save|write to|copy) .+?: (?<reason>.+)/, "error.save"],
  [/^Could not delete downloaded file: (?<reason>.+)/, "error.delete"],
  [/^Could not open .+?: (?<reason>.+)/, "error.open"],
  [/^No folder chooser is installed/, "error.noChooser"],
  [/^Download not found$/, "error.notFound"],
  [/^(?:Only active (?:or paused )?downloads can be|Download is no longer active|This download is no longer waiting|This download cannot be resumed)/, "error.state"],
  [/^Local and private-network/, "error.localLink"],
  [/^(?:Only HTTP and HTTPS URLs|Invalid [^:]*(?:URL|address)[^:]*:)/i, "error.badLink"],
  [/^No downloadable video was found/, "error.noVideo"],
  [/^No video was found on this page/, "error.openVideo"],
  [/^This link is a stream/, "error.stream"],
  [/^(?:The (?:stream|download) ended before|The server closed the connection early|Connection lost during)/, "error.cutOff"],
  [/^The file keeps changing/, "error.changing"],
  [/^The download is not finished yet/, "error.unfinished"],
  [/^The file was moved or deleted/, "error.fileGone"],
  [/^The folder no longer exists/, "error.folderGone"],
  [/^The temporary folder is missing/, "error.partsGone"],
  [/^The temporary folder must be a full path/, "error.fullPath"],
  [/does not match the checksum/, "error.checksum"],
  [/^(?:Could not read the checksum|The checksum list|The project did not publish a checksum|The server sent the wrong file)/, "error.unverified"],
  [/^Could not unpack the download: (?<reason>.+)/, "error.unpack"],
  [/^There is no ready-made download/, "error.noBuild"],
];

/** Signs of a common problem in messages of the system, a site, or a helper program. */
const likely: Rule[] = [
  [/yt-dlp (?:was not found|could not start)|could not (?:start|run) yt-dlp/i, "error.ytdlpMissing"],
  [/ffmpeg (?:was not found|could not start)|could not start ffmpeg/i, "error.ffmpegMissing"],
  [/\bdrm\b|widevine|fairplay|playready/i, "error.drm"],
  [/returned a web page/i, "error.webPage"],
  [/unable to extract|unexpected response from webpage/i, "error.siteChanged"],
  [/sign in|log ?in|cookies|\b40[13]\b|forbidden|unauthorized/i, "error.refused"],
  [/\b(?:404|410)\b|expired/i, "error.expired"],
  [/unsupported url/i, "error.unsupported"],
  [/dns|connect|timed out|network|could not be reached/i, "error.unreachable"],
  [/^Server responded with (?<status>.+)/, "error.status"],
];

function translate(raw: string, rules: Rule[]) {
  for (const [pattern, key] of rules) {
    const match = pattern.exec(raw);
    if (match) return t(key, match.groups);
  }
  return undefined;
}

/** Translate a text of the engine that is not an error, or return it unchanged. */
export const engineText = (raw: string) => translate(raw, known) ?? raw;

/** Explain a technical error, or return it unchanged when there is nothing better. */
export function friendlyError(raw?: unknown): string {
  if (!raw) return "";
  const text = String(raw);
  return translate(text, known) ?? translate(text, likely) ?? text;
}
