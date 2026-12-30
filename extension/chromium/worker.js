const BRIDGE_URL = "http://127.0.0.1:17321";
const seen = new Map();
const seenVideos = new Map();
let bridgeHealth = { checkedAt: 0, connected: false, pending: null };
const mediaByFrame = new Map();
const mediaByTab = new Map();
const persistenceQueueByTab = new Map();
const MEDIA_CANDIDATE_TTL_MS = 60 * 60_000;
const IMAGE_OR_TRACKING_PATTERN =
  /\.(?:png|jpe?g|gif|webp|svg|ico|avif)(?:$|[?#])|origin\.image|\/avatar\/|\/logo\/|static\/media\/|tplv-|manifest\.json|playback1\.mp4/i;

function cleanStreamUrl(urlStr) {
  try {
    const u = new URL(urlStr);
    let changed = false;
    for (const param of [
      "range",
      "bytestart",
      "byteend",
      "bytes",
      "range_start",
      "range_end",
      "offset",
    ]) {
      if (u.searchParams.has(param)) {
        u.searchParams.delete(param);
        changed = true;
      }
    }
    return changed ? u.href : urlStr;
  } catch {
    return urlStr;
  }
}

function mediaStorageKey(tabId) {
  return `axondm-media-candidates-${tabId}`;
}

function persistMediaCandidates(tabId) {
  if (!chrome.storage?.session) return;
  const prefix = `${tabId}:`;
  const snapshot = { tab: mediaByTab.get(tabId) || [], frames: {} };
  for (const [key, entries] of mediaByFrame) {
    if (key.startsWith(prefix))
      snapshot.frames[key.slice(prefix.length)] = entries;
  }

  // MV3 may suspend the service worker while a video is playing. Serialize
  // session writes so the latest per-frame snapshot survives that suspension.
  const previous = persistenceQueueByTab.get(tabId) || Promise.resolve();
  const next = previous
    .catch(() => {})
    .then(() =>
      chrome.storage.session.set({ [mediaStorageKey(tabId)]: snapshot }),
    );
  persistenceQueueByTab.set(tabId, next);
  next
    .finally(() => {
      if (persistenceQueueByTab.get(tabId) === next)
        persistenceQueueByTab.delete(tabId);
    })
    .catch(() => {});
}

async function restoreMediaCandidates(tabId) {
  if (!chrome.storage?.session) return;
  const stored = await chrome.storage.session.get(mediaStorageKey(tabId));
  const snapshot = stored[mediaStorageKey(tabId)];
  if (!snapshot || typeof snapshot !== "object") return;

  if (Array.isArray(snapshot.tab)) {
    mediaByTab.set(
      tabId,
      mergeCandidateEntries(mediaByTab.get(tabId) || [], snapshot.tab, 40),
    );
  }
  if (snapshot.frames && typeof snapshot.frames === "object") {
    for (const [frameId, entries] of Object.entries(snapshot.frames)) {
      const key = `${tabId}:${frameId}`;
      if (Array.isArray(entries)) {
        mediaByFrame.set(
          key,
          mergeCandidateEntries(mediaByFrame.get(key) || [], entries, 30),
        );
      }
    }
  }
}

function mergeCandidateEntries(current, restored, limit) {
  const byUrl = new Map();
  for (const entry of [...current, ...restored]) {
    if (!entry || typeof entry.url !== "string" || !Number.isFinite(entry.time))
      continue;
    const previous = byUrl.get(entry.url);
    if (!previous || entry.time > previous.time) byUrl.set(entry.url, entry);
  }
  return [...byUrl.values()].sort((a, b) => b.time - a.time).slice(0, limit);
}

function isStreamManifest(value) {
  return (
    /\.(?:m3u8|mpd)(?:$|[?#])/i.test(value) ||
    /(?:[\/\._-]hls|[\/\._-]manifest|[\/\._-]playlist|master\.m3u8|index\.m3u8)/i.test(
      value,
    )
  );
}

function isMediaSegment(value) {
  return (
    /\.(?:ts|m4s|cmfv|cmfa|vtt)(?:$|[?#])/i.test(value) ||
    /(?:^|[\/._-])(?:segment|chunk)[\/._-]?\d+/i.test(value)
  );
}

function mediaResponseType(details) {
  const url = cleanStreamUrl(details.url);
  if (!url || IMAGE_OR_TRACKING_PATTERN.test(url)) return "";
  if (isMediaSegment(url)) return "";

  const headers = details.responseHeaders || [];
  const contentType =
    headers
      .find((header) => header.name.toLowerCase() === "content-type")
      ?.value?.split(";", 1)[0]
      ?.trim()
      .toLowerCase() || "";
  const disposition =
    headers.find(
      (header) => header.name.toLowerCase() === "content-disposition",
    )?.value || "";
  const filenameMatch = /filename\*?=(?:UTF-8''|)(?:"([^"]+)"|([^;]+))/i.exec(
    disposition,
  );
  const suggestedName = (filenameMatch?.[1] || filenameMatch?.[2] || "").trim();

  // Explicitly ignore image content types even if fetched via XHR/fetch
  if (/^image\//.test(contentType)) return "";

  if (
    isStreamManifest(url) ||
    /^(?:application\/(?:vnd\.apple\.mpegurl|x-mpegurl|dash\+xml|vnd\.apple\.mpegurl\.audio))$/.test(
      contentType,
    )
  ) {
    return "manifest";
  }

  // Check direct video/audio formats
  if (
    /\.(?:mp4|m4v|mov|webm|mkv|mp3|m4a|aac|wav|ogg|opus|flac)(?:$|[?#])/i.test(
      url,
    ) ||
    /\.(?:mp4|m4v|mov|webm|mkv|mp3|m4a|aac|wav|ogg|opus|flac)$/i.test(
      suggestedName,
    ) ||
    /^(?:video|audio)\//.test(contentType) ||
    (details.type === "media" && !/\.(?:ts|m4s|cmfv|cmfa)(?:$|[?#])/i.test(url))
  )
    return "media";

  // If URL has query parameters with video signatures or content type is octet-stream with video/fbcdn/instagram url
  if (
    /(?:mime(?:_type)?=video|ext=mp4|video[_\/-]mp4|videoplayback|video\/tos|tiktokcdn|\/video\/|fbcdn\.net|facebook\.com|cdninstagram\.com|instagram\.com)/i.test(
      url,
    ) ||
    ((contentType === "application/octet-stream" ||
      contentType === "binary/octet-stream") &&
      /(?:video|mp4|webm|m3u8|tos|tiktok|stream|fbcdn|facebook|cdninstagram|instagram)/i.test(
        url,
      ))
  ) {
    return "media";
  }

  return "";
}

let isExtensionActive = true;
let excludedDomainsList = [];

function checkDomainExcluded(domain, list) {
  if (!domain || !Array.isArray(list)) return false;
  const norm = domain
    .trim()
    .toLowerCase()
    .replace(/^www\./, "");
  return list.some((d) => norm === d || norm.endsWith("." + d));
}

function shouldProcessRequest(urlStr) {
  if (!isExtensionActive) return false;
  try {
    const u = new URL(urlStr);
    return !checkDomainExcluded(u.hostname, excludedDomainsList);
  } catch {
    return true;
  }
}

chrome.storage.local.get({ enabled: true, excludedDomains: [] }, (data) => {
  isExtensionActive = data?.enabled !== false;
  excludedDomainsList = Array.isArray(data?.excludedDomains)
    ? data.excludedDomains
    : [];
});

chrome.storage.onChanged.addListener((changes, areaName) => {
  if (areaName === "local") {
    if (changes.enabled) isExtensionActive = changes.enabled.newValue !== false;
    if (changes.excludedDomains)
      excludedDomainsList = Array.isArray(changes.excludedDomains.newValue)
        ? changes.excludedDomains.newValue
        : [];
  }
});

/** A new HTML document replaces the page; downloads opened in a tab do not. */
function isPageNavigation(details) {
  return (
    details.type === "main_frame" &&
    (details.responseHeaders || []).some(
      (header) =>
        header.name.toLowerCase() === "content-type" &&
        /^\s*(?:text\/html|application\/xhtml)/i.test(header.value || ""),
    )
  );
}

function forgetTabMedia(tabId) {
  mediaByTab.delete(tabId);
  for (const key of mediaByFrame.keys()) {
    if (key.startsWith(`${tabId}:`)) mediaByFrame.delete(key);
  }
  // Also overwrite the stored copy, otherwise old streams would be restored.
  persistMediaCandidates(tabId);
}

function rememberMediaResponse(details) {
  if (details.tabId < 0 || !isWebUrl(details.url)) return;
  // Navigation must clear old streams even while capture is paused.
  if (isPageNavigation(details)) {
    forgetTabMedia(details.tabId);
    return;
  }
  if (!shouldProcessRequest(details.url)) return;
  const kind = mediaResponseType(details);
  if (!kind) return;

  rememberMediaCandidate(
    details.tabId,
    details.frameId,
    cleanStreamUrl(details.url),
    kind,
    "sniffer",
  );
}

function rememberMediaCandidate(
  tabId,
  frameId,
  rawUrl,
  kind,
  sourceType = "sniffer",
  qualities = undefined,
) {
  const url = cleanStreamUrl(rawUrl);
  if (!Number.isInteger(tabId) || tabId < 0 || !isWebUrl(url)) return;
  if (IMAGE_OR_TRACKING_PATTERN.test(url)) return;
  if (kind !== "manifest" && kind !== "media") return;
  const entry = { url, kind, sourceType, qualities, time: Date.now() };

  // Store per frame
  const frameKey = `${tabId}:${frameId}`;
  const frameRecent = (mediaByFrame.get(frameKey) || []).filter(
    (e) => Date.now() - e.time < MEDIA_CANDIDATE_TTL_MS,
  );
  const frameDup = frameRecent.findIndex((e) => e.url === url);
  if (frameDup >= 0) frameRecent.splice(frameDup, 1);
  frameRecent.unshift(entry);
  mediaByFrame.set(frameKey, frameRecent.slice(0, 30));

  // Store per tab (cross-frame discovery so top-level banners find iframe streams)
  const tabRecent = (mediaByTab.get(tabId) || []).filter(
    (e) => Date.now() - e.time < MEDIA_CANDIDATE_TTL_MS,
  );
  const tabDup = tabRecent.findIndex((e) => e.url === url);
  if (tabDup >= 0) tabRecent.splice(tabDup, 1);
  tabRecent.unshift(entry);
  mediaByTab.set(tabId, tabRecent.slice(0, 40));
  persistMediaCandidates(tabId);
}

function sniffedKind(url, hint = "") {
  if (hint === "manifest" || hint === "media") return hint;
  if (
    /\.(?:m3u8|mpd)(?:$|[?#])/i.test(url) ||
    /(?:[\/._-]hls|[\/._-]manifest|[\/._-]playlist|master\.m3u8|index\.m3u8)/i.test(
      url,
    )
  )
    return "manifest";
  if (
    /\.(?:mp4|m4v|mov|webm|mkv|mp3|m4a|aac|wav|ogg|opus|flac)(?:$|[?#])/i.test(
      url,
    ) ||
    /(?:mime(?:_type)?=video|ext=mp4|video[_\/-]mp4|videoplayback|video\/tos|tiktokcdn|\/video\/)/i.test(
      url,
    )
  )
    return "media";
  return "";
}

function recentCandidates(entries) {
  return entries.filter(
    (entry) => Date.now() - entry.time < MEDIA_CANDIDATE_TTL_MS,
  );
}

function bestPlayerCandidate(entries) {
  const candidates = recentCandidates(entries);
  // Entries are newest first. Segment URLs are filtered before they reach this
  // list, so use the freshest source to avoid selecting a previous SPA video.
  return candidates[0];
}

// Observe response URL plus media type and suggested filename metadata.
if (chrome.webRequest?.onHeadersReceived) {
  chrome.webRequest.onHeadersReceived.addListener(
    rememberMediaResponse,
    { urls: ["http://*/*", "https://*/*"] },
    ["responseHeaders"],
  );
}

// Clean up closed tabs
if (chrome.tabs?.onRemoved) {
  chrome.tabs.onRemoved.addListener((tabId) => {
    forgetTabMedia(tabId);
    // Remove the entry after pending writes, so none of them can recreate it.
    persistenceQueueByTab
      .get(tabId)
      ?.catch(() => {})
      .then(() => chrome.storage.session.remove(mediaStorageKey(tabId)))
      .catch(() => {});
  });
}

// ---------------------------------------------------------------------------
// Texts follow the language of the app. Until it was reachable once, the browser decides.
// ---------------------------------------------------------------------------

/** Folders in _locales whose name is not simply the language code of the app. */
const LOCALE_FOLDERS = { pt: "pt_BR", zh: "zh_CN" };
let language = "";

const loadTexts = (folder) =>
  fetch(chrome.runtime.getURL(`_locales/${folder}/messages.json`)).then((response) => response.json());

/** Pages cannot read _locales, so the texts are shared with them through the storage. */
async function useLanguage(code) {
  if (typeof code !== "string" || !/^[a-z]{2}$/.test(code) || code === language) return;
  try {
    const messages = await loadTexts(LOCALE_FOLDERS[code] || code);
    language = code;
    const texts = Object.fromEntries(
      Object.entries(messages).map(([key, { message }]) => [key, message]),
    );
    await chrome.storage.local.set({ language, texts });
    chrome.contextMenus.update("axondm-capture-media", { title: texts.contextMenu }, () => void chrome.runtime.lastError);
  } catch {
    // A newer app may have a language this extension does not know yet.
  }
}

async function isDesktopConnected() {
  if (bridgeHealth.pending) return bridgeHealth.pending;
  if (Date.now() - bridgeHealth.checkedAt < 1000) return bridgeHealth.connected;

  bridgeHealth.pending = fetch(`${BRIDGE_URL}/health`, {
    cache: "no-store",
    signal: AbortSignal.timeout(1200),
  })
    .then(async (response) => {
      if (response.ok) await useLanguage((await response.json().catch(() => null))?.language);
      return response.ok;
    })
    .catch(() => false)
    .then((connected) => {
      bridgeHealth.connected = connected;
      bridgeHealth.checkedAt = Date.now();
      return connected;
    })
    .finally(() => {
      bridgeHealth.pending = null;
    });
  return bridgeHealth.pending;
}

function isWebUrl(value) {
  try {
    const url = new URL(value);
    return url.protocol === "http:" || url.protocol === "https:";
  } catch {
    return false;
  }
}

async function sendToDesktop(payload, attempt = 0) {
  try {
    const response = await fetch(`${BRIDGE_URL}/capture`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
      cache: "no-store",
      signal: AbortSignal.timeout(4000),
    });
    if (!response.ok) throw new Error(`Bridge returned ${response.status}`);
    return true;
  } catch {
    if (attempt === 0) {
      await new Promise((resolve) => setTimeout(resolve, 300));
      return sendToDesktop(payload, 1);
    }
    return false;
  }
}

/** The bridge accepts 48 KB. Drop what is only nice to have instead of failing. */
function fitToBridge(payload) {
  const { qualities, thumbnail, ...required } = payload;
  return (
    [payload, { ...required, thumbnail }, required].find(
      (version) =>
        new TextEncoder().encode(JSON.stringify(version)).length < 47_000,
    ) || required
  );
}

async function sendVideoToDesktop(payload, attempt = 0) {
  try {
    const response = await fetch(`${BRIDGE_URL}/download`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
      cache: "no-store",
      signal: AbortSignal.timeout(5000),
    });
    if (!response.ok) throw new Error(`Bridge returned ${response.status}`);
    return true;
  } catch {
    if (attempt === 0) {
      await new Promise((resolve) => setTimeout(resolve, 400));
      return sendVideoToDesktop(payload, 1);
    }
    return false;
  }
}

const checks = new Map();
const CHECK_KEPT_MS = 10 * 60_000;
const FAILED_CHECK_KEPT_MS = 60_000;

/** Ask the app whether a video can be downloaded. Resolves to null without an answer. */
function checkVideo(question) {
  const key = [question.url, question.mediaUrl, question.format, question.wholeList].join(" ");
  const now = Date.now();
  for (const [known, entry] of checks)
    if (now > entry.until) checks.delete(known);
  if (checks.has(key)) return checks.get(key).answer;
  const answer = fetch(`${BRIDGE_URL}/check`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(question),
    cache: "no-store",
    // Chrome stops a worker that waits longer than 30 seconds; the app answers within 24.
    signal: AbortSignal.timeout(28_000),
  })
    .then((response) => (response.ok ? response.json() : null))
    .catch(() => null)
    .then((result) => {
      if (!result) checks.delete(key);
      else if (result.pending) checks.delete(key);
      else if (!result.available) entry.until = Date.now() + FAILED_CHECK_KEPT_MS;
      return result;
    });
  const entry = { answer, until: now + CHECK_KEPT_MS };
  checks.set(key, entry);
  return answer;
}

function capture(url, filename = "", mime = "", source = "browser") {
  if (!isWebUrl(url) || (source.includes("media") && isStreamManifest(url)))
    return Promise.resolve(false);
  const key = url;
  const now = Date.now();
  const previous = seen.get(key);
  if (previous && now - previous.time < 5000) return previous.promise;
  for (const [seenUrl, entry] of seen)
    if (now - entry.time > 10000) seen.delete(seenUrl);

  const promise = sendToDesktop({ url, filename, mime, source }).then((ok) => {
    if (!ok && seen.get(key)?.promise === promise) seen.delete(key);
    return ok;
  });
  seen.set(key, { time: now, promise });
  return promise;
}

chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  if (message?.type === "axondm:bridge-status") {
    isDesktopConnected().then((connected) => sendResponse({ connected, language }));
    return true;
  }
  if (message?.type === "axondm:media-source") {
    const tabId = _sender.tab?.id;
    const frameId = _sender.frameId || 0;
    (async () => {
      if (tabId !== undefined) {
        await persistenceQueueByTab.get(tabId)?.catch(() => {});
        await restoreMediaCandidates(tabId);
      }
      const frameEntries =
        tabId === undefined
          ? []
          : mediaByFrame.get(`${tabId}:${frameId}`) || [];
      const tabEntries = tabId === undefined ? [] : mediaByTab.get(tabId) || [];
      const best =
        bestPlayerCandidate(frameEntries) || bestPlayerCandidate(tabEntries);
      const isStale = best ? Date.now() - best.time > 10 * 60_000 : false;
      sendResponse({
        url: best?.url,
        kind: best?.kind,
        sourceType: best?.sourceType || "sniffer",
        qualities: best?.qualities,
        stale: isStale,
      });
    })().catch(() => sendResponse({}));
    return true;
  }
  if (message?.type === "axondm:check-video" && isWebUrl(message.question?.url)) {
    checkVideo(message.question).then(sendResponse);
    return true;
  }
  if (message?.type === "axondm:sniffed-media") {
    const url = typeof message.url === "string" ? message.url : "";
    const kind = sniffedKind(url, message.kind);
    if (kind && _sender.tab?.id !== undefined) {
      rememberMediaCandidate(
        _sender.tab.id,
        _sender.frameId || 0,
        url,
        kind,
        "sniffer",
        Array.isArray(message.qualities) ? message.qualities : undefined,
      );
    }
    return;
  }
  if (message?.type === "axondm:video-playing") {
    const tabId = _sender.tab?.id;
    if (tabId !== undefined && tabId >= 0) {
      const url = typeof message.url === "string" ? message.url : "";
      const hintedKind =
        message.kind === "manifest" || message.kind === "media"
          ? message.kind
          : "";
      const kind = hintedKind || sniffedKind(url);
      if (kind)
        rememberMediaCandidate(
          tabId,
          _sender.frameId || 0,
          url,
          kind,
          "element",
          Array.isArray(message.qualities) ? message.qualities : undefined,
        );
    }
    return;
  }
  if (message?.type === "axondm:video-download" && message.payload?.url) {
    const key =
      message.payload.captureId ||
      message.payload.mediaUrl ||
      message.payload.url;
    const now = Date.now();
    if (seenVideos.has(key) && now - seenVideos.get(key) < 2000) {
      sendResponse({ ok: true, duplicate: true });
      return;
    }
    seenVideos.set(key, now);
    for (const [url, time] of seenVideos)
      if (now - time > 30000) seenVideos.delete(url);
    // An embedded player only knows the title of its own frame.
    const payload =
      _sender.frameId && _sender.tab?.title
        ? { ...message.payload, title: _sender.tab.title }
        : message.payload;
    sendVideoToDesktop(fitToBridge(payload)).then((ok) => {
      if (!ok) seenVideos.delete(key);
      sendResponse({ ok });
    });
    return true;
  }
  if (message?.type === "axondm:capture" && message.payload) {
    const {
      url,
      filename = "",
      mime = "",
      source = "page-click",
    } = message.payload;
    capture(url, filename, mime, source);
  }
});

/** A health answer older than this does not justify holding a download back. */
const HEALTH_RECENT_MS = 5000;
/** A file whose last bytes already arrived is still completed shortly after the pause. */
const PAUSE_SETTLE_MS = 150;
// Firefox cancels a download to pause it, and cannot resume it without partial data.
const canPauseSafely = !chrome.runtime.getURL("").startsWith("moz-extension:");

/** Hands a download of the browser to the app; a completed file is never deleted. */
async function takeOverDownload(item) {
  const connected =
    bridgeHealth.connected && Date.now() - bridgeHealth.checkedAt < HEALTH_RECENT_MS;
  // Paused at once, because a small file is complete before the app answers.
  const paused =
    canPauseSafely &&
    connected &&
    (await chrome.downloads.pause(item.id).then(
      () => true,
      () => false,
    ));
  if (paused) await new Promise((resolve) => setTimeout(resolve, PAUSE_SETTLE_MS));
  const [current] = await chrome.downloads.search({ id: item.id }).catch(() => []);
  // The browser already has the whole file, so a second copy helps nobody.
  if (current?.state === "complete") return;

  const filename = (item.filename || "").split(/[\\/]/).pop() || "";
  const accepted = await capture(item.url, filename, item.mime || "", "browser-download");
  if (accepted) await chrome.downloads.cancel(item.id).catch(() => {});
  else if (paused) await chrome.downloads.resume(item.id).catch(() => {});
}

// Safari has no downloads API; there only clicked links and videos are captured.
chrome.downloads?.onCreated.addListener((item) => {
  if (!isWebUrl(item.url) || !shouldProcessRequest(item.url)) return;
  takeOverDownload(item);
});

chrome.contextMenus.removeAll(() => {
  chrome.contextMenus.create({
    id: "axondm-capture-media",
    title: chrome.i18n.getMessage("contextMenu"),
    contexts: ["video", "audio", "link"],
  });
  // Loads the texts again, because an update of the extension may have changed them.
  chrome.storage.local.get("language").then((stored) => useLanguage(stored.language));
});

chrome.contextMenus.onClicked.addListener((info) => {
  const url = info.mediaUrl || info.linkUrl;
  if (url)
    capture(
      url,
      "",
      "",
      info.mediaUrl ? "media-context-menu" : "link-context-menu",
    );
});
