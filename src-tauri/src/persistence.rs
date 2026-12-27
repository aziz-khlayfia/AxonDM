use crate::models::{Engine, Settings};
use serde::Serialize;
use std::path::Path;
use tauri::{AppHandle, Manager};
use tokio::io::AsyncWriteExt;

/// Replace a JSON file atomically. On Unix it is readable only by the user, because
/// history can contain signed URLs.
pub(crate) async fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let save = async {
        let mut options = tokio::fs::OpenOptions::new();
        options.create(true).truncate(true).write(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&temp).await?;
        file.write_all(&bytes).await?;
        file.sync_all().await?;
        drop(file);
        tokio::fs::rename(&temp, path).await
    };
    save.await
        .map_err(|error| format!("Could not save data: {error}"))
}

async fn persist(app: &AppHandle, name: &str, value: &impl Serialize) -> Result<(), String> {
    let directory = app.path().app_data_dir().map_err(|e| e.to_string())?;
    tokio::fs::create_dir_all(&directory)
        .await
        .map_err(|e| e.to_string())?;
    write_json(&directory.join(name), value).await
}

/// Save the current history. Must not be called while holding the items lock.
pub(crate) async fn persist_items(app: &AppHandle) -> Result<(), String> {
    let engine = app.state::<Engine>();
    // Taking the snapshot inside the guard keeps an older one from landing last.
    let _guard = engine.persist_guard.lock().await;
    let items = engine.items.lock().await.clone();
    persist(app, "downloads.json", &items).await
}

pub(crate) async fn persist_settings(app: &AppHandle, settings: &Settings) -> Result<(), String> {
    let engine = app.state::<Engine>();
    let _guard = engine.persist_guard.lock().await;
    persist(app, "settings.json", settings).await
}
