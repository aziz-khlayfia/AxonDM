//! Downloads yt-dlp, FFmpeg, and Deno from their projects for people who do not have them.
//! Every file is compared with the checksum its project publishes before it is started.
use crate::{
    models::Engine,
    net, tools,
    transfer::{Outcome, Transfer, TransferError},
    workspace,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, State};

/// Larger than any of these programs, so a broken archive cannot fill the disk.
const MAX_PROGRAM: u64 = 1024 * 1024 * 1024;
const MAX_CHECKSUMS: usize = 64 * 1024;
const MB: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Tool {
    YtDlp,
    Ffmpeg,
    Deno,
}

/// One file to download, and the programs it holds.
#[derive(Debug, PartialEq)]
struct Package {
    url: String,
    checksums: String,
    programs: &'static [&'static str],
}

impl Tool {
    fn parse(key: &str) -> Option<Self> {
        [Self::YtDlp, Self::Ffmpeg, Self::Deno]
            .into_iter()
            .find(|tool| tool.key() == key)
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Ffmpeg => "ffmpeg",
            Self::Deno => "deno",
        }
    }

    /// GitHub project whose newest release has a version in its address.
    fn repository(self) -> Option<&'static str> {
        match self {
            Self::YtDlp => Some("yt-dlp/yt-dlp"),
            Self::Deno => Some("denoland/deno"),
            Self::Ffmpeg => None,
        }
    }

    /// Rough download size for this computer, or `None` if there is no build for it.
    pub(crate) fn download_size(self) -> Option<u64> {
        let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
        self.packages(os, arch, "")?;
        Some(
            MB * match (self, os) {
                (Self::YtDlp, "windows") => 23,
                (Self::YtDlp, _) => 40,
                (Self::Ffmpeg, "windows") => 200,
                (Self::Ffmpeg, _) => 63,
                (Self::Deno, _) => 42,
            },
        )
    }

    fn packages(self, os: &str, arch: &str, version: &str) -> Option<Vec<Package>> {
        const FFMPEG: &[&str] = &["ffmpeg", "ffprobe"];
        let github = |repository: &str, release: &str, file: &str, checksums: &str, programs| {
            let base = format!("https://github.com/{repository}/releases/download/{release}");
            Package {
                url: format!("{base}/{file}"),
                checksums: format!("{base}/{checksums}"),
                programs,
            }
        };
        Some(match self {
            Self::YtDlp => {
                let file = match (os, arch) {
                    ("linux", "x86_64") => "yt-dlp_linux",
                    ("linux", "aarch64") => "yt-dlp_linux_aarch64",
                    ("windows", "x86_64") => "yt-dlp.exe",
                    ("windows", "x86") => "yt-dlp_x86.exe",
                    ("windows", "aarch64") => "yt-dlp_arm64.exe",
                    ("macos", _) => "yt-dlp_macos",
                    _ => return None,
                };
                let programs = &["yt-dlp"];
                vec![github(
                    "yt-dlp/yt-dlp",
                    version,
                    file,
                    "SHA2-256SUMS",
                    programs,
                )]
            }
            Self::Deno => {
                let system = match os {
                    "linux" => "unknown-linux-gnu",
                    "windows" => "pc-windows-msvc",
                    "macos" => "apple-darwin",
                    _ => return None,
                };
                if !matches!(arch, "x86_64" | "aarch64") {
                    return None;
                }
                let file = format!("deno-{arch}-{system}.zip");
                let checksums = format!("{file}.sha256sum");
                vec![github(
                    "denoland/deno",
                    version,
                    &file,
                    &checksums,
                    &["deno"],
                )]
            }
            // The yt-dlp project builds FFmpeg for Linux and Windows, but not for macOS.
            Self::Ffmpeg if os == "macos" => {
                let arch = match arch {
                    "aarch64" => "arm64",
                    "x86_64" => "amd64",
                    _ => return None,
                };
                FFMPEG
                    .chunks(1)
                    .map(|programs| {
                        let url = format!(
                            "https://ffmpeg.martin-riedl.de/redirect/latest/macos/{arch}/release/{}.zip",
                            programs[0]
                        );
                        Package { checksums: String::new(), url, programs }
                    })
                    .collect()
            }
            Self::Ffmpeg => {
                let platform = match (os, arch) {
                    ("linux", "x86_64") => "linux64-gpl.tar.xz",
                    ("linux", "aarch64") => "linuxarm64-gpl.tar.xz",
                    ("windows", "x86_64") => "win64-gpl.zip",
                    ("windows", "x86") => "win32-gpl.zip",
                    ("windows", "aarch64") => "winarm64-gpl.zip",
                    _ => return None,
                };
                let file = format!("ffmpeg-master-latest-{platform}");
                vec![github(
                    "yt-dlp/FFmpeg-Builds",
                    "latest",
                    &file,
                    "checksums.sha256",
                    FFMPEG,
                )]
            }
        })
    }
}

/// Follow redirects without downloading. These servers sometimes refuse a good address once.
pub(crate) async fn final_url(url: &str) -> Result<url::Url, String> {
    let mut problem = String::new();
    for attempt in 0..4 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(700 * attempt)).await;
        }
        match net::client()?.head(url).send().await {
            Ok(response) if response.status().is_success() => return Ok(response.url().clone()),
            Ok(response) => problem = format!("the server answered {}", response.status()),
            Err(_) => problem = "could not connect".into(),
        }
    }
    Err(format!(
        "The download server could not be reached: {problem}"
    ))
}

fn is_version(text: &str) -> bool {
    !text.is_empty()
        && text.len() < 40
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
        && text.contains('.')
}

async fn latest_version(repository: &str) -> Result<String, String> {
    let page = final_url(&format!("https://github.com/{repository}/releases/latest")).await?;
    page.path_segments()
        .and_then(|mut parts| parts.next_back())
        .filter(|version| is_version(version))
        .map(str::to_string)
        .ok_or_else(|| "Could not find the newest version".into())
}

/// The packages of this tool for one computer, with addresses that name an exact release.
async fn locate(tool: Tool, os: &str, arch: &str) -> Result<Vec<Package>, String> {
    let version = match tool.repository() {
        Some(repository) => latest_version(repository).await?,
        None => String::new(),
    };
    let mut packages = tool
        .packages(os, arch, &version)
        .ok_or("There is no ready-made download for this computer")?;
    for package in &mut packages {
        if package.checksums.is_empty() {
            package.url = final_url(&package.url).await?.to_string();
            package.checksums = format!("{}.sha256", package.url);
        }
    }
    Ok(packages)
}

/// Find the checksum of `file` in a list, or the only checksum in a file made for it.
fn find_checksum(text: &str, file: &str) -> Option<String> {
    let hash = |line: &str| {
        line.split_whitespace()
            .find(|word| word.len() == 64 && word.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase)
    };
    let named = |line: &&str| {
        line.split_whitespace()
            .any(|word| word.trim_start_matches('*') == file)
    };
    if let Some(found) = text.lines().find(named).and_then(hash) {
        return Some(found);
    }
    let mut all = text.lines().filter_map(hash);
    all.next().filter(|_| all.next().is_none())
}

async fn expected_checksum(package: &Package, file: &str) -> Result<String, String> {
    let missing = |_| "Could not read the checksum of the download".to_string();
    let mut response = net::client()?
        .get(&package.checksums)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(missing)?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(missing)? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_CHECKSUMS {
            return Err("The checksum list is too large".into());
        }
    }
    find_checksum(&String::from_utf8_lossy(&body), file)
        .ok_or_else(|| "The project did not publish a checksum for this download".into())
}

fn file_checksum(path: &Path) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut hasher)?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Delete a download that is not exactly what its project published.
fn verify(path: &Path, expected: &str) -> Result<(), String> {
    if file_checksum(path).map_err(|error| error.to_string())? == expected {
        return Ok(());
    }
    let _ = std::fs::remove_file(path);
    Err("The download does not match the checksum of its project, so it was deleted. Try again later.".into())
}

/// `ffmpeg` for an entry such as `ffmpeg-master/bin/ffmpeg.exe`. Only the last part of the
/// name counts and only expected programs match, so an archive cannot choose where to write.
fn program_of(entry: &str, programs: &[&'static str]) -> Option<&'static str> {
    let name = entry.rsplit(['/', '\\']).next()?;
    let name = name.strip_suffix(".exe").unwrap_or(name);
    programs.iter().copied().find(|program| *program == name)
}

fn write_program(source: impl Read, path: &Path) -> std::io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    if std::io::copy(&mut source.take(MAX_PROGRAM + 1), &mut file)? > MAX_PROGRAM {
        return Err(std::io::Error::other("the program is too large"));
    }
    #[cfg(unix)]
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    file.sync_all()
}

/// Where a new program waits until it has proven that it starts.
fn staged(directory: &Path, program: &str) -> PathBuf {
    directory.join(format!("{program}.new{}", std::env::consts::EXE_SUFFIX))
}

/// Unpack the wanted programs into `directory` under their staged names.
fn unpack(archive: &Path, programs: &[&'static str], directory: &Path) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("Could not unpack the download: {error}");
    let name = archive.to_string_lossy();
    let file = std::fs::File::open(archive).map_err(failed)?;
    let mut found = Vec::new();
    if name.ends_with(".zip") {
        let mut zip = zip::ZipArchive::new(file).map_err(|error| failed(error.into()))?;
        for index in 0..zip.len() {
            let entry = zip.by_index(index).map_err(|error| failed(error.into()))?;
            let entry_name = String::from_utf8_lossy(entry.name_raw()).into_owned();
            if let Some(program) = program_of(&entry_name, programs).filter(|_| entry.is_file()) {
                write_program(entry, &staged(directory, program)).map_err(failed)?;
                found.push(program);
            }
        }
    } else if name.ends_with(".tar.xz") {
        #[cfg(target_os = "linux")]
        for entry in tar::Archive::new(liblzma::read::XzDecoder::new(file))
            .entries()
            .map_err(failed)?
        {
            let entry = entry.map_err(failed)?;
            let path = entry.path().map_err(failed)?.to_string_lossy().into_owned();
            let is_file = entry.header().entry_type().is_file();
            if let Some(program) = program_of(&path, programs).filter(|_| is_file) {
                write_program(entry, &staged(directory, program)).map_err(failed)?;
                found.push(program);
            }
        }
    } else {
        write_program(file, &staged(directory, programs[0])).map_err(failed)?;
        found.push(programs[0]);
    }
    match programs.iter().find(|program| !found.contains(program)) {
        Some(program) => Err(format!("The download does not contain {program}")),
        None => Ok(()),
    }
}

/// Put a tested program in place. Windows cannot overwrite a running program, but it can
/// rename it, so a download that uses the old one is not disturbed.
fn publish(directory: &Path, program: &str) -> std::io::Result<()> {
    let target = directory.join(format!("{program}{}", std::env::consts::EXE_SUFFIX));
    let old = directory.join(format!("{program}.old{}", std::env::consts::EXE_SUFFIX));
    let _ = std::fs::remove_file(&old);
    if target.exists() {
        std::fs::rename(&target, &old)?;
    }
    if let Err(error) = std::fs::rename(staged(directory, program), &target) {
        let _ = std::fs::rename(&old, &target);
        return Err(error);
    }
    let _ = std::fs::remove_file(&old);
    Ok(())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| "Setup stopped unexpectedly".to_string())?
}

/// Download one package into `folder` and return the file once its checksum is right.
async fn fetch(
    package: &Package,
    folder: &Path,
    engine: &Engine,
    stop: &AtomicBool,
    on_progress: impl FnMut(crate::transfer::Progress),
) -> Result<Option<PathBuf>, String> {
    let file = package.url.rsplit('/').next().unwrap_or_default();
    let expected = expected_checksum(package, file).await?;
    let transfer = Transfer {
        client: net::client()?,
        url: &package.url,
        headers: Vec::new(),
        output: folder.join(file),
        parts: folder.to_path_buf(),
        replace: true,
        expect_media: false,
        connections: engine.settings.lock().await.connections,
        slots: None,
        request_size: None,
        limiter: engine.limiter.clone(),
        stop,
    };
    let path = match transfer.run(on_progress).await {
        Ok(Outcome::Completed(path)) => path,
        Ok(Outcome::Stopped) => return Ok(None),
        Err(TransferError::Failed(message)) => return Err(message),
        Err(TransferError::Manifest) => return Err("The server sent the wrong file".into()),
    };
    let checked = path.clone();
    blocking(move || verify(&checked, &expected)).await?;
    Ok(Some(path))
}

#[derive(Clone, Serialize)]
struct SetupProgress {
    key: &'static str,
    downloaded: u64,
    total: Option<u64>,
    /// The download is complete and is now checked and unpacked.
    checking: bool,
}

/// Returns `false` when the user stopped it.
async fn install(app: &AppHandle, tool: Tool, stop: &AtomicBool) -> Result<bool, String> {
    let engine = app.state::<Engine>();
    let directory = tools::managed_directory().ok_or("The folder for tools is not available")?;
    tokio::fs::create_dir_all(directory)
        .await
        .map_err(|error| format!("Could not create {}: {error}", directory.display()))?;
    let base = engine.settings.lock().await.temp_directory.clone();
    let folder = workspace::open_for_tool(tool.key(), &base)?;
    let emit = |downloaded, total, checking| {
        let _ = app.emit(
            "tool-setup",
            SetupProgress {
                key: tool.key(),
                downloaded,
                total,
                checking,
            },
        );
    };
    let result = async {
        emit(0, None, false);
        let packages = locate(tool, std::env::consts::OS, std::env::consts::ARCH).await?;
        for package in &packages {
            let fetched = fetch(package, &folder, &engine, stop, |progress| {
                emit(progress.downloaded, progress.total, progress.joining)
            })
            .await?;
            let Some(archive) = fetched else {
                return Ok(false);
            };
            emit(0, None, true);
            let programs = package.programs;
            blocking(move || {
                unpack(&archive, programs, directory)?;
                std::fs::remove_file(archive).map_err(|error| error.to_string())
            })
            .await?;
        }
        let programs = || packages.iter().flat_map(|package| package.programs);
        for program in programs() {
            tools::version(&staged(directory, program), program).await?;
        }
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        for program in programs() {
            publish(directory, program)
                .map_err(|error| format!("Could not save {program}: {error}"))?;
        }
        Ok(true)
    }
    .await;
    // Nothing half-finished stays behind, whatever the result was.
    let _ = tokio::fs::remove_dir_all(&folder).await;
    for program in ["yt-dlp", "ffmpeg", "ffprobe", "deno"] {
        if tool == Tool::Ffmpeg && program.starts_with("ff") || program == tool.key() {
            let _ = tokio::fs::remove_file(staged(directory, program)).await;
        }
    }
    result
}

/// Setups in progress, with the flag that stops each of them.
static RUNNING: Mutex<Option<HashMap<Tool, Arc<AtomicBool>>>> = Mutex::new(None);

struct Running(Tool, Arc<AtomicBool>);

impl Running {
    fn start(tool: Tool) -> Option<Self> {
        let mut running = RUNNING.lock().unwrap();
        let running = running.get_or_insert_default();
        if running.contains_key(&tool) {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        running.insert(tool, stop.clone());
        Some(Self(tool, stop))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(running) = RUNNING.lock().unwrap().as_mut() {
            running.remove(&self.0);
        }
    }
}

/// Install or update one tool. Returns `false` when the user stopped it.
#[tauri::command]
pub(crate) async fn install_tool(app: AppHandle, key: String) -> Result<bool, String> {
    let tool = Tool::parse(&key).ok_or("Unknown tool")?;
    let running = Running::start(tool).ok_or("This tool is already being set up")?;
    let result = install(&app, tool, &running.1).await;
    tools::forget().await;
    result
}

#[tauri::command]
pub(crate) fn cancel_tool_setup(key: String) {
    let tool = Tool::parse(&key);
    if let Some(stop) = tool.and_then(|tool| RUNNING.lock().unwrap().as_ref()?.get(&tool).cloned())
    {
        stop.store(true, Ordering::Relaxed);
    }
}

/// The newest yt-dlp version, if it is newer than the installed one.
#[tauri::command]
pub(crate) async fn check_ytdlp_update(
    _engine: State<'_, Engine>,
) -> Result<Option<String>, String> {
    static LATEST: tokio::sync::Mutex<Option<(Instant, String)>> =
        tokio::sync::Mutex::const_new(None);
    let installed = tools::ytdlp().await?;
    if Tool::YtDlp.download_size().is_none() {
        return Ok(None);
    }
    let mut latest = LATEST.lock().await;
    let fresh = |(at, _): &&(Instant, String)| at.elapsed() < Duration::from_secs(3600);
    let version = match latest.as_ref().filter(fresh) {
        Some((_, version)) => version.clone(),
        None => {
            let version = latest_version("yt-dlp/yt-dlp").await?;
            *latest = Some((Instant::now(), version.clone()));
            version
        }
    };
    // Versions are dates such as 2026.08.19, so text order is time order.
    Ok((version.as_str() > installed.version.as_str()).then_some(version))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "57fb976d662123be366065e364f0f4a8924007c2988c7b1ca3b309201333cc7a";
    const PLATFORMS: [(&str, &str); 7] = [
        ("linux", "x86_64"),
        ("linux", "aarch64"),
        ("windows", "x86_64"),
        ("windows", "aarch64"),
        ("windows", "x86"),
        ("macos", "x86_64"),
        ("macos", "aarch64"),
    ];

    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("axondm-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn checksums_are_read_in_every_published_format() {
        let list = format!("{}  yt-dlp\n{HASH}  yt-dlp_linux\n", "0".repeat(64));
        assert_eq!(find_checksum(&list, "yt-dlp_linux").as_deref(), Some(HASH));
        assert_eq!(find_checksum(&list, "yt-dlp_macos"), None);
        let windows = format!(
            "\r\nAlgorithm : SHA256\r\nHash      : {}\r\nPath      : C:\\a\\deno.zip\r\n",
            HASH.to_uppercase()
        );
        assert_eq!(find_checksum(&windows, "deno.zip").as_deref(), Some(HASH));
        assert_eq!(find_checksum(HASH, "ffmpeg.zip").as_deref(), Some(HASH));
        assert_eq!(find_checksum("<html>not found</html>", "ffmpeg.zip"), None);
    }

    #[test]
    fn a_changed_download_is_deleted() {
        let folder = folder("verify");
        let file = folder.join("tool");
        std::fs::write(&file, "abc").unwrap();
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(verify(&file, abc), Ok(()));
        std::fs::write(&file, "abd").unwrap();
        assert!(verify(&file, abc).is_err() && !file.exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn archives_cannot_choose_where_programs_go() {
        let programs = &["ffmpeg", "ffprobe"];
        assert_eq!(program_of("x/bin/ffmpeg.exe", programs), Some("ffmpeg"));
        assert_eq!(program_of("../../ffprobe", programs), Some("ffprobe"));
        assert_eq!(program_of("x/bin/ffplay", programs), None);
        assert_eq!(program_of("../../.bashrc", programs), None);
        assert_eq!(program_of("ffmpeg/readme.txt", programs), None);
    }

    #[test]
    fn zip_programs_are_unpacked_and_replace_the_old_one() {
        use std::io::Write;
        let folder = folder("unpack");
        let archive = folder.join("deno.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, body) in [("../evil", "bad"), ("a/deno", "new program")] {
            zip.start_file(name, options).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let target = folder.join(format!("deno{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&target, "old program").unwrap();
        unpack(&archive, &["deno"], &folder).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old program");
        publish(&folder, "deno").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new program");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
        assert!(!folder.parent().unwrap().join("evil").exists());
        assert!(unpack(&archive, &["ffmpeg"], &folder).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn versions_from_addresses_are_checked() {
        assert!(is_version("2026.12.12") && is_version("v2.9.10"));
        assert!(!is_version("latest") && !is_version("../1.0") && !is_version(""));
    }

    /// Needs the internet: every supported computer has a download with a checksum.
    #[tokio::test]
    #[ignore]
    async fn every_platform_has_a_published_download() {
        let jobs = PLATFORMS.into_iter().flat_map(|(os, arch)| {
            [Tool::YtDlp, Tool::Ffmpeg, Tool::Deno].map(|tool| async move {
                // Deno has no 32-bit build.
                if tool == Tool::Deno && arch == "x86" {
                    return assert_eq!(tool.packages(os, arch, "1.0"), None);
                }
                for package in locate(tool, os, arch).await.unwrap() {
                    let file = package.url.rsplit('/').next().unwrap();
                    final_url(&package.url).await.unwrap();
                    let checksum = expected_checksum(&package, file).await;
                    assert!(checksum.is_ok(), "{tool:?} {os} {arch}: {checksum:?}");
                    println!("ok {os} {arch} {file}");
                }
            })
        });
        futures_util::future::join_all(jobs).await;
    }
}
