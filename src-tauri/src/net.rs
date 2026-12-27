//! Shared HTTP rules: URL validation, safe request headers, and log redaction.
use std::{collections::HashMap, sync::OnceLock, time::Duration};

pub(crate) const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

pub(crate) type HeaderMap = HashMap<String, String>;

/// One client for the whole app. HTTP/1.1 is deliberate: HTTP/2 would carry every
/// segment over a single TCP connection, which defeats multi-connection downloads.
pub(crate) fn client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let client = build_client()?;
    Ok(CLIENT.get_or_init(|| client))
}

pub(crate) fn build_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .http1_only()
        .referer(false)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| format!("Could not start the network client: {error}"))
}

pub(crate) fn parse_http_url(value: &str, label: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(value).map_err(|error| format!("Invalid {label}: {error}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "Only HTTP and HTTPS URLs are supported for {label}"
        ));
    }
    Ok(parsed)
}

/// Stricter rule for page-supplied media: no credentials and no local network targets.
pub(crate) fn parse_public_url(value: &str, label: &str) -> Result<url::Url, String> {
    let parsed = parse_http_url(value, label)?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(format!("{label} must not contain embedded credentials"));
    }
    let is_local = match parsed.host() {
        None => return Err(format!("{label} has no host")),
        Some(url::Host::Domain(host)) => host == "localhost" || host.ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => is_private_v4(ip),
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.to_ipv4_mapped().is_some_and(is_private_v4)
        }
    };
    if is_local {
        return Err(format!("Local and private-network {label}s cannot be used"));
    }
    Ok(parsed)
}

fn is_private_v4(ip: std::net::Ipv4Addr) -> bool {
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
}

/// Keep only harmless request headers. Cookies and authorization are never accepted.
pub(crate) fn safe_headers(headers: Option<HeaderMap>) -> Option<HeaderMap> {
    let safe: HeaderMap = headers
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, value)| {
            !value.is_empty() && value.len() <= 16_384 && !value.chars().any(char::is_control)
        })
        .filter_map(|(name, value)| {
            let key = match name.to_ascii_lowercase().as_str() {
                "useragent" | "user-agent" => "user-agent",
                "referer" => "referer",
                "origin" => "origin",
                "accept" => "accept",
                "accept-language" => "accept-language",
                _ => return None,
            };
            Some((key.to_string(), value))
        })
        .collect();
    (!safe.is_empty()).then_some(safe)
}

/// Request headers in a stable order, falling back to the page as referer.
pub(crate) fn header_pairs(
    headers: Option<&HeaderMap>,
    fallback_referer: Option<&str>,
) -> Vec<(&'static str, String)> {
    let get = |key: &str| headers.and_then(|map| map.get(key)).cloned();
    [
        ("user-agent", get("user-agent")),
        (
            "referer",
            get("referer").or_else(|| fallback_referer.map(str::to_owned)),
        ),
        ("origin", get("origin")),
        ("accept", get("accept")),
        ("accept-language", get("accept-language")),
    ]
    .into_iter()
    .filter_map(|(name, value)| value.map(|value| (name, value)))
    .collect()
}

/// Same as `header_pairs`, with a browser-like user agent when none was captured.
pub(crate) fn media_header_pairs(
    headers: Option<&HeaderMap>,
    fallback_referer: Option<&str>,
) -> Vec<(&'static str, String)> {
    let mut pairs = header_pairs(headers, fallback_referer);
    if !pairs.iter().any(|(name, _)| *name == "user-agent") {
        pairs.push(("user-agent", DEFAULT_USER_AGENT.into()));
    }
    pairs
}

/// Remove query strings and fragments from URLs, which often carry signed tokens.
pub(crate) fn redact_urls(text: &str) -> String {
    text.split_whitespace()
        .map(|word| {
            let Some(url_start) = word.find("http://").or_else(|| word.find("https://")) else {
                return word.to_string();
            };
            match word[url_start..].find(['?', '#']) {
                Some(secret) => format!("{}[query redacted]", &word[..url_start + secret]),
                None => word.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_and_injected_headers_are_dropped() {
        let headers = HashMap::from([
            ("cookie".to_string(), "session=secret".to_string()),
            ("Authorization".to_string(), "Bearer x".to_string()),
            ("referer".to_string(), "https://a.test/\r\nX: y".to_string()),
            ("userAgent".to_string(), "UA".to_string()),
        ]);
        let safe = safe_headers(Some(headers)).unwrap();
        assert_eq!(safe.len(), 1);
        assert_eq!(safe["user-agent"], "UA");
    }

    #[test]
    fn signed_queries_are_redacted() {
        let text = redact_urls("error for 'https://cdn.test/a.mp4?token=secret' now");
        assert!(!text.contains("secret"));
        assert!(text.contains("https://cdn.test/a.mp4"));
    }

    #[test]
    fn local_targets_are_rejected() {
        for url in [
            "http://127.0.0.1/a",
            "http://[::1]/a",
            "http://[::ffff:10.0.0.1]/a",
            "http://localhost/a",
            "file:///etc/passwd",
            "https://user:pw@example.com/",
        ] {
            assert!(parse_public_url(url, "URL").is_err(), "{url}");
        }
        assert!(parse_public_url("https://example.com/a", "URL").is_ok());
    }
}
