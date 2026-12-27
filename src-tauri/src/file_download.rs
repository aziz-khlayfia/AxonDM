use crate::{
    artifacts::part_path,
    jobs::{launch, new_id, report, transfer},
    models::{Download, Engine},
    net,
    persistence::persist_items,
    transfer::{Outcome, TransferError},
    util::{category, filename, filename_from_content_disposition, resolve_name},
};
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};
use tauri::{AppHandle, Manager, State};

#[tauri::command]
pub(crate) async fn resolve_download_filename(url: String) -> Result<Option<String>, String> {
    net::parse_http_url(&url, "download")?;
    Ok(remote_filename(&url).await)
}

async fn remote_filename(url: &str) -> Option<String> {
    let client = net::client().ok()?;
    // A few download endpoints reject HEAD; retry with a one-byte range GET.
    // Only inspect response headers and drop the body without reading it.
    let requests = [
        client.head(url),
        client.get(url).header(reqwest::header::RANGE, "bytes=0-0"),
    ];
    for request in requests {
        let request = request.header(reqwest::header::USER_AGENT, net::DEFAULT_USER_AGENT);
        let Ok(response) = request.timeout(Duration::from_secs(4)).send().await else {
            continue;
        };
        if !response.status().is_success() {
            continue;
        }
        let name = response
            .headers()
            .get(reqwest::header::CONTENT_DISPOSITION)
            .and_then(|value| std::str::from_utf8(value.as_bytes()).ok())
            .and_then(filename_from_content_disposition);
        if name.is_some() {
            return name;
        }
    }
    None
}

/// Chosen folder, then the category or default folder, then the system folder.
pub(crate) async fn destination(
    app: &AppHandle,
    chosen: Option<String>,
    category: &str,
) -> Result<PathBuf, String> {
    let configured = app
        .state::<Engine>()
        .settings
        .lock()
        .await
        .directory_for(category);
    let directory = match chosen.filter(|path| !path.trim().is_empty()).or(configured) {
        Some(path) => PathBuf::from(path),
        None => crate::util::download_directory(app).map_err(|e| e.to_string())?,
    };
    tokio::fs::create_dir_all(&directory)
        .await
        .map_err(|e| format!("Cannot create destination: {e}"))?;
    Ok(directory)
}

#[tauri::command]
pub(crate) async fn start_download(
    app: AppHandle,
    engine: State<'_, Engine>,
    url: String,
    directory: Option<String>,
    suggested_filename: Option<String>,
    conflict_action: Option<String>,
) -> Result<Download, String> {
    let url = net::parse_http_url(&url, "download")?.to_string();
    let requested = match suggested_filename.filter(|name| !name.trim().is_empty()) {
        Some(name) => name,
        None => remote_filename(&url)
            .await
            .unwrap_or_else(|| filename(&url)),
    };
    let category = category(&requested);
    let base = destination(&app, directory, category).await?;
    let item = {
        // Hold the lock from the name check to the insert so two starts cannot collide.
        let mut rows = engine.items.lock().await;
        if let Some(existing) = rows
            .iter()
            .find(|row| !row.video_job && row.url == url && row.is_active())
        {
            return Ok(existing.clone());
        }
        let name = resolve_name(
            &requested,
            true,
            conflict_action.as_deref(),
            |name| {
                let path = base.join(name);
                path.exists() || part_path(&path).exists()
            },
            |name| {
                let path = base.join(name);
                rows.iter().any(|row| {
                    !row.video_job
                        && (row.is_active() || row.is_unfinished())
                        && path == Path::new(&row.path)
                })
            },
        )?;
        let item = Download {
            id: new_id(),
            path: base.join(&name).to_string_lossy().into_owned(),
            name,
            url,
            status: "Queued".into(),
            category: category.into(),
            replace_existing: conflict_action.as_deref() == Some("replace"),
            ..Default::default()
        };
        rows.push(item.clone());
        item
    };
    persist_items(&app).await?;
    launch(app, item.clone()).await;
    Ok(item)
}

pub(crate) async fn run(
    app: &AppHandle,
    item: &mut Download,
    stop: &AtomicBool,
) -> Result<(), String> {
    let url = item.url.clone();
    let output = PathBuf::from(&item.path);
    match transfer(app, item, &url, output, stop).await {
        Ok(Outcome::Completed(path)) => {
            item.name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            item.path = path.to_string_lossy().into_owned();
            report(app, item);
            Ok(())
        }
        Ok(Outcome::Stopped) => Ok(()),
        Err(TransferError::Failed(error)) => Err(error),
        Err(TransferError::Manifest) => Err("This link is a stream, not a file".into()),
    }
}
