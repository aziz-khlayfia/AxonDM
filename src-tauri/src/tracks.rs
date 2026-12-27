//! Downloads the files yt-dlp found with several connections. yt-dlp itself uses only one
//! for a complete file, and takes the video and the sound one after the other.
use crate::{
    artifacts::deliver,
    ffmpeg,
    jobs::report,
    media_url::is_manifest_url,
    models::{Download, Engine},
    net::{self, media_header_pairs, parse_public_url, safe_headers},
    process::Exit,
    transfer::{self, Outcome, Part, Progress, Transfer, TransferError},
    workspace, ytdlp,
};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Arc, Mutex},
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Semaphore;

/// A track with its own folder for parts, so the number of a part is also its file name.
const VIDEO: &str = "video";
const AUDIO: &str = "audio";

/// The sound is small; it must not take the connections the video needs.
const AUDIO_CONNECTIONS: usize = 2;

#[derive(Clone, Serialize)]
pub(crate) struct TrackPart {
    #[serde(flatten)]
    part: Part,
    track: Option<&'static str>,
}

fn labelled(track: Option<&'static str>, parts: Vec<Part>) -> impl Iterator<Item = TrackPart> {
    parts.into_iter().map(move |part| TrackPart { part, track })
}

/// Parts of a download that is not running, read from its folder.
pub(crate) async fn saved_parts(folder: &Path) -> Vec<TrackPart> {
    let mut parts: Vec<_> = labelled(None, transfer::saved_parts(folder).await).collect();
    for track in [VIDEO, AUDIO] {
        let saved = transfer::saved_parts(&folder.join(track)).await;
        parts.extend(labelled(Some(track), saved));
    }
    parts
}

#[derive(Debug, PartialEq)]
struct Track {
    url: String,
    headers: Vec<(&'static str, String)>,
    extension: String,
    request_size: Option<u64>,
    has_video: bool,
    has_audio: bool,
}

/// `None` for everything only yt-dlp can fetch: streams in pieces, live videos, and
/// files that need cookies, which must not leave yt-dlp.
fn read_track(format: &serde_json::Value) -> Option<Track> {
    let text = |key: &str| format.get(key).and_then(|value| value.as_str());
    let is_file = matches!(text("protocol"), Some("http" | "https"));
    let has_pieces = format.get("fragments").is_some_and(|list| !list.is_null());
    if !is_file || has_pieces || text("cookies").is_some_and(|cookies| !cookies.is_empty()) {
        return None;
    }
    let headers = format
        .get("http_headers")
        .and_then(|headers| serde_json::from_value(headers.clone()).ok());
    let has = |key: &str| text(key).is_none_or(|codec| codec != "none");
    let extension = text("ext")
        .filter(|ext| {
            (2..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric())
        })
        .unwrap_or("mp4");
    Some(Track {
        url: parse_public_url(text("url")?, "media URL").ok()?.into(),
        headers: media_header_pairs(safe_headers(headers).as_ref(), None),
        extension: extension.to_ascii_lowercase(),
        request_size: format
            .pointer("/downloader_options/http_chunk_size")
            .and_then(|size| size.as_u64())
            .filter(|size| *size > 0),
        has_video: has("vcodec"),
        has_audio: has("acodec"),
    })
}

/// One complete file, or a video and a sound track.
fn read_tracks(info: &[u8]) -> Option<Vec<Track>> {
    let info: serde_json::Value = serde_json::from_slice(info).ok()?;
    if info.get("is_live").and_then(|live| live.as_bool()) == Some(true) {
        return None;
    }
    let formats = match info
        .get("requested_formats")
        .and_then(|list| list.as_array())
    {
        Some(list) => list.iter().map(read_track).collect::<Option<Vec<_>>>()?,
        None => vec![read_track(&info)?],
    };
    match &formats[..] {
        [_] => Some(formats),
        [video, audio] if video.has_video && !audio.has_video && audio.has_audio => Some(formats),
        _ => None,
    }
}

/// Bytes, speed, and parts of all tracks together.
fn combine(tracks: &[(Option<&'static str>, Progress)]) -> (Progress, Vec<TrackPart>) {
    let all = || tracks.iter().map(|(_, progress)| progress);
    let downloaded = all().map(|progress| progress.downloaded).sum();
    let total: Option<u64> = all().map(|progress| progress.total).sum();
    let speed: u64 = all().map(|progress| progress.speed).sum();
    let progress = Progress {
        downloaded,
        total,
        speed,
        eta: total
            .filter(|_| speed > 0)
            .map(|total| total.saturating_sub(downloaded) / speed),
        joining: all().all(|progress| progress.joining),
        ..Default::default()
    };
    let parts = tracks
        .iter()
        .flat_map(|(track, progress)| labelled(*track, progress.parts.clone()))
        .collect();
    (progress, parts)
}

fn show(app: &AppHandle, item: &mut Download, progress: Progress, parts: Vec<TrackPart>) {
    item.downloaded = progress.downloaded;
    item.total = progress.total;
    item.speed = progress.speed;
    item.eta = progress.eta;
    item.joining = progress.joining;
    item.fragments = None;
    item.progress = progress
        .total
        .filter(|total| *total > 0)
        .map(|total| (progress.downloaded as f64 / total as f64 * 100.0).min(99.9));
    let _ = app.emit(
        "parts-update",
        serde_json::json!({ "id": item.id, "parts": parts }),
    );
    report(app, item);
}

/// How many connections each track may open. Together they never exceed the setting,
/// because every connection also needs one of the shared slots.
fn share(connections: usize, tracks: usize) -> Vec<usize> {
    let connections = connections.max(1);
    match tracks {
        2 => vec![connections, AUDIO_CONNECTIONS.min(connections / 2).max(1)],
        _ => vec![connections],
    }
}

/// Returns `None` when the user stopped the job.
async fn fetch(
    app: &AppHandle,
    item: &mut Download,
    tracks: &[Track],
    folder: &Path,
    connections: usize,
    stop: &AtomicBool,
) -> Result<Option<PathBuf>, String> {
    let engine = app.state::<Engine>();
    let (directory, name, replace) = (
        PathBuf::from(&item.path),
        item.name.clone(),
        item.replace_existing,
    );
    let labels: &[Option<&'static str>] = match tracks.len() {
        1 => &[None],
        _ => &[Some(VIDEO), Some(AUDIO)],
    };
    let slots = Arc::new(Semaphore::new(connections.max(1)));
    let mut transfers = Vec::new();
    for ((track, label), limit) in tracks
        .iter()
        .zip(labels)
        .zip(share(connections, tracks.len()))
    {
        let (parts, output) = match label {
            None => (
                folder.to_path_buf(),
                directory.join(format!("{name}.{}", track.extension)),
            ),
            Some(label) => {
                let parts = folder.join(label);
                tokio::fs::create_dir_all(&parts)
                    .await
                    .map_err(|error| format!("Could not write to {}: {error}", parts.display()))?;
                (parts, folder.join(format!("{label}.{}", track.extension)))
            }
        };
        transfers.push(Transfer {
            client: net::client()?,
            url: &track.url,
            headers: track.headers.clone(),
            output,
            parts,
            replace: replace || label.is_some(),
            expect_media: true,
            connections: limit,
            slots: Some(slots.clone()),
            request_size: track.request_size,
            limiter: engine.limiter.clone(),
            stop,
        });
    }

    let progress: Vec<_> = labels
        .iter()
        .map(|label| (*label, Progress::default()))
        .collect();
    let state = Mutex::new((&mut *item, progress));
    let run = |index: usize| {
        let (transfer, state) = (&transfers[index], &state);
        async move {
            // A track that was complete before a pause needs no new request.
            if labels[index].is_some() {
                if let Ok(file) = tokio::fs::metadata(&transfer.output).await {
                    let mut state = state.lock().unwrap();
                    state.1[index].1.downloaded = file.len();
                    state.1[index].1.total = Some(file.len());
                    return Ok(Outcome::Completed(transfer.output.clone()));
                }
            }
            let update = |progress| {
                let mut state = state.lock().unwrap();
                let (item, tracks) = &mut *state;
                tracks[index].1 = progress;
                let (progress, parts) = combine(tracks);
                show(app, item, progress, parts);
            };
            transfer.run(update).await
        }
    };
    let outcomes = match transfers.len() {
        1 => run(0).await.map(|outcome| vec![outcome]),
        // With one connection they take turns; the sound goes first because it is small.
        _ if connections <= 1 => {
            async {
                let audio = run(1).await?;
                Ok(vec![run(0).await?, audio])
            }
            .await
        }
        // The sound comes first, so that it gets its slots before the video takes them all.
        _ => tokio::try_join!(run(1), run(0)).map(|(audio, video)| vec![video, audio]),
    }
    .map_err(|error| match error {
        TransferError::Manifest => "The address is a playlist".to_string(),
        TransferError::Failed(error) => error,
    })?;
    drop(state);

    let mut files = Vec::new();
    for outcome in outcomes {
        match outcome {
            Outcome::Completed(path) => files.push(path),
            Outcome::Stopped => return Ok(None),
        }
    }
    let [video, audio] = &files[..] else {
        return Ok(files.pop());
    };
    item.joining = true;
    item.speed = 0;
    item.eta = None;
    report(app, item);
    let joined = folder.join("joined.mp4");
    let exit = ffmpeg::join_tracks(video, audio, &joined, stop).await;
    item.joining = false;
    if !matches!(exit, Ok(Exit::Success { .. })) {
        let _ = tokio::fs::remove_file(&joined).await;
        return exit.map(|_| None);
    }
    deliver(&joined, &directory.join(format!("{name}.mp4")), replace)
        .await
        .map(Some)
}

/// yt-dlp keeps unfinished data under names of its own; let it continue with that.
async fn has_ytdlp_data(folder: &Path) -> bool {
    let Ok(mut entries) = tokio::fs::read_dir(folder).await else {
        return false;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains(".part") || name.ends_with(".ytdl") {
            return true;
        }
    }
    false
}

/// Free the space of the parts before another program starts from the beginning.
async fn discard(folder: &Path) {
    let Ok(mut entries) = tokio::fs::read_dir(folder).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        let _ = match entry.file_type().await {
            Ok(kind) if kind.is_dir() => tokio::fs::remove_dir_all(path).await,
            _ => tokio::fs::remove_file(path).await,
        };
    }
}

/// Download a page: with several connections where possible, otherwise with yt-dlp.
pub(crate) async fn download(
    app: &AppHandle,
    item: &mut Download,
    url: &str,
    stop: &AtomicBool,
) -> Result<Option<PathBuf>, String> {
    let folder =
        workspace::existing(item).ok_or("The temporary folder is missing. Retry the download.")?;
    let is_page = !is_manifest_url(url) && item.source_type.as_deref() != Some("manifest");
    if item.cookies_from_browser.is_some() || !is_page || has_ytdlp_data(&folder).await {
        return ytdlp::download(app, item, url, None, stop).await;
    }
    let mut connections = app.state::<Engine>().settings.lock().await.connections;
    for is_last in [false, true] {
        let info = tokio::select! {
            info = ytdlp::page_info(item, url) => info.ok(),
            _ = transfer::stopped(stop) => return Ok(None),
        };
        let Some(tracks) = info.as_deref().and_then(read_tracks) else {
            discard(&folder).await;
            return ytdlp::download(app, item, url, info, stop).await;
        };
        let error = match fetch(app, item, &tracks, &folder, connections, stop).await {
            Ok(result) => return Ok(result),
            Err(error) => error,
        };
        if transfer::is_stopping(stop) || error.starts_with("Not enough space") {
            return Err(error);
        }
        eprintln!("[AxonDM] {} was interrupted: {error}", item.id);
        if is_last {
            break;
        }
        // Addresses expire, and some servers refuse many connections. New addresses
        // continue the same parts.
        connections = connections.div_ceil(2);
    }
    discard(&folder).await;
    ytdlp::download(app, item, url, None, stop).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(vcodec: &str, acodec: &str) -> serde_json::Value {
        json!({
            "url": "https://cdn.test/v?sig=1", "protocol": "https", "ext": "webm",
            "vcodec": vcodec, "acodec": acodec,
            "http_headers": { "User-Agent": "UA", "Cookie": "a=b", "Referer": "https://a.test/" },
            "downloader_options": { "http_chunk_size": 10 }
        })
    }

    fn read(info: serde_json::Value) -> Option<Vec<Track>> {
        read_tracks(&serde_json::to_vec(&info).unwrap())
    }

    #[test]
    fn complete_files_are_read_without_cookies() {
        let tracks =
            read(json!({ "requested_formats": [file("vp9", "none"), file("none", "opus")] }));
        let tracks = tracks.unwrap();
        assert_eq!((tracks.len(), tracks[0].request_size), (2, Some(10)));
        let names: Vec<_> = tracks[0].headers.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["user-agent", "referer"]);
        assert_eq!(read(file("avc1", "mp4a")).unwrap().len(), 1);
    }

    #[test]
    fn everything_else_stays_with_ytdlp() {
        let change = |key: &str, value: serde_json::Value| {
            let mut format = file("avc1", "mp4a");
            format[key] = value;
            read(format)
        };
        assert!(change("protocol", json!("m3u8_native")).is_none());
        assert!(change("cookies", json!("session=1; Domain=a.test")).is_none());
        assert!(change("fragments", json!([{ "url": "https://a.test/1" }])).is_none());
        assert!(change("is_live", json!(true)).is_none());
        assert!(change("url", json!("http://127.0.0.1/a.mp4")).is_none());
        assert!(change("ext", json!("../x")).unwrap()[0].extension == "mp4");
        let three = vec![file("vp9", "none"); 3];
        assert!(read(json!({ "requested_formats": three })).is_none());
    }

    #[test]
    fn tracks_share_the_connections_of_the_setting() {
        assert_eq!(share(8, 2), [8, 2]);
        assert_eq!(share(2, 2), [2, 1]);
        assert_eq!(share(16, 1), [16]);
        assert_eq!(share(0, 1), [1]);
    }
}
