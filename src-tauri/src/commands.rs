use crate::{
    artifacts::{clear_partial_data, delete_outputs, output_files},
    jobs::launch,
    models::{Download, Engine, Settings},
    persistence::{persist_items, persist_settings},
    tracks::{self, TrackPart},
    workspace,
};
use std::{
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};
use tauri::{AppHandle, Emitter, State};
use tokio::process::Command;

#[tauri::command]
pub(crate) async fn pause_download(id: String, engine: State<'_, Engine>) -> Result<(), String> {
    let rows = engine.items.lock().await;
    if !rows
        .iter()
        .any(|item| item.id == id && matches!(item.status.as_str(), "Queued" | "Downloading"))
    {
        return Err("Only active downloads can be paused".into());
    }
    let stops = engine.stopped.lock().await;
    let flag = stops.get(&id).ok_or("Download not found")?;
    flag.store(true, Ordering::Relaxed);
    Ok(())
}
/// Move a queued download to the front of the queue.
#[tauri::command]
pub(crate) async fn prioritize_download(
    id: String,
    engine: State<'_, Engine>,
) -> Result<(), String> {
    if engine.queue.prioritize(&id) {
        Ok(())
    } else {
        Err("This download is no longer waiting".into())
    }
}

/// Continue a paused download, or retry an interrupted or failed one.
#[tauri::command]
pub(crate) async fn resume_download(
    app: AppHandle,
    id: String,
    engine: State<'_, Engine>,
) -> Result<(), String> {
    let item = {
        let mut rows = engine.items.lock().await;
        let index = rows
            .iter()
            .position(|row| row.id == id)
            .ok_or("Download not found")?;
        if !rows[index].can_resume() {
            return Err("This download cannot be resumed".into());
        }
        let taken = rows.iter().any(|row| {
            row.id != id
                && (row.is_active() || row.is_unfinished())
                && row.shares_output(&rows[index])
        });
        if taken {
            return Err("Another unfinished download uses the same file name".into());
        }
        let row = &mut rows[index];
        row.status = "Queued".into();
        row.progress = None;
        row.error = None;
        row.clone()
    };
    persist_items(&app).await?;
    let _ = app.emit("progress-update", &item);
    launch(app, item).await;
    Ok(())
}
#[tauri::command]
pub(crate) async fn stop_download(
    app: AppHandle,
    id: String,
    engine: State<'_, Engine>,
) -> Result<String, String> {
    let mut rows = engine.items.lock().await;
    let row = rows
        .iter_mut()
        .find(|row| row.id == id)
        .ok_or("Download not found")?;
    let current_status = row.status.clone();
    let status = match current_status.as_str() {
        "Queued" | "Downloading" | "Pausing" => {
            let stops = engine.stopped.lock().await;
            let flag = stops.get(&id).ok_or("Download is no longer active")?;
            flag.store(true, Ordering::Relaxed);
            drop(stops);
            engine.cancelled.lock().await.insert(id.clone());
            row.status = "Stopping".into();
            "Stopping"
        }
        "Paused" => {
            row.status = "Cancelled".into();
            engine.stopped.lock().await.remove(&id);
            "Cancelled"
        }
        _ => return Err("Only active or paused downloads can be stopped".into()),
    };
    let updated = row.clone();
    drop(rows);
    if status == "Cancelled" {
        clear_partial_data(&updated).await;
    }
    let _ = app.emit("progress-update", updated);
    persist_items(&app).await?;
    Ok(status.into())
}

#[derive(Clone, serde::Serialize)]
pub(crate) struct MoveResult {
    pub moved_count: usize,
    pub skipped_count: usize,
}

async fn move_file(source: &Path, destination: &Path) -> Result<(), String> {
    if destination.exists() {
        return Err("A file with this name already exists in the destination".into());
    }
    if let Some(parent) = destination.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("Could not create destination directory: {e}"))?;
    }
    if tokio::fs::rename(source, destination).await.is_ok() {
        return Ok(());
    }
    tokio::fs::copy(source, destination)
        .await
        .map_err(|e| format!("Could not copy file: {e}"))?;
    let _ = tokio::fs::remove_file(source).await;
    Ok(())
}

#[tauri::command]
pub(crate) async fn move_downloads(
    app: AppHandle,
    ids: Vec<String>,
    target_directory: String,
    engine: State<'_, Engine>,
) -> Result<MoveResult, String> {
    let target_dir = PathBuf::from(&target_directory);
    if !target_dir.is_dir() {
        tokio::fs::create_dir_all(&target_dir)
            .await
            .map_err(|e| format!("Could not create directory {target_directory}: {e}"))?;
    }

    let mut moved_count = 0;
    let mut skipped_count = 0;

    let mut rows = engine.items.lock().await;
    for row in rows.iter_mut() {
        if !ids.contains(&row.id) {
            continue;
        }
        if row.is_active() {
            skipped_count += 1;
            continue;
        }

        let paths = match output_files(row).await {
            Ok(p) => p,
            Err(_) => {
                skipped_count += 1;
                continue;
            }
        };

        // The parts of an unfinished download stay where they are; only its target changes.
        if paths.is_empty() && !row.is_unfinished() {
            skipped_count += 1;
            continue;
        }
        let is_taken = if row.video_job {
            crate::util::has_video_output(&target_dir, &row.name)
        } else {
            target_dir.join(&row.name).exists()
        };
        if is_taken {
            skipped_count += 1;
            continue;
        }

        let targets: Vec<PathBuf> = paths
            .iter()
            .map(|path| target_dir.join(path.file_name().unwrap_or_default()))
            .collect();
        // Never overwrite, and never split one download across two folders.
        if targets.iter().any(|target| target.exists()) {
            skipped_count += 1;
            continue;
        }
        let mut item_moved = true;
        for (source, target) in paths.iter().zip(&targets) {
            item_moved &= move_file(source, target).await.is_ok();
        }
        if item_moved {
            row.path = if row.video_job {
                target_dir.clone()
            } else {
                target_dir.join(Path::new(&row.path).file_name().unwrap_or_default())
            }
            .to_string_lossy()
            .into_owned();
            moved_count += 1;
        } else {
            skipped_count += 1;
        }
    }

    drop(rows);
    persist_items(&app).await?;
    let _ = app.emit("items-changed", ());
    Ok(MoveResult {
        moved_count,
        skipped_count,
    })
}

#[derive(serde::Serialize)]
pub(crate) struct RemoveResult {
    removed: Vec<String>,
    /// Reasons why entries were kept.
    errors: Vec<String>,
}

/// Remove entries, and optionally their files. An entry stays when its file cannot be
/// deleted, so the user does not lose track of it.
#[tauri::command]
pub(crate) async fn remove_downloads(
    app: AppHandle,
    ids: Vec<String>,
    delete_files: bool,
    engine: State<'_, Engine>,
) -> Result<RemoveResult, String> {
    let mut result = RemoveResult {
        removed: Vec::new(),
        errors: Vec::new(),
    };
    let mut rows = engine.items.lock().await;
    for row in rows.iter().filter(|row| ids.contains(&row.id)) {
        if row.is_active() {
            result
                .errors
                .push(format!("{} is still downloading", row.name));
            continue;
        }
        if delete_files {
            if let Err(error) = delete_outputs(row).await {
                result.errors.push(error);
                continue;
            }
        }
        clear_partial_data(row).await;
        result.removed.push(row.id.clone());
    }
    rows.retain(|row| !result.removed.contains(&row.id));
    drop(rows);
    persist_items(&app).await?;
    Ok(result)
}

async fn find_item(engine: &Engine, id: &str) -> Result<Download, String> {
    let rows = engine.items.lock().await;
    rows.iter()
        .find(|row| row.id == id)
        .cloned()
        .ok_or_else(|| "Download not found".into())
}

/// Open a path with the default application of the operating system.
pub(crate) fn open_with_system(target: impl AsRef<std::ffi::OsStr>) -> Result<(), String> {
    let target = target.as_ref();
    let program = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = Command::new(program)
        .arg(target)
        .spawn()
        .map_err(|error| format!("Could not open {}: {error}", Path::new(target).display()))?;
    // Wait in the background so the helper does not stay behind as a zombie process.
    tauri::async_runtime::spawn(async move { child.wait().await });
    Ok(())
}

/// Accepts an ID rather than a path, so only finished downloads can be opened.
#[tauri::command]
pub(crate) async fn open_download_file(
    id: String,
    engine: State<'_, Engine>,
) -> Result<(), String> {
    let item = find_item(&engine, &id).await?;
    if item.status != "Completed" {
        return Err("The download is not finished yet".into());
    }
    let files = output_files(&item).await?;
    let file = files.first().ok_or("The file was moved or deleted")?;
    open_with_system(file)
}

#[tauri::command]
pub(crate) async fn open_download_folder(
    id: String,
    engine: State<'_, Engine>,
) -> Result<(), String> {
    let item = find_item(&engine, &id).await?;
    let path = PathBuf::from(&item.path);
    let directory = if item.video_job {
        path.as_path()
    } else {
        path.parent().ok_or("The download has no folder")?
    };
    if !directory.is_dir() {
        return Err("The folder no longer exists".into());
    }
    open_with_system(directory)
}

/// Parts of a paused or failed download; running ones send `parts-update` events.
#[tauri::command]
pub(crate) async fn get_parts(
    id: String,
    engine: State<'_, Engine>,
) -> Result<Vec<TrackPart>, String> {
    let item = find_item(&engine, &id).await?;
    Ok(match workspace::existing(&item) {
        Some(folder) => tracks::saved_parts(&folder).await,
        None => Vec::new(),
    })
}

/// Where parts would go with this setting, and whether that is a good place.
#[tauri::command]
pub(crate) async fn temp_folder_info(directory: String) -> workspace::TempFolderInfo {
    workspace::info(&directory)
}

#[tauri::command]
pub(crate) async fn check_tools() -> Vec<crate::tools::ToolStatus> {
    crate::tools::status().await
}

fn selected_directory(output: std::process::Output) -> Result<Option<String>, String> {
    if !output.status.success() {
        // Native folder dialogs use a non-zero exit status when the user cancels.
        return Ok(None);
    }
    let path = String::from_utf8(output.stdout)
        .map_err(|e| format!("Folder chooser returned an invalid path: {e}"))?;
    let path = path.trim();
    Ok((!path.is_empty()).then(|| path.to_string()))
}

/// Text from the interface for a part of the system, which gets one short line.
fn system_label(text: &str) -> String {
    let line = text.chars().filter(|c| !c.is_control()).take(80);
    line.collect::<String>().trim().to_string()
}

/// The tray menu, whose language follows the interface.
pub(crate) struct TrayMenu {
    pub(crate) open: tauri::menu::MenuItem<tauri::Wry>,
    pub(crate) quit: tauri::menu::MenuItem<tauri::Wry>,
}

fn is_language_code(code: &str) -> bool {
    (1..=16).contains(&code.len()) && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The interface tells which language it shows, so the tray and the browser can use it too.
#[tauri::command]
pub(crate) fn announce_language(
    engine: State<'_, Engine>,
    menu: State<'_, TrayMenu>,
    language: String,
    open: String,
    quit: String,
) -> Result<(), String> {
    if !is_language_code(&language) {
        return Err("Unknown language".into());
    }
    if let Ok(mut current) = engine.language.lock() {
        *current = language;
    }
    for (item, label) in [
        (&menu.open, system_label(&open)),
        (&menu.quit, system_label(&quit)),
    ] {
        if !label.is_empty() {
            item.set_text(label).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn choose_download_directory(title: String) -> Result<Option<String>, String> {
    // Passed on as a value, never as part of a script.
    let title = system_label(&title);
    #[cfg(target_os = "linux")]
    {
        let zenity_title = format!("--title={title}");
        let pickers: [(&str, &[&str]); 2] = [
            (
                "zenity",
                &["--file-selection", "--directory", &zenity_title],
            ),
            ("kdialog", &["--getexistingdirectory", "--title", &title]),
        ];
        for (program, args) in pickers {
            match Command::new(program).args(args).output().await {
                Ok(output) => return selected_directory(output),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("Could not open folder chooser: {error}")),
            }
        }
        return Err(
            "No folder chooser is installed. Install Zenity or KDialog and try again.".into(),
        );
    }
    #[cfg(target_os = "macos")]
    {
        let output = Command::new("osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "POSIX path of (choose folder with prompt (item 1 of argv))",
                "-e",
                "end run",
                "--",
                &title,
            ])
            .output()
            .await
            .map_err(|e| format!("Could not open the folder chooser: {e}"))?;
        return selected_directory(output);
    }
    #[cfg(target_os = "windows")]
    {
        let script = "Add-Type -AssemblyName System.Windows.Forms; $dialog = New-Object System.Windows.Forms.FolderBrowserDialog; $dialog.Description = $env:AXONDM_DIALOG_TITLE; $dialog.ShowNewFolderButton = $true; if ($dialog.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { $dialog.SelectedPath }";
        let output = crate::process::command("powershell.exe")
            .args(["-NoProfile", "-STA", "-Command", script])
            .env("AXONDM_DIALOG_TITLE", &title)
            .output()
            .await
            .map_err(|e| format!("Could not open the folder chooser: {e}"))?;
        return selected_directory(output);
    }
    #[allow(unreachable_code)]
    Err("Folder selection is not supported on this platform.".into())
}

#[tauri::command]
pub(crate) async fn get_downloads(engine: State<'_, Engine>) -> Result<Vec<Download>, String> {
    Ok(engine.items.lock().await.clone())
}

#[tauri::command]
pub(crate) async fn get_settings(
    app: AppHandle,
    engine: State<'_, Engine>,
) -> Result<Settings, String> {
    let mut settings = engine.settings.lock().await.clone();
    settings.start_with_system = crate::startup::is_enabled(&app);
    Ok(settings)
}

#[tauri::command]
pub(crate) async fn save_settings(
    app: AppHandle,
    engine: State<'_, Engine>,
    settings: Settings,
) -> Result<Settings, String> {
    if !matches!(settings.theme.as_str(), "system" | "dark" | "light") {
        return Err("Unknown theme".into());
    }
    if !is_language_code(&settings.language) {
        return Err("Unknown language".into());
    }
    let settings = settings.normalized();
    if engine.settings.lock().await.temp_directory != settings.temp_directory {
        workspace::check_base(&settings.temp_directory)?;
    }
    crate::startup::set_enabled(&app, settings.start_with_system)?;
    persist_settings(&app, &settings).await?;
    engine.apply_settings(settings.clone()).await;
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_labels_are_one_short_line() {
        assert_eq!(system_label(" Ouvrir\nAxonDM\0 "), "OuvrirAxonDM");
        assert_eq!(system_label("اختر مجلد التنزيل"), "اختر مجلد التنزيل");
        assert_eq!(system_label(&"x".repeat(500)).len(), 80);
    }

    #[tokio::test]
    async fn move_file_works_and_creates_destination_dirs() {
        let temp_dir = std::env::temp_dir().join(format!("axondm_test_{}", std::process::id()));
        let source_dir = temp_dir.join("source");
        let dest_dir = temp_dir.join("nested/destination");
        tokio::fs::create_dir_all(&source_dir).await.unwrap();

        let source_file = source_dir.join("test_file.txt");
        tokio::fs::write(&source_file, b"hello AxonDM")
            .await
            .unwrap();

        let dest_file = dest_dir.join("test_file.txt");
        let res = move_file(&source_file, &dest_file).await;
        assert!(res.is_ok(), "move_file failed: {:?}", res);

        assert!(!source_file.exists());
        assert!(dest_file.exists());
        let content = tokio::fs::read(&dest_file).await.unwrap();
        assert_eq!(content, b"hello AxonDM");

        // Moving must never overwrite something that is already there.
        tokio::fs::write(&source_file, b"other").await.unwrap();
        assert!(move_file(&source_file, &dest_file).await.is_err());
        assert_eq!(tokio::fs::read(&dest_file).await.unwrap(), b"hello AxonDM");

        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    }
}
