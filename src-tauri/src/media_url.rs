//! Classifies captured URLs and decides which download route fits an item.
use crate::models::Download;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DownloadMode {
    YtDlp {
        target_url: String,
    },
    Manifest {
        manifest_url: String,
    },
    DirectStream {
        stream_url: String,
    },
    FFmpegMux {
        video_url: String,
        audio_url: String,
    },
}

pub(crate) fn is_media_segment_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if has_extension(&lower, &[".ts", ".m4s", ".cmfv", ".cmfa", ".vtt"]) {
        return true;
    }
    // `segment-12` and `chunk_3.mp4` are pieces, but `chunklist.m3u8` is a playlist.
    let path = lower.split(['?', '#']).next().unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or_default();
    ["segment", "chunk"].iter().any(|word| {
        name.find(word).is_some_and(|start| {
            name[start + word.len()..]
                .trim_start_matches(['-', '_', '.'])
                .starts_with(|c: char| c.is_ascii_digit())
        })
    })
}

/// Whether the path, without query and fragment, ends with one of the extensions.
fn has_extension(lowercase_url: &str, extensions: &[&str]) -> bool {
    let path = lowercase_url.split(['?', '#']).next().unwrap_or_default();
    extensions.iter().any(|extension| path.ends_with(extension))
}

const VIDEO_FILES: [&str; 5] = [".mp4", ".webm", ".m4v", ".mov", ".mkv"];

pub(crate) fn is_manifest_url(url: &str) -> bool {
    if is_media_segment_url(url) {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    // Folders and parameters of a complete file may still mention a playlist.
    if has_extension(&lower, &VIDEO_FILES) {
        return false;
    }
    if lower.contains(".m3u8") || lower.contains(".mpd") {
        return true;
    }
    let path = url::Url::parse(url)
        .map(|u| u.path().to_ascii_lowercase())
        .unwrap_or_else(|_| lower.clone());

    path.contains("/hls")
        || path.contains(".hls")
        || path.contains("/manifest")
        || path.contains(".manifest")
        || path.contains("/playlist")
        || path.contains(".playlist")
        || path.ends_with("master")
        || path.ends_with("index")
        || lower.contains("format=m3u8")
        || lower.contains("format=mpd")
}

pub(crate) fn is_direct_stream_url(url: &str) -> bool {
    if is_manifest_url(url) || is_media_segment_url(url) {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    has_extension(&lower, &VIDEO_FILES)
        || lower.contains("video/tos")
        || lower.contains("tiktokcdn")
        || lower.contains("mime_type=video")
        || lower.contains("mime=video")
        || lower.contains("videoplayback")
        || lower.contains("video_mp4")
}

pub(crate) fn strip_byte_range_params(url_str: &str) -> String {
    if let Ok(mut parsed) = url::Url::parse(url_str) {
        let mut changed = false;
        let query_pairs: Vec<(String, String)> = parsed
            .query_pairs()
            .filter(|(k, _)| {
                let lower = k.to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "range"
                        | "bytestart"
                        | "byteend"
                        | "bytes"
                        | "range_start"
                        | "range_end"
                        | "offset"
                ) {
                    changed = true;
                    false
                } else {
                    true
                }
            })
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        if changed {
            parsed.set_query(None);
            for (k, v) in query_pairs {
                parsed.query_pairs_mut().append_pair(&k, &v);
            }
            return parsed.to_string();
        }
    }
    url_str.to_string()
}

pub(crate) fn is_feed_or_home_url(url_str: &str) -> bool {
    if let Ok(parsed) = url::Url::parse(url_str) {
        let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
        let path = parsed.path().trim_end_matches('/');
        let on = |site: &str| host == site || host.ends_with(&format!(".{site}"));
        if on("tiktok.com") {
            // Also with a language in front, such as `/en/foryou`.
            let last = path.rsplit('/').next().unwrap_or_default();
            if matches!(last, "foryou" | "following" | "explore" | "friends") {
                return true;
            }
        }
        if [
            "facebook.com",
            "instagram.com",
            "twitter.com",
            "x.com",
            "tiktok.com",
        ]
        .into_iter()
        .any(on)
        {
            if path.is_empty() || path == "/feed" || path == "/home" {
                return true;
            }
            if path == "/watch" && !parsed.query_pairs().any(|(k, v)| k == "v" && !v.is_empty()) {
                return true;
            }
            if path == "/reels" {
                return true;
            }
        }
    }
    false
}

pub(crate) fn determine_download_mode(item: &Download) -> DownloadMode {
    let url_is_feed = is_feed_or_home_url(&item.url);

    if item.source_type.as_deref() == Some("ytdlp") && !url_is_feed {
        return DownloadMode::YtDlp {
            target_url: item.url.clone(),
        };
    }

    if let (Some(video_url), Some(audio_url)) = (&item.media_url, &item.audio_url) {
        if !audio_url.trim().is_empty() && audio_url != video_url {
            return DownloadMode::FFmpegMux {
                video_url: video_url.clone(),
                audio_url: audio_url.clone(),
            };
        }
    }

    if let Some(media_url) = &item.media_url {
        if is_manifest_url(media_url) || item.source_type.as_deref() == Some("manifest") {
            return DownloadMode::Manifest {
                manifest_url: media_url.clone(),
            };
        }
        return DownloadMode::DirectStream {
            stream_url: media_url.clone(),
        };
    }

    if is_manifest_url(&item.url) {
        return DownloadMode::Manifest {
            manifest_url: item.url.clone(),
        };
    }
    if is_direct_stream_url(&item.url) {
        return DownloadMode::DirectStream {
            stream_url: item.url.clone(),
        };
    }

    DownloadMode::YtDlp {
        target_url: item.url.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn download(
        url: &str,
        media_url: Option<&str>,
        audio_url: Option<&str>,
        source_type: Option<&str>,
    ) -> Download {
        Download {
            url: url.into(),
            media_url: media_url.map(str::to_string),
            audio_url: audio_url.map(str::to_string),
            source_type: source_type.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn captured_hls_bypasses_ytdlp() {
        let item = download(
            "https://www.tiktok.com/",
            Some("https://cdn.example.com/master.m3u8"),
            None,
            Some("sniffer"),
        );
        assert_eq!(
            determine_download_mode(&item),
            DownloadMode::Manifest {
                manifest_url: "https://cdn.example.com/master.m3u8".into(),
            }
        );
    }

    #[test]
    fn captured_mp4_bypasses_ytdlp() {
        let item = download(
            "https://twitter.com/home",
            Some("https://video.twimg.com/clip.mp4"),
            None,
            Some("sniffer"),
        );
        assert_eq!(
            determine_download_mode(&item),
            DownloadMode::DirectStream {
                stream_url: "https://video.twimg.com/clip.mp4".into(),
            }
        );
    }

    #[test]
    fn split_audio_video_uses_ffmpeg_mux() {
        let item = download(
            "https://www.youtube.com/feed",
            Some("https://googlevideo.com/video.mp4"),
            Some("https://googlevideo.com/audio.mp4"),
            Some("sniffer"),
        );
        assert_eq!(
            determine_download_mode(&item),
            DownloadMode::FFmpegMux {
                video_url: "https://googlevideo.com/video.mp4".into(),
                audio_url: "https://googlevideo.com/audio.mp4".into(),
            }
        );
    }

    #[test]
    fn page_url_without_capture_uses_ytdlp() {
        let item = download("https://www.youtube.com/watch?v=abc", None, None, None);
        assert_eq!(
            determine_download_mode(&item),
            DownloadMode::YtDlp {
                target_url: "https://www.youtube.com/watch?v=abc".into(),
            }
        );
    }

    #[test]
    fn ytdlp_source_type_prioritizes_ytdlp_over_sniffed_media() {
        let item = download(
            "https://www.facebook.com/watch/?v=123456",
            Some("https://video.xx.fbcdn.net/v/t64.7195-2/clip.mp4"),
            None,
            Some("ytdlp"),
        );
        assert_eq!(
            determine_download_mode(&item),
            DownloadMode::YtDlp {
                target_url: "https://www.facebook.com/watch/?v=123456".into(),
            }
        );
    }

    #[test]
    fn playlists_files_and_segments_are_told_apart() {
        assert!(is_manifest_url(
            "https://a.test/live/chunklist_w12.m3u8?t=1"
        ));
        assert!(is_manifest_url("https://a.test/hls/stream"));
        assert!(!is_manifest_url("https://a.test/hls/clip.mp4"));
        assert!(!is_manifest_url(
            "https://a.test/720p.mp4?m=DASHPlaylist.mpd"
        ));
        assert!(is_direct_stream_url("https://a.test/hls/clip.mp4?token=1"));
        assert!(is_direct_stream_url(
            "https://chunky.test/segments/clip.mp4"
        ));
        assert!(is_media_segment_url("https://a.test/v/segment-12.mp4"));
        assert!(is_media_segment_url("https://a.test/v/7.m4s?x=1"));
    }

    #[test]
    fn feeds_are_recognized_on_their_own_site_only() {
        assert!(is_feed_or_home_url("https://www.tiktok.com/en/foryou"));
        assert!(!is_feed_or_home_url("https://www.tiktok.com/@a/video/123"));
        assert!(!is_feed_or_home_url("https://www.dropbox.com/home"));
    }

    #[test]
    fn byte_range_params_are_stripped() {
        let url = "https://video.xx.fbcdn.net/v/t64/seg.mp4?bytestart=0&byteend=65535&oe=123";
        let cleaned = strip_byte_range_params(url);
        assert!(!cleaned.contains("bytestart"));
        assert!(!cleaned.contains("byteend"));
        assert!(cleaned.contains("oe=123"));
    }

    #[test]
    fn feed_or_home_url_with_media_bypasses_ytdlp() {
        assert!(is_feed_or_home_url("https://www.facebook.com/"));
        assert!(is_feed_or_home_url("https://www.instagram.com/"));
        assert!(is_feed_or_home_url("https://twitter.com/home"));
        assert!(!is_feed_or_home_url(
            "https://www.facebook.com/watch/?v=123456"
        ));
        assert!(!is_feed_or_home_url(
            "https://www.instagram.com/reel/abcdef/"
        ));

        let fb_feed_item = download(
            "https://www.facebook.com/",
            Some("https://video.xx.fbcdn.net/v/t64.7195-2/clip.mp4"),
            None,
            Some("ytdlp"),
        );
        assert_eq!(
            determine_download_mode(&fb_feed_item),
            DownloadMode::DirectStream {
                stream_url: "https://video.xx.fbcdn.net/v/t64.7195-2/clip.mp4".into(),
            }
        );

        let ig_feed_item = download(
            "https://www.instagram.com/",
            Some("https://instagram.f...cdninstagram.com/v/t16/clip.mp4"),
            None,
            Some("ytdlp"),
        );
        assert_eq!(
            determine_download_mode(&ig_feed_item),
            DownloadMode::DirectStream {
                stream_url: "https://instagram.f...cdninstagram.com/v/t16/clip.mp4".into(),
            }
        );
    }
}
