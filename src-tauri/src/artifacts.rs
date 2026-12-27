//! Files a download owns in its destination folder. Parts live in `workspace.rs`.
use crate::{
    models::Download,
    util::{is_video_output_name, numbered_name},
    workspace,
};
use std::path::{Path, PathBuf};

const RESUME_SUFFIX: &str = ".axondm-resume.json";

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// Where a file is assembled before it gets its final name.
pub(crate) fn part_path(output: &Path) -> PathBuf {
    with_suffix(output, ".part")
}

fn is_resume_name(name: &str) -> bool {
    name.ends_with(RESUME_SUFFIX) || name.ends_with(".axondm-resume.json.tmp")
}

async fn existing(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for path in paths {
        if tokio::fs::try_exists(&path).await.unwrap_or(false) {
            found.push(path);
        }
    }
    found
}

async fn scan(directory: &Path, matches: impl Fn(&str) -> bool) -> Result<Vec<PathBuf>, String> {
    let describe = |error| format!("Could not check downloaded files: {error}");
    let mut entries = match tokio::fs::read_dir(directory).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(describe(error)),
    };
    let mut paths = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(describe)? {
        if matches(&entry.file_name().to_string_lossy())
            && entry.file_type().await.map_err(describe)?.is_file()
        {
            paths.push(entry.path());
        }
    }
    Ok(paths)
}

/// Finished and partial media files, without resume state.
pub(crate) async fn output_files(item: &Download) -> Result<Vec<PathBuf>, String> {
    let path = PathBuf::from(&item.path);
    if item.video_job {
        scan(&path, |name| is_video_output_name(name, &item.name)).await
    } else {
        // An unfinished download does not own a file with the final name.
        let partial = part_path(&path);
        Ok(if item.status != "Completed" {
            existing([partial]).await
        } else {
            existing([path, partial]).await
        })
    }
}

/// Resume state that older versions kept beside the destination.
async fn old_resume_files(item: &Download) -> Vec<PathBuf> {
    let path = PathBuf::from(&item.path);
    if item.video_job {
        let prefix = format!("{}.", item.name);
        scan(&path, |name| {
            name.starts_with(&prefix) && is_resume_name(name)
        })
        .await
        .unwrap_or_default()
    } else {
        existing([with_suffix(&path, RESUME_SUFFIX)]).await
    }
}

/// Delete everything needed to continue a download.
pub(crate) async fn clear_partial_data(item: &Download) {
    workspace::remove(item).await;
    for path in old_resume_files(item).await {
        let _ = tokio::fs::remove_file(path).await;
    }
}

pub(crate) async fn delete_outputs(item: &Download) -> Result<(), String> {
    for path in output_files(item).await? {
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("Could not delete downloaded file: {error}")),
        }
    }
    Ok(())
}

/// Give a finished part file its final name. A file that appeared meanwhile is kept,
/// and the download gets a numbered name instead, unless replacing was confirmed.
pub(crate) async fn publish(part: &Path, output: &Path, replace: bool) -> Result<PathBuf, String> {
    let mut target = output.to_path_buf();
    if !replace && target.exists() {
        let name = target
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let free = numbered_name(&name, true, |name| output.with_file_name(name).exists())
            .ok_or("Could not find an available filename")?;
        target = output.with_file_name(free);
    }
    tokio::fs::rename(part, &target)
        .await
        .map_err(|error| format!("Could not save the finished file: {error}"))?;
    Ok(target)
}

/// Move a finished file out of the temporary folder, which may be on another disk.
pub(crate) async fn deliver(
    source: &Path,
    output: &Path,
    replace: bool,
) -> Result<PathBuf, String> {
    let part = part_path(output);
    if tokio::fs::rename(source, &part).await.is_err() {
        if let Err(error) = tokio::fs::copy(source, &part).await {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(format!("Could not write to {}: {error}", output.display()));
        }
        let _ = tokio::fs::remove_file(source).await;
    }
    publish(&part, output, replace).await
}
