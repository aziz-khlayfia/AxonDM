(() => {
  const MESSAGE_SOURCE = "axondm-main-sniffer";
  const mediaExtensionPattern = /\.(?:m3u8|mpd|mp4|webm|m4s|ts)(?:$|[?#])/i;
  const mediaKeywordPattern =
    /(?:videoplayback|playlist|manifest|master|chunk|segment|stream)/i;
  const manifestPathPattern =
    /(?:[\/._-]hls|[\/._-]manifest|[\/._-]playlist|master\.m3u8|index\.m3u8)/i;
  const nonMediaResource =
    /\.(?:png|jpe?g|gif|webp|svg|ico|avif|css|js|woff2?)(?:$|[?#])|origin\.image|\/avatar\/|\/logo\/|static\/media\/|tplv-|manifest\.json|\b(?:pagead|doubleclick|googlesyndication)\b|playback1\.mp4/i;
  // Reduced to 32KB to avoid dropping 64KB–128KB modern player initialization chunks (IDM style)
  const MIN_MEDIA_BYTES = 32 * 1024;

  const reported = new Map();
  const watchedXhrs = new WeakSet();
  let latestAudioStream = { url: "", time: 0 };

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

  function isTinyBinary(contentLength, kind, magic = "") {
    if (
      kind === "manifest" ||
      magic === "hls" ||
      magic === "dash" ||
      magic === "mp4" ||
      magic === "webm"
    ) {
      return false;
    }
    return contentLength > 0 && contentLength < MIN_MEDIA_BYTES;
  }

  function looksLikeFtyp(bytes) {
    return (
      bytes &&
      bytes.length >= 8 &&
      bytes[4] === 0x66 &&
      bytes[5] === 0x74 &&
      bytes[6] === 0x79 &&
      bytes[7] === 0x70
    );
  }

  function looksLikeWebm(bytes) {
    return (
      bytes &&
      bytes.length >= 4 &&
      bytes[0] === 0x1a &&
      bytes[1] === 0x45 &&
      bytes[2] === 0xdf &&
      bytes[3] === 0xa3
    );
  }

  function detectDrm(text) {
    if (!text || typeof text !== "string") return false;
    if (
      /#EXT-X-KEY:METHOD=(?:SAMPLE-AES|AES-128)/i.test(text) &&
      /KEYFORMAT=["'](?:com\.apple\.streamingkeydelivery|urn:uuid:edef8ba9|widevine)/i.test(
        text,
      )
    ) {
      return true;
    }
    if (
      /<ContentProtection[^>]+(?:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed|9a04f079-9840-4286-ab92-e65be0885f95|com\.widevine|com\.microsoft\.playready)/i.test(
        text,
      )
    ) {
      return true;
    }
    return false;
  }

  function parseHlsResolutions(text, baseUrl) {
    const qualities = [];
    if (!text || typeof text !== "string") return qualities;
    const lines = text.split(/\r?\n/);
    for (let i = 0; i < lines.length; i++) {
      const line = lines[i].trim();
      if (line.startsWith("#EXT-X-STREAM-INF:")) {
        const resMatch = /RESOLUTION=(\d+)x(\d+)/i.exec(line);
        const bwMatch = /BANDWIDTH=(\d+)/i.exec(line);
        const height = resMatch ? parseInt(resMatch[2], 10) : 0;
        const width = resMatch ? parseInt(resMatch[1], 10) : 0;
        const bandwidth = bwMatch ? parseInt(bwMatch[1], 10) : 0;
        let streamUrl = "";
        for (let j = i + 1; j < lines.length; j++) {
          const next = lines[j].trim();
          if (next && !next.startsWith("#")) {
            try {
              streamUrl = new URL(next, baseUrl).href;
            } catch {
              streamUrl = next;
            }
            break;
          }
        }
        if (height > 0) {
          qualities.push({
            // An upright 720 × 1280 video is called 720p as well.
            label: `${width ? Math.min(width, height) : height}p`,
            height,
            width,
            bandwidth,
            // A variant with a separate audio group has no sound of its own.
            url: /[:,]AUDIO=/i.test(line) ? baseUrl : streamUrl || baseUrl,
            format: "m3u8",
          });
        }
      }
    }
    qualities.sort((a, b) => b.height - a.height);
    return qualities;
  }

  // ==========================================
  // Which player loads which stream? Known for certain when the data a page received is
  // handed to a player unchanged. Only the identity of the data counts, never its content.
  // ==========================================

  const addressOf = new WeakMap();
  const playlistOfPiece = new Map();

  function rememberData(data, url) {
    if (data instanceof ArrayBuffer && data.byteLength && typeof url === "string" && url)
      addressOf.set(data, url);
  }

  /** Remember which playlist lists a piece of video. */
  function rememberPieces(lines, playlist) {
    if (lines.some((line) => line.startsWith("#EXT-X-STREAM-INF:"))) return;
    for (const line of lines) {
      const piece = line.startsWith("#") ? /^#EXT-X-MAP:.*URI="([^"]+)"/.exec(line)?.[1] : line;
      if (!piece) continue;
      try {
        playlistOfPiece.set(new URL(piece, playlist).href, playlist);
      } catch {}
    }
    for (const oldest of playlistOfPiece.keys()) {
      if (playlistOfPiece.size <= 20000) break;
      playlistOfPiece.delete(oldest);
    }
  }

  const originalArrayBuffer = Response.prototype.arrayBuffer;
  Response.prototype.arrayBuffer = function () {
    const { url } = this;
    const data = originalArrayBuffer.call(this);
    data.then((buffer) => rememberData(buffer, url)).catch(() => {});
    return data;
  };

  const mediaSourceOf = new WeakMap();
  const playlistOfPlayer = new WeakMap();
  for (const type of [window.MediaSource, window.ManagedMediaSource]) {
    if (!Object.hasOwn(type?.prototype ?? {}, "addSourceBuffer")) continue;
    const originalAdd = type.prototype.addSourceBuffer;
    type.prototype.addSourceBuffer = function (...args) {
      const buffer = originalAdd.apply(this, args);
      mediaSourceOf.set(buffer, this);
      return buffer;
    };
  }
  for (const type of [window.SourceBuffer, window.ManagedSourceBuffer]) {
    if (!Object.hasOwn(type?.prototype ?? {}, "appendBuffer")) continue;
    const originalAppend = type.prototype.appendBuffer;
    type.prototype.appendBuffer = function (data) {
      const playlist = playlistOfPiece.get(addressOf.get(ArrayBuffer.isView(data) ? data.buffer : data));
      const player = mediaSourceOf.get(this);
      if (playlist && player) playlistOfPlayer.set(player, playlist);
      return originalAppend.call(this, data);
    };
  }

  /** Every playlist a main HLS playlist refers to. */
  function parseHlsVariants(text, baseUrl) {
    const variants = [];
    const add = (value) => {
      try {
        variants.push(new URL(value, baseUrl).href);
      } catch {}
    };
    const lines = text.split(/\r?\n/).map((line) => line.trim());
    rememberPieces(lines, baseUrl);
    lines.forEach((line, index) => {
      if (line.startsWith("#EXT-X-STREAM-INF:"))
        add(lines.slice(index + 1).find((next) => next && !next.startsWith("#")));
      const media = /^#EXT-X-MEDIA:.*URI="([^"]+)"/.exec(line);
      if (media) add(media[1]);
    });
    return variants.slice(0, 60);
  }

  function parseDashResolutions(text, baseUrl) {
    const qualities = [];
    if (!text || typeof text !== "string") return qualities;
    const regex = /<Representation[^>]+height=["'](\d+)["'][^>]*>/gi;
    let match;
    const seenHeights = new Set();
    while ((match = regex.exec(text)) !== null) {
      const repTag = match[0];
      const height = parseInt(match[1], 10);
      if (height > 0 && !seenHeights.has(height)) {
        seenHeights.add(height);
        const bwMatch = /bandwidth=["'](\d+)["']/i.exec(repTag);
        qualities.push({
          label: `${height}p`,
          height,
          bandwidth: bwMatch ? parseInt(bwMatch[1], 10) : 0,
          url: baseUrl,
          format: "mpd",
        });
      }
    }
    qualities.sort((a, b) => b.height - a.height);
    return qualities;
  }

  function detectFormat(url, contentType = "", magic = "") {
    const lowerUrl = url.toLowerCase();
    const lowerType = contentType.toLowerCase();
    if (
      lowerUrl.includes(".m3u8") ||
      lowerType.includes("mpegurl") ||
      magic === "hls"
    )
      return "m3u8";
    if (
      lowerUrl.includes(".mpd") ||
      lowerType.includes("dash+xml") ||
      magic === "dash"
    )
      return "mpd";
    if (
      lowerUrl.includes(".webm") ||
      lowerType.includes("video/webm") ||
      lowerType.includes("audio/webm") ||
      magic === "webm"
    )
      return "webm";
    if (
      lowerUrl.includes(".mp4") ||
      lowerType.includes("video/mp4") ||
      lowerType.includes("audio/mp4") ||
      lowerType.includes("video/iso.segment") ||
      lowerUrl.includes("mime_type=video_mp4") ||
      lowerUrl.includes("video/tos") ||
      lowerUrl.includes("tiktokcdn") ||
      magic === "mp4"
    )
      return "mp4";
    return "";
  }

  function classifyMedia(value, contentType = "", magic = "") {
    if (nonMediaResource.test(value)) return "";
    if (/\.(?:ts|m4s|cmfv|cmfa|vtt)(?:$|[?#])/i.test(value)) return "";
    const lowerType = contentType.toLowerCase();
    if (
      magic === "hls" ||
      magic === "dash" ||
      /mpegurl|dash\+xml|vnd\.apple\.mpegurl|x-mpegurl/i.test(lowerType) ||
      /\.(?:m3u8|mpd)(?:$|[?#])/i.test(value) ||
      (!/\.(?:mp4|webm|m4v|mov|mkv|m4a|mp3|aac)(?:$|[?#])/i.test(value) &&
        manifestPathPattern.test(value))
    ) {
      return "manifest";
    }
    if (
      /^(?:audio\/(?:mp4|webm|aac)|audio\/)/i.test(lowerType) ||
      /\.(?:m4a|aac|opus|mp3)(?:$|[?#])/i.test(value) ||
      /mime(?:_type)?=audio|audio[_\/-]mp4/i.test(value)
    ) {
      return "audio";
    }
    if (
      magic === "mp4" ||
      magic === "webm" ||
      /^video\//i.test(lowerType) ||
      mediaExtensionPattern.test(value) ||
      mediaKeywordPattern.test(value) ||
      ((lowerType.includes("octet-stream") || !lowerType) &&
        /(?:video\/tos|tiktokcdn|videoplayback|mime(?:_type)?=video|bytestart|fbcdn\.net|facebook\.com|cdninstagram\.com|instagram\.com)/i.test(
          value,
        ))
    ) {
      return "media";
    }
    return "";
  }

  function report(
    value,
    source = "network",
    contentType = "",
    contentLength = 0,
    magic = "",
    qualities = undefined,
    variants = undefined,
  ) {
    if (typeof value !== "string" || value.length > 8192) return;
    if (nonMediaResource.test(value)) return;
    let url;
    try {
      url = new URL(value, location.href);
    } catch {
      return;
    }
    if (!/^https?:$/.test(url.protocol)) return;
    const href = cleanStreamUrl(url.href);
    const mediaKind = classifyMedia(href, contentType, magic);
    if (!mediaKind) return;
    if (isTinyBinary(contentLength, mediaKind, magic)) return;

    const now = Date.now();
    if (mediaKind === "audio") {
      latestAudioStream = { url: href, time: now };
      return;
    }

    const format = detectFormat(href, contentType, magic);
    // The response knows more than the request, so it must not count as a repeat.
    const key = [href, format, qualities?.length || 0].join(" ");
    if (reported.has(key) && now - reported.get(key) < 800) return;
    reported.set(key, now);
    for (const [seenKey, time] of reported) {
      if (now - time > 15000) reported.delete(seenKey);
    }

    const associatedAudio =
      now - latestAudioStream.time < 12000 && latestAudioStream.url !== href
        ? latestAudioStream.url
        : undefined;

    window.postMessage(
      {
        source: MESSAGE_SOURCE,
        url: href,
        kind: mediaKind,
        format,
        audioUrl: associatedAudio,
        qualities: qualities && qualities.length ? qualities : undefined,
        variants: variants && variants.length ? variants : undefined,
      },
      "*",
    );
  }

  async function inspectFetchResponse(response, requestUrl) {
    const contentType = response.headers?.get("content-type") || "";
    const contentLength =
      parseInt(response.headers?.get("content-length") || "0", 10) || 0;
    const finalUrl = response.url || requestUrl;
    const lowerType = contentType.toLowerCase();

    if (
      /^(?:video|audio)\//i.test(lowerType) ||
      /mpegurl|dash\+xml|octet-stream/i.test(lowerType)
    ) {
      // Check if it's a manifest to extract resolutions
      if (/mpegurl|dash\+xml/i.test(lowerType)) {
        try {
          const clone = response.clone();
          const text = await clone.text();
          if (detectDrm(text)) return;
          const qualities = /mpegurl/i.test(lowerType)
            ? parseHlsResolutions(text, finalUrl)
            : parseDashResolutions(text, finalUrl);
          report(
            finalUrl,
            "fetch-response-manifest",
            contentType,
            contentLength,
            /mpegurl/i.test(lowerType) ? "hls" : "dash",
            qualities,
            /mpegurl/i.test(lowerType) ? parseHlsVariants(text, finalUrl) : [],
          );
          return;
        } catch {}
      }
      report(finalUrl, "fetch-response", contentType, contentLength);
      return;
    }

    const mightBeHiddenMedia =
      mediaExtensionPattern.test(finalUrl) ||
      mediaKeywordPattern.test(finalUrl) ||
      /text|json|xml/i.test(lowerType) ||
      !lowerType;
    if (!mightBeHiddenMedia) return;

    try {
      const reader = response.clone().body?.getReader();
      if (!reader) return;
      // Copied now, because the page has used up the response a moment later.
      const whole = response.clone();
      const { value } = await reader.read();
      reader.cancel().catch(() => {});
      const isPlaylist =
        value?.length &&
        /^\uFEFF?#EXTM3U|<MPD/.test(new TextDecoder().decode(value.slice(0, 1024)));
      if (!isPlaylist) whole.body?.cancel().catch(() => {});
      if (!value || value.length === 0) return;

      const textHead = new TextDecoder("utf-8", { fatal: false }).decode(
        value.slice(0, 64),
      );
      if (/^\uFEFF?#EXTM3U/.test(textHead)) {
        let qualities = [];
        let variants = [];
        try {
          const fullText = await whole.text();
          if (detectDrm(fullText)) return;
          qualities = parseHlsResolutions(fullText, finalUrl);
          variants = parseHlsVariants(fullText, finalUrl);
        } catch {}
        report(
          finalUrl,
          "fetch-response-manifest",
          "application/vnd.apple.mpegurl",
          value.length,
          "hls",
          qualities,
          variants,
        );
        return;
      }
      if (textHead.includes("<MPD") && textHead.includes("xmlns")) {
        let qualities = [];
        try {
          const fullText = await whole.text();
          if (detectDrm(fullText)) return;
          qualities = parseDashResolutions(fullText, finalUrl);
        } catch {}
        report(
          finalUrl,
          "fetch-response-dash",
          "application/dash+xml",
          value.length,
          "dash",
          qualities,
        );
        return;
      }
      if (looksLikeFtyp(value)) {
        report(
          finalUrl,
          "fetch-response-ftyp",
          "video/mp4",
          contentLength,
          "mp4",
        );
        return;
      }
      if (looksLikeWebm(value)) {
        report(
          finalUrl,
          "fetch-response-webm",
          "video/webm",
          contentLength,
          "webm",
        );
      }
    } catch {}
  }

  // ==========================================
  // Identifying a player for the isolated content script
  // ==========================================

  const openedPlayers = new Map();
  const originalCreateObjectURL = URL.createObjectURL;
  URL.createObjectURL = function (object) {
    const url = originalCreateObjectURL.call(this, object);
    if (
      (typeof MediaSource === "function" && object instanceof MediaSource) ||
      (typeof ManagedMediaSource === "function" &&
        object instanceof ManagedMediaSource)
    ) {
      openedPlayers.set(url, { time: Date.now(), player: new WeakRef(object) });
      if (openedPlayers.size > 100) openedPlayers.delete(openedPlayers.keys().next().value);
    }
    return url;
  };

  /** React components around an element, from the inside out. */
  function* reactProps(element) {
    let fiber;
    for (let node = element; node && !fiber; node = node.parentElement) {
      const key = Object.keys(node).find((name) => name.startsWith("__reactFiber$"));
      if (key) fiber = node[key];
    }
    for (let depth = 0; fiber && depth < 40; depth++, fiber = fiber.return)
      if (fiber.memoizedProps) yield fiber.memoizedProps;
  }

  /** ID and complete file of a Facebook or Instagram player, from its own settings. */
  function metaPlayer(video) {
    const found = { id: "", stream: "" };
    for (const props of reactProps(video)) {
      const metadata =
        props.coreVideoPlayerMetaData ||
        props.coreVideoPlayerProps?.coreVideoPlayerMetaData ||
        props;
      const id = metadata.videoFBID;
      // A second ID belongs to something around this player, not to it.
      if (id && found.id && String(id) !== found.id) break;
      if (id) found.id = String(id);
      const files = [props, ...(Array.isArray(props.implementations) ? props.implementations : [])]
        .map((entry) => entry?.data || entry)
        .filter((data) => data?.hdSrc || data?.sdSrc);
      if (files.length) found.stream ||= files[0].hdSrc || files[0].sdSrc;
      if (found.id && found.stream) break;
    }
    return found;
  }

  /** Files for each resolution, as listed by the page or by a common player. */
  function playerSources(video) {
    const lists = [
      [...video.querySelectorAll("source")].map((source) => ({
        url: source.src,
        height: ["size", "res", "label", "title"]
          .map((name) => source.getAttribute(name))
          .find(Boolean),
      })),
    ];
    try {
      const container = video.closest(".jwplayer");
      const item = container && window.jwplayer?.(container.id)?.getPlaylistItem?.();
      lists.push(item?.allSources || item?.sources);
    } catch {}
    try {
      lists.push(window.videojs?.getPlayer?.(video)?.currentSources?.());
    } catch {}
    return lists
      .flatMap((list) => (Array.isArray(list) ? list : []))
      .map((entry) => ({
        url: String(entry.url || entry.file || entry.src || ""),
        height: Number(
          /\d{3,4}/.exec(String(entry.height || entry.res || entry.label || ""))?.[0],
        ),
      }))
      .filter((entry) => entry.url && entry.height && !/\.(?:m3u8|mpd)/i.test(entry.url))
      .slice(0, 20);
  }

  window.addEventListener(
    "axondm:identify",
    (event) => {
      const video = event.composedPath()[0];
      if (!(video instanceof HTMLVideoElement)) return;
      let answer = {};
      try {
        if (/(?:^|\.)(?:facebook|instagram)\.com$/.test(location.hostname))
          answer = metaPlayer(video);
        else answer.sources = playerSources(video);
        const opened = openedPlayers.get(video.currentSrc);
        answer.openedAt = opened?.time;
        answer.playlist = playlistOfPlayer.get(opened?.player.deref());
      } catch {}
      video.setAttribute("data-axondm-video", JSON.stringify(answer));
    },
    true,
  );

  const originalFetch = window.fetch;
  if (typeof originalFetch === "function") {
    window.fetch = function (...args) {
      const input = args[0];
      const requestUrl =
        typeof input === "string" ? input : input?.url || String(input);
      if (requestUrl) report(requestUrl, "fetch");
      const responsePromise = originalFetch.apply(this, args);
      responsePromise
        .then((response) => inspectFetchResponse(response, requestUrl))
        .catch(() => {});
      return responsePromise;
    };
  }

  const originalOpen = XMLHttpRequest.prototype.open;
  const originalSend = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function (method, url, ...rest) {
    if (typeof url === "string") {
      this.__axondmMediaUrl = url;
      report(url, "xhr");
      if (!watchedXhrs.has(this)) {
        watchedXhrs.add(this);
        this.addEventListener("readystatechange", () => {
          if (this.readyState !== XMLHttpRequest.HEADERS_RECEIVED) return;
          let contentType = "";
          let contentLength = 0;
          try {
            contentType = this.getResponseHeader("content-type") || "";
            contentLength =
              parseInt(this.getResponseHeader("content-length") || "0", 10) ||
              0;
          } catch {}
          if (
            /^(?:video|audio)\//i.test(contentType) ||
            /mpegurl|dash\+xml|octet-stream/i.test(contentType)
          ) {
            report(
              this.responseURL || this.__axondmMediaUrl,
              "xhr-response",
              contentType,
              contentLength,
            );
          }
        });
        this.addEventListener("load", () => {
          try {
            const finalUrl = this.responseURL || this.__axondmMediaUrl;
            const length =
              parseInt(this.getResponseHeader("content-length") || "0", 10) ||
              0;
            if (
              (this.responseType === "" || this.responseType === "text") &&
              length < 2_000_000 &&
              typeof this.responseText === "string"
            ) {
              const head = this.responseText.slice(0, 64);
              if (head.startsWith("#EXTM3U")) {
                if (detectDrm(this.responseText)) return;
                const qualities = parseHlsResolutions(
                  this.responseText,
                  finalUrl,
                );
                report(
                  finalUrl,
                  "xhr-manifest",
                  "application/vnd.apple.mpegurl",
                  this.responseText.length,
                  "hls",
                  qualities,
                  parseHlsVariants(this.responseText, finalUrl),
                );
                return;
              }
              if (head.includes("<MPD")) {
                if (detectDrm(this.responseText)) return;
                const qualities = parseDashResolutions(
                  this.responseText,
                  finalUrl,
                );
                report(
                  finalUrl,
                  "xhr-dash",
                  "application/dash+xml",
                  this.responseText.length,
                  "dash",
                  qualities,
                );
                return;
              }
            }
            if (this.response instanceof ArrayBuffer) {
              rememberData(this.response, finalUrl);
              const bytes = new Uint8Array(this.response.slice(0, 16));
              // Some players load even their playlists as plain bytes.
              if (
                this.response.byteLength < 2_000_000 &&
                String.fromCharCode(...bytes).startsWith("#EXTM3U")
              ) {
                const text = new TextDecoder().decode(this.response);
                if (detectDrm(text)) return;
                report(
                  finalUrl,
                  "xhr-manifest",
                  "application/vnd.apple.mpegurl",
                  text.length,
                  "hls",
                  parseHlsResolutions(text, finalUrl),
                  parseHlsVariants(text, finalUrl),
                );
                return;
              }
              if (looksLikeFtyp(bytes)) {
                report(finalUrl, "xhr-ftyp", "video/mp4", length, "mp4");
              } else if (looksLikeWebm(bytes)) {
                report(finalUrl, "xhr-webm", "video/webm", length, "webm");
              }
            }
          } catch {}
        });
      }
    }
    return originalOpen.call(this, method, url, ...rest);
  };
  XMLHttpRequest.prototype.send = function (...args) {
    return originalSend.apply(this, args);
  };
})();
