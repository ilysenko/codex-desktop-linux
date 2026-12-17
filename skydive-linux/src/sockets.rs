//! The two sockets that reach the helper, as wire protocols only: the
//! control socket of the `codex-skydive-linux` CLI (one line in, one line
//! out), and the settings socket ChatGPT serves (the macOS protocol: a
//! token line, then JSON lines). What the lines mean is the core's.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener as StdListener, UnixStream as StdStream};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader as AsyncBufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot};

use crate::config;

/// How long a caller waits for the helper's answer. Opening may wait for
/// the desktop's portals to come up.
const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// Being the helper of this desktop: the lock on the runtime directory and
/// the control socket in it. Held for the life of the process.
pub struct Seat {
    _lock: File,
    listener: StdListener,
}

impl Seat {
    /// None when another helper has the desktop.
    pub fn take() -> Result<Option<Self>> {
        let dir = config::runtime_dir();
        std::fs::create_dir_all(&dir)?;
        let lock = File::create(dir.join("lock")).context("the helper's lock file")?;
        if rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).is_err() {
            return Ok(None);
        }
        // Nobody holds the lock, so a socket file is a dead helper's.
        let path = config::control_socket();
        let _ = std::fs::remove_file(&path);
        let listener = StdListener::bind(&path).context("binding the control socket")?;
        listener.set_nonblocking(true)?;
        Ok(Some(Self {
            _lock: lock,
            listener,
        }))
    }
}

impl Seat {
    /// The control socket, for the runtime that serves it.
    pub fn listener(&self) -> Result<UnixListener> {
        Ok(UnixListener::from_std(self.listener.try_clone()?)?)
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(config::control_socket());
    }
}

/// One line from the CLI and where its answer goes.
pub struct Request {
    pub line: String,
    pub reply: Reply,
}

/// The way back to the CLI that asked. Written by whoever answers, so the
/// answer is out before the helper goes on (or goes away, on `quit`).
pub struct Reply(tokio::net::unix::OwnedWriteHalf);

impl Reply {
    pub async fn send(mut self, answer: &str) {
        let _ = self.0.write_all(format!("{answer}\n").as_bytes()).await;
    }
}

/// Serve the CLI: every connection is one request.
pub async fn serve(listener: UnixListener, requests: impl Fn(Request) + Clone + 'static) {
    while let Ok((stream, _)) = listener.accept().await {
        let requests = requests.clone();
        tokio::task::spawn_local(async move {
            let (reader, writer) = stream.into_split();
            if let Ok(Some(line)) = AsyncBufReader::new(reader).lines().next_line().await {
                requests(Request {
                    line: line.trim().to_string(),
                    reply: Reply(writer),
                });
            }
        });
    }
}

fn exchange(mut stream: StdStream, line: &str) -> Result<String> {
    stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
    writeln!(stream, "{line}")?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    Ok(reply.trim().to_string())
}

/// Send one line to the running helper. An error means there is none.
pub fn request(line: &str) -> Result<String> {
    exchange(StdStream::connect(config::control_socket())?, line)
}

/// Send one line to a helper that holds the lock and may still be binding
/// its socket.
pub fn request_starting(line: &str) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match StdStream::connect(config::control_socket()) {
            Ok(stream) => return exchange(stream, line),
            Err(err) if Instant::now() > deadline => {
                bail!("the running helper does not answer: {err}")
            }
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// The settings socket ChatGPT passed to this process, if it started it.
pub fn chatgpt_socket() -> Option<(String, String)> {
    Some((
        std::env::var("SKYDIVE_SETTINGS_SOCKET").ok()?,
        std::env::var("SKYDIVE_SETTINGS_TOKEN").ok()?,
    ))
}

/// What the connection to ChatGPT's settings socket tells the core.
pub enum FromChatGpt {
    /// A JSON line; an answer, if any, goes back on the socket.
    Line(Value, oneshot::Sender<Option<Value>>),
    /// The socket closed or could not be opened; `connected` tells which.
    Gone { connected: bool },
}

/// Talk to ChatGPT's settings socket until it closes: the token first, then
/// its requests in and their answers out, and the core's own lines
/// (`lines`: launcher state, `open-settings`) in between.
pub async fn chatgpt(
    path: String,
    token: String,
    mut lines: mpsc::UnboundedReceiver<String>,
    tell: impl Fn(FromChatGpt),
) {
    let Ok(stream) = UnixStream::connect(&path).await else {
        eprintln!("skydive: no settings socket at {path}");
        return tell(FromChatGpt::Gone { connected: false });
    };
    let (reader, mut writer) = stream.into_split();
    let mut requests = AsyncBufReader::new(reader).lines();
    let mut write = async |line: String| writer.write_all(format!("{line}\n").as_bytes()).await;
    if write(token).await.is_ok() {
        loop {
            tokio::select! {
                line = lines.recv() => {
                    let Some(line) = line else { break };
                    if write(line).await.is_err() {
                        break;
                    }
                }
                request = requests.next_line() => {
                    let Ok(Some(request)) = request else { break };
                    let Ok(request) = serde_json::from_str::<Value>(&request) else {
                        continue;
                    };
                    let (reply, answer) = oneshot::channel();
                    tell(FromChatGpt::Line(request, reply));
                    if let Ok(Some(answer)) = answer.await
                        && write(answer.to_string()).await.is_err()
                    {
                        break;
                    }
                }
            }
        }
    }
    tell(FromChatGpt::Gone { connected: true });
}
