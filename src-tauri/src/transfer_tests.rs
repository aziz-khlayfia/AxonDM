//! Engine tests against a local HTTP server that can misbehave on purpose.
use super::*;
use std::sync::atomic::AtomicUsize;
use tokio::{io::AsyncReadExt, net::TcpListener};

struct Site {
    data: Vec<u8>,
    etag: Option<&'static str>,
    content_type: &'static str,
    ranges: bool,
    /// Answer only the opening `bytes=0-` request with a range.
    only_opening_range: bool,
    /// Refuse requests for more bytes than this.
    max_range: Option<u64>,
    /// Close this many connections after sending 300 KB.
    drops: AtomicUsize,
    /// Refuse connections above this number.
    max_active: usize,
    /// Pause between 64 KB chunks, which simulates a per-connection speed limit.
    chunk_delay: Duration,
    active: AtomicUsize,
    peak: AtomicUsize,
    sent: AtomicU64,
}

impl Default for Site {
    fn default() -> Self {
        Self {
            data: Vec::new(),
            etag: Some("\"v1\""),
            content_type: "application/octet-stream",
            ranges: true,
            only_opening_range: false,
            max_range: None,
            drops: AtomicUsize::new(0),
            max_active: usize::MAX,
            chunk_delay: Duration::ZERO,
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            sent: AtomicU64::new(0),
        }
    }
}

fn sample(size: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    (0..size)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

async fn serve(site: Site) -> (String, Arc<Site>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/file.bin", listener.local_addr().unwrap());
    let site = Arc::new(site);
    let shared = site.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let site = shared.clone();
            tokio::spawn(async move {
                let active = site.active.fetch_add(1, Ordering::SeqCst) + 1;
                site.peak.fetch_max(active, Ordering::SeqCst);
                let _ = respond(&site, stream, active).await;
                site.active.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    (url, site)
}

async fn respond(
    site: &Site,
    mut stream: tokio::net::TcpStream,
    active: usize,
) -> std::io::Result<()> {
    let mut request = Vec::new();
    let mut byte = [0; 1024];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let count = stream.read(&mut byte).await?;
        if count == 0 {
            return Ok(());
        }
        request.extend_from_slice(&byte[..count]);
    }
    if active > site.max_active {
        return stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
    }
    let request = String::from_utf8_lossy(&request).to_ascii_lowercase();
    let field = |name: &str| {
        request
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .map(str::trim)
    };
    let total = site.data.len();
    let range = field("range: bytes=")
        .filter(|_| site.ranges && total > 0)
        .filter(|range| !site.only_opening_range || *range == "0-")
        .filter(|_| field("if-range:").is_none_or(|value| Some(value) == site.etag))
        .map(|range| {
            let (start, end) = range.split_once('-').unwrap();
            let end = end.parse().unwrap_or(total - 1);
            (start.parse::<usize>().unwrap(), end)
        });
    if let (Some(max), Some((start, end))) = (site.max_range, range) {
        assert!(max > (end - start) as u64, "asked for too much");
    }
    let (status, body, extra) = match range {
        Some((start, end)) => (
            "206 Partial Content",
            &site.data[start..=end],
            format!("Content-Range: bytes {start}-{end}/{total}\r\n"),
        ),
        None => ("200 OK", &site.data[..], String::new()),
    };
    let etag = site
        .etag
        .map(|etag| format!("ETag: {etag}\r\n"))
        .unwrap_or_default();
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{extra}{etag}Connection: close\r\n\r\n",
        site.content_type,
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    let drop_now = body.len() > 300_000
        && site
            .drops
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok();
    let body = if drop_now { &body[..300_000] } else { body };
    for chunk in body.chunks(64 * 1024) {
        stream.write_all(chunk).await?;
        site.sent.fetch_add(chunk.len() as u64, Ordering::SeqCst);
        if !site.chunk_delay.is_zero() {
            tokio::time::sleep(site.chunk_delay).await;
        }
    }
    stream.flush().await
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("axondm-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let folder = Self(path);
        std::fs::create_dir_all(folder.parts()).unwrap();
        folder
    }

    fn parts(&self) -> PathBuf {
        self.0.with_extension("parts")
    }

    fn output(&self) -> PathBuf {
        self.0.join("file.bin")
    }

    fn names(&self) -> Vec<String> {
        Self::list(&self.0)
    }

    fn list(path: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_dir_all(self.parts());
    }
}

struct Options {
    connections: usize,
    expect_media: bool,
    replace: bool,
    /// Stop once this many bytes are written.
    stop_at: u64,
    limiter: Arc<RateLimiter>,
    request_size: Option<u64>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            connections: 8,
            expect_media: false,
            replace: false,
            stop_at: u64::MAX,
            limiter: Default::default(),
            request_size: None,
        }
    }
}

async fn get(url: &str, folder: &Folder, options: Options) -> Result<Outcome, TransferError> {
    let stop = AtomicBool::new(false);
    let client = crate::net::build_client().unwrap();
    let transfer = Transfer {
        client: &client,
        url,
        headers: Vec::new(),
        output: folder.output(),
        parts: folder.parts(),
        replace: options.replace,
        expect_media: options.expect_media,
        connections: options.connections,
        slots: None,
        request_size: options.request_size,
        limiter: options.limiter,
        stop: &stop,
    };
    let run = transfer.run(|progress| {
        if progress.downloaded >= options.stop_at {
            stop.store(true, Ordering::Relaxed);
        }
    });
    tokio::time::timeout(Duration::from_secs(40), run)
        .await
        .expect("transfer hung")
}

/// The finished file is correct and no temporary files are left behind.
fn assert_saved(folder: &Folder, expected: &[u8]) {
    assert!(
        std::fs::read(folder.output()).unwrap() == expected,
        "content differs"
    );
    assert_eq!(folder.names(), ["file.bin"]);
    assert!(Folder::list(&folder.parts()).is_empty());
}

const MB: usize = 1024 * 1024;

#[tokio::test(flavor = "multi_thread")]
async fn splits_a_file_over_many_connections() {
    let data = sample(24 * MB, 1);
    let (url, site) = serve(Site {
        data: data.clone(),
        chunk_delay: Duration::from_millis(2),
        ..Default::default()
    })
    .await;
    let folder = Folder::new("split");
    let result = get(&url, &folder, Options::default()).await;
    assert_eq!(result, Ok(Outcome::Completed(folder.output())));
    assert_saved(&folder, &data);
    assert!(site.peak.load(Ordering::SeqCst) >= 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn splits_without_a_validator_but_not_without_ranges() {
    let data = sample(5 * MB, 2);
    for (name, ranges, etag) in [("no-range", false, Some("\"v1\"")), ("no-etag", true, None)] {
        let (url, site) = serve(Site {
            data: data.clone(),
            ranges,
            etag,
            chunk_delay: Duration::from_millis(5),
            ..Default::default()
        })
        .await;
        let folder = Folder::new(name);
        get(&url, &folder, Options::default()).await.unwrap();
        assert_saved(&folder, &data);
        assert_eq!(site.peak.load(Ordering::SeqCst) > 1, ranges, "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_for_no_more_than_the_server_likes() {
    let data = sample(9 * MB + 5, 21);
    let (url, site) = serve(Site {
        data: data.clone(),
        max_range: Some(MB as u64),
        chunk_delay: Duration::from_millis(2),
        ..Default::default()
    })
    .await;
    let folder = Folder::new("request-size");
    let options = Options {
        request_size: Some(MB as u64),
        ..Default::default()
    };
    get(&url, &folder, options).await.unwrap();
    assert_saved(&folder, &data);
    assert!(site.peak.load(Ordering::SeqCst) > 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn restarts_on_one_connection_when_later_ranges_are_ignored() {
    let data = sample(6 * MB, 3);
    let (url, _) = serve(Site {
        data: data.clone(),
        only_opening_range: true,
        ..Default::default()
    })
    .await;
    let folder = Folder::new("liar");
    get(&url, &folder, Options::default()).await.unwrap();
    assert_saved(&folder, &data);
}

#[tokio::test(flavor = "multi_thread")]
async fn recovers_from_dropped_connections() {
    let data = sample(12 * MB, 4);
    let (url, site) = serve(Site {
        data: data.clone(),
        drops: AtomicUsize::new(12),
        ..Default::default()
    })
    .await;
    let folder = Folder::new("drops");
    get(&url, &folder, Options::default()).await.unwrap();
    assert_saved(&folder, &data);
    assert_eq!(site.drops.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn finishes_when_the_server_limits_connections() {
    let data = sample(10 * MB, 5);
    let (url, _) = serve(Site {
        data: data.clone(),
        max_active: 2,
        chunk_delay: Duration::from_millis(5),
        ..Default::default()
    })
    .await;
    let folder = Folder::new("capped");
    get(&url, &folder, Options::default()).await.unwrap();
    assert_saved(&folder, &data);
}

#[tokio::test(flavor = "multi_thread")]
async fn resumes_without_downloading_everything_again() {
    let data = sample(16 * MB, 6);
    let delay = Duration::from_millis(15);
    let (url, site) = serve(Site {
        data: data.clone(),
        chunk_delay: delay,
        ..Default::default()
    })
    .await;
    let folder = Folder::new("resume");
    let options = Options {
        stop_at: 8 * MB as u64,
        ..Default::default()
    };
    assert_eq!(get(&url, &folder, options).await, Ok(Outcome::Stopped));
    assert!(
        folder.names().is_empty(),
        "parts belong in their own folder"
    );
    let parts = saved_parts(&folder.parts()).await;
    assert_eq!(
        parts.iter().map(|part| part.end - part.start).sum::<u64>(),
        16 * MB as u64
    );
    assert!(parts.len() >= 8 && parts.iter().all(|part| !part.active));
    for part in &parts {
        let path = folder.parts().join(format!("part-{:03}", part.number));
        let saved = std::fs::read(path).unwrap_or_default();
        let (start, written) = (part.start as usize, part.written as usize);
        assert!(saved[..written - start] == data[start..written]);
    }
    let state = std::fs::read_to_string(folder.parts().join(STATE_FILE)).unwrap();
    assert!(
        !state.contains("http"),
        "resume state must not contain URLs"
    );

    site.sent.store(0, Ordering::SeqCst);
    get(&url, &folder, Options::default()).await.unwrap();
    assert_saved(&folder, &data);
    assert!(site.sent.load(Ordering::SeqCst) < 11 * MB as u64);
}

#[tokio::test(flavor = "multi_thread")]
async fn starts_over_when_parts_are_missing() {
    let data = sample(8 * MB, 13);
    let (url, _) = serve(Site {
        data: data.clone(),
        chunk_delay: Duration::from_millis(30),
        ..Default::default()
    })
    .await;
    let folder = Folder::new("missing");
    let options = Options {
        stop_at: 4 * MB as u64,
        ..Default::default()
    };
    assert_eq!(get(&url, &folder, options).await, Ok(Outcome::Stopped));
    // For example, a system cleanup of the temporary folder.
    std::fs::remove_file(folder.parts().join("part-002")).unwrap();
    assert!(saved_parts(&folder.parts()).await.is_empty());
    get(&url, &folder, Options::default()).await.unwrap();
    assert_saved(&folder, &data);
}

#[tokio::test(flavor = "multi_thread")]
async fn never_mixes_two_versions_of_a_file() {
    let folder = Folder::new("changed");
    let (url, _) = serve(Site {
        data: sample(8 * MB, 7),
        chunk_delay: Duration::from_millis(60),
        ..Default::default()
    })
    .await;
    let options = Options {
        stop_at: 3 * MB as u64,
        ..Default::default()
    };
    assert_eq!(get(&url, &folder, options).await, Ok(Outcome::Stopped));

    // Same length, different content and version.
    let updated = sample(8 * MB, 8);
    let (url, _) = serve(Site {
        data: updated.clone(),
        etag: Some("\"v2\""),
        ..Default::default()
    })
    .await;
    get(&url, &folder, Options::default()).await.unwrap();
    assert_saved(&folder, &updated);
}

#[tokio::test(flavor = "multi_thread")]
async fn handles_empty_and_tiny_files() {
    for size in [0, 1, 100] {
        let data = sample(size, 9);
        let (url, _) = serve(Site {
            data: data.clone(),
            ..Default::default()
        })
        .await;
        let folder = Folder::new(&format!("tiny-{size}"));
        get(&url, &folder, Options::default()).await.unwrap();
        assert_saved(&folder, &data);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn existing_files_are_replaced_only_on_request() {
    let data = sample(MB, 10);
    let (url, _) = serve(Site {
        data: data.clone(),
        ..Default::default()
    })
    .await;
    let folder = Folder::new("conflict");
    std::fs::write(folder.output(), b"mine").unwrap();
    let numbered = folder.0.join("file (1).bin");
    let result = get(&url, &folder, Options::default()).await;
    assert_eq!(result, Ok(Outcome::Completed(numbered.clone())));
    assert_eq!(std::fs::read(folder.output()).unwrap(), b"mine");
    std::fs::remove_file(numbered).unwrap();

    let options = Options {
        replace: true,
        ..Default::default()
    };
    get(&url, &folder, options).await.unwrap();
    assert_saved(&folder, &data);
}

#[tokio::test(flavor = "multi_thread")]
async fn web_pages_and_manifests_are_not_saved_as_media() {
    for (content_type, body) in [
        ("text/html; charset=utf-8", "<html>Sign in</html>"),
        ("application/octet-stream", "#EXTM3U\n#EXT-X-VERSION:3"),
    ] {
        let (url, _) = serve(Site {
            data: body.into(),
            content_type,
            ..Default::default()
        })
        .await;
        let folder = Folder::new(&format!("media-{}", body.len()));
        let options = Options {
            expect_media: true,
            ..Default::default()
        };
        let result = get(&url, &folder, options).await;
        assert_eq!(
            result == Err(TransferError::Manifest),
            body.starts_with('#')
        );
        assert!(result.is_err() && folder.names().is_empty());
        assert!(Folder::list(&folder.parts()).is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn speed_limit_is_shared_by_all_connections() {
    let (url, _) = serve(Site {
        data: sample(4 * MB, 11),
        ..Default::default()
    })
    .await;
    let folder = Folder::new("limit");
    let options = Options::default();
    options.limiter.set(2 * MB as u64);
    let started = Instant::now();
    get(&url, &folder, options).await.unwrap();
    let seconds = started.elapsed().as_secs_f64();
    assert!((1.5..6.0).contains(&seconds), "took {seconds:.2}s");
}

/// Run with `cargo test --release benchmark -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "benchmark"]
async fn benchmark_connections() {
    for (label, delay, size) in [
        ("server limits each connection", 10, 48 * MB),
        ("unlimited loopback", 0, 512 * MB),
    ] {
        let data = sample(size, 12);
        for connections in [1, 4, 8, 16] {
            let (url, _) = serve(Site {
                data: data.clone(),
                chunk_delay: Duration::from_millis(delay),
                ..Default::default()
            })
            .await;
            let folder = Folder::new(&format!("bench-{delay}-{connections}"));
            let options = Options {
                connections,
                ..Default::default()
            };
            let started = Instant::now();
            get(&url, &folder, options).await.unwrap();
            let seconds = started.elapsed().as_secs_f64();
            let rate = size as f64 / MB as f64 / seconds;
            println!("{label}: {connections} connections, {seconds:.2}s, {rate:.0} MB/s");
            assert_saved(&folder, &data);
        }
    }
}
