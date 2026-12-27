//! Runs yt-dlp and FFmpeg while watching their output and the stop flag.
use crate::net::redact_urls;
use std::{
    collections::VecDeque,
    process::Stdio,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

/// A program without a console window, which Windows would open for each of them.
pub(crate) fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

#[derive(Debug)]
pub(crate) enum Exit {
    Success { diagnostics: String },
    Stopped,
}

/// `on_line` receives every output line. Failures return the last redacted diagnostics.
pub(crate) async fn supervise(
    command: Command,
    name: &str,
    stop: &AtomicBool,
    on_line: impl FnMut(&str),
) -> Result<Exit, String> {
    supervise_with_input(command, name, None, stop, on_line).await
}

/// Same as `supervise`, for a program that reads `input` instead of a file on disk.
pub(crate) async fn supervise_with_input(
    mut command: Command,
    name: &str,
    input: Option<Vec<u8>>,
    stop: &AtomicBool,
    mut on_line: impl FnMut(&str),
) -> Result<Exit, String> {
    let mut child = command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("Could not start {name}: {error}"))?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        // On its own, because the program may write before it has read everything.
        tokio::spawn(async move { stdin.write_all(&input).await });
    }
    let mut stdout = BufReader::new(child.stdout.take().ok_or("Missing process output")?);
    let mut stderr = BufReader::new(child.stderr.take().ok_or("Missing process output")?);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let (mut out_open, mut err_open) = (true, true);
    let mut tail: VecDeque<String> = VecDeque::new();
    let mut ticker = tokio::time::interval(Duration::from_millis(200));

    while out_open || err_open {
        // Read bytes rather than text: titles and paths are not always valid UTF-8.
        // `read_until` keeps partial data in its buffer when another branch wins.
        tokio::select! {
            read = stdout.read_until(b'\n', &mut out), if out_open => {
                out_open = read.map_err(|error| error.to_string())? > 0;
                on_line(String::from_utf8_lossy(&out).trim());
                out.clear();
            }
            read = stderr.read_until(b'\n', &mut err), if err_open => {
                err_open = read.map_err(|error| error.to_string())? > 0;
                let line = String::from_utf8_lossy(&err).trim().to_string();
                err.clear();
                on_line(&line);
                if !line.is_empty() {
                    if tail.len() == 6 {
                        tail.pop_front();
                    }
                    tail.push_back(redact_urls(&line));
                }
            }
            _ = ticker.tick() => {
                if stop.load(Ordering::Relaxed) {
                    let _ = child.kill().await;
                    return Ok(Exit::Stopped);
                }
            }
        }
    }
    let status = child.wait().await.map_err(|error| error.to_string())?;
    let diagnostics = Vec::from(tail).join(" ");
    if status.success() {
        Ok(Exit::Success { diagnostics })
    } else if diagnostics.is_empty() {
        Err(format!("{name} exited with {status}"))
    } else {
        Err(diagnostics)
    }
}
