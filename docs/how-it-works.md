# How downloads work

[Back to the README](../README.md)

## Which way a download takes

| Download | Handled by | Needs |
| --- | --- | --- |
| Files and direct video files (MP4, WebM) | AxonDM itself | nothing else |
| Video pages with complete files, such as YouTube | yt-dlp finds the files, AxonDM downloads them | yt-dlp, FFmpeg, and for YouTube a JavaScript runtime |
| Streams in pieces (HLS, DASH) | yt-dlp, then FFmpeg if that fails | yt-dlp and FFmpeg |

Videos that are private, protected, or not supported can still fail. AxonDM then shows the reason. It does not bypass DRM.

## Parts

AxonDM splits a file and downloads the parts at the same time. It uses as many connections as you allow in the settings. A connection that is done helps with the largest part that is left, and dropped connections are tried again. At the end the parts are joined in the destination folder, and the file gets its final name only when it is complete.

Parts are kept in `axon-dm-temp/<download id>/` in the temporary folder of the system, or in the folder chosen in **Settings → Folders → Download parts**. They are deleted when the download is completed, cancelled, or removed.

- **Space:** joining needs room for the parts and the final file at the same time.
- **Linux:** `/tmp` is often held in memory. Large files may not fit, and a restart loses paused downloads, so choose a folder on a disk.

### Videos with separate sound

Many sites, such as YouTube, offer the video and the sound as two files. AxonDM downloads both at the same time, each in parts, and FFmpeg joins them. If the site refuses, AxonDM asks for new addresses and continues the same parts with fewer connections. If that fails too, yt-dlp downloads the video in its own way. Videos that use your browser sign-in always stay with yt-dlp, so that your cookies do not leave it.

## Pausing and resuming

A file can be split if the server supports byte ranges. It can be continued after a pause if the server also marks the version of the file (ETag or Last-Modified); otherwise a paused download starts over.

Videos through yt-dlp continue where they stopped. Those that need the FFmpeg fallback start over.

Downloads that were running when the app closed are shown as interrupted, and can be continued.

## Speed limit

The limit is shared by everything AxonDM downloads itself. Each video that yt-dlp downloads gets the limit for itself, and FFmpeg fallbacks are not limited.

## Helper programs

If yt-dlp, FFmpeg, or a JavaScript runtime is missing, AxonDM offers to install it, also in **Settings → Browser and video tools**. The download is about 145 MB on Linux and macOS, and 265 MB on Windows.

| Program | Source |
| --- | --- |
| yt-dlp, Deno | their GitHub releases |
| FFmpeg on Linux and Windows | builds of the yt-dlp project |
| FFmpeg on macOS | ffmpeg.martin-riedl.de |

Each file is compared with the SHA-256 checksum published beside it and started once as a test before it is used. The programs are put into the `tools` folder of AxonDM's local app data; delete that folder to remove them. They are used before those already installed on your system, which stay unchanged. AxonDM can use Deno, Node.js, or Bun as the JavaScript runtime.

Opening the settings asks GitHub for the newest version of yt-dlp, and shows a button when there is one.

## Starting with the computer

**Settings → General → Start with the computer** adds AxonDM to the programs your system starts. It then starts without a window and waits in the tray. You can also turn it off in the settings of your system.

Only one AxonDM runs at a time. Opening it again shows the window of the running one.

## Settings and history

Both are saved as JSON files in the app data folder of your user account.

## Source files

All of these are in `src-tauri/src/`:

| File | Purpose |
| --- | --- |
| `lib.rs`, `startup.rs` | Start of the app, tray, single instance, start with the computer |
| `commands.rs`, `persistence.rs` | Actions of the interface, settings and history |
| `models.rs`, `util.rs` | Shared types and path helpers |
| `bridge.rs`, `availability.rs` | Connection to the extension, and its question whether a video can be downloaded |
| `jobs.rs` | Queue, and the life of every download |
| `tracks.rs` | Video and sound files that yt-dlp found, downloaded in parts |
| `transfer.rs` | Downloads with several connections, tested in `transfer_tests.rs` |
| `workspace.rs`, `artifacts.rs` | Temporary folders, free space, and files on the disk |
| `file_download.rs`, `video_download.rs` | Start of a download, and the order in which ways are tried for videos |
| `ytdlp.rs`, `ffmpeg.rs`, `process.rs` | Running the helper programs |
| `tools.rs`, `tool_setup.rs` | Finding and installing them |
| `net.rs`, `media_url.rs`, `playlist.rs` | Safety of addresses and headers, types of streams, and reading playlists |
