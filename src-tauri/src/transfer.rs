//! Multi-connection HTTP transfer engine shared by file and direct-video downloads.
//!
//! The file is divided into byte ranges, each saved as its own part file in a temporary
//! folder. An idle connection takes half of the largest remaining range, so slow
//! connections do not hold up the end of a download. Finished parts are joined at the
//! destination.
use crate::{
    artifacts::{deliver, part_path, publish},
    persistence::write_json,
    workspace::ensure_space,
};
use bytes::Bytes;
use futures_util::StreamExt;
use reqwest::{
    header::{self, HeaderMap, HeaderName},
    Response, StatusCode,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::{Read, Seek},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncSeekExt, AsyncWriteExt},
    sync::{watch, Semaphore},
    task::JoinSet,
};

const MIN_SPLIT: u64 = 1024 * 1024;
/// Joining checks for a stop request after this many bytes.
const JOIN_CHUNK: u64 = 64 * 1024 * 1024;
const FLUSH_BYTES: usize = 256 * 1024;
const TICK: Duration = Duration::from_millis(250);
const SAVE_INTERVAL: Duration = Duration::from_secs(5);
/// The first save comes early, so a crash soon after the start loses little.
const FIRST_SAVE: Duration = Duration::from_secs(1);
const TRANSIENT_ATTEMPTS: u32 = 5;
const REFUSED_ATTEMPTS: u32 = 2;

// ---------------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------------

/// Global speed limit shared by every connection. Zero means unlimited.
#[derive(Default)]
pub(crate) struct RateLimiter {
    bytes_per_second: AtomicU64,
    next_slot: Mutex<Option<Instant>>,
}

impl RateLimiter {
    pub(crate) fn set(&self, bytes_per_second: u64) {
        self.bytes_per_second
            .store(bytes_per_second, Ordering::Relaxed);
    }

    async fn take(&self, bytes: usize) {
        let limit = self.bytes_per_second.load(Ordering::Relaxed);
        if limit == 0 {
            return;
        }
        let wait = {
            let mut next = self.next_slot.lock().unwrap();
            let now = Instant::now();
            let start = next.map_or(now, |slot| slot.max(now));
            *next = Some(start + Duration::from_secs_f64(bytes as f64 / limit as f64));
            start - now
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

pub(crate) fn is_stopping(stop: &AtomicBool) -> bool {
    stop.load(Ordering::Relaxed)
}

pub(crate) async fn stopped(stop: &AtomicBool) {
    while !is_stopping(stop) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub(crate) struct Transfer<'a> {
    pub(crate) client: &'a reqwest::Client,
    pub(crate) url: &'a str,
    pub(crate) headers: Vec<(&'static str, String)>,
    pub(crate) output: PathBuf,
    /// Existing folder for the parts and resume state of this download.
    pub(crate) parts: PathBuf,
    pub(crate) replace: bool,
    /// Reject web pages and stream manifests instead of saving them as media.
    pub(crate) expect_media: bool,
    pub(crate) connections: usize,
    /// Shared with other transfers of the same download, so together they keep the limit.
    pub(crate) slots: Option<Arc<Semaphore>>,
    /// Some servers slow down requests for more than this at once.
    pub(crate) request_size: Option<u64>,
    pub(crate) limiter: Arc<RateLimiter>,
    pub(crate) stop: &'a AtomicBool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Progress {
    pub(crate) downloaded: u64,
    pub(crate) total: Option<u64>,
    pub(crate) speed: u64,
    pub(crate) eta: Option<u64>,
    pub(crate) parts: Vec<Part>,
    pub(crate) joining: bool,
}

/// State of one part, for showing how the file fills up.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(crate) struct Part {
    /// Matches the number in the file name.
    number: usize,
    start: u64,
    written: u64,
    end: u64,
    active: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Completed(PathBuf),
    Stopped,
}

#[derive(Debug, PartialEq)]
pub(crate) enum TransferError {
    /// The URL is an HLS/DASH manifest, so another tool has to handle it.
    Manifest,
    Failed(String),
}

impl From<String> for TransferError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

// ---------------------------------------------------------------------------
// Segments and resume state
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Segment {
    start: u64,
    /// Absolute position up to which bytes are written to disk.
    written: u64,
    end: u64,
    /// Position including a write in progress; a split never goes below this.
    #[serde(skip)]
    reserved: u64,
    #[serde(skip)]
    owned: bool,
}

impl Segment {
    fn new(start: u64, end: u64) -> Self {
        Self {
            start,
            written: start,
            end,
            reserved: start,
            owned: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Validator {
    name: String,
    value: String,
}

impl Validator {
    fn header(name: &str) -> Option<HeaderName> {
        match name {
            "etag" => Some(header::ETAG),
            "last-modified" => Some(header::LAST_MODIFIED),
            _ => None,
        }
    }

    fn from_headers(headers: &HeaderMap) -> Option<Self> {
        ["etag", "last-modified"].into_iter().find_map(|name| {
            let value = headers.get(Self::header(name)?)?.to_str().ok()?;
            (!value.starts_with("W/")).then(|| Self {
                name: name.into(),
                value: value.into(),
            })
        })
    }

    /// A partial response may omit the validator, but must not contradict it.
    fn contradicts(&self, headers: &HeaderMap) -> bool {
        Self::header(&self.name)
            .and_then(|name| headers.get(name))
            .is_some_and(|value| value.as_bytes() != self.value.as_bytes())
    }
}

/// Contains no URL, because signed URLs are secrets.
#[derive(Serialize, Deserialize)]
struct ResumeState {
    total: u64,
    validator: Validator,
    segments: Vec<Segment>,
}

impl ResumeState {
    async fn load(parts: &Path) -> Option<Self> {
        let bytes = tokio::fs::read(parts.join(STATE_FILE)).await.ok()?;
        let mut state: Self = serde_json::from_slice(&bytes).ok()?;
        let mut position = 0;
        for index in file_order(&state.segments) {
            let segment = &mut state.segments[index];
            let valid = segment.start == position
                && segment.start <= segment.written
                && segment.written <= segment.end;
            if !valid {
                return None;
            }
            let saved = segment.written - segment.start;
            if saved > 0 {
                let file = tokio::fs::metadata(parts.join(part_name(index)))
                    .await
                    .ok()?;
                if file.len() < saved {
                    return None;
                }
            }
            segment.reserved = segment.written;
            position = segment.end;
        }
        (state.total > 0 && position == state.total).then_some(state)
    }
}

const STATE_FILE: &str = "state.json";
const PART_PREFIX: &str = "part-";

/// Segments keep their index for life, so names and numbers never change.
fn part_name(index: usize) -> String {
    format!("{PART_PREFIX}{:03}", index + 1)
}

/// Indexes sorted by position in the file.
fn file_order(segments: &[Segment]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..segments.len()).collect();
    // An empty segment comes before the one that starts at the same position.
    order.sort_by_key(|index| (segments[*index].start, segments[*index].end));
    order
}

fn describe_parts(segments: &[Segment]) -> Vec<Part> {
    segments
        .iter()
        .enumerate()
        .map(|(index, segment)| Part {
            number: index + 1,
            start: segment.start,
            written: segment.written,
            end: segment.end,
            active: segment.owned && segment.written < segment.end,
        })
        .collect()
}

/// Parts of a download that is not running, read from its folder.
pub(crate) async fn saved_parts(folder: &Path) -> Vec<Part> {
    let state = ResumeState::load(folder).await;
    state.map_or_else(Vec::new, |state| describe_parts(&state.segments))
}

fn parse_content_range(headers: &HeaderMap) -> Option<(u64, u64, u64)> {
    let value = headers.get(header::CONTENT_RANGE)?.to_str().ok()?;
    let (range, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let (start, end, total) = (
        start.parse::<u64>().ok()?,
        end.parse::<u64>().ok()?,
        total.parse::<u64>().ok()?,
    );
    (start <= end && end < total).then_some((start, end, total))
}

// ---------------------------------------------------------------------------
// Worker
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum Fault {
    /// Discard everything and begin again, optionally without byte ranges.
    Restart {
        ranges: bool,
    },
    Fatal(String),
    Retry {
        message: String,
        attempts: u32,
    },
}

fn network_fault(error: reqwest::Error) -> Fault {
    Fault::Retry {
        message: describe(error),
        attempts: TRANSIENT_ATTEMPTS,
    }
}

/// Error text including its cause, without the (possibly signed) URL.
fn describe(error: reqwest::Error) -> String {
    use std::error::Error;
    let error = error.without_url();
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    text
}

fn status_fault(status: StatusCode) -> Fault {
    let transient = status.is_server_error()
        || matches!(
            status,
            StatusCode::TOO_MANY_REQUESTS | StatusCode::REQUEST_TIMEOUT
        );
    Fault::Retry {
        message: format!("Server responded with {status}"),
        attempts: if transient {
            TRANSIENT_ATTEMPTS
        } else {
            REFUSED_ATTEMPTS
        },
    }
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(500 * (1 << attempt.min(4)))
}

/// First response, reused as the body of the first segment to save a round trip.
struct Opening {
    response: Response,
    prefix: Option<Bytes>,
}

struct Shared {
    client: reqwest::Client,
    url: String,
    headers: Vec<(&'static str, String)>,
    limiter: Arc<RateLimiter>,
    parts: PathBuf,
    total: Option<u64>,
    /// The server sends byte ranges, so the file can be split.
    ranges: bool,
    /// Proves that the file is still the same, which continuing it later needs.
    validator: Option<Validator>,
    slots: Option<Arc<Semaphore>>,
    request_size: Option<u64>,
    segments: Mutex<Vec<Segment>>,
}

fn build_request(
    client: &reqwest::Client,
    url: &str,
    headers: &[(&'static str, String)],
) -> reqwest::RequestBuilder {
    let request = client.get(url).header(header::ACCEPT_ENCODING, "identity");
    headers.iter().fold(request, |request, (name, value)| {
        request.header(*name, value)
    })
}

async fn halted(halt: &mut watch::Receiver<bool>) {
    // An error means the supervisor is gone, which also means stop.
    let _ = halt.wait_for(|halt| *halt).await;
}

impl Shared {
    fn downloaded(&self) -> u64 {
        let segments = self.segments.lock().unwrap();
        segments.iter().map(|s| s.written - s.start).sum()
    }

    /// Empty when the total size is unknown.
    fn describe(&self) -> Vec<Part> {
        if self.total.is_none() {
            return Vec::new();
        }
        describe_parts(&self.segments.lock().unwrap())
    }

    fn is_complete(&self) -> bool {
        let segments = self.segments.lock().unwrap();
        segments.iter().all(|s| s.written >= s.end)
    }

    /// Next unowned range, or half of the largest range still in progress.
    fn claim(&self) -> Option<usize> {
        let mut segments = self.segments.lock().unwrap();
        if let Some(index) = segments.iter().position(|s| !s.owned && s.written < s.end) {
            segments[index].owned = true;
            return Some(index);
        }
        if !self.ranges {
            return None;
        }
        let index = (0..segments.len()).max_by_key(|i| segments[*i].end - segments[*i].reserved)?;
        let segment = &mut segments[index];
        let remaining = segment.end - segment.reserved;
        if remaining < 2 * MIN_SPLIT {
            return None;
        }
        let middle = segment.reserved + remaining / 2;
        let tail = Segment::new(middle, segment.end);
        segment.end = middle;
        segments.push(tail);
        Some(segments.len() - 1)
    }

    async fn open(&self, index: usize) -> Result<Response, Fault> {
        if !self.ranges {
            return Err(Fault::Fatal("Connection lost during download".into()));
        }
        let (from, to) = {
            let segments = self.segments.lock().unwrap();
            (segments[index].written, segments[index].end - 1)
        };
        let to = match self.request_size {
            Some(size) => to.min(from + size - 1),
            None => to,
        };
        let mut request = build_request(&self.client, &self.url, &self.headers)
            .header(header::RANGE, format!("bytes={from}-{to}"));
        if let Some(validator) = &self.validator {
            request = request.header(header::IF_RANGE, &validator.value);
        }
        let response = request.send().await.map_err(network_fault)?;
        let changed = self
            .validator
            .as_ref()
            .is_some_and(|validator| validator.contradicts(response.headers()));
        match response.status() {
            StatusCode::PARTIAL_CONTENT if !changed => {
                match parse_content_range(response.headers()) {
                    Some((start, _, total)) if start == from && Some(total) == self.total => {
                        Ok(response)
                    }
                    _ => Err(Fault::Restart { ranges: false }),
                }
            }
            StatusCode::PARTIAL_CONTENT
            | StatusCode::PRECONDITION_FAILED
            | StatusCode::RANGE_NOT_SATISFIABLE => Err(Fault::Restart { ranges: true }),
            // A full response means the file changed or ranges are not honoured.
            StatusCode::OK => Err(Fault::Restart { ranges: changed }),
            status => Err(status_fault(status)),
        }
    }

    async fn stream(
        &self,
        index: usize,
        opening: Opening,
        file: &mut PartFile,
        halt: &mut watch::Receiver<bool>,
    ) -> Result<(), Fault> {
        let mut buffer = Vec::with_capacity(FLUSH_BYTES * 2);
        buffer.extend_from_slice(opening.prefix.as_deref().unwrap_or_default());
        let mut body = opening.response.bytes_stream();
        let mut flushed_at = Instant::now();
        loop {
            let chunk = tokio::select! {
                biased;
                _ = halted(halt) => None,
                chunk = body.next() => chunk,
            };
            match chunk {
                Some(Ok(chunk)) => {
                    buffer.extend_from_slice(&chunk);
                    tokio::select! {
                        _ = self.limiter.take(chunk.len()) => {}
                        _ = halted(halt) => {}
                    }
                    if buffer.len() >= FLUSH_BYTES || flushed_at.elapsed() >= TICK {
                        if self.flush(index, &mut buffer, file).await? {
                            return Ok(());
                        }
                        flushed_at = Instant::now();
                    }
                }
                Some(Err(error)) => {
                    self.flush(index, &mut buffer, file).await?;
                    return Err(network_fault(error));
                }
                None => {
                    self.flush(index, &mut buffer, file).await?;
                    return Ok(());
                }
            }
        }
    }

    /// Write buffered bytes that still belong to this segment; true when it is full.
    async fn flush(
        &self,
        index: usize,
        buffer: &mut Vec<u8>,
        file: &mut PartFile,
    ) -> Result<bool, Fault> {
        let (offset, length) = {
            let mut segments = self.segments.lock().unwrap();
            let segment = &mut segments[index];
            let length = (segment.end - segment.written).min(buffer.len() as u64);
            segment.reserved = segment.written + length;
            (segment.written - segment.start, length)
        };
        file.write_at(offset, &buffer[..length as usize])
            .await
            .map_err(|error| {
                Fault::Fatal(format!(
                    "Could not write to {}: {error}",
                    self.parts.display()
                ))
            })?;
        buffer.clear();
        let mut segments = self.segments.lock().unwrap();
        segments[index].written += length;
        Ok(segments[index].written >= segments[index].end)
    }

    async fn fetch(
        &self,
        index: usize,
        mut opening: Option<Opening>,
        file: &mut PartFile,
        halt: &mut watch::Receiver<bool>,
    ) -> Result<(), Fault> {
        let written = || self.segments.lock().unwrap()[index].written;
        let mut failures = 0;
        loop {
            let before = written();
            let result = async {
                let opening = match opening.take() {
                    Some(opening) => opening,
                    None => tokio::select! {
                        biased;
                        _ = halted(halt) => return Ok(()),
                        response = self.open(index) => Opening { response: response?, prefix: None },
                    },
                };
                self.stream(index, opening, file, halt).await
            }
            .await;
            if *halt.borrow() {
                return Ok(());
            }
            let fault = match result {
                Ok(()) => {
                    let mut segments = self.segments.lock().unwrap();
                    let segment = &mut segments[index];
                    if self.total.is_none() {
                        segment.end = segment.written;
                    }
                    if segment.written >= segment.end {
                        return Ok(());
                    }
                    // The whole request arrived; the rest of the range needs another one.
                    if self
                        .request_size
                        .is_some_and(|size| segment.written >= before + size)
                    {
                        failures = 0;
                        continue;
                    }
                    Fault::Retry {
                        message: "The server closed the connection early".into(),
                        attempts: TRANSIENT_ATTEMPTS,
                    }
                }
                Err(fault) => fault,
            };
            let Fault::Retry { message, attempts } = fault else {
                return Err(fault);
            };
            failures = if written() > before { 1 } else { failures + 1 };
            if failures >= attempts || !self.ranges {
                return Err(Fault::Retry { message, attempts });
            }
            tokio::select! {
                _ = tokio::time::sleep(backoff(failures - 1)) => {}
                _ = halted(halt) => return Ok(()),
            }
        }
    }
}

/// One open part file, written by one worker at a time.
struct PartFile {
    file: tokio::fs::File,
    cursor: u64,
}

impl PartFile {
    async fn open(path: &Path) -> std::io::Result<Self> {
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .await?;
        Ok(Self { file, cursor: 0 })
    }

    async fn write_at(&mut self, offset: u64, bytes: &[u8]) -> std::io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if self.cursor != offset {
            self.file.seek(std::io::SeekFrom::Start(offset)).await?;
        }
        self.file.write_all(bytes).await?;
        self.file.flush().await?;
        self.cursor = offset + bytes.len() as u64;
        Ok(())
    }
}

async fn work(
    shared: Arc<Shared>,
    mut opening: Option<Opening>,
    mut halt: watch::Receiver<bool>,
) -> Result<(), Fault> {
    loop {
        let _slot = match &shared.slots {
            None => None,
            Some(slots) => tokio::select! {
                biased;
                _ = halted(&mut halt) => return Ok(()),
                slot = slots.acquire() => slot.ok(),
            },
        };
        // The opening response always belongs to the first segment, which starts owned.
        let next = if opening.is_some() {
            Some(0)
        } else {
            shared.claim()
        };
        let Some(index) = next else { return Ok(()) };
        let path = shared.parts.join(part_name(index));
        let result = match PartFile::open(&path).await {
            Ok(mut file) => {
                shared
                    .fetch(index, opening.take(), &mut file, &mut halt)
                    .await
            }
            Err(error) => Err(Fault::Fatal(format!(
                "Could not write to {}: {error}",
                shared.parts.display()
            ))),
        };
        if result.is_err() || *halt.borrow() {
            // Hand the rest of this range to the remaining connections.
            let mut segments = shared.segments.lock().unwrap();
            segments[index].reserved = segments[index].written;
            segments[index].owned = false;
            return result;
        }
    }
}

// ---------------------------------------------------------------------------
// Supervisor
// ---------------------------------------------------------------------------

struct SpeedMeter {
    bytes: u64,
    at: Instant,
    speed: Option<f64>,
}

impl SpeedMeter {
    fn sample(&mut self, downloaded: u64, total: Option<u64>) -> Progress {
        let elapsed = self.at.elapsed().as_secs_f64();
        if elapsed >= 0.1 {
            let current = downloaded.saturating_sub(self.bytes) as f64 / elapsed;
            // Smooth over roughly the last two seconds.
            self.speed = Some(
                self.speed
                    .map_or(current, |old| old * 0.85 + current * 0.15),
            );
            self.bytes = downloaded;
            self.at = Instant::now();
        }
        let speed = self.speed.unwrap_or(0.0) as u64;
        Progress {
            downloaded,
            total,
            speed,
            eta: total
                .filter(|_| speed > 0)
                .map(|total| total.saturating_sub(downloaded) / speed),
            ..Default::default()
        }
    }
}

enum Attempt {
    Done(Outcome),
    Restart { ranges: bool },
}

impl Transfer<'_> {
    pub(crate) async fn run(
        &self,
        mut on_progress: impl FnMut(Progress),
    ) -> Result<Outcome, TransferError> {
        let mut ranges = true;
        for _ in 0..3 {
            match self.attempt(ranges, &mut on_progress).await? {
                Attempt::Done(outcome) => return Ok(outcome),
                Attempt::Restart { ranges: allowed } => {
                    ranges &= allowed;
                    self.discard().await;
                }
            }
        }
        Err("The file keeps changing on the server".to_string().into())
    }

    /// Delete the files of this engine; other tools may keep theirs in the same folder.
    async fn discard(&self) {
        let _ = tokio::fs::remove_file(self.parts.join(STATE_FILE)).await;
        let Ok(mut entries) = tokio::fs::read_dir(&self.parts).await else {
            return;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.file_name().to_string_lossy().starts_with(PART_PREFIX) {
                let _ = tokio::fs::remove_file(entry.path()).await;
            }
        }
    }

    fn ensure_space(&self, remaining: u64, total: u64) -> Result<(), String> {
        let destination = self.output.parent().unwrap_or(&self.output);
        ensure_space(&self.parts, remaining, destination, total)
    }

    /// Join the parts beside the final file, then give it its name. The parts stay until
    /// that worked, so nothing is lost. Returns `None` when the user stopped the job.
    async fn join(
        &self,
        shared: &Shared,
        mut on_progress: impl FnMut(),
    ) -> Result<Option<PathBuf>, String> {
        let segments = shared.segments.lock().unwrap().clone();
        let order = file_order(&segments);
        if let [only] = order[..] {
            let source = self.parts.join(part_name(only));
            return deliver(&source, &self.output, self.replace).await.map(Some);
        }
        let part = part_path(&self.output);
        let result = async {
            let mut target = std::fs::File::create(&part)?;
            for index in order {
                let length = segments[index].end - segments[index].start;
                if length == 0 {
                    continue;
                }
                let mut source = std::fs::File::open(self.parts.join(part_name(index)))?;
                while source.stream_position()? < length {
                    if self.stop.load(Ordering::Relaxed) {
                        return Ok(false);
                    }
                    on_progress();
                    // `io::copy` lets the kernel copy without passing through this process.
                    (source, target) = tokio::task::spawn_blocking(move || {
                        let left = length - source.stream_position()?;
                        let mut chunk = source.take(left.min(JOIN_CHUNK));
                        if std::io::copy(&mut chunk, &mut target)? == 0 {
                            return Err(std::io::ErrorKind::UnexpectedEof.into());
                        }
                        Ok::<_, std::io::Error>((chunk.into_inner(), target))
                    })
                    .await??;
                }
            }
            let target = tokio::fs::File::from_std(target);
            target.sync_all().await?;
            Ok::<_, std::io::Error>(Some(target.metadata().await?.len()) == shared.total)
        }
        .await;
        let error = match result {
            Ok(true) => return publish(&part, &self.output, self.replace).await.map(Some),
            Ok(false) if self.stop.load(Ordering::Relaxed) => None,
            Ok(false) => Some("The joined file has the wrong size".to_string()),
            Err(error) => Some(format!(
                "Could not write to {}: {error}",
                self.output.display()
            )),
        };
        let _ = tokio::fs::remove_file(&part).await;
        error.map_or(Ok(None), Err)
    }

    /// Ask for the whole file as a byte range, which also reveals range support.
    async fn first_response(&self, mut ranges: bool) -> Result<Response, TransferError> {
        let mut failures = 0;
        loop {
            let mut request = build_request(self.client, self.url, &self.headers);
            if ranges {
                let last = self.request_size.map(|size| (size - 1).to_string());
                request = request.header(
                    header::RANGE,
                    format!("bytes=0-{}", last.unwrap_or_default()),
                );
            }
            let fault = match request.send().await {
                Ok(response) if response.status().is_success() => return Ok(response),
                Ok(response) => {
                    let status = response.status();
                    // Empty files and some simple servers reject any range request.
                    if ranges
                        && matches!(
                            status,
                            StatusCode::RANGE_NOT_SATISFIABLE
                                | StatusCode::BAD_REQUEST
                                | StatusCode::NOT_IMPLEMENTED
                        )
                    {
                        ranges = false;
                        continue;
                    }
                    status_fault(status)
                }
                Err(error) => network_fault(error),
            };
            let Fault::Retry { message, attempts } = fault else {
                unreachable!("request faults are always retryable");
            };
            failures += 1;
            if failures >= attempts.min(3) {
                return Err(message.into());
            }
            tokio::time::sleep(backoff(failures - 1)).await;
        }
    }

    async fn check_content(&self, response: &mut Response) -> Result<Option<Bytes>, TransferError> {
        let text = |name| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("")
                .to_ascii_lowercase()
        };
        let content_type = text(header::CONTENT_TYPE);
        let is_page = content_type.starts_with("text/html");
        let wants_page = self
            .output
            .extension()
            .and_then(|ext| ext.to_str())
            .is_none_or(|ext| {
                matches!(ext.to_ascii_lowercase().as_str(), "html" | "htm" | "xhtml")
            });
        if is_page
            && (self.expect_media
                || (!wants_page && !text(header::CONTENT_DISPOSITION).contains("attachment")))
        {
            return Err(
                "The server returned a web page instead of the file. The link may have expired or need you to sign in."
                    .to_string()
                    .into(),
            );
        }
        if !self.expect_media {
            return Ok(None);
        }
        if content_type.contains("mpegurl") || content_type.contains("dash+xml") {
            return Err(TransferError::Manifest);
        }
        let first = response.chunk().await.map_err(describe)?;
        let head = first.as_deref().unwrap_or_default();
        let head = &head[..head.len().min(1024)];
        if head.starts_with(b"#EXTM3U") || head.windows(4).any(|bytes| bytes == b"<MPD") {
            return Err(TransferError::Manifest);
        }
        Ok(first)
    }

    async fn prepare(
        &self,
        ranges: bool,
    ) -> Result<Result<(Shared, Option<Opening>), Attempt>, TransferError> {
        let shared = |total, ranges, validator, segments| Shared {
            client: self.client.clone(),
            url: self.url.into(),
            headers: self.headers.clone(),
            limiter: self.limiter.clone(),
            parts: self.parts.clone(),
            total,
            ranges,
            validator,
            slots: self.slots.clone(),
            request_size: self.request_size,
            segments: Mutex::new(segments),
        };
        if ranges {
            if let Some(state) = ResumeState::load(&self.parts).await {
                let missing = state.segments.iter().map(|s| s.end - s.written).sum();
                self.ensure_space(missing, state.total)?;
                return Ok(Ok((
                    shared(
                        Some(state.total),
                        true,
                        Some(state.validator),
                        state.segments,
                    ),
                    None,
                )));
            }
        }

        let mut response = self.first_response(ranges).await?;
        let headers = response.headers();
        let validator = Validator::from_headers(headers);
        let (total, supports_ranges) = if response.status() == StatusCode::PARTIAL_CONTENT {
            match parse_content_range(headers) {
                Some((0, end, total)) if end + 1 == total || self.request_size == Some(end + 1) => {
                    (Some(total), true)
                }
                _ => return Ok(Err(Attempt::Restart { ranges: false })),
            }
        } else {
            let advertised = headers
                .get(header::ACCEPT_RANGES)
                .is_some_and(|value| value.as_bytes() == b"bytes");
            // Without a validator, only an answer with a range proves that they work.
            (response.content_length(), advertised && validator.is_some())
        };
        let ranges = ranges && supports_ranges && total.is_some_and(|total| total > 0);
        let validator = validator.filter(|_| ranges);
        let prefix = self.check_content(&mut response).await?;

        self.discard().await;
        self.ensure_space(total.unwrap_or(0), total.unwrap_or(0))?;
        let segments = vec![Segment::new(0, total.unwrap_or(u64::MAX))];
        Ok(Ok((
            shared(total, ranges, validator, segments),
            Some(Opening { response, prefix }),
        )))
    }

    /// `synced` remembers what earlier calls already forced to disk.
    async fn save_state(
        &self,
        shared: &Shared,
        synced: &mut HashMap<usize, u64>,
    ) -> Result<(), String> {
        let (Some(total), Some(validator)) = (shared.total, shared.validator.clone()) else {
            return Ok(());
        };
        // Read positions before syncing, so recorded bytes are certainly on disk.
        let segments = shared.segments.lock().unwrap().clone();
        for (index, segment) in segments.iter().enumerate() {
            let is_new = synced.get(&index) != Some(&segment.written);
            if segment.written > segment.start && is_new {
                let sync = async {
                    let path = self.parts.join(part_name(index));
                    let file = tokio::fs::OpenOptions::new().write(true).open(path).await?;
                    file.sync_data().await
                };
                sync.await.map_err(|error| error.to_string())?;
                synced.insert(index, segment.written);
            }
        }
        let state = ResumeState {
            total,
            validator,
            segments,
        };
        write_json(&self.parts.join(STATE_FILE), &state).await
    }

    async fn attempt(
        &self,
        ranges: bool,
        on_progress: &mut impl FnMut(Progress),
    ) -> Result<Attempt, TransferError> {
        let prepared = tokio::select! {
            biased;
            _ = stopped(self.stop) => return Ok(Attempt::Done(Outcome::Stopped)),
            prepared = self.prepare(ranges) => prepared?,
        };
        let (shared, mut opening) = match prepared {
            Ok(prepared) => prepared,
            Err(restart) => return Ok(restart),
        };
        let shared = Arc::new(shared);
        let mut synced = HashMap::new();

        let already = shared.downloaded();
        let workers = match shared.total {
            Some(total) if shared.ranges => {
                let useful = (total - already).div_ceil(MIN_SPLIT).max(1);
                self.connections.clamp(1, 16).min(useful as usize)
            }
            _ => 1,
        };
        let (halt, halt_receiver) = watch::channel(false);
        let mut tasks = JoinSet::new();
        for _ in 0..workers {
            tasks.spawn(work(shared.clone(), opening.take(), halt_receiver.clone()));
        }

        let mut meter = SpeedMeter {
            bytes: already,
            at: Instant::now(),
            speed: None,
        };
        let mut ticker = tokio::time::interval(TICK);
        let mut save_at = Instant::now() + FIRST_SAVE;
        let mut last_error = None;
        let mut restart = None;
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if self.stop.load(Ordering::Relaxed) {
                        halt.send_replace(true);
                        continue;
                    }
                    on_progress(Progress {
                        parts: shared.describe(),
                        ..meter.sample(shared.downloaded(), shared.total)
                    });
                    if Instant::now() >= save_at {
                        // Failing to save only costs the ability to resume later.
                        let _ = self.save_state(&shared, &mut synced).await;
                        save_at = Instant::now() + SAVE_INTERVAL;
                    }
                }
                finished = tasks.join_next() => match finished {
                    None => break,
                    Some(Ok(Ok(()))) => {}
                    // One refused connection is fine while others can finish its range.
                    Some(Ok(Err(Fault::Retry { message, .. }))) => last_error = Some(message),
                    Some(Ok(Err(Fault::Restart { ranges }))) => {
                        restart = Some(ranges);
                        halt.send_replace(true);
                    }
                    Some(Ok(Err(Fault::Fatal(message)))) => {
                        last_error = Some(message);
                        halt.send_replace(true);
                    }
                    Some(Err(error)) => {
                        last_error = Some(format!("Download worker failed: {error}"));
                        halt.send_replace(true);
                    }
                },
            }
        }

        if shared.is_complete() {
            let downloaded = shared.downloaded();
            // Joining can take a while, so make sure it can be continued after a crash.
            let _ = self.save_state(&shared, &mut synced).await;
            let joining = || {
                on_progress(Progress {
                    downloaded,
                    total: Some(downloaded),
                    parts: shared.describe(),
                    joining: true,
                    ..Default::default()
                })
            };
            let Some(output) = self.join(&shared, joining).await? else {
                return Ok(Attempt::Done(Outcome::Stopped));
            };
            self.discard().await;
            on_progress(Progress {
                downloaded,
                total: Some(downloaded),
                ..Default::default()
            });
            return Ok(Attempt::Done(Outcome::Completed(output)));
        }
        let was_stopped = self.stop.load(Ordering::Relaxed);
        if let (Some(ranges), false) = (restart, was_stopped) {
            return Ok(Attempt::Restart { ranges });
        }
        if shared.validator.is_some() && restart.is_none() {
            self.save_state(&shared, &mut synced).await?;
        } else {
            // Without a validator the partial bytes can never be continued safely.
            self.discard().await;
        }
        if was_stopped {
            return Ok(Attempt::Done(Outcome::Stopped));
        }
        Err(last_error
            .unwrap_or_else(|| "The download ended before the file was complete".into())
            .into())
    }
}

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;
