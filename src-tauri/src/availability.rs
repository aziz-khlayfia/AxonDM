//! Answers whether a video playing in the browser can really be downloaded.
use crate::{
    media_url::{is_feed_or_home_url, is_manifest_url, strip_byte_range_params},
    net::{client, media_header_pairs, parse_public_url, safe_headers, HeaderMap},
    playlist::{self, is_playlist, Playlist},
    ytdlp::{page_formats, VideoFormat},
};
use reqwest::header::{CONTENT_RANGE, CONTENT_TYPE, RANGE};
use serde::{Deserialize, Serialize};
use std::{future::Future, time::Duration};

/// Extra time for the page's better answer once the captured stream is known to work.
const PAGE_GRACE: Duration = Duration::from_secs(6);
const STREAM_TIMEOUT: Duration = Duration::from_secs(10);
/// A long film has a playlist of a few hundred kilobytes.
const MAX_PLAYLIST: usize = 4 * 1024 * 1024;
/// Chrome stops the extension worker when an answer takes 30 seconds.
const ANSWER_WITHIN: Duration = Duration::from_secs(24);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Question {
    url: String,
    media_url: Option<String>,
    /// What the page script recognized the stream as, such as `m3u8`.
    format: Option<String>,
    headers: Option<HeaderMap>,
    /// Prefer waiting for the list of the page over a quick answer from the stream.
    #[serde(default)]
    whole_list: bool,
}

/// Contains no addresses, because the extension already has the ones it needs.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Answer {
    available: bool,
    /// `page` if yt-dlp reads the site, `stream` if only the captured stream works.
    source: Option<&'static str>,
    qualities: Vec<Quality>,
    needs_sign_in: bool,
    /// Some source did not answer in time, so asking again may give another result.
    pending: bool,
}

#[derive(Debug, PartialEq, Serialize)]
pub(crate) struct Quality {
    label: String,
    height: u64,
    size: Option<u64>,
}

/// One entry per resolution, best first. Sizes include a separate audio track.
fn qualities(formats: &[VideoFormat]) -> Vec<Quality> {
    let size = |format: &VideoFormat| format.filesize.or(format.filesize_approx);
    let bitrate = |format: &&VideoFormat| format.tbr.unwrap_or_default() as u64;
    let audio = formats
        .iter()
        .filter(|format| format.has_audio && !format.has_video)
        .max_by_key(bitrate)
        .and_then(size);
    let mut videos: Vec<_> = formats
        .iter()
        .filter(|format| format.has_video && format.height.is_some())
        .collect();
    videos.sort_by_key(|format| std::cmp::Reverse((format.height, bitrate(format))));
    let mut found: Vec<Quality> = Vec::new();
    for format in videos {
        let height = format.height.unwrap_or_default();
        // An upright 720 × 1280 video is called 720p as well.
        let label = format!("{}p", format.width.unwrap_or(height).min(height));
        if found.iter().any(|quality| quality.label == label) {
            continue;
        }
        let extra = if format.has_audio { Some(0) } else { audio };
        found.push(Quality {
            label,
            height,
            size: size(format).zip(extra).map(|(video, audio)| video + audio),
        });
    }
    found
}

fn needs_sign_in(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    [
        "log in",
        "login",
        "sign in",
        "authentication",
        "cookies",
        "private",
    ]
    .iter()
    .any(|hint| error.contains(hint))
}

/// One request, the way the download would send it.
async fn ask(
    url: &str,
    headers: Option<&HeaderMap>,
    range: Option<&str>,
) -> Result<reqwest::Response, String> {
    // Playlists come from the page, so an address inside them is not trusted either.
    let url = parse_public_url(url, "stream")?;
    let mut request = client()?.get(url).timeout(STREAM_TIMEOUT);
    if let Some(range) = range {
        request = request.header(RANGE, range);
    }
    for (name, value) in media_header_pairs(headers, None) {
        request = request.header(name, value);
    }
    let response = request
        .send()
        .await
        .map_err(|error| error.without_url().to_string())?;
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(format!("The stream answered {}", response.status()))
    }
}

/// Text of a playlist and the address it finally came from. Anything else is dropped
/// after its first bytes, so a video is never read here.
async fn read_playlist(
    url: &str,
    headers: Option<&HeaderMap>,
) -> Result<Option<(String, url::Url)>, String> {
    let mut response = ask(url, headers, None).await?;
    let address = response.url().clone();
    let mut text = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| error.without_url().to_string())?
    {
        text.extend_from_slice(&chunk);
        if text.len() >= 16 && !is_playlist(&text) {
            return Ok(None);
        }
        if text.len() > MAX_PLAYLIST {
            return Err("The playlist is too long".into());
        }
    }
    Ok(is_playlist(&text).then(|| (String::from_utf8_lossy(&text).into_owned(), address)))
}

/// Follow a playlist down to its first piece of video and ask for one byte of it. That
/// proves more than the playlist, which many servers give to everybody.
async fn check_playlist(
    text: &str,
    address: &url::Url,
    headers: Option<&HeaderMap>,
) -> Result<Vec<Quality>, String> {
    let (variants, media) = match playlist::parse(text, address)? {
        Playlist::Main(variants) => {
            let first = variants.first().ok_or("The playlist is empty")?;
            let (text, address) = read_playlist(first.url.as_str(), headers)
                .await?
                .ok_or("The playlist leads to something else")?;
            (variants, playlist::parse(&text, &address)?)
        }
        media => (Vec::new(), media),
    };
    let Playlist::Media {
        first_piece: Some(piece),
        seconds,
    } = media
    else {
        return Err("The playlist has no video".into());
    };
    ask(piece.as_str(), headers, Some("bytes=0-0")).await?;
    let formats: Vec<_> = variants
        .into_iter()
        .map(|variant| VideoFormat {
            width: variant.width,
            height: variant.height,
            tbr: variant.bandwidth.map(|bits| bits as f64 / 1000.0),
            filesize_approx: variant
                .bandwidth
                .zip(seconds)
                .map(|(bits, seconds)| (bits as f64 / 8.0 * seconds) as u64),
            has_video: true,
            has_audio: true,
            ..Default::default()
        })
        .collect();
    Ok(qualities(&formats))
}

/// Ask for a single byte, the way the download would. Only playlists are read further,
/// and they are recognized by their content, because some sites give them other names.
async fn check_stream(
    url: &str,
    headers: Option<&HeaderMap>,
    format: Option<&str>,
) -> Result<Vec<Quality>, String> {
    let with_ytdlp = || async { Ok(qualities(&page_formats(url, headers, None).await?.formats)) };
    if format == Some("mpd") {
        return with_ytdlp().await;
    }
    if format == Some("m3u8") || is_manifest_url(url) {
        return match read_playlist(url, headers).await {
            Ok(Some((text, address))) => check_playlist(&text, &address, headers).await,
            // DASH, or a server that answers yt-dlp but not this request.
            _ => with_ytdlp().await,
        };
    }
    let mut response = ask(url, headers, Some("bytes=0-0")).await?;
    let header = |name| response.headers().get(name)?.to_str().ok();
    let kind = header(CONTENT_TYPE)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let size = header(CONTENT_RANGE)
        .and_then(|range| range.rsplit('/').next()?.parse().ok())
        .or(response.content_length().filter(|size| *size > 1));
    if kind.contains("dash+xml") {
        return with_ytdlp().await;
    }
    let first = response.chunk().await.ok().flatten().unwrap_or_default();
    // No video file starts with this character, and every HLS playlist does.
    if first.starts_with(b"#") || first.starts_with(b"\xef") || kind.contains("mpegurl") {
        if let Some((text, address)) = read_playlist(url, headers).await? {
            return check_playlist(&text, &address, headers).await;
        }
    }
    if ["text/", "image/", "application/json"]
        .iter()
        .any(|other| kind.starts_with(other))
    {
        return Err("The address is not a video".into());
    }
    // The browser knows the resolution of the file it is playing.
    Ok(vec![Quality {
        label: String::new(),
        height: 0,
        size,
    }])
}

pub(crate) async fn check(question: Question) -> Result<Answer, String> {
    let page = parse_public_url(&question.url, "video page")?.to_string();
    let media = question
        .media_url
        .map(|url| parse_public_url(&url, "media URL"))
        .transpose()?
        .map(|url| strip_byte_range_params(url.as_str()));
    let headers = safe_headers(question.headers);
    let has_media = media.is_some();

    let page_check = (!is_feed_or_home_url(&page)).then(|| {
        let headers = headers.clone();
        // A task of its own finishes, and fills the cache, even if nobody waits for it.
        tokio::spawn(async move {
            let result = page_formats(&page, headers.as_ref(), None).await?;
            // The stream the browser is playing is certain, a guess is not.
            if result.is_guess && has_media {
                Err("Only a guess".to_string())
            } else if result.formats.iter().any(|format| format.has_video) {
                Ok(qualities(&result.formats))
            } else {
                Err("No video formats".to_string())
            }
        })
    });
    let page_check = async {
        match page_check {
            Some(task) => task.await.map_err(|error| error.to_string())?,
            None => Err(String::new()),
        }
    };
    let stream_check = async {
        match &media {
            Some(url) => check_stream(url, headers.as_ref(), question.format.as_deref()).await,
            None => Err(String::new()),
        }
    };
    let grace = question.whole_list.then_some(PAGE_GRACE);
    Ok(first_certain(page_check, stream_check, grace, ANSWER_WITHIN).await)
}

/// Both checks run at the same time. A page that can be read always wins, because it
/// lists everything. A stream that works answers at once, or after `grace` if the caller
/// would rather wait for the list of the page.
async fn first_certain(
    page_check: impl Future<Output = Result<Vec<Quality>, String>>,
    stream_check: impl Future<Output = Result<Vec<Quality>, String>>,
    grace: Option<Duration>,
    within: Duration,
) -> Answer {
    tokio::pin!(page_check, stream_check);
    let mut until = tokio::time::Instant::now() + within;
    let (mut page, mut stream) = (None, None);
    while page.is_none() || stream.is_none() {
        tokio::select! {
            biased;
            result = &mut page_check, if page.is_none() => {
                let is_certain = result.is_ok();
                page = Some(result);
                if is_certain {
                    break;
                }
            }
            result = &mut stream_check, if stream.is_none() => {
                let works = result.is_ok();
                stream = Some(result);
                if works {
                    match grace {
                        Some(grace) => until = until.min(tokio::time::Instant::now() + grace),
                        None => break,
                    }
                }
            }
            _ = tokio::time::sleep_until(until) => break,
        }
    }
    let pending = page.is_none() || (stream.is_none() && !matches!(page, Some(Ok(_))));
    let answer = |source, qualities, pending| Answer {
        available: true,
        source: Some(source),
        qualities,
        needs_sign_in: false,
        pending,
    };
    match (page, stream) {
        (Some(Ok(qualities)), _) => answer("page", qualities, false),
        (_, Some(Ok(qualities))) => answer("stream", qualities, pending),
        (page, _) => Answer {
            needs_sign_in: matches!(page, Some(Err(error)) if needs_sign_in(&error)),
            pending,
            ..Default::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(width: u64, height: u64, tbr: f64, size: u64, has_audio: bool) -> VideoFormat {
        VideoFormat {
            width: Some(width),
            height: Some(height),
            tbr: Some(tbr),
            filesize: Some(size),
            has_video: true,
            has_audio,
            ..Default::default()
        }
    }

    #[test]
    fn one_quality_per_resolution_with_its_whole_size() {
        let audio = VideoFormat {
            filesize: Some(5),
            has_audio: true,
            ..Default::default()
        };
        let formats = [
            audio,
            video(1280, 720, 900.0, 90, false),
            video(1920, 1080, 1500.0, 150, false),
            video(1920, 1080, 2500.0, 250, false),
            video(640, 360, 300.0, 30, true),
        ];
        let found: Vec<_> = qualities(&formats)
            .into_iter()
            .map(|quality| (quality.label, quality.size))
            .collect();
        assert_eq!(
            found,
            [
                ("1080p".into(), Some(255)),
                ("720p".into(), Some(95)),
                ("360p".into(), Some(30))
            ]
        );
    }

    #[test]
    fn upright_videos_are_named_by_their_width() {
        let [quality] = &qualities(&[video(720, 1280, 1.0, 1, true)])[..] else {
            panic!()
        };
        assert_eq!((quality.label.as_str(), quality.height), ("720p", 1280));
    }

    #[test]
    fn sign_in_errors_are_recognized() {
        assert!(needs_sign_in("ERROR: Account authentication is required"));
        assert!(!needs_sign_in("ERROR: Unsupported URL: https://a.test/"));
    }

    #[tokio::test]
    async fn local_addresses_are_never_requested() {
        let question = |url: &str, media: Option<&str>| Question {
            url: url.into(),
            media_url: media.map(Into::into),
            format: None,
            headers: None,
            whole_list: false,
        };
        assert!(check(question("http://127.0.0.1/", None)).await.is_err());
        assert!(check(question(
            "https://a.test/",
            Some("http://192.168.1.1/a.mp4")
        ))
        .await
        .is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn the_first_certain_answer_wins() {
        let after = |seconds: u64, works: bool| async move {
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            if works {
                Ok(Vec::new())
            } else {
                Err("Please log in".to_string())
            }
        };
        let limit = Duration::from_secs(24);
        let grace = Some(Duration::from_secs(6));
        // (page, stream, grace) => (seconds, source, pending)
        for (page, stream, grace, expected) in [
            ((3, true), (1, true), None, (1, Some("stream"), true)),
            ((3, true), (1, true), grace, (3, Some("page"), false)),
            ((9, true), (1, true), grace, (7, Some("stream"), true)),
            ((2, false), (3, true), None, (3, Some("stream"), false)),
            ((2, true), (9, true), None, (2, Some("page"), false)),
            ((2, false), (1, false), None, (2, None, false)),
            ((60, true), (1, false), None, (24, None, true)),
        ] {
            let start = tokio::time::Instant::now();
            let answer = first_certain(
                after(page.0, page.1),
                after(stream.0, stream.1),
                grace,
                limit,
            )
            .await;
            let seen = (start.elapsed().as_secs(), answer.source, answer.pending);
            assert_eq!(seen, expected, "{page:?} {stream:?}");
            assert_eq!(answer.available, answer.source.is_some());
        }
    }
}
