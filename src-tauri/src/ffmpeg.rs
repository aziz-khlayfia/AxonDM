//! FFmpeg fallback for manifests and separate audio/video streams.
use crate::{
    artifacts::deliver,
    jobs::report,
    models::Download,
    net::media_header_pairs,
    process::{self, supervise, Exit},
    tools, workspace,
};
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Instant,
};
use tauri::AppHandle;

fn parse_clock_ms(value: &str) -> Option<u64> {
    let mut parts = value.trim().split(':').map(|part| part.parse::<f64>().ok());
    let (hours, minutes, seconds) = (parts.next()??, parts.next()??, parts.next()??);
    let total = hours * 3_600_000.0 + minutes * 60_000.0 + seconds * 1_000.0;
    (parts.next().is_none() && total >= 0.0).then_some(total as u64)
}

fn parse_speed_multiplier(value: &str) -> Option<f64> {
    value.trim().trim_end_matches('x').parse().ok()
}

/// Copy streams into one file. Returns `None` when the user stopped the job.
pub(crate) async fn capture(
    app: &AppHandle,
    item: &mut Download,
    video_url: &str,
    audio_url: Option<&str>,
    stop: &AtomicBool,
) -> Result<Option<PathBuf>, String> {
    let ffmpeg = tools::ffmpeg().await?;
    let container = if video_url.contains(".webm") {
        "webm"
    } else {
        "mp4"
    };
    let output = PathBuf::from(&item.path).join(format!("{}.{container}", item.name));
    let part = workspace::existing(item)
        .ok_or("The temporary folder is missing. Retry the download.")?
        .join(format!("stream.{container}"));
    let referer = Some(item.url.as_str()).filter(|url| !url.is_empty());
    let headers: String = media_header_pairs(item.headers.as_ref(), referer)
        .into_iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect();

    let mut command = process::command(ffmpeg);
    command.args([
        "-y",
        "-nostdin",
        "-hide_banner",
        "-nostats",
        "-progress",
        "pipe:1",
    ]);
    for url in [Some(video_url), audio_url].into_iter().flatten() {
        // The whitelist stops a hostile manifest from reading local files. Do not add
        // `-reconnect_at_eof`: it reconnects forever at the normal end of a segment.
        command
            .args([
                "-protocol_whitelist",
                "http,https,tcp,tls,crypto,httpproxy,data",
            ])
            .args([
                "-reconnect",
                "1",
                "-reconnect_streamed",
                "1",
                "-reconnect_delay_max",
                "5",
            ])
            .args(["-rw_timeout", "30000000", "-headers", &headers, "-i", url]);
    }
    if audio_url.is_some() {
        command.args(["-map", "0:v:0", "-map", "1:a:0"]);
    }
    command.args(["-c", "copy"]);
    if container == "mp4" {
        command.args(["-movflags", "+faststart"]);
    }
    command.args(["-f", container]).arg(&part);

    let mut duration = None;
    let mut position = None;
    let mut last_sample = (0u64, Instant::now());
    let exit = supervise(command, "FFmpeg", stop, |line| {
        if let Some(value) = line.strip_prefix("total_size=") {
            if let Ok(bytes) = value.parse::<u64>() {
                let elapsed = last_sample.1.elapsed().as_secs_f64();
                if elapsed >= 0.5 {
                    item.speed = (bytes.saturating_sub(last_sample.0) as f64 / elapsed) as u64;
                    last_sample = (bytes, Instant::now());
                }
                item.downloaded = bytes;
            }
        } else if let Some(value) = line.strip_prefix("out_time=") {
            position = parse_clock_ms(value).or(position);
        } else if let Some(value) = line.strip_prefix("speed=") {
            if let (Some(position), Some(duration)) = (position, duration) {
                let remaining = u64::saturating_sub(duration, position) as f64 / 1000.0;
                item.progress = Some((position as f64 / duration as f64 * 100.0).min(99.5));
                item.eta = parse_speed_multiplier(value)
                    .filter(|speed| *speed > 0.0)
                    .map(|speed| (remaining / speed) as u64);
            }
        } else if line.starts_with("progress=") {
            // The last line of each FFmpeg report, so the UI updates once per report.
            report(app, item);
        } else if duration.is_none() {
            duration = line
                .strip_prefix("Duration:")
                .and_then(|rest| parse_clock_ms(rest.split(',').next()?))
                .filter(|duration| *duration > 0);
        }
    })
    .await;

    let error = match exit {
        Ok(Exit::Stopped) => {
            let _ = tokio::fs::remove_file(&part).await;
            return Ok(None);
        }
        // FFmpeg can exit successfully after a truncated read.
        Ok(Exit::Success { diagnostics })
            if diagnostics.contains("partial file")
                || diagnostics.contains("Stream ends prematurely") =>
        {
            "The stream ended before it was complete".to_string()
        }
        Ok(Exit::Success { .. }) => {
            return deliver(&part, &output, item.replace_existing)
                .await
                .map(Some);
        }
        Err(error) => error,
    };
    let _ = tokio::fs::remove_file(&part).await;
    Err(error)
}

/// Put a video and a sound track that are already on disk into one MP4 file.
pub(crate) async fn join_tracks(
    video: &Path,
    audio: &Path,
    output: &Path,
    stop: &AtomicBool,
) -> Result<Exit, String> {
    let mut command = process::command(tools::ffmpeg().await?);
    command.args(["-y", "-nostdin", "-hide_banner", "-nostats"]);
    command.arg("-i").arg(video).arg("-i").arg(audio);
    command.args(["-map", "0:v:0", "-map", "1:a:0", "-c", "copy"]);
    command
        .args(["-movflags", "+faststart", "-f", "mp4"])
        .arg(output);
    supervise(command, "FFmpeg", stop, |_| {}).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_and_speed_parse() {
        assert_eq!(parse_clock_ms("00:00:20.650000"), Some(20_650));
        assert_eq!(parse_clock_ms("N/A"), None);
        assert_eq!(parse_speed_multiplier("4.8x"), Some(4.8));
    }
}
