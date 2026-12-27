//! Temporary folders: every download keeps its parts in `<base>/axon-dm-temp/<id>`.
use crate::models::Download;
use std::path::{Path, PathBuf};

const ROOT: &str = "axon-dm-temp";

/// The chosen folder, or the temporary folder of the system when none is set.
pub(crate) fn root(base: &str) -> PathBuf {
    match base.trim() {
        "" => std::env::temp_dir(),
        base => PathBuf::from(base),
    }
    .join(ROOT)
}

/// Create a folder only this user can open. The system folder is shared with other
/// users, so a link or a folder that somebody else prepared is refused.
fn create_private(path: &Path) -> Result<(), String> {
    let describe = |error| {
        format!(
            "Could not create temporary folder {}: {error}",
            path.display()
        )
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(describe)?;
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(path) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
            return Err(describe(error))
        }
        _ => {}
    }
    let metadata = std::fs::symlink_metadata(path).map_err(describe)?;
    #[cfg(unix)]
    let is_ours =
        std::os::unix::fs::MetadataExt::uid(&metadata) == rustix::process::geteuid().as_raw();
    #[cfg(not(unix))]
    let is_ours = true;
    if metadata.is_dir() && is_ours {
        Ok(())
    } else {
        Err(format!(
            "{} belongs to someone else. Choose another temporary folder in Settings.",
            path.display()
        ))
    }
}

pub(crate) fn check_base(base: &str) -> Result<(), String> {
    if !base.is_empty() && !Path::new(base).is_absolute() {
        return Err("The temporary folder must be a full path".into());
    }
    create_private(&root(base))
}

/// Folder for one download. A folder that still exists is kept, so changing the setting
/// does not lose the parts of a paused download.
pub(crate) fn open(item: &Download, base: &str) -> Result<PathBuf, String> {
    let directory = existing(item).unwrap_or_else(|| root(base).join(&item.id));
    if let Some(root) = directory.parent() {
        create_private(root)?;
    }
    create_private(&directory)?;
    Ok(directory)
}

/// Folder for the download of a helper program.
pub(crate) fn open_for_tool(key: &str, base: &str) -> Result<PathBuf, String> {
    let root = root(base);
    create_private(&root)?;
    let directory = root.join(format!("tool-{key}"));
    create_private(&directory)?;
    Ok(directory)
}

/// The recorded folder, only if it has the expected shape. The path is read from a file
/// and its contents get deleted, so it must never point anywhere else.
fn recorded(item: &Download) -> Option<PathBuf> {
    let path = PathBuf::from(item.temp_path.as_deref()?);
    let is_id = !item.id.is_empty() && item.id.chars().all(|c| c.is_ascii_digit() || c == '-');
    let has_shape = path.is_absolute()
        && path
            .file_name()
            .is_some_and(|name| name == item.id.as_str())
        && path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name == ROOT);
    (is_id && has_shape).then_some(path)
}

pub(crate) fn existing(item: &Download) -> Option<PathBuf> {
    recorded(item).filter(|path| path.is_dir())
}

pub(crate) async fn remove(item: &Download) {
    let Some(path) = existing(item) else {
        return;
    };
    if let Err(error) = tokio::fs::remove_dir_all(&path).await {
        eprintln!("[AxonDM] Could not delete {}: {error}", path.display());
    }
    remove_if_empty(item).await;
}

/// Tidy up after a job that saved nothing, such as a link that no longer works.
pub(crate) async fn remove_if_empty(item: &Download) {
    let Some(path) = recorded(item) else {
        return;
    };
    // Removing a folder fails when it still holds something, which is intended.
    let _ = tokio::fs::remove_dir(&path).await;
    if let Some(root) = path.parent() {
        let _ = tokio::fs::remove_dir(root).await;
    }
}

/// Free bytes for this user, or `None` where the system does not say.
fn free_space(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let stats = rustix::fs::statvfs(path).ok()?;
        Some(stats.f_bavail.saturating_mul(stats.f_frsize))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

fn is_same_disk(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        let device = |path: &Path| {
            let metadata = std::fs::metadata(path).ok()?;
            Some(std::os::unix::fs::MetadataExt::dev(&metadata))
        };
        device(a).is_some() && device(a) == device(b)
    }
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        false
    }
}

fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1024f64.powi(3))
}

/// Fail before downloading rather than when the disk is full. Parts and the joined file
/// exist at the same time, so one disk may have to hold both.
pub(crate) fn ensure_space(
    parts: &Path,
    remaining: u64,
    destination: &Path,
    total: u64,
) -> Result<(), String> {
    let shared = is_same_disk(parts, destination);
    let checks = [
        (
            parts,
            remaining,
            "Choose another temporary folder in Settings",
        ),
        (
            destination,
            if shared {
                total.saturating_add(remaining)
            } else {
                total
            },
            "Free some space",
        ),
    ];
    for (folder, needed, advice) in checks {
        if let Some(free) = free_space(folder).filter(|free| *free < needed) {
            return Err(format!(
                "Not enough space in {}: this needs {} and {} is free. {advice}, then retry.",
                folder.display(),
                gigabytes(needed),
                gigabytes(free),
            ));
        }
    }
    Ok(())
}

#[derive(serde::Serialize)]
pub(crate) struct TempFolderInfo {
    path: PathBuf,
    free: Option<u64>,
    /// The folder is kept in memory: small, and emptied by a restart.
    in_memory: bool,
}

pub(crate) fn info(base: &str) -> TempFolderInfo {
    let path = root(base);
    let base = path.parent().unwrap_or(&path);
    #[cfg(target_os = "linux")]
    let in_memory = {
        const TMPFS_MAGIC: u64 = 0x0102_1994;
        rustix::fs::statfs(base).is_ok_and(|stats| stats.f_type as u64 == TMPFS_MAGIC)
    };
    #[cfg(not(target_os = "linux"))]
    let in_memory = false;
    TempFolderInfo {
        free: free_space(base),
        in_memory,
        path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, temp_path: Option<&Path>) -> Download {
        Download {
            id: id.into(),
            temp_path: temp_path.map(|path| path.to_string_lossy().into_owned()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn folders_are_private_kept_and_removed() {
        let base = std::env::temp_dir().join(format!("axondm-workspace-{}", std::process::id()));
        let base_text = base.to_string_lossy().into_owned();
        let mut entry = item("12-3", None);
        let folder = open(&entry, &base_text).unwrap();
        assert_eq!(folder, base.join(ROOT).join("12-3"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        entry.temp_path = Some(folder.to_string_lossy().into_owned());
        // A changed setting must not lose existing parts.
        assert_eq!(open(&entry, "/somewhere/else").unwrap(), folder);
        std::fs::write(folder.join("part-001"), b"x").unwrap();
        remove(&entry).await;
        assert!(!base.join(ROOT).exists() && base.exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[tokio::test]
    async fn never_deletes_unexpected_folders() {
        let base = std::env::temp_dir().join(format!("axondm-guard-{}", std::process::id()));
        let other = base.join("documents").join("1-1");
        std::fs::create_dir_all(&other).unwrap();
        for entry in [
            item("1-1", Some(&other)),
            item("", Some(&base.join(ROOT))),
            item("..", Some(&base.join(ROOT).join(".."))),
            item("2-2", Some(&other)),
        ] {
            assert!(recorded(&entry).is_none());
            remove(&entry).await;
        }
        assert!(other.exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_link_in_place_of_the_folder() {
        let base = std::env::temp_dir().join(format!("axondm-link-{}", std::process::id()));
        std::fs::create_dir_all(base.join("target")).unwrap();
        std::os::unix::fs::symlink(base.join("target"), base.join(ROOT)).unwrap();
        assert!(open(&item("1-1", None), &base.to_string_lossy()).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn reports_missing_space_before_starting() {
        let folder = std::env::temp_dir();
        assert!(ensure_space(&folder, 1, &folder, 1).is_ok());
        #[cfg(unix)]
        assert!(ensure_space(&folder, u64::MAX, &folder, 1)
            .unwrap_err()
            .starts_with("Not enough space"));
    }
}
