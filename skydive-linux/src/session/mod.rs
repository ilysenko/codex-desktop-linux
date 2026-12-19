//! One Skydive session, from the request to the goodbye.
//!
//! A session owns everything it opens: the portal session, the pipeline,
//! the hands, the requests in flight. It is a state machine driven by the
//! core: events come in through `handle`, the core's clock through
//! `timeout`, the user's wishes through the other methods. Each of them may
//! say that the session is over; dropping the session then closes what it
//! had open, in the order that matters.
//!
//! Starting goes by stages, each with a deadline, each a task that is
//! dropped with the session: account, permission, picture, hands, offer
//! (ICE), exchange (HTTP), channel, created. A stop at any of them ends the
//! session there and then.
//!
//! **Held** (macOS's instant connect): a session can be started before
//! there is a request, while the composer is open. It goes as far as the
//! server's answer and keeps it, showing nothing; only where the desktop
//! restores the screen share without a dialog. A request [`consume`]s it:
//! the kept answer is applied, and the channel opens at once. An answer
//! kept longer than [`HOLD_LIMIT`] is dropped with the session; one whose
//! memory moved on since its offer, or whose channel does not open, gives
//! way to a regular offer on the same share and hands.
//!
//! The session carries the account's memory (`crate::memory`): it offers
//! the history session and the task state, keeps the server's edits and
//! answers its pages. When the connection drops after `session.created`,
//! or the server closes the session because it ended on its side
//! (`server_closed`, `expired`), the session reconnects on its own: the
//! screen share and the hands stay, the pipeline and the offer are made
//! again, and the offer resumes the same history session. A resume the
//! server refuses is "Couldn’t restore the conversation"; one that cannot
//! connect, "Connection lost".
//!
//! The model ends the session with `computer.stop` (or `hangup`): its
//! result goes, then the goodbye.
//!
//! [`consume`]: Session::consume
//!
//! The model's commands go through the [`executor::Executor`]; this module
//! carries out its effects on the devices, the pipeline and the channel.
//!
//! Who has the devices is the [`Arbiter`]'s to say (`crate::takeover`): the
//! session gives it what the hands' witnesses saw, the user's controls and
//! the clock, and carries out its word as the hands' mode and the
//! executor's gate.

pub mod debug;
pub mod executor;
pub mod link;
pub mod record;
pub mod turn;

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use serde_json::{Value, json};

use crate::clock;
use crate::config;
use crate::desktop::describe::{self, Facts, Keyboard};
use crate::desktop::outputs::shared_output;
use crate::desktop::{Bus, Plan, Rect, Refused, Route, ScreenShare, SharedOutput, survey};
use crate::hands::{FromHands, Hands, Pace, Setup, ToHands};
use crate::issue::{Issue, Kind};
use crate::media::capture::{self, CursorImage};
use crate::media::{self, Media, MediaEvent, NoMedia, Part};
use crate::memory::{self, Conversation, NotRestored};
use crate::picture::{Display, Picture};
use crate::server::Service;
use crate::server::auth::{Credentials, Unavailable};
use crate::server::transport::{self, Answer, ErrorClass, Refusal, Usage};
use crate::server::wire::{self, CloseReason, Incoming, Safety};
use crate::state::{DebugKind, DebugMark, Phase, Review, State, Step};
use crate::takeover::{
    Arbiter, Control, Decision, Mode, Said, SeatWitness, Tuning, Went, Why, Witnesses,
};
use executor::{Effect, Executor, Gate};
use link::Link;
use record::Record;
use turn::Turn;

const ACCOUNT_DEADLINE: Duration = Duration::from_secs(10);
/// From the granted share to its first picture; `pipewiresrc` itself
/// waits without a limit.
const PICTURE_DEADLINE: Duration = Duration::from_secs(8);
const HANDS_DEADLINE: Duration = Duration::from_secs(5);
/// macOS's deadlines: ICE gathering, the data channel after the answer
/// (shorter after a kept one), and `session.created` after the channel.
/// The HTTP exchange keeps its own (20 s).
const ICE_DEADLINE: Duration = Duration::from_secs(8);
const CHANNEL_DEADLINE: Duration = Duration::from_secs(8);
const RESERVED_CHANNEL_DEADLINE: Duration = Duration::from_secs(5);
const CREATED_DEADLINE: Duration = Duration::from_secs(20);
/// How long a held session keeps the server's answer. macOS's own limit
/// is not known; its kept answers were seen used after 3 and 10 s.
pub const HOLD_LIMIT: Duration = Duration::from_secs(30);
/// How long the server has to take an input up (`input.accepted`) before
/// the task counts as not started.
const ACCEPT_DEADLINE: Duration = Duration::from_secs(10);
/// How long the server gets to say goodbye, and the pipeline to run dry.
const CLOSING_DEADLINE: Duration = Duration::from_millis(1500);
const DRAINING_DEADLINE: Duration = Duration::from_millis(500);
/// How often a lost session tries to resume before it gives up, and how
/// long it waits before each try.
const RESUMES: u32 = 3;
const RESUME_WAIT: Duration = Duration::from_secs(1);
/// A command planned on a picture this old says the connection is slow.
const BEHIND: Duration = Duration::from_secs(5);
/// The loss above which the connection is said to be slow, and below
/// which it is no longer: apart, so that it does not come and go.
const SLOW_LOSS: f64 = 0.1;
const FAST_LOSS: f64 = 0.03;

/// Why a session ended badly: what the composer says, and the cause for
/// the log.
#[derive(Debug)]
pub struct Failure {
    pub issue: Issue,
    pub cause: anyhow::Error,
}

fn failed(kind: Kind) -> impl FnOnce(anyhow::Error) -> Failure {
    move |cause| Failure {
        issue: Issue::new(kind),
        cause,
    }
}

/// How a session ended.
pub type Outcome = Result<(), Failure>;
/// Whether a step ended the session (true: in peace).
type Flow = Result<bool, Failure>;

/// What a granted screen share comes to.
pub struct Opened {
    share: ScreenShare,
    plan: Plan,
    shared: SharedOutput,
}

pub enum SessionEvent {
    Credentials {
        renewed: bool,
        credentials: Result<Credentials, Unavailable>,
    },
    Dot(Option<String>),
    Usage(Option<Usage>),
    Share(Result<Box<Opened>, Failure>),
    /// The desktop closed the portal session.
    ShareEnded,
    /// From the pipeline of this generation (a resume makes a new one).
    Media(u32, MediaEvent),
    Hands(FromHands),
    /// The server's answer to the offer.
    Answer(Result<Answer, Refusal>),
}

pub type Post = Arc<dyn Fn(SessionEvent) + Send + Sync>;

/// A step under way; given up when dropped.
struct Task(tokio::task::JoinHandle<()>);

impl Task {
    fn spawn(step: impl Future<Output = ()> + Send + 'static) -> Self {
        Self(tokio::spawn(step))
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Account,
    Permission,
    Picture,
    Hands,
    /// The hands are ready; the offer (ICE) and `dot_id` are awaited.
    Offer,
    Exchange,
    Channel,
    Created,
    Running,
    /// `session.close` is sent; the server's goodbye is awaited.
    Closing,
    /// The pipeline is running dry.
    Draining,
    /// The connection was lost; the next try to resume waits.
    Waiting,
    /// Held: the server's answer is kept until a request comes.
    Held,
}

/// What a session is started with.
pub struct Start {
    pub id: u64,
    pub bus: Option<Bus>,
    pub request: Option<String>,
    pub voice: bool,
    pub instructions: String,
    /// The "Mouse speed" setting.
    pub pace: Pace,
    /// Developer: keep a recording of the session.
    pub record: bool,
    /// Developer: the debug panel is on, and the model is told.
    pub debug: bool,
    /// The desktop leaves Skydive's surfaces out of the picture.
    pub own_hidden: bool,
    /// The account's model (`dot_id`): None to ask for it beside the
    /// permission, else what is known (None: offer without, as after Try
    /// Default). The offer never waits for it.
    pub dot: Option<Option<String>>,
    /// Held: made ahead of a request (see the module's words).
    pub held: bool,
    pub service: Arc<dyn Service>,
    /// The figures of the takeover mechanism.
    pub tuning: Tuning,
    pub post: Post,
}

/// An input the server has not taken up yet.
struct Unaccepted {
    event_id: String,
    text: String,
    by: Instant,
}

pub struct Session {
    // Dropped in this order: the hands let go of what they hold while the
    // devices are still theirs, the pipeline stops reading the stream, and
    // the portal session goes last.
    hands: Option<Hands>,
    media: Option<Media>,
    share: Option<ScreenShare>,
    /// The start step in flight.
    step: Option<Task>,
    side: Vec<Task>,
    share_watch: Option<Task>,

    id: u64,
    post: Post,
    service: Arc<dyn Service>,
    bus: Option<Bus>,
    stage: Stage,
    deadline: Option<Instant>,
    instructions: String,
    pace: Pace,
    record: Record,
    debug: bool,
    own_hidden: bool,
    link: Link,
    /// What the user typed that has not gone to the server yet.
    request: Option<String>,
    voice: bool,
    muted: bool,
    /// The microphone goes to the model.
    sending: bool,
    credentials: Option<Credentials>,
    /// The 401 was answered with renewed credentials once.
    renewed: bool,
    /// `dot_id`: None while asked, then what came (Some(None): nothing).
    dot: Option<Option<String>>,
    /// Made ahead of a request and not consumed yet.
    held: bool,
    /// The server's answer a held session keeps.
    kept: Option<Answer>,
    /// The answer applied was a kept one: a channel that does not open
    /// gives way to a regular offer.
    reserved: bool,
    usage: Option<Usage>,
    plan: Option<Plan>,
    route: Option<Route>,
    shared: Option<SharedOutput>,
    /// The display behind the stream: its pixels and points.
    display: Option<Display>,
    sees_pointer: bool,
    keyboard: Option<Keyboard>,
    offer: Option<String>,
    /// The offer's body, kept for the retry after a renewal.
    asked: Option<Value>,
    /// The session id the answer named; `session.created` must match.
    expected: Option<String>,
    channel_open: bool,
    created: bool,
    pills: Option<Vec<Rect>>,
    executor: Executor,
    arbiter: Arbiter,
    /// The mode the hands were last told.
    mode: Mode,
    /// The user's control cut the model's work, and nothing ran since.
    cut_work: bool,
    locked: bool,
    composer_focused: bool,
    unaccepted: Vec<Unaccepted>,
    /// The model's turn, as the server tells it.
    turn: Turn,
    late_commands: u32,
    /// The account's memory; none where the store could not be used.
    memory: Option<Conversation>,
    /// The connection is being made again for the same conversation.
    resuming: bool,
    /// Tries to resume since the last success.
    resumes: u32,
    /// The pipeline's generation: one more for each pipeline started.
    generation: u32,
    /// What went to the server, for the tests (there is no channel): the
    /// events, the binary frames, and the answers set on the connection.
    #[cfg(test)]
    sent: Vec<Value>,
    #[cfg(test)]
    frames: Vec<Vec<u8>>,
    #[cfg(test)]
    answers: Vec<String>,
}

/// Ask the desktop for the screen: look at it, plan, and open the first
/// route of the plan. This is where a session learns what the desktop is;
/// nothing found earlier is trusted. `quiet`: only where no dialog would
/// ask the user (a held session).
async fn permission(bus: Option<Bus>, quiet: bool) -> Result<Box<Opened>, Failure> {
    let survey = survey(bus.as_ref()).await;
    let plan = survey.plan().map_err(|unsupported| Failure {
        issue: Issue::new(Kind::CaptureFailed).detail(unsupported.reason),
        cause: anyhow!("the desktop does not support Skydive"),
    })?;
    let bus = bus.ok_or_else(|| failed(Kind::CaptureFailed)(anyhow!("no session bus")))?;
    let route = plan.routes[0];
    let metadata = capture::reads_cursor_position()
        && survey.screencast.is_some_and(|cast| cast.cursor_metadata);
    // A token is spent by the attempt, whatever comes of it.
    let token = config::restore::token(route);
    if quiet && token.is_none() {
        return Err(failed(Kind::ScreenCaptureDenied)(anyhow!(
            "the desktop would ask for the screen"
        )));
    }
    config::restore::forget(route);
    let share = ScreenShare::open(&bus, route, metadata, token.as_deref())
        .await
        .map_err(|refused| match refused {
            Refused::Cancelled => {
                failed(Kind::ScreenCaptureDenied)(anyhow!("the portal dialog was dismissed"))
            }
            Refused::NoRemoteInteraction => failed(Kind::RemoteInteraction)(anyhow!(
                "the desktop shared the screen without pointer and keyboard"
            )),
            Refused::Failed(err) => failed(Kind::CaptureFailed)(err),
        })?;
    config::restore::keep(route, share.restore_token.as_deref());
    let outputs = survey
        .wayland
        .map(|wayland| wayland.outputs)
        .unwrap_or_default();
    let shared = shared_output(&share.stream, &outputs).ok_or_else(|| Failure {
        issue: Issue::new(Kind::CaptureFailed).detail("Couldn’t tell which screen is shared."),
        cause: anyhow!(
            "no output matches the stream {:?} among {outputs:?}",
            share.stream
        ),
    })?;
    Ok(Box::new(Opened {
        share,
        plan,
        shared,
    }))
}

/// The display of a stream on an output: the stream's pixels upright, the
/// output's logical size.
/// The shared output as `size` pixels of stream: its points are its
/// logical size, whatever its pixels (the portal states a logical size; the
/// stream comes at the monitor's own), with the sides swapped where the
/// stream is turned the other way.
fn display_of(size: (u32, u32), shared: &SharedOutput) -> Display {
    let (width, height) = (shared.logical.width, shared.logical.height);
    let turned = (size.0 > size.1 && width < height) || (size.0 < size.1 && width > height);
    Display {
        pixels: size,
        points: if turned {
            (height, width)
        } else {
            (width, height)
        },
    }
}

/// The issue for a server error, by macOS's classes.
fn server_issue(code: &str, kind: Option<&str>, message: &str) -> Issue {
    let issue = match (transport::classify(code, kind), code) {
        (_, code) if history_error(code) => Issue::new(Kind::HistoryUnavailable),
        (ErrorClass::Forbidden, _) => Issue::new(Kind::AccessDenied),
        (ErrorClass::ModelUnavailable, _) => Issue::new(Kind::ModelUnavailable),
        (ErrorClass::Transient, "model_busy") => Issue::new(Kind::ModelBusy),
        (ErrorClass::Transient, _) => Issue::new(Kind::ServiceUnavailable),
        (_, "rate_limit_exceeded" | "usage_limit_reached") => Issue::new(Kind::OutOfUsage),
        (_, "service_unavailable_error" | "usage_check_failed") => {
            Issue::new(Kind::ServiceUnavailable)
        }
        _ => Issue::new(Kind::ConnectionFailed),
    };
    issue.detail(message)
}

/// The server's history could not be continued: macOS's error codes for it.
fn history_error(code: &str) -> bool {
    matches!(
        code,
        "history_unavailable"
            | "history_already_started"
            | "history_writer_fenced"
            | "history_checkpoint_failed"
            | "history_store_unavailable"
    )
}

/// Whether a server error ends a running session.
fn ends_session(code: &str, kind: Option<&str>) -> bool {
    history_error(code)
        || !matches!(transport::classify(code, kind), ErrorClass::Other)
        || matches!(
            code,
            "rate_limit_exceeded"
                | "usage_limit_reached"
                | "task_state_conflict"
                | "service_unavailable_error"
                | "usage_check_failed"
        )
}

impl Drop for Session {
    /// Over for good (a lost connection resumes in the same session): a
    /// task still under way waits for the user, as when macOS quits.
    fn drop(&mut self) {
        if let Some(memory) = &mut self.memory {
            memory.ended(memory::now());
        }
    }
}

/// A session starts to show: what the last one left goes.
fn shown(state: &mut State) {
    state.phase = Phase::Starting(Step::Connecting);
    state.title.clear();
    state.thinking = false;
    state.finished = None;
    state.resume_continues = false;
    state.notice = None;
    state.issue = None;
    state.slow_connection = false;
    state.blind = false;
}

impl Session {
    pub fn start(start: Start, state: &mut State) -> Self {
        let post = start.post.clone();
        let credentials = start.service.credentials(false);
        let step = Task::spawn(async move {
            post(SessionEvent::Credentials {
                renewed: false,
                credentials: credentials.await,
            });
        });
        shown(state);
        state.log.restart();
        state.log.add(
            DebugKind::Session,
            if start.held {
                "session starting, held"
            } else {
                "session starting"
            },
        );
        state.link.clear();
        Self {
            hands: None,
            media: None,
            share: None,
            step: Some(step),
            side: Vec::new(),
            share_watch: None,
            id: start.id,
            post: start.post,
            service: start.service,
            bus: start.bus,
            stage: Stage::Account,
            deadline: Some(Instant::now() + ACCOUNT_DEADLINE),
            instructions: start.instructions,
            pace: start.pace,
            record: Record::start(start.record),
            debug: start.debug,
            own_hidden: start.own_hidden,
            link: Link::default(),
            request: start.request,
            voice: start.voice,
            muted: false,
            sending: false,
            credentials: None,
            renewed: false,
            dot: start.dot,
            held: start.held,
            kept: None,
            reserved: false,
            usage: None,
            plan: None,
            route: None,
            shared: None,
            display: None,
            sees_pointer: false,
            keyboard: None,
            offer: None,
            asked: None,
            expected: None,
            channel_open: false,
            created: false,
            pills: None,
            executor: Executor::new(start.tuning.hold),
            arbiter: Arbiter::new(start.tuning, Witnesses::default()),
            mode: Mode::Act,
            cut_work: false,
            locked: false,
            composer_focused: false,
            unaccepted: Vec::new(),
            turn: Turn::default(),
            late_commands: 0,
            memory: None,
            resuming: false,
            resumes: 0,
            generation: 0,
            #[cfg(test)]
            sent: Vec::new(),
            #[cfg(test)]
            frames: Vec::new(),
            #[cfg(test)]
            answers: Vec::new(),
        }
    }

    fn enter(&mut self, stage: Stage, deadline: Option<Duration>) {
        self.stage = stage;
        self.deadline = deadline.map(|within| Instant::now() + within);
    }

    fn ending(&self) -> bool {
        matches!(self.stage, Stage::Closing | Stage::Draining)
    }

    /// The text that did not get through, for Try Again.
    fn unsent(&self) -> Option<String> {
        self.request
            .clone()
            .or_else(|| self.unaccepted.first().map(|input| input.text.clone()))
    }

    /// When the session wants `timeout` called.
    pub fn deadline(&self) -> Option<Instant> {
        let accept = self.unaccepted.iter().map(|input| input.by).min();
        [
            self.deadline,
            accept,
            self.executor.deadline(),
            self.arbiter.deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// The command the devices are carrying out.
    pub fn running(&self) -> Option<&str> {
        self.executor.running()
    }

    /// For `status`.
    pub fn report(&self) -> Value {
        json!({
            "stage": format!("{:?}", self.stage),
            "control": format!("{:?}", self.arbiter.control()),
            "running": self.executor.running(),
            "route": self.route.map(Route::name),
            "shared": self.shared.as_ref().map(|shared| format!("{shared:?}")),
            "picture": self.executor.picture().map(|picture| json!({
                "size": [picture.size.0, picture.size.1],
                "inspect": picture.inspect.map(|size| [size.0, size.1]),
                "display": format!("{:?}", picture.display),
            })),
            "media": self.media.as_ref().map(|media| format!("{:?}", media.equipment())),
            "keyboard": self.keyboard.as_ref().map(|keyboard| format!("{keyboard:?}")),
            "sees_pointer": self.sees_pointer,
            "dot_id": self.dot.as_ref().map(Option::is_some),
            "pills": self.pills.as_ref().map(|pills| {
                pills
                    .iter()
                    .map(|pill| json!([pill.x, pill.y, pill.width, pill.height]))
                    .collect::<Vec<_>>()
            }),
        })
    }

    fn outcome(&self, flow: Flow) -> Option<Outcome> {
        match flow {
            Ok(false) => None,
            Ok(true) => Some(Ok(())),
            Err(mut failure) => {
                failure.issue.unsent = failure.issue.unsent.or_else(|| self.unsent());
                Some(Err(failure))
            }
        }
    }

    pub fn handle(&mut self, event: SessionEvent, state: &mut State) -> Option<Outcome> {
        let flow = self.event(event, state);
        self.outcome(flow)
    }

    /// A deadline passed.
    pub fn timeout(&mut self, state: &mut State) -> Option<Outcome> {
        let now = Instant::now();
        if self.arbiter.deadline().is_some_and(|at| at <= now) {
            self.arbiter.tick(now, state.phase == Phase::Working);
            let flow = self.settle(state);
            if !matches!(flow, Ok(false)) {
                return self.outcome(flow);
            }
        }
        let effects = self.executor.tick(now, &mut state.ink);
        let flow = self.apply(effects, state);
        if !matches!(flow, Ok(false)) {
            return self.outcome(flow);
        }
        // An input the server did not take up: the task did not start.
        if let Some(late) = self.unaccepted.iter().position(|input| input.by <= now) {
            let input = self.unaccepted.remove(late);
            state.log.add(
                DebugKind::Server,
                format!(
                    "the server did not take the request up within {} s",
                    ACCEPT_DEADLINE.as_secs()
                ),
            );
            let mut issue = Issue::new(Kind::TaskNotStarted);
            issue.unsent = Some(input.text);
            state.fail(issue);
        }
        if self.deadline.is_none_or(|deadline| deadline > now) {
            return None;
        }
        self.deadline = None;
        let late = |what: &str| failed(Kind::ConnectionFailed)(anyhow!("{what}"));
        let flow = match self.stage {
            Stage::Waiting => self.resume(state),
            // Kept too long: the server may have given it up.
            Stage::Held => Err(failed(Kind::ConnectionFailed)(anyhow!(
                "the kept answer is {} s old",
                HOLD_LIMIT.as_secs()
            ))),
            Stage::Channel | Stage::Created if self.reserved => {
                self.regular_offer("the kept answer's channel did not open", state)
            }
            Stage::Offer if self.resuming => {
                self.resume_failed(late("ICE gathering did not finish"), state)
            }
            Stage::Channel if self.resuming => {
                self.resume_failed(late("the data channel did not open"), state)
            }
            Stage::Created if self.resuming => self.resume_failed(
                late("no session.created after the data channel opened"),
                state,
            ),
            Stage::Account => Err(failed(Kind::CredentialsUnavailable)(anyhow!(
                "codex app-server did not answer"
            ))),
            Stage::Picture => Err(Failure {
                issue: Issue::new(Kind::CaptureFailed)
                    .detail("The desktop granted screen sharing but sent no picture."),
                cause: anyhow!("no frame from the screen share"),
            }),
            Stage::Hands => {
                self.hands_failed(anyhow!("the devices did not come up in time"), state)
            }
            Stage::Offer => Err(failed(Kind::ConnectionFailed)(anyhow!(
                "ICE gathering did not finish"
            ))),
            Stage::Channel => Err(failed(Kind::ConnectionFailed)(anyhow!(
                "the data channel did not open"
            ))),
            Stage::Created => Err(failed(Kind::ConnectionFailed)(anyhow!(
                "no session.created after the data channel opened"
            ))),
            Stage::Closing => self.drain(),
            Stage::Draining => Ok(true),
            Stage::Permission | Stage::Exchange | Stage::Running => Ok(false),
        };
        self.outcome(flow)
    }

    /// The user's stop or the helper leaving, in macOS's words ("Escape
    /// pressed twice", "Stop shortcut pressed").
    pub fn stop(&mut self, why: &str, state: &mut State) -> Option<Outcome> {
        state.log.add(DebugKind::User, format!("stop: {why}"));
        self.record.write("stop", &json!({ "reason": why }));
        let flow = self.close();
        self.outcome(flow)
    }

    /// Say the turn as it is: under way while the server has its task
    /// active or the devices still carry it out; the model thinking while
    /// nothing of it runs and its last word was not to the user.
    fn mark_turn(&mut self, state: &mut State) {
        if !matches!(state.phase, Phase::Ready | Phase::Working) {
            return;
        }
        // A pause that cut the model's work holds its task even when the
        // model has put it aside: the pill stays, with Continue task.
        let held = self.cut_work
            && matches!(self.arbiter.control(), Control::Paused(pause) if pause.resumable());
        let on = self.turn.on() || self.executor.busy() || held;
        state.phase = if on { Phase::Working } else { Phase::Ready };
        state.thinking = self.turn.on() && self.executor.running().is_none() && !self.turn.said();
        state.title = self.turn.title().to_string();
        state.resume_continues = held;
    }

    /// The turn ended: a task done says so a moment. Work a pause cut is
    /// still the user's to continue unless the task got done.
    fn turn_ended(&mut self, ended: turn::Ended, state: &mut State) {
        state
            .log
            .add(DebugKind::Session, format!("the turn ended ({ended:?})"));
        let paused = matches!(self.arbiter.control(), Control::Paused(pause) if pause.resumable());
        if ended == turn::Ended::Done {
            state.finished = Some(Instant::now());
        }
        if ended == turn::Ended::Done || !paused {
            self.cut_work = false;
        }
    }

    /// Whether the session is held, made ahead of a request.
    pub fn held(&self) -> bool {
        self.held
    }

    /// A held session is wanted: the user's request (or voice) comes. The
    /// kept answer is applied while it is fresh and the memory has not
    /// moved on since its offer; otherwise a regular offer is made on the
    /// same share and hands. A session still on its way goes on as if
    /// started now. `state` is the one shown from now on.
    pub fn consume(
        &mut self,
        request: Option<String>,
        voice: bool,
        state: &mut State,
    ) -> Option<Outcome> {
        self.held = false;
        shown(state);
        state
            .log
            .add(DebugKind::Session, "the held session is taken up");
        self.voice = voice;
        self.listen(state);
        let flow = self.take_up(state);
        let submitted = request.and_then(|text| self.submit(text, state));
        self.outcome(flow).or(submitted)
    }

    fn take_up(&mut self, state: &mut State) -> Flow {
        if self.stage != Stage::Held {
            return Ok(false);
        }
        let kept = self.kept.take();
        let moved_on = self.memory.as_ref().is_some_and(Conversation::moved_on);
        let fresh = self.deadline.is_some_and(|until| Instant::now() < until);
        match kept {
            Some(answer) if fresh && !moved_on => {
                state
                    .log
                    .add(DebugKind::Session, "using the reserved answer");
                self.reserved = true;
                self.apply_answer(answer, RESERVED_CHANNEL_DEADLINE)
            }
            _ if moved_on => self.regular_offer("the memory moved on since the offer", state),
            _ => self.regular_offer("the kept answer is too old", state),
        }
    }

    /// The kept answer cannot be used: a new pipeline and a regular offer,
    /// on the share and hands there are.
    fn regular_offer(&mut self, why: &str, state: &mut State) -> Flow {
        self.reserved = false;
        eprintln!("skydive: {why}: trying a regular offer");
        state
            .log
            .add(DebugKind::Session, format!("{why}: trying a regular offer"));
        self.renew_media(state)
    }

    /// Drop the pipeline and the offer, and start both again on the share
    /// and the hands the session has: what a resume and a regular offer
    /// after a kept one do.
    fn renew_media(&mut self, state: &mut State) -> Flow {
        if let Some(hands) = &self.hands {
            hands.send(ToHands::Abort);
        }
        self.media = None;
        self.step = None;
        self.kept = None;
        self.channel_open = false;
        self.expected = None;
        self.offer = None;
        self.asked = None;
        self.renewed = false;
        let (Some(share), Some(display)) = (self.share.take(), self.display) else {
            return Err(failed(Kind::ConnectionFailed)(anyhow!(
                "no screen share to offer again"
            )));
        };
        let started = self.start_media(&share, display, state);
        self.share = Some(share);
        started?;
        self.listen(state);
        self.enter(Stage::Offer, Some(ICE_DEADLINE));
        Ok(false)
    }

    /// A typed request.
    pub fn submit(&mut self, text: String, state: &mut State) -> Option<Outcome> {
        if text.len() > wire::LONGEST_INPUT {
            let mut issue = Issue::new(Kind::RequestTooLong);
            issue.unsent = Some(text);
            state.fail(issue);
            return None;
        }
        state.log.add(DebugKind::User, debug::quote(&text));
        if !self.created {
            self.request = Some(text);
            return None;
        }
        // A request is the user's word to go: a pause they asked for (or
        // that a long takeover became) ends, else the request would be
        // answered as their input at once. What the pause cut is the new
        // request's to take up.
        let mut flow = Ok(false);
        if matches!(self.arbiter.control(), Control::Paused(pause) if pause.resumable()) {
            self.arbiter.go();
            self.cut_work = false;
            flow = self.settle(state);
        }
        self.turn.clear_title();
        self.turn.asked();
        state.finished = None;
        self.input(text);
        self.link.asked(Instant::now());
        self.mark_turn(state);
        self.outcome(flow)
    }

    /// One input for the model, watched until the server takes it up.
    fn input(&mut self, text: String) {
        let submission = wire::event_id();
        let (event_id, message) = wire::text_input(&text, Some(&submission));
        self.send(message);
        self.unaccepted.push(Unaccepted {
            event_id,
            text,
            by: Instant::now() + ACCEPT_DEADLINE,
        });
    }

    /// The microphone sends while voice is on, not muted, and the
    /// composer does not have the keyboard.
    fn listen(&mut self, state: &mut State) {
        let on = self.voice && !self.muted && !self.composer_focused;
        if !on {
            state.mic_level = 0.0;
        }
        self.link.listening(on);
        let Some(media) = &self.media else {
            return;
        };
        self.sending = on;
        if let Err(err) = media.set_voice(on) {
            eprintln!("skydive: microphone: {err:#}");
            self.no_voice(state);
        }
    }

    /// The microphone failed: back to typing, and say so.
    fn no_voice(&mut self, state: &mut State) {
        self.voice = false;
        self.sending = false;
        state.voice = false;
        state.mic_level = 0.0;
        self.link.listening(false);
        if let Some(media) = &self.media {
            let _ = media.set_voice(false);
        }
        state.notify("Voice unavailable");
    }

    /// The server drops what the model was going to say.
    fn audio_clear(&mut self) {
        if self.created
            && let Some(media) = &self.media
        {
            if let Err(err) = media.send_raw(wire::AUDIO_CLEAR) {
                eprintln!("skydive: audio_clear: {err:#}");
            }
            self.record.write("out", &json!({ "type": "audio_clear" }));
        }
    }

    /// Voice on or off. Off, the server drops what the model was going to
    /// say, as on macOS.
    pub fn set_voice(&mut self, on: bool, state: &mut State) {
        if self.voice && !on {
            self.audio_clear();
        }
        self.voice = on;
        if !on {
            self.muted = false;
            state.muted = false;
        }
        self.listen(state);
    }

    /// Mute the microphone and keep voice on, or let it through again.
    pub fn set_muted(&mut self, muted: bool, state: &mut State) {
        if muted && self.sending {
            self.audio_clear();
        }
        self.muted = muted;
        state.muted = muted;
        self.listen(state);
    }

    pub fn set_pace(&mut self, pace: Pace) {
        self.pace = pace;
        if let Some(hands) = &self.hands {
            hands.send(ToHands::Pace(pace));
        }
    }

    /// The screen locked or unlocked: no input may reach a lock screen,
    /// and the model goes on once it is unlocked.
    pub fn set_locked(&mut self, locked: bool, state: &mut State) -> Option<Outcome> {
        if locked == self.locked {
            return None;
        }
        self.locked = locked;
        state.log.add(
            DebugKind::Session,
            if locked {
                "the screen locked: paused"
            } else {
                "the screen unlocked"
            },
        );
        self.arbiter.pause(Why::Locked, locked);
        let flow = self.settle(state);
        self.outcome(flow)
    }

    /// Continue (the continue shortcut or command, Resume, Continue task,
    /// Continue now): the review under way goes on, the user's control
    /// ends now, or the pause ends. A pause that cut the model's work has
    /// the pill say Continue task, and that asks the model to go on with
    /// its task: nothing else tells it the pause is over.
    pub fn go(&mut self, state: &mut State) -> Option<Outcome> {
        let continues = state.resume_continues;
        let went = self.arbiter.go();
        let flow = self.settle(state);
        if went == Went::Resumed && continues && self.created {
            let title = self.turn.title();
            let request = if title.is_empty() {
                "Continue where you left off.".to_string()
            } else {
                format!("Continue the task \"{title}\" where you left off.")
            };
            state.log.add(DebugKind::User, "continue task");
            self.cut_work = false;
            self.turn.asked();
            self.input(request);
            self.link.asked(Instant::now());
            self.mark_turn(state);
        }
        self.outcome(flow)
    }

    /// Pause until Resume.
    pub fn pause(&mut self, state: &mut State) -> Option<Outcome> {
        self.arbiter.pause(Why::Asked, true);
        let flow = self.settle(state);
        self.outcome(flow)
    }

    /// The pause shortcut and command: pause, or resume a pause.
    pub fn toggle_pause(&mut self, state: &mut State) -> Option<Outcome> {
        match self.arbiter.control() {
            Control::Paused(pause) if pause.resumable() => self.go(state),
            _ => self.pause(state),
        }
    }

    /// The user just worked Skydive itself (a shortcut, its pill, its
    /// composer): the input the seat saw a moment ago was that.
    pub fn excuse(&mut self, state: &mut State) -> Option<Outcome> {
        self.arbiter.excuse(Instant::now());
        let flow = self.settle(state);
        self.outcome(flow)
    }

    /// The review card's Cancel.
    pub fn cancel_review(&mut self, state: &mut State) -> Option<Outcome> {
        self.arbiter.cancel_review();
        let flow = self.settle(state);
        self.outcome(flow)
    }

    /// Where the surfaces put Skydive's pills on the shared output, in its
    /// points; nothing when they are not on it.
    pub fn placed(&mut self, pills: Option<Vec<Rect>>) {
        if self.shared.is_none() {
            return;
        }
        let pills = pills.unwrap_or_default();
        if let Some(hands) = &self.hands {
            hands.send(ToHands::Guard(pills.clone()));
        }
        self.pills = Some(pills);
    }

    /// The composer took the keyboard or gave it back. While it has it the
    /// model's voice is dropped, the microphone pauses, and the model is
    /// paused, as on macOS.
    pub fn composer_focus(&mut self, focused: bool, state: &mut State) -> Option<Outcome> {
        if focused == self.composer_focused {
            return None;
        }
        self.composer_focused = focused;
        if focused {
            self.audio_clear();
        }
        self.arbiter.pause(Why::Composer, focused);
        let flow = self.settle(state);
        self.listen(state);
        self.outcome(flow)
    }

    /// Carry out who has the devices, as the arbiter says: the hands' mode,
    /// the executor's gate, the review, the pill.
    fn settle(&mut self, state: &mut State) -> Flow {
        let control = self.arbiter.control();
        let mode = control.mode();
        if mode != self.mode {
            self.mode = mode;
            if let Some(hands) = &self.hands {
                hands.send(ToHands::Mode(mode));
            }
        }
        self.tell(state);
        state.control = control;
        let (gate, last) = self.gate();
        let effects = self.executor.control(gate, last, &mut state.ink);
        self.apply(effects, state)
    }

    /// The executor's gate as the arbiter has it, and the user's last input
    /// on the server's clock.
    fn gate(&self) -> (Gate, Option<u64>) {
        let gate = match self.arbiter.control() {
            Control::Model | Control::Suspect { .. } => Gate::Open,
            Control::User { scope, .. } | Control::Returning { scope, .. } => Gate::Held(scope),
            Control::Paused(_) => Gate::Paused,
        };
        let last = self.arbiter.last_input().map(clock::ntp_ms_of_instant);
        (gate, last)
    }

    /// What the arbiter said: the review's fate to the hands, the
    /// transitions to the log and the recording.
    fn tell(&mut self, state: &mut State) {
        for said in self.arbiter.said() {
            match said {
                Said::Note(text) => {
                    self.record.write("control", &json!(text));
                    state.log.add(DebugKind::User, text);
                }
                Said::Review(decision) => {
                    if let Some(hands) = &self.hands {
                        hands.send(ToHands::Review(decision));
                    }
                    // A decision takes the card away: the review closes
                    // on the user's word.
                    match decision {
                        Decision::Freeze => {
                            if let Some(review) = &mut state.review {
                                review.frozen = true;
                            }
                        }
                        Decision::Continue | Decision::Cancel => state.review = None,
                    }
                }
            }
        }
    }

    /// The portal changed hands on the bus: its sessions are gone with it.
    pub fn portal_changed(&mut self) -> Option<Outcome> {
        let had_portal = self.share.is_some() || self.stage == Stage::Permission;
        (had_portal && !self.ending()).then(|| {
            Err(Failure {
                issue: Issue::new(Kind::CaptureFailed)
                    .detail("The desktop’s screen-sharing service restarted."),
                cause: anyhow!("xdg-desktop-portal was restarted"),
            })
        })
    }

    fn send(&mut self, message: Value) {
        #[cfg(test)]
        self.sent.push(message.clone());
        self.record.write("out", &message);
        self.link.sent();
        if let Some(media) = &self.media
            && let Err(err) = media.send(&message)
        {
            eprintln!("skydive: the data channel: {err:#}");
        }
    }

    /// Carry out what the executor wants.
    fn apply(&mut self, effects: Vec<Effect>, state: &mut State) -> Flow {
        if effects.is_empty() {
            self.mark_turn(state);
            return Ok(false);
        }
        let mut flow = Ok(false);
        for effect in effects {
            match effect {
                Effect::Send(message) => self.send(message),
                Effect::Hands(id, action) => {
                    self.cut_work = false;
                    match &self.hands {
                        Some(hands) => hands.send(ToHands::Run(id, action)),
                        None => eprintln!("skydive: no hands for {id}"),
                    }
                }
                Effect::Stream(id, stream) => {
                    if let Some(hands) = &self.hands {
                        hands.send(ToHands::Stream(id, stream));
                    }
                }
                Effect::CancelReview => {
                    self.arbiter.cancel_review();
                    self.tell(state);
                }
                Effect::Inspect(size) => {
                    if let Some(media) = &self.media {
                        media.inspect(size);
                    }
                    state.log.add(
                        DebugKind::Session,
                        format!("inspect: frames at {}×{}", size.0, size.1),
                    );
                }
                Effect::InspectDone => {
                    if let Some(media) = &self.media {
                        media.inspect_done();
                    }
                }
                // The model is done; the goodbye follows its result.
                Effect::End => {
                    if self.turn.stopped() {
                        self.turn_ended(turn::Ended::Done, state);
                    }
                    flow = self.close();
                }
                Effect::Began(id, _) => state.log.mark(&id, DebugMark::Running),
                Effect::Ended(id, outcome) => {
                    if self.executor.reviewing().is_none() {
                        state.review = None;
                    }
                    let users = matches!(
                        outcome,
                        wire::Outcome::Interrupted(wire::Interruption::UserInput)
                            | wire::Outcome::Skipped(wire::Skip::StaleContext)
                    );
                    if users && self.arbiter.control() != Control::Model {
                        self.cut_work = true;
                    }
                    state
                        .log
                        .mark(&id, DebugMark::Ended(outcome.status(), outcome.code()));
                }
                Effect::Note(text) => {
                    eprintln!("skydive: {text}");
                    state.log.add(DebugKind::Session, text);
                }
            }
        }
        self.mark_turn(state);
        flow
    }

    fn event(&mut self, event: SessionEvent, state: &mut State) -> Flow {
        match event {
            SessionEvent::Credentials {
                renewed,
                credentials,
            } => {
                let credentials = credentials.map_err(|unavailable| match unavailable {
                    Unavailable::SignIn => failed(Kind::SignIn)(anyhow!("codex is not signed in")),
                    Unavailable::NetworkRequirements => failed(Kind::NetworkRequirements)(anyhow!(
                        "codex network requirements block chatgpt.com"
                    )),
                    Unavailable::Failed(err) if renewed => failed(Kind::CredentialsNotRenewed)(err),
                    Unavailable::Failed(err) => failed(Kind::CredentialsUnavailable)(err),
                })?;
                if renewed {
                    // The account must stay the one the session began with.
                    if self
                        .credentials
                        .as_ref()
                        .is_some_and(|old| old.account_id != credentials.account_id)
                    {
                        return Err(failed(Kind::AccountChanged)(anyhow!(
                            "the renewed credentials are another account's"
                        )));
                    }
                    self.credentials = Some(credentials);
                    return self.exchange();
                }
                self.memory = Some(Conversation::open(&credentials.account_id));
                self.credentials = Some(credentials.clone());
                self.ask_on_the_side(credentials);
                let (bus, post, quiet) = (self.bus.clone(), self.post.clone(), self.held);
                self.step = Some(Task::spawn(async move {
                    post(SessionEvent::Share(permission(bus, quiet).await));
                }));
                self.enter(Stage::Permission, None);
                state.phase = Phase::Starting(Step::Permission);
                state.log.add(DebugKind::Session, "asking for the screen");
            }
            SessionEvent::Dot(dot) => {
                state.log.add(
                    DebugKind::Session,
                    if dot.is_some() {
                        "dot_id: the account has a model"
                    } else {
                        "dot_id: none"
                    },
                );
                // Too late for an offer already made: it went without.
                self.dot = Some(dot);
            }
            SessionEvent::Usage(usage) => {
                if let Some(usage) = &usage {
                    state.using_credits = usage.using_credits;
                }
                self.usage = usage;
            }
            SessionEvent::Share(opened) => {
                self.step = None;
                return self.picture(*opened?, state);
            }
            SessionEvent::ShareEnded if self.ending() => {}
            SessionEvent::ShareEnded => {
                return Err(Failure {
                    issue: Issue::new(Kind::CaptureFailed)
                        .detail("The desktop stopped sharing the screen."),
                    cause: anyhow!("the desktop closed the screen share"),
                });
            }
            SessionEvent::Media(generation, event) => {
                // What a pipeline left behind says nothing of the new one.
                if generation == self.generation {
                    return self.media_event(event, state);
                }
            }
            SessionEvent::Hands(event) => return self.hands_event(event, state),
            SessionEvent::Answer(answer) => {
                let flow = self.answered(answer, state);
                return match flow {
                    Err(failure) if self.resuming => self.resume_failed(failure, state),
                    flow => flow,
                };
            }
        }
        Ok(false)
    }

    /// `dot_id` (where not known) and the usage, asked beside the
    /// permission.
    fn ask_on_the_side(&mut self, credentials: Credentials) {
        if self.dot.is_none() {
            let (post, dot) = (
                self.post.clone(),
                self.service.primary_dot(credentials.clone()),
            );
            self.side.push(Task::spawn(async move {
                post(SessionEvent::Dot(dot.await));
            }));
        }
        let (post, usage) = (self.post.clone(), self.service.usage(credentials));
        self.side.push(Task::spawn(async move {
            post(SessionEvent::Usage(usage.await));
        }));
    }

    fn picture(&mut self, opened: Opened, state: &mut State) -> Flow {
        let Opened {
            mut share,
            plan,
            shared,
        } = opened;
        let display = display_of(share.stream.size, &shared);
        let picture = Picture::of(display);
        self.display = Some(display);
        self.sees_pointer = share.stream.cursor_metadata;
        self.link.picture(picture);
        state.log.add(
            DebugKind::Session,
            format!(
                "sharing {} ({}×{} px, {}×{} pt): {}",
                shared.name.as_deref().unwrap_or("the screen"),
                display.pixels.0,
                display.pixels.1,
                display.points.0,
                display.points.1,
                picture.header(),
            ),
        );
        state.shared = Some(shared.clone());
        state.display = display.points;
        state.phase = Phase::Starting(Step::Connecting);

        self.start_media(&share, display, state)?;
        let (post, ended) = (self.post.clone(), share.ended());
        self.share_watch = Some(Task::spawn(async move {
            ended.await;
            post(SessionEvent::ShareEnded);
        }));
        self.share = Some(share);
        self.plan = Some(plan);
        self.shared = Some(shared);
        self.listen(state);
        self.enter(Stage::Picture, Some(PICTURE_DEADLINE));
        Ok(false)
    }

    /// The pipeline on the shared stream: capture, encoders, the peer
    /// connection and its data channel.
    fn start_media(
        &mut self,
        share: &ScreenShare,
        display: Display,
        state: &mut State,
    ) -> Result<(), Failure> {
        let cursor = self
            .sees_pointer
            .then(|| CursorImage::write(&config::runtime_dir(), self.id))
            .transpose()
            .map_err(failed(Kind::CaptureFailed))?;
        let pipewire = share
            .pipewire
            .try_clone()
            .map_err(|err| failed(Kind::CaptureFailed)(err.into()))?;
        self.generation += 1;
        let (post, generation) = (self.post.clone(), self.generation);
        let media = Media::start(
            media::Setup {
                pipewire,
                stream: &share.stream,
                points: display.points,
                cursor,
            },
            move |event| post(SessionEvent::Media(generation, event)),
        )
        .map_err(|no| match no {
            NoMedia::NoEncoder => Failure {
                issue: Issue::new(Kind::CaptureFailed)
                    .detail("Skydive needs an H.264 video encoder: install GStreamer’s x264 or OpenH264 plugin.")
                    .technical("No H.264 video encoder."),
                cause: anyhow!("GStreamer has none of the H.264 encoders Skydive uses"),
            },
            NoMedia::Failed(err) => failed(Kind::CaptureFailed)(err),
        })?;
        let equipment = media.equipment();
        self.link.equipment(equipment);
        state.log.add(
            DebugKind::Session,
            format!(
                "video: {}, {} scaling; microphone: {}",
                equipment.encoder.element(),
                equipment.scaler.name(),
                if equipment.microphone { "yes" } else { "none" },
            ),
        );
        self.media = Some(media);
        Ok(())
    }

    /// The conversation is cut off mid-session (the connection dropped,
    /// or the server ended the session on its side): make it again for the
    /// same conversation, after a pause, unless that was tried enough.
    /// `issue` is what the user is told when it cannot be.
    fn lost(&mut self, cause: anyhow::Error, issue: Issue, state: &mut State) -> Flow {
        let resumable = self
            .memory
            .as_ref()
            .is_some_and(|memory| memory.store().current.is_some());
        if !resumable || self.resumes >= RESUMES {
            return Err(Failure { issue, cause });
        }
        eprintln!("skydive: {cause:#}; resuming");
        state.log.add(
            DebugKind::Session,
            format!("{cause:#}: resuming the conversation"),
        );
        // What the model was doing stops; nothing can be answered on the
        // dead channel.
        if let Some(hands) = &self.hands {
            hands.send(ToHands::Abort);
        }
        self.media = None;
        self.generation += 1;
        self.step = None;
        self.executor = Executor::new(self.arbiter.tuning().hold);
        let (gate, last) = self.gate();
        self.executor.control(gate, last, &mut state.ink);
        state.review = None;
        state.safety_check = false;
        self.created = false;
        self.channel_open = false;
        self.reserved = false;
        self.resuming = true;
        state.phase = Phase::Starting(Step::Reconnecting);
        self.enter(Stage::Waiting, Some(RESUME_WAIT * (1 << self.resumes)));
        Ok(false)
    }

    /// Try to resume: a new pipeline, whose offer resumes the history.
    fn resume(&mut self, state: &mut State) -> Flow {
        self.resumes += 1;
        state.log.add(
            DebugKind::Session,
            format!("resuming (try {})", self.resumes),
        );
        self.renew_media(state)
    }

    /// A step of a resume failed: the conversation is gone, or the
    /// connection, after the last try.
    fn resume_failed(&mut self, failure: Failure, state: &mut State) -> Flow {
        match failure.issue.kind {
            Kind::HistoryUnavailable => Err(failure),
            Kind::ConnectionFailed | Kind::Disconnected | Kind::ServiceUnavailable => {
                self.lost(failure.cause, Issue::new(Kind::Disconnected), state)
            }
            _ => Err(failure),
        }
    }

    /// Take the pointer and the keyboard on a route.
    fn take_hands(&mut self, route: Route, state: &mut State) -> Flow {
        self.route = Some(route);
        self.enter(Stage::Hands, Some(HANDS_DEADLINE));
        state.log.add(
            DebugKind::Session,
            format!("taking pointer and keyboard ({})", route.name()),
        );
        let (Some(share), Some(shared)) = (&mut self.share, &self.shared) else {
            return Err(failed(Kind::InputFailed)(anyhow!("no screen share")));
        };
        let (eis, clipboard) = match route {
            Route::Portal => (share.eis.take(), share.clipboard.take()),
            Route::Wlr => (None, None),
        };
        if route == Route::Portal && eis.is_none() {
            return self.hands_failed(anyhow!("the portal gave no libei socket"), state);
        }
        let post = self.post.clone();
        let hands = Hands::start(
            Setup {
                route,
                shared: shared.clone(),
                eis,
                clipboard,
                pace: self.pace,
                sees_pointer: self.sees_pointer,
                user_move: self.arbiter.tuning().user_move,
            },
            move |event| post(SessionEvent::Hands(event)),
        )
        .map_err(failed(Kind::InputFailed))?;
        if let Some(pills) = &self.pills {
            hands.send(ToHands::Guard(pills.clone()));
        }
        if self.mode != Mode::Act {
            hands.send(ToHands::Mode(self.mode));
        }
        self.hands = Some(hands);
        Ok(false)
    }

    /// The devices did not come up. Where the portal granted the session
    /// and the compositor has virtual devices too, those are taken for this
    /// session instead.
    fn hands_failed(&mut self, cause: anyhow::Error, state: &mut State) -> Flow {
        self.hands = None;
        let has_other = self
            .plan
            .as_ref()
            .is_some_and(|plan| plan.routes.contains(&Route::Wlr));
        if self.route == Some(Route::Portal) && has_other {
            eprintln!(
                "skydive: no libei devices ({cause:#}); using the virtual pointer and keyboard"
            );
            return self.take_hands(Route::Wlr, state);
        }
        Err(failed(Kind::InputFailed)(cause))
    }

    /// The offer, once there is an SDP and a keyboard; `dot_id` goes if
    /// it is known by then.
    fn connect(&mut self, state: &mut State) -> Flow {
        if self.offer.is_none() {
            return Ok(false);
        }
        let (Some(sdp), Some(keyboard), Some(route), Some(display)) =
            (self.offer.take(), &self.keyboard, self.route, self.display)
        else {
            return Err(failed(Kind::ConnectionFailed)(anyhow!("nothing to offer")));
        };
        let picture = Picture::of(display);
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
        let context = describe::context(&Facts {
            picture: &picture,
            desktop: desktop.as_deref(),
            route,
            keyboard,
            instructions: &self.instructions,
            debug_panel: self.debug,
            own_hidden: self.own_hidden,
        });
        if context.len() > transport::LONGEST_CONTEXT {
            return Err(Failure {
                issue: Issue::new(Kind::RequestTooLong).detail("Shorten your custom instructions."),
                cause: anyhow!(
                    "the context is {} bytes, over the server's {}",
                    context.len(),
                    transport::LONGEST_CONTEXT
                ),
            });
        }
        self.record.write("context", &json!(context));
        let dot_id = self.dot.clone().flatten();
        let memory = match self
            .memory
            .as_mut()
            .map(|memory| memory.offer(self.resuming, memory::now()))
        {
            Some(Ok(offer)) => Some(offer),
            Some(Err(err)) if self.resuming => {
                return Err(failed(Kind::HistoryUnavailable)(err));
            }
            Some(Err(err)) => {
                // The session goes on without memory rather than not at all.
                eprintln!("skydive: memory: {err:#}; this session has none");
                self.memory = None;
                None
            }
            None => None,
        };
        if let Some(memory) = &memory {
            state.log.add(
                DebugKind::Session,
                format!(
                    "memory: history {} #{}{}, state revision {}",
                    memory.history.id,
                    memory.history.number,
                    if memory.history.resume {
                        " (resumed)"
                    } else {
                        ""
                    },
                    memory.revision
                ),
            );
        }
        let offer = transport::offer(&transport::Ask {
            sdp: &sdp,
            context: &context,
            inspect: picture.inspect.is_some(),
            dot_id: dot_id.as_deref(),
            memory: memory.as_ref(),
        });
        // The offer as sent, short of the SDP and of the account's model.
        let mut recorded = offer.clone();
        recorded["transport"]["sdp"] = json!(format!("({} bytes)", sdp.len()));
        if dot_id.is_some() {
            recorded["session"]["dot_id"] = json!("(present)");
        }
        if let Some(session) = recorded["session"].as_object_mut() {
            session.remove("context");
        }
        self.record.write("offer", &recorded);
        self.asked = Some(offer);
        state.log.add(DebugKind::Session, "connecting");
        self.exchange()
    }

    /// Send the offer.
    fn exchange(&mut self) -> Flow {
        let (Some(credentials), Some(body)) = (self.credentials.clone(), self.asked.clone()) else {
            return Err(failed(Kind::ConnectionFailed)(anyhow!("nothing to offer")));
        };
        let (post, answer) = (self.post.clone(), self.service.exchange(credentials, body));
        self.step = Some(Task::spawn(async move {
            post(SessionEvent::Answer(answer.await));
        }));
        self.enter(Stage::Exchange, None);
        Ok(false)
    }

    /// The server's answer to the offer.
    fn answered(&mut self, answer: Result<Answer, Refusal>, state: &mut State) -> Flow {
        self.step = None;
        let answer = match answer {
            Ok(answer) => answer,
            Err(Refusal::Unauthorized) if !self.renewed => {
                self.renewed = true;
                state
                    .log
                    .add(DebugKind::Session, "401: renewing the credentials");
                let (post, credentials) = (self.post.clone(), self.service.credentials(true));
                self.step = Some(Task::spawn(async move {
                    post(SessionEvent::Credentials {
                        renewed: true,
                        credentials: credentials.await,
                    });
                }));
                return Ok(false);
            }
            Err(Refusal::Unauthorized) => {
                return Err(failed(Kind::SignIn)(anyhow!(
                    "the server refused the renewed credentials"
                )));
            }
            Err(Refusal::Server {
                status,
                code,
                class,
                message,
            }) => {
                let mut issue = server_issue(&code, None, &message);
                if class == ErrorClass::Other && status >= 500 {
                    issue = Issue::new(Kind::ServiceUnavailable).detail(&message);
                }
                if issue.kind == Kind::OutOfUsage {
                    issue = self.out_of_usage();
                }
                return Err(Failure {
                    issue,
                    cause: anyhow!("HTTP {status}: {code}: {message}"),
                });
            }
            Err(Refusal::Status(status)) if status >= 500 => {
                return Err(failed(Kind::ServiceUnavailable)(anyhow!(
                    "Transceiver rejected the WebRTC offer (HTTP {status})"
                )));
            }
            Err(refusal) => {
                return Err(Failure {
                    issue: Issue::new(Kind::ConnectionFailed).technical(refusal.to_string()),
                    cause: anyhow!("{refusal}"),
                });
            }
        };
        if self.held {
            state
                .log
                .add(DebugKind::Session, "answer kept for the request");
            self.kept = Some(answer);
            self.enter(Stage::Held, Some(HOLD_LIMIT));
            return Ok(false);
        }
        self.apply_answer(answer, CHANNEL_DEADLINE)
    }

    /// Set the server's answer on the peer connection; the channel opens
    /// within `within`.
    fn apply_answer(&mut self, answer: Answer, within: Duration) -> Flow {
        #[cfg(test)]
        self.answers.push(answer.sdp.clone());
        match &self.media {
            Some(media) => media
                .set_answer(&answer.sdp)
                .map_err(failed(Kind::ConnectionFailed))?,
            None if cfg!(test) => {}
            None => return Err(failed(Kind::ConnectionFailed)(anyhow!("no pipeline"))),
        }
        self.expected = Some(answer.session_id);
        self.enter(Stage::Channel, Some(within));
        Ok(false)
    }

    fn out_of_usage(&self) -> Issue {
        let issue = Issue::new(Kind::OutOfUsage);
        match self.usage.as_ref().and_then(|usage| usage.resets_at) {
            Some(at) => {
                let left = at.saturating_sub(clock::unix_ms_now() / 1000);
                issue.detail(format!(
                    "Resets in {} h {} min.",
                    left / 3600,
                    left % 3600 / 60
                ))
            }
            None => issue,
        }
    }

    /// The display behind the share changed: a new mode, scale or turn.
    fn reshaped(&mut self, size: (u32, u32), state: &mut State) -> Flow {
        let Some(shared) = &self.shared else {
            return Ok(false);
        };
        let display = display_of(size, shared);
        state.log.add(
            DebugKind::Session,
            format!("the shared monitor is now {}×{}", size.0, size.1),
        );
        let before = self.display.replace(display);
        // Only the stream's pixels changed (the portal stated the logical
        // size): the model's points, and what it planned in them, hold.
        if before.is_some_and(|before| before.points == display.points) {
            return Ok(false);
        }
        state.display = display.points;
        if let Some(media) = &self.media {
            media.set_points(display.points);
        }
        if let Some(hands) = &self.hands {
            hands.send(ToHands::Abort);
        }
        let effects = self.executor.display_changed(&mut state.ink);
        self.apply(effects, state)
    }

    fn media_event(&mut self, event: MediaEvent, state: &mut State) -> Flow {
        match event {
            MediaEvent::Stream(size) => {
                self.link.capture(Some(size));
                if self.display.is_some_and(|display| display.pixels != size) {
                    return self.reshaped(size, state);
                }
            }
            MediaEvent::Picture {
                picture,
                captured_ntp_ms,
            } => {
                self.link.picture(picture);
                state
                    .log
                    .add(DebugKind::Session, format!("picture: {}", picture.header()));
                let effects = self
                    .executor
                    .picture_sent(picture, captured_ntp_ms, &mut state.ink);
                let flow = self.apply(effects, state);
                if self.stage == Stage::Picture && matches!(flow, Ok(false)) {
                    let route = self.plan.as_ref().map(|plan| plan.routes[0]);
                    let route =
                        route.ok_or_else(|| failed(Kind::InputFailed)(anyhow!("no plan")))?;
                    return self.take_hands(route, state);
                }
                return flow;
            }
            MediaEvent::Inspecting { size, .. } => state.log.add(
                DebugKind::Session,
                format!("inspect frames at {}×{} going out", size.0, size.1),
            ),
            MediaEvent::Cursor(x, y) => {
                if let Some(picture) = self.executor.picture() {
                    let (x, y) = picture.to_points((x, y));
                    if let Some(hands) = &self.hands {
                        hands.send(ToHands::CursorSeen(x, y));
                    }
                    state.user_pointer = Some((x as f32, y as f32));
                }
            }
            MediaEvent::Offer(sdp) => {
                self.offer = Some(sdp);
                if self.stage == Stage::Offer {
                    return self.connect(state);
                }
            }
            MediaEvent::ChannelOpen => {
                self.channel_open = true;
                state.log.add(DebugKind::Session, "data channel open");
                if self.stage == Stage::Channel {
                    self.enter(Stage::Created, Some(CREATED_DEADLINE));
                }
            }
            MediaEvent::Message(text) => return self.message(&text, state),
            MediaEvent::ChannelClosed if self.ending() => return self.drain(),
            MediaEvent::ChannelClosed => {
                return self.transport_failed(
                    anyhow!("the data channel closed"),
                    "The Transceiver data channel closed.",
                    state,
                );
            }
            MediaEvent::Level(level) => {
                if self.sending {
                    self.link.mic(level);
                    state.mic_level = level;
                }
            }
            MediaEvent::ConnectionFailed(_) if self.ending() => return Ok(true),
            MediaEvent::ConnectionFailed(text) => {
                return self.transport_failed(anyhow!("the connection: {text}"), "", state);
            }
            MediaEvent::Stats(counters) => {
                // Said once the loss is high or commands come late; unsaid
                // only once it is low again.
                let loss = counters.loss.unwrap_or(0.0);
                state.slow_connection = if state.slow_connection {
                    loss > FAST_LOSS || self.late_commands >= 2
                } else {
                    loss > SLOW_LOSS || self.late_commands >= 2
                };
                state.link = self.link.counters(counters, Instant::now());
            }
            // The server tears the connection down right after its goodbye.
            MediaEvent::Error { .. } if self.ending() => return Ok(true),
            MediaEvent::Error {
                part: Part::Capture,
                text,
            } => {
                return Err(Failure {
                    issue: Issue::new(Kind::CaptureFailed).technical(&text),
                    cause: anyhow!("the screen share: {text}"),
                });
            }
            // Without a microphone the session goes on, typed.
            MediaEvent::Error {
                part: Part::Microphone,
                text,
            } => {
                eprintln!("skydive: microphone: {text}");
                self.no_voice(state);
            }
            MediaEvent::Error {
                part: Part::Call,
                text,
            } => {
                return self.transport_failed(anyhow!("the connection: {text}"), "", state);
            }
            MediaEvent::Eos if self.stage == Stage::Draining => return Ok(true),
            MediaEvent::Eos => {
                return Err(Failure {
                    issue: Issue::new(Kind::CaptureFailed)
                        .detail("The desktop stopped sharing the screen."),
                    cause: anyhow!("the screen share ended"),
                });
            }
        }
        Ok(false)
    }

    /// The peer connection or its channel went down (not at the end).
    fn transport_failed(&mut self, cause: anyhow::Error, detail: &str, state: &mut State) -> Flow {
        if self.created || self.resuming {
            return self.lost(cause, Issue::new(Kind::Disconnected), state);
        }
        if self.reserved {
            return self.regular_offer(&format!("the kept answer failed ({cause:#})"), state);
        }
        Err(Failure {
            issue: Issue::new(Kind::ConnectionFailed).technical(detail),
            cause,
        })
    }

    fn hands_event(&mut self, event: FromHands, state: &mut State) -> Flow {
        match event {
            FromHands::Ready { keyboard, seat } if self.stage == Stage::Hands => {
                let witnesses = Witnesses {
                    cursor: self.sees_pointer,
                    seat,
                };
                state.log.add(
                    DebugKind::Session,
                    format!(
                        "pointer and keyboard ready, typing: {:?}; your hand is seen by {}",
                        keyboard.typing,
                        match (witnesses.cursor, seat) {
                            (false, SeatWitness::None) => "nothing: use Pause",
                            (true, SeatWitness::None) => "the pointer only",
                            (false, _) => "the desktop's input report only",
                            (true, _) => "the pointer and the desktop's input report",
                        }
                    ),
                );
                state.blind = witnesses.blind();
                self.arbiter.witnesses(witnesses);
                self.keyboard = Some(keyboard);
                self.enter(Stage::Offer, Some(ICE_DEADLINE));
                return self.connect(state);
            }
            FromHands::Ready { .. } => {}
            FromHands::Done { id, outcome, held } => {
                if self.executor.reviewing() == Some(id.as_str()) {
                    self.arbiter.review_ended();
                }
                let effects = self.executor.done(&id, outcome, held, &mut state.ink);
                return self.apply(effects, state);
            }
            // Ahead of a request, the user's hand is theirs: typing it.
            FromHands::Evidence(_) if self.held => {}
            FromHands::Evidence(evidence) => {
                self.arbiter
                    .evidence(evidence, state.phase == Phase::Working);
                return self.settle(state);
            }
            FromHands::Learned(what) => state.log.add(DebugKind::Session, what),
            FromHands::Keys(keys) => state.keys = Some(keys),
            FromHands::Pointer(glide) => {
                state.pointer = Some(glide);
                state.rested = None;
            }
            FromHands::Clicked => state.clicked = Some(Instant::now()),
            FromHands::Reviewing(id, wait) => {
                let now = Instant::now();
                state.review = Some(Review {
                    action: self.executor.review_action(&id).unwrap_or_default(),
                    from: now,
                    until: now + wait,
                    frozen: false,
                });
                self.arbiter.review_began();
            }
            FromHands::Lost(why) if self.stage == Stage::Hands => {
                return self.hands_failed(anyhow!(why), state);
            }
            FromHands::Lost(_) if self.ending() => {}
            FromHands::Lost(why) => {
                return Err(Failure {
                    issue: Issue::new(Kind::InputFailed)
                        .detail("The desktop took back the pointer and keyboard."),
                    cause: anyhow!(why),
                });
            }
        }
        Ok(false)
    }

    /// One data-channel message. Anything malformed ends the session, as on
    /// macOS.
    fn message(&mut self, text: &str, state: &mut State) -> Flow {
        self.link.received(Instant::now());
        let malformed = |malformed: wire::Malformed| Failure {
            issue: Issue::new(Kind::ConversationEnded).technical(&malformed.0),
            cause: anyhow!("protocol: {}", malformed.0),
        };
        let incoming = Incoming::decode(text).map_err(malformed)?;
        self.record
            .write("in", &serde_json::from_str(text).unwrap_or_default());
        debug::log_incoming(text, &incoming, &mut state.log);
        if let Incoming::Commands { .. } = incoming
            && self.memory.as_ref().is_some_and(Conversation::editing)
        {
            return Err(malformed(wire::Malformed(
                "Command inside an incomplete Skydive state edit.".into(),
            )));
        }
        match incoming {
            Incoming::Created {
                session_id,
                history,
                state_revision,
                window_index,
            } => {
                if self.created {
                    return Err(failed(Kind::ConversationEnded)(anyhow!(
                        "a second session.created"
                    )));
                }
                if self.expected.as_deref() != Some(session_id.as_str()) {
                    return Err(failed(Kind::ConnectionFailed)(anyhow!(
                        "session.created names {session_id}, the answer {:?}",
                        self.expected
                    )));
                }
                if let Some(memory) = &mut self.memory
                    && let Err(not) = memory.created(history.as_ref(), state_revision, window_index)
                {
                    let why = match not {
                        NotRestored::History => {
                            "Skydive did not restore the requested history session."
                        }
                        NotRestored::Revision => {
                            "Skydive did not restore the requested task state revision."
                        }
                    };
                    let kind = if self.resuming {
                        Kind::HistoryUnavailable
                    } else {
                        Kind::ConnectionFailed
                    };
                    return Err(failed(kind)(anyhow!(
                        "{why} (session.created: history {history:?}, state revision {state_revision:?})"
                    )));
                }
                self.created = true;
                self.reserved = false;
                self.enter(Stage::Running, None);
                state.phase = Phase::Ready;
                self.mark_turn(state);
                if std::mem::take(&mut self.resuming) {
                    self.resumes = 0;
                    state
                        .log
                        .add(DebugKind::Session, "the conversation resumed");
                    // What the server had not taken up goes again.
                    for input in std::mem::take(&mut self.unaccepted) {
                        self.turn.asked();
                        self.input(input.text);
                    }
                }
                if let Some(request) = self.request.take() {
                    self.turn.clear_title();
                    self.turn.asked();
                    self.input(request);
                    self.link.asked(Instant::now());
                }
                self.mark_turn(state);
            }
            Incoming::MemoryUpdate(body) => return self.memory_update(body, state),
            Incoming::HistoryRequest {
                origin_revision,
                page_index,
                stream,
            } => self.history_pages(origin_revision, page_index, stream.as_deref()),
            Incoming::AttachmentRequest {
                transfer_id,
                attachment_id,
                ..
            } => {
                let bytes = self
                    .memory
                    .as_ref()
                    .and_then(|memory| memory.attachment(&attachment_id));
                match bytes {
                    Some(bytes) => {
                        for chunk in wire::attachment_chunks(&transfer_id, &attachment_id, &bytes) {
                            self.send(chunk);
                        }
                    }
                    None => self.send(wire::attachment_unavailable(&transfer_id, &attachment_id)),
                }
            }
            Incoming::AttachmentChunk {
                transfer_id,
                attachment_id,
                index,
                count,
                data,
            } => {
                if let Some(memory) = &mut self.memory {
                    memory
                        .attachment_chunk(&transfer_id, &attachment_id, index, count, data)
                        .map_err(|invalid| malformed(wire::Malformed(invalid.0)))?;
                }
            }
            Incoming::AttachmentUnavailable { transfer_id, .. } => {
                if let Some(memory) = &mut self.memory {
                    memory.attachment_unavailable(&transfer_id);
                }
            }
            Incoming::Closed(reason) => {
                if self.ending() {
                    return self.drain();
                }
                let detail = match reason {
                    CloseReason::Expired => "The session expired.",
                    CloseReason::ProtocolError => "ChatGPT ended the session on an error.",
                    CloseReason::ServerClosed | CloseReason::ClientClosed => "",
                };
                let issue = Issue::new(Kind::ConversationEnded).detail(detail);
                let cause = anyhow!("the server closed the session ({reason:?})");
                // The reasons macOS reconnects on (Statsig
                // `skydive-session-end-reconnect`).
                return match reason {
                    CloseReason::ServerClosed | CloseReason::Expired => {
                        self.lost(cause, issue, state)
                    }
                    CloseReason::ProtocolError | CloseReason::ClientClosed => {
                        Err(Failure { issue, cause })
                    }
                };
            }
            Incoming::Label { title, .. } => {
                if let Some(title) = title {
                    self.turn.label(title);
                    self.mark_turn(state);
                }
            }
            Incoming::SafetyStarted { check_id } => {
                state.safety_check = true;
                self.executor.safety_started(check_id);
            }
            Incoming::SafetyFinished {
                check_id, outcome, ..
            } => {
                state.safety_check = false;
                if outcome == Safety::Blocked {
                    state.fail(Issue::new(Kind::SafetyBlocked));
                }
                let effects = self
                    .executor
                    .safety_finished(&check_id, outcome, &mut state.ink);
                return self.apply(effects, state);
            }
            Incoming::ToolCall { call_id } => self.send(wire::tool_not_declared(&call_id)),
            Incoming::Accepted {
                client_event_id, ..
            } => {
                if let Some(after) = self.link.answered(Instant::now()) {
                    state.log.add(
                        DebugKind::Server,
                        format!("taken up {:.1} s after the request", after.as_secs_f32()),
                    );
                }
                self.unaccepted
                    .retain(|input| input.event_id != client_event_id);
                self.mark_turn(state);
            }
            Incoming::Error {
                code,
                message,
                kind,
                client_event_id,
            } => {
                eprintln!("skydive: server error: {code}: {message}");
                // After a memory edit this client could not keep, the
                // server asks for "the committed task snapshot": the same
                // conversation, offered again.
                if code == "task_state_conflict" && self.created && !self.ending() {
                    return self.lost(
                        anyhow!("server error {code}: {message}"),
                        Issue::new(Kind::Disconnected),
                        state,
                    );
                }
                let input = client_event_id.and_then(|id| {
                    let at = self
                        .unaccepted
                        .iter()
                        .position(|input| input.event_id == id)?;
                    Some(self.unaccepted.remove(at))
                });
                if !self.created || ends_session(&code, kind.as_deref()) {
                    let mut issue = server_issue(&code, kind.as_deref(), &message);
                    // The server turned the resumed conversation down.
                    if self.resuming && !self.created {
                        issue = Issue::new(Kind::HistoryUnavailable).detail(&message);
                    }
                    if issue.kind == Kind::OutOfUsage {
                        issue = self.out_of_usage();
                    }
                    issue.unsent = input.map(|input| input.text);
                    return Err(Failure {
                        issue,
                        cause: anyhow!("server error {code}: {message}"),
                    });
                }
                if let Some(input) = input {
                    let mut issue = Issue::new(if code == "oversized" {
                        Kind::RequestTooLong
                    } else {
                        Kind::TaskNotStarted
                    })
                    .detail(&message);
                    issue.unsent = Some(input.text);
                    state.fail(issue);
                }
            }
            Incoming::InspectStarted { capture_ntp_ms } => {
                let effects = self.executor.inspect_started(capture_ntp_ms);
                return self.apply(effects, state);
            }
            Incoming::Commands { batch, updates } => {
                for update in &updates {
                    if let wire::Op::Ready {
                        capture_ntp_ms: Some(capture),
                        ..
                    } = &update.op
                    {
                        let lag =
                            Duration::from_millis(clock::ntp_ms_now().saturating_sub(*capture));
                        self.link.command_lag(lag);
                        self.late_commands = if lag > BEHIND {
                            self.late_commands + 1
                        } else {
                            0
                        };
                    }
                }
                self.turn.commanded();
                let effects = self
                    .executor
                    .commands(batch, updates, &mut state.ink)
                    .map_err(malformed)?;
                return self.apply(effects, state);
            }
            Incoming::Ignored(_) => {}
        }
        Ok(false)
    }

    /// `memory.update`: kept on disk, then answered. Its tasks and items
    /// are also how the turn goes.
    fn memory_update(&mut self, body: memory::UpdateBody, state: &mut State) -> Flow {
        let Some(memory) = &mut self.memory else {
            state
                .log
                .add(DebugKind::Session, "memory: an edit, but no memory offered");
            if let memory::UpdateBody::Whole(mutation) = &body {
                self.turn_update(mutation, state);
            }
            return Ok(false);
        };
        let answer = memory.update(body).map_err(|invalid| Failure {
            issue: Issue::new(Kind::ConversationEnded).technical(&invalid.0),
            cause: anyhow!("protocol: {}", invalid.0),
        })?;
        if let Some((mutation, applied)) = answer {
            state
                .log
                .add(DebugKind::Session, format!("memory: {applied:?}"));
            if let memory::Applied::Rejected { reason, .. } = &applied {
                eprintln!(
                    "skydive: memory: update {} rejected ({reason})",
                    mutation.update_id
                );
            }
            self.send(wire::memory_updated(&mutation.update_id, &applied));
            self.turn_update(&mutation, state);
        }
        Ok(false)
    }

    fn turn_update(&mut self, mutation: &memory::record::Mutation, state: &mut State) {
        if let Some(ended) = self.turn.update(mutation, Instant::now()) {
            self.turn_ended(ended, state);
        }
        self.mark_turn(state);
    }

    /// `memory.history.request`: every page from the one asked for, as
    /// JSON or as the gzip stream.
    fn history_pages(&mut self, origin_revision: i64, page_index: i64, stream: Option<&str>) {
        let Some(memory) = &self.memory else {
            return;
        };
        match memory.pages(origin_revision, page_index, stream) {
            Ok(chunks) => {
                for chunk in chunks {
                    if chunk.binary {
                        let frame = chunk.frame();
                        self.record.write(
                            "out",
                            &json!({ "binary": "memory.history.page", "bytes": frame.len() }),
                        );
                        if let Some(media) = &self.media
                            && let Err(err) = media.send_bytes(&frame)
                        {
                            eprintln!("skydive: the data channel: {err:#}");
                        }
                        #[cfg(test)]
                        self.frames.push(frame);
                    } else {
                        self.send(wire::history_page(&chunk));
                    }
                }
            }
            Err(invalid) => eprintln!("skydive: memory: {invalid}"),
        }
    }

    /// Say goodbye, if there is anybody to say it to.
    fn close(&mut self) -> Flow {
        if self.ending() {
            return Ok(false);
        }
        if !self.channel_open {
            return Ok(true);
        }
        if let Some(hands) = &self.hands {
            hands.send(ToHands::Abort);
        }
        if self.voice {
            self.audio_clear();
        }
        for effect in self.executor.end() {
            if let Effect::Send(message) = effect {
                self.send(message);
            }
        }
        self.send(wire::close());
        self.enter(Stage::Closing, Some(CLOSING_DEADLINE));
        Ok(false)
    }

    /// The conversation is over: let the pipeline run dry.
    fn drain(&mut self) -> Flow {
        if self.stage == Stage::Draining {
            return Ok(false);
        }
        self.hands = None;
        let Some(media) = &self.media else {
            return Ok(true);
        };
        media.close();
        self.enter(Stage::Draining, Some(DRAINING_DEADLINE));
        Ok(false)
    }
}

#[cfg(test)]
mod scenarios;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_errors_become_macos_issues() {
        assert_eq!(server_issue("forbidden", None, "").kind, Kind::AccessDenied);
        assert_eq!(
            server_issue("main_dot_unavailable", None, "").kind,
            Kind::ModelUnavailable
        );
        assert_eq!(
            server_issue("model_busy", Some("service_unavailable_error"), "").kind,
            Kind::ModelBusy
        );
        assert_eq!(
            server_issue("rate_limit_exceeded", None, "").kind,
            Kind::OutOfUsage
        );
        let issue = server_issue("weird", None, "Something odd.");
        assert_eq!(
            (issue.kind, issue.detail.as_deref()),
            (Kind::ConnectionFailed, Some("Something odd."))
        );
        assert!(ends_session("forbidden", None));
        assert!(!ends_session("oversized", None));
    }
}
