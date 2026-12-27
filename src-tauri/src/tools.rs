//! Locates yt-dlp, FFmpeg, and a JavaScript runtime and remembers them.
use crate::{process::command, tool_setup::Tool};
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};
use tokio::sync::Mutex;

/// First yt-dlp release that accepts `--js-runtimes`.
const JS_RUNTIME_VERSION: &str = "2025.11.12";

#[derive(Clone)]
pub(crate) struct YtDlp {
    pub(crate) path: PathBuf,
    pub(crate) version: String,
    /// Value for `--js-runtimes`. It names the full path, because yt-dlp only searches PATH.
    pub(crate) js_runtime: Option<String>,
}

/// Tools that AxonDM installed for the user. The local folder never roams between computers.
static MANAGED: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn set_managed_directory(directory: PathBuf) {
    let _ = MANAGED.set(directory);
}

pub(crate) fn managed_directory() -> Option<&'static Path> {
    MANAGED.get().map(PathBuf::as_path)
}

fn find_executable(name: &str) -> Option<PathBuf> {
    let executable = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap_or_default();
    // Desktop launchers often start apps without the user's shell PATH.
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let extra = home
        .iter()
        .flat_map(|home| {
            [
                ".local/bin",
                ".cargo/bin",
                ".deno/bin",
                ".local/share/axondm/bin",
            ]
            .map(|directory| home.join(directory))
        })
        .chain(["/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
    // A tool the user installed here on purpose wins over an older one of the system.
    managed_directory()
        .map(Path::to_path_buf)
        .into_iter()
        .chain(std::env::split_paths(&path))
        .chain(extra)
        .map(|directory| directory.join(&executable))
        .find(|candidate| candidate.is_file())
}

/// Start the program once to learn its version and prove that it works.
pub(crate) async fn version(path: &Path, name: &str) -> Result<String, String> {
    let failed = || format!("{name} could not start. Check its installation.");
    let flag = if name.starts_with("ff") {
        "-version"
    } else {
        "--version"
    };
    let output = tokio::time::timeout(
        Duration::from_secs(60),
        command(path).arg(flag).kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| failed())?
    .map_err(|_| failed())?;
    if !output.status.success() {
        return Err(failed());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn locate(name: &str) -> Result<PathBuf, String> {
    find_executable(name)
        .ok_or_else(|| format!("{name} was not found. Set up the video tools in Settings."))
}

fn js_runtime() -> Option<String> {
    ["deno", "node", "bun"]
        .into_iter()
        .find_map(|name| find_executable(name).map(|path| format!("{name}:{}", path.display())))
}

// Only successful lookups are kept, so installing a tool does not need a restart.
static YTDLP: Mutex<Option<YtDlp>> = Mutex::const_new(None);
static FFMPEG: Mutex<Option<PathBuf>> = Mutex::const_new(None);

/// Look for every tool again, after one was installed or updated.
pub(crate) async fn forget() {
    *YTDLP.lock().await = None;
    *FFMPEG.lock().await = None;
}

pub(crate) async fn ytdlp() -> Result<YtDlp, String> {
    let mut known = YTDLP.lock().await;
    if let Some(tool) = known.as_ref() {
        return Ok(tool.clone());
    }
    let path = locate("yt-dlp")?;
    let version = version(&path, "yt-dlp").await?;
    let js_runtime = (version.as_str() >= JS_RUNTIME_VERSION)
        .then(js_runtime)
        .flatten();
    Ok(known
        .insert(YtDlp {
            path,
            version,
            js_runtime,
        })
        .clone())
}

pub(crate) async fn ffmpeg() -> Result<PathBuf, String> {
    let mut known = FFMPEG.lock().await;
    if let Some(path) = known.as_ref() {
        return Ok(path.clone());
    }
    let path = locate("ffmpeg")?;
    version(&path, "ffmpeg").await?;
    Ok(known.insert(path).clone())
}

/// The interface looks this name up to warn when captures cannot arrive.
const BRIDGE: &str = "Browser capture";

/// Whether an optional helper is ready, for the settings screen.
#[derive(serde::Serialize)]
pub(crate) struct ToolStatus {
    name: &'static str,
    ready: bool,
    detail: String,
    /// Name for `install_tool`, when AxonDM can install this on the current computer.
    key: Option<&'static str>,
    download_size: Option<u64>,
}

pub(crate) async fn status() -> Vec<ToolStatus> {
    // Somebody who opens this screen may have just installed a tool.
    forget().await;
    let describe = |name, tool: Option<Tool>, result: Result<String, String>| {
        let download_size = tool.and_then(Tool::download_size);
        ToolStatus {
            name,
            ready: result.is_ok(),
            detail: result.unwrap_or_else(|error| error),
            key: tool.filter(|_| download_size.is_some()).map(Tool::key),
            download_size,
        }
    };
    let origin = |path: &Path| match path.parent() == managed_directory() {
        true => "Set up by AxonDM".to_string(),
        false => path.display().to_string(),
    };
    // A missing tool says what it is for; one that is broken keeps its error.
    let missing = |name: &str, purpose: &str, error: String| match find_executable(name) {
        Some(_) => error,
        None => purpose.to_string(),
    };
    let (ytdlp, ffmpeg) = tokio::join!(ytdlp(), ffmpeg());
    let bridge = match crate::bridge::STATUS.get() {
        Some(Err(std::io::ErrorKind::AddrInUse)) => {
            Err("Another AxonDM or app uses port 17321. Close it, then restart AxonDM.".into())
        }
        Some(Err(error)) => Err(format!("Could not open port 17321: {error}")),
        _ => Ok("Ready for the browser extension".into()),
    };
    vec![
        describe(BRIDGE, None, bridge),
        describe(
            "yt-dlp",
            Some(Tool::YtDlp),
            ytdlp
                .map(|tool| format!("Version {}", tool.version))
                .map_err(|error| {
                    missing("yt-dlp", "Finds videos on YouTube and other sites", error)
                }),
        ),
        describe(
            "FFmpeg",
            Some(Tool::Ffmpeg),
            ffmpeg
                .map(|path| origin(&path))
                .map_err(|error| missing("ffmpeg", "Joins picture and sound", error)),
        ),
        describe(
            "JavaScript runtime",
            Some(Tool::Deno),
            js_runtime()
                .map(|runtime| match runtime.split(':').next() {
                    Some("deno") => "Deno".into(),
                    Some("node") => "Node.js".into(),
                    _ => "Bun".into(),
                })
                .ok_or_else(|| "Finds every YouTube quality (Deno)".into()),
        ),
    ]
}
