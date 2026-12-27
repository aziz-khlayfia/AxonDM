//! Chooses download routes for videos and falls back between them.
use crate::{
    artifacts::{clear_partial_data, delete_outputs},
    ffmpeg,
    file_download::destination,
    jobs::{launch, new_id, report, transfer},
    media_url::{
        determine_download_mode, is_feed_or_home_url, is_manifest_url, strip_byte_range_params,
        DownloadMode,
    },
    models::{Download, Engine},
    net::{parse_public_url, safe_headers, HeaderMap},
    persistence::persist_items,
    tracks,
    transfer::{Outcome, TransferError},
    util::{has_video_output, resolve_name},
    ytdlp,
};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};
use tauri::{AppHandle, State};

/// One way of getting a video. A plan is tried in order until a route succeeds.
#[derive(Clone, Debug, PartialEq)]
enum Route {
    /// Multi-connection HTTP download of a single media file.
    Direct(String),
    YtDlp(String),
    Ffmpeg {
        video: String,
        audio: Option<String>,
    },
}

fn plan(item: &Download) -> Vec<Route> {
    let page = (!is_feed_or_home_url(&item.url)).then(|| Route::YtDlp(item.url.clone()));
    let stream = |url: String| {
        let capture = Route::Ffmpeg {
            video: url.clone(),
            audio: None,
        };
        if is_manifest_url(&url) || item.source_type.as_deref() == Some("manifest") {
            // yt-dlp fetches fragments in parallel, FFmpeg only one at a time.
            vec![Route::YtDlp(url), capture]
        } else {
            vec![Route::Direct(url), capture]
        }
    };
    let mux = |video: String, audio: String| {
        vec![Route::Ffmpeg {
            video: strip_byte_range_params(&video),
            audio: Some(strip_byte_range_params(&audio)),
        }]
    };
    let mut routes = match determine_download_mode(item) {
        DownloadMode::YtDlp { target_url } => {
            let mut routes = vec![Route::YtDlp(target_url)];
            match (item.media_url.clone(), item.audio_url.clone()) {
                (Some(video), Some(audio)) if video != audio => routes.extend(mux(video, audio)),
                (Some(media), _) => routes.extend(stream(strip_byte_range_params(&media))),
                _ => {}
            }
            routes
        }
        DownloadMode::Manifest { manifest_url } => stream(manifest_url),
        DownloadMode::DirectStream { stream_url } => stream(strip_byte_range_params(&stream_url)),
        DownloadMode::FFmpegMux {
            video_url,
            audio_url,
        } => mux(video_url, audio_url),
    };
    routes.extend(page);
    let mut unique = Vec::new();
    for route in routes {
        if !unique.contains(&route) {
            unique.push(route);
        }
    }
    unique
}

/// Extension for a direct stream, limited to known video containers.
fn stream_extension(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|url| {
            let extension = std::path::Path::new(url.path()).extension()?.to_str()?;
            Some(extension.to_ascii_lowercase())
        })
        .filter(|ext| matches!(ext.as_str(), "mp4" | "webm" | "m4v" | "mov" | "mkv"))
        .unwrap_or_else(|| "mp4".into())
}

async fn follow(
    app: &AppHandle,
    item: &mut Download,
    route: &Route,
    stop: &AtomicBool,
) -> Result<Option<PathBuf>, String> {
    match route {
        Route::YtDlp(url) => tracks::download(app, item, url, stop).await,
        Route::Ffmpeg { video, audio } => {
            ffmpeg::capture(app, item, video, audio.as_deref(), stop).await
        }
        Route::Direct(url) => {
            let name = format!("{}.{}", item.name, stream_extension(url));
            let output = PathBuf::from(&item.path).join(name);
            match transfer(app, item, url, output, stop).await {
                Ok(Outcome::Completed(path)) => Ok(Some(path)),
                Ok(Outcome::Stopped) => Ok(None),
                Err(TransferError::Failed(error)) => Err(error),
                Err(TransferError::Manifest) => {
                    // Box the call because the two functions refer to each other.
                    Box::pin(ytdlp::download(app, item, url, None, stop)).await
                }
            }
        }
    }
}

pub(crate) async fn run(
    app: &AppHandle,
    item: &mut Download,
    stop: &AtomicBool,
) -> Result<(), String> {
    if item.replace_existing {
        // The user confirmed the replacement. Clear the flag so resuming keeps new data.
        delete_outputs(item).await?;
        clear_partial_data(item).await;
        item.replace_existing = false;
    }
    let mut errors: Vec<String> = Vec::new();
    for route in plan(item) {
        let result = follow(app, item, &route, stop).await;
        if stop.load(Ordering::Relaxed) && !matches!(result, Ok(Some(_))) {
            return Ok(());
        }
        match result {
            Ok(Some(path)) => {
                if let Ok(metadata) = tokio::fs::metadata(&path).await {
                    item.downloaded = metadata.len();
                    item.total = Some(metadata.len());
                }
                if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
                    item.name = stem.to_string();
                }
                item.progress = Some(100.0);
                report(app, item);
                return Ok(());
            }
            Ok(None) => return Ok(()),
            Err(error) => {
                if !errors.contains(&error) {
                    errors.push(error);
                }
            }
        }
    }
    Err(if errors.is_empty() {
        "No downloadable video was found. Play the video in your browser and try again.".into()
    } else {
        errors.join(" | ")
    })
}

/// Format IDs go to yt-dlp as one argument; accept only its selector characters.
fn validate_format(value: Option<String>) -> Result<Option<String>, String> {
    let value = value
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty());
    let valid = value.as_deref().is_none_or(|id| {
        id.len() <= 200
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+/_-.[]<>=*".contains(c))
    });
    if valid {
        Ok(value)
    } else {
        Err("Invalid video format".into())
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn start_video_download(
    app: AppHandle,
    engine: State<'_, Engine>,
    url: String,
    media_url: Option<String>,
    audio_url: Option<String>,
    capture_id: Option<String>,
    title: Option<String>,
    directory: Option<String>,
    cookies_from_browser: Option<String>,
    conflict_action: Option<String>,
    headers: Option<HeaderMap>,
    source_type: Option<String>,
    format_id: Option<String>,
) -> Result<Download, String> {
    let optional_url = |value: Option<String>, label: &str| {
        value
            .filter(|value| !value.trim().is_empty())
            .map(|value| parse_public_url(&value, label).map(String::from))
            .transpose()
    };
    let non_empty = |value: Option<String>| value.filter(|value| !value.trim().is_empty());
    let title = non_empty(title).unwrap_or_else(|| "Video".into());
    let title = title
        .trim_end_matches(" - YouTube")
        .trim_end_matches(" | Facebook");
    let mut item = Download {
        id: new_id(),
        url: parse_public_url(&url, "video page")?.into(),
        media_url: optional_url(media_url, "media URL")?,
        audio_url: optional_url(audio_url, "audio URL")?,
        capture_id: non_empty(capture_id),
        cookies_from_browser: ytdlp::validate_cookie_browser(cookies_from_browser)?,
        headers: safe_headers(headers),
        source_type: non_empty(source_type),
        format_id: validate_format(format_id)?,
        status: "Queued".into(),
        category: "Video".into(),
        video_job: true,
        replace_existing: conflict_action.as_deref() == Some("replace"),
        ..Default::default()
    };
    let base = destination(&app, directory, "Video").await?;
    item.path = base.to_string_lossy().into_owned();
    {
        // Hold the lock from the name check to the insert so two starts cannot collide.
        let mut rows = engine.items.lock().await;
        if let Some(existing) = rows
            .iter()
            .find(|row| row.video_job && row.is_active() && row.capture_key() == item.capture_key())
        {
            return Ok(existing.clone());
        }
        item.name = resolve_name(
            title,
            false,
            conflict_action.as_deref(),
            |name| has_video_output(&base, name),
            |name| {
                rows.iter().any(|row| {
                    row.video_job
                        && (row.is_active() || row.is_unfinished())
                        && row.path == item.path
                        && row.name == name
                })
            },
        )?;
        rows.insert(0, item.clone());
    }
    persist_items(&app).await?;
    launch(app, item.clone()).await;
    Ok(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(url: &str, media: Option<&str>, source: &str) -> Download {
        Download {
            url: url.into(),
            media_url: media.map(Into::into),
            source_type: Some(source.into()),
            ..Default::default()
        }
    }

    #[test]
    fn direct_files_use_the_fast_engine_first() {
        let media = "https://cdn.test/clip.mp4";
        let routes = plan(&item(media, Some(media), "direct"));
        assert_eq!(routes[0], Route::Direct(media.into()));
        assert!(routes.contains(&Route::YtDlp(media.into())));
    }

    #[test]
    fn manifests_prefer_parallel_fragments_then_the_page() {
        let media = "https://cdn.test/master.m3u8";
        let routes = plan(&item("https://site.test/watch/1", Some(media), "manifest"));
        assert_eq!(routes[0], Route::YtDlp(media.into()));
        assert_eq!(
            routes.last(),
            Some(&Route::YtDlp("https://site.test/watch/1".into()))
        );
    }

    #[test]
    fn feeds_are_never_extracted_as_a_page() {
        let feed = "https://www.facebook.com/";
        let routes = plan(&item(feed, Some("https://cdn.test/clip.mp4"), "ytdlp"));
        assert!(!routes.contains(&Route::YtDlp(feed.into())));
    }

    #[test]
    fn format_ids_cannot_smuggle_options() {
        assert!(validate_format(Some("137+bestaudio/best".into())).is_ok());
        assert!(validate_format(Some("best[height<=720]".into())).is_ok());
        assert!(validate_format(Some("x --exec rm".into())).is_err());
    }
}
