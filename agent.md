# Agent and contributor practices

## Project boundaries

- Keep the desktop UI in `src/`, native commands and download-engine code in focused `src-tauri/src/` modules, and browser integration in `extension/`.
- Change the extension in `extension/chromium/`, which all browsers share. `extension/firefox/` and `extension/safari/` hold only what differs: `manifest.patch.json`, or a file that replaces the shared one. Never edit `extension/dist/`; `scripts/build-extension.mjs` creates it. Check that a browser API exists in Firefox 140 and Safari 18.4 before using it, and use it optionally where it does not.
- Build repeated UI patterns as components in `src/components/`; keep shared download/settings types and formatting helpers in `src/models.ts` instead of duplicating them across screens.
- Keep browser-to-desktop HTTP communication on the loopback interface only. Validate request origin, payload size, and accept only `http` and `https` download URLs.
- Keep the extension bridge endpoints explicit (`/capture` for direct links, `/download` for video page jobs, and `/check` for availability). Keep the page URL as the source/referer; an eligible HTTP(S) player URL may be passed separately as `media_url`. Never pass `blob:` URLs as file URLs.
- Capture explicit user download actions and links with recognizable file suffixes through `/capture`; let ordinary navigation links proceed. A label such as "Download" is not enough, because it often leads to a page. Use `chrome.downloads` as a fallback for downloads initiated by page scripts or extensionless responses: pause only while the app is known to be connected and never in Firefox, which cannot always resume, and never delete a file the browser completed. The desktop must show a filename/destination confirmation for `/capture`; the video banner remains a separate `/download` workflow.
- For a captured file without a browser-provided name, resolve `Content-Disposition` with a bounded HEAD request and a one-byte Range GET fallback; inspect response headers only and never consume the file body for name lookup. Prefer a user's download attribute/browser filename over metadata-derived names.
- Show video capture banners only while the loopback `/health` endpoint is reachable and after the corresponding video fires `playing`; gate per-tab media candidate storage until playback starts and refresh the player's candidate stream metadata at that point. Cache health checks in the extension worker so frames do not flood the bridge. Use a high z-index, and hide existing banners promptly when the app disconnects.
- Identify a video from its own player or post, never from the address bar or the nearest link: feeds show many videos and reuse players. Per-site rules live in `siteRules` in `extension/chromium/content.js`; if none finds an exact ID, use only a stream that certainly belongs to that player, or ask the user to open the video. The capture ID belongs to the content, not to the player element.
- The MAIN-world script may read a player's own React settings for its video ID and file address only. It answers `axondm:identify` through an attribute on the video; validate the answer like any page data.
- A preview image is an `https:` address or a small JPEG frame drawn by the extension. Check it in `bridge.rs`, and keep a whole request below the 48 KB limit.
- When a media element exposes only a `blob:` URL, prefer its HTTP(S) `<source>` URL or a recent HTTP(S) media/manifest resource from that document. Keep the page URL as referer and do not claim support for a source yt-dlp cannot extract.
- Keep the MAIN-world extension sniffer limited to URL and media-type candidates from fetch, XHR, and media-source assignment. The page can forge `postMessage` data, so treat all relayed values as untrusted and validate again in the worker and native command. Never inspect stream bodies, cookies, authorization headers, or DRM data.
- Show the banner only after the app confirmed through the loopback `/check` endpoint that the video can be downloaded, and list only resolutions from that answer. `availability.rs` checks the stream and the page at the same time. It asks for one byte of video and never reads more of it; only playlists, recognized by their content, are read as text by `playlist.rs`. The answer contains no addresses. A tested stream answers at once, and the page may add resolutions later; for a known post (`wholeList`) the page is preferred. Keep the delay, the cache, and the limit on parallel yt-dlp processes, because feeds start many videos.
- Every check of a video must end in an answer the popup can show. The app answers `/check` within 24 seconds, because Chrome stops an extension worker that waits 30; `pending` means that asking again may help. After the time budget the state is `unsure`, and the user may still try the download.
- Which player loads which stream is known for certain when `sniffer.js` sees the same data arrive and go into the player. It compares only the identity of the data, never its content. Prefer this over guessing by time.
- Never replace a video that has a file of its own with a captured stream or a generic page guess; it may be another video.
- Raise `version` in `extension/chromium/manifest.json` with every change to the extension. The popup compares it with the running version and offers a restart, because Chrome keeps old scripts until then.
- Send videos from the banner and the popup through the same `sendVideo` in `extension/chromium/content.js`. The popup asks all frames for their videos and must work without a page reload.
- Keep the banner's download icon in place when it expands; other controls open to its left, so a click never lands on a different button.
- Put the banner and its stylesheet inside Shadow DOM; load extension styles as web-accessible assets and keep the host positioned over the page without intercepting pointer input outside the banner.
- Keep download history and user settings in the per-user app data directory. Treat interrupted entries as interrupted; do not make an incomplete file look completed.
- Route files using the configured default folder and extension category rules. A per-download destination should take precedence over category and default folders.
- When changing window close behavior, retain a clear tray action to reopen the window and an explicit tray action to quit the process.
- Start with the computer and the single running instance only through `startup.rs`. The system decides whether it is on, so read it there and never from the saved settings. The window is created hidden; show it unless the system started the app.
- Use the platform folder chooser for destination selection. Treat cancel as a no-op, keep destination fields read-only when selection must go through Browse, and document any required Linux chooser utility.
- Treat every URL, filename, header, and browser message as untrusted input. Sanitize filenames, avoid path traversal, and never log credentials or signed URL query values.
- Request only the browser permissions required for download capture. If observing media response metadata, inspect only URLs and media-related Content-Type or Content-Disposition values, never response bodies or headers containing credentials. Never read cookies implicitly; cookie-based downloads require a clear per-download opt-in and must keep cookie contents inside the local yt-dlp process, never in the extension bridge or logs.

## Rust and download engine

- Use async I/O for network transfers; do not block the Tauri async runtime with synchronous file or network work.
- Keep command inputs and event payloads serializable, small, and versionable. Emit progress at a bounded rate rather than once per tiny network chunk.
- Handle cancellation, write errors, HTTP status errors, redirects, and destination conflicts explicitly. Do not mark a partial transfer as complete.
- Check destination collisions before writing. Require an explicit replace or numbered-copy choice; never silently overwrite an existing file.
- Send every plain HTTP transfer through `transfer.rs`, and every job through the queue in `jobs.rs`; do not add a second download loop. Keep the shared client on HTTP/1.1, because HTTP/2 would put all segments on one connection.
- Keep all partial data, including that of yt-dlp and FFmpeg, in the folder from `workspace.rs`. It is private to the user, and only a recorded path of the form `axon-dm-temp/<id>` may ever be deleted.
- Keep part numbers stable: the number in the interface is the number in the file name. Delete parts only after the joined file has its final name.
- Join into a `.part` file beside the destination and publish the final name only after the size is verified. Validate URLs, filter headers, and redact logs with the helpers in `net.rs`.
- Never persist or forward site cookies. Run external tools through `process.rs`, and do not add FFmpeg's `-reconnect_at_eof`, which hangs on finished HLS segments.
- Install helper programs only through `tool_setup.rs`, only after the user asked for it, and only into the managed `tools` folder. Never start or keep a download that does not match the checksum its project publishes, take only expected program names out of an archive, and never change tools outside that folder. Find programs through `tools.rs` and start them with `process::command`, which avoids console windows on Windows.
- Tauri expects camelCase argument names from `invoke`; a misspelled optional argument silently becomes `None`.
- Check that `yt-dlp` and `ffmpeg` are available before starting a video job, parse progress without blocking the runtime, and use argument arrays rather than shell command strings.
- Complete files that yt-dlp finds are downloaded by `tracks.rs` through `transfer.rs`. Streams in pieces, live videos, and everything that needs cookies stay with yt-dlp, which is also the fallback. What yt-dlp found is passed to it through standard input, because it holds signed addresses.
- Route yt-dlp page extraction, manifest capture, and direct-file transfer separately. Direct MP4/WebM HTTP transfers do not require yt-dlp or FFmpeg; manifest fallback and separate-track merging require FFmpeg.
- Do not forward browser cookies or authorization headers implicitly. Explain when a video is unavailable because it is private, cookie-gated, or protected.
- Split a file only if the server answers with byte ranges, and validate every `Content-Range` and the total size. Continuing it after a pause also needs a stable ETag/Last-Modified validator with `If-Range`. Use as many connections as the settings allow, also for the video and the sound together, and atomically persist only non-secret resume metadata. Do not put signed URLs in resume metadata.
- Keep download state behind an engine/state abstraction. If SQLite is added, use migrations and parameterized SQL; never interpolate user input into SQL.
- Make the loopback bridge bind explicitly to `127.0.0.1`, validate message size and shape, and reject requests from ordinary web page origins.

## Frontend

- Use typed models for commands and events; keep UI state synchronized with engine state rather than inventing successful states after failed commands.
- Show errors to the user and preserve useful context. Do not use demo data as if it were a real download or persistent history.
- Split Tauri state models, persistence, bridge handling, commands, and transfer runners into focused modules. Keep `lib.rs` responsible for app lifecycle and module wiring.
- Take every colour from the tokens at the top of `src/style.css`, which define both themes; keep text at 4.5:1 contrast or better in each. `extension/chromium/popup.css` repeats the same values.
- Use `Select` and `Segmented` from `components/Select.tsx` instead of a native `<select>`, whose open list every system draws differently. The banner styles its native select with `appearance: base-select`, and must stay wide while that list is open.
- Build dialogs with `components/Dialog.tsx`, which uses the native modal `<dialog>`. It puts the focus on the dialog itself, or on the element marked `data-autofocus`, so no button shows a border until the Tab key is used. Make controls keyboard-accessible with labels and focus states.
- Explain failures in plain language through `errors.ts`, and keep the reason on the download instead of only in a notification.
- Write no text into components. Add every message to `src/locales/en.ts` and to all other languages, and read it with `t` or `rich` from `i18n.tsx` while rendering, never in a constant of a module. Use plural forms for counts, format numbers, sizes, and dates with the helpers there, and run `pnpm check:locales`. The texts of the extension are in `extension/chromium/_locales`, and follow the language of the app: `/health` names it, the worker shares the texts with the pages through `storage.local`, and `chrome.i18n` is only the start value. The banner keeps its left-to-right arrangement in every language, because its icon must not move. Until the restart after an update, the popup is new but the running extension is old, so the popup must take its texts from disk then.
- Statuses, categories, and filters are fixed identifiers; translate them only for display with `nameOf`. The engine writes English messages: when you add or change one that people can see, update its pattern in `errors.ts`.
- The interface also runs right to left. Use logical CSS properties such as `margin-inline-start` instead of left and right, multiply horizontal movement by `--forward`, and mark names, paths, and addresses with the class `literal`.
- Do not load fonts or scripts from other servers. The only remote content is the thumbnail of a video the user is about to download.
- Open files by download ID, never by a path sent from the interface.
- Do not put credentials, tokens, or private URLs in logs, fixtures, screenshots, or committed configuration.

## Changes and verification

- Keep the release workflow split: build jobs have read-only access, and only `publish`, which runs no project code, may write. It creates drafts only and never changes a published release. Never commit the extension key or print it.
- Keep dependencies minimal and explain additions in the change summary.
- Keep `README.md` a short start page; details belong in `docs/`. Update this file and them when architecture, setup, browser permissions, or supported features change.
- Before describing a feature as supported, verify the command, event payload, error behavior, and relevant platform configuration together.
- Never claim a build or test passed unless it was actually run. If a required toolchain is unavailable, state that limitation clearly.
