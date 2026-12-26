//! The portal: who Skydive is to it, and the session that shares a monitor.
//!
//! `ScreenShare::open` is one future. Dropping it at any point, or dropping
//! the share it returns, closes the portal session, and with it the dialog
//! the desktop may be showing.

use std::future::Future;
use std::os::fd::OwnedFd;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use ashpd::desktop::clipboard::{Clipboard as ClipboardPortal, SetSelectionOptions};
use ashpd::desktop::remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions};
use ashpd::desktop::screencast::{
    CursorMode, IsScreencastSession, Screencast, SelectSourcesOptions, SourceType,
};
use ashpd::desktop::{PersistMode, ResponseError, Session, SessionPortal};
use ashpd::zbus;
use ashpd::zbus::{OwnedObjectPath, OwnedVariant, Variant};
use futures_util::StreamExt;
use std::collections::HashMap;
use tokio::io::AsyncWriteExt;
use tokio::net::unix::pipe;
use tokio::sync::{mpsc, oneshot, watch};

use super::survey::Route;
use crate::config;

const TEXT_MIME_TYPES: &[&str] = &["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];

/// The helper's connection to the session bus: the one the portal knows
/// Skydive by, because the registry takes one registration per connection.
#[derive(Clone)]
pub struct Bus(zbus::Connection);

impl Bus {
    pub async fn session() -> Result<Self> {
        Ok(Self(
            zbus::Connection::session()
                .await
                .context("connecting to the session bus")?,
        ))
    }

    pub fn connection(&self) -> &zbus::Connection {
        &self.0
    }

    /// Tell the portal who is asking, so its dialogs name Skydive and its
    /// permissions are kept under Skydive's ID. Without this the portal
    /// derives the ID from the systemd unit, which is a different one for
    /// every way the helper can be started. Needs xdg-desktop-portal 1.20
    /// and the desktop file the package installs. A portal that already
    /// knows this connection refuses a second registration; a restarted one
    /// has forgotten the first: so this is tried whenever it may matter and
    /// its failure is only worth a line in the log the first time.
    pub async fn register(&self) -> Result<()> {
        let id = config::APP_ID
            .parse()
            .map_err(|err| anyhow!("{}: {err}", config::APP_ID))?;
        ashpd::register_host_app_with_connection(self.0.clone(), id)
            .await
            .map_err(Into::into)
    }

    /// Every change of who owns the portal's name on the bus: true when
    /// somebody took it, false when it was left.
    pub async fn portal_owners(&self) -> Result<impl futures_util::Stream<Item = bool> + Send> {
        let bus = zbus::fdo::DBusProxy::new(&self.0).await?;
        let changes = bus
            .receive_name_owner_changed_with_args(&[(0, "org.freedesktop.portal.Desktop")])
            .await?;
        Ok(changes.map(|change| change.args().is_ok_and(|args| args.new_owner().is_some())))
    }
}

/// The monitor a session shares, as the portal describes its stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stream {
    /// The PipeWire node.
    pub node: u32,
    /// Size in logical pixels.
    pub size: (u32, u32),
    /// Position in the compositor's logical space, where the portal tells.
    pub position: Option<(i32, i32)>,
    /// The name that pairs the stream with an output or a libei region.
    pub mapping_id: Option<String>,
    /// The stream reports the pointer position instead of drawing it.
    pub cursor_metadata: bool,
}

/// Why a session did not get its share.
#[derive(Debug)]
pub enum Refused {
    /// The user dismissed the dialog.
    Cancelled,
    /// GNOME's dialog was confirmed with "Allow Remote Interaction" off.
    NoRemoteInteraction,
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for Refused {
    fn from(err: anyhow::Error) -> Self {
        Self::Failed(err)
    }
}

/// The answer to a portal request: only the user's own "no" is a refusal
/// to respect, anything else is the desktop failing.
fn answered<T>(response: ashpd::Result<T>, step: &'static str) -> Result<T, Refused> {
    match response {
        Ok(value) => Ok(value),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Err(Refused::Cancelled),
        Err(err) => Err(Refused::Failed(anyhow::Error::new(err).context(step))),
    }
}

/// A portal session that is closed when this is dropped, wherever that
/// happens: a finished share, a start given up, a future cancelled.
struct Held<T: SessionPortal + Send + Sync + 'static>(Option<Arc<Session<T>>>);

impl<T: SessionPortal + Send + Sync + 'static> Held<T> {
    fn session(&self) -> &Arc<Session<T>> {
        self.0.as_ref().expect("held until dropped")
    }
}

impl<T: SessionPortal + Send + Sync + 'static> Drop for Held<T> {
    fn drop(&mut self) {
        let Some(session) = self.0.take() else { return };
        // Closing is a bus call. Outside the runtime (the process is
        // leaving) the bus connection goes away and takes the session along.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = session.close().await;
            });
        }
    }
}

type Ended = Pin<Box<dyn Future<Output = ()> + Send>>;

/// One portal session: a shared monitor and, on the portal route, the right
/// to give input. Dropping it ends the share.
pub struct ScreenShare {
    /// PipeWire remote with access to the shared monitor.
    pub pipewire: OwnedFd,
    pub stream: Stream,
    /// The libei socket: the portal route's input. Taken by the hands.
    pub eis: Option<OwnedFd>,
    /// The session's clipboard, where the desktop has the Clipboard portal
    /// and granted it. Taken by the hands.
    pub clipboard: Option<Clipboard>,
    /// What shares the same screen again without a dialog. Single-use: the
    /// one given to `open` is spent.
    pub restore_token: Option<String>,
    ended: Option<Ended>,
    _session: Box<dyn Send>,
}

impl ScreenShare {
    /// Ask the desktop for a monitor and, on the portal route, for the
    /// pointer and the keyboard. Shows the desktop's dialog unless `restore`
    /// is still good, and takes as long as the user does.
    pub async fn open(
        bus: &Bus,
        route: Route,
        cursor_metadata: bool,
        restore: Option<&str>,
    ) -> Result<ScreenShare, Refused> {
        match route {
            Route::Wlr => screen(bus, cursor_metadata, restore).await,
            Route::Portal => screen_and_input(bus, cursor_metadata, restore).await,
        }
    }

    /// Resolves when the desktop closes the session: its own "stop sharing",
    /// a backend that went away. Once per share.
    pub fn ended(&mut self) -> impl Future<Output = ()> + Send + 'static {
        let ended = self.ended.take();
        async move {
            match ended {
                Some(ended) => ended.await,
                None => std::future::pending().await,
            }
        }
    }
}

fn stream_of(streams: &[ashpd::desktop::screencast::Stream], cursor: CursorMode) -> Result<Stream> {
    let stream = streams
        .first()
        .ok_or_else(|| anyhow!("the portal shared no monitor"))?;
    let size = stream
        .size()
        .map(|(width, height)| (width as u32, height as u32))
        .ok_or_else(|| anyhow!("the portal did not report the monitor size"))?;
    Ok(Stream {
        node: stream.pipe_wire_node_id(),
        size,
        position: stream.position(),
        mapping_id: stream.mapping_id().map(str::to_string),
        cursor_metadata: cursor == CursorMode::METADATA,
    })
}

async fn cursor_mode(screencast: &Screencast, want_metadata: bool) -> CursorMode {
    let available = screencast
        .available_cursor_modes()
        .await
        .unwrap_or(CursorMode::EMBEDDED);
    if want_metadata && available.contains(CursorMode::METADATA) {
        CursorMode::METADATA
    } else {
        CursorMode::EMBEDDED
    }
}

async fn select_monitor(
    screencast: &Screencast,
    session: &Session<impl IsScreencastSession>,
    cursor: CursorMode,
    restore: Option<Option<&str>>,
) -> Result<(), Refused> {
    let mut options = SelectSourcesOptions::default()
        .set_cursor_mode(cursor)
        .set_sources(SourceType::MONITOR)
        .set_multiple(false);
    // In a session with RemoteDesktop the choice is remembered by
    // `SelectDevices`, not here.
    if let Some(token) = restore {
        options = options
            .set_persist_mode(PersistMode::ExplicitlyRevoked)
            .set_restore_token(token);
    }
    let request = screencast
        .select_sources(session, options)
        .await
        .context("ScreenCast.SelectSources")?;
    answered(request.response(), "ScreenCast.SelectSources")
}

/// Watch a portal session for the desktop closing it. Subscribed when this
/// returns; the watch lasts as long as somebody holds the receiver.
async fn closed<T>(session: Arc<Session<T>>) -> Result<watch::Receiver<bool>>
where
    T: SessionPortal + Send + Sync + 'static,
{
    let (subscribed, ready) = oneshot::channel();
    let (tell, told) = watch::channel(false);
    tokio::spawn(async move {
        let closed = match session.receive_closed().await {
            Ok(closed) => {
                let _ = subscribed.send(Ok(()));
                closed
            }
            Err(err) => {
                let _ = subscribed.send(Err(err));
                return;
            }
        };
        let mut closed = std::pin::pin!(closed);
        tokio::select! {
            _ = closed.next() => {
                let _ = tell.send(true);
            }
            _ = tell.closed() => {}
        }
    });
    ready
        .await
        .map_err(|_| anyhow!("the watch on the portal session ended"))?
        .context("Session.Closed")?;
    Ok(told)
}

/// The steps of opening a session, given up when the desktop closes the
/// session under them: a desktop whose screen cast fails to start closes it
/// and may never answer `Start`. Returns the steps' result and what
/// resolves at the next close.
async fn until_closed<T, R>(
    session: &Arc<Session<T>>,
    steps: impl Future<Output = Result<R, Refused>>,
) -> Result<(R, Ended), Refused>
where
    T: SessionPortal + Send + Sync + 'static,
{
    let mut closed = closed(session.clone()).await?;
    let result = tokio::select! {
        result = steps => result?,
        _ = closed.wait_for(|closed| *closed) => {
            return Err(anyhow!("the desktop closed the screen share").into());
        }
    };
    let ended: Ended = Box::pin(async move {
        if closed.wait_for(|closed| *closed).await.is_err() {
            std::future::pending::<()>().await;
        }
    });
    Ok((result, ended))
}

async fn screen(
    bus: &Bus,
    cursor_metadata: bool,
    restore: Option<&str>,
) -> Result<ScreenShare, Refused> {
    let screencast = Screencast::with_connection(bus.0.clone())
        .await
        .context("ScreenCast portal")?;
    let held = Held(Some(Arc::new(
        screencast
            .create_session(Default::default())
            .await
            .context("ScreenCast.CreateSession")?,
    )));
    let session = held.session().clone();
    let ((pipewire, stream, restore_token), ended) = until_closed(&session, async {
        let cursor = cursor_mode(&screencast, cursor_metadata).await;
        select_monitor(&screencast, &session, cursor, Some(restore)).await?;
        let request = screencast
            .start(&session, None, Default::default())
            .await
            .context("ScreenCast.Start")?;
        let started = answered(request.response(), "ScreenCast.Start")?;
        let stream = stream_of(started.streams(), cursor)?;
        let pipewire = screencast
            .open_pipe_wire_remote(&session, Default::default())
            .await
            .context("ScreenCast.OpenPipeWireRemote")?;
        Ok((
            pipewire,
            stream,
            started.restore_token().map(str::to_string),
        ))
    })
    .await?;
    Ok(ScreenShare {
        pipewire,
        stream,
        eis: None,
        clipboard: None,
        restore_token,
        ended: Some(ended),
        _session: Box::new((held, screencast)),
    })
}

async fn screen_and_input(
    bus: &Bus,
    cursor_metadata: bool,
    restore: Option<&str>,
) -> Result<ScreenShare, Refused> {
    let remote = RemoteDesktop::with_connection(bus.0.clone())
        .await
        .context("RemoteDesktop portal")?;
    let screencast = Screencast::with_connection(bus.0.clone())
        .await
        .context("ScreenCast portal")?;
    let held = Held(Some(Arc::new(
        remote
            .create_session(Default::default())
            .await
            .context("RemoteDesktop.CreateSession")?,
    )));
    let session = held.session().clone();
    let ((pipewire, stream, restore_token, eis, clipboard), ended) =
        until_closed(&session, async {
            let request = remote
                .select_devices(
                    &session,
                    SelectDevicesOptions::default()
                        .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER)
                        .set_persist_mode(PersistMode::ExplicitlyRevoked)
                        .set_restore_token(restore),
                )
                .await
                .context("RemoteDesktop.SelectDevices")?;
            answered(request.response(), "RemoteDesktop.SelectDevices")?;
            let cursor = cursor_mode(&screencast, cursor_metadata).await;
            select_monitor(&screencast, &session, cursor, None).await?;
            // The clipboard has to be asked for before the session starts.
            let clipboard = match ClipboardPortal::with_connection(bus.0.clone()).await {
                Ok(portal) => portal
                    .request(&session, Default::default())
                    .await
                    .is_ok()
                    .then_some(portal),
                Err(_) => None,
            };
            let request = remote
                .start(&session, None, Default::default())
                .await
                .context("RemoteDesktop.Start")?;
            let started = answered(request.response(), "RemoteDesktop.Start")?;
            if !started
                .devices()
                .contains(DeviceType::KEYBOARD | DeviceType::POINTER)
            {
                return Err(Refused::NoRemoteInteraction);
            }
            let stream = stream_of(started.streams(), cursor)?;
            let pipewire = screencast
                .open_pipe_wire_remote(&session, Default::default())
                .await
                .context("ScreenCast.OpenPipeWireRemote")?;
            // A desktop that grants the session and then has no EIS to give is
            // not a refusal: the share stands, and the session may have another
            // way to give input.
            let eis = match remote.connect_to_eis(&session, Default::default()).await {
                Ok(eis) => Some(eis),
                Err(err) => {
                    eprintln!("skydive: RemoteDesktop.ConnectToEIS: {err}");
                    None
                }
            };
            let clipboard = match clipboard.filter(|_| started.is_clipboard_enabled()) {
                Some(portal) => Some(Clipboard::serve(portal, session.clone()).await?),
                None => None,
            };
            Ok((
                pipewire,
                stream,
                started.restore_token().map(str::to_string),
                eis,
                clipboard,
            ))
        })
        .await?;
    Ok(ScreenShare {
        pipewire,
        stream,
        eis,
        clipboard,
        restore_token,
        ended: Some(ended),
        _session: Box::new((held, remote, screencast)),
    })
}

enum Ask {
    /// Make this text the selection; the previous one is kept first.
    Offer {
        text: String,
        done: std::sync::mpsc::Sender<Result<(), String>>,
    },
    /// Give back the selection kept by the first offer.
    Restore {
        done: std::sync::mpsc::Sender<Result<(), String>>,
    },
}

/// How long the first offer waits for the desktop's own reads of a new
/// selection: mutter's come within milliseconds.
const DESKTOP_READ_WAIT: Duration = Duration::from_millis(200);
/// The most of a previous selection that is kept to give back.
const KEPT_SELECTION: usize = 8 << 20;
/// How long a paste may take to read what it asked for. Under the three
/// seconds the hands give the clipboard task to answer.
const PASTE_WAIT: Duration = Duration::from_secs(2);
/// Mime types that ask clipboard managers not to keep the text in their
/// history (Klipper, and those that follow it).
const SECRET_HINT: &str = "x-kde-passwordManagerHint";

/// The portal session's clipboard: how text the layout cannot type gets in
/// where the compositor has no `ei_text`. One task owns the offered text
/// and answers the paste requests; this is the handle to it.
///
/// What was on the clipboard before is read on the first offer and given
/// back by `restore`, under every type the desktop said it had. Only those
/// are read: xdg-desktop-portal-gnome crashes on a read from an empty
/// clipboard.
pub struct Clipboard {
    asks: mpsc::UnboundedSender<Ask>,
    /// How many times the offered text was read: a paste happened.
    reads: Arc<std::sync::atomic::AtomicU64>,
    /// How many times the desktop reads a new selection by itself, learnt
    /// on the first offer.
    desktop_reads: std::sync::Mutex<Option<u64>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Everything a pipe from the portal has, within a second and a size.
async fn read_pipe(fd: OwnedFd) -> Option<Vec<u8>> {
    let read = tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::from(fd)
            .take(KEPT_SELECTION as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()
            .filter(|_| bytes.len() <= KEPT_SELECTION)
            .map(|_| bytes)
    });
    tokio::time::timeout(Duration::from_secs(1), read)
        .await
        .ok()?
        .ok()?
}

/// All of `bytes` into a pipe from the portal; false when its reader went
/// away or did not take them `within` the time. Never blocks the thread:
/// the core runs on it, and a reader may be slow or stuck.
async fn write_pipe(fd: OwnedFd, bytes: &[u8], within: Duration) -> bool {
    let write = async { pipe::Sender::from_owned_fd(fd)?.write_all(bytes).await };
    matches!(tokio::time::timeout(within, write).await, Ok(Ok(())))
}

/// The desktop's word on a new selection: its types, and whether it is
/// this session's.
#[derive(Debug, PartialEq)]
struct Owner {
    types: Vec<String>,
    own: bool,
}

impl Owner {
    /// From `SelectionOwnerChanged`'s options. xdg-desktop-portal-gnome
    /// passes mutter's `mime_types` on as it has them, `(as)` where the
    /// portal's interface has `as`: both are read.
    fn read(options: &HashMap<String, OwnedVariant>) -> Self {
        let strings = |value: &Variant<'_>| -> Option<Vec<String>> {
            match value {
                Variant::Array(array) => array
                    .iter()
                    .map(|item| match item {
                        Variant::Str(text) => Some(text.to_string()),
                        _ => None,
                    })
                    .collect(),
                _ => None,
            }
        };
        let types = options.get("mime_types").and_then(|value| match &**value {
            Variant::Structure(tuple) => tuple.fields().first().and_then(strings),
            value => strings(value),
        });
        let own = options
            .get("session_is_owner")
            .and_then(|value| bool::try_from(&**value).ok());
        Self {
            types: types.unwrap_or_default(),
            own: own.unwrap_or(false),
        }
    }
}

/// What the desktop says about this session's selection: its owner
/// changed, and something pastes. Read here rather than through ashpd,
/// which drops a `SelectionOwnerChanged` whose `mime_types` is GNOME's
/// `(as)`. The portal sends both to the session's owner only.
async fn desktop_says(
    connection: &zbus::Connection,
) -> zbus::Result<impl futures_util::Stream<Item = Desktop> + use<>> {
    let proxy = zbus::Proxy::new(
        connection,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Clipboard",
    )
    .await?;
    let owners = proxy
        .receive_signal("SelectionOwnerChanged")
        .await?
        .filter_map(|message| async move {
            let (_, options) = message
                .body()
                .deserialize::<(OwnedObjectPath, HashMap<String, OwnedVariant>)>()
                .ok()?;
            Some(Desktop::Owner(Owner::read(&options)))
        });
    let transfers =
        proxy
            .receive_signal("SelectionTransfer")
            .await?
            .filter_map(|message| async move {
                let (_, mime, serial) = message
                    .body()
                    .deserialize::<(OwnedObjectPath, String, u32)>()
                    .ok()?;
                Some(Desktop::Transfer(mime, serial))
            });
    Ok(futures_util::stream::select(owners, transfers))
}

/// What the desktop says about the selection.
enum Desktop {
    Owner(Owner),
    /// Something pastes: the type it wants and the transfer's serial.
    Transfer(String, u32),
}

/// The selection as the clipboard task has it.
struct Selection {
    portal: ClipboardPortal,
    session: Arc<Session<RemoteDesktop>>,
    /// What is on offer: the text, or the selection given back.
    offered: Vec<(String, Vec<u8>)>,
    /// The selection's types as the desktop last said, and whether they
    /// are this session's own.
    types: Vec<String>,
    own: bool,
    /// An offer's answer, given once the desktop says the selection is
    /// this session's: a paste before that gets the old one.
    taking: Option<std::sync::mpsc::Sender<Result<(), String>>>,
    /// How many times the offered text was read.
    reads: Arc<std::sync::atomic::AtomicU64>,
}

impl Selection {
    /// What the selection has, under every type the desktop said it has;
    /// nothing when it is this session's own.
    async fn read(&self) -> Vec<(String, Vec<u8>)> {
        let mut saved = Vec::new();
        if !self.own {
            for mime in &self.types {
                if let Ok(fd) = self.portal.selection_read(&self.session, mime).await
                    && let Some(bytes) = read_pipe(fd.into()).await
                {
                    saved.push((mime.clone(), bytes));
                }
            }
        }
        saved
    }

    /// Make `offered` the selection.
    async fn set(&mut self, offered: Vec<(String, Vec<u8>)>) -> Result<(), String> {
        self.offered = offered;
        let mimes: Vec<&str> = self.offered.iter().map(|(m, _)| m.as_str()).collect();
        self.portal
            .set_selection(
                &self.session,
                SetSelectionOptions::default().set_mime_types(&mimes),
            )
            .await
            .map_err(|err| format!("Clipboard.SetSelection: {err}"))
    }

    async fn on(&mut self, event: Desktop) {
        match event {
            Desktop::Owner(owner) => {
                self.types = owner.types;
                self.own = owner.own;
                if self.own
                    && let Some(done) = self.taking.take()
                {
                    let _ = done.send(Ok(()));
                }
            }
            Desktop::Transfer(mime, serial) => {
                let bytes = self
                    .offered
                    .iter()
                    .find(|(m, _)| *m == mime)
                    .map(|(_, b)| b.clone());
                let written = match (
                    bytes,
                    self.portal.selection_write(&self.session, serial).await,
                ) {
                    (Some(bytes), Ok(fd)) => write_pipe(fd.into(), &bytes, PASTE_WAIT).await,
                    _ => false,
                };
                let _ = self
                    .portal
                    .selection_write_done(&self.session, serial, written)
                    .await;
                if written && mime != SECRET_HINT {
                    self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            }
        }
    }
}

impl Clipboard {
    /// Subscribed before returning, so no paste request is missed.
    async fn serve(portal: ClipboardPortal, session: Arc<Session<RemoteDesktop>>) -> Result<Self> {
        let (asks, mut asked) = mpsc::unbounded_channel::<Ask>();
        let reads = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (subscribed, ready) = oneshot::channel();
        let connection = portal.connection().clone();
        let mut selection = Selection {
            portal,
            session,
            offered: Vec::new(),
            types: Vec::new(),
            own: false,
            taking: None,
            reads: reads.clone(),
        };
        let task = tokio::spawn(async move {
            let events = match desktop_says(&connection).await {
                Ok(events) => {
                    let _ = subscribed.send(Ok(()));
                    events
                }
                Err(err) => {
                    let _ = subscribed.send(Err(err));
                    return;
                }
            };
            let mut events = std::pin::pin!(events);
            let mut kept: Option<Vec<(String, Vec<u8>)>> = None;
            loop {
                tokio::select! {
                    ask = asked.recv() => match ask {
                        None => return,
                        Some(Ask::Offer { text, done }) => {
                            if kept.is_none() {
                                kept = Some(selection.read().await);
                            }
                            let offered = TEXT_MIME_TYPES
                                .iter()
                                .map(|mime| (mime.to_string(), text.as_bytes().to_vec()))
                                .chain([(SECRET_HINT.to_string(), b"secret".to_vec())])
                                .collect();
                            match selection.set(offered).await {
                                Ok(()) => {
                                    selection.own = false;
                                    selection.taking = Some(done);
                                }
                                Err(err) => {
                                    let _ = done.send(Err(err));
                                }
                            }
                        }
                        Some(Ask::Restore { done }) => {
                            let result = match kept.take() {
                                Some(saved) if !saved.is_empty() => selection.set(saved).await,
                                _ => Ok(()),
                            };
                            let _ = done.send(result);
                        }
                    },
                    event = events.next() => match event {
                        Some(event) => selection.on(event).await,
                        None => return,
                    },
                }
            }
        });
        ready
            .await
            .map_err(|_| anyhow!("the clipboard task ended"))?
            .context("the Clipboard portal's signals")?;
        Ok(Self {
            asks,
            reads,
            desktop_reads: std::sync::Mutex::new(None),
            task,
        })
    }

    fn ask(
        &self,
        make: impl FnOnce(std::sync::mpsc::Sender<Result<(), String>>) -> Ask,
    ) -> Result<()> {
        let (done, answer) = std::sync::mpsc::channel();
        self.asks
            .send(make(done))
            .map_err(|_| anyhow!("the portal session is gone"))?;
        answer
            .recv_timeout(Duration::from_secs(3))
            .map_err(|_| anyhow!("the desktop did not answer about the clipboard"))?
            .map_err(|err| anyhow!(err))
    }

    /// Offer `text` as the selection and wait until the desktop says the
    /// selection is this session's; it fetches the text when something
    /// pastes. The first offer keeps what was there for `restore`. Returns
    /// the count of `reads` at which a paste has read the text: a desktop
    /// may read every new selection by itself first (mutter keeps a copy
    /// of it), which is no paste. How many it reads is learnt on the first
    /// offer, by waiting `DESKTOP_READ_WAIT` for them before any paste.
    /// Called from the hands' thread.
    pub fn offer(&self, text: &str) -> Result<u64> {
        let before = self.reads();
        let text = text.to_owned();
        self.ask(|done| Ask::Offer { text, done })?;
        let mut learnt = self
            .desktop_reads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let desktop_reads = *learnt.get_or_insert_with(|| {
            let deadline = std::time::Instant::now() + DESKTOP_READ_WAIT;
            while self.reads() == before && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            self.reads() - before
        });
        Ok(before + desktop_reads + 1)
    }

    /// How many times an offer was read so far.
    pub fn reads(&self) -> u64 {
        self.reads.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Put back what the clipboard had before the first offer.
    pub fn restore(&self) -> Result<()> {
        self.ask(|done| Ask::Restore { done })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(types: Variant<'static>, own: bool) -> HashMap<String, OwnedVariant> {
        HashMap::from([
            ("mime_types".to_string(), types.try_into().unwrap()),
            (
                "session_is_owner".to_string(),
                Variant::from(own).try_into().unwrap(),
            ),
        ])
    }

    /// More than a pipe holds, so that the write needs its reader.
    const LARGE: usize = 1 << 20;

    #[tokio::test]
    async fn a_paste_gets_more_than_a_pipe_holds() {
        let (mut reader, writer) = std::io::pipe().unwrap();
        let read = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut reader, &mut bytes).unwrap();
            bytes
        });
        let bytes = vec![7; LARGE];
        assert!(write_pipe(writer.into(), &bytes, Duration::from_secs(30)).await);
        assert!(read.join().unwrap() == bytes);
    }

    #[tokio::test]
    async fn a_paste_nobody_reads_is_given_up_and_holds_nothing_else_up() {
        let (_reader, writer) = std::io::pipe().unwrap();
        let bytes = vec![7; LARGE];
        let write = write_pipe(writer.into(), &bytes, Duration::from_millis(200));
        let mut write = std::pin::pin!(write);
        // Another task of the same thread gets its turn first.
        tokio::select! {
            biased;
            _ = &mut write => panic!("the write ended with nobody reading"),
            _ = tokio::task::yield_now() => {}
        }
        assert!(!write.await);
    }

    #[test]
    fn a_new_selection_is_read_in_the_portals_shape_and_in_gnomes() {
        let types = vec!["text/plain".to_string(), "UTF8_STRING".to_string()];
        let wanted = Owner {
            types: types.clone(),
            own: true,
        };
        // The interface's `as` (KDE).
        assert_eq!(
            Owner::read(&options(Variant::from(types.clone()), true)),
            wanted
        );
        // mutter's `(as)`, as xdg-desktop-portal-gnome passes it on.
        assert_eq!(Owner::read(&options(Variant::from((types,)), true)), wanted);
        // No selection: no types, nobody's.
        assert_eq!(
            Owner::read(&HashMap::new()),
            Owner {
                types: Vec::new(),
                own: false
            }
        );
    }
}
