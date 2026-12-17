//! The session against the server's messages, in-process: no compositor,
//! no pipeline, no devices. The session is put where `session.created`
//! leaves it; the server's events go in as the data channel delivers them,
//! the hands are a channel that is read back, and what the session sends is
//! kept (`Session::sent`). Each test is one sequence the server and the
//! user play, judged on what reaches the server and the hands.
//!
//! The desktop tests (`tests/`) check what only a desktop makes: the share,
//! the hands' input and the witnesses of the user's hand; these cover the
//! session's reactions that need no desktop, deterministically.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use calloop::channel::Channel;
use serde_json::{Value, json};

use super::*;
use crate::clock::{self, Seconds};
use crate::desktop::describe::Typing;
use crate::hands::{Action, Coord, Hands, Stream, ToHands};
use crate::memory::record::Mutation;
use crate::memory::store::Store;
use crate::server::Asked;
use crate::server::transport::{Answer, Refusal, Usage};
use crate::server::wire::{Interruption, Outcome as Wire, ReviewEnd};
use crate::state::{Tone, TurnButton};
use crate::takeover::Evidence;

/// The server's side of the HTTP exchange, as a test scripts it: each
/// question takes the next answer in its line, or never gets one.
#[derive(Default)]
struct Script {
    credentials: Mutex<VecDeque<Result<Credentials, Unavailable>>>,
    answers: Mutex<VecDeque<Result<Answer, Refusal>>>,
    /// What the session asked, in order: "credentials", "renew", and
    /// "offer <token>" with the offer's body.
    asked: Mutex<Vec<(String, Value)>>,
}

impl Script {
    fn next<T: Send + 'static>(line: &Mutex<VecDeque<T>>) -> Asked<T> {
        match line.lock().unwrap().pop_front() {
            Some(answer) => Box::pin(async move { answer }),
            None => Box::pin(std::future::pending()),
        }
    }

    fn asked(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

impl Service for Script {
    fn credentials(&self, renew: bool) -> Asked<Result<Credentials, Unavailable>> {
        let what = if renew { "renew" } else { "credentials" };
        self.asked.lock().unwrap().push((what.into(), Value::Null));
        Self::next(&self.credentials)
    }
    fn primary_dot(&self, _: Credentials) -> Asked<Option<String>> {
        Box::pin(std::future::pending())
    }
    fn usage(&self, _: Credentials) -> Asked<Option<Usage>> {
        Box::pin(std::future::pending())
    }
    fn exchange(&self, credentials: Credentials, body: Value) -> Asked<Result<Answer, Refusal>> {
        let what = format!("offer {}", credentials.access_token);
        self.asked.lock().unwrap().push((what, body));
        Self::next(&self.answers)
    }
}

fn account(token: &str, account: &str) -> Result<Credentials, Unavailable> {
    Ok(Credentials {
        access_token: token.into(),
        account_id: account.into(),
    })
}

/// A 2560×1440 monitor at scale 1.5... shown at 1920×1080 pixels for
/// 1280×720 points: the picture is 1024×576, one picture pixel 1.25 pt.
const DISPLAY: Display = Display {
    pixels: (1920, 1080),
    points: (1280.0, 720.0),
};

/// What the hands were told, in short.
fn told(message: ToHands) -> String {
    match message {
        ToHands::Run(id, Action::Move { x, y }) => {
            let at = |coord| match coord {
                Coord::Absolute(at) => format!("{at}"),
                Coord::Relative(by) => format!("{by:+}"),
            };
            format!("run {id} move {},{}", at(x), at(y))
        }
        ToHands::Run(id, action) => format!("run {id} {action:?}"),
        ToHands::Stream(id, Stream::Text(text)) => format!("type {id} {text}"),
        ToHands::Stream(id, Stream::End) => format!("typed {id}"),
        ToHands::Mode(mode) => format!("mode {mode:?}"),
        ToHands::Review(decision) => format!("review {decision:?}"),
        ToHands::Abort => "abort".into(),
        ToHands::Guard(_) => "guard".into(),
        ToHands::Pace(pace) => format!("pace {pace:?}"),
        ToHands::CursorSeen(x, y) => format!("cursor {x},{y}"),
    }
}

/// A session after `session.created`, with fake hands.
struct Rig {
    session: Session,
    state: State,
    hands: Channel<ToHands>,
    batch: u64,
    memory: Option<PathBuf>,
    server: Arc<Script>,
    /// What the session's steps posted, waiting for `settle`.
    posted: Arc<Mutex<Vec<SessionEvent>>>,
    runtime: tokio::runtime::Runtime,
}

impl Rig {
    fn new() -> Self {
        Self::with(Tuning::default(), false)
    }

    /// `memory`: the session keeps an account's memory, in a directory of
    /// its own, and has offered it as a fresh session would.
    fn with(tuning: Tuning, memory: bool) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let mut state = State::default();
        let server = Arc::new(Script::default());
        let posted: Arc<Mutex<Vec<SessionEvent>>> = Arc::default();
        let post = posted.clone();
        let mut session = {
            let _inside = runtime.enter();
            Session::start(
                Start {
                    id: 1,
                    bus: None,
                    request: None,
                    voice: false,
                    instructions: String::new(),
                    pace: Pace::Fast,
                    record: false,
                    debug: false,
                    own_hidden: false,
                    dot: Some(None),
                    held: false,
                    service: server.clone(),
                    tuning,
                    post: Arc::new(move |event| post.lock().unwrap().push(event)),
                },
                &mut state,
            )
        };
        let (hands, messages) = Hands::fake();
        session.step = None;
        session.hands = Some(hands);
        session.stage = Stage::Running;
        session.deadline = None;
        session.created = true;
        session.channel_open = true;
        session.expected = Some("S".into());
        session.display = Some(DISPLAY);
        session.shared = Some(SharedOutput {
            name: Some("DP-1".into()),
            logical: Rect {
                x: 0.0,
                y: 0.0,
                width: DISPLAY.points.0,
                height: DISPLAY.points.1,
            },
            transform: crate::desktop::Transform::Normal,
            mapping_id: None,
        });
        session.arbiter.witnesses(Witnesses {
            cursor: true,
            seat: SeatWitness::Level,
        });
        let root = memory.then(|| {
            std::env::temp_dir().join(format!(
                "skydive-session-{}-{}",
                std::process::id(),
                uuid::Uuid::new_v4()
            ))
        });
        if let Some(root) = &root {
            let mut conversation = Conversation::over(Store::open(root, "acct"));
            conversation.offer(false, memory::now()).unwrap();
            session.memory = Some(conversation);
        }
        // The first picture went out a second ago.
        let effects = session.executor.picture_sent(
            Picture::of(DISPLAY),
            clock::ntp_ms_now() - 1000,
            &mut state.ink,
        );
        assert!(effects.is_empty());
        state.phase = Phase::Ready;
        Self {
            session,
            state,
            hands: messages,
            batch: 0,
            memory: root,
            server,
            posted,
            runtime,
        }
    }

    /// Where the hands are ready and the pipeline has its offer: the step
    /// that sends the offer, before any answer.
    fn offering(memory: bool) -> Self {
        let mut rig = Self::with(Tuning::default(), memory);
        rig.server.asked();
        let session = &mut rig.session;
        session.created = false;
        session.channel_open = false;
        session.expected = None;
        session.stage = Stage::Offer;
        session.offer = Some("v=0".into());
        session.keyboard = Some(Keyboard {
            layouts: None,
            typing: Typing::Fields,
        });
        session.route = Some(Route::Wlr);
        session.dot = Some(None);
        session.credentials = account("first", "acct").ok();
        rig
    }

    fn connect(&mut self) -> Option<Outcome> {
        let _inside = self.runtime.enter();
        let flow = self.session.connect(&mut self.state);
        self.session.outcome(flow)
    }

    /// Let the session's steps run, and hand it what they posted, until
    /// nothing more comes or the session is over.
    fn settle(&mut self) -> Option<Outcome> {
        loop {
            self.runtime.block_on(async {
                for _ in 0..8 {
                    tokio::task::yield_now().await;
                }
            });
            let posted = std::mem::take(&mut *self.posted.lock().unwrap());
            if posted.is_empty() {
                return None;
            }
            for event in posted {
                let _inside = self.runtime.enter();
                if let Some(outcome) = self.session.handle(event, &mut self.state) {
                    return Some(outcome);
                }
            }
        }
    }

    /// A message of the server's on the data channel.
    fn server(&mut self, message: Value) -> Option<Outcome> {
        let event = SessionEvent::Media(
            self.session.generation,
            MediaEvent::Message(message.to_string()),
        );
        let _inside = self.runtime.enter();
        self.session.handle(event, &mut self.state)
    }

    /// The next batch, every command ready and planned on a picture
    /// captured `age` ago.
    fn batch_planned(&mut self, age: Duration, commands: &[(&str, Value)]) -> Option<Outcome> {
        self.batch += 1;
        let capture = clock::ntp_ms_now() - age.as_millis() as u64;
        let updates: Vec<Value> = commands
            .iter()
            .map(|(id, command)| {
                json!({"op": "ready", "command_id": id, "command": command,
                       "input_video_capture_ntp_ms": capture})
            })
            .collect();
        self.server(json!({"type": "computer.commands", "batch_seq": self.batch,
                           "updates": updates}))
    }

    /// A batch planned on a fresh picture.
    fn batch(&mut self, commands: &[(&str, Value)]) -> Option<Outcome> {
        self.batch_planned(Duration::from_millis(10), commands)
    }

    fn done(&mut self, id: &str, outcome: Wire) -> Option<Outcome> {
        self.hands_say(FromHands::Done {
            id: id.into(),
            outcome,
            held: Vec::new(),
        })
    }

    fn succeeded(&mut self, id: &str) -> Option<Outcome> {
        self.done(
            id,
            Wire::Succeeded {
                at: Seconds::now(),
                review: None,
            },
        )
    }

    fn hands_say(&mut self, event: FromHands) -> Option<Outcome> {
        let _inside = self.runtime.enter();
        self.session
            .handle(SessionEvent::Hands(event), &mut self.state)
    }

    /// The seat witness saw the user, `ago`.
    fn users_input(&mut self, ago: Duration) -> Option<Outcome> {
        self.hands_say(FromHands::Evidence(Evidence::Seat {
            seen: Instant::now() - ago,
        }))
    }

    /// What the hands were told since the last look.
    fn told(&mut self) -> Vec<String> {
        std::iter::from_fn(|| self.hands.try_recv().ok())
            .map(told)
            .collect()
    }

    /// What went to the server since the last look.
    fn sent(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.session.sent)
    }

    /// The results among what went to the server since the last look, as
    /// "id status[/code]"; the rest is dropped.
    fn results(&mut self) -> Vec<String> {
        self.sent()
            .iter()
            .filter(|message| message["type"] == "computer.command.results")
            .map(|message| {
                let result = &message["results"][0];
                let id = result["command_id"].as_str().unwrap();
                let status = result["status"].as_str().unwrap();
                match result["code"].as_str() {
                    Some(code) => format!("{id} {status}/{code}"),
                    None => format!("{id} {status}"),
                }
            })
            .collect()
    }

    fn timeout(&mut self) -> Option<Outcome> {
        self.session.timeout(&mut self.state)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(root) = &self.memory {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

fn mv(x: i64, y: i64) -> Value {
    json!({"type": "computer.move", "x": {"absolute": x}, "y": {"absolute": y}})
}

fn click() -> Value {
    json!({"type": "computer.click", "button": "left"})
}

fn text(text: &str) -> Value {
    json!({"type": "computer.text", "text": text})
}

fn stop() -> Value {
    json!({"type": "computer.stop"})
}

const CUT: Wire = Wire::Interrupted(Interruption::UserInput);

fn ended(outcome: Option<Outcome>) -> Issue {
    match outcome {
        Some(Err(failure)) => failure.issue,
        other => panic!("the session went on: {:?}", other.map(|o| o.is_ok())),
    }
}

#[test]
fn a_batch_runs_in_display_points_one_command_at_a_time() {
    let mut rig = Rig::new();
    assert!(rig.batch(&[("m", mv(512, 288)), ("c", click())]).is_none());
    // The picture's middle is the display's, in points.
    assert_eq!(rig.told(), ["run m move 640,360"]);
    assert_eq!(rig.state.phase, Phase::Working);
    rig.succeeded("m");
    assert_eq!(rig.results(), ["m succeeded"]);
    assert_eq!(rig.told(), ["run c Click(Left)"]);
    rig.succeeded("c");
    // Every result names what is held, an empty list too.
    let sent = rig.sent();
    assert_eq!(sent[0]["held_modifiers"], json!([]));
    // The stream's pointer, in picture pixels, reaches the cursor witness
    // in the same points: anything else is a hand that is not there.
    let event = SessionEvent::Media(rig.session.generation, MediaEvent::Cursor(512.0, 288.0));
    rig.session.handle(event, &mut rig.state);
    assert_eq!(rig.told(), ["cursor 640,360"]);
}

#[test]
fn the_users_hand_cuts_one_command_skips_the_batch_and_holds_the_next() {
    let mut rig = Rig::new();
    rig.batch(&[("m1", mv(100, 100)), ("c1", click()), ("t1", text("hello"))]);
    assert_eq!(rig.told(), ["run m1 move 125,125"]);
    // A key or a click of the user's on the seat: everything is theirs.
    rig.users_input(Duration::from_millis(500));
    assert_eq!(
        rig.told(),
        ["mode Off { scope: Input, paused: false }"],
        "the hands are told before anything else runs"
    );
    assert_eq!(
        rig.results(),
        ["c1 skipped/stale_context", "t1 skipped/stale_context"]
    );
    // The hands cut what ran: the one interrupted command.
    rig.done("m1", CUT);
    assert_eq!(rig.results(), ["m1 interrupted/user_input"]);
    // The model plans again on a picture after the hand; it waits.
    rig.batch(&[("m2", mv(200, 200))]);
    assert!(rig.told().is_empty() && rig.results().is_empty());
    // The user gives control back (Resume, or the continue shortcut).
    rig.session.go(&mut rig.state);
    assert_eq!(rig.told(), ["mode Act", "run m2 move 250,250"]);
}

#[test]
fn control_comes_back_by_itself_and_what_was_planned_before_the_hand_is_stale() {
    let mut rig = Rig::new();
    rig.batch(&[("m1", mv(100, 100))]);
    rig.told();
    // The user worked a while ago; the model went on planning.
    rig.users_input(Duration::from_secs(4));
    rig.done("m1", CUT);
    rig.results();
    rig.batch_planned(Duration::from_secs(5), &[("old", mv(1, 1))]);
    rig.batch(&[("new", mv(2, 2))]);
    assert!(rig.results().is_empty(), "held while the user has control");
    // Quiet long enough (a second still, then the countdown): control
    // returns without anybody pressing.
    rig.timeout();
    assert!(matches!(rig.state.control, Control::Model));
    assert_eq!(rig.results(), ["old skipped/stale_context"]);
    assert_eq!(
        rig.told(),
        [
            "mode Off { scope: Input, paused: false }",
            "mode Act",
            "run new move 2.5,2.5"
        ]
    );
}

#[test]
fn a_held_command_is_answered_stale_when_the_hold_runs_out() {
    let mut rig = Rig::with(
        Tuning {
            hold: Duration::from_millis(20),
            ..Tuning::default()
        },
        false,
    );
    rig.batch(&[("m0", mv(1, 1))]);
    rig.users_input(Duration::ZERO);
    rig.done("m0", CUT);
    rig.results();
    rig.batch(&[("m", mv(1, 1)), ("t", text("x"))]);
    assert!(rig.results().is_empty());
    std::thread::sleep(Duration::from_millis(25));
    rig.timeout();
    assert_eq!(
        rig.results(),
        ["m skipped/stale_context", "t skipped/stale_context"]
    );
    // Stop and hangup are never held: they end what waits.
    rig.batch(&[("m2", mv(1, 1)), ("s", stop())]);
    assert_eq!(rig.results(), ["m2 skipped/stale_context", "s succeeded"]);
    assert_eq!(rig.state.phase, Phase::Ready);
}

#[test]
fn a_pause_that_cut_the_work_offers_continue_task_which_asks_the_model_to_go_on() {
    let mut rig = Rig::new();
    rig.session
        .submit("tidy the desktop".into(), &mut rig.state);
    rig.sent();
    rig.batch(&[("m1", mv(1, 1)), ("m2", mv(2, 2))]);
    rig.told();
    rig.session.pause(&mut rig.state);
    assert_eq!(rig.told(), ["mode Off { scope: Input, paused: true }"]);
    rig.done("m1", CUT);
    assert_eq!(
        rig.results(),
        ["m1 interrupted/user_input", "m2 interrupted/user_input"]
    );
    rig.batch(&[("m3", mv(3, 3))]);
    assert_eq!(rig.results(), ["m3 interrupted/user_input"]);
    // The pill says what Resume will do: the model is asked to go on.
    assert!(rig.state.resume_continues);
    let line = rig.state.snapshot(Instant::now()).status.unwrap();
    assert_eq!(line.turn, Some(TurnButton::ContinueTask));
    rig.session.go(&mut rig.state);
    let sent = rig.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        (&sent[0]["type"], &sent[0]["text"]),
        (
            &json!("input.text.append"),
            &json!("Continue where you left off.")
        )
    );
    assert_eq!(rig.told(), ["mode Act"]);
    assert_eq!(rig.state.phase, Phase::Working);
    assert!(!rig.state.resume_continues);
}

#[test]
fn resume_says_nothing_for_the_user_unless_the_pause_cut_work() {
    // Paused while nothing ran: nothing was cut, Resume only resumes.
    let mut rig = Rig::new();
    rig.session.submit("look around".into(), &mut rig.state);
    rig.sent();
    rig.session.pause(&mut rig.state);
    let line = rig.state.snapshot(Instant::now()).status.unwrap();
    assert_eq!(line.turn, Some(TurnButton::Resume));
    rig.session.go(&mut rig.state);
    assert!(rig.sent().is_empty());
    // The composer's pause ends when it lets the keyboard go, not on Resume.
    let mut rig = Rig::new();
    rig.session.composer_focus(true, &mut rig.state);
    rig.batch(&[("m", mv(1, 1))]);
    assert_eq!(rig.results(), ["m interrupted/user_input"]);
    rig.session.go(&mut rig.state);
    rig.batch(&[("m2", mv(1, 1))]);
    assert_eq!(rig.results(), ["m2 interrupted/user_input"]);
    rig.session.composer_focus(false, &mut rig.state);
    rig.batch(&[("m3", mv(1, 1))]);
    assert!(rig.told().contains(&"run m3 move 1.25,1.25".to_string()));
}

fn tasks(rig: &mut Rig, id: &str, tasks: Value, items: &[&str]) {
    let items: Vec<Value> = items
        .iter()
        .enumerate()
        .map(|(i, kind)| {
            json!({"id": format!("{id}-{i}"), "kind": kind, "task_ids": [],
                "created": 1.0, "expires_at": 9e9, "revision": 1})
        })
        .collect();
    let edit = json!({"update_id": id, "base_revision": 0, "next_task_id": 50,
        "upsert_tasks": tasks, "delete_task_ids": [], "upsert_files": [],
        "delete_file_ids": [], "upsert_items": items});
    rig.server(json!({"type": "memory.update", "update": edit}));
}

fn task(id: i64, state: &str, title: &str, reason: Option<&str>) -> Value {
    json!({"id": id, "title": title, "request": "", "source": "typed",
        "state": state, "hidden": false, "created": 1.0, "reason": reason})
}

#[test]
fn the_turn_is_the_servers_task_not_a_guess_from_quiet() {
    let mut rig = Rig::new();
    rig.session
        .submit("open the settings".into(), &mut rig.state);
    assert_eq!(rig.state.phase, Phase::Working);
    // Nothing runs on the desktop: the model is working it out.
    assert!(rig.state.thinking);
    tasks(
        &mut rig,
        "u1",
        json!([task(43, "active", "", None)]),
        &["user_text"],
    );
    tasks(
        &mut rig,
        "u2",
        json!([task(43, "active", "Settings", None)]),
        &["reasoning"],
    );
    assert_eq!(rig.state.title, "Settings");
    // A long quiet changes nothing: the task is active.
    let line = rig
        .state
        .snapshot(Instant::now() + Duration::from_secs(30))
        .status
        .unwrap();
    assert_eq!((line.turn, line.stop), (Some(TurnButton::Pause), true));
    rig.batch(&[("m", mv(1, 1))]);
    assert!(!rig.state.thinking, "a command runs");
    rig.succeeded("m");
    rig.results();
    assert!(rig.state.thinking);
    // The model says something to the user: it waits for them, no shimmer,
    // and the turn goes on.
    tasks(&mut rig, "u3", json!([]), &["assistant_text"]);
    assert!(!rig.state.thinking);
    assert_eq!(rig.state.phase, Phase::Working);
    tasks(
        &mut rig,
        "u4",
        json!([task(43, "done", "Settings", Some("success"))]),
        &[],
    );
    assert_eq!(rig.state.phase, Phase::Ready);
    let line = rig.state.snapshot(Instant::now()).status.unwrap();
    assert_eq!((line.text.as_str(), line.tone), ("Settings", Tone::Done));
    assert!(line.turn.is_none() && !line.stop);
}

#[test]
fn a_task_the_model_puts_aside_while_paused_stays_on_the_pill_to_continue() {
    let mut rig = Rig::new();
    rig.session
        .submit("tidy the desktop".into(), &mut rig.state);
    rig.sent();
    tasks(
        &mut rig,
        "u1",
        json!([task(43, "active", "Tidy", None)]),
        &["reasoning"],
    );
    rig.batch(&[("m1", mv(1, 1))]);
    rig.told();
    rig.session.pause(&mut rig.state);
    rig.done("m1", CUT);
    rig.results();
    // The model gives up on its task while paused: it is held, not over.
    tasks(
        &mut rig,
        "u2",
        json!([task(43, "queued", "Tidy", Some("interrupted"))]),
        &["assistant_text"],
    );
    assert_eq!(rig.state.phase, Phase::Working);
    let line = rig.state.snapshot(Instant::now()).status.unwrap();
    assert_eq!(line.text, "Paused");
    assert_eq!(
        (line.turn, line.stop),
        (Some(TurnButton::ContinueTask), true)
    );
    rig.session.go(&mut rig.state);
    let sent = rig.sent();
    assert_eq!(
        sent[0]["text"],
        json!("Continue the task \"Tidy\" where you left off.")
    );
    assert_eq!(rig.state.phase, Phase::Working);
}

#[test]
fn a_request_while_paused_ends_the_pause_and_runs() {
    let mut rig = Rig::new();
    rig.session.pause(&mut rig.state);
    rig.told();
    assert!(
        rig.session
            .submit("open the mail".into(), &mut rig.state)
            .is_none()
    );
    // The user's request is their word to go: nothing more for them.
    let sent = rig.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["text"], json!("open the mail"));
    assert_eq!(rig.told(), ["mode Act"]);
    assert!(matches!(rig.state.control, Control::Model));
    rig.batch(&[("m", mv(1, 1))]);
    assert_eq!(rig.told(), ["run m move 1.25,1.25"]);
}

#[test]
fn a_review_is_frozen_by_the_hand_and_continued_from_the_card() {
    let mut rig = Rig::new();
    rig.batch(&[(
        "r",
        json!({"type": "computer.confirm", "at": [512, 288], "ms": 3000, "action": "send it"}),
    )]);
    assert_eq!(
        rig.told(),
        ["run r Review { at: (640.0, 360.0), wait: 3s }"]
    );
    rig.hands_say(FromHands::Reviewing("r".into(), Duration::from_secs(3)));
    assert_eq!(rig.state.review.as_ref().unwrap().action, "send it");
    // Other commands are refused while it counts down.
    rig.batch(&[("m", mv(1, 1))]);
    assert_eq!(rig.results(), ["m failed/invalid_command"]);
    // The user's hand on the way to the card freezes it; nothing is taken.
    rig.users_input(Duration::ZERO);
    assert_eq!(rig.told(), ["review Freeze"]);
    assert!(rig.state.review.as_ref().unwrap().frozen);
    assert!(matches!(rig.state.control, Control::Model));
    // Continue now.
    rig.session.go(&mut rig.state);
    assert_eq!(rig.told(), ["review Continue"]);
    assert!(rig.state.review.is_none());
    rig.done(
        "r",
        Wire::Succeeded {
            at: Seconds::now(),
            review: Some(ReviewEnd::Continued),
        },
    );
    let sent = rig.sent();
    assert_eq!(sent[0]["results"][0]["output"]["review"], "continued");
    // The approved click is the model's next command.
    rig.batch(&[("c", click())]);
    assert_eq!(rig.told(), ["run c Click(Left)"]);
}

#[test]
fn a_cancelled_review_is_cancelled_in_the_hands() {
    let mut rig = Rig::new();
    rig.batch(&[(
        "r",
        json!({"type": "computer.confirm", "at": [5, 5], "ms": 3000, "action": "pay"}),
    )]);
    rig.hands_say(FromHands::Reviewing("r".into(), Duration::from_secs(3)));
    rig.told();
    rig.session.cancel_review(&mut rig.state);
    assert_eq!(rig.told(), ["review Cancel"]);
    rig.done("r", Wire::Interrupted(Interruption::ReviewCancelled));
    assert_eq!(rig.results(), ["r interrupted/review_cancelled"]);
    assert!(rig.state.review.is_none());
}

#[test]
fn a_pause_cancels_the_review_under_way() {
    let mut rig = Rig::new();
    rig.batch(&[(
        "r",
        json!({"type": "computer.confirm", "at": [5, 5], "ms": 3000, "action": "pay"}),
    )]);
    rig.hands_say(FromHands::Reviewing("r".into(), Duration::from_secs(3)));
    rig.told();
    rig.session.pause(&mut rig.state);
    assert_eq!(
        rig.told(),
        ["mode Off { scope: Input, paused: true }", "review Cancel"]
    );
}

#[test]
fn the_server_ending_or_refusing_ends_the_session_in_macos_words() {
    // A malformed event is a protocol error.
    let mut rig = Rig::new();
    let issue = ended(
        rig.server(json!({"type": "computer.commands", "batch_seq": 1,
        "updates": [{"op": "nope", "command_id": "a"}]})),
    );
    assert_eq!(issue.kind, Kind::ConversationEnded);
    // A batch out of order.
    let mut rig = Rig::new();
    rig.batch += 1;
    let issue = ended(rig.batch(&[("m", mv(1, 1))]));
    assert_eq!(
        (issue.kind, issue.technical.as_deref()),
        (
            Kind::ConversationEnded,
            Some("Expected Skydive command batch 1, received 2")
        )
    );
    // The server's goodbye, with no conversation to reconnect to.
    let mut rig = Rig::new();
    let issue = ended(rig.server(json!({"type": "session.closed", "reason": "expired"})));
    assert_eq!(
        (issue.kind, issue.detail.as_deref()),
        (Kind::ConversationEnded, Some("The session expired."))
    );
    let mut rig = Rig::with(Tuning::default(), true);
    let issue = ended(rig.server(json!({"type": "session.closed", "reason": "protocol_error"})));
    assert_eq!(issue.kind, Kind::ConversationEnded);
    // An error that ends the session keeps what the user asked for.
    let mut rig = Rig::new();
    rig.session.submit("book it".into(), &mut rig.state);
    let asked = rig.sent()[0]["event_id"].as_str().unwrap().to_string();
    let issue = ended(rig.server(json!({"type": "error", "client_event_id": asked,
        "error": {"code": "usage_limit_reached", "message": "Out."}})));
    assert_eq!(issue.kind, Kind::OutOfUsage);
    assert_eq!(issue.unsent.as_deref(), Some("book it"));
}

#[test]
fn a_request_the_server_does_not_take_up_comes_back_to_the_user() {
    let mut rig = Rig::new();
    rig.session.submit("first".into(), &mut rig.state);
    let first = rig.sent()[0]["event_id"].as_str().unwrap().to_string();
    // Refused, the session goes on and the text is offered again.
    assert!(
        rig.server(json!({"type": "error", "client_event_id": first,
            "error": {"code": "oversized", "message": "Too long."}}))
            .is_none()
    );
    let issue = rig.state.issue.take().unwrap();
    assert_eq!(
        (issue.kind, issue.unsent.as_deref()),
        (Kind::RequestTooLong, Some("first"))
    );
    // Taken up, it is the model's.
    rig.session.submit("second".into(), &mut rig.state);
    let second = rig.sent()[0]["event_id"].as_str().unwrap().to_string();
    rig.server(
        json!({"type": "input.accepted", "delivery": "inference_transport",
        "client_event_id": second}),
    );
    // Never taken up: the task did not start.
    rig.session.submit("third".into(), &mut rig.state);
    rig.session.unaccepted[0].by = Instant::now();
    assert!(rig.timeout().is_none());
    let issue = rig.state.issue.take().unwrap();
    assert_eq!(
        (issue.kind, issue.unsent.as_deref()),
        (Kind::TaskNotStarted, Some("third"))
    );
    assert!(rig.session.unaccepted.is_empty());
}

#[test]
fn stop_and_hangup_end_the_session_after_their_result() {
    for end in [stop(), json!({"type": "computer.hangup"})] {
        let mut rig = Rig::new();
        rig.batch(&[("m", mv(1, 1)), ("s", end), ("x", mv(2, 2))]);
        rig.told();
        rig.succeeded("m");
        let sent: Vec<Value> = rig.sent();
        let types: Vec<&str> = sent.iter().map(|m| m["type"].as_str().unwrap()).collect();
        // Nothing but results and the goodbye: the client sends no
        // telemetry. What came after the end is answered first.
        assert_eq!(
            types,
            [
                "computer.command.results",
                "computer.command.results",
                "computer.command.results",
                "session.close"
            ]
        );
        assert_eq!(sent[1]["results"][0]["command_id"], "s");
        assert_eq!(sent[2]["results"][0]["code"], "user_input");
        assert_eq!(rig.told(), ["abort"]);
        assert_eq!(rig.state.phase, Phase::Ready);
        // The server's goodbye ends it in peace.
        assert!(matches!(
            rig.server(json!({"type": "session.closed", "reason": "client_closed"})),
            Some(Ok(()))
        ));
    }

    // The user's stop: what runs is cut, what is queued answered.
    let mut rig = Rig::new();
    rig.batch(&[("m", mv(1, 1)), ("c", click())]);
    rig.told();
    assert!(
        rig.session
            .stop("Stop shortcut pressed", &mut rig.state)
            .is_none()
    );
    assert_eq!(rig.told(), ["abort"]);
    let sent = rig.sent();
    assert_eq!(sent[0]["results"][0]["command_id"], "c");
    assert_eq!(sent[0]["results"][0]["code"], "user_input");
    assert_eq!(sent[1]["type"], "session.close");
}

#[test]
fn a_lost_connection_resumes_the_conversation_three_times_at_most() {
    let mut rig = Rig::with(Tuning::default(), true);
    rig.batch(&[("m", mv(1, 1))]);
    rig.told();
    let closed = SessionEvent::Media(rig.session.generation, MediaEvent::ChannelClosed);
    assert!(rig.session.handle(closed, &mut rig.state).is_none());
    // What the model did stops; the session waits to resume.
    assert_eq!(rig.told(), ["abort"]);
    assert_eq!(rig.session.stage, Stage::Waiting);
    assert!(rig.session.resuming && !rig.session.created);
    assert!(!rig.session.executor.busy());
    // What the old pipeline says after it is not the new one's.
    let late = SessionEvent::Media(rig.session.generation - 1, MediaEvent::ChannelClosed);
    assert!(rig.session.handle(late, &mut rig.state).is_none());
    // After three tries, the connection is lost.
    rig.session.resumes = RESUMES;
    let closed = SessionEvent::Media(
        rig.session.generation,
        MediaEvent::ConnectionFailed("ice".into()),
    );
    assert_eq!(
        ended(rig.session.handle(closed, &mut rig.state)).kind,
        Kind::Disconnected
    );
    // Without memory there is no conversation to resume.
    let mut rig = Rig::new();
    let closed = SessionEvent::Media(rig.session.generation, MediaEvent::ChannelClosed);
    assert_eq!(
        ended(rig.session.handle(closed, &mut rig.state)).kind,
        Kind::Disconnected
    );
}

#[test]
fn a_resumed_session_must_restore_the_conversation_and_sends_again_what_was_not_taken_up() {
    let mut rig = Rig::with(Tuning::default(), true);
    rig.session.submit("go on".into(), &mut rig.state);
    rig.sent();
    // The server asks for the committed snapshot: the same conversation.
    assert!(
        rig.server(
            json!({"type": "error", "error": {"code": "task_state_conflict",
            "message": "Resend."}})
        )
        .is_none()
    );
    assert_eq!(rig.session.stage, Stage::Waiting);
    // The new connection offers a resume of the same history session.
    let offer = rig
        .session
        .memory
        .as_mut()
        .unwrap()
        .offer(true, memory::now())
        .unwrap();
    assert!(offer.history.resume);
    let body = transport::offer(&transport::Ask {
        sdp: "",
        context: "",
        inspect: false,
        dot_id: None,
        memory: Some(&offer),
    });
    let created = json!({"type": "session.created", "session": {"id": "S",
        "history": body["session"]["history"],
        "state_revision": body["session"]["state_snapshot"]["revision"]}});
    // A server that does not restore it: "Couldn’t restore the conversation".
    let mut wrong = created.clone();
    wrong["session"]["history"]["remaining_items"] = json!(7);
    let mut other = Rig::new();
    other.session.resuming = true;
    other.session.created = false;
    other.session.memory = rig.session.memory.take();
    assert_eq!(ended(other.server(wrong)).kind, Kind::HistoryUnavailable);
    rig.session.memory = other.session.memory.take();
    // Restored: what the server had not taken up goes again.
    rig.session.expected = Some("S".into());
    assert!(rig.server(created).is_none());
    assert!(rig.session.created && !rig.session.resuming);
    assert_eq!(rig.session.resumes, 0);
    let sent = rig.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["text"], "go on");
    assert_eq!(rig.state.phase, Phase::Working);
}

#[test]
fn the_servers_memory_edits_are_kept_and_answered() {
    let mut rig = Rig::with(Tuning::default(), true);
    let edit = json!({"update_id": "u1", "base_revision": 0, "next_task_id": 2,
        "upsert_tasks": [], "delete_task_ids": [], "upsert_files": [], "delete_file_ids": []});
    assert!(
        rig.server(json!({"type": "memory.update", "update": edit}))
            .is_none()
    );
    let sent = rig.sent();
    assert_eq!(
        (&sent[0]["type"], &sent[0]["update_id"], &sent[0]["outcome"]),
        (&json!("memory.updated"), &json!("u1"), &json!("committed"))
    );
    // A command in the middle of a chunked edit is a protocol error.
    let text = edit.to_string();
    let half = memory::base64(&text.as_bytes()[..text.len() / 2]);
    rig.server(
        json!({"type": "memory.update", "chunk": {"update_id": "u2", "index": 0,
        "count": 2, "data": half}}),
    );
    let issue = ended(rig.batch(&[("m", mv(1, 1))]));
    assert_eq!(
        issue.technical.as_deref(),
        Some("Command inside an incomplete Skydive state edit.")
    );
}

#[test]
fn a_new_display_size_answers_what_was_planned_on_the_old_one_stale() {
    let mut rig = Rig::new();
    rig.batch(&[("m", mv(1, 1)), ("q", mv(2, 2))]);
    rig.told();
    // The monitor turned: the hands drop what they do.
    let turned = SessionEvent::Media(rig.session.generation, MediaEvent::Stream((1080, 1920)));
    rig.session.handle(turned, &mut rig.state);
    assert_eq!(rig.told(), ["abort"]);
    assert_eq!(rig.state.display, (720.0, 1280.0));
    rig.done("m", CUT);
    assert_eq!(
        rig.results(),
        ["m interrupted/user_input", "q skipped/stale_context"]
    );
    // Until the first picture of the new size goes out, commands are stale.
    rig.batch(&[("n", mv(1, 1))]);
    assert_eq!(rig.results(), ["n skipped/stale_context"]);
    let display = rig.session.display.unwrap();
    let picture = Picture::of(display);
    let sent = SessionEvent::Media(
        rig.session.generation,
        MediaEvent::Picture {
            picture,
            captured_ntp_ms: clock::ntp_ms_now(),
        },
    );
    rig.session.handle(sent, &mut rig.state);
    rig.batch_planned(Duration::ZERO, &[("o", mv(0, 0))]);
    assert_eq!(rig.told(), ["run o move 0,0"]);
}

#[test]
fn a_401_renews_the_credentials_once_and_sends_the_same_offer_again() {
    let mut rig = Rig::offering(true);
    let forbidden = Refusal::Server {
        status: 403,
        code: "forbidden".into(),
        class: transport::classify("forbidden", None),
        message: "Not for this account.".into(),
    };
    rig.server
        .answers
        .lock()
        .unwrap()
        .extend([Err(Refusal::Unauthorized), Err(forbidden)]);
    rig.server
        .credentials
        .lock()
        .unwrap()
        .push_back(account("second", "acct"));
    assert!(rig.connect().is_none());
    let issue = ended(rig.settle());
    assert_eq!(
        (issue.kind, issue.detail.as_deref()),
        (Kind::AccessDenied, Some("Not for this account."))
    );
    let asked = rig.server.asked();
    let words: Vec<&str> = asked.iter().map(|(what, _)| what.as_str()).collect();
    assert_eq!(words, ["offer first", "renew", "offer second"]);
    assert_eq!(asked[0].1, asked[2].1, "the retry is the same offer");
    // A fresh session offers a new history session and the whole state.
    let session = &asked[0].1["session"];
    assert_eq!(session["history"]["resume"], false);
    assert!(session["state_snapshot"]["revision"].is_i64());
}

#[test]
fn credentials_refused_again_or_for_another_account_end_the_start() {
    let mut rig = Rig::offering(false);
    rig.server
        .answers
        .lock()
        .unwrap()
        .extend([Err(Refusal::Unauthorized), Err(Refusal::Unauthorized)]);
    rig.server
        .credentials
        .lock()
        .unwrap()
        .push_back(account("second", "acct"));
    rig.connect();
    assert_eq!(ended(rig.settle()).kind, Kind::SignIn);

    let mut rig = Rig::offering(false);
    rig.server
        .answers
        .lock()
        .unwrap()
        .push_back(Err(Refusal::Unauthorized));
    rig.server
        .credentials
        .lock()
        .unwrap()
        .push_back(account("second", "someone else"));
    rig.connect();
    assert_eq!(ended(rig.settle()).kind, Kind::AccountChanged);
    assert_eq!(
        rig.server.asked().len(),
        2,
        "no offer for the other account"
    );
}

#[test]
fn the_servers_refusals_of_the_offer_are_macos_issues() {
    let refused = |refusal: Refusal| {
        let mut rig = Rig::offering(false);
        rig.server.answers.lock().unwrap().push_back(Err(refusal));
        rig.connect();
        ended(rig.settle()).kind
    };
    let server = |status: u16, code: &str| Refusal::Server {
        status,
        code: code.into(),
        class: transport::classify(code, None),
        message: String::new(),
    };
    assert_eq!(refused(Refusal::Status(503)), Kind::ServiceUnavailable);
    assert_eq!(refused(server(500, "oops")), Kind::ServiceUnavailable);
    assert_eq!(
        refused(server(429, "rate_limit_exceeded")),
        Kind::OutOfUsage
    );
    assert_eq!(
        refused(server(409, "history_unavailable")),
        Kind::HistoryUnavailable
    );
    assert_eq!(
        refused(Refusal::Network("timed out".into())),
        Kind::ConnectionFailed
    );
}

#[test]
fn a_resume_without_the_conversation_to_resume_is_history_unavailable() {
    let mut rig = Rig::offering(false);
    let root = std::env::temp_dir().join(format!(
        "skydive-session-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    rig.memory = Some(root.clone());
    rig.session.memory = Some(Conversation::over(Store::open(&root, "acct")));
    rig.session.resuming = true;
    assert_eq!(ended(rig.connect()).kind, Kind::HistoryUnavailable);
    assert!(rig.server.asked().is_empty(), "nothing is offered");
}

#[test]
fn a_hidpi_stream_after_the_portals_logical_size_keeps_the_monitors_points() {
    // niri at scale 1.5: the portal states the logical 1280×720, the stream
    // comes at the monitor's own 1920×1080. The points stay the logical
    // ones: a picture point is not a stream pixel.
    let mut rig = Rig::new();
    rig.session.display = Some(Display {
        pixels: (1280, 720),
        points: (1280.0, 720.0),
    });
    let real = SessionEvent::Media(rig.session.generation, MediaEvent::Stream((1920, 1080)));
    rig.session.handle(real, &mut rig.state);
    assert_eq!(
        rig.session.display.map(|display| display.points),
        Some((1280.0, 720.0))
    );
    // Nothing the model sees changed: the hands go on, and commands run.
    assert!(rig.told().is_empty());
    rig.batch_planned(Duration::ZERO, &[("m", mv(1, 1))]);
    assert_eq!(rig.told(), ["run m move 1.25,1.25"]);
}

/// A batch of raw updates.
fn updates(rig: &mut Rig, updates: Value) -> Option<Outcome> {
    rig.batch += 1;
    rig.server(json!({"type": "computer.commands", "batch_seq": rig.batch, "updates": updates}))
}

#[test]
fn text_is_typed_as_it_streams_in() {
    let mut rig = Rig::new();
    let capture = clock::ntp_ms_now() - 10;
    updates(
        &mut rig,
        json!([{"op": "begin", "command_id": "t", "command_type": "computer.text",
                "input_video_capture_ntp_ms": capture},
               {"op": "delta", "command_id": "t", "field": "text", "append": "Лис"}]),
    );
    assert_eq!(rig.told(), ["run t Typing", "type t Лис"]);
    assert_eq!(rig.state.phase, Phase::Working);
    updates(
        &mut rig,
        json!([{"op": "delta", "command_id": "t", "field": "text", "append": "сабон"},
               {"op": "ready", "command_id": "t", "input_video_capture_ntp_ms": capture,
                "command": text("Лиссабон")}]),
    );
    assert_eq!(rig.told(), ["type t сабон", "typed t"]);
    assert!(rig.results().is_empty());
    rig.succeeded("t");
    assert_eq!(rig.results(), ["t succeeded"]);

    // The user's hand on the keyboard mid-stream: the rest is not typed,
    // and `ready` answers it.
    let mut rig = Rig::new();
    updates(
        &mut rig,
        json!([{"op": "begin", "command_id": "t", "command_type": "computer.text",
                "input_video_capture_ntp_ms": capture},
               {"op": "delta", "command_id": "t", "field": "text", "append": "ab"}]),
    );
    rig.told();
    rig.done("t", CUT);
    updates(
        &mut rig,
        json!([{"op": "delta", "command_id": "t", "field": "text", "append": "cd"},
               {"op": "ready", "command_id": "t", "command": text("abcd")}]),
    );
    assert!(rig.told().is_empty());
    assert_eq!(rig.results(), ["t interrupted/user_input"]);

    // Another command before the text is ready breaks the protocol.
    let mut rig = Rig::new();
    updates(
        &mut rig,
        json!([{"op": "begin", "command_id": "t", "command_type": "computer.text",
                "input_video_capture_ntp_ms": capture}]),
    );
    let issue = ended(rig.batch(&[("m", mv(1, 1))]));
    assert_eq!(
        issue.technical.as_deref(),
        Some("Command before typing completed.")
    );
}

#[test]
fn the_server_ending_the_session_on_its_side_reconnects_the_conversation() {
    for reason in ["server_closed", "expired"] {
        let mut rig = Rig::with(Tuning::default(), true);
        rig.batch(&[("m", mv(1, 1))]);
        rig.told();
        assert!(
            rig.server(json!({"type": "session.closed", "reason": reason}))
                .is_none()
        );
        // The same way back as a lost connection: wait, then resume.
        assert_eq!(rig.told(), ["abort"]);
        assert_eq!(rig.session.stage, Stage::Waiting);
        assert!(rig.session.resuming && !rig.session.created);
        assert_eq!(rig.state.phase, Phase::Starting(Step::Reconnecting));
        // Tried enough: the conversation ended.
        rig.session.resumes = RESUMES;
        rig.session.created = true;
        let issue = ended(rig.server(json!({"type": "session.closed", "reason": reason})));
        assert_eq!(issue.kind, Kind::ConversationEnded);
    }
}

/// A held session that has made its offer, with memory.
fn holding() -> Rig {
    let mut rig = Rig::offering(true);
    rig.session.held = true;
    rig.server.answers.lock().unwrap().push_back(Ok(Answer {
        session_id: "S".into(),
        sdp: "answer".into(),
    }));
    assert!(rig.connect().is_none());
    assert!(rig.settle().is_none());
    rig
}

#[test]
fn a_held_session_keeps_the_answer_until_the_request_and_uses_it() {
    let mut rig = holding();
    // The offer says it may be kept; nothing is applied yet.
    let asked = rig.server.asked();
    assert_eq!(asked[0].1["transport"]["instant_connect"], true);
    assert_eq!(rig.session.stage, Stage::Held);
    assert!(rig.session.answers.is_empty());
    // The user's typing while it is held is not the model's business.
    rig.users_input(Duration::ZERO);
    assert_eq!(rig.session.arbiter.control(), Control::Model);

    // The request: the kept answer goes on the connection at once.
    assert!(
        rig.session
            .consume(Some("open the calculator".into()), false, &mut rig.state)
            .is_none()
    );
    assert_eq!(rig.session.answers, ["answer"]);
    assert_eq!(rig.session.stage, Stage::Channel);
    assert!(rig.session.reserved && !rig.session.held());
    assert_eq!(rig.state.phase, Phase::Starting(Step::Connecting));
    let opened = SessionEvent::Media(rig.session.generation, MediaEvent::ChannelOpen);
    rig.session.handle(opened, &mut rig.state);
    let offer = rig
        .session
        .memory
        .as_ref()
        .unwrap()
        .store()
        .current
        .clone()
        .unwrap();
    let revision = rig.session.memory.as_ref().unwrap().store().state.revision;
    let history = rig
        .session
        .memory
        .as_ref()
        .unwrap()
        .store()
        .history(&offer, false);
    assert!(
        rig.server(json!({"type": "session.created", "session": {"id": "S",
            "history": history.encode(), "state_revision": revision}}))
            .is_none()
    );
    let sent = rig.sent();
    assert_eq!(sent[0]["text"], "open the calculator");
    assert!(!rig.session.reserved);
}

#[test]
fn a_held_answer_too_old_or_behind_the_memory_is_not_used() {
    // Kept past its limit: the held session ends.
    let mut rig = holding();
    rig.session.deadline = Some(Instant::now());
    assert!(matches!(rig.timeout(), Some(Err(_))));

    // The memory moved on since the offer: a regular offer instead (here
    // there is no screen share to make it on).
    let mut rig = holding();
    let edit = Mutation::decode(&json!({"update_id": "u1", "base_revision": 0,
        "next_task_id": 1, "upsert_tasks": [], "delete_task_ids": [], "upsert_files": [],
        "delete_file_ids": []}))
    .unwrap();
    rig.session
        .memory
        .as_mut()
        .unwrap()
        .update(memory::UpdateBody::Whole(edit))
        .unwrap();
    let outcome = rig.session.consume(None, false, &mut rig.state);
    assert!(
        rig.session.answers.is_empty(),
        "the kept answer is not used"
    );
    assert!(
        rig.state
            .log
            .lines()
            .any(|line| line.text.contains("the memory moved on since the offer"))
    );
    assert!(format!("{:#}", ended_failure(outcome).cause).contains("no screen share"));

    // A kept answer whose channel does not open: a regular offer.
    let mut rig = holding();
    rig.session.consume(None, false, &mut rig.state);
    rig.session.deadline = Some(Instant::now());
    let outcome = rig.timeout();
    assert!(rig.state.log.lines().any(|line| {
        line.text
            .contains("channel did not open: trying a regular offer")
    }));
    assert!(format!("{:#}", ended_failure(outcome).cause).contains("no screen share"));
}

fn ended_failure(outcome: Option<Outcome>) -> Failure {
    match outcome {
        Some(Err(failure)) => failure,
        other => panic!("the session went on: {:?}", other.map(|o| o.is_ok())),
    }
}

#[test]
fn one_history_request_streams_every_restore_page() {
    let mut rig = Rig::with(Tuning::default(), true);
    let update = json!({"update_id": "u1", "base_revision": 0, "next_task_id": 1,
        "upsert_tasks": [], "delete_task_ids": [], "upsert_files": [], "delete_file_ids": [],
        "upsert_items": [{"id": "i", "kind": "user_text", "task_ids": [], "created": 1e9,
                          "expires_at": 1e12, "revision": 1, "text": "hello"}]});
    assert!(
        rig.server(json!({"type": "memory.update", "update": update}))
            .is_none()
    );
    let memory = rig.session.memory.as_mut().unwrap();
    let revision = memory.offer(false, 1e9).unwrap().revision;
    assert!(
        rig.server(
            json!({"type": "memory.history.request", "origin_revision": revision,
            "page_index": 0, "stream": "gzip-binary-v1"})
        )
        .is_none()
    );
    // No task is left out: the first page is the history's.
    let pages: Vec<u64> = rig
        .session
        .frames
        .iter()
        .map(|frame| u64::from_be_bytes(frame[8..16].try_into().unwrap()))
        .collect();
    assert_eq!(pages, [0]);
}
