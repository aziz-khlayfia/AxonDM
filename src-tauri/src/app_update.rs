use crate::{commands, tool_setup};
use serde::Serialize;
use std::time::{Duration, Instant};

const RELEASES_LATEST_URL: &str = "https://github.com/aziz-khlayfia/AxonDM/releases/latest";

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppUpdateInfo {
    pub(crate) current: String,
    pub(crate) latest: Option<String>,
    pub(crate) url: Option<String>,
}

static LATEST_CACHE: tokio::sync::Mutex<Option<(Instant, String, String)>> =
    tokio::sync::Mutex::const_new(None);

fn parse_semver(text: &str) -> Option<(u64, u64, u64)> {
    let trimmed = text
        .trim()
        .strip_prefix("app-v")
        .or_else(|| text.trim().strip_prefix('v'))
        .unwrap_or(text.trim());
    let mut parts = trimmed.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn tag_from_url(url: &url::Url) -> Option<String> {
    let segment = url.path_segments()?.next_back()?;
    let (major, minor, patch) = parse_semver(segment)?;
    Some(format!("{major}.{minor}.{patch}"))
}

fn build_update_info(current: &str, latest_version: &str, release_url: &str) -> AppUpdateInfo {
    let is_newer = match (parse_semver(latest_version), parse_semver(current)) {
        (Some(latest), Some(cur)) => latest > cur,
        _ => false,
    };
    AppUpdateInfo {
        current: current.to_string(),
        latest: is_newer.then(|| latest_version.to_string()),
        url: is_newer.then(|| release_url.to_string()),
    }
}

/// Checks GitHub Releases for a newer version of AxonDM.
#[tauri::command]
pub(crate) async fn check_app_update(force: bool) -> Result<AppUpdateInfo, String> {
    let current = env!("CARGO_PKG_VERSION");
    let mut cache = LATEST_CACHE.lock().await;
    let fresh = |(at, _, _): &&(Instant, String, String)| at.elapsed() < Duration::from_secs(3600);
    let (version, url) = match cache.as_ref().filter(fresh) {
        Some((_, version, url)) if !force => (version.clone(), url.clone()),
        _ => {
            let final_page = tool_setup::final_url(RELEASES_LATEST_URL).await?;
            let version = tag_from_url(&final_page)
                .ok_or_else(|| "Could not read the latest release version".to_string())?;
            let url = final_page.to_string();
            *cache = Some((Instant::now(), version.clone(), url.clone()));
            (version, url)
        }
    };
    Ok(build_update_info(current, &version, &url))
}

/// Opens the latest AxonDM release page in the system browser.
#[tauri::command]
pub(crate) async fn open_release_page() -> Result<(), String> {
    let url = {
        let cache = LATEST_CACHE.lock().await;
        cache
            .as_ref()
            .map(|(_, _, url)| url.clone())
            .unwrap_or_else(|| RELEASES_LATEST_URL.to_string())
    };
    commands::open_with_system(&url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_app_and_standard_tags() {
        assert_eq!(parse_semver("app-v1.2.0"), Some((1, 2, 0)));
        assert_eq!(parse_semver("v1.10.3"), Some((1, 10, 3)));
        assert_eq!(parse_semver("1.0.0"), Some((1, 0, 0)));
        assert_eq!(parse_semver("1.2"), None);
        assert_eq!(parse_semver("app-v1.2.0-beta.1"), None);
    }

    #[test]
    fn extracts_tag_from_release_url() {
        let url = url::Url::parse("https://github.com/aziz-khlayfia/AxonDM/releases/tag/app-v1.3.0")
            .unwrap();
        assert_eq!(tag_from_url(&url).as_deref(), Some("1.3.0"));
    }

    #[test]
    fn compares_semver_numerically() {
        let newer = build_update_info(
            "1.2.0",
            "1.10.0",
            "https://github.com/aziz-khlayfia/AxonDM/releases/tag/app-v1.10.0",
        );
        assert_eq!(newer.latest.as_deref(), Some("1.10.0"));
        assert!(newer.url.is_some());

        let same = build_update_info(
            "1.2.0",
            "1.2.0",
            "https://github.com/aziz-khlayfia/AxonDM/releases/tag/app-v1.2.0",
        );
        assert_eq!(same.latest, None);
        assert_eq!(same.url, None);

        let older = build_update_info(
            "1.2.0",
            "1.1.0",
            "https://github.com/aziz-khlayfia/AxonDM/releases/tag/app-v1.1.0",
        );
        assert_eq!(older.latest, None);
        assert_eq!(older.url, None);
    }
}
