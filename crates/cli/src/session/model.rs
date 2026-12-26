//! Explicit local adapter. The journal never supplies executable names or arguments.
use super::Result;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const MAX_REPLY: usize = 1024;
const TIMEOUT: Duration = Duration::from_secs(60);

fn parse(bytes: &[u8], limit: usize) -> Result<Vec<String>> {
    let text = std::str::from_utf8(bytes).map_err(|_| "model.invalid_reply")?;
    let mut replies = Vec::new();
    // Rust lines() accepts LF and CRLF, including an optional final newline.
    // Never skip an empty or malformed entry within a batch.
    for line in text.lines() {
        if line.len() > MAX_REPLY {
            return Err("model.reply_too_long".into());
        }
        if line.is_empty() || line.contains('\r') || replies.len() == limit {
            return Err("model.invalid_reply".into());
        }
        replies.push(line.to_owned());
    }
    if replies.is_empty() {
        return Err("model.invalid_reply".into());
    }
    Ok(replies)
}

pub(super) fn invoke(command: &[String], request: String) -> Result<String> {
    Ok(invoke_batch(command, request, 1)?.remove(0))
}

pub(super) fn invoke_batch(
    command: &[String],
    mut request: String,
    limit: usize,
) -> Result<Vec<String>> {
    let [program, args @ ..] = command else {
        return Err(super::USAGE.into());
    };
    // v1 historically counts the line ending toward the single reply limit.
    let max_bytes = if limit == 1 {
        MAX_REPLY
    } else {
        (MAX_REPLY + 2) * limit
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let start = Instant::now();
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    request.push('\n');
    // Keep blocking pipe I/O off the thread responsible for the deadline.
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let written = input.write_all(request.as_bytes());
        drop(input);
        let mut bytes = vec![];
        let read = output.take(max_bytes as u64 + 1).read_to_end(&mut bytes);
        let _ = tx.send((written, read, bytes));
    });
    let result = (|| -> Result<Vec<String>> {
        let (written, read, bytes) = rx.recv_timeout(TIMEOUT).map_err(|_| "model.timeout")?;
        read?;
        if bytes.len() > max_bytes {
            return Err("model.reply_too_long".into());
        }
        loop {
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Err(format!("model.failed {status}").into());
                }
                break;
            }
            if start.elapsed() >= TIMEOUT {
                return Err("model.timeout".into());
            }
            thread::sleep(Duration::from_millis(10));
        }
        written?;
        parse(&bytes, limit)
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
