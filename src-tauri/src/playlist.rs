//! Reads HLS playlists, which are short texts, to learn what a stream offers.
use url::Url;

#[derive(Debug, PartialEq)]
pub(crate) struct Variant {
    pub(crate) url: Url,
    pub(crate) width: Option<u64>,
    pub(crate) height: Option<u64>,
    /// Bits per second, including a separate sound track.
    pub(crate) bandwidth: Option<u64>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Playlist {
    Main(Vec<Variant>),
    Media {
        first_piece: Option<Url>,
        /// Unknown while a live stream is still running.
        seconds: Option<f64>,
    },
}

pub(crate) fn is_playlist(text: &[u8]) -> bool {
    let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(text);
    text.trim_ascii_start().starts_with(b"#EXTM3U")
}

/// Value of one attribute, such as `RESOLUTION` in `BANDWIDTH=1,RESOLUTION=640x360`.
fn attribute<'a>(list: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = list;
    while !rest.is_empty() {
        let (key, after) = rest.split_once('=')?;
        let (value, next) = match after.strip_prefix('"') {
            Some(quoted) => {
                let (value, next) = quoted.split_once('"')?;
                (value, next.strip_prefix(',').unwrap_or(next))
            }
            None => after.split_once(',').unwrap_or((after, "")),
        };
        if key.trim() == name {
            return Some(value);
        }
        rest = next;
    }
    None
}

/// Copy protection needs a licence. Ordinary encryption names its key in the playlist.
fn is_protected(key: &str) -> bool {
    let is_ordinary = matches!(attribute(key, "METHOD"), Some("NONE" | "AES-128"));
    !is_ordinary || attribute(key, "KEYFORMAT").is_some_and(|format| format != "identity")
}

pub(crate) fn parse(text: &str, base: &Url) -> Result<Playlist, String> {
    if !is_playlist(text.as_bytes()) {
        return Err("The address is not a playlist".into());
    }
    let text = text.trim_start_matches('\u{feff}');
    let (mut variants, mut first_piece) = (Vec::new(), None);
    let (mut seconds, mut has_ended) = (0.0, false);
    let mut pending: Option<&str> = None;
    for line in text.lines().map(str::trim) {
        if let Some(list) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending = Some(list);
        } else if let Some(key) = line
            .strip_prefix("#EXT-X-KEY:")
            .or_else(|| line.strip_prefix("#EXT-X-SESSION-KEY:"))
        {
            if is_protected(key) {
                return Err("The stream is protected against copying".into());
            }
        } else if let Some(length) = line.strip_prefix("#EXTINF:") {
            let length = length.split(',').next().unwrap_or_default();
            seconds += length.trim().parse::<f64>().unwrap_or_default();
        } else if line == "#EXT-X-ENDLIST" {
            has_ended = true;
        } else if !line.is_empty() && !line.starts_with('#') {
            let Ok(url) = base.join(line) else { continue };
            match pending.take() {
                Some(list) => {
                    let size = attribute(list, "RESOLUTION").and_then(|size| size.split_once('x'));
                    let number = |text: &str| text.parse::<u64>().ok();
                    variants.push(Variant {
                        url,
                        width: size.and_then(|(width, _)| number(width)),
                        height: size.and_then(|(_, height)| number(height)),
                        bandwidth: attribute(list, "AVERAGE-BANDWIDTH")
                            .or_else(|| attribute(list, "BANDWIDTH"))
                            .and_then(number),
                    });
                }
                None => {
                    first_piece.get_or_insert(url);
                }
            }
        }
    }
    Ok(if variants.is_empty() {
        Playlist::Media {
            first_piece,
            seconds: (has_ended && seconds > 0.0).then_some(seconds),
        }
    } else {
        Playlist::Main(variants)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Playlist, String> {
        parse(text, &Url::parse("https://a.test/v/main.txt?t=1").unwrap())
    }

    #[test]
    fn a_main_playlist_lists_its_resolutions() {
        let text = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900,CODECS=\"avc1,mp4a\",AVERAGE-BANDWIDTH=800,RESOLUTION=1280x720\nhd/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=300\n/low.m3u8";
        let Ok(Playlist::Main(variants)) = read(text) else {
            panic!()
        };
        assert_eq!(variants[0].url.as_str(), "https://a.test/v/hd/index.m3u8");
        assert_eq!(
            (variants[0].width, variants[0].height),
            (Some(1280), Some(720))
        );
        assert_eq!(
            (variants[0].bandwidth, variants[1].bandwidth),
            (Some(800), Some(300))
        );
        assert_eq!(variants[1].height, None);
    }

    #[test]
    fn a_media_playlist_knows_its_first_piece_and_length() {
        let text = "\u{feff}#EXTM3U\r\n#EXT-X-KEY:METHOD=AES-128,URI=\"key\"\r\n#EXTINF:4.5,\r\na.jpg\r\n#EXTINF:5.5,title\r\nb.jpg\r\n#EXT-X-ENDLIST";
        let Ok(Playlist::Media {
            first_piece,
            seconds,
        }) = read(text)
        else {
            panic!()
        };
        assert_eq!(first_piece.unwrap().as_str(), "https://a.test/v/a.jpg");
        assert_eq!(seconds, Some(10.0));
        let live = read("#EXTM3U\n#EXTINF:4,\na.ts");
        assert!(matches!(live, Ok(Playlist::Media { seconds: None, .. })));
    }

    #[test]
    fn protected_streams_and_other_texts_are_refused() {
        for key in [
            "METHOD=SAMPLE-AES,URI=\"skd://x\"",
            "METHOD=AES-128,KEYFORMAT=\"com.apple.streamingkeydelivery\",URI=\"x\"",
        ] {
            assert!(read(&format!("#EXTM3U\n#EXT-X-KEY:{key}\n#EXTINF:4,\na.ts")).is_err());
        }
        assert!(read("<html>#EXTM3U</html>").is_err());
    }
}
