//! Preserve the CLIPBOARD selection around niri's `screenshot-window` action.
//!
//! niri always writes its window screenshot to the clipboard. Before invoking
//! the action we snapshot every MIME type the current selection offers through
//! `wlr-data-control`, then restore it only if the clipboard still holds our PNG.
//! The restored selection is served by a detached helper process so it remains
//! available after the server that took the screenshot exits or is replaced.

use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use wayland_client::protocol::{wl_callback, wl_registry, wl_seat};
use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1::{self, ZwlrDataControlDeviceV1},
    zwlr_data_control_manager_v1::{self, ZwlrDataControlManagerV1},
    zwlr_data_control_offer_v1::{self, ZwlrDataControlOfferV1},
    zwlr_data_control_source_v1::{self, ZwlrDataControlSourceV1},
};

pub(crate) const CLIPBOARD_RESTORE_SUBCOMMAND: &str = "__niri-clipboard-restore";

const CLIPBOARD_TIMEOUT: Duration = Duration::from_secs(5);
const CLIPBOARD_RESTORE_TIMEOUT: Duration = Duration::from_secs(6);
/// niri sets the selection on its main loop when it takes the screenshot
/// buffer, while a worker thread writes the PNG file. The file can therefore
/// be complete before the selection is set. Wait this long for the PNG to
/// appear on the clipboard before giving up on the restore.
const NIRI_SELECTION_WAIT: Duration = Duration::from_millis(500);
const MAX_CLIPBOARD_MIME_TYPES: usize = 64;
const MAX_CLIPBOARD_MIME_BYTES: usize = 1024;
const MAX_CLIPBOARD_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClipboardEntry {
    mime: String,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ClipboardSnapshot {
    entries: Vec<ClipboardEntry>,
}

impl ClipboardSnapshot {
    fn write_to(&self, writer: &mut impl Write) -> Result<()> {
        writer.write_all(&(self.entries.len() as u32).to_le_bytes())?;
        for entry in &self.entries {
            writer.write_all(&(entry.mime.len() as u32).to_le_bytes())?;
            writer.write_all(entry.mime.as_bytes())?;
            writer.write_all(&(entry.bytes.len() as u64).to_le_bytes())?;
            writer.write_all(&entry.bytes)?;
        }
        writer.flush()?;
        Ok(())
    }

    fn read_from(reader: &mut impl Read) -> Result<Self> {
        let count = read_u32(reader)? as usize;
        if count > MAX_CLIPBOARD_MIME_TYPES {
            bail!(
                "clipboard restore snapshot lists {count} MIME types, over the limit of {MAX_CLIPBOARD_MIME_TYPES}"
            );
        }
        let mut entries = Vec::with_capacity(count);
        let mut total = 0usize;
        for _ in 0..count {
            let mime_len = read_u32(reader)? as usize;
            if mime_len == 0 || mime_len > MAX_CLIPBOARD_MIME_BYTES {
                bail!("clipboard restore snapshot has an invalid MIME type length");
            }
            let mut mime = vec![0u8; mime_len];
            reader
                .read_exact(&mut mime)
                .context("clipboard restore snapshot ended inside a MIME type")?;
            let mime = String::from_utf8(mime)
                .context("clipboard restore snapshot has a non-UTF-8 MIME type")?;
            let data_len = read_u64(reader)?;
            let data_len = usize::try_from(data_len)
                .map_err(|_| anyhow!("clipboard restore payload is too large for this platform"))?;
            if data_len > MAX_CLIPBOARD_BYTES.saturating_sub(total) {
                bail!("clipboard restore snapshot exceeds the {MAX_CLIPBOARD_BYTES}-byte limit");
            }
            let mut bytes = vec![0u8; data_len];
            reader
                .read_exact(&mut bytes)
                .context("clipboard restore snapshot ended inside its payload")?;
            total += data_len;
            entries.push(ClipboardEntry { mime, bytes });
        }
        Ok(Self { entries })
    }
}

fn read_u32(reader: &mut impl Read) -> Result<u32> {
    let mut bytes = [0u8; 4];
    reader
        .read_exact(&mut bytes)
        .context("clipboard restore snapshot is truncated")?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64(reader: &mut impl Read) -> Result<u64> {
    let mut bytes = [0u8; 8];
    reader
        .read_exact(&mut bytes)
        .context("clipboard restore snapshot is truncated")?;
    Ok(u64::from_le_bytes(bytes))
}

/// Snapshot the current Wayland clipboard. Fails rather than run niri's
/// screenshot action when the clipboard cannot be preserved first.
pub(crate) fn snapshot_clipboard() -> Result<ClipboardSnapshot> {
    let deadline = Instant::now() + CLIPBOARD_TIMEOUT;
    let mut session = ClipboardSession::open(deadline)?;
    let snapshot = session.read_selection(deadline, false)?;
    if !session.selection_unchanged(deadline)? {
        bail!("the clipboard changed while its contents were being saved; no screenshot was taken");
    }
    Ok(snapshot)
}

struct ClipboardSession {
    conn: Connection,
    queue: wayland_client::EventQueue<ClipboardState>,
    state: ClipboardState,
    device: ZwlrDataControlDeviceV1,
    generation: u64,
}

impl ClipboardSession {
    fn open(deadline: Instant) -> Result<Self> {
        let conn = connect_wayland(deadline)?;
        let mut queue = conn.new_event_queue::<ClipboardState>();
        let qh = queue.handle();
        let mut state = ClipboardState::default();
        let _registry = conn.display().get_registry(&qh, ());
        roundtrip(&conn, &mut queue, &mut state, &qh, deadline)?;
        let seat = state
            .seat
            .as_ref()
            .context("the Wayland compositor advertises no seat")?;
        let manager = state.manager.as_ref().context(
            "the Wayland compositor does not advertise wlr-data-control; cannot preserve the clipboard",
        )?;
        let device = manager.get_data_device(seat, &qh, ());
        roundtrip(&conn, &mut queue, &mut state, &qh, deadline)?;
        if !state.selection_seen || state.finished {
            bail!("the Wayland compositor did not report a usable clipboard selection");
        }
        let generation = state.selection_generation;
        Ok(Self {
            conn,
            queue,
            state,
            device,
            generation,
        })
    }

    /// Dispatch Wayland events until a new selection arrives. A device that
    /// finished counts as a change, so the next check refuses to restore.
    fn wait_for_selection_change(&mut self, until: Instant) -> Result<bool> {
        // Count from the selection the last check looked at, so an event that
        // check already dispatched still counts as the change.
        let generation = self.generation;
        let changed = dispatch_until(&mut self.queue, &mut self.state, until, |state| {
            state.finished || state.selection_generation != generation
        })
        .context("failed to wait for the clipboard to change")?;
        if changed {
            self.generation = self.state.selection_generation;
        }
        Ok(changed)
    }

    fn selection_unchanged(&mut self, deadline: Instant) -> Result<bool> {
        let qh = self.queue.handle();
        roundtrip(&self.conn, &mut self.queue, &mut self.state, &qh, deadline)
            .context("failed to check whether the clipboard changed")?;
        Ok(!self.state.finished && self.state.selection_generation == self.generation)
    }

    fn read_selection(&mut self, deadline: Instant, png_only: bool) -> Result<ClipboardSnapshot> {
        let Some(offer) = &self.state.selection_offer else {
            return Ok(ClipboardSnapshot::default());
        };
        let offer_id = offer.id().protocol_id();
        let mut mimes = self.state.offers.remove(&offer_id).unwrap_or_default();
        mimes.sort();
        mimes.dedup();
        // Do not request data from an unrelated clipboard owner during verification.
        if png_only && mimes != ["image/png"] {
            return Ok(ClipboardSnapshot::default());
        }
        if mimes.is_empty() || mimes.len() > MAX_CLIPBOARD_MIME_TYPES {
            bail!(
                "cannot preserve a clipboard offer with {} MIME types",
                mimes.len()
            );
        }
        let mut entries = Vec::with_capacity(mimes.len());
        let mut total = 0usize;
        for mime in mimes {
            if mime.is_empty() || mime.len() > MAX_CLIPBOARD_MIME_BYTES {
                bail!("the current clipboard offers an unusable MIME type");
            }
            let (read_end, write_end) = make_pipe()?;
            offer.receive(mime.clone(), write_end.as_fd());
            self.queue
                .flush()
                .context("failed to request the current clipboard contents from Wayland")?;
            drop(write_end);
            let bytes = read_pipe_limited(read_end, MAX_CLIPBOARD_BYTES - total, deadline)
                .with_context(|| format!("failed to save the clipboard's {mime} contents"))?;
            total += bytes.len();
            entries.push(ClipboardEntry { mime, bytes });
        }

        Ok(ClipboardSnapshot { entries })
    }
}

fn png_digest(png: &[u8]) -> [u8; 32] {
    Sha256::digest(png).into()
}

// Check the generation after reading and hashing the PNG. A failed read or
// roundtrip must never authorize replacing (or clearing) the selection.
fn should_restore(
    expected: [u8; 32],
    current: Result<ClipboardSnapshot>,
    unchanged: impl FnOnce() -> Result<bool>,
) -> Result<bool> {
    let current = current.context("cannot verify the clipboard after the screenshot")?;
    let [entry] = current.entries.as_slice() else {
        return Ok(false);
    };
    if entry.mime != "image/png" || png_digest(&entry.bytes) != expected {
        return Ok(false);
    }
    unchanged()
}

/// What the restore helper could observe of the clipboard selection.
trait SelectionWatch {
    /// Whether the current selection is exactly the expected PNG and has not
    /// changed since it was read.
    fn holds_expected_png(&mut self, expected: [u8; 32]) -> Result<bool>;
    /// Wait until the selection changes. False when `until` passes first.
    fn wait_for_change(&mut self, until: Instant) -> Result<bool>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestoreDecision {
    Restore,
    /// Another selection replaced the one niri was expected to set.
    Superseded,
    /// The PNG never appeared on the clipboard within the wait.
    NotSeen,
}

/// niri may set the selection after the PNG file is complete. When the first
/// check does not find the PNG, wait for the next selection: restore only if
/// it is the PNG, and leave any other new selection alone.
fn decide_restore(
    watch: &mut impl SelectionWatch,
    expected: [u8; 32],
    until: Instant,
) -> Result<RestoreDecision> {
    if watch.holds_expected_png(expected)? {
        return Ok(RestoreDecision::Restore);
    }
    if !watch.wait_for_change(until)? {
        return Ok(RestoreDecision::NotSeen);
    }
    Ok(if watch.holds_expected_png(expected)? {
        RestoreDecision::Restore
    } else {
        RestoreDecision::Superseded
    })
}

struct LiveSelection<'a> {
    session: &'a mut ClipboardSession,
    deadline: Instant,
}

impl SelectionWatch for LiveSelection<'_> {
    fn holds_expected_png(&mut self, expected: [u8; 32]) -> Result<bool> {
        let current = self.session.read_selection(self.deadline, true);
        should_restore(expected, current, || {
            self.session.selection_unchanged(self.deadline)
        })
    }

    fn wait_for_change(&mut self, until: Instant) -> Result<bool> {
        self.session
            .wait_for_selection_change(until.min(self.deadline))
    }
}

const SKIPPED_SUPERSEDED: &str = "skipped superseded";
const SKIPPED_NOT_SEEN: &str = "skipped not-seen";

/// How the previous clipboard fared after niri's screenshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClipboardRestore {
    Restored,
    /// The saved clipboard was not restored. The text says why.
    Skipped(String),
}

fn restore_outcome(reply: &str) -> Option<ClipboardRestore> {
    match reply {
        "ready" => Some(ClipboardRestore::Restored),
        SKIPPED_SUPERSEDED => Some(ClipboardRestore::Skipped(
            "The previous clipboard was not restored: the clipboard changed to something other than the screenshot after niri's screenshot-window ran.".to_string(),
        )),
        SKIPPED_NOT_SEEN => Some(ClipboardRestore::Skipped(format!(
            "The previous clipboard was not restored: niri did not put the screenshot on the clipboard within {} ms after writing it, so the clipboard may still change to the screenshot.",
            NIRI_SELECTION_WAIT.as_millis()
        ))),
        _ => None,
    }
}

/// The helper checks the selection after receiving the snapshot, immediately
/// before publishing it on the same Wayland connection.
pub(crate) fn restore_after_niri_screenshot(
    snapshot: &ClipboardSnapshot,
    screenshot_png: &[u8],
) -> Result<ClipboardRestore> {
    // Run this exact build even if an upgrade replaced the binary on disk.
    let mut child = Command::new("/proc/self/exe")
        .arg(CLIPBOARD_RESTORE_SUBCOMMAND)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .context("failed to start the clipboard restore helper")?;

    let write_result = child
        .stdin
        .take()
        .context("clipboard restore helper has no standard input")
        .and_then(|mut stdin| {
            stdin.write_all(&png_digest(screenshot_png))?;
            snapshot.write_to(&mut stdin)
        });
    if let Err(error) = write_result {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error).context("failed to send the clipboard snapshot to its restore helper");
    }

    let stdout = child_stdout(&mut child)?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::BufRead as _;
        let mut line = String::new();
        let result = std::io::BufReader::new(stdout)
            .read_line(&mut line)
            .map(|_| line);
        let _ = sender.send(result);
    });
    let response = match receiver.recv_timeout(CLIPBOARD_RESTORE_TIMEOUT) {
        Ok(Ok(line)) => line,
        Ok(Err(error)) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error).context("failed to read the clipboard restore helper's reply");
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "the clipboard restore helper did not respond within {CLIPBOARD_RESTORE_TIMEOUT:?}"
            );
        }
    };
    let Some(outcome) = restore_outcome(response.trim()) else {
        let _ = child.kill();
        let _ = child.wait();
        bail!("the clipboard restore helper failed: {}", response.trim());
    };
    std::thread::Builder::new()
        .name("niri-clipboard-helper-reaper".to_string())
        .spawn(move || {
            let _ = child.wait();
        })
        .context("failed to start the clipboard restore helper reaper")?;
    Ok(outcome)
}

fn child_stdout(child: &mut Child) -> Result<std::process::ChildStdout> {
    child
        .stdout
        .take()
        .context("clipboard restore helper has no standard output")
}

/// Hidden CLI entry point. Verify the expected PNG before serving the saved selection.
pub(crate) fn run_restore_helper() -> Result<()> {
    let mut stdin = std::io::stdin().lock();
    let mut expected = [0; 32];
    stdin
        .read_exact(&mut expected)
        .context("missing screenshot digest")?;
    let snapshot = ClipboardSnapshot::read_from(&mut stdin)?;
    drop(stdin);

    let deadline = Instant::now() + CLIPBOARD_TIMEOUT;
    let mut session = ClipboardSession::open(deadline)?;
    let until = Instant::now() + NIRI_SELECTION_WAIT;
    let skipped = match decide_restore(
        &mut LiveSelection {
            session: &mut session,
            deadline,
        },
        expected,
        until,
    )? {
        RestoreDecision::Restore => None,
        RestoreDecision::Superseded => Some(SKIPPED_SUPERSEDED),
        RestoreDecision::NotSeen => Some(SKIPPED_NOT_SEEN),
    };
    if let Some(reply) = skipped {
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{reply}")?;
        stdout.flush()?;
        return Ok(());
    }
    let ClipboardSession {
        conn,
        mut queue,
        mut state,
        device,
        ..
    } = session;
    let qh = queue.handle();
    state.snapshot = snapshot;
    let manager = state
        .manager
        .as_ref()
        .context("lost Wayland data-control manager")?;
    let source = if state.snapshot.entries.is_empty() {
        None
    } else {
        let source = manager.create_data_source(&qh, ());
        for entry in &state.snapshot.entries {
            source.offer(entry.mime.clone());
        }
        Some(source)
    };
    device.set_selection(source.as_ref());
    state.source = source;
    roundtrip(&conn, &mut queue, &mut state, &qh, deadline)?;

    {
        let mut stdout = std::io::stdout().lock();
        stdout
            .write_all(b"ready\n")
            .context("failed to report readiness from the clipboard restore helper")?;
        stdout
            .flush()
            .context("failed to flush readiness from the clipboard restore helper")?;
    }
    while state.source.is_some() && !state.cancelled && !state.finished {
        queue
            .blocking_dispatch(&mut state)
            .context("clipboard restore Wayland dispatch failed")?;
    }
    Ok(())
}

fn connect_wayland(deadline: Instant) -> Result<Connection> {
    let display = std::env::var_os("WAYLAND_DISPLAY")
        .context("WAYLAND_DISPLAY is not set; cannot preserve the Wayland clipboard")?;
    let display = PathBuf::from(display);
    let path = if display.is_absolute() {
        display
    } else {
        let runtime = PathBuf::from(
            std::env::var_os("XDG_RUNTIME_DIR")
                .context("XDG_RUNTIME_DIR is not set; cannot locate the Wayland socket")?,
        );
        anyhow::ensure!(
            runtime.is_absolute(),
            "XDG_RUNTIME_DIR is not absolute; cannot locate the Wayland socket"
        );
        runtime.join(display)
    };
    let socket = crate::x11_display::connect_unix(
        path.to_str().context("Wayland socket path is not UTF-8")?,
        deadline,
    )?;
    Connection::from_socket(socket).context("Wayland connection failed")
}

fn make_pipe() -> Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: fds is a valid two-element array for pipe2 to fill.
    let status = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    if status != 0 {
        return Err(std::io::Error::last_os_error()).context("failed to create clipboard pipe");
    }
    // SAFETY: pipe2 returned two new owned descriptors.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

fn nonblocking_pipe(fd: OwnedFd) -> std::io::Result<File> {
    let raw = fd.as_raw_fd();
    // SAFETY: fd owns the live descriptor for both fcntl calls.
    unsafe {
        let flags = libc::fcntl(raw, libc::F_GETFL);
        if flags < 0 || libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(File::from(fd))
}

fn wait_for_pipe(file: &File, events: i16, deadline: Instant) -> std::io::Result<()> {
    let mut pollfd = libc::pollfd {
        fd: file.as_raw_fd(),
        events,
        revents: 0,
    };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        let millis = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
        // SAFETY: pollfd describes the borrowed file for the duration of poll.
        let ready = unsafe { libc::poll(&mut pollfd, 1, millis) };
        if ready > 0 {
            return Ok(());
        }
        if ready < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}

// A paste client may pass a nonblocking pipe. Resume partial writes as
// it drains the pipe, but never wait indefinitely for a stalled reader.
fn send_clipboard(fd: OwnedFd, mut bytes: &[u8], deadline: Instant) -> std::io::Result<()> {
    let mut file = nonblocking_pipe(fd)?;
    while !bytes.is_empty() {
        wait_for_pipe(&file, libc::POLLOUT, deadline)?;
        match file.write(bytes) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(count) => bytes = &bytes[count..],
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn read_pipe_limited(fd: OwnedFd, limit: usize, deadline: Instant) -> Result<Vec<u8>> {
    let mut file = nonblocking_pipe(fd)?;
    let mut out = Vec::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        wait_for_pipe(&file, libc::POLLIN, deadline)
            .context("failed to wait for clipboard contents")?;
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                if out.len().checked_add(count).is_none_or(|len| len > limit) {
                    bail!("the clipboard contents exceed the restore byte limit");
                }
                out.extend_from_slice(&buffer[..count]);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error).context("failed to read clipboard contents"),
        }
    }
    Ok(out)
}

#[derive(Default)]
struct ClipboardState {
    seat: Option<wl_seat::WlSeat>,
    manager: Option<ZwlrDataControlManagerV1>,
    source: Option<ZwlrDataControlSourceV1>,
    snapshot: ClipboardSnapshot,
    cancelled: bool,
    finished: bool,
    offers: HashMap<u32, Vec<String>>,
    selection_offer: Option<ZwlrDataControlOfferV1>,
    selection_seen: bool,
    selection_generation: u64,
    sync_done: bool,
}

fn roundtrip(
    conn: &Connection,
    queue: &mut wayland_client::EventQueue<ClipboardState>,
    state: &mut ClipboardState,
    qh: &QueueHandle<ClipboardState>,
    deadline: Instant,
) -> Result<()> {
    state.sync_done = false;
    conn.display().sync(qh, ());
    anyhow::ensure!(
        dispatch_until(queue, state, deadline, |state| state.sync_done)?,
        "Wayland roundtrip timed out"
    );
    Ok(())
}

/// Dispatch events until `done` holds. False when `deadline` passes first.
fn dispatch_until(
    queue: &mut wayland_client::EventQueue<ClipboardState>,
    state: &mut ClipboardState,
    deadline: Instant,
    done: impl Fn(&ClipboardState) -> bool,
) -> Result<bool> {
    queue.flush().context("Wayland flush failed")?;
    loop {
        queue
            .dispatch_pending(state)
            .context("Wayland dispatch failed")?;
        if done(state) {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        if let Some(guard) = queue.prepare_read() {
            let mut fd = libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            let millis = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
            // SAFETY: fd describes one live Wayland connection for this call.
            let ready = unsafe { libc::poll(&mut fd, 1, millis) };
            if ready == 0 {
                continue;
            }
            if ready < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error).context("Wayland poll failed");
            }
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(error))
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error).context("Wayland read failed"),
            }
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for ClipboardState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            if interface == "wl_seat" && state.seat.is_none() {
                state.seat = Some(registry.bind(name, version.min(1), qh, ()));
            } else if interface == "zwlr_data_control_manager_v1" && state.manager.is_none() {
                state.manager = Some(registry.bind(name, version.min(1), qh, ()));
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for ClipboardState {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrDataControlManagerV1, ()> for ClipboardState {
    fn event(
        _: &mut Self,
        _: &ZwlrDataControlManagerV1,
        _: zwlr_data_control_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for ClipboardState {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, wl_callback::Event::Done { .. }) {
            state.sync_done = true;
        }
    }
}

impl Dispatch<ZwlrDataControlDeviceV1, ()> for ClipboardState {
    fn event(
        state: &mut Self,
        _: &ZwlrDataControlDeviceV1,
        event: zwlr_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_data_control_device_v1::Event::Finished => state.finished = true,
            zwlr_data_control_device_v1::Event::DataOffer { id } => {
                state.offers.insert(id.id().protocol_id(), Vec::new());
            }
            zwlr_data_control_device_v1::Event::Selection { id } => {
                state.selection_offer = id;
                state.selection_seen = true;
                state.selection_generation = state.selection_generation.wrapping_add(1);
            }
            _ => {}
        }
    }

    event_created_child!(ClipboardState, ZwlrDataControlDeviceV1, [
        zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ZwlrDataControlOfferV1, ())
    ]);
}

impl Dispatch<ZwlrDataControlOfferV1, ()> for ClipboardState {
    fn event(
        state: &mut Self,
        offer: &ZwlrDataControlOfferV1,
        event: zwlr_data_control_offer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_data_control_offer_v1::Event::Offer { mime_type } = event {
            state
                .offers
                .entry(offer.id().protocol_id())
                .or_default()
                .push(mime_type);
        }
    }
}

impl Dispatch<ZwlrDataControlSourceV1, ()> for ClipboardState {
    fn event(
        state: &mut Self,
        _: &ZwlrDataControlSourceV1,
        event: zwlr_data_control_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_data_control_source_v1::Event::Send { mime_type, fd } => {
                if let Some(entry) = state
                    .snapshot
                    .entries
                    .iter()
                    .find(|entry| entry.mime == mime_type)
                {
                    // A failed paste must not revoke the selection for other clients.
                    let _ = send_clipboard(fd, &entry.bytes, Instant::now() + CLIPBOARD_TIMEOUT);
                }
            }
            zwlr_data_control_source_v1::Event::Cancelled => state.cancelled = true,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(entries: &[(&str, &[u8])]) -> ClipboardSnapshot {
        ClipboardSnapshot {
            entries: entries
                .iter()
                .map(|(mime, bytes)| ClipboardEntry {
                    mime: (*mime).to_string(),
                    bytes: bytes.to_vec(),
                })
                .collect(),
        }
    }

    fn paste_pipe() -> (OwnedFd, OwnedFd, Vec<u8>) {
        let (reader, writer) = make_pipe().unwrap();
        let writer = nonblocking_pipe(writer).unwrap();
        // SAFETY: writer is the open write end of the test pipe.
        let capacity = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_GETPIPE_SZ) };
        assert!(capacity > 0);
        let payload = (0..capacity as usize * 3 + 17)
            .map(|i| (i % 251) as u8)
            .collect();
        (reader, writer.into(), payload)
    }

    #[test]
    fn nonblocking_paste_resumes_after_a_delayed_reader_drains_the_pipe() {
        let (reader, writer, bytes) = paste_pipe();
        let deadline = Instant::now() + Duration::from_secs(3);
        let consumer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            read_pipe_limited(reader, MAX_CLIPBOARD_BYTES, deadline).unwrap()
        });
        send_clipboard(writer, &bytes, deadline).unwrap();
        assert!(consumer.join().unwrap() == bytes);
    }

    #[test]
    fn stalled_paste_times_out() {
        let (_reader, writer, bytes) = paste_pipe();
        let deadline = Instant::now() + Duration::from_millis(30);
        let error = send_clipboard(writer, &bytes, deadline).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    }

    #[test]
    fn snapshot_serialization_round_trips_every_mime_type() {
        let original = snapshot(&[
            ("text/html", b"<b>hello</b>"),
            ("image/png", &[0, 1, 2, 250, 255]),
            ("text/plain;charset=utf-8", b""),
        ]);
        let mut encoded = Vec::new();
        original.write_to(&mut encoded).unwrap();
        let decoded = ClipboardSnapshot::read_from(&mut encoded.as_slice()).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn snapshot_deserialization_refuses_oversized_and_truncated_payloads() {
        let truncated = [1u8, 0, 0, 0, 4, 0, 0, 0, b't', b'e'];
        assert!(ClipboardSnapshot::read_from(&mut truncated.as_slice()).is_err());

        let too_many = (MAX_CLIPBOARD_MIME_TYPES as u32 + 1).to_le_bytes().to_vec();
        assert!(ClipboardSnapshot::read_from(&mut too_many.as_slice())
            .unwrap_err()
            .to_string()
            .contains("MIME types"));

        let mut oversized = Vec::new();
        oversized.extend_from_slice(&1u32.to_le_bytes());
        oversized.extend_from_slice(&9u32.to_le_bytes());
        oversized.extend_from_slice(b"image/png");
        oversized.extend_from_slice(&((MAX_CLIPBOARD_BYTES as u64) + 1).to_le_bytes());
        assert!(ClipboardSnapshot::read_from(&mut oversized.as_slice())
            .unwrap_err()
            .to_string()
            .contains("limit"));
    }

    #[test]
    fn only_an_exact_single_png_selection_counts_as_niris_screenshot() {
        let expected = png_digest(b"png-bytes");
        let png = ("image/png", b"png-bytes".as_slice());
        assert!(should_restore(expected, Ok(snapshot(&[png])), || Ok(true)).unwrap());
        for other in [
            snapshot(&[("image/png", b"other")]),
            snapshot(&[png, ("text/plain", b"new")]),
            snapshot(&[("text/plain", png.1)]),
            ClipboardSnapshot::default(),
        ] {
            assert!(!should_restore(expected, Ok(other), || Ok(true)).unwrap());
        }
    }

    #[test]
    fn clipboard_read_or_verification_failure_never_authorizes_restore() {
        let expected = png_digest(b"png");
        assert!(should_restore(expected, Err(anyhow!("read failed")), || panic!()).is_err());
        let current = snapshot(&[("image/png", b"png")]);
        assert!(should_restore(expected, Ok(current), || bail!("roundtrip failed")).is_err());
    }

    /// A data-control selection that holds `initial` until `switch_at`, then
    /// `next`. Waiting dispatches nothing but the clock, like a quiet
    /// Wayland connection.
    struct FakeSelection {
        expected: [u8; 32],
        initial: ClipboardSnapshot,
        next: Option<(Instant, ClipboardSnapshot)>,
        changed: bool,
    }

    impl FakeSelection {
        fn current(&self) -> &ClipboardSnapshot {
            match &self.next {
                Some((_, next)) if self.changed => next,
                _ => &self.initial,
            }
        }
    }

    impl SelectionWatch for FakeSelection {
        fn holds_expected_png(&mut self, expected: [u8; 32]) -> Result<bool> {
            assert_eq!(expected, self.expected);
            should_restore(expected, Ok(self.current().clone()), || Ok(true))
        }

        fn wait_for_change(&mut self, until: Instant) -> Result<bool> {
            match &self.next {
                Some((at, _)) if !self.changed && *at < until => {
                    std::thread::sleep(at.saturating_duration_since(Instant::now()));
                    self.changed = true;
                    Ok(true)
                }
                _ => {
                    std::thread::sleep(until.saturating_duration_since(Instant::now()));
                    Ok(false)
                }
            }
        }
    }

    fn fake(delay: Duration, next: &[(&str, &[u8])]) -> FakeSelection {
        FakeSelection {
            expected: png_digest(b"png"),
            initial: snapshot(&[("text/plain", b"user's copy")]),
            next: Some((Instant::now() + delay, snapshot(next))),
            changed: false,
        }
    }

    #[test]
    fn restore_waits_for_niri_to_set_the_png_after_the_file_is_complete() {
        let mut selection = fake(Duration::from_millis(40), &[("image/png", b"png")]);
        let until = Instant::now() + NIRI_SELECTION_WAIT;
        assert_eq!(
            decide_restore(&mut selection, png_digest(b"png"), until).unwrap(),
            RestoreDecision::Restore
        );
        assert!(Instant::now() < until);
    }

    #[test]
    fn restore_skips_a_different_new_selection_and_a_png_that_never_appears() {
        let until = Instant::now() + NIRI_SELECTION_WAIT;
        let mut other = fake(Duration::from_millis(20), &[("text/plain", b"newer")]);
        assert_eq!(
            decide_restore(&mut other, png_digest(b"png"), until).unwrap(),
            RestoreDecision::Superseded
        );
        let mut wrong_png = fake(Duration::from_millis(20), &[("image/png", b"other")]);
        assert_eq!(
            decide_restore(&mut wrong_png, png_digest(b"png"), until).unwrap(),
            RestoreDecision::Superseded
        );
        let mut late = fake(Duration::from_secs(5), &[("image/png", b"png")]);
        let short = Instant::now() + Duration::from_millis(30);
        assert_eq!(
            decide_restore(&mut late, png_digest(b"png"), short).unwrap(),
            RestoreDecision::NotSeen
        );
        assert!(!late.changed);
    }

    #[test]
    fn a_skipped_restore_is_reported_not_claimed_as_restored() {
        assert_eq!(restore_outcome("ready"), Some(ClipboardRestore::Restored));
        for reply in [SKIPPED_SUPERSEDED, SKIPPED_NOT_SEEN] {
            let Some(ClipboardRestore::Skipped(note)) = restore_outcome(reply) else {
                panic!("{reply} must be reported as skipped");
            };
            assert!(note.contains("not restored"), "{note}");
        }
        assert_eq!(restore_outcome("skipped"), None);
        assert_eq!(restore_outcome("error: boom"), None);
    }

    #[test]
    fn a_copy_during_verification_supersedes_even_a_matching_png() {
        let current = snapshot(&[("image/png", b"png")]);
        assert!(!should_restore(png_digest(b"png"), Ok(current), || Ok(false)).unwrap());
    }
}
