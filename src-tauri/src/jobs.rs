//! Queueing, running, and finishing downloads of every kind.
use crate::{
    artifacts::clear_partial_data,
    file_download,
    models::{Download, Engine},
    net,
    persistence::persist_items,
    transfer::{Outcome, Transfer, TransferError},
    video_download, workspace,
};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Default)]
struct QueueState {
    waiting: VecDeque<String>,
    running: usize,
    limit: usize,
}

/// First-in, first-out queue (unless a job is moved to the front) that limits how many downloads run at once.
#[derive(Default)]
pub(crate) struct JobQueue(Mutex<QueueState>);

pub(crate) struct Slot<'a>(&'a JobQueue);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0 .0.lock().unwrap().running -= 1;
    }
}

impl JobQueue {
    pub(crate) fn set_limit(&self, limit: usize) {
        self.0.lock().unwrap().limit = limit;
    }

    fn enqueue(&self, id: &str) {
        self.0.lock().unwrap().waiting.push_back(id.to_string());
    }

    /// Let a waiting job start before the others.
    pub(crate) fn prioritize(&self, id: &str) -> bool {
        let mut state = self.0.lock().unwrap();
        let Some(index) = state.waiting.iter().position(|waiting| waiting == id) else {
            return false;
        };
        let id = state.waiting.remove(index);
        state.waiting.extend(id);
        state.waiting.rotate_right(1);
        true
    }

    /// Wait for a turn, or return `None` when the job is stopped first.
    async fn acquire(&self, id: &str, stop: &AtomicBool) -> Option<Slot<'_>> {
        loop {
            {
                let mut state = self.0.lock().unwrap();
                if stop.load(Ordering::Relaxed) {
                    state.waiting.retain(|waiting| waiting != id);
                    return None;
                }
                let is_next = state.waiting.front().is_some_and(|next| next == id);
                if is_next && state.running < state.limit.max(1) {
                    state.waiting.pop_front();
                    state.running += 1;
                    return Some(Slot(self));
                }
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }
}

pub(crate) fn new_id() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}-{}", now.as_nanos(), std::process::id())
}

/// Publish live progress to the UI and to the in-memory history.
pub(crate) fn report(app: &AppHandle, item: &Download) {
    let _ = app.emit("progress-update", item);
    // Skipping one update while the list is busy is fine; another follows shortly.
    if let Ok(mut rows) = app.state::<Engine>().items.try_lock() {
        if let Some(row) = rows.iter_mut().find(|row| row.id == item.id) {
            copy_progress(row, item);
        }
    }
}

fn copy_progress(row: &mut Download, item: &Download) {
    row.downloaded = item.downloaded;
    row.total = item.total;
    row.progress = item.progress;
    row.speed = item.speed;
    row.eta = item.eta;
    row.joining = item.joining;
    row.fragments = item.fragments;
}

/// Queue an entry that is already in the history with the status `Queued`.
pub(crate) async fn launch(app: AppHandle, item: Download) {
    let stop = Arc::new(AtomicBool::new(false));
    let engine = app.state::<Engine>();
    engine.cancelled.lock().await.remove(&item.id);
    engine
        .stopped
        .lock()
        .await
        .insert(item.id.clone(), stop.clone());
    engine.queue.enqueue(&item.id);
    let app = app.clone();
    tauri::async_runtime::spawn(async move { run(app, item, stop).await });
}

async fn run(app: AppHandle, mut item: Download, stop: Arc<AtomicBool>) {
    let engine = app.state::<Engine>();
    let result = match engine.queue.acquire(&item.id, &stop).await {
        None => Ok(()),
        Some(_slot) => {
            item.status = "Downloading".into();
            if let Some(row) = engine
                .items
                .lock()
                .await
                .iter_mut()
                .find(|row| row.id == item.id && row.status == "Queued")
            {
                row.status = item.status.clone();
            }
            report(&app, &item);
            match open_workspace(&app, &mut item).await {
                Err(error) => Err(error),
                Ok(()) if item.video_job => video_download::run(&app, &mut item, &stop).await,
                Ok(()) => file_download::run(&app, &mut item, &stop).await,
            }
        }
    };
    finish(&app, item, result, &stop).await;
}

/// Give the job its temporary folder and record it, so parts are found after a crash.
async fn open_workspace(app: &AppHandle, item: &mut Download) -> Result<(), String> {
    let engine = app.state::<Engine>();
    let base = engine.settings.lock().await.temp_directory.clone();
    let folder = workspace::open(item, &base)?.to_string_lossy().into_owned();
    if item.temp_path.as_ref() != Some(&folder) {
        item.temp_path = Some(folder);
        if let Some(row) = engine
            .items
            .lock()
            .await
            .iter_mut()
            .find(|row| row.id == item.id)
        {
            row.temp_path = item.temp_path.clone();
        }
        persist_items(app).await?;
    }
    Ok(())
}

async fn finish(
    app: &AppHandle,
    mut item: Download,
    result: Result<(), String>,
    stop: &AtomicBool,
) {
    let engine = app.state::<Engine>();
    item.speed = 0;
    item.eta = None;
    item.error = None;
    item.joining = false;
    let mut rows = engine.items.lock().await;
    let cancelled = engine.cancelled.lock().await.remove(&item.id);
    engine.stopped.lock().await.remove(&item.id);
    item.status = match &result {
        _ if cancelled => "Cancelled",
        // A job that finished before noticing the stop request is complete.
        Ok(()) if item.progress == Some(100.0) => "Completed",
        _ if stop.load(Ordering::Relaxed) => "Paused",
        Ok(()) => "Completed",
        Err(_) => "Failed",
    }
    .into();
    if item.status == "Failed" {
        item.error = result.as_ref().err().cloned();
    }
    if let Some(row) = rows.iter_mut().find(|row| row.id == item.id) {
        *row = item.clone();
    }
    let _ = app.emit("progress-update", &item);
    drop(rows);
    if let (Err(error), "Failed") = (&result, item.status.as_str()) {
        eprintln!("[AxonDM] Download {} failed: {error}", item.id);
        let _ = app.emit(
            "download-error",
            serde_json::json!({ "id": item.id, "error": error }),
        );
    }
    if matches!(item.status.as_str(), "Cancelled" | "Completed") {
        clear_partial_data(&item).await;
    } else {
        workspace::remove_if_empty(&item).await;
    }
    if let Err(error) = persist_items(app).await {
        eprintln!("[AxonDM] {error}");
    }
}

/// Run the multi-connection engine for an item and mirror its progress.
pub(crate) async fn transfer(
    app: &AppHandle,
    item: &mut Download,
    url: &str,
    output: PathBuf,
    stop: &AtomicBool,
) -> Result<Outcome, TransferError> {
    let engine = app.state::<Engine>();
    let connections = engine.settings.lock().await.connections;
    let referer = item.media_url.is_some().then_some(item.url.as_str());
    let parts = workspace::existing(item)
        .ok_or_else(|| "The temporary folder is missing. Retry the download.".to_string())?;
    let transfer = Transfer {
        client: net::client()?,
        url,
        headers: net::media_header_pairs(item.headers.as_ref(), referer),
        output,
        parts,
        replace: item.replace_existing,
        expect_media: item.video_job,
        connections,
        slots: None,
        request_size: None,
        limiter: engine.limiter.clone(),
        stop,
    };
    let outcome = transfer
        .run(|progress| {
            item.downloaded = progress.downloaded;
            item.total = progress.total;
            item.speed = progress.speed;
            item.eta = progress.eta;
            item.joining = progress.joining;
            let _ = app.emit(
                "parts-update",
                serde_json::json!({ "id": item.id, "parts": progress.parts }),
            );
            item.progress = progress
                .total
                .filter(|total| *total > 0)
                .map(|total| (progress.downloaded as f64 / total as f64 * 100.0).min(99.9));
            report(app, item);
        })
        .await?;
    if matches!(outcome, Outcome::Completed(_)) {
        item.progress = Some(100.0);
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn queue_limits_and_preserves_order() {
        let queue = JobQueue::default();
        queue.set_limit(1);
        let running = AtomicBool::new(false);
        let stopped = AtomicBool::new(true);
        for id in ["a", "b", "c"] {
            queue.enqueue(id);
        }
        let first = queue.acquire("a", &running).await.unwrap();
        let blocked =
            tokio::time::timeout(Duration::from_millis(400), queue.acquire("c", &running));
        assert!(blocked.await.is_err());
        // Stopping a waiting job must not block the ones behind it.
        assert!(queue.acquire("b", &stopped).await.is_none());
        queue.enqueue("d");
        assert!(queue.prioritize("d") && !queue.prioritize("a"));
        drop(first);
        // A prioritized job starts before one that was waiting longer.
        assert!(queue.acquire("d", &running).await.is_some());
        assert!(queue.acquire("c", &running).await.is_some());
        assert_eq!(queue.0.lock().unwrap().running, 0);
    }
}
