//! The hands: one thread per session that owns the input devices and runs
//! the model's physical actions on them, one at a time.
//!
//! The session's executor decides what runs: it holds the queue, checks
//! batches, stale pictures and reviews, and sends one [`Action`] at a
//! time. The hands refuse what macOS refuses at run time and answer each
//! `Run` with exactly one `Done` that holds macOS's outcome.
//!
//! **The pointer the user sees is the real one.** macOS by default parks
//! the user's pointer and glides a drawn arrow; Linux has one pointer per
//! seat, the model's video shows it, and windows react to it (hover,
//! enter), so the hands move it and the overlay draws its halo on the same
//! clock ([`Glide`]): the two never part. Its motion is a quick human
//! hand's, not macOS's arrow's (which crosses a screen in 140 ms and on
//! Fast does not move at all): a human reach's curve, still at both ends,
//! over a time that grows with the distance (Fitts), a step every 8 ms.
//! The pointer settles `SETTLE` before a button goes down; keys wait
//! `AFTER_CLICK` after a click for the window to take the keyboard; a
//! scroll is spread over a fraction of a second and ended; text goes in
//! runs of `TEXT_RUN` characters, so a takeover or a stop cuts it within
//! one run. Clicks are macOS's 32 ms, wheel pixels unscaled.
//!
//! Everything is in display points of the shared output, from its top-left
//! corner. The thread sits in one event loop over its command channel, its
//! Wayland connection (the idle notifier, and the virtual devices on that
//! route) and the libei socket. A glide or a pause is a wait in that same
//! loop, so the connections stay served and a change of control is seen
//! between steps.
//!
//! **The user's hand.** The witness reports what it sees of the user
//! (`FromHands::Evidence`); the session's arbiter (`crate::takeover`)
//! decides who has the devices and tells the hands a [`Mode`]:
//!
//! - `Act`: the model's actions run.
//! - `Freeze`: a glide stops where it is and nothing new starts; sleeps,
//!   waits and a click's press keep their clock. On `Act` again the glide
//!   goes on to its target.
//! - `Off`: what runs or waits to run is cut if the scope covers it
//!   (`interrupted/user_input`; a review `review_cancelled`), and
//!   everything held is let go.
//!
//! Evidence is posted before the `Done` of the action it came during, so
//! the session decides on it before it sends the next action.

pub mod idle;
mod witness;

use std::os::fd::{AsFd, OwnedFd};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use calloop::channel::{Channel, Event as ChannelEvent, Sender, channel};
use calloop::generic::Generic;
use calloop::{EventLoop, Interest, PostAction};
use wayland_client::Connection;

use crate::clock::Seconds;
use crate::desktop::describe::Keyboard;
use crate::desktop::portal::Clipboard;
use crate::desktop::{Rect, Route, SharedOutput};
use crate::input::{self, Button, Input, KeyboardState, Keysym, failure_of, modifier_name};
use crate::server::wire::{Failure, Interruption, Outcome, ReviewEnd};
use crate::takeover::{Decision, Evidence, Mode, SeatWitness, Uses};
use idle::Idle;
use witness::{Kind, Look, Witness};

/// The step of a glide: a little faster than the displays it is seen on,
/// so that every frame shows the pointer somewhere new.
const GLIDE_STEP: Duration = Duration::from_millis(8);
/// How long the pointer stays where a move left it while a button is
/// held: a frame of the display. Toolkits merge the motions of one frame
/// into its last (GTK's motion compression), so a drag's moves made
/// faster than that leave only their ends: an editor's pencil draws a
/// chord where the model drew a curve.
const DRAG_DWELL: Duration = Duration::from_millis(17);
/// macOS's click: the button stays down this long; a pressed key too.
const CLICK_PRESS: Duration = Duration::from_millis(32);
/// How long the pointer rests where a glide landed before a button goes
/// down: long enough to read where it is about to click, and for the
/// window under it to have seen it arrive (hover, enter).
const SETTLE: Duration = Duration::from_millis(90);
/// How long keys wait after a click: the clicked window takes the
/// keyboard a few frames after the click.
const AFTER_CLICK: Duration = Duration::from_millis(120);
/// A scroll is spread over this long plus `SCROLL_PER_PIXEL` for each
/// pixel, at most `SCROLL_LONGEST`, on the glide's curve and steps.
const SCROLL_SHORTEST: Duration = Duration::from_millis(90);
const SCROLL_PER_PIXEL: Duration = Duration::from_micros(150);
const SCROLL_LONGEST: Duration = Duration::from_millis(320);
/// The characters typed at once: between two runs the hands look at who
/// has the keyboard, so a takeover or a stop cuts a long text within one
/// run's time.
const TEXT_RUN: usize = 12;
/// A pointer this close to a review's target after the user continued it
/// needs no glide back.
const ON_TARGET: f64 = 1.0;

pub type Id = String;

/// A coordinate of a move, in display points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Coord {
    Absolute(f64),
    Relative(f64),
}

impl Coord {
    fn from(self, current: Option<f64>) -> Option<f64> {
        match (self, current) {
            (Coord::Absolute(to), _) => Some(to),
            (Coord::Relative(by), Some(current)) => Some(current + by),
            (Coord::Relative(_), None) => None,
        }
    }
}

/// The "Mouse speed" setting: how fast the pointer travels. Nothing else
/// depends on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    Deliberate,
    Balanced,
    Fast,
}

impl Pace {
    pub fn named(name: &str) -> Pace {
        match name {
            "deliberate" => Pace::Deliberate,
            "fast" => Pace::Fast,
            _ => Pace::Balanced,
        }
    }

    /// How long a move over `points` desktop points takes. The pointer the
    /// user sees is the real one (Linux has one per seat), so a move takes
    /// the time of a quick human hand, as Fitts's law grows it: a fixed
    /// part, and a part for each doubling of the distance over 40 points,
    /// up to a ceiling. No pace is instant: a pointer that jumps cannot be
    /// followed.
    pub fn glide(self, points: f64) -> Duration {
        if points < 0.5 {
            return Duration::ZERO;
        }
        let (base, per_doubling, longest) = match self {
            Pace::Deliberate => (0.180, 0.100, 0.900),
            Pace::Balanced => (0.120, 0.065, 0.550),
            Pace::Fast => (0.070, 0.035, 0.300),
        };
        let seconds = base + per_doubling * (1.0 + points / 40.0).log2();
        Duration::from_secs_f64(seconds.min(longest))
    }
}

/// The curve of a move over its time: a human reach (minimum jerk), still
/// at both ends and fastest in the middle, exactly 0 and 1 at the ends.
pub fn ease(p: f64) -> f64 {
    let p = p.clamp(0.0, 1.0);
    p * p * p * (10.0 + p * (6.0 * p - 15.0))
}

/// A move of the pointer under way, for the overlay to draw on the same
/// clock: where the pointer is at any moment is `at(now)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glide {
    pub from: (f64, f64),
    pub to: (f64, f64),
    pub start: Instant,
    pub takes: Duration,
}

impl Glide {
    /// Still at `at`.
    pub fn still(at: (f64, f64), now: Instant) -> Self {
        Self {
            from: at,
            to: at,
            start: now,
            takes: Duration::ZERO,
        }
    }

    pub fn at(&self, now: Instant) -> (f64, f64) {
        let t = ease(self.progress(now));
        (
            self.from.0 + (self.to.0 - self.from.0) * t,
            self.from.1 + (self.to.1 - self.from.1) * t,
        )
    }

    pub fn progress(&self, now: Instant) -> f64 {
        if self.takes.is_zero() {
            return 1.0;
        }
        (now.saturating_duration_since(self.start).as_secs_f64() / self.takes.as_secs_f64())
            .min(1.0)
    }

    pub fn moving(&self, now: Instant) -> bool {
        self.progress(now) < 1.0
    }
}

/// Text in runs of `TEXT_RUN` characters; a run does not end in front of
/// a character that joins the one before it.
fn runs(text: &str) -> Vec<&str> {
    let joins = |c: char| {
        matches!(c as u32,
            0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF
            | 0xFE20..=0xFE2F | 0xFE00..=0xFE0F | 0x200C | 0x200D | 0x1F3FB..=0x1F3FF
            | 0xE0100..=0xE01EF)
    };
    let mut runs = Vec::new();
    let mut start = 0;
    let mut count = 0;
    for (index, c) in text.char_indices() {
        if count >= TEXT_RUN && !joins(c) {
            runs.push(&text[start..index]);
            start = index;
            count = 0;
        }
        count += 1;
    }
    if start < text.len() {
        runs.push(&text[start..]);
    }
    runs
}

/// One physical action of the model's, in display points.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Move {
        x: Coord,
        y: Coord,
    },
    /// At the pointer.
    Click(Button),
    /// Press a button at the pointer and keep it down until `Release`.
    Drag(Button),
    Press(Keysym),
    Hold(Keysym),
    Release,
    Text(String),
    /// Text that streams in: typed as [`ToHands::Stream`] brings it, until
    /// its end.
    Typing,
    /// The model's wheel pixels, its profile's way (positive is up and
    /// right), posted unscaled as logical pixels.
    Scroll {
        dx: i32,
        dy: i32,
    },
    Sleep(Duration),
    /// Until this time of the session clock.
    Wait(Seconds),
    /// A risky action is coming: glide there and count down in the user's
    /// sight. The model makes the action itself afterwards.
    Review {
        at: (f64, f64),
        wait: Duration,
    },
}

impl Action {
    fn name(&self) -> &'static str {
        match self {
            Action::Move { .. } => "move",
            Action::Click(_) => "click",
            Action::Drag(_) => "drag",
            Action::Press(_) => "press",
            Action::Hold(_) => "hold",
            Action::Release => "release",
            Action::Text(_) | Action::Typing => "text",
            Action::Scroll { .. } => "scroll",
            Action::Sleep(_) => "sleep",
            Action::Wait(_) => "wait",
            Action::Review { .. } => "confirm",
        }
    }

    /// What of the desktop it uses, as a takeover's scope sees it.
    pub fn uses(&self) -> Uses {
        match self {
            Action::Move { .. }
            | Action::Click(_)
            | Action::Drag(_)
            | Action::Scroll { .. }
            | Action::Review { .. } => Uses::Pointer,
            Action::Press(_) | Action::Hold(_) | Action::Text(_) | Action::Typing => Uses::Keys,
            Action::Sleep(_) | Action::Wait(_) => Uses::Time,
            Action::Release => Uses::Nothing,
        }
    }
}

/// What comes of a text that streams in.
#[derive(Clone, Debug, PartialEq)]
pub enum Stream {
    Text(String),
    /// Nothing more: the action ends once what came is typed.
    End,
}

pub enum ToHands {
    /// Run this action. The hands answer it with one `Done`.
    Run(Id, Action),
    /// For the `Typing` action with this id.
    Stream(Id, Stream),
    /// Who has the devices, as the session's arbiter decided.
    Mode(Mode),
    /// What becomes of the review under way.
    Review(Decision),
    /// Cut what runs or waits to run and let go of everything held,
    /// whoever has the devices: the display changed, the connection was
    /// lost, the session ends.
    Abort,
    /// Skydive's own pills, in points of the shared output. Until the
    /// first of these no click is made.
    Guard(Vec<Rect>),
    Pace(Pace),
    /// Where a frame of the stream shows the pointer, in points.
    CursorSeen(f64, f64),
}

pub enum FromHands {
    /// The devices take input; the idle notifier can tell this much.
    Ready {
        keyboard: Keyboard,
        seat: SeatWitness,
    },
    /// The action ended. `held` is what is still held down, by the
    /// server's names.
    Done {
        id: Id,
        outcome: Outcome,
        held: Vec<&'static str>,
    },
    /// Where the model's pointer is and goes, on the hands' clock: posted
    /// as a glide starts, when it stops (frozen, cut, landed) and when it
    /// goes on.
    Pointer(Glide),
    /// A button went down.
    Clicked,
    /// The review of this action began and counts down this long.
    Reviewing(Id, Duration),
    /// Somebody else's hand, as a witness saw it.
    Evidence(Evidence),
    /// What the hands learned about the compositor, in words.
    Learned(String),
    /// What the keyboard holds and last told the compositor, when it
    /// changed.
    Keys(KeyboardState),
    /// The devices are gone; the thread has ended.
    Lost(String),
}

/// What a session gives its hands.
pub struct Setup {
    pub route: Route,
    pub shared: SharedOutput,
    /// The libei socket, on the portal route.
    pub eis: Option<OwnedFd>,
    pub clipboard: Option<Clipboard>,
    pub pace: Pace,
    /// The stream reports where the pointer is (`CursorSeen` will come).
    pub sees_pointer: bool,
    /// Cursor travel, in points, that is not the hands' own.
    pub user_move: f64,
}

/// The session's end of the hands. Dropping it ends the thread, which lets
/// go of everything held on its way out; nobody waits for it.
pub struct Hands {
    sender: Option<Sender<ToHands>>,
}

impl Hands {
    pub fn start(setup: Setup, post: impl Fn(FromHands) + Send + 'static) -> Result<Self> {
        let (sender, messages) = channel();
        let thread = std::thread::Builder::new()
            .name("skydive-hands".into())
            .spawn(move || {
                if let Err(err) = Thread::run(setup, messages, &post) {
                    post(FromHands::Lost(format!("{err:#}")));
                }
            })
            .context("starting the hands")?;
        // Detached: a stop must not wait for a device call to come back.
        drop(thread);
        Ok(Self {
            sender: Some(sender),
        })
    }

    pub fn send(&self, message: ToHands) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(message);
        }
    }
}

#[cfg(test)]
impl Hands {
    /// Hands without a thread or devices, for the session's tests: what the
    /// session tells them is read back from the channel.
    pub(crate) fn fake() -> (Self, Channel<ToHands>) {
        let (sender, messages) = channel();
        let hands = Self {
            sender: Some(sender),
        };
        (hands, messages)
    }
}

impl Drop for Hands {
    fn drop(&mut self) {
        // The closed channel is the thread's order to leave: it cuts what
        // runs between two steps and lets go of everything held.
        self.sender.take();
    }
}

/// What the loop's sources leave for the thread to act on.
#[derive(Default)]
struct Inbox {
    messages: Vec<ToHands>,
    closed: bool,
}

/// Why the running action is being cut short.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    /// The devices are the user's, or the session ends.
    User,
    /// The review was called off.
    Cancelled,
    /// The user let the review go on.
    Continued,
}

/// How an action came out, before it is a wire outcome.
enum Ended {
    Done,
    Reviewed(ReviewEnd),
    Cut,
}

/// The review under way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Countdown {
    Counting,
    /// The user's hand came: it waits for their decision.
    Frozen,
}

/// An action refused before it touched anything, and why (for the log).
struct Refused(Failure, String);

fn invalid(why: impl Into<String>) -> Refused {
    Refused(Failure::InvalidCommand, why.into())
}

/// The outcome of an action cut short.
fn cut_outcome(action: &Action) -> Outcome {
    Outcome::Interrupted(match action {
        Action::Review { .. } => Interruption::ReviewCancelled,
        _ => Interruption::UserInput,
    })
}

fn distance(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

struct Thread<'a> {
    event_loop: EventLoop<'static, Inbox>,
    inbox: Inbox,
    /// The hands' own Wayland connection: the idle notifier, and the
    /// virtual devices on that route. None only in this file's tests.
    connection: Option<Connection>,
    /// Used only through `inject`.
    input: Box<dyn Input>,
    witness: Witness,
    post: &'a dyn Fn(FromHands),
    /// The shared output's size, in points.
    bounds: (f64, f64),
    pace: Pace,
    mode: Mode,
    guard: Option<Vec<Rect>>,
    /// Keys held by `Hold`, in the order they went down.
    keys: Vec<Keysym>,
    /// The button `Drag` holds.
    button: Option<Button>,
    /// Where the hands last put the pointer, known or not to the witness.
    at: Option<(f64, f64)>,
    /// When the last glide landed, and when the last button went down.
    landed: Option<Instant>,
    clicked: Option<Instant>,
    /// The action asked for and not begun yet.
    next: Option<(Id, Action)>,
    /// The action that runs.
    running: Option<Action>,
    /// What a `Typing` action has yet to type, and whether its end came.
    typing: Option<(Id, String, bool)>,
    /// Set while an action runs, for its next wait to see.
    cut: Option<Cut>,
    review: Option<Countdown>,
    keyboard: KeyboardState,
}

impl<'a> Thread<'a> {
    fn run(setup: Setup, messages: Channel<ToHands>, post: &'a dyn Fn(FromHands)) -> Result<()> {
        let connection =
            Connection::connect_to_env().context("connecting to the Wayland compositor")?;
        let idle = Idle::watch(&connection);
        let input: Box<dyn Input> = match setup.route {
            Route::Wlr => Box::new(input::wlr::Wlr::open(&connection, &setup.shared)?),
            Route::Portal => Box::new(input::ei::Ei::open(
                setup.eis.context("the portal gave no libei socket")?,
                setup.clipboard,
                &setup.shared,
            )?),
        };
        let bounds = (setup.shared.logical.width, setup.shared.logical.height);
        let idle = idle.map(|idle| Box::new(idle) as Box<dyn witness::Notifier>);
        let witness = Witness::new(idle, bounds, setup.sees_pointer, setup.user_move);
        let mut thread = Thread::new(
            input,
            witness,
            Some(connection),
            messages,
            post,
            bounds,
            setup.pace,
        )?;
        let result = thread.serve();
        // Whatever the model still holds must not stay down.
        let _ = thread.release_all();
        result
    }

    fn new(
        input: Box<dyn Input>,
        witness: Witness,
        connection: Option<Connection>,
        messages: Channel<ToHands>,
        post: &'a dyn Fn(FromHands),
        bounds: (f64, f64),
        pace: Pace,
    ) -> Result<Self> {
        let event_loop: EventLoop<'static, Inbox> =
            EventLoop::try_new().context("the hands' event loop")?;
        let handle = event_loop.handle();
        handle
            .insert_source(messages, |event, _, inbox: &mut Inbox| match event {
                ChannelEvent::Msg(message) => inbox.messages.push(message),
                ChannelEvent::Closed => inbox.closed = true,
            })
            .map_err(|err| anyhow!("the hands' channel: {err}"))?;
        let watch = |fd: OwnedFd| {
            handle
                .insert_source(
                    Generic::new(fd, Interest::READ, calloop::Mode::Level),
                    // It only wakes the loop: `pump` reads after every wait.
                    |_, _, _: &mut Inbox| Ok(PostAction::Continue),
                )
                .map(drop)
                .map_err(|err| anyhow!("watching a connection: {err}"))
        };
        if let Some(connection) = &connection {
            watch(connection.as_fd().try_clone_to_owned()?)?;
        }
        if let Some(fd) = input.source() {
            watch(fd.try_clone_to_owned()?)?;
        }
        let keyboard = input.state();
        Ok(Thread {
            event_loop,
            inbox: Inbox::default(),
            connection,
            input,
            witness,
            post,
            bounds,
            pace,
            mode: Mode::Act,
            guard: None,
            keys: Vec::new(),
            button: None,
            at: None,
            landed: None,
            clicked: None,
            next: None,
            running: None,
            typing: None,
            cut: None,
            review: None,
            keyboard,
        })
    }

    fn serve(&mut self) -> Result<()> {
        // The session has the deadline for this. What a read takes in is
        // judged before the wait: the read can bring the devices' last
        // event, and nothing after it would end the wait.
        loop {
            self.read()?;
            if self.input.ready() {
                break;
            }
            self.await_any(None)?;
            if self.inbox.closed {
                return Ok(());
            }
        }
        (self.post)(FromHands::Ready {
            keyboard: self.input.keyboard(),
            seat: self.witness.seat_witness(),
        });
        loop {
            if self.inbox.closed {
                return Ok(());
            }
            match self.next.take() {
                // A suspicion is being judged: the action waits for the
                // verdict.
                Some(next) if self.mode == Mode::Freeze => {
                    self.next = Some(next);
                    self.pump(None)?;
                }
                Some((id, action)) => {
                    let (outcome, held) = self.perform(&id, action)?;
                    self.typing = None;
                    (self.post)(FromHands::Done { id, outcome, held });
                }
                None => self.pump(None)?,
            }
        }
    }

    /// The devices are the user's for this action.
    fn taken(&self, action: &Action) -> bool {
        matches!(self.mode, Mode::Off { scope, .. } if scope.covers(action.uses()))
    }

    /// How the witness reads the cursor now.
    fn look(&self) -> Look {
        match self.mode {
            Mode::Act if self.review == Some(Countdown::Frozen) => Look::Follow,
            Mode::Act => Look::Watch,
            Mode::Freeze => Look::Suspect,
            Mode::Off { .. } => Look::Follow,
        }
    }

    fn counting(&self) -> bool {
        self.review == Some(Countdown::Counting)
    }

    /// Wait in the event loop for up to `timeout`, then act on what came:
    /// serve the connections, take the session's messages, and let the
    /// witness judge the seat.
    fn pump(&mut self, timeout: Option<Duration>) -> Result<()> {
        // A roundtrip of the input's own queue reads every event off the
        // socket, the notifier's too: those wait in their queue and the
        // socket is not readable for them. Taken in before the wait, and
        // after it whether or not the socket woke it.
        self.read()?;
        self.await_any(timeout)
    }

    /// Wait for a socket, a message or `timeout`, then take in what came.
    fn await_any(&mut self, timeout: Option<Duration>) -> Result<()> {
        let now = Instant::now();
        let timeout = [
            timeout,
            self.witness
                .deadline()
                .map(|at| at.saturating_duration_since(now)),
        ]
        .into_iter()
        .flatten()
        .min();
        if let Some(connection) = &self.connection {
            connection.flush().context("the Wayland connection broke")?;
        }
        self.event_loop
            .dispatch(timeout, &mut self.inbox)
            .context("the hands' event loop")?;
        self.read()?;
        for message in std::mem::take(&mut self.inbox.messages) {
            self.take(message)?;
        }
        if self.inbox.closed && self.running.is_some() {
            self.cut = Some(Cut::User);
        }
        let counting = self.counting();
        self.witness.check(counting, Instant::now(), self.post);
        Ok(())
    }

    fn read(&mut self) -> Result<()> {
        if let Some(connection) = &self.connection
            && let Some(guard) = connection.prepare_read()
        {
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(err))
                    if err.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(err) => return Err(anyhow!("the Wayland connection broke: {err}")),
            }
        }
        let counting = self.counting();
        self.witness.read(counting, Instant::now(), self.post)?;
        self.input.dispatch()
    }

    fn take(&mut self, message: ToHands) -> Result<()> {
        match message {
            ToHands::Run(id, action) => {
                if self.running.is_some() || self.next.is_some() {
                    // The executor sends one at a time; a second one is
                    // its mistake, answered at once and not run.
                    eprintln!("skydive: hands: {} came while another ran", action.name());
                    (self.post)(FromHands::Done {
                        id,
                        outcome: Outcome::Failed(Failure::ExecutionFailed),
                        held: self.held(),
                    });
                } else {
                    if action == Action::Typing {
                        self.typing = Some((id.clone(), String::new(), false));
                    }
                    self.next = Some((id, action));
                }
            }
            ToHands::Stream(id, stream) => {
                if let Some((typing, text, ended)) = &mut self.typing
                    && *typing == id
                {
                    match stream {
                        Stream::Text(more) => text.push_str(&more),
                        Stream::End => *ended = true,
                    }
                }
            }
            ToHands::Mode(mode) => self.control(mode)?,
            ToHands::Abort => {
                if self.running.is_some() {
                    self.cut = Some(Cut::User);
                }
                if let Some((id, action)) = self.next.take() {
                    self.typing = None;
                    (self.post)(FromHands::Done {
                        id,
                        outcome: cut_outcome(&action),
                        held: self.held(),
                    });
                }
                self.release_all()?;
            }
            ToHands::Review(decision) if self.review.is_some() => match decision {
                Decision::Freeze => {
                    self.review = Some(Countdown::Frozen);
                    self.witness.look(self.look());
                }
                Decision::Continue => {
                    self.cut = Some(Cut::Continued);
                    self.witness.review_decided();
                }
                Decision::Cancel => {
                    self.cut = Some(Cut::Cancelled);
                    self.witness.review_decided();
                }
            },
            ToHands::Review(_) => {}
            ToHands::Guard(rects) => self.guard = Some(rects),
            ToHands::Pace(pace) => self.pace = pace,
            ToHands::CursorSeen(x, y) => {
                let holding = self.button.is_some();
                self.witness
                    .cursor((x, y), holding, Instant::now(), self.post);
            }
        }
        Ok(())
    }

    /// Who has the devices changed. Taken away, the action that runs is
    /// cut if the scope covers it, and everything held is let go.
    fn control(&mut self, mode: Mode) -> Result<()> {
        self.mode = mode;
        self.witness.look(self.look());
        if let Mode::Off { .. } = mode {
            if self
                .running
                .as_ref()
                .is_some_and(|action| self.taken(action))
            {
                self.cut = Some(Cut::User);
            }
            self.release_all()?;
        }
        Ok(())
    }

    /// The modifiers held, by the server's names.
    fn held(&self) -> Vec<&'static str> {
        let mut held: Vec<&'static str> = Vec::new();
        for name in self.keys.iter().filter_map(|keysym| modifier_name(*keysym)) {
            if !held.contains(&name) {
                held.push(name);
            }
        }
        held
    }

    /// Every use of the devices: the witness knows of it before and after,
    /// however long the call takes.
    fn inject<T>(
        &mut self,
        kind: Kind,
        call: impl FnOnce(&mut dyn Input) -> Result<T>,
    ) -> Result<T> {
        self.witness.own(kind, Instant::now());
        let result = call(self.input.as_mut());
        self.witness.owned(kind, Instant::now());
        result
    }

    /// Wait, serving the loop, until `deadline`; false when the action was
    /// cut short. A freeze does not stop this clock.
    fn wait_until(&mut self, deadline: Instant) -> Result<bool> {
        loop {
            if self.cut.is_some() {
                return Ok(false);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(true);
            }
            self.pump(Some(left))?;
        }
    }

    fn wait(&mut self, duration: Duration) -> Result<bool> {
        self.wait_until(Instant::now() + duration)
    }

    fn pointer_to(&mut self, at: (f64, f64)) -> Result<()> {
        self.inject(Kind::Pointer, |input| input.pointer_to(at.0, at.1))?;
        self.witness.put(at);
        self.at = Some(at);
        Ok(())
    }

    /// Wait out a freeze; how long it lasted. The pointer stays where it
    /// is, and the overlay is told so.
    fn frozen(&mut self) -> Result<Duration> {
        if self.mode != Mode::Freeze {
            return Ok(Duration::ZERO);
        }
        let since = Instant::now();
        if let Some(at) = self.at {
            (self.post)(FromHands::Pointer(Glide::still(at, since)));
        }
        while self.mode == Mode::Freeze && self.cut.is_none() {
            self.pump(None)?;
        }
        Ok(since.elapsed())
    }

    /// Move the pointer along a straight line on the glide's curve, a step
    /// every `GLIDE_STEP`, each step where the clock says the pointer is;
    /// false when cut short on the way. A freeze holds it where it is and
    /// moves its clock on by as long. From a place nobody knows (the user
    /// moved the pointer and the stream does not show it) the glide starts
    /// where the hands left it, which is where the overlay last drew it.
    fn glide(&mut self, to: (f64, f64)) -> Result<bool> {
        let to = (
            to.0.clamp(0.0, (self.bounds.0 - 1.0).max(0.0)),
            to.1.clamp(0.0, (self.bounds.1 - 1.0).max(0.0)),
        );
        let from = self.witness.pointer().or(self.at).unwrap_or(to);
        let mut glide = Glide {
            from,
            to,
            start: Instant::now(),
            takes: self.pace.glide(distance(from, to)),
        };
        (self.post)(FromHands::Pointer(glide));
        loop {
            let now = Instant::now();
            self.pointer_to(glide.at(now))?;
            if !glide.moving(now) {
                break;
            }
            let next = (now + GLIDE_STEP).min(glide.start + glide.takes);
            loop {
                if self.cut.is_some() {
                    if let Some(at) = self.at {
                        (self.post)(FromHands::Pointer(Glide::still(at, Instant::now())));
                    }
                    return Ok(false);
                }
                let held = self.frozen()?;
                if !held.is_zero() {
                    glide.start += held;
                    (self.post)(FromHands::Pointer(glide));
                    break;
                }
                let left = next.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                self.pump(Some(left))?;
            }
        }
        self.landed = Some(Instant::now());
        if self.button.is_some() {
            return self.wait(DRAG_DWELL);
        }
        Ok(true)
    }

    /// Wait until `at`, unless a freeze or a cut comes first; a freeze
    /// starts the wait again once it is over. False when cut short.
    fn beat(&mut self, at: Option<Instant>) -> Result<bool> {
        let Some(at) = at else {
            return Ok(true);
        };
        loop {
            if self.cut.is_some() {
                return Ok(false);
            }
            if !self.frozen()?.is_zero() {
                continue;
            }
            let left = at.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(true);
            }
            self.pump(Some(left))?;
        }
    }

    /// A scroll spread over a short time on the glide's curve, then
    /// ended, the way a touchpad's is: the window scrolls smoothly and
    /// knows when it is over. Exactly the pixels asked for, in all.
    fn scroll(&mut self, dx: f64, dy: f64) -> Result<bool> {
        let length = dx.abs().max(dy.abs());
        let takes = (SCROLL_SHORTEST + SCROLL_PER_PIXEL.mul_f64(length)).min(SCROLL_LONGEST);
        let mut start = Instant::now();
        let mut done = 0.0;
        loop {
            let p = (start.elapsed().as_secs_f64() / takes.as_secs_f64()).min(1.0);
            let t = ease(p);
            if t > done {
                let step = t - done;
                self.inject(Kind::Pointer, |input| input.scroll(dx * step, dy * step))?;
                done = t;
            }
            if p >= 1.0 {
                break;
            }
            let next = (Instant::now() + GLIDE_STEP).min(start + takes);
            loop {
                if self.cut.is_some() {
                    self.inject(Kind::Pointer, |input| input.scroll_stop())?;
                    return Ok(false);
                }
                let held = self.frozen()?;
                if !held.is_zero() {
                    start += held;
                    break;
                }
                let left = next.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                self.pump(Some(left))?;
            }
        }
        self.inject(Kind::Pointer, |input| input.scroll_stop())?;
        Ok(true)
    }

    /// Type `text` a run at a time; between runs the loop is served, so a
    /// takeover, a pause or a stop cuts it there. False when cut short.
    fn type_runs(&mut self, text: &str) -> Result<bool> {
        for run in runs(text) {
            if self.cut.is_some() {
                return Ok(false);
            }
            self.frozen()?;
            if self.cut.is_some() {
                return Ok(false);
            }
            self.inject(Kind::Keys, |input| input.text(run))?;
            self.pump(Some(Duration::ZERO))?;
        }
        Ok(self.cut.is_none())
    }

    /// When keys may go after the last click.
    fn keys_after(&self) -> Option<Instant> {
        self.clicked.map(|at| at + AFTER_CLICK)
    }

    /// A click must not land on Skydive's own pills, and the guard does not
    /// guess: without the pills' places or the pointer's there is no click.
    fn guarded(&self) -> Result<(), Refused> {
        let Some(guard) = self.guard.as_ref() else {
            return Err(Refused(
                Failure::ExecutionFailed,
                "the places of Skydive's pills are not known yet".into(),
            ));
        };
        let Some((x, y)) = self.witness.pointer() else {
            return Err(invalid(
                "pointer unknown: the user moved the pointer and the stream does not show where",
            ));
        };
        if guard.iter().any(|pill| pill.contains(x, y)) {
            return Err(invalid(
                "own controls: the pointer is on one of Skydive's own pills",
            ));
        }
        Ok(())
    }

    /// Let go of everything the model holds.
    fn release_all(&mut self) -> Result<()> {
        if let Some(button) = self.button.take() {
            self.inject(Kind::Pointer, |input| input.button(button, false))?;
        }
        while let Some(keysym) = self.keys.pop() {
            self.inject(Kind::Keys, |input| input.key(keysym, false))?;
        }
        Ok(())
    }

    /// What macOS refuses before an action runs.
    fn check_action(&self, action: &Action) -> Result<(), Refused> {
        let held = self.button.is_some() || !self.keys.is_empty();
        let key_name = |keysym: &Keysym| xkbcommon::xkb::keysym_get_name(*keysym);
        match action {
            Action::Move { x, y } => {
                let known = self.witness.pointer();
                if x.from(known.map(|at| at.0)).is_none() || y.from(known.map(|at| at.1)).is_none()
                {
                    return Err(invalid(
                        "pointer unknown: a relative move from an unknown pointer position",
                    ));
                }
            }
            Action::Click(_) | Action::Drag(_) if self.button.is_some() => {
                return Err(invalid("Mouse button is already held."));
            }
            Action::Click(_) | Action::Drag(_) => self.guarded()?,
            Action::Press(keysym) | Action::Hold(keysym) if self.keys.contains(keysym) => {
                return Err(invalid(format!(
                    "Key {} is already held. Use release before tapping it.",
                    key_name(keysym)
                )));
            }
            Action::Text(_) | Action::Typing if held => {
                return Err(invalid(
                    "Use release before text when any keys or modifiers are held.",
                ));
            }
            Action::Review { .. } if held => {
                return Err(invalid("Use release before confirm."));
            }
            _ => {}
        }
        Ok(())
    }

    fn act(&mut self, id: &Id, action: &Action) -> Result<Ended> {
        let whole = |done: bool| if done { Ended::Done } else { Ended::Cut };
        match action {
            Action::Move { x, y } => {
                let pointer = self.witness.pointer();
                let to = (
                    x.from(pointer.map(|at| at.0)).unwrap_or_default(),
                    y.from(pointer.map(|at| at.1)).unwrap_or_default(),
                );
                return Ok(whole(self.glide(to)?));
            }
            Action::Click(button) => {
                let button = *button;
                if !self.beat(self.landed.map(|at| at + SETTLE))? {
                    return Ok(Ended::Cut);
                }
                (self.post)(FromHands::Clicked);
                self.clicked = Some(Instant::now());
                self.inject(Kind::Pointer, |input| input.button(button, true))?;
                // Released whatever happens during the press.
                let pressed = self.wait(CLICK_PRESS);
                self.inject(Kind::Pointer, |input| input.button(button, false))?;
                return Ok(whole(pressed?));
            }
            Action::Drag(button) => {
                let button = *button;
                if !self.beat(self.landed.map(|at| at + SETTLE))? {
                    return Ok(Ended::Cut);
                }
                (self.post)(FromHands::Clicked);
                self.clicked = Some(Instant::now());
                self.inject(Kind::Pointer, |input| input.button(button, true))?;
                self.button = Some(button);
            }
            Action::Press(keysym) => {
                let keysym = *keysym;
                if !self.beat(self.keys_after())? {
                    return Ok(Ended::Cut);
                }
                self.inject(Kind::Keys, |input| input.key(keysym, true))?;
                // Released whatever happens while it is down.
                let pressed = self.wait(CLICK_PRESS);
                self.inject(Kind::Keys, |input| input.key(keysym, false))?;
                return Ok(whole(pressed?));
            }
            Action::Hold(keysym) => {
                let keysym = *keysym;
                if !self.beat(self.keys_after())? {
                    return Ok(Ended::Cut);
                }
                self.inject(Kind::Keys, |input| input.key(keysym, true))?;
                self.keys.push(keysym);
            }
            Action::Release => self.release_all()?,
            Action::Text(text) => {
                if !self.beat(self.keys_after())? {
                    return Ok(Ended::Cut);
                }
                return Ok(whole(self.type_runs(text)?));
            }
            Action::Typing => {
                if !self.beat(self.keys_after())? {
                    return Ok(Ended::Cut);
                }
                return self.type_stream();
            }
            Action::Scroll { dx, dy } => {
                // The profile's wheel is positive up and right; Wayland
                // and libei count down and right.
                let (dx, dy) = (*dx as f64, -(*dy as f64));
                if !self.beat(self.landed.map(|at| at + SETTLE))? {
                    return Ok(Ended::Cut);
                }
                return Ok(whole(self.scroll(dx, dy)?));
            }
            Action::Sleep(duration) => return Ok(whole(self.wait(*duration)?)),
            Action::Wait(at) => return Ok(whole(self.wait_until(at.instant())?)),
            Action::Review { at, wait } => return self.review(id, *at, *wait),
        }
        Ok(Ended::Done)
    }

    /// Type a streaming text as it comes, until its end has come and
    /// everything before it is typed.
    fn type_stream(&mut self) -> Result<Ended> {
        loop {
            if self.cut.is_some() {
                return Ok(Ended::Cut);
            }
            let Some((_, text, ended)) = &mut self.typing else {
                return Ok(Ended::Done);
            };
            let (more, ended) = (std::mem::take(text), *ended);
            if !more.is_empty() {
                if !self.type_runs(&more)? {
                    return Ok(Ended::Cut);
                }
            } else if ended {
                return Ok(Ended::Done);
            } else {
                self.pump(None)?;
            }
        }
    }

    /// Glide to the target and count down in the user's sight. The user's
    /// hand stops the countdown until they decide. Continued after they
    /// moved the pointer, the hands glide back to the target first, so the
    /// model's click lands where it was approved.
    fn review(&mut self, id: &Id, at: (f64, f64), wait: Duration) -> Result<Ended> {
        if !self.glide(at)? {
            return Ok(Ended::Cut);
        }
        (self.post)(FromHands::Reviewing(id.clone(), wait));
        self.review = Some(Countdown::Counting);
        let deadline = Instant::now() + wait;
        let ended = loop {
            match (self.cut, self.review) {
                (Some(Cut::Continued), _) => break Some(ReviewEnd::Continued),
                (Some(_), _) => break None,
                (None, Some(Countdown::Frozen)) => self.pump(None)?,
                (None, _) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break Some(ReviewEnd::Elapsed);
                    }
                    self.pump(Some(left))?;
                }
            }
        };
        self.review = None;
        self.witness.look(self.look());
        let Some(end) = ended else {
            return Ok(Ended::Cut);
        };
        let away = self
            .witness
            .pointer()
            .is_none_or(|pointer| distance(pointer, at) > ON_TARGET);
        if end == ReviewEnd::Continued && away {
            self.cut = None;
            if !self.glide(at)? {
                return Ok(Ended::Cut);
            }
        }
        Ok(Ended::Reviewed(end))
    }

    /// One action, start to outcome. An error is the devices failing in a
    /// way the session cannot go on with; a refusal or a backend's failure
    /// of one action is the action's own outcome. An action the user has
    /// the devices for is cut before it starts.
    fn perform(&mut self, id: &Id, action: Action) -> Result<(Outcome, Vec<&'static str>)> {
        let name = action.name();
        if self.taken(&action) {
            return Ok((cut_outcome(&action), self.held()));
        }
        if let Err(Refused(failure, why)) = self.check_action(&action) {
            eprintln!("skydive: {name} refused: {why}");
            return Ok((Outcome::Failed(failure), self.held()));
        }
        let at = Seconds::now();
        self.cut = None;
        self.running = Some(action.clone());
        let ended = self.act(id, &action);
        self.running = None;
        let outcome = match ended {
            Ok(Ended::Done) => Outcome::Succeeded { at, review: None },
            Ok(Ended::Reviewed(end)) => Outcome::Succeeded {
                at,
                review: Some(end),
            },
            Ok(Ended::Cut) => cut_outcome(&action),
            Err(err) => {
                eprintln!("skydive: {name} failed: {err:#}");
                Outcome::Failed(failure_of(&err))
            }
        };
        if matches!(outcome, Outcome::Interrupted(_)) {
            self.release_all()?;
        }
        self.cut = None;
        let keyboard = self.input.state();
        if keyboard != self.keyboard {
            self.keyboard = keyboard.clone();
            (self.post)(FromHands::Keys(keyboard));
        }
        Ok((outcome, self.held()))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::desktop::describe::Typing;
    use crate::input::{Refusal, refused};
    use crate::takeover::Scope;

    /// A backend that writes down what it was asked; with a sender, the
    /// user takes the keyboard while its first text is typed.
    struct Tape(Arc<Mutex<Vec<String>>>, Option<Sender<ToHands>>);

    impl Input for Tape {
        fn ready(&self) -> bool {
            true
        }
        fn keyboard(&self) -> Keyboard {
            Keyboard {
                layouts: None,
                typing: Typing::Fields,
            }
        }
        fn pointer_to(&mut self, x: f64, y: f64) -> Result<()> {
            self.0.lock().unwrap().push(format!("move {x:.0},{y:.0}"));
            Ok(())
        }
        fn button(&mut self, button: Button, pressed: bool) -> Result<()> {
            self.0.lock().unwrap().push(format!("{button:?} {pressed}"));
            Ok(())
        }
        fn scroll(&mut self, dx: f64, dy: f64) -> Result<()> {
            self.0
                .lock()
                .unwrap()
                .push(format!("scroll {dx:.2},{dy:.2}"));
            Ok(())
        }
        fn scroll_stop(&mut self) -> Result<()> {
            self.0.lock().unwrap().push("scroll stop".into());
            Ok(())
        }
        fn key(&mut self, keysym: Keysym, pressed: bool) -> Result<()> {
            let name = xkbcommon::xkb::keysym_get_name(keysym);
            self.0.lock().unwrap().push(format!("{name} {pressed}"));
            Ok(())
        }
        fn text(&mut self, text: &str) -> Result<()> {
            if text.contains('✓') {
                return Err(refused(Refusal::Untypeable, "no ✓ here"));
            }
            if text == "slow" {
                // An input method that takes its time, as wlr's does.
                std::thread::sleep(SLOW);
            }
            if let Some(sender) = self.1.take() {
                sender.send(off(Scope::Input)).unwrap();
            }
            self.0.lock().unwrap().push(format!("text {text}"));
            Ok(())
        }
        fn state(&self) -> KeyboardState {
            KeyboardState::default()
        }
        fn source(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
            None
        }
        fn dispatch(&mut self) -> Result<()> {
            Ok(())
        }
    }

    struct Bench {
        tape: Arc<Mutex<Vec<String>>>,
        posted: Arc<Mutex<Vec<String>>>,
        sender: Sender<ToHands>,
    }

    /// Hands on a tape, on a 1440×900 output, with a pointer fast enough
    /// not to wait, on a stream that shows the pointer or not.
    fn bench_with(sees_pointer: bool, test: impl FnOnce(&mut Thread, &Bench)) {
        let tape = Arc::new(Mutex::new(Vec::new()));
        let posted = Arc::new(Mutex::new(Vec::new()));
        let (sender, messages) = channel();
        let log = posted.clone();
        let post = move |message: FromHands| {
            log.lock().unwrap().push(match message {
                FromHands::Done { id, outcome, .. } => format!("{id} {outcome:?}"),
                FromHands::Evidence(Evidence::Cursor { at, .. }) => {
                    format!("cursor {:.0},{:.0}", at.0, at.1)
                }
                FromHands::Evidence(Evidence::Seat { .. }) => "seat".into(),
                FromHands::Learned(what) => format!("learned {what}"),
                FromHands::Keys(_) => "keys".into(),
                FromHands::Pointer(glide) if glide.takes.is_zero() => {
                    format!("still {:.0},{:.0}", glide.to.0, glide.to.1)
                }
                FromHands::Pointer(glide) => {
                    format!("pointer {:.0},{:.0}", glide.to.0, glide.to.1)
                }
                FromHands::Clicked => "clicked".into(),
                FromHands::Reviewing(id, _) => format!("reviewing {id}"),
                FromHands::Ready { .. } => "ready".into(),
                FromHands::Lost(why) => format!("lost {why}"),
            })
        };
        let bounds = (1440.0, 900.0);
        let mut thread = Thread::new(
            Box::new(Tape(tape.clone(), None)),
            Witness::new(None, bounds, sees_pointer, 12.0),
            None,
            messages,
            &post,
            bounds,
            Pace::Fast,
        )
        .unwrap();
        let bench = Bench {
            tape,
            posted,
            sender,
        };
        test(&mut thread, &bench);
    }

    fn bench(test: impl FnOnce(&mut Thread, &Bench)) {
        bench_with(true, test)
    }

    fn to(x: f64, y: f64) -> Action {
        Action::Move {
            x: Coord::Absolute(x),
            y: Coord::Absolute(y),
        }
    }

    fn outcome(thread: &mut Thread, action: Action) -> Outcome {
        thread.perform(&"c".to_string(), action).unwrap().0
    }

    fn succeeded(outcome: Outcome) -> bool {
        matches!(outcome, Outcome::Succeeded { review: None, .. })
    }

    fn off(scope: Scope) -> ToHands {
        ToHands::Mode(Mode::Off {
            scope,
            paused: false,
        })
    }

    fn posted(bench: &Bench) -> Vec<String> {
        std::mem::take(&mut *bench.posted.lock().unwrap())
    }

    const INVALID: Outcome = Outcome::Failed(Failure::InvalidCommand);
    const SLOW: Duration = Duration::from_millis(20);
    const USER_INPUT: Outcome = Outcome::Interrupted(Interruption::UserInput);

    #[test]
    fn a_drag_leaves_each_move_a_frame() {
        bench(|thread, _| {
            thread.guard = Some(Vec::new());
            assert!(succeeded(outcome(thread, to(100.0, 100.0))));
            assert!(succeeded(outcome(thread, Action::Drag(Button::Left))));
            let started = Instant::now();
            for x in [110.0, 120.0, 130.0] {
                assert!(succeeded(outcome(thread, to(x, 100.0))));
            }
            // Each held for a frame after its glide.
            assert!(started.elapsed() >= (Pace::Fast.glide(10.0) + DRAG_DWELL) * 3);
            assert!(succeeded(outcome(thread, Action::Release)));
            // Let go, a move that goes nowhere takes no time.
            let started = Instant::now();
            assert!(succeeded(outcome(thread, to(130.0, 100.0))));
            assert!(started.elapsed() < DRAG_DWELL);
        });
    }

    #[test]
    fn a_move_takes_a_quick_hands_time_and_grows_with_the_distance() {
        let ms = |pace: Pace, points: f64| pace.glide(points).as_secs_f64() * 1000.0;
        // Nothing to cross, no time; any distance, some.
        assert_eq!(Pace::Balanced.glide(0.0), Duration::ZERO);
        for pace in [Pace::Deliberate, Pace::Balanced, Pace::Fast] {
            assert!(ms(pace, 5.0) >= 70.0, "{pace:?}");
            let times: Vec<f64> = [10.0, 100.0, 400.0, 1000.0, 3000.0]
                .iter()
                .map(|&d| ms(pace, d))
                .collect();
            assert!(times.windows(2).all(|w| w[0] <= w[1]), "{pace:?} {times:?}");
        }
        // A screen's width at the balanced pace is read, not jumped:
        // between a third and a half of a second.
        let across = ms(Pace::Balanced, 1440.0);
        assert!((350.0..=550.0).contains(&across), "{across}");
        assert!((200.0..=280.0).contains(&ms(Pace::Balanced, 100.0)));
        assert!(ms(Pace::Deliberate, 1000.0) > ms(Pace::Balanced, 1000.0));
        assert!(ms(Pace::Fast, 1000.0) < ms(Pace::Balanced, 1000.0));
        assert!(ms(Pace::Fast, 1000.0) >= 200.0);
        // Ceilings.
        assert!(ms(Pace::Balanced, 1e6) <= 550.0);
        assert!(ms(Pace::Deliberate, 1e6) <= 900.0);
    }

    #[test]
    fn the_curve_starts_and_lands_still_and_is_fastest_halfway() {
        assert!(ease(0.0).abs() < 1e-12);
        assert!((ease(1.0) - 1.0).abs() < 1e-12);
        assert!((ease(0.5) - 0.5).abs() < 1e-12);
        let slope = |p: f64| (ease(p + 1e-6) - ease(p - 1e-6)) / 2e-6;
        assert!(slope(0.001) < 0.01 && slope(0.999) < 0.01);
        assert!((slope(0.5) - 1.875).abs() < 1e-3);
        assert!((0..1000).all(|i| slope(i as f64 / 1000.0 + 5e-4) <= 1.875 + 1e-6));
        // The glide record says the same as the hands.
        let start = Instant::now();
        let glide = Glide {
            from: (0.0, 0.0),
            to: (1000.0, 500.0),
            start,
            takes: Duration::from_millis(400),
        };
        assert_eq!(glide.at(start), (0.0, 0.0));
        let half = glide.at(start + Duration::from_millis(200));
        assert!((half.0 - 500.0).abs() < 1e-6 && (half.1 - 250.0).abs() < 1e-6);
        assert_eq!(glide.at(start + Duration::from_secs(9)), (1000.0, 500.0));
        assert!(!glide.moving(start + Duration::from_millis(400)));
    }

    /// The moves on the tape, as points.
    fn moves(bench: &Bench) -> Vec<(f64, f64)> {
        bench
            .tape
            .lock()
            .unwrap()
            .iter()
            .filter_map(|line| line.strip_prefix("move "))
            .map(|at| {
                let (x, y) = at.split_once(',').unwrap();
                (x.parse().unwrap(), y.parse().unwrap())
            })
            .collect()
    }

    #[test]
    fn a_glide_moves_a_little_every_step_and_lands_on_the_target() {
        bench(|thread, bench| {
            thread.pace = Pace::Balanced;
            thread.witness.put((0.0, 0.0));
            let takes = Pace::Balanced.glide(1000.0);
            let start = Instant::now();
            assert!(succeeded(outcome(thread, to(1000.0, 0.0))));
            assert!(start.elapsed() >= takes);
            let moves = moves(bench);
            assert_eq!(*moves.last().unwrap(), (1000.0, 0.0));
            assert!(moves.len() as f64 >= takes.as_secs_f64() / 0.008 - 1.0);
            // Never a jump: no step goes further than the curve's fastest
            // part allows in a few steps' time.
            let most = 1000.0 * 1.875 * 0.008 * 4.0 / takes.as_secs_f64();
            for pair in moves.windows(2) {
                let step = pair[1].0 - pair[0].0;
                assert!((0.0..=most).contains(&step), "{step} of {moves:?}");
            }
            // The overlay was told the whole glide when it began.
            assert_eq!(posted(bench), ["pointer 1000,0"]);
        });
    }

    #[test]
    fn a_move_from_where_nobody_knows_starts_where_the_hands_left_the_pointer() {
        bench_with(false, |thread, bench| {
            thread.pace = Pace::Fast;
            outcome(thread, to(100.0, 100.0));
            // The user moved it; the stream does not show where.
            thread.take(off(Scope::Pointer)).unwrap();
            thread.take(ToHands::Mode(Mode::Act)).unwrap();
            assert_eq!(thread.witness.pointer(), None);
            bench.tape.lock().unwrap().clear();
            assert!(succeeded(outcome(thread, to(400.0, 100.0))));
            let moves = moves(bench);
            assert!(moves.len() > 3, "{moves:?}");
            assert!(moves[0].0 < 150.0, "it jumped to {:?}", moves[0]);
            assert_eq!(*moves.last().unwrap(), (400.0, 100.0));
        });
    }

    #[test]
    fn a_freeze_holds_a_glide_where_it_is_and_it_goes_on_after() {
        bench(|thread, bench| {
            thread.pace = Pace::Balanced;
            thread.witness.put((0.0, 0.0));
            bench.sender.send(ToHands::Mode(Mode::Freeze)).unwrap();
            let sender = bench.sender.clone();
            let release = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(150));
                sender.send(ToHands::Mode(Mode::Act)).unwrap();
            });
            let start = Instant::now();
            assert!(succeeded(outcome(thread, to(600.0, 0.0))));
            release.join().unwrap();
            assert!(start.elapsed() >= Duration::from_millis(150) + Pace::Balanced.glide(600.0));
            assert_eq!(*moves(bench).last().unwrap(), (600.0, 0.0));
            // Told to the overlay: the glide, held still, the glide again
            // on its moved clock.
            let posted = posted(bench);
            assert_eq!(posted[0], "pointer 600,0");
            assert!(posted[1].starts_with("still "), "{posted:?}");
            assert_eq!(posted[2], "pointer 600,0");
        });
    }

    #[test]
    fn a_click_after_a_glide_waits_for_the_pointer_to_settle_and_a_second_does_not() {
        bench(|thread, bench| {
            thread.guard = Some(Vec::new());
            thread.witness.put((0.0, 0.0));
            outcome(thread, to(300.0, 0.0));
            let landed = Instant::now();
            assert!(succeeded(outcome(thread, Action::Click(Button::Left))));
            assert!(landed.elapsed() >= SETTLE + CLICK_PRESS);
            let again = Instant::now();
            assert!(succeeded(outcome(thread, Action::Click(Button::Left))));
            assert!(
                again.elapsed() < SETTLE,
                "a double click is two quick clicks"
            );
            // Keys after a click wait for the window to take the keyboard.
            let typed = Instant::now();
            assert!(succeeded(outcome(thread, Action::Text("a".into()))));
            assert!(typed.elapsed() + CLICK_PRESS >= AFTER_CLICK - Duration::from_millis(1));
            assert_eq!(bench.tape.lock().unwrap().last().unwrap(), "text a");
        });
    }

    #[test]
    fn a_long_text_goes_in_runs_and_a_takeover_cuts_it_between_two() {
        assert_eq!(runs("abcdefghijklmnopq"), ["abcdefghijkl", "mnopq"]);
        // A run does not end in front of a combining mark.
        let accented = "aaaaaaaaaaae\u{301}bb";
        assert_eq!(runs(accented), ["aaaaaaaaaaae\u{301}", "bb"]);
        assert_eq!(runs(""), Vec::<&str>::new());
        bench(|thread, bench| {
            thread.input = Box::new(Tape(bench.tape.clone(), Some(bench.sender.clone())));
            let text = "x".repeat(40);
            assert_eq!(outcome(thread, Action::Text(text)), USER_INPUT);
            let tape = bench.tape.lock().unwrap();
            assert_eq!(*tape, [format!("text {}", "x".repeat(TEXT_RUN))]);
        });
    }

    #[test]
    fn a_click_holds_the_button_32_ms_at_the_pointer() {
        bench(|thread, bench| {
            thread.guard = Some(Vec::new());
            outcome(thread, to(500.0, 300.0));
            let start = Instant::now();
            assert!(succeeded(outcome(thread, Action::Click(Button::Left))));
            assert!(start.elapsed() >= CLICK_PRESS);
            // A double click is two clicks.
            assert!(succeeded(outcome(thread, Action::Click(Button::Left))));
            assert_eq!(
                *bench.tape.lock().unwrap(),
                [
                    "move 500,300",
                    "Left true",
                    "Left false",
                    "Left true",
                    "Left false"
                ]
            );
        });
    }

    #[test]
    fn a_press_holds_the_key_32_ms() {
        bench(|thread, bench| {
            let start = Instant::now();
            assert!(succeeded(outcome(thread, Action::Press(Keysym::Return))));
            assert!(start.elapsed() >= CLICK_PRESS);
            assert_eq!(*bench.tape.lock().unwrap(), ["Return true", "Return false"]);
        });
    }

    #[test]
    fn streaming_text_is_typed_as_it_comes_until_its_end() {
        bench(|thread, bench| {
            let stream = |stream| {
                bench
                    .sender
                    .send(ToHands::Stream("c".into(), stream))
                    .unwrap()
            };
            thread
                .take(ToHands::Run("c".into(), Action::Typing))
                .unwrap();
            thread.next = None;
            stream(Stream::Text("Лис".into()));
            stream(Stream::Text("сабон".into()));
            // Another action's stream is not this one's.
            bench
                .sender
                .send(ToHands::Stream("other".into(), Stream::Text("no".into())))
                .unwrap();
            stream(Stream::End);
            assert!(succeeded(outcome(thread, Action::Typing)));
            let typed: String = bench
                .tape
                .lock()
                .unwrap()
                .iter()
                .map(|line| line.strip_prefix("text ").unwrap().to_string())
                .collect();
            assert_eq!(typed, "Лиссабон");
        });
        // Held keys refuse it, as they refuse text.
        bench(|thread, _| {
            outcome(thread, Action::Hold(Keysym::Shift_L));
            assert_eq!(outcome(thread, Action::Typing), INVALID);
        });
    }

    #[test]
    fn no_click_without_the_places_of_the_pills_or_on_them() {
        bench(|thread, bench| {
            outcome(thread, to(500.0, 300.0));
            assert_eq!(
                outcome(thread, Action::Click(Button::Left)),
                Outcome::Failed(Failure::ExecutionFailed)
            );
            thread.guard = Some(vec![Rect {
                x: 400.0,
                y: 0.0,
                width: 200.0,
                height: 40.0,
            }]);
            outcome(thread, to(500.0, 20.0));
            assert_eq!(outcome(thread, Action::Click(Button::Left)), INVALID);
            assert_eq!(outcome(thread, Action::Drag(Button::Left)), INVALID);
            let moves = moves(bench);
            assert_eq!(moves.first(), Some(&(500.0, 300.0)));
            assert_eq!(moves.last(), Some(&(500.0, 20.0)));
            assert!(
                bench
                    .tape
                    .lock()
                    .unwrap()
                    .iter()
                    .all(|line| line.starts_with("move"))
            );
        });
    }

    #[test]
    fn what_macos_refuses_at_run_time_is_refused() {
        bench(|thread, _| {
            thread.guard = Some(Vec::new());
            // A relative move from nowhere.
            let relative = Action::Move {
                x: Coord::Relative(5.0),
                y: Coord::Relative(0.0),
            };
            assert_eq!(outcome(thread, relative.clone()), INVALID);
            outcome(thread, to(100.0, 100.0));
            assert!(succeeded(outcome(thread, relative)));
            assert_eq!(thread.witness.pointer(), Some((105.0, 100.0)));
            // A held key pressed again; text and a review while held.
            assert!(succeeded(outcome(thread, Action::Hold(Keysym::Control_L))));
            assert_eq!(outcome(thread, Action::Press(Keysym::Control_L)), INVALID);
            assert_eq!(outcome(thread, Action::Hold(Keysym::Control_L)), INVALID);
            assert_eq!(outcome(thread, Action::Text("x".into())), INVALID);
            let review = Action::Review {
                at: (10.0, 10.0),
                wait: Duration::from_millis(5),
            };
            assert_eq!(outcome(thread, review), INVALID);
            assert_eq!(
                thread.perform(&"c".to_string(), Action::Release).unwrap().1,
                Vec::<&str>::new()
            );
            assert!(succeeded(outcome(thread, Action::Text("x".into()))));
            // A button held by a drag.
            assert!(succeeded(outcome(thread, Action::Drag(Button::Left))));
            assert_eq!(outcome(thread, Action::Click(Button::Left)), INVALID);
            assert_eq!(outcome(thread, Action::Drag(Button::Right)), INVALID);
            outcome(thread, Action::Release);
            // Text the route cannot type.
            assert_eq!(
                outcome(thread, Action::Text("✓".into())),
                Outcome::Failed(Failure::ExecutionFailed)
            );
        });
    }

    #[test]
    fn held_modifiers_go_by_macos_names() {
        bench(|thread, _| {
            outcome(thread, Action::Hold(Keysym::Super_L));
            outcome(thread, Action::Hold(Keysym::Alt_R));
            outcome(thread, Action::Hold(Keysym::a));
            let (_, held) = thread
                .perform(&"c".to_string(), Action::Hold(Keysym::Shift_L))
                .unwrap();
            assert_eq!(held, ["cmd", "right_option", "shift"]);
        });
    }

    #[test]
    fn the_start_of_an_action_is_its_timestamp() {
        bench(|thread, _| {
            let before = Seconds::now();
            let Outcome::Succeeded { at, .. } =
                outcome(thread, Action::Sleep(Duration::from_millis(30)))
            else {
                panic!()
            };
            assert!(at.0 >= before.0 && at.0 - before.0 < 0.02);
            let until = Seconds(Seconds::now().0 + 0.03);
            let start = Instant::now();
            assert!(succeeded(outcome(thread, Action::Wait(until))));
            assert!(start.elapsed() >= Duration::from_millis(25));
        });
    }

    #[test]
    fn the_hands_own_input_is_theirs_until_the_call_ends() {
        // Text waits for an input method before it types, and its keys
        // reach the compositor at the end of the call: stamped only before
        // it, they were taken for the user's.
        bench(|thread, _| {
            let start = Instant::now();
            assert!(succeeded(outcome(thread, Action::Text("slow".into()))));
            let echo = thread.witness.last_echo().unwrap();
            assert!(
                echo >= start + SLOW,
                "stamped {:?} into a {SLOW:?} call",
                echo - start
            );
        });
    }

    #[test]
    fn a_move_past_the_edge_stops_on_the_shared_output() {
        // The pointer must not leave the shared output for its neighbour.
        bench(|thread, bench| {
            outcome(thread, to(2000.0, -50.0));
            assert_eq!(*bench.tape.lock().unwrap(), ["move 1439,0"]);
            assert_eq!(thread.witness.pointer(), Some((1439.0, 0.0)));
        });
    }

    #[test]
    fn an_abort_answers_what_waits_and_lets_go_of_everything() {
        // The display changed, the connection was lost or the session ends.
        bench(|thread, bench| {
            thread.guard = Some(Vec::new());
            outcome(thread, to(100.0, 100.0));
            outcome(thread, Action::Hold(Keysym::Shift_L));
            outcome(thread, Action::Drag(Button::Left));
            bench.tape.lock().unwrap().clear();
            posted(bench);
            thread.running = Some(to(300.0, 300.0));
            thread.next = Some(("n".into(), Action::Click(Button::Left)));
            thread.take(ToHands::Abort).unwrap();
            assert_eq!(thread.cut, Some(Cut::User));
            assert!(thread.next.is_none());
            assert_eq!(posted(bench), ["n Interrupted(UserInput)"]);
            assert_eq!(*bench.tape.lock().unwrap(), ["Left false", "Shift_L false"]);
        });
    }

    #[test]
    fn a_takeover_cuts_what_it_covers_and_lets_go_of_everything() {
        bench(|thread, bench| {
            thread.guard = Some(Vec::new());
            outcome(thread, to(100.0, 100.0));
            outcome(thread, Action::Hold(Keysym::Control_L));
            outcome(thread, Action::Drag(Button::Left));
            bench.tape.lock().unwrap().clear();
            // While a move runs.
            thread.running = Some(to(300.0, 300.0));
            thread.take(off(Scope::Pointer)).unwrap();
            thread.running = None;
            assert_eq!(thread.cut, Some(Cut::User));
            assert_eq!(
                *bench.tape.lock().unwrap(),
                ["Left false", "Control_L false"]
            );
            assert!(thread.keys.is_empty() && thread.button.is_none());
            // The pointer scope cuts the model's waits and leaves typing
            // alone.
            thread.cut = None;
            thread.running = Some(Action::Sleep(Duration::from_secs(1)));
            thread.take(off(Scope::Pointer)).unwrap();
            assert_eq!(thread.cut, Some(Cut::User));
            thread.cut = None;
            thread.running = Some(Action::Text("x".into()));
            thread.take(off(Scope::Pointer)).unwrap();
            thread.running = None;
            assert_eq!(thread.cut, None);
            assert!(succeeded(outcome(thread, Action::Text("x".into()))));
            // An action that reaches the hands after the takeover is cut
            // before it starts.
            assert_eq!(outcome(thread, to(5.0, 5.0)), USER_INPUT);
            thread.take(off(Scope::Input)).unwrap();
            assert_eq!(outcome(thread, Action::Text("y".into())), USER_INPUT);
            assert!(succeeded(outcome(thread, Action::Release)));
            thread.take(ToHands::Mode(Mode::Act)).unwrap();
            assert!(succeeded(outcome(thread, to(5.0, 5.0))));
        });
    }

    #[test]
    fn a_takeover_during_a_sleep_interrupts_it() {
        bench(|thread, bench| {
            bench.sender.send(off(Scope::Input)).unwrap();
            assert_eq!(
                outcome(thread, Action::Sleep(Duration::from_secs(5))),
                USER_INPUT
            );
        });
    }

    #[test]
    fn a_pause_takes_nothing_but_letting_go() {
        bench(|thread, _| {
            thread
                .take(ToHands::Mode(Mode::Off {
                    scope: Scope::Input,
                    paused: true,
                }))
                .unwrap();
            assert_eq!(outcome(thread, to(5.0, 5.0)), USER_INPUT);
            assert!(succeeded(outcome(thread, Action::Release)));
            thread.take(ToHands::Mode(Mode::Act)).unwrap();
            assert!(succeeded(outcome(thread, to(5.0, 5.0))));
        });
    }

    #[test]
    fn a_pointer_the_user_took_and_nobody_shows_is_unknown() {
        bench_with(false, |thread, _| {
            thread.guard = Some(Vec::new());
            outcome(thread, to(100.0, 100.0));
            thread.take(off(Scope::Input)).unwrap();
            thread.take(ToHands::Mode(Mode::Act)).unwrap();
            assert_eq!(thread.witness.pointer(), None);
            assert_eq!(outcome(thread, Action::Click(Button::Left)), INVALID);
            // The model's own move makes it known again.
            outcome(thread, to(10.0, 10.0));
            assert!(succeeded(outcome(thread, Action::Click(Button::Left))));
        });
    }

    #[test]
    fn the_cursor_where_the_hands_left_it_is_not_the_user() {
        bench(|thread, bench| {
            outcome(thread, to(300.0, 300.0));
            posted(bench);
            thread.take(ToHands::CursorSeen(305.0, 298.0)).unwrap();
            thread.take(ToHands::CursorSeen(300.0, 300.0)).unwrap();
            // A hidden cursor shows at the origin.
            thread.take(ToHands::CursorSeen(0.0, 0.0)).unwrap();
            assert!(posted(bench).is_empty());
            thread.take(ToHands::CursorSeen(700.0, 500.0)).unwrap();
            assert_eq!(posted(bench), ["cursor 700,500"]);
        });
    }

    #[test]
    fn a_dismissed_sample_is_not_judged_again() {
        bench(|thread, bench| {
            outcome(thread, to(300.0, 300.0));
            posted(bench);
            thread.take(ToHands::CursorSeen(700.0, 500.0)).unwrap();
            thread.take(ToHands::Mode(Mode::Freeze)).unwrap();
            thread.take(ToHands::CursorSeen(700.0, 500.0)).unwrap();
            assert_eq!(posted(bench), ["cursor 700,500", "cursor 700,500"]);
            // Dismissed: the late frame goes on the trail, the pointer
            // stays where the hands put it.
            thread.take(ToHands::Mode(Mode::Act)).unwrap();
            thread.take(ToHands::CursorSeen(700.0, 500.0)).unwrap();
            assert!(posted(bench).is_empty());
            assert_eq!(thread.witness.pointer(), Some((300.0, 300.0)));
            // Confirmed: the pointer is where the stream showed it.
            thread.take(ToHands::CursorSeen(100.0, 800.0)).unwrap();
            thread.take(off(Scope::Pointer)).unwrap();
            assert_eq!(thread.witness.pointer(), Some((100.0, 800.0)));
        });
    }

    #[test]
    fn a_late_frame_of_where_the_stream_showed_the_pointer_is_not_the_user() {
        bench(|thread, bench| {
            // The stream showed the pointer before the hands ever moved it,
            // and again while the user had it.
            for seen in [(700.0, 500.0), (900.0, 600.0)] {
                if thread.witness.pointer().is_none() {
                    thread.take(ToHands::CursorSeen(seen.0, seen.1)).unwrap();
                } else {
                    thread.take(off(Scope::Pointer)).unwrap();
                    thread.take(ToHands::CursorSeen(seen.0, seen.1)).unwrap();
                    thread.take(ToHands::Mode(Mode::Act)).unwrap();
                }
                posted(bench);
                // The hands move it; a frame of the moment before arrives
                // late, after the move's first step.
                thread.running = Some(to(10.0, 10.0));
                thread.pointer_to((640.0, 450.0)).unwrap();
                thread.take(ToHands::CursorSeen(seen.0, seen.1)).unwrap();
                thread.running = None;
                assert_eq!(thread.cut, None);
                assert!(posted(bench).is_empty());
            }
        });
    }

    #[test]
    fn a_review_elapses_continues_or_is_cancelled() {
        bench(|thread, bench| {
            let review = |wait| Action::Review {
                at: (200.0, 100.0),
                wait: Duration::from_millis(wait),
            };
            assert!(matches!(
                outcome(thread, review(20)),
                Outcome::Succeeded {
                    review: Some(ReviewEnd::Elapsed),
                    ..
                }
            ));
            assert!(posted(bench).contains(&"reviewing c".to_string()));
            bench
                .sender
                .send(ToHands::Review(Decision::Continue))
                .unwrap();
            assert!(matches!(
                outcome(thread, review(5000)),
                Outcome::Succeeded {
                    review: Some(ReviewEnd::Continued),
                    ..
                }
            ));
            bench
                .sender
                .send(ToHands::Review(Decision::Cancel))
                .unwrap();
            assert_eq!(
                outcome(thread, review(5000)),
                Outcome::Interrupted(Interruption::ReviewCancelled)
            );
            // A pause cancels it too.
            bench
                .sender
                .send(ToHands::Mode(Mode::Off {
                    scope: Scope::Input,
                    paused: true,
                }))
                .unwrap();
            assert_eq!(
                outcome(thread, review(5000)),
                Outcome::Interrupted(Interruption::ReviewCancelled)
            );
            thread.take(ToHands::Mode(Mode::Act)).unwrap();
            // With no review under way, a decision touches nothing.
            thread.take(ToHands::Review(Decision::Cancel)).unwrap();
            assert!(succeeded(outcome(
                thread,
                Action::Sleep(Duration::from_millis(20))
            )));
        });
    }

    #[test]
    fn a_frozen_review_waits_and_continued_glides_back_to_its_target() {
        bench(|thread, bench| {
            // The user's hand stops the countdown and takes the pointer to
            // the card; they continue there.
            for message in [
                ToHands::Review(Decision::Freeze),
                ToHands::CursorSeen(700.0, 20.0),
                ToHands::Review(Decision::Continue),
            ] {
                bench.sender.send(message).unwrap();
            }
            let review = Action::Review {
                at: (200.0, 100.0),
                wait: Duration::from_millis(30),
            };
            assert!(matches!(
                outcome(thread, review),
                Outcome::Succeeded {
                    review: Some(ReviewEnd::Continued),
                    ..
                }
            ));
            // There at once (nothing known), then back from the card along
            // a glide.
            let moves = moves(bench);
            assert_eq!(moves.first(), Some(&(200.0, 100.0)));
            assert_eq!(moves.last(), Some(&(200.0, 100.0)));
            assert!(moves.len() > 3, "{moves:?}");
            assert!(posted(bench).contains(&"cursor 700,20".to_string()));
        });
    }

    #[test]
    fn a_scroll_is_the_wheel_unscaled_the_desktops_way_round_smoothly_then_ended() {
        bench(|thread, bench| {
            // The model's {dy: -200} is down, {dx: 100} right.
            let start = Instant::now();
            assert!(succeeded(outcome(
                thread,
                Action::Scroll { dx: 100, dy: -200 }
            )));
            assert!(start.elapsed() >= SCROLL_SHORTEST);
            let tape = bench.tape.lock().unwrap();
            assert_eq!(tape.last().unwrap(), "scroll stop");
            let steps: Vec<(f64, f64)> = tape
                .iter()
                .filter_map(|line| line.strip_prefix("scroll "))
                .filter_map(|step| step.split_once(','))
                .map(|(x, y)| (x.parse().unwrap(), y.parse().unwrap()))
                .collect();
            assert!(steps.len() >= 3, "{tape:?}");
            let sum = steps
                .iter()
                .fold((0.0, 0.0), |sum, step| (sum.0 + step.0, sum.1 + step.1));
            assert!(
                (sum.0 - 100.0).abs() < 0.05 && (sum.1 - 200.0).abs() < 0.05,
                "{sum:?}"
            );
            assert!(steps.iter().all(|step| step.0 >= 0.0 && step.1 >= 0.0));
        });
    }

    #[test]
    fn a_second_run_while_one_runs_is_answered_and_not_run() {
        bench(|thread, bench| {
            thread.running = Some(Action::Sleep(Duration::from_secs(1)));
            thread
                .take(ToHands::Run("late".into(), Action::Release))
                .unwrap();
            assert!(thread.next.is_none());
            assert_eq!(posted(bench), ["late Failed(ExecutionFailed)"]);
        });
    }
}
