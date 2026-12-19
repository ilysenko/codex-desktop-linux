//! What the helper is doing, as the core keeps it, and what of it the
//! surfaces show.
//!
//! The core owns one `State` and is the only one to change it. After every
//! change it publishes a `Snapshot`: a value the surfaces can draw without
//! asking anybody anything. What moves by the clock (a countdown's bar, the
//! pointer's glide, a fade) goes in the snapshot as the times it runs
//! between, and the views draw it frame by frame: a snapshot changes only
//! when something happens.
//!
//! The status pill is calm by construction: during a turn its buttons are
//! the turn's two slots (Pause, Resume or Continue task; Stop) whatever
//! else it says, so a hand on its way to them never sees them change; its
//! words go in a slot of fixed width.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::desktop::{SharedOutput, Surfaces};
use crate::hands::Glide;
use crate::ink::{Ink, Scene};
use crate::input::KeyboardState;
use crate::issue::{self, Issue};
use crate::session::link::LinkLine;
use crate::takeover::Control;

/// How long a notice stays on the status pill.
const NOTICE: Duration = Duration::from_secs(6);
/// How long a finished task says so.
const DONE_SHOWN: Duration = Duration::from_secs(4);
/// How many requests the composer recalls.
pub const HISTORY_KEPT: usize = 50;
/// The user's control shows once it lasted this long: a takeover that a
/// Skydive control of theirs excuses a moment later (their shortcut, their
/// click on the pill) never shows.
const SHOW_CONTROL_AFTER: Duration = Duration::from_millis(250);
/// After a session the model's pointer stays this long and fades out over
/// `HALO_FADES`.
pub const HALO_STAYS: Duration = Duration::from_millis(1500);
pub const HALO_FADES: Duration = Duration::from_millis(1000);
/// How many lines the debug log keeps, and how many of them the panel shows.
const DEBUG_KEPT: usize = 200;
const DEBUG_SHOWN: usize = 18;

/// How far the start of a session has come, as far as the user sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The desktop's screen-sharing dialog is up (Linux's one step).
    Permission,
    Connecting,
    /// The connection was lost and is being made again for the same
    /// conversation.
    Reconnecting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// No session.
    Idle,
    Starting(Step),
    /// A session with no turn under way.
    Ready,
    /// A turn: the user asked and the server's task is not done.
    Working,
}

/// A click the model put up for review.
#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    /// The model's name for what the click does.
    pub action: String,
    pub from: Instant,
    pub until: Instant,
    /// The user's hand came: the countdown waits for their decision.
    pub frozen: bool,
}

/// What the user can wave away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dismiss {
    Issue,
    /// The reason Skydive does not work on this desktop.
    Unsupported,
}

/// A button on the status pill, besides the turn's slot and Stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Issue(issue::Action),
    Dismiss(Dismiss),
    Mute,
    Unmute,
    /// Where the overlay takes no clicks (GNOME) and the drawings' × with
    /// it, the drawings go from here.
    EraseDrawings,
    /// The review goes on now.
    ContinueReview,
    CancelReview,
}

impl Button {
    pub fn label(self) -> &'static str {
        match self {
            Button::Issue(action) => action.label(),
            Button::Dismiss(_) => "Dismiss",
            Button::Mute => "Mute",
            Button::Unmute => "Unmute",
            Button::EraseDrawings => "Erase drawings",
            Button::ContinueReview => "Continue now",
            Button::CancelReview => "Cancel",
        }
    }
}

/// The turn's own button: one slot, as wide as its widest label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnButton {
    /// The model waits until Resume, also while the user has control.
    Pause,
    /// The pause ends; the model goes on with what it was doing.
    Resume,
    /// The pause ends, and since it cut the model's work, the model is
    /// asked to go on with its task (it sees a request saying so).
    ContinueTask,
    /// Paused for a reason Resume does not end (the composer has the
    /// keyboard, the screen is locked): Pause, inert.
    Held,
}

impl TurnButton {
    pub const LABELS: [&'static str; 3] = ["Pause", "Resume", "Continue task"];

    pub fn label(self) -> &'static str {
        match self {
            TurnButton::Pause | TurnButton::Held => "Pause",
            TurnButton::Resume => "Resume",
            TurnButton::ContinueTask => "Continue task",
        }
    }
}

/// Who a line of the debug log is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugKind {
    /// The user: a request, a hand on the machine.
    User,
    /// A command of the model's.
    Model,
    /// Something else the server said.
    Server,
    /// The session's own progress.
    Session,
}

/// What became of a command of the model's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugMark {
    /// Given to the hands, or carried out by the session.
    Running,
    /// Its result: the status and the code.
    Ended(&'static str, Option<&'static str>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct DebugLine {
    /// Since the session began.
    pub seconds: f32,
    pub kind: DebugKind,
    pub text: String,
    /// The model's id of the command this line is.
    pub id: Option<String>,
    pub mark: Option<DebugMark>,
    /// The same line again, straight after itself.
    pub repeats: u32,
}

/// What the debug panel lists: the last session's messages, in words.
#[derive(Clone, Debug, PartialEq)]
pub struct DebugLog {
    lines: VecDeque<DebugLine>,
    since: Instant,
}

impl Default for DebugLog {
    fn default() -> Self {
        Self {
            lines: VecDeque::new(),
            since: Instant::now(),
        }
    }
}

impl DebugLog {
    /// A new session: the last one's lines go.
    pub fn restart(&mut self) {
        self.lines.clear();
        self.since = Instant::now();
    }

    pub fn add(&mut self, kind: DebugKind, text: impl Into<String>) {
        self.push(kind, text.into(), None, None);
    }

    /// A command of the model's, on its way.
    pub fn command(&mut self, id: &str, text: impl Into<String>) {
        self.push(
            DebugKind::Model,
            text.into(),
            Some(id.to_string()),
            Some(DebugMark::Running),
        );
    }

    /// What became of the command with this id.
    pub fn mark(&mut self, id: &str, mark: DebugMark) {
        if let Some(line) = self
            .lines
            .iter_mut()
            .rev()
            .find(|line| line.id.as_deref() == Some(id))
        {
            line.mark = Some(mark);
        }
    }

    fn push(&mut self, kind: DebugKind, text: String, id: Option<String>, mark: Option<DebugMark>) {
        if id.is_none()
            && let Some(last) = self.lines.back_mut()
            && last.id.is_none()
            && last.kind == kind
            && last.text == text
        {
            last.repeats += 1;
            return;
        }
        if self.lines.len() == DEBUG_KEPT {
            self.lines.pop_front();
        }
        self.lines.push_back(DebugLine {
            seconds: self.since.elapsed().as_secs_f32(),
            kind,
            text,
            id,
            mark,
            repeats: 1,
        });
    }

    /// The lines the panel has room for, the newest last.
    pub fn shown(&self) -> Vec<DebugLine> {
        let skip = self.lines.len().saturating_sub(DEBUG_SHOWN);
        self.lines.iter().skip(skip).cloned().collect()
    }

    pub fn lines(&self) -> impl Iterator<Item = &DebugLine> {
        self.lines.iter()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    /// What the last look at the desktop found to draw with, and why
    /// Skydive does not work here, if it does not.
    pub surfaces: Option<Surfaces>,
    pub unsupported: Option<&'static str>,
    pub open: bool,
    /// The composer has the keyboard.
    pub focused: bool,
    pub voice: bool,
    /// The microphone's level, as measured: the blossom smooths it.
    pub mic_level: f32,
    /// The microphone is muted; voice goes on.
    pub muted: bool,
    pub phase: Phase,
    /// The name of the task under way: the server's (its task's title,
    /// or `computer.label.updated`).
    pub title: String,
    /// The model is working out what to do: a turn, nothing of it
    /// running on the desktop, and its last word not to the user.
    pub thinking: bool,
    /// The task was done, at this time.
    pub finished: Option<Instant>,
    /// A pause cut the model's work and it has not acted since: going on
    /// asks it to continue its task.
    pub resume_continues: bool,
    /// What went wrong, until the user waves it away or tries again.
    pub issue: Option<Issue>,
    /// A passing remark ("Voice unavailable"), and when it goes.
    pub notice: Option<(String, Instant)>,
    pub safety_check: bool,
    pub review: Option<Review>,
    /// Who has the pointer and the keyboard.
    pub control: Control,
    /// The model's ink; it outlives the session until cleared.
    pub ink: Ink,
    /// Where the model's pointer is and goes, on the hands' clock.
    pub pointer: Option<Glide>,
    /// The session ended at this time: the pointer's halo fades out.
    pub rested: Option<Instant>,
    /// Where the shared screen last showed the pointer, in display points:
    /// the user's hand when the model rests. Known only while a session
    /// captures the screen.
    pub user_pointer: Option<(f32, f32)>,
    pub clicked: Option<Instant>,
    /// The output the session shares; the surfaces go there.
    pub shared: Option<SharedOutput>,
    /// Its logical size, in points.
    pub display: (f64, f64),
    /// The activation token of the last `toggle` or `open`.
    pub activation: Option<Arc<str>>,
    /// The developer debug panel is on.
    pub debug: bool,
    pub log: DebugLog,
    /// How the connection does, while a session has one.
    pub link: Vec<LinkLine>,
    /// What the model's keyboard holds and last told the compositor.
    pub keys: Option<KeyboardState>,
    /// The desktop is locked: the model is paused.
    pub locked: bool,
    /// The composer's recall, oldest first.
    pub history: Vec<String>,
    /// The keys bound to continuing, stopping and pausing, in words.
    pub continue_keys: Option<String>,
    pub stop_keys: Option<String>,
    pub pause_keys: Option<String>,
    /// The connection is too slow for the model to keep up.
    pub slow_connection: bool,
    /// Work goes on on credits.
    pub using_credits: bool,
    /// Nothing on this desktop shows Skydive the user's hand: only Pause
    /// stops the model.
    pub blind: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            surfaces: None,
            unsupported: None,
            open: false,
            focused: false,
            voice: false,
            mic_level: 0.0,
            muted: false,
            phase: Phase::Idle,
            title: String::new(),
            thinking: false,
            finished: None,
            resume_continues: false,
            issue: None,
            notice: None,
            safety_check: false,
            review: None,
            control: Control::Model,
            ink: Ink::default(),
            pointer: None,
            rested: None,
            user_pointer: None,
            clicked: None,
            shared: None,
            display: (1024.0, 640.0),
            activation: None,
            debug: false,
            log: DebugLog::default(),
            link: Vec::new(),
            keys: None,
            locked: false,
            history: Vec::new(),
            continue_keys: None,
            stop_keys: None,
            pause_keys: None,
            slow_connection: false,
            using_credits: false,
            blind: false,
        }
    }
}

/// What the composer is at the moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposerKind {
    /// Holds the keyboard; the user types.
    Focused,
    /// Visible, no keyboard; the model works.
    Passive,
    /// Voice mode.
    Blossom,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Composer {
    pub kind: ComposerKind,
    /// A session is starting or a turn is under way: there is something
    /// to stop.
    pub busy: bool,
    pub voice: bool,
    pub mic_level: f32,
    pub muted: bool,
    /// Earlier requests, oldest first, for Up and Down.
    pub history: Vec<String>,
    /// What the empty field says.
    pub placeholder: String,
}

/// How the pill's words are said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    /// The model is working it out: the words shimmer.
    Thinking,
    /// The user has the desktop, or a review waits for them.
    Waiting,
    Paused,
    /// The task is done.
    Done,
}

/// A wait that empties along the pill's foot, from `from` to `until`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub from: Instant,
    pub until: Instant,
}

impl Bar {
    /// What is left, from 1 to 0.
    pub fn left(&self, now: Instant) -> f32 {
        let whole = self
            .until
            .saturating_duration_since(self.from)
            .as_secs_f32();
        if whole <= 0.0 {
            return 0.0;
        }
        (self.until.saturating_duration_since(now).as_secs_f32() / whole).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StatusLine {
    pub text: String,
    pub tone: Tone,
    /// A remark beside the words, dimmer ("Slow connection").
    pub note: Option<String>,
    /// More words under the line: the pill becomes a card.
    pub detail: Option<String>,
    /// The turn's slot: present for the whole turn.
    pub turn: Option<TurnButton>,
    pub buttons: Vec<Button>,
    /// A stop button: for the whole turn, while a session starts, and in
    /// voice, whose blossom has none of its own.
    pub stop: bool,
    pub bar: Option<Bar>,
}

impl StatusLine {
    fn plain(text: &str, tone: Tone) -> Self {
        Self {
            text: text.to_string(),
            tone,
            note: None,
            detail: None,
            turn: None,
            buttons: Vec::new(),
            stop: false,
            bar: None,
        }
    }
}

/// The ring at the model's pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Halo {
    /// The model works.
    Acting,
    /// The user has the devices: a hollow ring where the model stopped,
    /// refilling over the countdown once control returns.
    Ghost(Option<Bar>),
    /// The model waits to be told to go on.
    Paused,
    /// No turn: the ring stays a moment and fades.
    Rest,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Overlay {
    /// What the ink shows, in display points.
    pub ink: Scene,
    /// The shared display's logical size: the overlay's units.
    pub display: (f64, f64),
    pub pointer: Option<Glide>,
    /// The pointer as the screen shows it, in display points: a drawing's
    /// × shows when it hovers the drawing. Unknown, every drawing shows
    /// its ×.
    pub user_pointer: Option<(f32, f32)>,
    pub clicked: Option<Instant>,
    pub halo: Halo,
    /// The session ended at this time: the halo fades from it.
    pub rested: Option<Instant>,
    /// Drawings have their × (layer-shell surfaces, the model at rest).
    pub erasable: bool,
    /// The debug panel, when it is on.
    pub debug: Option<DebugPanel>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DebugPanel {
    pub link: Vec<LinkLine>,
    /// What the model's keyboard holds and last told the compositor.
    pub keys: Option<String>,
    pub lines: Vec<DebugLine>,
}

/// Everything the surfaces show.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub blur: bool,
    pub shared: Option<SharedOutput>,
    pub composer: Option<Composer>,
    pub status: Option<StatusLine>,
    pub overlay: Option<Overlay>,
    pub activation: Option<Arc<str>>,
}

impl State {
    /// A session exists.
    pub fn live(&self) -> bool {
        matches!(
            self.phase,
            Phase::Starting(_) | Phase::Ready | Phase::Working
        )
    }

    /// There is something for a stop button to stop.
    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Starting(_) | Phase::Working)
    }

    pub fn notify(&mut self, text: &str) {
        self.notice = Some((text.to_string(), Instant::now() + NOTICE));
    }

    /// Show an issue; the session, if any, is over or goes on without
    /// what failed.
    pub fn fail(&mut self, issue: Issue) {
        self.issue = Some(issue);
    }

    /// The words of the status pill.
    pub fn status(&self, now: Instant) -> Option<String> {
        self.line(now).map(|line| line.text)
    }

    /// The user's control, once it lasted long enough to show.
    fn shown_control(&self, now: Instant) -> Control {
        match self.control {
            Control::Suspect { .. } => Control::Model,
            Control::User { since, .. } if now < since + SHOW_CONTROL_AFTER => Control::Model,
            control => control,
        }
    }

    /// The status pill, most pressing first.
    fn line(&self, now: Instant) -> Option<StatusLine> {
        if let Some(reason) = self.unsupported {
            return self.open.then(|| StatusLine {
                buttons: vec![Button::Dismiss(Dismiss::Unsupported)],
                ..StatusLine::plain(reason, Tone::Plain)
            });
        }
        if let Some(issue) = &self.issue {
            return Some(StatusLine {
                detail: issue.detail.clone(),
                buttons: issue
                    .kind
                    .actions()
                    .iter()
                    .map(|action| Button::Issue(*action))
                    .chain([Button::Dismiss(Dismiss::Issue)])
                    .collect(),
                ..StatusLine::plain(&issue.title, Tone::Plain)
            });
        }
        let mut line = self.what(now);
        if self.voice && self.live() {
            let line = line.get_or_insert_with(|| StatusLine::plain("Listening", Tone::Plain));
            line.stop = true;
            line.buttons.push(if self.muted {
                Button::Unmute
            } else {
                Button::Mute
            });
        }
        if let Some(line) = &mut line
            && line.note.is_none()
        {
            line.note = if self.voice && self.muted && self.live() {
                Some("Microphone muted".into())
            } else if self.slow_connection && self.live() {
                Some("Slow connection".into())
            } else if self.using_credits && self.live() {
                Some("Using credits".into())
            } else {
                None
            };
        }
        if !self.ink.is_empty() && matches!(self.surfaces, Some(Surfaces::X11)) {
            if let Some(line) = &mut line {
                line.buttons.push(Button::EraseDrawings);
            } else if self.open {
                line = Some(StatusLine {
                    buttons: vec![Button::EraseDrawings],
                    ..StatusLine::plain("Drawings", Tone::Plain)
                });
            }
        }
        line
    }

    fn what(&self, now: Instant) -> Option<StatusLine> {
        let notice = self
            .notice
            .as_ref()
            .filter(|(_, until)| now < *until)
            .map(|(text, _)| text.as_str());
        match self.phase {
            Phase::Starting(step) => {
                let text = match step {
                    Step::Permission => "Choose a screen to share",
                    Step::Connecting if self.voice => "Starting voice…",
                    Step::Connecting => "Connecting…",
                    Step::Reconnecting => "Reconnecting…",
                };
                return Some(StatusLine {
                    stop: true,
                    ..StatusLine::plain(text, Tone::Thinking)
                });
            }
            Phase::Working => return Some(self.turn(now, notice)),
            Phase::Idle | Phase::Ready => {}
        }
        if let Control::Paused(pause) = self.control
            && pause.locked
            && self.live()
        {
            return Some(StatusLine::plain(
                "Paused while the screen is locked",
                Tone::Paused,
            ));
        }
        if let Some(text) = notice {
            return Some(StatusLine::plain(text, Tone::Plain));
        }
        if self.finished.is_some_and(|at| now < at + DONE_SHOWN) {
            let text = if self.title.is_empty() {
                "Done"
            } else {
                &self.title
            };
            return Some(StatusLine::plain(text, Tone::Done));
        }
        None
    }

    /// The pill of a turn: the turn's slot and Stop all along, the words
    /// by who has the desktop and what the model does.
    fn turn(&self, now: Instant, notice: Option<&str>) -> StatusLine {
        let title = if self.title.is_empty() {
            if self.thinking {
                "Thinking…"
            } else {
                "Working"
            }
        } else {
            &self.title
        };
        let mut line = StatusLine {
            turn: Some(TurnButton::Pause),
            stop: true,
            ..StatusLine::plain(title, Tone::Plain)
        };
        if let Some(review) = &self.review {
            let action = review.action.trim();
            line.text = if action.is_empty() {
                "About to click here".into()
            } else {
                let mut chars = action.chars();
                let first = chars.next().map(|c| c.to_uppercase().to_string());
                format!("Next: {}{}", first.unwrap_or_default(), chars.as_str())
            };
            line.tone = Tone::Waiting;
            line.turn = None;
            line.buttons = vec![Button::ContinueReview, Button::CancelReview];
            if review.frozen {
                line.note = Some("Waiting for you".into());
            } else {
                line.bar = Some(Bar {
                    from: review.from,
                    until: review.until,
                });
                line.note = self
                    .continue_keys
                    .as_ref()
                    .map(|keys| format!("{keys} continues"));
            }
            return line;
        }
        match self.shown_control(now) {
            Control::Paused(pause) => {
                line.tone = Tone::Paused;
                line.text = if pause.locked {
                    "Paused while the screen is locked"
                } else if pause.composer && !pause.resumable() {
                    "Paused while you type"
                } else if pause.long && !pause.asked {
                    "Paused because you took over"
                } else {
                    "Paused"
                }
                .into();
                line.turn = Some(if !pause.resumable() || pause.locked || pause.composer {
                    TurnButton::Held
                } else if self.resume_continues {
                    TurnButton::ContinueTask
                } else {
                    TurnButton::Resume
                });
            }
            Control::User { .. } => {
                line.tone = Tone::Waiting;
                line.text = "Waiting while you use the computer".into();
            }
            Control::Returning { began, until, .. } => {
                line.tone = Tone::Waiting;
                line.text = "Continuing in a moment".into();
                line.bar = Some(Bar { from: began, until });
            }
            Control::Model | Control::Suspect { .. } => {
                if let Some(text) = notice {
                    line.text = text.into();
                } else if self.safety_check {
                    line.text = "Checking this action for safety…".into();
                    line.tone = Tone::Thinking;
                } else if self.thinking {
                    line.tone = Tone::Thinking;
                }
                if self.blind {
                    line.note = Some("Skydive can't see your hand here: use Pause".into());
                }
            }
        }
        line
    }

    /// When the picture changes by the clock alone and the snapshot must
    /// be made again: a notice goes, a review ends, the user's control
    /// shows, a done task stops saying so, the halo has faded out.
    pub fn next_change(&self, now: Instant) -> Option<Instant> {
        let review = self.review.as_ref().map(|review| review.until);
        let notice = self.notice.as_ref().map(|(_, until)| *until);
        let control = match self.control {
            Control::User { since, .. } => Some(since + SHOW_CONTROL_AFTER),
            _ => None,
        };
        let finished = self.finished.map(|at| at + DONE_SHOWN);
        let rested = self.rested.map(|at| at + HALO_STAYS + HALO_FADES);
        [review, notice, control, finished, rested]
            .into_iter()
            .flatten()
            .filter(|at| *at > now)
            .min()
    }

    /// The ring at the model's pointer.
    fn halo(&self, now: Instant) -> Halo {
        if self.phase != Phase::Working {
            return Halo::Rest;
        }
        match self.shown_control(now) {
            Control::User { .. } => Halo::Ghost(None),
            Control::Returning { began, until, .. } => {
                Halo::Ghost(Some(Bar { from: began, until }))
            }
            Control::Paused(_) => Halo::Paused,
            Control::Model | Control::Suspect { .. } => Halo::Acting,
        }
    }

    fn placeholder(&self) -> String {
        let mut text = if self.phase == Phase::Working {
            "Tell Skydive more".to_string()
        } else {
            "Ask Skydive to do something".to_string()
        };
        let keys: Vec<String> = [(&self.stop_keys, "stops"), (&self.pause_keys, "pauses")]
            .into_iter()
            .filter_map(|(keys, what)| keys.as_ref().map(|keys| format!("{keys} {what}")))
            .collect();
        if !keys.is_empty() && self.live() {
            text.push_str(" · ");
            text.push_str(&keys.join(" · "));
        }
        text
    }

    pub fn snapshot(&self, now: Instant) -> Snapshot {
        let composer = (self.open && self.unsupported.is_none()).then(|| Composer {
            kind: if self.voice {
                ComposerKind::Blossom
            } else if self.focused {
                ComposerKind::Focused
            } else {
                ComposerKind::Passive
            },
            busy: self.busy(),
            voice: self.voice,
            mic_level: self.mic_level,
            muted: self.muted,
            history: self.history.clone(),
            placeholder: self.placeholder(),
        });
        let status = self.line(now);
        // The panel shows while Skydive is open or a session runs.
        let debug = (self.debug && (self.open || self.live())).then(|| DebugPanel {
            link: self.link.clone(),
            keys: self.keys.as_ref().map(|keys| {
                let held = if keys.held.is_empty() {
                    "nothing held".to_string()
                } else {
                    format!("holds {}", keys.held.join("+"))
                };
                format!("keyboard: {held} · told {}", keys.told)
            }),
            lines: self.log.shown(),
        });
        let working = self.phase == Phase::Working;
        // After a session the pointer stays until its halo has faded.
        let pointer = self.pointer.filter(|_| {
            self.live()
                || self
                    .rested
                    .is_some_and(|at| now < at + HALO_STAYS + HALO_FADES)
        });
        let overlay = (self.live() || !self.ink.is_empty() || pointer.is_some() || debug.is_some())
            .then(|| Overlay {
                ink: self.ink.scene(),
                display: self.display,
                pointer,
                user_pointer: self.user_pointer,
                clicked: self.clicked,
                halo: self.halo(now),
                rested: self.rested,
                erasable: matches!(self.surfaces, Some(Surfaces::LayerShell { .. })) && !working,
                debug,
            });
        Snapshot {
            blur: matches!(self.surfaces, Some(Surfaces::LayerShell { blur: true })),
            shared: self.shared.clone(),
            composer,
            status,
            overlay,
            activation: self.activation.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issue::Kind;
    use crate::takeover::{Pause, Scope};

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn working() -> State {
        State {
            phase: Phase::Working,
            ..State::default()
        }
    }

    /// What decides the pill's geometry: its form and its controls.
    fn shape(line: &StatusLine) -> (bool, Option<bool>, Vec<Button>, bool) {
        (
            line.detail.is_some(),
            line.turn.map(|turn| turn == TurnButton::Held),
            line.buttons.clone(),
            line.stop,
        )
    }

    #[test]
    fn a_session_starts_with_stop_at_hand() {
        let now = Instant::now();
        let mut state = State::default();
        assert_eq!(state.status(now), None);
        for (step, text) in [
            (Step::Permission, "Choose a screen to share"),
            (Step::Connecting, "Connecting…"),
            (Step::Reconnecting, "Reconnecting…"),
        ] {
            state.phase = Phase::Starting(step);
            let line = state.line(now).unwrap();
            assert_eq!((line.text.as_str(), line.stop), (text, true));
        }
        state.voice = true;
        state.phase = Phase::Starting(Step::Connecting);
        assert_eq!(state.status(now).as_deref(), Some("Starting voice…"));
    }

    #[test]
    fn a_turn_keeps_its_buttons_whatever_its_words_say() {
        let now = Instant::now();
        let mut state = working();
        let first = state.line(now).unwrap();
        assert_eq!(first.turn, Some(TurnButton::Pause));
        assert!(first.stop);
        let mut seen = vec![first];
        state.thinking = true;
        seen.push(state.line(now).unwrap());
        state.title = "Painting the plane".into();
        seen.push(state.line(now).unwrap());
        state.notify("Voice unavailable");
        seen.push(state.line(now).unwrap());
        state.safety_check = true;
        state.notice = None;
        seen.push(state.line(now).unwrap());
        state.slow_connection = true;
        seen.push(state.line(now).unwrap());
        // The user's hand, at once and a moment later; returning.
        state.control = Control::User {
            scope: Scope::Pointer,
            since: now,
            last: now,
        };
        seen.push(state.line(now).unwrap());
        seen.push(state.line(now + SHOW_CONTROL_AFTER).unwrap());
        state.control = Control::Returning {
            scope: Scope::Pointer,
            since: now,
            last: now,
            began: now + ms(1000),
            until: now + ms(3500),
        };
        seen.push(state.line(now + ms(2000)).unwrap());
        let shapes: Vec<_> = seen.iter().map(shape).collect();
        assert!(
            shapes.iter().all(|shape| *shape == shapes[0]),
            "{shapes:#?}"
        );
        let texts: Vec<_> = seen.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Working",
                "Thinking…",
                "Painting the plane",
                "Voice unavailable",
                "Checking this action for safety…",
                "Checking this action for safety…",
                "Checking this action for safety…",
                "Waiting while you use the computer",
                "Continuing in a moment",
            ]
        );
        assert_eq!(seen[5].note.as_deref(), Some("Slow connection"));
    }

    #[test]
    fn a_takeover_shows_only_once_it_lasted_and_its_countdown_starts_full() {
        let now = Instant::now();
        let mut state = working();
        state.control = Control::User {
            scope: Scope::Input,
            since: now,
            last: now,
        };
        assert_eq!(state.halo(now), Halo::Acting);
        assert_eq!(state.next_change(now), Some(now + SHOW_CONTROL_AFTER));
        assert_eq!(state.halo(now + SHOW_CONTROL_AFTER), Halo::Ghost(None));
        let (began, until) = (now + ms(1000), now + ms(3500));
        state.control = Control::Returning {
            scope: Scope::Input,
            since: now,
            last: now,
            began,
            until,
        };
        let bar = state.line(began).unwrap().bar.unwrap();
        assert_eq!(bar.left(began), 1.0);
        assert!((bar.left(began + ms(1250)) - 0.5).abs() < 1e-3);
        assert_eq!(bar.left(until), 0.0);
        // The countdown moves by the clock in the view: no snapshot ticks.
        assert_eq!(state.next_change(began), None);
        assert_eq!(state.halo(began), Halo::Ghost(Some(bar)));
    }

    #[test]
    fn pauses_say_why_and_what_ends_them() {
        let now = Instant::now();
        let mut state = working();
        let pause = |pause: Pause| Control::Paused(pause);
        state.control = pause(Pause {
            asked: true,
            ..Pause::default()
        });
        let line = state.line(now).unwrap();
        assert_eq!(
            (line.text.as_str(), line.turn),
            ("Paused", Some(TurnButton::Resume))
        );
        assert_eq!(state.halo(now), Halo::Paused);
        state.resume_continues = true;
        assert_eq!(
            state.line(now).unwrap().turn,
            Some(TurnButton::ContinueTask)
        );
        state.control = pause(Pause {
            long: true,
            ..Pause::default()
        });
        assert_eq!(
            state.status(now).as_deref(),
            Some("Paused because you took over")
        );
        state.control = pause(Pause {
            composer: true,
            ..Pause::default()
        });
        let line = state.line(now).unwrap();
        assert_eq!(line.text, "Paused while you type");
        assert_eq!(line.turn, Some(TurnButton::Held));
        // The lock is said even with no turn.
        state.phase = Phase::Ready;
        state.control = pause(Pause {
            locked: true,
            asked: true,
            ..Pause::default()
        });
        assert_eq!(
            state.status(now).as_deref(),
            Some("Paused while the screen is locked")
        );
        // With no turn, the user's hand is no news.
        state.control = Control::User {
            scope: Scope::Input,
            since: now,
            last: now,
        };
        assert_eq!(state.status(now + ms(500)), None);
    }

    #[test]
    fn a_done_task_says_so_a_moment_then_the_pill_goes() {
        let now = Instant::now();
        let mut state = State {
            phase: Phase::Ready,
            title: "Finder, TextEdit and settings".into(),
            finished: Some(now),
            ..State::default()
        };
        let line = state.line(now).unwrap();
        assert_eq!(line.tone, Tone::Done);
        assert_eq!(line.text, "Finder, TextEdit and settings");
        assert!(!line.stop && line.turn.is_none());
        assert_eq!(state.next_change(now), Some(now + DONE_SHOWN));
        assert_eq!(state.line(now + DONE_SHOWN), None);
        state.title.clear();
        assert_eq!(state.status(now).as_deref(), Some("Done"));
    }

    #[test]
    fn a_review_counts_down_by_a_bar_and_never_by_its_words() {
        let now = Instant::now();
        let mut state = working();
        state.continue_keys = Some("Ctrl+Shift+/".into());
        state.review = Some(Review {
            action: "discard document".into(),
            from: now,
            until: now + ms(4200),
            frozen: false,
        });
        let line = state.line(now).unwrap();
        assert_eq!(line.text, "Next: Discard document");
        assert_eq!(line.note.as_deref(), Some("Ctrl+Shift+/ continues"));
        assert_eq!(
            line.buttons,
            vec![Button::ContinueReview, Button::CancelReview]
        );
        assert_eq!(state.line(now + ms(1500)), Some(line));
        assert_eq!(state.next_change(now), Some(now + ms(4200)));
        state.review.as_mut().unwrap().action.clear();
        state.review.as_mut().unwrap().frozen = true;
        let line = state.line(now).unwrap();
        assert_eq!(line.text, "About to click here");
        assert_eq!(line.note.as_deref(), Some("Waiting for you"));
        assert_eq!(line.bar, None);
    }

    #[test]
    fn issues_are_cards_and_an_unsupported_desktop_can_be_dismissed() {
        let now = Instant::now();
        let mut state = working();
        state.fail(Issue::new(Kind::Disconnected).detail("The connection to ChatGPT closed."));
        let line = state.line(now).unwrap();
        assert_eq!(line.text, "Connection lost");
        assert_eq!(
            line.buttons,
            vec![
                Button::Issue(issue::Action::TryAgain),
                Button::Dismiss(Dismiss::Issue)
            ]
        );
        let mut state = State {
            unsupported: Some("Skydive needs a Wayland session"),
            ..State::default()
        };
        assert_eq!(state.snapshot(now).status, None);
        state.open = true;
        let snapshot = state.snapshot(now);
        assert_eq!(snapshot.composer, None);
        let line = snapshot.status.unwrap();
        assert_eq!(line.text, "Skydive needs a Wayland session");
        assert_eq!(line.buttons, vec![Button::Dismiss(Dismiss::Unsupported)]);
    }

    #[test]
    fn voice_listens_with_mute_and_stop() {
        let now = Instant::now();
        let mut state = State {
            phase: Phase::Ready,
            voice: true,
            ..State::default()
        };
        let line = state.line(now).unwrap();
        assert_eq!((line.text.as_str(), line.stop), ("Listening", true));
        assert_eq!(line.buttons, vec![Button::Mute]);
        state.muted = true;
        let line = state.line(now).unwrap();
        assert_eq!(line.buttons, vec![Button::Unmute]);
        assert_eq!(line.note.as_deref(), Some("Microphone muted"));
    }

    #[test]
    fn the_halo_fades_after_the_session_instead_of_vanishing() {
        let now = Instant::now();
        let state = State {
            pointer: Some(Glide::still((10.0, 10.0), now)),
            rested: Some(now),
            ..State::default()
        };
        let overlay = state.snapshot(now).overlay.unwrap();
        assert_eq!(overlay.halo, Halo::Rest);
        assert!(overlay.pointer.is_some());
        let gone = now + HALO_STAYS + HALO_FADES;
        assert_eq!(state.next_change(now), Some(gone));
        assert_eq!(state.snapshot(gone).overlay, None);
    }

    #[test]
    fn the_debug_log_marks_commands_and_folds_repeats() {
        let mut log = DebugLog::default();
        log.add(DebugKind::Session, "connecting");
        log.add(DebugKind::Session, "connecting");
        log.command("a", "click left");
        log.mark("a", DebugMark::Ended("failed", Some("invalid_command")));
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].repeats, 2);
        assert_eq!(
            lines[1].mark,
            Some(DebugMark::Ended("failed", Some("invalid_command")))
        );
    }

    #[test]
    fn the_composer_follows_voice_and_focus_and_names_the_keys() {
        let now = Instant::now();
        let mut state = State {
            open: true,
            ..State::default()
        };
        let composer = state.snapshot(now).composer.unwrap();
        assert_eq!(composer.kind, ComposerKind::Passive);
        assert_eq!(composer.placeholder, "Ask Skydive to do something");
        state.focused = true;
        state.phase = Phase::Working;
        state.stop_keys = Some("Ctrl+Shift+.".into());
        state.pause_keys = Some("Ctrl+Shift+,".into());
        let composer = state.snapshot(now).composer.unwrap();
        assert_eq!(composer.kind, ComposerKind::Focused);
        assert_eq!(
            composer.placeholder,
            "Tell Skydive more · Ctrl+Shift+. stops · Ctrl+Shift+, pauses"
        );
        state.voice = true;
        assert_eq!(
            state.snapshot(now).composer.unwrap().kind,
            ComposerKind::Blossom
        );
    }
}
