use std::path::Path;

/// Leaves room for numbering, `.part`, and resume suffixes within the usual 255 bytes.
const MAX_NAME_BYTES: usize = 200;

pub(crate) fn category(name: &str) -> &'static str {
    match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "mp4" | "mkv" | "mov" | "webm" | "avi" | "mp3" | "wav" | "m4a" => "Video",
        "exe" | "msi" | "dmg" | "pkg" | "deb" | "rpm" | "iso" | "appimage" => "Software",
        "pdf" | "doc" | "docx" | "txt" | "rtf" | "csv" | "xls" | "xlsx" | "ppt" | "pptx" => {
            "Documents"
        }
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" => "Archives",
        _ => "Other",
    }
}
pub(crate) fn filename(url: &str) -> String {
    let parsed = url::Url::parse(url).ok();
    let name = parsed
        .and_then(|u| {
            u.path_segments()
                .and_then(|mut s| s.next_back().map(str::to_owned))
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "download".into());
    let name = percent_decode_utf8(&name).unwrap_or(name);
    sanitize_filename(&name)
}

/// Extract and sanitize a server-provided filename from Content-Disposition.
/// RFC 5987's UTF-8 `filename*` value takes precedence over the legacy value.
pub(crate) fn filename_from_content_disposition(value: &str) -> Option<String> {
    let mut plain = None;
    for parameter in split_header_parameters(value).into_iter().skip(1) {
        let Some((key, raw_value)) = parameter.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let raw_value = raw_value.trim();
        let unquoted = raw_value
            .strip_prefix('"')
            .and_then(|part| part.strip_suffix('"'))
            .unwrap_or(raw_value)
            .replace("\\\"", "\"")
            .replace("\\\\", "\\");
        if key.eq_ignore_ascii_case("filename*") {
            let encoded = unquoted
                .split_once('\'')
                .and_then(|(_, language_and_value)| language_and_value.split_once('\''))
                .map(|(_, encoded)| encoded)
                .unwrap_or(unquoted.as_str());
            if let Some(decoded) = percent_decode_utf8(encoded) {
                let safe = sanitize_filename(&decoded);
                if safe != "download" {
                    return Some(safe);
                }
            }
        } else if key.eq_ignore_ascii_case("filename") {
            plain = Some(unquoted);
        }
    }
    plain
        .map(|name| sanitize_filename(&name))
        .filter(|name| name != "download")
}

fn split_header_parameters(header: &str) -> Vec<&str> {
    let mut parameters = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, character) in header.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if character == '\\' && quoted {
            escaped = true;
        } else if character == '"' {
            quoted = !quoted;
        } else if character == ';' && !quoted {
            parameters.push(&header[start..index]);
            start = index + character.len_utf8();
        }
    }
    parameters.push(&header[start..]);
    parameters
}

fn percent_decode_utf8(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = *bytes.get(index + 1)?;
            let low = *bytes.get(index + 2)?;
            decoded.push((hex_value(high)? << 4) | hex_value(low)?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

fn hex_value(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn sanitize_filename(value: &str) -> String {
    let leaf = value.rsplit(['/', '\\']).next().unwrap_or(value).trim();
    let safe: String = leaf
        .chars()
        .map(|c| {
            if c.is_control()
                || matches!(
                    c,
                    '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '%'
                )
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Windows ignores trailing dots and spaces, which would break later lookups.
    let safe = strip_duplicate_prefix(&safe);
    let safe = truncate_name(safe.trim_end_matches(['.', ' ']));
    if safe.is_empty() {
        "download".into()
    } else if is_reserved_name(&safe) {
        format!("_{safe}")
    } else {
        safe
    }
}

fn truncate_name(name: &str) -> String {
    if name.len() <= MAX_NAME_BYTES {
        return name.to_string();
    }
    let (stem, extension) = split_extension(name, true);
    // A dot deep inside a long title is not a real extension.
    let (stem, extension) = if extension.len() <= 16 {
        (stem, extension)
    } else {
        (name, "")
    };
    let mut end = MAX_NAME_BYTES - extension.len();
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{extension}", stem[..end].trim_end())
}

/// Device names that Windows refuses as file names, with or without an extension.
fn is_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit() && c != '0'))
}

fn strip_duplicate_prefix(value: &str) -> String {
    let mut name = value.trim().to_string();
    loop {
        let Some(rest) = name.strip_prefix('(') else {
            break;
        };
        let Some((digits, suffix)) = rest.split_once(')') else {
            break;
        };
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            break;
        }
        name = suffix.trim_start().to_string();
    }
    name
}

/// Pick a free name, or apply the user's conflict choice. `in_use` marks names that
/// belong to another unfinished download and therefore must never be replaced.
pub(crate) fn resolve_name(
    requested: &str,
    has_extension: bool,
    action: Option<&str>,
    exists: impl Fn(&str) -> bool,
    in_use: impl Fn(&str) -> bool,
) -> Result<String, String> {
    let requested = sanitize_filename(requested);
    let busy = in_use(&requested);
    if !busy && !exists(&requested) {
        return Ok(requested);
    }
    match action {
        Some("replace") if busy => Err(
            "Another unfinished download uses this file name. Remove it first, or keep both."
                .into(),
        ),
        Some("replace") => Ok(requested),
        Some("rename") => numbered_name(&requested, has_extension, |name| {
            exists(name) || in_use(name)
        })
        .ok_or_else(|| "Could not find an available filename".into()),
        _ => Err("FILE_EXISTS".into()),
    }
}

/// `clip.mp4` becomes `clip (1).mp4`, and `clip (1).mp4` becomes `clip (2).mp4`.
pub(crate) fn numbered_name(
    name: &str,
    has_extension: bool,
    taken: impl Fn(&str) -> bool,
) -> Option<String> {
    let (stem, extension) = split_extension(name, has_extension);
    let (stem, first) = stem
        .rsplit_once(" (")
        .and_then(|(base, suffix)| {
            let number = suffix.strip_suffix(')')?.parse::<u32>().ok()?;
            Some((base, number.saturating_add(1)))
        })
        .unwrap_or((stem, 1));
    (first..=10_000)
        .map(|index| format!("{stem} ({index}){extension}"))
        .find(|candidate| !taken(candidate))
}

/// Split into stem and extension, keeping the dot with the extension.
fn split_extension(name: &str, has_extension: bool) -> (&str, &str) {
    match name.rfind('.') {
        Some(index) if has_extension && index > 0 => name.split_at(index),
        _ => (name, ""),
    }
}

/// Video output extensions depend on each site's streams; check every supported container.
pub(crate) fn has_video_output(directory: &Path, stem: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry
            .file_type()
            .map(|kind| kind.is_file())
            .unwrap_or(false)
            && is_video_output_name(&entry.file_name().to_string_lossy(), stem)
    })
}

pub(crate) fn is_video_output_name(name: &str, expected_stem: &str) -> bool {
    if name == format!("{expected_stem}.ytdl") {
        return true;
    }
    let Some(mut suffix) = name.strip_prefix(&format!("{expected_stem}.")) else {
        return false;
    };
    if let Some(without_part) = suffix.strip_suffix(".part") {
        suffix = without_part;
    }
    let extension = if let Some(rest) = suffix.strip_prefix('f') {
        let Some((format_id, extension)) = rest.split_once('.') else {
            return false;
        };
        if format_id.is_empty()
            || !format_id
                .chars()
                .all(|character| character.is_ascii_digit())
        {
            return false;
        }
        extension
    } else {
        suffix
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "mp4"
            | "m4v"
            | "mov"
            | "webm"
            | "mkv"
            | "avi"
            | "flv"
            | "ts"
            | "3gp"
            | "mpeg"
            | "mpg"
            | "m4a"
            | "mp3"
            | "aac"
            | "wav"
            | "flac"
            | "opus"
            | "ogg"
    )
}

/// The Downloads folder of the user. Minimal Linux systems do not define one.
pub(crate) fn download_directory(app: &tauri::AppHandle) -> tauri::Result<std::path::PathBuf> {
    use tauri::Manager;
    app.path()
        .download_dir()
        .or_else(|_| app.path().home_dir().map(|home| home.join("Downloads")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_on_every_platform() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("..\\..\\evil.exe"), "evil.exe");
        assert_eq!(sanitize_filename(".."), "download");
        assert_eq!(sanitize_filename("con.txt"), "_con.txt");
        assert_eq!(sanitize_filename("name. "), "name");
        let long = sanitize_filename(&format!("{}.mp4", "é".repeat(300)));
        assert!(long.len() <= MAX_NAME_BYTES && long.ends_with(".mp4"));
        assert_eq!(filename("https://a.test/my%20file.zip?x=1"), "my file.zip");
        assert_eq!(filename("https://a.test/..%2F..%2Fx.sh"), "x.sh");
    }

    #[test]
    fn conflicts_need_an_explicit_choice() {
        let exists = |name: &str| matches!(name, "a.zip" | "a (1).zip");
        let free = |_: &str| false;
        let resolve = |action| resolve_name("a.zip", true, action, exists, free);
        assert_eq!(resolve(None), Err("FILE_EXISTS".into()));
        assert_eq!(resolve(Some("rename")), Ok("a (2).zip".into()));
        assert_eq!(resolve(Some("replace")), Ok("a.zip".into()));
        let busy = |name: &str| name == "a.zip";
        assert!(resolve_name("a.zip", true, Some("replace"), exists, busy).is_err());
    }
}
