(() => {
  const directMedia =
    /\.(?:mp4|m4v|mov|webm|mkv|m3u8|mpd|mp3|m4a|aac|wav|ogg|opus|flac)(?:$|[?#])/i;
  const videoResource = /\.(?:mp4|m4v|mov|webm|mkv|m3u8|mpd)(?:$|[?#])/i;
  const imageResource =
    /\.(?:png|jpe?g|gif|webp|svg|ico|avif)(?:$|[?#])|origin\.image|\/avatar\/|\/logo\//i;
  const nonMediaResource =
    /\.(?:png|jpe?g|gif|webp|svg|ico|avif|css|js|woff2?)(?:$|[?#])|origin\.image|\/avatar\/|\/logo\/|static\/media\/|tplv-|manifest\.json|\b(?:pagead|doubleclick|googlesyndication|telemetry|metrics|log|analytics|api\/stats\/qoe)\b|playback1\.mp4|\/ajax\/|\/api\/v\d+\/log/i;
  /** Streams seen this long before the page changed its address belong to the new video. */
  const NAVIGATION_GRACE_MS = 10000;
  /** The bridge accepts 48 KB per request, which also has to fit the stream addresses. */
  // In the language of the browser at first, then of the app, see `useTexts`. All of them are
  // kept, because after an update of the extension this script can no longer ask for them.
  const texts = Object.fromEntries(
    [
      "languageTag", "downloadVideo", "quality", "hide", "hideHint", "sending", "sent", "reloadFirst",
      "openFirst", "notRunning", "sendFailed", "gone", "unitMb", "unitGb",
    ].map((key) => [key, chrome.i18n.getMessage(key, "$1")]),
  );
  const MAX_THUMBNAIL_CHARS = 28000;
  /** Videos scrolled past faster than this are never checked. */
  const CHECK_DELAY_MS = 700;
  /** How many captured streams to try before giving up on a video. */
  const MAX_STREAM_ATTEMPTS = 4;
  /** The banner shrinks to an icon this long after a video starts. */
  const BANNER_OPEN_MS = 4000;
  /** After this time no further attempt to check the same video is started. */
  const CHECK_BUDGET_MS = 30000;
  const RESULT_SHOWN_MS = 3000;
  const downloadFile =
    /\.(?:zip|7z|rar|tar|gz|bz2|xz|exe|msi|dmg|pkg|deb|rpm|iso|pdf|docx?|xlsx?|pptx?|csv|tsv|apk|aab|txt|rtf|odt|ods|odp|json|xml|epub|mobi|psd|ai|sketch|fig|bin|img|jar|war|torrent)(?:$|[?#])/i;

  const cleanHttpUrl = (value) => {
    try {
      if (!value || typeof value !== "string") return "";
      const url = new URL(value, location.href);
      return url.protocol === "http:" || url.protocol === "https:"
        ? url.href
        : "";
    } catch {
      return "";
    }
  };

  // Folders and parameters of a complete file may still mention a playlist.
  const isManifestUrl = (value) =>
    !/^[^?#]+\.(?:mp4|m4v|mov|webm|mkv)(?:$|[?#])/i.test(value) &&
    /\.(?:m3u8|mpd)(?:$|[?#])|[\/._-](?:hls|manifest|playlist)/i.test(value);

  const isMediaSegmentUrl = (value) =>
    /\.(?:ts|m4s|cmfv|cmfa|vtt)(?:$|[?#])/i.test(value) ||
    /(?:^|[\/._-])(?:segment|chunk)[\/._-]?\d+/i.test(value);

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

  function shouldRunCapture() {
    return (
      isExtensionActive &&
      !checkDomainExcluded(location.hostname, excludedDomainsList)
    );
  }

  // Streams reported by the page, newest first, one entry per address.
  let seenStreams = [];
  /** Captured addresses that turned out not to be downloadable. */
  const failedStreams = new Set();

  function removeAllBanners() {
    const recent = Date.now() - NAVIGATION_GRACE_MS;
    seenStreams = seenStreams.filter((stream) => stream.time >= recent);
    for (const video of [...trackedVideos]) {
      removeVideoBanner(video, true);
    }
    trackedVideos.clear();
    startedVideos.clear();
  }

  function syncCaptureState(callback) {
    try {
      chrome.storage?.local?.get(
        { enabled: true, excludedDomains: [] },
        (data) => {
          isExtensionActive = data?.enabled !== false;
          excludedDomainsList = Array.isArray(data?.excludedDomains)
            ? data.excludedDomains
            : [];
          if (!shouldRunCapture()) {
            removeAllBanners();
          } else {
            installVideoBanners();
            updateAllBanners();
          }
          if (typeof callback === "function") callback();
        },
      );
    } catch {
      if (typeof callback === "function") callback();
    }
  }

  syncCaptureState(() => {
    checkBridgeStatus();
    setInterval(() => {
      checkBridgeStatus();
      // Players inside shadow roots cause no mutation in the document.
      if (bridgeConnected && shouldRunCapture())
        findVideos(document).forEach(installBanner);
      // Videos that were off screen, or played before the app was started.
      for (const video of startedVideos)
        if (bannerFor.get(video)?.checkedKey === null) scheduleCheck(video);
    }, 2000);
  });

  try {
    chrome.storage?.local?.get("texts").then((stored) => useTexts(stored.texts)).catch(() => {});
    chrome.storage?.onChanged?.addListener((changes, areaName) => {
      if (areaName === "local" && changes.texts) useTexts(changes.texts.newValue);
      if (
        areaName === "local" &&
        (changes.enabled || changes.excludedDomains)
      ) {
        syncCaptureState();
      }
    });
  } catch {}

  // SPA Navigation Listeners
  let lastUrl = location.href;
  function noticeNavigation() {
    if (location.href === lastUrl) return;
    lastUrl = location.href;
    removeAllBanners();
    // Feeds change the address while the next video is already playing.
    installVideoBanners();
  }
  new MutationObserver(noticeNavigation).observe(document, {
    subtree: true,
    childList: true,
  });
  window.addEventListener("popstate", noticeNavigation);

  const send = (url, filename = "", mime = "") => {
    if (!shouldRunCapture()) return;
    const safeUrl = cleanHttpUrl(url);
    if (safeUrl && !imageResource.test(safeUrl)) {
      chrome.runtime.sendMessage({
        type: "axondm:capture",
        payload: { url: safeUrl, filename, mime, source: "page-click" },
      });
    }
  };

  const hasDownloadIntent = (element) => {
    if (!element) return false;
    if (
      element.matches(
        "[download], [data-download-url], [data-download], [data-href]",
      )
    )
      return true;
    const label = [
      element.getAttribute("aria-label"),
      element.getAttribute("title"),
      element.innerText,
      element.value,
    ]
      .filter(Boolean)
      .join(" ")
      .trim();
    return /\b(download|save video|save file)\b/i.test(label);
  };

  const bannerFor = new WeakMap();
  const sizeObserverFor = new WeakMap();
  const startedVideos = new Set();
  const playbackStartedAt = new WeakMap();
  const trackedVideos = new Set();
  const drmProtectedVideos = new WeakSet();
  let positionFrame = null;
  let bridgeConnected = false;

  // ==========================================
  // Which video is this? Feeds show many, so the address bar does not say.
  // ==========================================

  /** Like `closest`, but continues outside of shadow roots. */
  function closestDeep(node, selector) {
    for (let at = node; at; at = at.getRootNode().host) {
      const match = at.closest(selector);
      if (match) return match;
    }
    return null;
  }

  /** Path of the current page or a link, if it matches. */
  const matchPath = (value, pattern) => {
    try {
      const url = new URL(value, location.href);
      return pattern.exec(url.pathname + url.search);
    } catch {
      return null;
    }
  };

  /** First link in the card around the video whose address matches. */
  function linkInCard(video, cardSelector, pattern, linkSelector = "a[href]") {
    const card = closestDeep(video, cardSelector);
    for (const link of card?.querySelectorAll(linkSelector) || []) {
      const match = matchPath(link.href, pattern);
      if (match) return match;
    }
    return null;
  }

  /**
   * One rule per site: the address of the post that contains this video, built only
   * from an exact ID. Guessing from nearby links picks the wrong video in a feed.
   */
  const siteRules = [
    {
      host: /(?:^|\.)tiktok\.com$/,
      post(video) {
        const player = closestDeep(video, "[data-player-item-id]");
        const wrapper = closestDeep(video, '[id^="xgwrapper-"]');
        const id =
          player?.getAttribute("data-player-item-id") ||
          /-(\d{15,})$/.exec(wrapper?.id || "")?.[1] ||
          matchPath(location.href, /\/(?:video|photo)\/(\d+)/)?.[1];
        // TikTok redirects to the author, so the name does not matter.
        if (/^\d+$/.test(id || "")) return `https://www.tiktok.com/@_/video/${id}`;
        const live = matchPath(location.href, /^\/@[\w.-]+\/live\b/);
        return live ? `https://www.tiktok.com${live[0]}` : "";
      },
    },
    {
      host: /(?:^|\.)(?:facebook\.com|fb\.watch)$/,
      post(video, info) {
        const pattern =
          /^\/(?:reel\/|watch\/?\?(?:.*&)?v=|[^/]+\/videos\/(?:[^/]+\/)?)(\d+)/;
        const id =
          info.id ||
          (matchPath(location.href, pattern) ||
            linkInCard(video, '[role="article"]', pattern))?.[1];
        return id ? `https://www.facebook.com/watch/?v=${id}` : "";
      },
    },
    {
      host: /(?:^|\.)instagram\.com$/,
      post(video) {
        const pattern = /\/(?:p|reels?|tv)\/([\w-]{5,})/;
        const code = (linkInCard(video, "article", pattern) ||
          matchPath(location.href, pattern))?.[1];
        return code && code !== "audio"
          ? `https://www.instagram.com/reel/${code}/`
          : "";
      },
    },
    {
      host: /(?:^|\.)(?:x|twitter)\.com$/,
      post(video) {
        const pattern = /^\/(\w+)\/status\/(\d+)/;
        // The time of a post links to itself; other links may be quoted posts.
        const match =
          linkInCard(video, "article", pattern, "a[href]:has(time)") ||
          linkInCard(video, "article", pattern) ||
          matchPath(location.href, pattern);
        return match ? `https://x.com/${match[1]}/status/${match[2]}` : "";
      },
    },
    {
      host: /(?:^|\.)reddit\.com$/,
      post(video) {
        const post = closestDeep(video, "shreddit-post[permalink]");
        const match = matchPath(
          post?.getAttribute("permalink") || location.href,
          /^\/(?:r|user)\/[^/]+\/comments\/\w+/,
        );
        return match ? `https://www.reddit.com${match[0]}/` : "";
      },
    },
    {
      host: /(?:^|\.)(?:youtube(?:-nocookie)?\.com|youtu\.be)$/,
      post(video) {
        const pattern = /^\/(?:watch\?(?:.*&)?v=|shorts\/|embed\/|live\/)([\w-]{11})/;
        // The home page plays previews while the pointer is over a video.
        const id = (linkInCard(video, "ytd-video-preview", pattern) ||
          matchPath(location.href, pattern))?.[1];
        return id ? `https://www.youtube.com/watch?v=${id}` : "";
      },
    },
  ];

  /**
   * Ask the script in the page's own world, because its data is invisible from here.
   * The page could forge the answer, so every value is checked.
   */
  function askPage(video) {
    const attribute = "data-axondm-video";
    try {
      video.dispatchEvent(
        new CustomEvent("axondm:identify", { bubbles: true, composed: true }),
      );
      const answer = JSON.parse(video.getAttribute(attribute) || "{}");
      return {
        id: /^\d{5,25}$/.test(answer.id) ? answer.id : "",
        stream: cleanHttpUrl(answer.stream),
        openedAt: Number(answer.openedAt) || 0,
        playlist: cleanHttpUrl(answer.playlist),
        sources: (Array.isArray(answer.sources) ? answer.sources : [])
          .slice(0, 20)
          .map(({ url, height }) => ({
            url: cleanHttpUrl(url),
            height: Number(height) || 0,
          }))
          .filter(({ url, height }) => url && height > 0 && height < 10000)
          .sort((a, b) => b.height - a.height)
          .map((source) => ({ ...source, label: `${source.height}p` })),
      };
    } catch {
      return { id: "", stream: "", openedAt: 0, playlist: "", sources: [] };
    } finally {
      video.removeAttribute(attribute);
    }
  }

  /** Address and stream of one particular video. */
  function describeVideo(video) {
    const info = askPage(video);
    const rule = siteRules.find(({ host }) => host.test(location.hostname));
    const post = rule?.post(video, info) || "";
    // On these sites streams of other posts load all the time, so only an address
    // that certainly belongs to this video may be used.
    const known = knownStream(video, info) || loadedStream(info, !rule);
    if (rule) return { post, stream: known, isListedSite: true, canGuess: false };
    // The player's own list of files, best first, beats the one it is playing.
    const [best] = info.sources;
    const listed =
      info.sources.length > 1 && !failedStreams.has(best.url)
        ? { ...asStream(best.url), qualities: info.sources }
        : null;
    // A video with a file of its own never needs a stream that may be another video.
    const canGuess = !elementSource(video);
    return {
      post,
      stream: listed || known || (canGuess ? capturedStream(video, info) : null),
      isListedSite: false,
      canGuess,
    };
  }

  const asStream = (url, format = "") => ({
    url,
    kind: isManifestUrl(url) ? "manifest" : "media",
    format: format || (isManifestUrl(url) ? "m3u8" : ""),
  });

  function knownStream(video, info) {
    const url = elementSource(video) || info.stream;
    if (!url || failedStreams.has(url)) return null;
    return seenStreams.find((stream) => stream.url === url) || asStream(url);
  }

  /** The playlist whose data this very player received. */
  function loadedStream({ playlist }, allowPart) {
    if (!playlist) return null;
    // The main playlist knows every quality and the sound, a single one may be silent.
    const main = seenStreams.find((stream) => stream.variants?.includes(playlist));
    const own = seenStreams.find((stream) => stream.url === playlist);
    const stream = main || (allowPart ? own || asStream(playlist, "m3u8") : null);
    return stream && !failedStreams.has(stream.url) ? stream : null;
  }

  /** Streams that were loaded when this player was set up. */
  function capturedStream(video, info) {
    const openedAt = info.openedAt || playbackStartedAt.get(video) || Date.now();
    const usable = seenStreams.filter(({ url }) => !failedStreams.has(url));
    const distance = (stream) => Math.abs(stream.time - openedAt);
    const nearest = (streams) =>
      [...streams].sort((a, b) => distance(a) - distance(b))[0];
    const manifest = nearest(
      usable.filter((stream) => stream.kind === "manifest"),
    );
    if (manifest) {
      // The main playlist knows every quality and the audio; its children do not.
      return (
        usable.find((stream) => stream.variants?.includes(manifest.url)) || manifest
      );
    }
    const media = nearest(
      usable.filter(
        (stream) => stream.kind === "media" && stream.format,
      ),
    );
    if (media) return media;
    const url = findPageResourceMediaUrl();
    return url && !failedStreams.has(url) ? asStream(url) : null;
  }

  /** The video's own picture, or the frame on screen, as a small preview. */
  function thumbnailOf(video) {
    const poster = cleanHttpUrl(video.poster);
    if (poster.startsWith("https:")) return poster;
    try {
      const scale = Math.min(
        1,
        400 / Math.max(video.videoWidth, video.videoHeight),
      );
      const canvas = document.createElement("canvas");
      canvas.width = Math.round(video.videoWidth * scale);
      canvas.height = Math.round(video.videoHeight * scale);
      canvas.getContext("2d").drawImage(video, 0, 0, canvas.width, canvas.height);
      for (const quality of [0.75, 0.5, 0.3]) {
        // Fails for videos of other origins, which browsers do not let anyone read.
        const image = canvas.toDataURL("image/jpeg", quality);
        if (image.length <= MAX_THUMBNAIL_CHARS) return image;
      }
    } catch {}
    return undefined;
  }

  function videoTitle(video, post) {
    // In a feed the title of the page is not the title of the video.
    if (post && !isSamePage(post)) {
      const text =
        closestDeep(video, "[post-title]")?.getAttribute("post-title") ||
        closestDeep(video, "article")?.querySelector(
          '[data-testid="tweetText"]',
        )?.textContent;
      return text?.replace(/\s+/g, " ").trim().slice(0, 200) || undefined;
    }
    const tab = document.title.replace(/^\(\d+\)\s*/, "");
    // Shorter than the tab title, but some sites never update it while navigating.
    const shared = document.querySelector('meta[property="og:title"]')?.content;
    const title = shared && (!tab || tab.includes(shared)) ? shared : tab;
    const name = title
      .replace(/\s[-|•]\s(?:YouTube|Facebook|TikTok|Instagram|Vimeo)$/, "")
      .trim();
    // The bare name of the site says nothing about the video.
    const site = location.hostname.split(".").slice(-2)[0];
    return name.toLowerCase() === site ? undefined : name || undefined;
  }

  const isSamePage = (post) => {
    const id = /[\w-]{5,}(?=\/?$)/.exec(post)?.[0];
    return Boolean(id && location.href.includes(id));
  };

  const inLanguage = (value, digits) =>
    value.toLocaleString(texts.languageTag, { minimumFractionDigits: digits, maximumFractionDigits: digits });

  const formatSize = (bytes) =>
    bytes >= 1024 ** 3
      ? texts.unitGb.replace("$1", inLanguage(bytes / 1024 ** 3, 1))
      : texts.unitMb.replace("$1", inLanguage(Math.max(1, bytes / 1024 ** 2), 0));

  function useTexts(stored) {
    if (!stored || typeof stored !== "object") return;
    for (const key of Object.keys(texts))
      if (typeof stored[key] === "string") texts[key] = stored[key];
    for (const video of trackedVideos) bannerFor.get(video)?.showTexts();
  }

  /** Show the resolutions this video can really be downloaded in. */
  function updateVideoQualitySelector(video) {
    const record = bannerFor.get(video);
    const select = record.banner.querySelector(".axondm-quality-select");
    const { qualities } = record.check;
    const shown = JSON.stringify([texts.languageTag, ...qualities.map(({ label, size }) => [label, size])]);
    if (select.dataset.shown === shown) return;
    select.dataset.shown = shown;
    select.hidden = !qualities.length;
    // A single resolution is information, not a choice.
    select.disabled = qualities.length < 2;
    select.replaceChildren(
      ...qualities.map(({ label, size }) => {
        const option = document.createElement("option");
        option.value = label;
        option.textContent = size ? `${label} · ${formatSize(size)}` : label;
        return option;
      }),
    );
    if (!qualities.some(({ label }) => label === record.selectedQuality))
      record.selectedQuality = "";
    if (record.selectedQuality) select.value = record.selectedQuality;
  }

  // ==========================================
  // Can this video be downloaded? Only the app can tell.
  // ==========================================

  const unchecked = () => ({ state: "unknown", qualities: [], from: "" });

  /** What to download for this video, including streams only the worker saw. */
  async function resolveSource(video) {
    const source = describeVideo(video);
    if (source.stream || !source.canGuess) return source;
    const observed = await chrome.runtime.sendMessage({
      type: "axondm:media-source",
    });
    const url = cleanHttpUrl(observed?.url);
    if (!url || failedStreams.has(url)) return source;
    return {
      ...source,
      stream: {
        ...asStream(url),
        kind: observed.kind === "manifest" ? "manifest" : asStream(url).kind,
        qualities: observed.qualities,
      },
      stale: Boolean(observed.stale),
    };
  }

  const requestHeaders = () => ({
    referer: location.href,
    origin: location.origin,
    userAgent: navigator.userAgent,
  });

  /** Check soon, and once, however many events ask for it. */
  function scheduleCheck(video) {
    const record = bannerFor.get(video);
    if (!record || record.checkTimer) return;
    // One check at a time: pages that keep loading streams must not restart it forever.
    if (record.isChecking) {
      record.checkAgain = true;
      return;
    }
    record.checkTimer = setTimeout(async () => {
      record.checkTimer = 0;
      record.isChecking = true;
      try {
        await checkVideo(video, record);
      } catch {
        // Chrome stopped the worker, or the extension was updated while the page was open.
        retryCheck(record);
      } finally {
        record.isChecking = false;
      }
      positionBanner(video, record);
      if (!record.checkAgain) return;
      record.checkAgain = false;
      scheduleCheck(video);
    }, CHECK_DELAY_MS);
  }

  /** Nothing is known yet. Try again soon, but tell the user instead of trying forever. */
  function retryCheck(record) {
    if (record.check.state !== "unknown") return;
    if (Date.now() - record.checkStartedAt < CHECK_BUDGET_MS) record.checkedKey = null;
    else record.check = { ...record.check, state: "unsure" };
  }

  /** Every way out leaves an answer, or a `checkedKey` of null, which is checked again. */
  async function checkVideo(video, record) {
    if (!bridgeConnected || !video.isConnected || isProtected(video)) return;
    const rect = video.getBoundingClientRect();
    if (!isWorthOffering(video, rect)) return;
    // Somebody who looks at the list in the popup waits for an answer.
    if (!isOnScreen(rect) && !record.isAwaited) return;

    for (let attempt = 1; ; attempt++) {
      const { post, stream, isListedSite } = await resolveSource(video);
      const content = `${post} ${video.currentSrc}`;
      const page = post || (isListedSite ? "" : location.href);
      const key = page || stream ? `${page} ${stream?.url || ""}` : "";
      const isSameVideo = record.checkedContent === content;
      if (isSameVideo && record.checkedKey === key && attempt === 1) return;
      // A result for another post says nothing about this one.
      if (record.check.post !== post || !isSameVideo) {
        // The player may only have switched the resolution, so a banner stays until the answer.
        if (record.check.post !== post || record.check.state !== "available")
          record.check = { ...unchecked(), post };
      }
      // A new video or stream gets the full time; a retry, marked by null, does not.
      if (!isSameVideo || (attempt === 1 && record.checkedKey !== null))
        record.checkStartedAt = Date.now();
      // Trying the same address twice would give the same answer.
      const isRepeated = attempt > 1 && record.checkedKey === key;
      record.checkedKey = key;
      record.checkedContent = content;
      // A post that yt-dlp can read needs no other source.
      if (post && record.check.from === "page") return;
      if (!key || isRepeated) {
        record.check = { ...unchecked(), post, state: "unavailable" };
        return;
      }

      const question = {
        url: page || location.href,
        mediaUrl: stream?.url,
        format: stream?.format || undefined,
        headers: requestHeaders(),
        // The post is certain, and its page knows more than the stream.
        wholeList: Boolean(post),
      };
      const answer = await chrome.runtime.sendMessage({ type: "axondm:check-video", question });
      // Another video started in this player while the app was checking.
      if (`${describeVideo(video).post} ${video.currentSrc}` !== content) {
        record.checkedKey = null;
        return;
      }
      if (!answer || (!answer.available && answer.pending)) return retryCheck(record);
      if (answer.available && (stream || answer.source === "page")) {
        record.check = {
          post,
          state: "available",
          from: answer.source,
          qualities: qualitiesOf(video, stream, answer),
        };
        updateVideoQualitySelector(video);
        openBanner(record);
        if (answer.pending) completeList(video, record, content, question);
        return;
      }
      if (stream) failedStreams.add(stream.url);
      const hasTime = Date.now() - record.checkStartedAt < CHECK_BUDGET_MS;
      // Often an advertisement or a preview; another captured stream may work.
      if (!post && stream && attempt < MAX_STREAM_ATTEMPTS && hasTime) continue;
      record.check = {
        ...unchecked(),
        post,
        state: answer.needsSignIn ? "sign-in" : "unavailable",
      };
      return;
    }
  }

  /** The stream answered first. Its page may still know more resolutions. */
  async function completeList(video, record, content, question) {
    const answer = await chrome.runtime
      .sendMessage({ type: "axondm:check-video", question: { ...question, wholeList: true } })
      .catch(() => null);
    const isCurrent = record.checkedContent === content && record.check.state === "available";
    if (!isCurrent || answer?.source !== "page" || !answer.qualities?.length) return;
    record.check = { ...record.check, from: "page", qualities: qualitiesOf(video, null, answer) };
    updateVideoQualitySelector(video);
  }

  function qualitiesOf(video, stream, answer) {
    const valid = (list) => (list || []).filter((entry) => entry?.label && entry.height);
    const checked = valid(answer.qualities);
    if (answer.source === "page") return checked;
    // Only the captured list knows the address of each resolution.
    const captured = valid(stream.qualities);
    const sizeOf = (label) => checked.find((entry) => entry.label === label)?.size;
    const list = captured.length
      ? captured.map((entry) => ({ ...entry, size: entry.size || sizeOf(entry.label) }))
      : checked;
    if (list.length)
      return [...new Map(list.map((entry) => [entry.label, entry])).values()].sort(
        (a, b) => b.height - a.height,
      );
    const height = video.videoHeight;
    if (!height) return [];
    const label = `${Math.min(height, video.videoWidth)}p`;
    return [{ label, height, size: answer.qualities?.[0]?.size, url: stream.url }];
  }

  window.addEventListener("message", (event) => {
    if (!shouldRunCapture()) return;
    if (
      event.data?.source !== "axondm-main-sniffer" &&
      event.data?.source !== "axondm-iframe-media"
    )
      return;
    const url = cleanHttpUrl(event.data.url);
    if (!url || imageResource.test(url) || nonMediaResource.test(url)) return;

    const kind = event.data.kind || (isManifestUrl(url) ? "manifest" : "media");
    // Without a known format the address was only guessed to be media.
    const format =
      (typeof event.data.format === "string" && event.data.format) ||
      (isManifestUrl(url)
        ? "m3u8"
        : /\.(mp4|webm|m4v|mov|mkv)(?:$|[?#])/i.exec(url)?.[1].toLowerCase() || "");
    const audioUrl = cleanHttpUrl(event.data.audioUrl);
    const list = (value) => (Array.isArray(value) ? value : undefined);
    const known = seenStreams.find((stream) => stream.url === url);
    if (isMediaSegmentUrl(url)) return;
    const stream = {
      url,
      kind,
      format,
      audioUrl: audioUrl || known?.audioUrl,
      qualities: list(event.data.qualities) || known?.qualities,
      variants: list(event.data.variants) || known?.variants,
      // Live playlists load again and again; the first time is what counts.
      time: known?.time || Date.now(),
    };
    seenStreams = [stream, ...seenStreams.filter((entry) => entry !== known)].slice(0, 80);
    if (!known || stream.qualities || stream.format !== known.format) {
      for (const video of startedVideos) scheduleCheck(video);
    }

    chrome.runtime.sendMessage({
      type: "axondm:sniffed-media",
      url,
      kind,
      qualities: event.data.qualities,
    });
  });

  function checkBridgeStatus() {
    try {
      chrome.runtime.sendMessage(
        { type: "axondm:bridge-status" },
        (response) => {
          const connected =
            !chrome.runtime.lastError && response?.connected === true;
          if (bridgeConnected === connected) return;
          bridgeConnected = connected;
          if (connected && shouldRunCapture()) installVideoBanners();
          updateAllBanners();
        },
      );
    } catch {
      bridgeConnected = false;
      updateAllBanners();
    }
  }

  /** Web address in the element itself, which certainly belongs to this video. */
  function elementSource(video) {
    const values = [video.currentSrc, video.getAttribute("src")];
    for (const source of video.querySelectorAll("source[src]"))
      values.push(source.getAttribute("src"));
    return (
      values
        .filter((value) => value && !/^(?:blob|data):/i.test(value))
        .map(cleanHttpUrl)
        .find((url) => url && !nonMediaResource.test(url)) || ""
    );
  }

  /** Manifests and media files the page loaded before this script could watch. */
  function findPageResourceMediaUrl() {
    const urls = performance
      .getEntriesByType("resource")
      .slice(-500)
      .reverse()
      .map((resource) => cleanHttpUrl(resource.name))
      .filter(
        (url) =>
          url && !nonMediaResource.test(url) && !isMediaSegmentUrl(url),
      );
    return (
      urls.find(isManifestUrl) ||
      urls.find((url) => videoResource.test(url)) ||
      urls.find((url) =>
        /mime(?:_type)?=video|video[_/-]mp4|videoplayback/i.test(url),
      ) ||
      ""
    );
  }

  function removeVideoBanner(video, forgetVideo = true) {
    sizeObserverFor.get(video)?.disconnect();
    sizeObserverFor.delete(video);
    video.removeEventListener("play", schedulePositionFrame);
    video.removeEventListener("playing", notePlaybackStarted);
    video.removeEventListener("pause", schedulePositionFrame);
    video.removeEventListener("ended", schedulePositionFrame);
    video.removeEventListener("loadedmetadata", schedulePositionFrame);
    trackedVideos.delete(video);
    startedVideos.delete(video);
    bannerFor.get(video)?.host.remove();
    if (forgetVideo) bannerFor.delete(video);
  }

  const isProtected = (video) =>
    drmProtectedVideos.has(video) || video.mediaKeys !== null;

  /** A played video that is more than decoration. */
  function isWorthOffering(video, rect = video.getBoundingClientRect()) {
    const { duration, videoWidth, videoHeight } = video;
    const isTiny =
      rect.width < 160 ||
      rect.height < 90 ||
      (videoWidth > 0 && videoWidth < 64) ||
      (videoHeight > 0 && videoHeight < 64);
    const isShort =
      duration > 0 &&
      (duration < 2 ||
        (duration < 3 && video.muted && video.loop && !video.controls));
    return startedVideos.has(video) && !isTiny && !isShort;
  }

  const isOnScreen = (rect) => rect.bottom >= 0 && rect.top <= innerHeight;

  function positionBanner(video, record) {
    if (!video.isConnected) {
      removeVideoBanner(video);
      return;
    }
    const { host, banner } = record;
    if (!host.isConnected || !banner.isConnected) return;

    const rect = video.getBoundingClientRect();
    banner.hidden =
      !bridgeConnected ||
      record.dismissed ||
      record.check.state !== "available" ||
      isProtected(video) ||
      !isWorthOffering(video, rect) ||
      !isOnScreen(rect);
    if (banner.hidden) return;

    // Anchored on the right, so the banner grows and shrinks to the left.
    const pageWidth = document.documentElement.clientWidth || innerWidth;
    const right = Math.max(8, pageWidth - rect.right + 10);
    const height = banner.offsetHeight || 40;
    const top = Math.max(8, Math.min(innerHeight - height - 8, rect.top + 8));
    banner.style.setProperty("right", `${right}px`, "important");
    banner.style.setProperty("top", `${top}px`, "important");
  }

  function updateAllBanners() {
    for (const video of [...trackedVideos]) {
      const record = bannerFor.get(video);
      if (!video.isConnected) removeVideoBanner(video);
      else if (record) positionBanner(video, record);
    }
    if (
      [...trackedVideos].some(
        (video) => startedVideos.has(video) && !video.paused && !video.ended,
      )
    )
      schedulePositionFrame();
  }

  function schedulePositionFrame() {
    if (positionFrame !== null) return;
    positionFrame = requestAnimationFrame(() => {
      positionFrame = null;
      updateAllBanners();
    });
  }

  function notePlaybackStarted(event) {
    const video = event.currentTarget;
    if (!(video instanceof HTMLVideoElement)) return;
    startedVideos.add(video);
    if (!playbackStartedAt.has(video)) playbackStartedAt.set(video, Date.now());
    scheduleCheck(video);

    const { stream } = describeVideo(video);
    const mediaUrl = stream?.url || "";
    const mediaKind = stream?.kind || "media";

    if (window !== window.top) {
      try {
        window.top.postMessage(
          { source: "axondm-iframe-media", url: mediaUrl, kind: mediaKind },
          "*",
        );
      } catch {}
    }

    if (mediaUrl) {
      chrome.runtime.sendMessage({
        type: "axondm:video-playing",
        url: mediaUrl,
        kind: mediaKind,
      });
    }
    schedulePositionFrame();
  }

  /** Show the full banner for a while, then only its icon. */
  function openBanner(record) {
    record.banner.classList.remove("compact");
    clearTimeout(record.compactTimer);
    record.compactTimer = setTimeout(
      () => record.banner.classList.add("compact"),
      BANNER_OPEN_MS,
    );
  }

  /**
   * Send one video to the app, from the banner or the popup. Resolves to an empty
   * text, or to a short reason that fits on the button.
   */
  async function sendVideo(video) {
    const record = bannerFor.get(video);
    let source;
    try {
      source = await resolveSource(video);
    } catch {
      // The extension was updated while this page was open.
      return texts.reloadFirst;
    }
    try {
      const { post, stream, isListedSite, stale } = source;
      if (!post && !stream && isListedSite) return texts.openFirst;
      const { from, qualities } =
        record.check.post === post ? record.check : unchecked();

      const content = post || stream?.url || location.href;
      if (record.capture.of !== content)
        record.capture = { of: content, id: newId() };
      const capturedAs = stream?.kind === "manifest" ? "manifest" : "sniffer";
      const response = await chrome.runtime.sendMessage({
        type: "axondm:video-download",
        payload: {
          // The page gives the title and formats, the stream is the fallback.
          url: post || location.href,
          mediaUrl: stream?.url,
          audioUrl: stream?.audioUrl,
          format: stream?.format || undefined,
          // The app opens with the resolution that the banner shows.
          quality: record.selectedQuality || qualities[0]?.label,
          qualities: qualities.length ? qualities : stream?.qualities,
          sourceType:
            !stream || (post && from !== "stream") ? "ytdlp" : capturedAs,
          captureId: record.capture.id,
          stale: Boolean(stale),
          title: videoTitle(video, post),
          thumbnail: thumbnailOf(video),
          headers: requestHeaders(),
        },
      });
      return response?.ok ? "" : texts.notRunning;
    } catch (error) {
      console.error("AxonDM: could not send the video", error);
      return texts.sendFailed;
    }
  }

  const newId = () =>
    globalThis.crypto?.randomUUID?.() ||
    `${Date.now()}-${Math.random().toString(36).slice(2)}`;

  function installBanner(video) {
    if (
      !shouldRunCapture() ||
      !(video instanceof HTMLVideoElement) ||
      bannerFor.has(video)
    )
      return;
    const root = document.documentElement;
    if (!root) return;

    if (video.mediaKeys !== null) {
      drmProtectedVideos.add(video);
    }

    const host = document.createElement("axondm-banner-host");
    host.style.cssText =
      "all:initial !important; display:block !important; visibility:visible !important; position:fixed !important; inset:0 !important; z-index:2147483647 !important; pointer-events:none !important;";
    const shadow = host.attachShadow({ mode: "closed" });

    const stylesheet = document.createElement("link");
    stylesheet.rel = "stylesheet";
    stylesheet.href = chrome.runtime.getURL("banner.css");
    shadow.append(stylesheet);

    const banner = document.createElement("div");
    banner.className = "axondm-video-banner";
    banner.setAttribute("role", "group");
    banner.setAttribute("aria-label", "AxonDM");
    banner.dataset.state = "idle";
    const icon = (name, path) =>
      `<svg class="icon-${name}" viewBox="0 0 24 24" aria-hidden="true"><path d="${path}"/></svg>`;
    banner.innerHTML =
      '<button class="axondm-download" type="button">' +
      icon("download", "M12 4v12m-5-5 5 5 5-5M5 20h14") +
      icon("busy", "M12 3a9 9 0 1 0 9 9") +
      icon("done", "m5 12 5 5L20 7") +
      icon("failed", "M12 7v6m0 4h.01") +
      '<span class="axondm-label" role="status" dir="auto"></span></button>' +
      '<select class="axondm-quality-select" hidden></select>' +
      '<button class="axondm-close" type="button" >' +
      icon("close", "M6 6l12 12M18 6 6 18") +
      "</button>";
    shadow.append(banner);

    const download = banner.querySelector(".axondm-download");
    const qualitySelect = banner.querySelector(".axondm-quality-select");
    const close = banner.querySelector(".axondm-close");
    const setState = (state, label) => {
      banner.dataset.state = state;
      banner.querySelector(".axondm-label").textContent = label;
      // Not disabled, because that would drop the keyboard focus.
      download.setAttribute("aria-disabled", String(state !== "idle"));
    };
    const showTexts = () => {
      qualitySelect.setAttribute("aria-label", texts.quality);
      close.setAttribute("aria-label", texts.hide);
      close.title = texts.hideHint;
      if (banner.dataset.state === "idle") setState("idle", texts.downloadVideo);
      if (record.check.qualities.length) updateVideoQualitySelector(video);
    };

    const record = {
      showTexts,
      host,
      banner,
      id: newId(),
      selectedQuality: "",
      check: unchecked(),
      checkedKey: null,
      checkedContent: null,
      checkStartedAt: 0,
      isChecking: false,
      checkAgain: false,
      isAwaited: false,
      checkTimer: 0,
      dismissed: false,
      // Feeds reuse one player for many posts, so the ID belongs to the content.
      capture: { of: "", id: "" },
    };
    bannerFor.set(video, record);
    showTexts();

    qualitySelect.addEventListener("change", (e) => {
      e.stopPropagation();
      record.selectedQuality = qualitySelect.value;
    });

    const sizeObserver = new ResizeObserver(() => {
      if (!video.isConnected) {
        removeVideoBanner(video);
        return;
      }
      if (!host.isConnected) {
        removeVideoBanner(video, false);
        return;
      }
      positionBanner(video, record);
    });
    sizeObserver.observe(video);
    for (
      let parent = video.parentElement;
      parent && parent !== document.documentElement;
      parent = parent.parentElement
    ) {
      sizeObserver.observe(parent);
    }
    sizeObserverFor.set(video, sizeObserver);
    trackedVideos.add(video);

    video.addEventListener("play", schedulePositionFrame);
    video.addEventListener("playing", notePlaybackStarted);
    video.addEventListener("pause", schedulePositionFrame);
    video.addEventListener("ended", schedulePositionFrame);
    video.addEventListener("loadedmetadata", () => {
      // A player in a feed is often reused for the next post.
      playbackStartedAt.delete(video);
      record.check = unchecked();
      record.checkedKey = null;
      schedulePositionFrame();
    });
    video.addEventListener("encrypted", () => {
      drmProtectedVideos.add(video);
      updateAllBanners();
    });

    if (
      !video.paused &&
      !video.ended &&
      video.readyState >= HTMLMediaElement.HAVE_CURRENT_DATA
    ) {
      notePlaybackStarted({ currentTarget: video });
    }

    download.addEventListener("click", async (event) => {
      event.preventDefault();
      event.stopPropagation();
      if (banner.dataset.state !== "idle") return;
      setState("sending", texts.sending);
      const problem = await sendVideo(video);
      setState(problem ? "failed" : "sent", problem || texts.sent);
      setTimeout(() => setState("idle", texts.downloadVideo), RESULT_SHOWN_MS);
    });

    close.addEventListener("click", (event) => {
      event.preventDefault();
      event.stopPropagation();
      record.dismissed = true;
      positionBanner(video, record);
    });

    root.append(host);
    positionBanner(video, record);
  }

  /** Videos of the document and of web components such as Reddit's player. */
  function findVideos(root, found = []) {
    found.push(...root.querySelectorAll("video"));
    for (const element of root.querySelectorAll(":defined"))
      if (element.shadowRoot && element.localName.includes("-"))
        findVideos(element.shadowRoot, found);
    return found;
  }

  function installVideoBanners() {
    if (!shouldRunCapture() || !bridgeConnected) {
      updateAllBanners();
      return;
    }
    document.querySelectorAll("video").forEach(installBanner);
    updateAllBanners();
  }

  const bannerObserver = new MutationObserver((records) => {
    for (const video of [...trackedVideos]) {
      if (!video.isConnected) {
        removeVideoBanner(video);
      }
    }

    for (const record of records) {
      for (const removed of record.removedNodes) {
        if (
          !(removed instanceof Element || removed instanceof DocumentFragment)
        )
          continue;
        if (removed instanceof HTMLVideoElement && !removed.isConnected) {
          removeVideoBanner(removed);
        }
        removed.querySelectorAll?.("video").forEach((video) => {
          if (!video.isConnected) removeVideoBanner(video);
        });
      }
    }
    installVideoBanners();
  });

  bannerObserver.observe(document, { childList: true, subtree: true });
  addEventListener("scroll", updateAllBanners, {
    passive: true,
    capture: true,
  });
  addEventListener("resize", updateAllBanners, { passive: true });

  // ==========================================
  // The popup lists the videos of every frame
  // ==========================================

  /**
   * TikTok shows one caption, for the video in the middle of the page. It may lag
   * behind while scrolling, so it only helps to recognize a video, never names a file.
   */
  function captionOf(video) {
    const { top, bottom } = video.getBoundingClientRect();
    if (top > innerHeight / 2 || bottom < innerHeight / 2) return undefined;
    const caption = document.querySelector('[data-e2e="video-desc"]');
    return caption?.textContent.trim().slice(0, 200) || undefined;
  }

  function describeForPopup(video) {
    const record = bannerFor.get(video);
    if (!record.isAwaited) {
      record.isAwaited = true;
      if (record.checkedKey === null) scheduleCheck(video);
    }
    const { post } = describeVideo(video);
    const content = post || video.currentSrc;
    // Drawing a frame costs time, and the popup asks again and again.
    if (record.preview?.of !== content || !record.preview.image)
      record.preview = { of: content, image: thumbnailOf(video) };
    return {
      id: record.id,
      title: videoTitle(video, post) || captionOf(video),
      thumbnail: record.preview.image,
      duration: Number.isFinite(video.duration) ? video.duration : 0,
      playing: !video.paused && !video.ended,
      qualities: record.check.qualities.map(({ label }) => label),
      state: isProtected(video) ? "protected" : record.check.state,
    };
  }

  chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
    if (sender.id !== chrome.runtime.id) return;
    if (message?.type === "axondm:list-videos") {
      const videos = shouldRunCapture()
        ? [...trackedVideos]
            .filter((video) => video.isConnected && isWorthOffering(video))
            .map(describeForPopup)
        : [];
      // Only one frame can answer directly, so each one sends its own message.
      chrome.runtime.sendMessage({ type: "axondm:videos", videos }).catch(() => {});
      sendResponse(true);
    }
    if (message?.type === "axondm:send-video") {
      const video = [...trackedVideos].find(
        (entry) => bannerFor.get(entry)?.id === message.id,
      );
      if (!video) sendResponse(texts.gone);
      else sendVideo(video).then(sendResponse);
      return true;
    }
  });

  document.addEventListener(
    "click",
    (event) => {
      if (!event.isTrusted) return;
      const target = event.target instanceof Element ? event.target : null;
      const anchor = target?.closest(
        "a[href], a[download], a[data-download-url], a[data-href]",
      );
      const button = target?.closest(
        "button, [role=button], input[type=button], input[type=submit]",
      );
      const explicit =
        (anchor && hasDownloadIntent(anchor)) || hasDownloadIntent(button);
      const href = anchor
        ? cleanHttpUrl(
            anchor.href ||
              anchor.getAttribute("data-download-url") ||
              anchor.getAttribute("data-href") ||
              "",
          )
        : "";
      const linkLooksLikeFile =
        href && (directMedia.test(href) || downloadFile.test(href));
      if (!explicit && !linkLooksLikeFile) return;

      const candidate =
        anchor?.getAttribute("data-download-url") ||
        anchor?.getAttribute("data-href") ||
        anchor?.href ||
        button?.getAttribute("data-download-url") ||
        button?.getAttribute("data-url") ||
        button?.getAttribute("data-href") ||
        button?.closest("form")?.action;
      const media = document.querySelector("video,audio");
      const mediaUrl =
        media instanceof HTMLMediaElement
          ? cleanHttpUrl(media.currentSrc) || cleanHttpUrl(media.src)
          : "";
      const url = cleanHttpUrl(candidate) || (explicit ? mediaUrl : "");
      if (!url || imageResource.test(url)) return;
      if (!bridgeConnected) return;

      const suggestedName =
        anchor?.getAttribute("download") ||
        button?.getAttribute("download") ||
        "";
      const mime =
        anchor?.getAttribute("type") || button?.getAttribute("type") || "";
      send(url, suggestedName, mime);

      if (anchor && href && (explicit || linkLooksLikeFile)) {
        event.preventDefault();
      } else if (button && explicit) {
        event.preventDefault();
      }
    },
    true,
  );
})();
