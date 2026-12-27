//! yt-dlp integration: page extraction, format listing, and progress parsing.
use crate::{
    jobs::report,
    media_url::{
        is_direct_stream_url, is_feed_or_home_url, is_manifest_url, strip_byte_range_params,
    },
    models::{Download, Engine},
    net::{header_pairs, parse_public_url, redact_urls, safe_headers, HeaderMap},
    process::{self, supervise_with_input, Exit},
    tools, workspace,
};
use serde::Serialize;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};
use tokio::{
    process::Command,
    sync::{Mutex, Semaphore},
};

const DEFAULT_FORMAT: &str = "bestvideo*+bestaudio/best";
/// Highest value shown before the output is finished; 100 means completed.
const MAX_RUNNING_PERCENT: f64 = 99.9;

pub(crate) fn validate_cookie_browser(value: Option<String>) -> Result<Option<String>, String> {
    let browser = value
        .map(|browser| browser.trim().to_ascii_lowercase())
        .filter(|browser| !browser.is_empty());
    match browser.as_deref() {
        None | Some("chrome" | "chromium" | "edge" | "firefox" | "brave" | "vivaldi") => {
            Ok(browser)
        }
        Some(_) => Err("Unsupported browser selected for cookie access".into()),
    }
}

/// Options shared by format queries and downloads.
fn command(
    tool: &tools::YtDlp,
    headers: Option<&HeaderMap>,
    fallback_referer: Option<&str>,
    cookies_from_browser: Option<&str>,
) -> Command {
    let mut command = process::command(&tool.path);
    command.args(["--no-playlist", "--socket-timeout", "20"]);
    if let Some(runtime) = &tool.js_runtime {
        command.args(["--js-runtimes", runtime]);
    }
    if let Some(browser) = cookies_from_browser {
        command.args(["--cookies-from-browser", browser]);
    }
    for (name, value) in header_pairs(headers, fallback_referer) {
        match name {
            "user-agent" => command.arg("--user-agent").arg(value),
            "referer" => command.arg("--referer").arg(value),
            _ => command.arg("--add-header").arg(format!("{name}:{value}")),
        };
    }
    command
}

fn chosen_format(item: &Download) -> &str {
    let format = item.format_id.as_deref();
    format.filter(|id| *id != "best").unwrap_or(DEFAULT_FORMAT)
}

/// Everything yt-dlp knows about a page, with the chosen formats in `requested_formats`.
pub(crate) async fn page_info(item: &Download, url: &str) -> Result<Vec<u8>, String> {
    let tool = tools::ytdlp().await?;
    let referer = item.media_url.is_some().then_some(item.url.as_str());
    let mut command = command(&tool, item.headers.as_ref(), referer, None);
    command.args(["-f", chosen_format(item), "-J", "--no-download", "--"]);
    command.arg(url);
    json_output(command).await
}

/// Download a page or manifest, using `info` if the page was read already. Returns `None` when the user stopped the job.
pub(crate) async fn download(
    app: &AppHandle,
    item: &mut Download,
    target_url: &str,
    info: Option<Vec<u8>>,
    stop: &AtomicBool,
) -> Result<Option<PathBuf>, String> {
    let tool = tools::ytdlp().await?;
    let settings = app.state::<Engine>().settings.lock().await.clone();
    let parts =
        workspace::existing(item).ok_or("The temporary folder is missing. Retry the download.")?;
    let referer = item.media_url.is_some().then_some(item.url.as_str());
    let mut command = command(
        &tool,
        item.headers.as_ref(),
        referer,
        item.cookies_from_browser.as_deref(),
    );
    command
        .args(["--newline", "--no-colors", "--progress", "--progress-delta", "0.25"])
        .args(["--compat-options", "manifest-filesize-approx"])
        .arg("--progress-template")
        .arg("download:__AXONDM_PROGRESS__%(info.format_id)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress._speed_str)s|%(progress.eta)s|%(progress._percent_str)s|%(progress.fragment_index)s|%(progress.fragment_count)s")
        .args(["--print", "before_dl:__AXONDM_SIZE__%(format_id)s|%(filesize)s|%(filesize_approx)s"])
        .args(["--print", "after_move:__AXONDM_OUTPUT__%(filepath)s"])
        .args(["--concurrent-fragments", &settings.connections.to_string()])
        .args(["--merge-output-format", "mp4", "--continue"]);
    command.arg("-f").arg(chosen_format(item));
    if settings.speed_limit > 0 {
        command.args(["--limit-rate", &settings.speed_limit.to_string()]);
    }
    if let Ok(ffmpeg) = tools::ffmpeg().await {
        command.arg("--ffmpeg-location").arg(ffmpeg);
    }
    command
        // Both folders are ignored if the output template is an absolute path.
        .arg("-P")
        .arg(format!("home:{}", item.path))
        .arg("-P")
        .arg(format!("temp:{}", parts.display()))
        .arg("-o")
        .arg(format!("{}.%(ext)s", item.name));
    if info.is_some() {
        // What `page_info` found. It holds signed addresses, so it never touches the disk.
        command.args(["--load-info-json", "-"]);
    } else {
        command.arg("--").arg(target_url);
    }

    let mut output = None;
    let mut bytes_by_format = HashMap::new();
    let mut sizes_by_format = HashMap::new();
    let exit = supervise_with_input(command, "yt-dlp", info, stop, |line| {
        if let Some(path) = line.strip_prefix("__AXONDM_OUTPUT__") {
            output = Some(PathBuf::from(path));
        } else if update_ytdlp_progress(item, line, &mut bytes_by_format, &mut sizes_by_format) {
            report(app, item);
        }
    })
    .await?;
    match exit {
        Exit::Stopped => Ok(None),
        Exit::Success { .. } => output
            .map(Some)
            .ok_or_else(|| "yt-dlp finished without saving a file".into()),
    }
}

// ---------------------------------------------------------------------------
// Progress parsing
// ---------------------------------------------------------------------------

/// The last two fields of a progress line: finished and total stream fragments.
fn parse_fragments(line: &str) -> Option<[u64; 2]> {
    let mut fields = line.rsplit('|').map(parse_number);
    let (total, done) = (fields.next()??, fields.next()??);
    (total > 1).then_some([done.min(total), total])
}

/// yt-dlp reports estimates as fractional numbers and missing values as `NA`.
fn parse_number(value: &str) -> Option<u64> {
    let number = value.trim().parse::<f64>().ok()?;
    (number.is_finite() && number >= 0.0).then_some(number as u64)
}

fn parse_ytdlp_size(line: &str) -> Option<(String, u64)> {
    let start = line.find("__AXONDM_SIZE__")?;
    let mut parts = line[start + "__AXONDM_SIZE__".len()..].split('|');
    let format_id = parts.next()?.trim();
    let exact_size = parts.next().and_then(parse_number);
    let estimated_size = parts.next().and_then(parse_number);
    let size = exact_size.or(estimated_size)?;
    let format_id = if format_id.is_empty() || format_id == "NA" {
        "current".to_string()
    } else {
        format_id.to_string()
    };
    Some((format_id, size))
}

fn parse_ytdlp_progress(
    line: &str,
) -> Option<(
    String,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<f64>,
)> {
    let start = line.find("__AXONDM_PROGRESS__")?;
    let mut parts = line[start + "__AXONDM_PROGRESS__".len()..].split('|');
    let format_id = parts.next()?.trim();
    let downloaded = parts.next().and_then(parse_number);
    let exact_total = parts.next().and_then(parse_number);
    let estimated_total = parts.next().and_then(parse_number);
    let total = exact_total.or(estimated_total);
    let exact_speed = parts
        .next()
        .and_then(|value| value.trim().parse::<f64>().ok())
        .map(|value| value as u64);
    let formatted_speed = parts.next().and_then(parse_rate);
    let speed = exact_speed.or(formatted_speed);
    let eta = parts.next().and_then(parse_number);
    let percent = parts.next().and_then(|value| {
        value
            .trim()
            .trim_end_matches('%')
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|percent| (0.0..=100.0).contains(percent))
    });
    let fragment_index = parts.next().and_then(parse_number);
    let fragment_count = parts.next().and_then(parse_number);
    let percent = percent.or_else(|| {
        fragment_count.filter(|count| *count > 0).and_then(|count| {
            fragment_index.map(|index| (index as f64 / count as f64 * 100.0).clamp(0.0, 100.0))
        })
    });
    let format_id = if format_id.is_empty() || format_id == "NA" {
        "current".to_string()
    } else {
        format_id.to_string()
    };
    Some((format_id, downloaded, total, speed, eta, percent))
}

fn update_ytdlp_progress(
    item: &mut Download,
    line: &str,
    bytes_by_format: &mut HashMap<String, u64>,
    sizes_by_format: &mut HashMap<String, u64>,
) -> bool {
    let size_changed = if let Some((format_id, size)) = parse_ytdlp_size(line) {
        sizes_by_format.insert(format_id, size);
        item.speed = 0;
        item.eta = None;
        true
    } else {
        false
    };
    let progress_changed = if let Some((format_id, downloaded, total, speed, eta, percent)) =
        parse_ytdlp_progress(line)
    {
        if let Some(downloaded) = downloaded {
            bytes_by_format.insert(format_id.clone(), downloaded);
        }
        if let Some(total) = total {
            let format_is_aggregate = format_id == "current" || format_id.contains('+');
            if sizes_by_format.is_empty()
                || sizes_by_format.contains_key(&format_id)
                || !format_is_aggregate
            {
                sizes_by_format.insert(format_id, total);
            }
        }
        item.fragments = parse_fragments(line);
        item.speed = speed.unwrap_or(0);
        item.eta = eta;
        item.progress = percent.map(|percent| percent.min(MAX_RUNNING_PERCENT));
        true
    } else {
        false
    };
    let changed = size_changed || progress_changed;
    if changed {
        item.downloaded = bytes_by_format
            .values()
            .fold(0_u64, |sum, value| sum.saturating_add(*value));
        let total = sizes_by_format
            .values()
            .fold(0_u64, |sum, value| sum.saturating_add(*value));
        item.total = (total > 0).then_some(total);
        if total > 0 {
            item.progress = Some(
                (item.downloaded as f64 / total as f64 * 100.0).clamp(0.0, MAX_RUNNING_PERCENT),
            );
        }
    }
    changed
}

fn parse_rate(value: &str) -> Option<u64> {
    let value = value.trim().to_ascii_lowercase();
    let units = [
        ("gib/s", 1024.0_f64.powi(3)),
        ("mib/s", 1024.0_f64.powi(2)),
        ("kib/s", 1024.0),
        ("gb/s", 1_000_000_000.0),
        ("mb/s", 1_000_000.0),
        ("kb/s", 1000.0),
        ("b/s", 1.0),
    ];
    units.iter().find_map(|(unit, multiplier)| {
        value
            .strip_suffix(unit)
            .and_then(|number| number.trim().parse::<f64>().ok())
            .map(|number| (number * multiplier) as u64)
    })
}
// ---------------------------------------------------------------------------
// Format query
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct VideoFormat {
    pub(crate) format_id: String,
    pub(crate) ext: String,
    pub(crate) resolution: Option<String>,
    pub(crate) width: Option<u64>,
    pub(crate) height: Option<u64>,
    pub(crate) filesize: Option<u64>,
    pub(crate) filesize_approx: Option<u64>,
    pub(crate) vcodec: Option<String>,
    pub(crate) acodec: Option<String>,
    pub(crate) fps: Option<f64>,
    pub(crate) tbr: Option<f64>,
    pub(crate) format_note: Option<String>,
    pub(crate) has_video: bool,
    pub(crate) has_audio: bool,
}

#[derive(Serialize)]
pub(crate) struct FormatQueryResult {
    source_type: String,
    title: Option<String>,
    thumbnail: Option<String>,
    duration: Option<f64>,
    formats: Vec<VideoFormat>,
    manifest_url: Option<String>,
    page_url: String,
}

fn parse_ytdlp_json_formats(json: &serde_json::Value) -> Vec<VideoFormat> {
    let Some(formats) = json.get("formats").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    formats
        .iter()
        .filter_map(|f| {
            let format_id = f.get("format_id")?.as_str()?.to_string();
            let ext = f
                .get("ext")
                .and_then(|v| v.as_str())
                .unwrap_or("mp4")
                .to_string();
            let vcodec = f
                .get("vcodec")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let acodec = f
                .get("acodec")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let has_video = vcodec.as_deref().map(|v| v != "none").unwrap_or(false);
            let has_audio = acodec.as_deref().map(|a| a != "none").unwrap_or(false);
            Some(VideoFormat {
                format_id,
                ext,
                resolution: f
                    .get("resolution")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                width: f.get("width").and_then(|v| v.as_u64()),
                height: f.get("height").and_then(|v| v.as_u64()),
                filesize: f.get("filesize").and_then(|v| v.as_u64()),
                filesize_approx: f.get("filesize_approx").and_then(|v| v.as_u64()),
                vcodec,
                acodec,
                fps: f.get("fps").and_then(|v| v.as_f64()),
                tbr: f.get("tbr").and_then(|v| v.as_f64()),
                format_note: f
                    .get("format_note")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                has_video,
                has_audio,
            })
        })
        .collect()
}
async fn query_page(
    url: &str,
    headers: Option<&HeaderMap>,
    cookies_from_browser: Option<&str>,
) -> Result<serde_json::Value, String> {
    let tool = tools::ytdlp().await?;
    let mut command = command(&tool, headers, None, cookies_from_browser);
    command.args(["-J", "--no-download", "--"]).arg(url);
    serde_json::from_slice(&json_output(command).await?)
        .map_err(|error| format!("Could not parse yt-dlp output: {error}"))
}

async fn json_output(mut command: Command) -> Result<Vec<u8>, String> {
    command
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(25), command.output())
        .await
        .map_err(|_| "Format query timed out".to_string())?
        .map_err(|error| format!("Could not run yt-dlp: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(redact_urls(
            stderr.lines().last().unwrap_or("yt-dlp extraction failed"),
        ));
    }
    Ok(output.stdout)
}

/// What yt-dlp says about a page or a manifest.
#[derive(Clone, Default)]
pub(crate) struct PageFormats {
    title: Option<String>,
    thumbnail: Option<String>,
    duration: Option<f64>,
    pub(crate) formats: Vec<VideoFormat>,
    /// Found by searching an unknown page, so it may be another video of that page.
    pub(crate) is_guess: bool,
}

type CachedPage = (String, Instant, Result<PageFormats, String>);
const CACHE_TIME: Duration = Duration::from_secs(10 * 60);
const CACHED_PAGES: usize = 40;

/// Answers are kept in memory for a while, because the banner asks first and the
/// dialog asks again. Requests with cookies are never kept.
pub(crate) async fn page_formats(
    url: &str,
    headers: Option<&HeaderMap>,
    cookies_from_browser: Option<&str>,
) -> Result<PageFormats, String> {
    static CACHE: Mutex<Vec<CachedPage>> = Mutex::const_new(Vec::new());
    // Feeds start many videos; do not start as many processes.
    static SLOTS: Semaphore = Semaphore::const_new(3);
    let cached = |pages: &[CachedPage]| {
        pages
            .iter()
            .find(|(key, time, _)| key == url && time.elapsed() < CACHE_TIME)
            .map(|(_, _, result)| result.clone())
    };
    let use_cache = cookies_from_browser.is_none();
    if use_cache {
        if let Some(result) = cached(&CACHE.lock().await) {
            return result;
        }
    }
    let _slot = SLOTS.acquire().await.map_err(|error| error.to_string())?;
    if use_cache {
        // The same question may have been answered while this one was waiting.
        if let Some(result) = cached(&CACHE.lock().await) {
            return result;
        }
    }
    let result = query_page(url, headers, cookies_from_browser)
        .await
        .map(|json| {
            let text = |key: &str| json.get(key)?.as_str().map(String::from);
            PageFormats {
                title: text("title"),
                thumbnail: text("thumbnail"),
                duration: json.get("duration").and_then(|value| value.as_f64()),
                formats: parse_ytdlp_json_formats(&json),
                is_guess: text("extractor").is_some_and(|name| name == "generic"),
            }
        });
    // Other failures may be gone in a moment.
    let is_final = |error: &String| error.contains("Unsupported URL");
    if use_cache && result.as_ref().map_or_else(is_final, |_| true) {
        let mut pages = CACHE.lock().await;
        pages.retain(|(key, _, _)| key != url);
        pages.insert(0, (url.to_string(), Instant::now(), result.clone()));
        pages.truncate(CACHED_PAGES);
    }
    result
}

/// The single choice offered for a stream the browser already found.
fn captured_stream_result(page_url: String, media: &str) -> FormatQueryResult {
    let is_manifest = is_manifest_url(media);
    let (source_type, resolution, note) = if is_manifest {
        ("manifest", "HLS Stream", "Stream manifest captured")
    } else {
        ("direct", "Direct Stream", "Browser video stream captured")
    };
    FormatQueryResult {
        source_type: source_type.into(),
        title: None,
        thumbnail: None,
        duration: None,
        formats: vec![VideoFormat {
            format_id: "best".into(),
            ext: if media.contains(".webm") {
                "webm"
            } else {
                "mp4"
            }
            .into(),
            resolution: Some(resolution.into()),
            width: None,
            height: None,
            filesize: None,
            filesize_approx: None,
            vcodec: None,
            acodec: None,
            fps: None,
            tbr: None,
            format_note: Some(note.into()),
            has_video: true,
            has_audio: true,
        }],
        manifest_url: is_manifest.then(|| media.to_string()),
        page_url,
    }
}

#[tauri::command]
pub(crate) async fn query_formats(
    url: String,
    media_url: Option<String>,
    headers: Option<HeaderMap>,
    cookies_from_browser: Option<String>,
) -> Result<FormatQueryResult, String> {
    let page_url = parse_public_url(&url, "video page")?.to_string();
    let media_url = media_url
        .filter(|value| !value.trim().is_empty())
        .map(|value| parse_public_url(&value, "media URL"))
        .transpose()?
        .map(|url| strip_byte_range_params(url.as_str()));
    let headers = safe_headers(headers);
    let cookies = validate_cookie_browser(cookies_from_browser)?;

    // A link to the media itself needs no extraction and downloads faster directly.
    if is_direct_stream_url(&page_url) {
        return Ok(captured_stream_result(page_url.clone(), &page_url));
    }

    // The page usually offers real formats and a title, so prefer it over the stream.
    let mut page_error = None;
    if !is_feed_or_home_url(&page_url) {
        match page_formats(&page_url, headers.as_ref(), cookies.as_deref()).await {
            Ok(page) if !page.formats.is_empty() && !(page.is_guess && media_url.is_some()) => {
                return Ok(FormatQueryResult {
                    source_type: "ytdlp".into(),
                    title: page.title,
                    thumbnail: page.thumbnail,
                    duration: page.duration,
                    formats: page.formats,
                    manifest_url: media_url,
                    page_url,
                });
            }
            Ok(_) => {}
            Err(error) => page_error = Some(error),
        }
    }
    match media_url {
        Some(media) => Ok(captured_stream_result(page_url, &media)),
        None => Err(page_error.unwrap_or_else(|| {
            "No video was found on this page. Open the video itself and try again.".into()
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_line_reports_speed_eta_and_never_completes_early() {
        let mut item = Download::default();
        let line = "__AXONDM_PROGRESS__137|1000|1000|NA|2048.5|2.0KiB/s|7|100.0%|NA|NA";
        assert!(update_ytdlp_progress(
            &mut item,
            line,
            &mut HashMap::new(),
            &mut HashMap::new()
        ));
        assert_eq!((item.speed, item.eta), (2048, Some(7)));
        // A finished video track is not a finished download.
        assert!(item.progress.unwrap() < 100.0);
    }
}
