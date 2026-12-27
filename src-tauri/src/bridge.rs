use crate::availability;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::Duration;

/// Whether the bridge got its port; set once at startup.
pub(crate) static STATUS: std::sync::OnceLock<Result<(), std::io::ErrorKind>> =
    std::sync::OnceLock::new();

/// Ordinary websites must not reach the bridge; only browser extensions may.
fn is_extension_origin(origin: &str) -> bool {
    [
        "chrome-extension://",
        "moz-extension://",
        "safari-web-extension://",
    ]
    .iter()
    .any(|scheme| origin.starts_with(scheme))
}

pub(crate) async fn handle_bridge(mut stream: tokio::net::TcpStream, app: AppHandle) {
    let mut request = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let Ok(count) = stream.read(&mut chunk).await else {
            return;
        };
        if count == 0 {
            return;
        }
        request.extend_from_slice(&chunk[..count]);
        if request.len() > 49_152 {
            return;
        }
        if let Some(index) = request.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = index;
            break;
        }
    }
    let header = String::from_utf8_lossy(&request[..header_end]).into_owned();
    let mut lines = header.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let origin = lines.clone().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("origin")
            .then(|| value.trim().to_owned())
    });
    let content_length = lines
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let allowed_origin = origin.as_deref().map(is_extension_origin).unwrap_or(true);
    let cors_origin = if allowed_origin {
        origin.as_deref().unwrap_or("*")
    } else {
        ""
    };
    if !allowed_origin {
        let _ = stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return;
    }
    if method == "OPTIONS" {
        let response = format!("HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: {cors_origin}\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nVary: Origin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let _ = stream.write_all(response.as_bytes()).await;
        return;
    }
    if method == "GET" && path == "/health" {
        let engine = app.state::<crate::models::Engine>();
        let language = engine.language.lock().map(|code| code.clone());
        // The extension shows its texts in the same language as the app.
        let body = serde_json::json!({ "ready": true, "language": language.unwrap_or_default() })
            .to_string();
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: {cors_origin}\r\nVary: Origin\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.write_all(body.as_bytes()).await;
        return;
    }
    if method != "POST"
        || !matches!(path, "/capture" | "/download" | "/check")
        || content_length == 0
        || content_length > 48_000
    {
        let _ = stream
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        return;
    }
    let body_start = header_end + 4;
    while request.len().saturating_sub(body_start) < content_length {
        let Ok(count) = stream.read(&mut chunk).await else {
            return;
        };
        if count == 0 {
            return;
        }
        request.extend_from_slice(&chunk[..count]);
        if request.len().saturating_sub(body_start) > 48_000 {
            return;
        }
    }
    let body = &request[body_start..body_start + content_length];
    let accepted = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|payload| payload.get("url")?.as_str().map(str::to_owned))
        .and_then(|value| {
            url::Url::parse(&value)
                .ok()
                .filter(|parsed| matches!(parsed.scheme(), "http" | "https"))
                .map(|_| value)
        });
    let Some(_) = accepted else {
        let _ = stream
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        return;
    };
    if path == "/check" {
        // Only an answer for the extension; the app window stays where it is.
        let answer = match serde_json::from_slice(body) {
            Ok(question) => availability::check(question).await.unwrap_or_default(),
            Err(_) => Default::default(),
        };
        let body = serde_json::to_vec(&answer).unwrap_or_default();
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: {cors_origin}\r\nVary: Origin\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.write_all(&body).await;
        return;
    }
    if path == "/download" {
        let mut payload: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
        if let Some(obj) = payload.as_object_mut() {
            normalize_captured_stream_url(obj, "mediaUrl", "media_url");
            normalize_captured_stream_url(obj, "audioUrl", "audio_url");
            let shown = |value: &serde_json::Value| value.as_str().is_some_and(is_preview_image);
            if !obj.get("thumbnail").is_some_and(shown) {
                obj.remove("thumbnail");
            }
            if let Some(format) = obj
                .remove("stream_format")
                .or_else(|| obj.get("format").cloned())
            {
                if format
                    .as_str()
                    .is_some_and(|value| !value.trim().is_empty())
                {
                    obj.insert("format".into(), format);
                }
            }
            if obj.get("mediaUrl").and_then(|v| v.as_str()).is_some() {
                obj.insert(
                    "pipeline".into(),
                    serde_json::Value::String("ffmpeg".into()),
                );
            }
        }
        bring_main_window_to_front(&app).await;
        let _ = app.emit("video-download", payload);
    } else {
        bring_main_window_to_front(&app).await;
        let _ = app.emit(
            "browser-download",
            String::from_utf8_lossy(body).into_owned(),
        );
    }
    let response = format!("HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: {cors_origin}\r\nVary: Origin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let _ = stream.write_all(response.as_bytes()).await;
}

/// A preview is a secure address or a small JPEG that the extension drew itself.
fn is_preview_image(value: &str) -> bool {
    match value.strip_prefix("data:image/jpeg;base64,") {
        Some(data) => data
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')),
        None => url::Url::parse(value).is_ok_and(|url| url.scheme() == "https"),
    }
}

fn public_http_url(value: &str) -> Option<String> {
    let parsed = url::Url::parse(value).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| value.to_string())
}

fn normalize_captured_stream_url(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    camel: &str,
    snake: &str,
) {
    let raw = obj
        .get(camel)
        .and_then(|v| v.as_str())
        .map(str::to_owned)
        .or_else(|| obj.get(snake).and_then(|v| v.as_str()).map(str::to_owned));
    obj.remove(snake);
    match raw.as_deref().and_then(public_http_url) {
        Some(url) => {
            obj.insert(camel.to_string(), serde_json::Value::String(url));
        }
        None => {
            obj.remove(camel);
        }
    }
}
async fn bring_main_window_to_front(app: &AppHandle) {
    let app_for_main = app.clone();
    let (focused, wait_for_focus) = tokio::sync::oneshot::channel();
    let scheduled = app.run_on_main_thread(move || {
        if let Some(window) = app_for_main.get_webview_window("main") {
            // A short topmost pulse helps desktop environments raise a hidden
            // window after a tray capture without leaving AxonDM pinned above other apps.
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_always_on_top(true);
            let _ = window.set_focus();
            let reset_app = app_for_main.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(900)).await;
                let app_for_reset = reset_app.clone();
                let _ = reset_app.run_on_main_thread(move || {
                    if let Some(window) = app_for_reset.get_webview_window("main") {
                        let _ = window.set_always_on_top(false);
                    }
                });
            });
        }
        let _ = focused.send(());
    });
    if scheduled.is_ok() {
        let _ = tokio::time::timeout(Duration::from_secs(2), wait_for_focus).await;
    } else if let Some(window) = app.get_webview_window("main") {
        // Keep a best-effort fallback for a platform that cannot schedule a UI callback.
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_extension_origins() {
        for scheme in ["chrome-extension", "moz-extension", "safari-web-extension"] {
            assert!(is_extension_origin(&format!("{scheme}://abc")));
        }
        for origin in [
            "https://example.com",
            "null",
            "https://chrome-extension://x",
            "",
        ] {
            assert!(!is_extension_origin(origin));
        }
    }

    #[test]
    fn previews_are_limited_to_safe_images() {
        assert!(is_preview_image("https://cdn.test/poster.jpg?x=1"));
        assert!(is_preview_image("data:image/jpeg;base64,/9j/4AAQ=="));
        assert!(!is_preview_image("data:image/svg+xml,<svg/>"));
        assert!(!is_preview_image("data:image/jpeg;base64,\"><script>"));
        assert!(!is_preview_image("http://127.0.0.1/a.jpg"));
        assert!(!is_preview_image("file:///etc/passwd"));
    }
}
