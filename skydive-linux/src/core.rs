//! The core: the one place where the helper's state changes.
//!
//! One thread with a single-threaded runtime. Everything that happens
//! arrives as an `Event` on one channel: a line from the CLI, a line from
//! ChatGPT, something the user did on a surface, something a session's
//! pipeline, hands or tasks have to say. The core handles one at a time,
//! and then publishes what the surfaces should show. Between events it
//! sleeps: until the next one, or until the nearest deadline.
//!
//! While the composer is open and no session runs, the core keeps a held
//! session ready (macOS's instant connect): made when the composer opens
//! and again shortly after each session ends, taken up by the next request
//! or voice, and dropped when the composer hides, the desktop locks or
//! sleeps, Skydive quits, or a setting the offer carries changes. It has a
//! state of its own that nobody sees; a held session that fails goes
//! without a word.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use crate::config::{self, Change, Settings};
use crate::desktop::exclude;
use crate::desktop::lock::{self, Locker, Watched};
use crate::desktop::shortcuts::{self, Desk, Shortcut};
use crate::desktop::{Bus, Rect, Route, Surfaces, Survey, survey};
use crate::issue;
use crate::media;
use crate::memory::Ending;
use crate::server::Backend;
use crate::session::{Outcome, Post, Session, SessionEvent, Start};
use crate::sockets::{self, FromChatGpt, Request, Seat};
use crate::state::{DebugKind, Dismiss, HISTORY_KEPT, Phase, Snapshot, State};
use crate::takeover::Control;
use crate::ui::UiAction;

/// How long after a session ends the next one is held ready, as macOS
/// does.
const HOLD_AFTER: Duration = Duration::from_millis(350);

/// Why a session stops, in macOS's words where it has them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StopReason {
    /// Skydive's stop shortcut, or the `stop` command a desktop binds.
    Shortcut,
    Composer,
    /// The sidebar button in ChatGPT.
    ChatGpt,
    /// Nobody watching and nothing to do.
    Hidden,
    Sleep,
    Quit,
}

impl StopReason {
    fn words(self) -> &'static str {
        match self {
            StopReason::Shortcut => "Stop shortcut pressed",
            StopReason::Composer => "Stopped from composer",
            StopReason::ChatGpt => "Stopped from ChatGPT",
            StopReason::Hidden => "Composer hidden",
            StopReason::Sleep => "System going to sleep",
            StopReason::Quit => "Skydive quit",
        }
    }
}

/// The composer's recall, kept between runs.
mod kept {
    use crate::config::state_dir;

    pub fn history() -> Vec<String> {
        std::fs::read_to_string(state_dir().join("history.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn keep_history(history: &[String]) {
        let path = state_dir().join("history.json");
        let text = serde_json::json!(history).to_string();
        if let Err(err) =
            std::fs::create_dir_all(state_dir()).and_then(|()| std::fs::write(&path, text))
        {
            eprintln!("skydive: {}: {err}", path.display());
        }
    }
}

pub enum Event {
    Request(Request),
    /// From the connection to ChatGPT with this number.
    ChatGpt(u64, FromChatGpt),
    Ui(UiAction),
    /// From the session with this number.
    Session(u64, SessionEvent),
    /// xdg-desktop-portal appeared on the bus (true) or left it.
    PortalOwner(bool),
    /// One of Skydive's global shortcuts was pressed.
    Shortcut(Shortcut),
    /// What the desktop does with Skydive's global shortcuts.
    Shortcuts(Desk),
    /// The desktop locked or unlocked, or goes to sleep.
    Watched(Watched),
    /// The surfaces are gone (the display connection died), or the
    /// process was asked to end (SIGTERM).
    Quit,
}

/// The connection to ChatGPT's settings socket.
struct ChatGpt {
    id: u64,
    lines: mpsc::UnboundedSender<String>,
    /// ChatGPT started this helper, and the helper goes away with it.
    owner: bool,
}

/// What the main thread holds of the core.
pub struct Handle {
    pub events: mpsc::UnboundedSender<Event>,
    pub snapshots: watch::Receiver<Arc<Snapshot>>,
    /// What to make the surfaces of, once the desktop has been looked at
    /// and has something; closed if the helper leaves before that.
    pub surfaces: std::sync::mpsc::Receiver<Surfaces>,
    pub thread: std::thread::JoinHandle<()>,
}

/// A session made ahead of a request, with the state it shows to nobody.
struct Standby {
    id: u64,
    session: Session,
    state: State,
}

struct Core {
    events: mpsc::UnboundedReceiver<Event>,
    sender: mpsc::UnboundedSender<Event>,
    snapshots: watch::Sender<Arc<Snapshot>>,
    surfaces: Option<std::sync::mpsc::Sender<Surfaces>>,
    bus: Option<Bus>,
    settings: Settings,
    state: State,
    session: Option<Session>,
    standby: Option<Standby>,
    /// When the next held session is to be made.
    hold_at: Option<Instant>,
    /// The composer was open at the last settle.
    was_open: bool,
    /// Where the surfaces last put the pills.
    pills: Option<Vec<Rect>>,
    /// The account's model (`dot_id`), asked once per run.
    dot: Option<Option<String>>,
    sessions: u64,
    chatgpt: Option<ChatGpt>,
    connections: u64,
    /// The launcher state ChatGPT was last told.
    launcher: String,
    /// Who says the desktop is locked.
    lockers: Vec<Locker>,
    /// The desktop leaves Skydive's surfaces out of captures.
    own_hidden: bool,
    /// Asks the shortcuts portal for its dialog.
    configure: Option<mpsc::UnboundedSender<()>>,
    /// The next session offers without `dot_id` (Try Default).
    default_model: bool,
    leaving: bool,
}

/// Start the core on its own thread. `first` is the CLI line this process
/// was started for, `chatgpt` the settings socket it was started with.
pub fn start(seat: Seat, first: Option<String>, chatgpt: Option<(String, String)>) -> Handle {
    let (sender, events) = mpsc::unbounded_channel();
    let settings = Settings::load();
    let state = State {
        debug: settings.debug_overlay,
        history: kept::history(),
        ..State::default()
    };
    let (snapshots, shown) = watch::channel(Arc::new(state.snapshot(Instant::now())));
    let (surfaces, wanted) = std::sync::mpsc::channel();
    let core = Core {
        events,
        sender: sender.clone(),
        snapshots,
        surfaces: Some(surfaces),
        bus: None,
        settings,
        state,
        session: None,
        standby: None,
        hold_at: None,
        was_open: false,
        pills: None,
        dot: None,
        sessions: 0,
        chatgpt: None,
        connections: 0,
        launcher: String::new(),
        lockers: Vec::new(),
        own_hidden: false,
        configure: None,
        default_model: false,
        leaving: false,
    };
    let thread = std::thread::Builder::new()
        .name("skydive-core".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime for the core");
            tokio::task::LocalSet::new().block_on(&runtime, core.run(seat, first, chatgpt));
        })
        .expect("the core's thread");
    Handle {
        events: sender,
        snapshots: shown,
        surfaces: wanted,
        thread,
    }
}

impl Core {
    async fn run(mut self, seat: Seat, first: Option<String>, chatgpt: Option<(String, String)>) {
        if let Err(err) = media::init() {
            eprintln!("skydive: {err:#}");
        }
        match seat.listener() {
            Ok(listener) => {
                let sender = self.sender.clone();
                tokio::task::spawn_local(sockets::serve(listener, move |request| {
                    let _ = sender.send(Event::Request(request));
                }));
            }
            Err(err) => eprintln!("skydive: the control socket: {err:#}"),
        }
        if let Some((path, token)) = chatgpt {
            self.attach(path, token, true);
        }
        // ChatGPT quits the helper with SIGTERM: the session says goodbye
        // and lets go of what it holds first.
        let sender = self.sender.clone();
        tokio::task::spawn_local(async move {
            use tokio::signal::unix::{SignalKind, signal};
            if let Ok(mut terminate) = signal(SignalKind::terminate()) {
                terminate.recv().await;
                let _ = sender.send(Event::Quit);
            }
        });
        self.look().await;
        self.watch_desktop();
        if let Some(bus) = &self.bus {
            match exclude::hide_from_capture(bus).await {
                Ok(hidden) => self.own_hidden = hidden,
                Err(err) => eprintln!("skydive: hiding Skydive from captures: {err:#}"),
            }
        }
        if let Some(line) = first {
            self.request(&line).await;
        }
        self.settle();

        while !(self.leaving && self.session.is_none()) {
            let now = Instant::now();
            let deadline = [
                self.session.as_ref().and_then(Session::deadline),
                self.standby
                    .as_ref()
                    .and_then(|standby| standby.session.deadline()),
                self.hold_at,
                self.state.next_change(now),
            ]
            .into_iter()
            .flatten()
            .min();
            let event = tokio::select! {
                event = self.events.recv() => event,
                _ = tokio::time::sleep_until(deadline.unwrap_or(now).into()), if deadline.is_some() => None,
            };
            match event {
                Some(event) => self.handle(event).await,
                None => self.clock(),
            }
            self.settle();
        }
        drop(seat);
    }

    /// The session bus, and on it: who Skydive is to the portal, and a
    /// watch on the portal's comings and goings.
    async fn connect_bus(&mut self) {
        let bus = match Bus::session().await {
            Ok(bus) => bus,
            Err(err) => return eprintln!("skydive: {err:#}"),
        };
        if let Err(err) = bus.register().await {
            eprintln!("skydive: the portal does not know this application by name: {err:#}");
        }
        let (watched, sender) = (bus.clone(), self.sender.clone());
        tokio::task::spawn_local(async move {
            let Ok(owners) = watched.portal_owners().await else {
                return;
            };
            let mut owners = std::pin::pin!(owners);
            while let Some(up) = owners.next().await {
                if sender.send(Event::PortalOwner(up)).is_err() {
                    return;
                }
            }
        });
        self.bus = Some(bus);
    }

    /// Skydive's global shortcuts, and the lock and sleep of the desktop.
    fn watch_desktop(&mut self) {
        let Some(bus) = self.bus.clone() else {
            return;
        };
        let (bound, pressed) = (self.sender.clone(), self.sender.clone());
        let shortcut_bus = bus.clone();
        let (configure, asked) = mpsc::unbounded_channel();
        self.configure = Some(configure);
        tokio::task::spawn_local(async move {
            let served = shortcuts::serve(
                shortcut_bus,
                asked,
                move |desk| {
                    let _ = bound.send(Event::Shortcuts(desk));
                },
                move |shortcut| {
                    let _ = pressed.send(Event::Shortcut(shortcut));
                },
            )
            .await;
            // Where the desktop has no such portal, the CLI is bound.
            if let Err(err) = served {
                eprintln!("skydive: global shortcuts: {err:#}");
            }
        });
        let watched = self.sender.clone();
        tokio::task::spawn_local(lock::serve(bus.connection().clone(), move |what| {
            let _ = watched.send(Event::Watched(what));
        }));
    }

    /// Look at the desktop, now. What is found is what the surfaces are
    /// made of and what the user is told; a session looks again for itself.
    async fn look(&mut self) -> Survey {
        if self.bus.is_none() {
            self.connect_bus().await;
        }
        let survey = survey(self.bus.as_ref()).await;
        self.state.surfaces = survey.surfaces();
        self.state.unsupported = survey.plan().err().map(|unsupported| unsupported.reason);
        if let Some(surfaces) = self.state.surfaces
            && let Some(wanted) = self.surfaces.take()
        {
            let _ = wanted.send(surfaces);
        }
        survey
    }

    async fn handle(&mut self, event: Event) {
        match event {
            Event::Request(request) => {
                let answer = self.request(&request.line).await;
                request.reply.send(&answer).await;
            }
            Event::ChatGpt(id, message) => {
                if self.chatgpt.as_ref().is_some_and(|link| link.id == id) {
                    self.chatgpt_says(message).await;
                }
            }
            Event::Ui(action) => self.ui(action).await,
            Event::Session(id, event) => {
                if let SessionEvent::Dot(dot) = &event {
                    self.dot = Some(dot.clone());
                }
                if let Some(standby) = self.standby.as_mut().filter(|standby| standby.id == id) {
                    if let Some(outcome) = standby.session.handle(event, &mut standby.state) {
                        self.drop_standby(outcome);
                    }
                } else if self.sessions == id
                    && let Some(session) = &mut self.session
                    && let Some(outcome) = session.handle(event, &mut self.state)
                {
                    self.ended(outcome);
                }
            }
            Event::PortalOwner(up) => {
                self.drop_standby(Ok(()));
                if let Some(outcome) = self.session.as_mut().and_then(Session::portal_changed) {
                    self.ended(outcome);
                }
                // A new portal has not heard of this connection.
                if up && let Some(bus) = &self.bus {
                    let _ = bus.register().await;
                }
            }
            Event::Shortcut(shortcut) => {
                // The keys of a shortcut are seat input: not the user
                // taking the desktop back.
                self.with_session(Session::excuse);
                match shortcut {
                    Shortcut::Open => self.toggle(None).await,
                    Shortcut::Stop => self.stop(StopReason::Shortcut),
                    Shortcut::Pause => self.with_session(Session::toggle_pause),
                    Shortcut::Continue => self.with_session(Session::go),
                }
            }
            Event::Shortcuts(desk) => {
                let keys = |shortcut| desk.keys(shortcut).map(str::to_string);
                self.state.continue_keys = keys(Shortcut::Continue);
                self.state.stop_keys = keys(Shortcut::Stop);
                self.state.pause_keys = keys(Shortcut::Pause);
                self.settings.shortcuts = desk;
            }
            Event::Watched(Watched::Sleep(true)) => {
                self.state
                    .log
                    .add(DebugKind::Session, "the system goes to sleep");
                self.drop_standby(Ok(()));
                self.stop(StopReason::Sleep);
            }
            Event::Watched(Watched::Sleep(false)) => {}
            Event::Watched(Watched::Locked(locker, locked)) => {
                self.lockers.retain(|other| *other != locker);
                if locked {
                    self.lockers.push(locker);
                }
                self.state.locked = !self.lockers.is_empty();
            }
            Event::Quit => self.leave(),
        }
    }

    /// What the user wants of the session under way, if there is one.
    fn with_session(&mut self, wish: fn(&mut Session, &mut State) -> Option<Outcome>) {
        if let Some(session) = &mut self.session
            && let Some(outcome) = wish(session, &mut self.state)
        {
            self.ended(outcome);
        }
    }

    /// A deadline passed.
    fn clock(&mut self) {
        let now = Instant::now();
        if let Some(session) = &mut self.session
            && session.deadline().is_some_and(|deadline| deadline <= now)
            && let Some(outcome) = session.timeout(&mut self.state)
        {
            self.ended(outcome);
        }
        if let Some(standby) = &mut self.standby
            && standby
                .session
                .deadline()
                .is_some_and(|deadline| deadline <= now)
            && let Some(outcome) = standby.session.timeout(&mut standby.state)
        {
            self.drop_standby(outcome);
        }
    }

    /// Keep a held session ready while the composer is open and nothing
    /// runs; let it go when that is over.
    fn hold(&mut self) {
        let wanted = self.state.open
            && self.session.is_none()
            && !self.state.locked
            && !self.leaving
            && self.state.unsupported.is_none();
        if !wanted {
            self.hold_at = None;
            self.drop_standby(Ok(()));
        } else if self.state.open && !self.was_open {
            self.hold_at = Some(Instant::now());
        }
        self.was_open = self.state.open;
        let due = self.hold_at.is_some_and(|at| at <= Instant::now());
        if due && wanted && self.standby.is_none() {
            self.hold_at = None;
            self.sessions += 1;
            let id = self.sessions;
            let mut state = State::default();
            let session = Session::start(self.start(id, None, true), &mut state);
            self.standby = Some(Standby { id, session, state });
        }
    }

    /// The held session is over or no longer wanted: dropped without a
    /// word to the user.
    fn drop_standby(&mut self, outcome: Outcome) {
        let Some(standby) = self.standby.take() else {
            return;
        };
        drop(standby.session);
        if let Err(failure) = outcome {
            eprintln!(
                "skydive: the held session: {}: {:#}",
                failure.issue.title, failure.cause
            );
        }
    }

    /// After every event: what follows from the new state, and telling the
    /// surfaces and ChatGPT about it.
    fn settle(&mut self) {
        self.hold();
        // The composer's keyboard and the lock pause the model.
        if let Some(session) = &mut self.session
            && let Some(outcome) = session.composer_focus(self.state.focused, &mut self.state)
        {
            self.ended(outcome);
        }
        if let Some(session) = &mut self.session
            && let Some(outcome) = session.set_locked(self.state.locked, &mut self.state)
        {
            self.ended(outcome);
        }
        if let Some(session) = &mut self.session {
            // Nothing to do and nobody watching.
            if !self.state.open
                && self.state.phase == Phase::Ready
                && !self.state.voice
                && let Some(outcome) = session.stop(StopReason::Hidden.words(), &mut self.state)
            {
                self.ended(outcome);
            }
        }
        let snapshot = self.state.snapshot(Instant::now());
        self.snapshots.send_if_modified(|shown| {
            let changed = **shown != snapshot;
            if changed {
                *shown = Arc::new(snapshot);
            }
            changed
        });
        let launcher = json!({
            "sequence": -1,
            "visible": self.state.open,
            "working": self.state.busy(),
            "settingsReady": true,
            "canReopen": true,
        })
        .to_string();
        if launcher != self.launcher && self.tell_chatgpt(&launcher) {
            self.launcher = launcher;
        }
    }

    fn tell_chatgpt(&self, line: &str) -> bool {
        self.chatgpt
            .as_ref()
            .is_some_and(|link| link.lines.send(line.to_string()).is_ok())
    }

    /// Connect to ChatGPT's settings socket.
    fn attach(&mut self, path: String, token: String, owner: bool) {
        self.connections += 1;
        let id = self.connections;
        let (lines, outgoing) = mpsc::unbounded_channel();
        let sender = self.sender.clone();
        tokio::task::spawn_local(sockets::chatgpt(path, token, outgoing, move |message| {
            let _ = sender.send(Event::ChatGpt(id, message));
        }));
        self.chatgpt = Some(ChatGpt { id, lines, owner });
        self.launcher.clear();
    }

    async fn chatgpt_says(&mut self, message: FromChatGpt) {
        match message {
            FromChatGpt::Line(request, reply) => {
                let _ = reply.send(self.settings_request(&request).await);
            }
            FromChatGpt::Gone { connected } => {
                let owner = self.chatgpt.take().is_some_and(|link| link.owner);
                if owner && connected {
                    self.leave();
                }
            }
        }
    }

    /// One line of the settings protocol. Lines with a sequence above zero
    /// are requests and get the settings back; the others are the
    /// launcher's verbs and get nothing.
    async fn settings_request(&mut self, request: &Value) -> Option<Value> {
        let sequence = request["sequence"].as_i64()?;
        if sequence <= 0 {
            let asked = |verb: &str| request[verb].as_bool() == Some(true);
            if asked("stop") {
                self.stop(StopReason::ChatGpt);
            } else if asked("open") {
                self.open(None).await;
            } else if asked("toggle") {
                self.toggle(None).await;
            } else if asked("hide") {
                self.hide();
            }
            return None;
        }
        let failed = |err: anyhow::Error| json!({ "sequence": sequence, "error": err.to_string() });
        if let Some(id) = request["id"].as_str() {
            let value = match &request["value"] {
                Value::String(text) => text.clone(),
                Value::Bool(flag) => flag.to_string(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            // What the held session offered may no longer hold.
            self.drop_standby(Ok(()));
            match self.settings.apply(id, &value) {
                Ok(Change::Setting) => {
                    if let Err(err) = self.settings.save() {
                        return Some(failed(err));
                    }
                    if let Some(session) = &mut self.session {
                        session.set_pace(self.settings.pace());
                    }
                    self.state.debug = self.settings.debug_overlay;
                }
                Ok(Change::ForgetScreenShare) => {
                    config::restore::forget(Route::Portal);
                    config::restore::forget(Route::Wlr);
                }
                // As on macOS, not while a session holds the memory.
                Ok(Change::ResetMemory) if self.session.is_some() => {
                    return Some(failed(anyhow::anyhow!(
                        "Settings changed. Try again after the session ends."
                    )));
                }
                Ok(Change::ResetMemory) => {
                    if let Err(err) = crate::memory::store::reset_all(&crate::memory::root()) {
                        return Some(failed(err));
                    }
                    self.state.log.add(DebugKind::User, "memory reset");
                }
                Ok(Change::ConfigureShortcuts) => {
                    if let Some(configure) = &self.configure {
                        let _ = configure.send(());
                    }
                }
                Err(err) => return Some(failed(err)),
            }
        } else if request["refresh"].as_bool() == Some(true) {
            self.settings = Settings {
                shortcuts: self.settings.shortcuts.clone(),
                ..Settings::load()
            };
            self.state.debug = self.settings.debug_overlay;
        }
        Some(json!({ "sequence": sequence, "sections": self.settings.sections() }))
    }

    /// One line from the CLI.
    async fn request(&mut self, line: &str) -> String {
        let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
        let token = Some(rest).filter(|token| !token.is_empty());
        match verb {
            "toggle" => self.toggle(token).await,
            "open" => self.open(token).await,
            "hide" => self.hide(),
            "voice" => self.set_voice(!self.state.voice).await,
            "stop" => self.stop(StopReason::Shortcut),
            "pause" => self.with_session(Session::toggle_pause),
            "continue" => self.with_session(Session::go),
            "submit" => self.submit(rest).await,
            "settings" => {
                if !self.tell_chatgpt("open-settings") {
                    return format!(
                        "ChatGPT Community is not running; the settings file is {}",
                        config::config_dir().join("settings.json").display()
                    );
                }
            }
            "status" => {
                let survey = self.look().await;
                return self.status(&survey).to_string();
            }
            "quit" => self.leave(),
            // ChatGPT started while this helper was already up.
            "attach" => {
                if let Some((path, token)) = rest.rsplit_once(' ') {
                    self.attach(path.to_string(), token.to_string(), false);
                }
            }
            _ => return format!("unknown command {verb}"),
        }
        // What asked for Skydive is told when this desktop cannot have it.
        match self.state.unsupported {
            Some(reason) if matches!(verb, "toggle" | "open" | "voice" | "submit") => {
                format!("unsupported: {reason}")
            }
            _ => "ok".into(),
        }
    }

    fn status(&self, survey: &Survey) -> Value {
        let mut status = survey.report();
        status["helper"] = json!({
            "open": self.state.open,
            "focused": self.state.focused,
            "voice": self.state.voice,
            "phase": format!("{:?}", self.state.phase),
            "status": self.state.status(Instant::now()),
            "drawings": self.state.ink.len(),
            "display": [self.state.display.0, self.state.display.1],
            "issue": self.state.issue.as_ref().map(|issue| json!({
                "title": issue.title,
                "detail": issue.detail,
            })),
            "chatgpt": self.chatgpt.is_some(),
            "session": self.session.as_ref().map(Session::report),
            "held": self.standby.as_ref().map(|standby| standby.session.report()),
            // The debug panel's connection figures.
            "link": self.state.link.iter().map(|line| line.text.as_str()).collect::<Vec<_>>(),
        });
        status
    }

    async fn ui(&mut self, action: UiAction) {
        // A click or a key on Skydive's own surfaces is not the user
        // taking the desktop back.
        if !matches!(action, UiAction::Placed(_)) {
            self.with_session(Session::excuse);
        }
        match action {
            UiAction::Submit(text) => self.submit(&text).await,
            UiAction::Focus => self.open(None).await,
            UiAction::Unfocus => self.unfocus(),
            UiAction::Escape => self.escape(),
            UiAction::ToggleVoice => self.set_voice(!self.state.voice).await,
            UiAction::VoiceOff => self.set_voice(false).await,
            UiAction::Stop => self.stop(StopReason::Composer),
            UiAction::Hide => self.hide(),
            // As on macOS, the model is not told: it sees the next picture.
            UiAction::ClearDrawings => {
                self.state.log.add(DebugKind::User, "drawings cleared");
                self.clear_drawings();
            }
            // As on macOS, the model is not told: it sees the next picture.
            UiAction::Erase(ids) => {
                self.state.ink.remove(&ids);
                if self.state.ink.is_empty() && self.session.is_none() {
                    self.state.shared = None;
                }
            }
            UiAction::ToggleMute => {
                let muted = !self.state.muted;
                match &mut self.session {
                    Some(session) => session.set_muted(muted, &mut self.state),
                    None => self.state.muted = muted,
                }
            }
            UiAction::Dismiss(what) => match what {
                Dismiss::Issue => self.state.issue = None,
                Dismiss::Unsupported => self.hide(),
            },
            UiAction::Issue(action) => self.issue_action(action).await,
            UiAction::Placed(pills) => {
                self.pills = pills.clone();
                if let Some(session) = &mut self.session {
                    session.placed(pills);
                }
            }
            UiAction::Go => self.with_session(Session::go),
            UiAction::Pause => self.with_session(Session::pause),
            UiAction::CancelReview => self.with_session(Session::cancel_review),
        }
    }

    /// Show the composer and give it the keyboard; on a desktop Skydive
    /// cannot work on, show the reason instead.
    async fn open(&mut self, activation: Option<&str>) {
        self.look().await;
        self.state.activation = activation.map(Arc::from);
        let was_open = std::mem::replace(&mut self.state.open, true);
        if self.state.unsupported.is_some() {
            self.state.focused = false;
            return;
        }
        if self.settings.open_with_voice && !was_open && !self.state.voice {
            return self.voice(true);
        }
        self.state.focused = !self.state.voice;
    }

    fn hide(&mut self) {
        self.state.open = false;
        self.state.focused = false;
        if !self.state.live() {
            self.state.issue = None;
            self.clear_drawings();
        }
        if self.state.voice {
            self.voice(false);
        }
    }

    /// The `Open Skydive` shortcut: open, focus, or hide.
    async fn toggle(&mut self, activation: Option<&str>) {
        let state = &self.state;
        if state.open && (state.focused || state.voice || state.unsupported.is_some()) {
            self.hide();
        } else {
            self.open(activation).await;
        }
    }

    /// Leave the keyboard to the applications; the composer stays visible
    /// while a session runs.
    fn unfocus(&mut self) {
        self.state.focused = false;
        if !self.state.live() {
            self.state.open = false;
        }
    }

    /// Esc in the composer with nothing typed (Esc with a draft clears
    /// it): the keyboard goes back to the applications, and the model,
    /// paused while the composer had it, goes on. Esc never stops a task:
    /// stopping is the stop button and the stop shortcut, which say so.
    fn escape(&mut self) {
        self.unfocus();
    }

    /// A button of the composer's issue.
    async fn issue_action(&mut self, action: issue::Action) {
        let Some(issue) = self.state.issue.take() else {
            return;
        };
        match action {
            issue::Action::TryAgain | issue::Action::CheckAccess => {}
            issue::Action::TryDefault => {
                self.default_model = true;
                self.drop_standby(Ok(()));
            }
        }
        match (issue.unsent, &mut self.session) {
            (Some(text), Some(session)) => {
                if let Some(outcome) = session.submit(text, &mut self.state) {
                    self.ended(outcome);
                }
            }
            (Some(text), None) => self.submit(&text).await,
            (None, Some(_)) => {}
            (None, None) => {
                self.state.open = true;
                self.begin(None);
            }
        }
    }

    async fn set_voice(&mut self, on: bool) {
        if on {
            self.look().await;
            if self.state.unsupported.is_some() {
                self.state.open = true;
                self.state.focused = false;
                return;
            }
        }
        if self.state.voice != on {
            self.voice(on);
        }
    }

    /// Voice on brings the blossom and, if there is none, a session.
    fn voice(&mut self, on: bool) {
        self.state.voice = on;
        if on {
            self.state.open = true;
        }
        self.state.focused = self.state.open && !on;
        match &mut self.session {
            Some(session) => session.set_voice(on, &mut self.state),
            None if on => self.begin(None),
            None => {}
        }
    }

    async fn submit(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.look().await;
        self.state.open = true;
        self.state.focused = false;
        if self.state.unsupported.is_some() {
            return;
        }
        let history = &mut self.state.history;
        history.retain(|earlier| earlier != text);
        history.push(text.to_string());
        if history.len() > HISTORY_KEPT {
            history.remove(0);
        }
        kept::keep_history(history);
        match &mut self.session {
            Some(session) => {
                if let Some(outcome) = session.submit(text.to_string(), &mut self.state) {
                    self.ended(outcome);
                }
            }
            None => self.begin(Some(text.to_string())),
        }
    }

    /// A session for the request: the held one if there is one, else a
    /// new one.
    fn begin(&mut self, request: Option<String>) {
        if let Some(Standby {
            id,
            mut session,
            state: held,
        }) = self.standby.take()
        {
            // What the held session found becomes what is shown.
            self.state.log = held.log;
            self.state.link = held.link;
            self.state.shared = held.shared;
            self.state.display = held.display;
            self.state.using_credits = held.using_credits;
            self.state.keys = held.keys;
            session.placed(self.pills.clone());
            let outcome = session.consume(request, self.state.voice, &mut self.state);
            self.sessions = id;
            self.session = Some(session);
            if let Some(outcome) = outcome {
                self.ended(outcome);
            }
            return;
        }
        self.sessions += 1;
        let start = self.start(self.sessions, request, false);
        self.session = Some(Session::start(start, &mut self.state));
    }

    fn start(&mut self, id: u64, request: Option<String>, held: bool) -> Start {
        let sender = self.sender.clone();
        let post: Post = Arc::new(move |event| {
            let _ = sender.send(Event::Session(id, event));
        });
        let dot = if std::mem::take(&mut self.default_model) {
            Some(None)
        } else {
            self.dot.clone()
        };
        Start {
            id,
            bus: self.bus.clone(),
            request,
            voice: self.state.voice && !held,
            instructions: self.settings.instructions.clone(),
            pace: self.settings.pace(),
            record: self.settings.save_task_recordings,
            debug: self.settings.debug_overlay,
            own_hidden: self.own_hidden,
            dot,
            held,
            service: Arc::new(Backend),
            tuning: self.settings.tuning(),
            post,
        }
    }

    fn stop(&mut self, why: StopReason) {
        if let Some(outcome) = self
            .session
            .as_mut()
            .and_then(|session| session.stop(why.words(), &mut self.state))
        {
            self.ended(outcome);
        }
    }

    /// The session is over: end it, and show how it went. The next one is
    /// held ready shortly after.
    fn ended(&mut self, outcome: Outcome) {
        if let Some(session) = self.session.take() {
            session.end(if self.leaving {
                Ending::AppQuit
            } else {
                Ending::Paused
            });
        }
        self.hold_at = Some(Instant::now() + HOLD_AFTER);
        let state = &mut self.state;
        state.phase = Phase::Idle;
        match outcome {
            Ok(()) => state.log.add(DebugKind::Session, "session ended"),
            Err(failure) => {
                eprintln!(
                    "skydive: {}: {:#}{}",
                    failure.issue.title,
                    failure.cause,
                    failure
                        .issue
                        .technical
                        .as_deref()
                        .map(|text| format!(" ({text})"))
                        .unwrap_or_default()
                );
                state.log.add(
                    DebugKind::Session,
                    format!(
                        "session ended: {} ({:#})",
                        failure.issue.title, failure.cause
                    ),
                );
                state.open = true;
                state.fail(failure.issue);
            }
        }
        state.voice = false;
        state.muted = false;
        state.mic_level = 0.0;
        state.link.clear();
        state.keys = None;
        state.slow_connection = false;
        state.using_credits = false;
        state.blind = false;
        // A task that was just done keeps its title for the pill to say so.
        if state.finished.is_none() {
            state.title.clear();
        }
        state.thinking = false;
        state.resume_continues = false;
        state.review = None;
        state.control = Control::Model;
        state.safety_check = false;
        // The pointer's halo fades out where it was rather than vanish.
        state.rested = Some(Instant::now());
        state.user_pointer = None;
        state.focused = state.focused && state.open;
        // Drawings stay where they are until the user clears them or hides
        // Skydive.
        if state.ink.is_empty() {
            state.shared = None;
        }
    }

    fn clear_drawings(&mut self) {
        self.state.ink.clear();
        if self.session.is_none() {
            self.state.shared = None;
        }
    }

    /// Stop what runs and go.
    fn leave(&mut self) {
        self.leaving = true;
        self.drop_standby(Ok(()));
        self.stop(StopReason::Quit);
    }
}
