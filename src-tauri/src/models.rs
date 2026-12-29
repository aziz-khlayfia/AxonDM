use crate::{jobs::JobQueue, transfer::RateLimiter};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tokio::sync::Mutex;

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Download {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) url: String,
    pub(crate) path: String,
    pub(crate) status: String,
    pub(crate) downloaded: u64,
    pub(crate) total: Option<u64>,
    pub(crate) speed: u64,
    pub(crate) eta: Option<u64>,
    #[serde(default)]
    pub(crate) progress: Option<f64>,
    #[serde(default)]
    pub(crate) category: String,
    #[serde(default)]
    pub(crate) video_job: bool,
    #[serde(default)]
    pub(crate) media_url: Option<String>,
    #[serde(default)]
    pub(crate) audio_url: Option<String>,
    #[serde(default)]
    pub(crate) capture_id: Option<String>,
    #[serde(default)]
    pub(crate) cookies_from_browser: Option<String>,
    #[serde(default)]
    pub(crate) headers: Option<HashMap<String, String>>,
    /// How the stream was discovered: "ytdlp", "manifest", or "direct".
    #[serde(default)]
    pub(crate) source_type: Option<String>,
    /// yt-dlp format ID chosen by the user in the format modal.
    #[serde(default)]
    pub(crate) format_id: Option<String>,
    /// The user confirmed replacing an existing file with the same name.
    #[serde(default)]
    pub(crate) replace_existing: bool,
    /// Why the last attempt failed, so the reason outlives its notification.
    #[serde(default)]
    pub(crate) error: Option<String>,
    /// Folder holding the parts until the download is complete.
    #[serde(default)]
    pub(crate) temp_path: Option<String>,
    /// Every part has arrived and they are being joined into the final file.
    #[serde(default)]
    pub(crate) joining: bool,
    /// Finished and total stream fragments of a yt-dlp download.
    #[serde(default)]
    pub(crate) fragments: Option<[u64; 2]>,
}

impl Download {
    /// A job exists that will still change this entry.
    pub(crate) fn is_active(&self) -> bool {
        matches!(
            self.status.as_str(),
            "Queued" | "Downloading" | "Pausing" | "Stopping"
        )
    }

    /// Partial data may exist that a later attempt will continue.
    pub(crate) fn is_unfinished(&self) -> bool {
        matches!(self.status.as_str(), "Paused" | "Interrupted" | "Failed")
    }

    pub(crate) fn can_resume(&self) -> bool {
        self.is_unfinished() || self.status == "Cancelled"
    }

    /// Both entries would write to the same files.
    pub(crate) fn shares_output(&self, other: &Self) -> bool {
        self.video_job == other.video_job && self.path == other.path && self.name == other.name
    }

    /// Identifies one captured video, so a repeated click does not start it twice.
    pub(crate) fn capture_key(&self) -> &str {
        self.capture_id
            .as_deref()
            .or(self.media_url.as_deref())
            .unwrap_or(&self.url)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    /// "system" or a language code; the interface holds the texts.
    pub(crate) language: String,
    pub(crate) default_directory: String,
    pub(crate) category_directories: HashMap<String, String>,
    pub(crate) theme: String,
    pub(crate) close_to_tray: bool,
    /// What the user asked for; the system has the last word, see `startup.rs`.
    pub(crate) start_with_system: bool,
    /// Connections per download.
    pub(crate) connections: usize,
    /// Downloads running at the same time; the rest wait in the queue.
    pub(crate) max_concurrent: usize,
    /// Bytes per second across HTTP downloads, or zero for no limit.
    pub(crate) speed_limit: u64,
    /// Where parts are kept; empty means the temporary folder of the system.
    pub(crate) temp_directory: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: "system".into(),
            default_directory: String::new(),
            category_directories: HashMap::new(),
            theme: "system".into(),
            close_to_tray: true,
            start_with_system: true,
            connections: 8,
            max_concurrent: 3,
            speed_limit: 0,
            temp_directory: String::new(),
        }
    }
}

impl Settings {
    pub(crate) fn normalized(mut self) -> Self {
        self.connections = self.connections.clamp(1, 16);
        self.temp_directory = self.temp_directory.trim().to_string();
        self.max_concurrent = self.max_concurrent.clamp(1, 10);
        self
    }

    /// Category folder, then default folder.
    pub(crate) fn directory_for(&self, category: &str) -> Option<String> {
        self.category_directories
            .get(category)
            .into_iter()
            .chain([&self.default_directory])
            .find(|directory| !directory.trim().is_empty())
            .cloned()
    }
}

#[derive(Default)]
pub(crate) struct Engine {
    pub(crate) items: Mutex<Vec<Download>>,
    pub(crate) stopped: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub(crate) cancelled: Mutex<HashSet<String>>,
    pub(crate) settings: Mutex<Settings>,
    pub(crate) close_to_tray: AtomicBool,
    pub(crate) quit_requested: AtomicBool,
    pub(crate) queue: JobQueue,
    pub(crate) limiter: Arc<RateLimiter>,
    pub(crate) persist_guard: Mutex<()>,
    /// Code of the language on screen, which the browser extension follows. Empty until known.
    pub(crate) language: std::sync::Mutex<String>,
}

impl Engine {
    /// Make settings take effect immediately, including for running downloads.
    pub(crate) async fn apply_settings(&self, settings: Settings) {
        self.close_to_tray
            .store(settings.close_to_tray, Ordering::Relaxed);
        self.queue.set_limit(settings.max_concurrent);
        self.limiter.set(settings.speed_limit);
        *self.settings.lock().await = settings;
    }
}
