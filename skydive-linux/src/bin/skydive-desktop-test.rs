//! The desktop test (tests/README.md): the helper's own session against
//! the probe window (tests/probe.py) on a real desktop.
//!
//!     skydive-desktop-test work|hand PROBE_LOG [--route wlr|portal] [--cursor true|false]
//!
//! It stands where the core and the server stand: a real [`Session`] asks
//! the portal for the screen, starts its pipeline and takes the hands, and
//! makes its offer to a loopback [`Service`] whose webrtcbin answers,
//! decodes the video and says `session.created`. Commands go down that
//! data channel as the server's; the probe's log (PROBE_LOG) says what
//! reached the window. Every place the test aims at is found in a decoded
//! frame, so the test shares none of the helper's ideas of scale, place or
//! turn.
//!
//! `work`: start, see, point, drag, type; the model keeps control
//! throughout. `hand`: starts again (no dialog where the portal restores),
//! prints `WAIT hand` while a long sleep runs, and expects the user's hand
//! (the VM's mouse) to take control and give it back.
//!
//! Prints `PASS check: detail` or `FAIL check: detail`; exits 0 when all
//! passed, 1 at the first failure.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_webrtc as gst_webrtc;
use serde_json::{Value, json};
use skydive::clock;
use skydive::desktop::Bus;
use skydive::hands::{FromHands, Pace};
use skydive::media::{self, MediaEvent, capture};
use skydive::server::auth::{Credentials, Unavailable};
use skydive::server::transport::{Answer, Refusal, Usage};
use skydive::server::{Asked, Service};
use skydive::session::{Session, SessionEvent, Start};
use skydive::state::{Phase, State};
use skydive::takeover::{Control, Tuning};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const USAGE: &str =
    "usage: skydive-desktop-test work|hand PROBE_LOG [--route wlr|portal] [--cursor true|false]";
const SQUARES: [&str; 4] = ["RED", "GREEN", "BLUE", "YELLOW"];
/// How far a square found in the picture may be from where the probe drew
/// it, as a fraction of the picture.
const PLACE: f64 = 0.02;

fn main() -> std::process::ExitCode {
    // SAFETY: no other thread runs yet.
    unsafe { capture::gl_without_display() };
    clock::start();
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            println!("FAIL {err:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let (Some(phase), Some(probe)) = (args.next(), args.next()) else {
        bail!("{USAGE}");
    };
    let (mut route, mut cursor) = (None, None);
    while let Some(flag) = args.next() {
        match (flag.as_str(), args.next()) {
            ("--route", Some(value)) => route = Some(value),
            ("--cursor", Some(value)) => cursor = Some(value == "true"),
            _ => bail!("{USAGE}"),
        }
    }
    media::init()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let mut desk = Desk::start(probe).await?;
        check("start", desk.started(route.as_deref(), cursor).await)?;
        match phase.as_str() {
            "work" => {
                let squares = check("see", desk.see().await)?;
                check("point", desk.point(&squares).await)?;
                check("drag", desk.drag(&squares).await)?;
                check("type", desk.type_text().await)?;
                check("own input", desk.own_input())?;
            }
            "hand" => {
                let squares = check("see", desk.see().await)?;
                check("hand", desk.hand(&squares).await)?;
            }
            _ => bail!("{USAGE}"),
        }
        Ok(())
    })
}

/// Print a check's verdict; a failure ends the test.
fn check<T>(name: &str, result: Result<(T, String)>) -> Result<T> {
    match result {
        Ok((value, detail)) => {
            println!("PASS {name}: {detail}");
            Ok(value)
        }
        Err(err) => Err(err.context(name.to_string())),
    }
}

// ------------------------------------------------------------ the server

enum Event {
    Session(SessionEvent),
    /// The server's end of the call, answered.
    Peer(Peer),
    /// The server's end of the data channel opened.
    PeerOpen,
    /// What the helper sent the server.
    Sent(String),
}

/// The newest decoded frame: width, height, RGB rows without padding.
type Frame = Arc<Mutex<Option<(u32, u32, Vec<u8>)>>>;

/// The server's end of the call: a webrtcbin that answers the helper's
/// offer, decodes its video into `frame` and has the other end of its
/// data channel.
struct Peer {
    pipeline: gst::Pipeline,
    channel: gst_webrtc::WebRTCDataChannel,
    /// `session.created`, as the offer asked for it.
    created: Value,
}

impl Peer {
    fn answer(
        offer: &str,
        created: Value,
        frame: Frame,
        tell: UnboundedSender<Event>,
    ) -> Result<(Self, String)> {
        let pipeline = gst::Pipeline::new();
        let rtc = gst::ElementFactory::make("webrtcbin")
            .property_from_str("bundle-policy", "max-bundle")
            .build()?;
        pipeline.add(&rtc)?;
        let weak = pipeline.downgrade();
        rtc.connect_pad_added(move |_, pad| {
            let Some(pipeline) = weak.upgrade() else {
                return;
            };
            let video = pad
                .current_caps()
                .and_then(|caps| caps.structure(0)?.get::<String>("media").ok())
                .is_some_and(|media| media == "video");
            let description = if video {
                "rtph264depay ! avdec_h264 ! videoconvert ! video/x-raw,format=RGB \
                 ! fakesink name=frames sync=false signal-handoffs=true"
            } else {
                "fakesink sync=false"
            };
            let bin = gst::parse::bin_from_description(description, true).expect("the peer's sink");
            if let Some(sink) = bin.by_name("frames") {
                let frame = frame.clone();
                sink.connect("handoff", false, move |values| {
                    let buffer = values[1].get::<gst::Buffer>().ok()?;
                    let pad = values[2].get::<gst::Pad>().ok()?;
                    let info =
                        gstreamer_video::VideoInfo::from_caps(pad.current_caps()?.as_ref()).ok()?;
                    let map = buffer.map_readable().ok()?;
                    let (width, height) = (info.width(), info.height());
                    let stride = info.stride()[0] as usize;
                    let rows = (0..height as usize)
                        .flat_map(|y| &map[y * stride..y * stride + width as usize * 3])
                        .copied()
                        .collect();
                    *frame.lock().unwrap() = Some((width, height, rows));
                    None
                });
            }
            pipeline.add(&bin).expect("adding the peer's sink");
            bin.sync_state_with_parent()
                .expect("starting the peer's sink");
            pad.link(&bin.static_pad("sink").expect("the sink's pad"))
                .expect("linking the peer's sink");
        });
        pipeline.set_state(gst::State::Ready)?;
        // The helper's channel is negotiated out of band, as id 0.
        let channel = rtc
            .emit_by_name::<Option<gst_webrtc::WebRTCDataChannel>>(
                "create-data-channel",
                &[
                    &"",
                    &gst::Structure::builder("config")
                        .field("negotiated", true)
                        .field("id", 0i32)
                        .field("ordered", true)
                        .build(),
                ],
            )
            .context("webrtcbin refused the data channel")?;
        let opened = tell.clone();
        channel.connect_on_open(move |_| {
            let _ = opened.send(Event::PeerOpen);
        });
        channel.connect_on_message_string(move |_, text| {
            if let Some(text) = text {
                let _ = tell.send(Event::Sent(text.to_string()));
            }
        });
        pipeline.set_state(gst::State::Playing)?;
        let offer = gstreamer_sdp::SDPMessage::parse_buffer(offer.as_bytes())
            .map_err(|_| anyhow!("the offer is not SDP"))?;
        let offer =
            gst_webrtc::WebRTCSessionDescription::new(gst_webrtc::WebRTCSDPType::Offer, offer);
        let promise = gst::Promise::new();
        rtc.emit_by_name::<()>("set-remote-description", &[&offer, &promise]);
        promise.wait();
        let promise = gst::Promise::new();
        rtc.emit_by_name::<()>("create-answer", &[&None::<gst::Structure>, &promise]);
        promise.wait();
        let answer = promise
            .get_reply()
            .and_then(|reply| {
                reply
                    .get::<gst_webrtc::WebRTCSessionDescription>("answer")
                    .ok()
            })
            .context("webrtcbin made no answer")?;
        let promise = gst::Promise::new();
        rtc.emit_by_name::<()>("set-local-description", &[&answer, &promise]);
        promise.wait();
        // The answer carries its candidates: wait for all of them (a
        // loopback has a few, at once).
        let deadline = Instant::now() + Duration::from_secs(8);
        while rtc.property::<gst_webrtc::WebRTCICEGatheringState>("ice-gathering-state")
            != gst_webrtc::WebRTCICEGatheringState::Complete
        {
            if Instant::now() > deadline {
                bail!("the peer gathered no ICE candidates within 8 s");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let local = rtc
            .property::<Option<gst_webrtc::WebRTCSessionDescription>>("local-description")
            .context("the peer has no answer")?;
        let sdp = local
            .sdp()
            .as_text()
            .map_err(|_| anyhow!("the answer is not text"))?;
        Ok((
            Self {
                pipeline,
                channel,
                created,
            },
            sdp,
        ))
    }

    fn send(&self, message: &Value) -> Result<()> {
        self.channel
            .send_string_full(Some(&message.to_string()))
            .map_err(|err| anyhow!("the peer's data channel: {err}"))
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

/// The server: an account of its own, no model, no usage, and the loopback
/// peer for an answer.
struct Loopback {
    tell: UnboundedSender<Event>,
    frame: Frame,
}

impl Service for Loopback {
    fn credentials(&self, _renew: bool) -> Asked<Result<Credentials, Unavailable>> {
        Box::pin(async {
            Ok(Credentials {
                access_token: "test".into(),
                account_id: "test".into(),
            })
        })
    }

    fn primary_dot(&self, _credentials: Credentials) -> Asked<Option<String>> {
        Box::pin(async { None })
    }

    fn usage(&self, _credentials: Credentials) -> Asked<Option<Usage>> {
        Box::pin(async { None })
    }

    fn exchange(&self, _credentials: Credentials, body: Value) -> Asked<Result<Answer, Refusal>> {
        let (tell, frame) = (self.tell.clone(), self.frame.clone());
        Box::pin(async move {
            let offer = body["transport"]["sdp"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            // `session.created` with what the offer asked to restore.
            let asked = &body["session"];
            let mut session = json!({ "id": "test" });
            if !asked["history"].is_null() {
                session["history"] = asked["history"].clone();
            }
            if let Some(revision) = asked["state_snapshot"]["revision"].as_i64() {
                session["state_revision"] = json!(revision);
            }
            let created = json!({ "type": "session.created", "session": session });
            let peer = tell.clone();
            match tokio::task::spawn_blocking(move || Peer::answer(&offer, created, frame, peer))
                .await
            {
                Ok(Ok((peer, sdp))) => {
                    let _ = tell.send(Event::Peer(peer));
                    Ok(Answer {
                        session_id: "test".into(),
                        sdp,
                    })
                }
                Ok(Err(err)) => Err(Refusal::Network(format!("the loopback peer: {err:#}"))),
                Err(err) => Err(Refusal::Network(format!("the loopback peer: {err}"))),
            }
        })
    }
}

// ------------------------------------------------------------ the test

/// A square found in the picture: its centre in picture pixels.
type Squares = HashMap<&'static str, (f64, f64)>;

struct Desk {
    session: Session,
    state: State,
    events: UnboundedReceiver<Event>,
    peer: Option<Peer>,
    frame: Frame,
    picture: Option<(u32, u32)>,
    placed: bool,
    /// Results by command id: each outcome, as `status` or `status/code`.
    results: HashMap<String, Vec<String>>,
    batch: u64,
    /// Every control the session was in, in order, repeats folded.
    controls: Vec<&'static str>,
    /// When the last of the session's log lines printed was logged.
    noted: f32,
    probe: String,
    /// How many lines of the probe's log earlier steps have read.
    seen: usize,
}

fn control_name(control: &Control) -> &'static str {
    match control {
        Control::Model => "model",
        Control::Suspect { .. } => "suspect",
        Control::User { .. } => "user",
        Control::Returning { .. } => "returning",
        Control::Paused(_) => "paused",
    }
}

impl Desk {
    async fn start(probe: String) -> Result<Self> {
        let bus = Bus::session().await?;
        let (tell, events) = unbounded_channel();
        let frame = Frame::default();
        let post = tell.clone();
        let mut state = State::default();
        let session = Session::start(
            Start {
                id: std::process::id().into(),
                bus: Some(bus),
                request: None,
                voice: false,
                instructions: String::new(),
                pace: Pace::Balanced,
                record: false,
                debug: false,
                own_hidden: false,
                dot: Some(None),
                held: false,
                service: Arc::new(Loopback {
                    tell,
                    frame: frame.clone(),
                }),
                tuning: Tuning::default(),
                post: Arc::new(move |event| {
                    let _ = post.send(Event::Session(event));
                }),
            },
            &mut state,
        );
        Ok(Self {
            session,
            state,
            events,
            peer: None,
            frame,
            picture: None,
            placed: false,
            results: HashMap::new(),
            batch: 0,
            controls: vec!["model"],
            noted: 0.0,
            probe,
            seen: 0,
        })
    }

    /// Run the session until `done` says something, or fail naming `what`
    /// once `within` has passed.
    async fn until<T>(
        &mut self,
        what: &str,
        within: Duration,
        mut done: impl FnMut(&mut Self) -> Option<T>,
    ) -> Result<T> {
        let end = Instant::now() + within;
        loop {
            if let Some(value) = done(self) {
                return Ok(value);
            }
            let now = Instant::now();
            if now > end {
                bail!("{what}: not within {within:?}");
            }
            if self.session.deadline().is_some_and(|at| at <= now) {
                let outcome = self.session.timeout(&mut self.state);
                self.after(outcome)?;
                continue;
            }
            // The probe's log is read every 50 ms.
            let wake = [
                Some(end),
                self.session.deadline(),
                Some(now + Duration::from_millis(50)),
            ]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(end);
            tokio::select! {
                event = self.events.recv() => self.event(event.context("the session's events stopped")?)?,
                _ = tokio::time::sleep_until(tokio::time::Instant::from_std(wake)) => {}
            }
        }
    }

    fn event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Session(event) => {
                match &event {
                    SessionEvent::Media(_, MediaEvent::Picture { picture, .. }) => {
                        self.picture = Some(picture.size)
                    }
                    SessionEvent::Hands(FromHands::Ready { keyboard, seat }) => eprintln!(
                        "desktop-test: hands ready, typing {:?}, the user is seen by {seat:?}",
                        keyboard.typing
                    ),
                    _ => {}
                }
                let outcome = self.session.handle(event, &mut self.state);
                self.after(outcome)?;
            }
            Event::Peer(peer) => self.peer = Some(peer),
            Event::PeerOpen => {
                let peer = self
                    .peer
                    .as_ref()
                    .context("the channel opened before the answer")?;
                peer.send(&peer.created)?;
            }
            Event::Sent(text) => {
                let message: Value = serde_json::from_str(&text)?;
                for result in message["results"].as_array().into_iter().flatten() {
                    let outcome = match (result["status"].as_str(), result["code"].as_str()) {
                        (Some(status), Some(code)) => format!("{status}/{code}"),
                        (status, _) => status.unwrap_or("?").to_string(),
                    };
                    let id = result["command_id"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    eprintln!("desktop-test: {id} {outcome}");
                    self.results.entry(id).or_default().push(outcome);
                }
            }
        }
        Ok(())
    }

    /// After the session handled something: it ended, or what it shows.
    fn after(&mut self, outcome: Option<skydive::session::Outcome>) -> Result<()> {
        match outcome {
            Some(Err(failure)) => bail!(
                "the session ended: {}: {:#}",
                failure.issue.title,
                failure.cause
            ),
            Some(Ok(())) => bail!("the session ended"),
            None => {}
        }
        if !self.placed && self.state.shared.is_some() {
            // Nothing of Skydive's is on this screen.
            self.session.placed(Some(Vec::new()));
            self.placed = true;
        }
        // The session's steps and what the arbiter saw of the user: why
        // a start or a takeover went as it did.
        for line in self.state.log.lines() {
            use skydive::state::DebugKind;
            if matches!(line.kind, DebugKind::User | DebugKind::Session)
                && line.seconds > self.noted
            {
                eprintln!("desktop-test: {:.2}s {}", line.seconds, line.text);
                self.noted = line.seconds;
            }
        }
        let control = control_name(&self.state.control);
        if self.controls.last() != Some(&control) {
            eprintln!("desktop-test: control: {control}");
            self.controls.push(control);
        }
        Ok(())
    }

    /// The probe's log lines after those earlier steps read.
    fn probe_lines(&self) -> Vec<String> {
        let text = std::fs::read_to_string(&self.probe).unwrap_or_default();
        text.lines().skip(self.seen).map(str::to_string).collect()
    }

    /// Wait for the probe's log to say what `wanted` finds in its new
    /// lines; the lines up to there are read.
    async fn probe_says<T>(
        &mut self,
        what: &str,
        mut wanted: impl FnMut(&[String]) -> Option<(usize, T)>,
    ) -> Result<T> {
        let (used, value) = self
            .until(what, Duration::from_secs(10), |desk| {
                wanted(&desk.probe_lines())
            })
            .await
            .with_context(|| {
                let lines = self.probe_lines();
                format!(
                    "the probe's last lines: {:?}",
                    &lines[lines.len().saturating_sub(5)..]
                )
            })?;
        self.seen += used;
        Ok(value)
    }

    /// Send commands as one batch, planned on the picture of now; their
    /// ids.
    fn send(&mut self, commands: &[Value]) -> Result<Vec<String>> {
        self.batch += 1;
        let ids: Vec<String> = (0..commands.len())
            .map(|n| format!("{}.{n}", self.batch))
            .collect();
        let capture = clock::ntp_ms_now();
        let updates: Vec<Value> = ids
            .iter()
            .zip(commands)
            .map(|(id, command)| {
                json!({"op": "ready", "command_id": id, "command": command,
                       "input_video_capture_ntp_ms": capture})
            })
            .collect();
        let message =
            json!({"type": "computer.commands", "batch_seq": self.batch, "updates": updates});
        self.peer.as_ref().context("no peer")?.send(&message)?;
        Ok(ids)
    }

    /// A text that streams in, as the server sends one: a `begin`, each
    /// part as a `delta` of its own message, then the `ready` with the
    /// whole; its id.
    async fn stream_text(&mut self, parts: &[&str]) -> Result<String> {
        let peer = self.peer.as_ref().context("no peer")?;
        let id = format!("{}.0", self.batch + 1);
        let capture = clock::ntp_ms_now();
        let mut updates = vec![json!({"op": "begin", "command_id": id,
            "command_type": "computer.text", "input_video_capture_ntp_ms": capture})];
        for part in parts {
            updates.push(json!({"op": "delta", "command_id": id, "field": "text", "append": part}));
        }
        updates.push(
            json!({"op": "ready", "command_id": id, "input_video_capture_ntp_ms": capture,
            "command": {"type": "computer.text", "text": parts.concat()}}),
        );
        for update in updates {
            self.batch += 1;
            peer.send(
                &json!({"type": "computer.commands", "batch_seq": self.batch,
                              "updates": [update]}),
            )?;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(id)
    }

    /// The outcome of a command.
    async fn outcome(&mut self, id: &str) -> Result<String> {
        self.until(
            &format!("a result for {id}"),
            Duration::from_secs(30),
            |desk| {
                desk.results
                    .get(id)
                    .and_then(|outcomes| outcomes.first().cloned())
            },
        )
        .await
    }

    /// Send commands and wait for every one to succeed.
    async fn perform(&mut self, commands: &[Value]) -> Result<()> {
        let ids = self.send(commands)?;
        for (id, command) in ids.iter().zip(commands) {
            let outcome = self.outcome(id).await?;
            if outcome != "succeeded" {
                bail!("{command}: {outcome}");
            }
        }
        Ok(())
    }

    /// A left click at a point of the picture.
    async fn click(&mut self, at: (f64, f64)) -> Result<()> {
        self.perform(&[to(at), json!({"type": "computer.click"})])
            .await
    }

    // -------------------------------------------------------- the checks

    async fn started(&mut self, route: Option<&str>, cursor: Option<bool>) -> Result<((), String)> {
        self.until(
            "the session created, with a picture",
            Duration::from_secs(60),
            |desk| (desk.state.phase == Phase::Ready && desk.picture.is_some()).then_some(()),
        )
        .await?;
        let report = self.session.report();
        let (got_route, got_cursor) = (
            report["route"].as_str().unwrap_or("?"),
            report["sees_pointer"] == true,
        );
        if route.is_some_and(|route| route != got_route)
            || cursor.is_some_and(|cursor| cursor != got_cursor)
        {
            bail!(
                "route {got_route}, cursor metadata {got_cursor}; expected {route:?}, {cursor:?}"
            );
        }
        let (width, height) = self.picture.unwrap();
        Ok((
            (),
            format!("route {got_route}, cursor metadata {got_cursor}, picture {width}x{height}"),
        ))
    }

    async fn see(&mut self) -> Result<(Squares, String)> {
        // The probe's own squares, as fractions of its window.
        let drawn: HashMap<String, (f64, f64)> = self
            .until("the probe's window", Duration::from_secs(30), |desk| {
                let lines = desk.probe_lines();
                lines.iter().any(|line| line.starts_with("ready")).then(|| {
                    lines
                        .iter()
                        .filter_map(|line| {
                            let mut words = line.strip_prefix("square ")?.split(' ');
                            let name = words.next()?.to_string();
                            Some((
                                name,
                                (words.next()?.parse().ok()?, words.next()?.parse().ok()?),
                            ))
                        })
                        .collect()
                })
            })
            .await?;
        let mut last = String::new();
        let found = self
            .until(
                "a frame with the four squares in place",
                Duration::from_secs(20),
                |desk| {
                    let frame = desk.frame.lock().unwrap();
                    let (width, height, rows) = frame.as_ref()?;
                    if Some((*width, *height)) != desk.picture {
                        last = format!("a {width}x{height} frame for a {:?} picture", desk.picture);
                        return None;
                    }
                    let squares = find_squares(*width, rows);
                    let misplaced: Vec<String> = SQUARES
                        .iter()
                        .filter(|name| {
                            let (Some(&(x, y)), Some(&(fx, fy))) =
                                (squares.get(*name), drawn.get(**name))
                            else {
                                return true;
                            };
                            (x / *width as f64 - fx).abs() > PLACE
                                || (y / *height as f64 - fy).abs() > PLACE
                        })
                        .map(|name| format!("{name} at {:?}", squares.get(name)))
                        .collect();
                    last = misplaced.join(", ");
                    misplaced.is_empty().then_some(squares)
                },
            )
            .await
            .with_context(|| format!("last frame: {last}"))?;
        let detail = SQUARES
            .iter()
            .map(|name| format!("{name} ({:.0},{:.0})", found[name].0, found[name].1))
            .collect::<Vec<_>>()
            .join(", ");
        Ok((found, detail))
    }

    async fn point(&mut self, squares: &Squares) -> Result<((), String)> {
        for name in SQUARES {
            self.click(squares[name]).await?;
            self.probe_says(&format!("a click in {name}"), |lines| {
                pressed(
                    lines,
                    &format!("press 1 {name}"),
                    &format!("release 1 {name}"),
                )
            })
            .await?;
        }
        self.perform(&[
            to(squares["YELLOW"]),
            json!({"type": "computer.click", "button": "right"}),
        ])
        .await?;
        self.probe_says("a right click in YELLOW", |lines| {
            pressed(lines, "press 3 YELLOW", "release 3 YELLOW")
        })
        .await?;
        // The profile's wheel counts up: -200 is down.
        self.perform(&[json!({"type": "computer.scroll", "dx": 0, "dy": -200})])
            .await?;
        self.probe_says("a scroll down", |lines| {
            pressed(lines, "scroll down", "scroll down")
        })
        .await?;
        Ok((
            (),
            "a left click in each square, a right click, a scroll".into(),
        ))
    }

    async fn drag(&mut self, squares: &Squares) -> Result<((), String)> {
        // Three moves with the button down. The window must see the button
        // held through the travel, not a jump: motion in two frames or more.
        // How many depends on the window's frame rate, which a busy
        // compositor lowers; that each move is held a frame
        // (hands::DRAG_DWELL) is the hands' own test.
        let ((x0, y0), (x1, y1)) = (squares["RED"], squares["BLUE"]);
        let along = |t: f64| to((x0 + (x1 - x0) * t, y0 + (y1 - y0) * t));
        self.perform(&[
            to(squares["RED"]),
            json!({"type": "computer.drag"}),
            along(1.0 / 3.0),
            along(2.0 / 3.0),
            along(1.0),
            json!({"type": "computer.release"}),
        ])
        .await?;
        let frames = self
            .probe_says("a drag from RED to BLUE", |lines| {
                let start = lines
                    .iter()
                    .position(|line| line.starts_with("press 1 RED"))?;
                let end = start
                    + lines[start..]
                        .iter()
                        .position(|line| line.starts_with("release 1 "))?;
                if !lines[end].starts_with("release 1 BLUE") {
                    return Some((end + 1, Err(lines[end].clone())));
                }
                let mut frames: Vec<String> = lines[start..end]
                    .iter()
                    .filter_map(|line| {
                        line.strip_prefix("motion ")?
                            .split_once(" buttons=1 frame=")
                    })
                    .map(|(_, frame)| frame.to_string())
                    .collect();
                frames.dedup();
                Some((end + 1, Ok(frames)))
            })
            .await?
            .map_err(|release| anyhow!("released elsewhere: {release}"))?;
        if frames.len() < 2 {
            bail!(
                "the button was down in {} frames of motion ({}), not 2 or more",
                frames.len(),
                frames.join(", ")
            );
        }
        Ok((
            (),
            format!(
                "pressed in RED, moved in {} frames, released in BLUE",
                frames.len()
            ),
        ))
    }

    async fn type_text(&mut self) -> Result<((), String)> {
        let fields = self.probe_fields()?;
        let typed = [
            (
                "field1",
                vec![json!({"type": "computer.text", "text": "Hello, World! ñ Ω ж"})],
                "Hello, World! ñ Ω ж",
            ),
            (
                "field1",
                vec![
                    json!({"type": "computer.hold", "key": "ctrl"}),
                    json!({"type": "computer.press", "character": "a"}),
                    json!({"type": "computer.release"}),
                    json!({"type": "computer.press", "key": "backspace"}),
                ],
                "",
            ),
            // Streamed in parts, as the model writes it.
            ("field1", vec![json!(["ok ", "ñ", " ж", "!"])], "ok ñ ж!"),
            // Without an input method: keys of the layout.
            (
                "field2",
                vec![json!({"type": "computer.text", "text": "Hello, World!"})],
                "Hello, World!",
            ),
        ];
        let mut focused = "";
        for (field, commands, wanted) in typed {
            if field != focused {
                self.click(fields[field]).await?;
                focused = field;
            }
            match commands[0].as_array() {
                Some(parts) => {
                    let parts: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
                    let id = self.stream_text(&parts).await?;
                    let outcome = self.outcome(&id).await?;
                    if outcome != "succeeded" {
                        bail!("the streamed text {parts:?}: {outcome}");
                    }
                }
                None => self.perform(&commands).await?,
            }
            let wanted_line = format!("{field} {}", serde_json::to_string(wanted)?);
            let mut said = String::new();
            self.probe_says(&format!("{field} to read {wanted:?}"), |lines| {
                let at = lines
                    .iter()
                    .rposition(|line| line.starts_with(&format!("{field} ")))?;
                said = lines[at].clone();
                (lines[at] == wanted_line).then_some((at + 1, ()))
            })
            .await
            .with_context(|| format!("last {said}"))?;
        }
        Ok((
            (),
            "text, streamed text, a chord and a key through each field".into(),
        ))
    }

    fn own_input(&mut self) -> Result<((), String)> {
        if self.controls != ["model"] {
            bail!("control went {}", self.controls.join(" -> "));
        }
        self.answered_once()?;
        Ok((
            (),
            format!(
                "the model kept control through {} commands, each answered once",
                self.results.len()
            ),
        ))
    }

    fn answered_once(&self) -> Result<()> {
        for (id, outcomes) in &self.results {
            if outcomes.len() != 1 {
                bail!("{id} was answered {outcomes:?}");
            }
        }
        Ok(())
    }

    async fn hand(&mut self, squares: &Squares) -> Result<((), String)> {
        let ids = self.send(&[
            to(squares["RED"]),
            json!({"type": "computer.sleep", "ms": 15000}),
            to(squares["BLUE"]),
        ])?;
        let (sleep, after) = (&ids[1], &ids[2]);
        self.until("the sleep to run", Duration::from_secs(10), |desk| {
            (desk.session.running() == Some(sleep)).then_some(())
        })
        .await?;
        println!("WAIT hand");
        self.until(
            "the user's hand to take control",
            Duration::from_secs(30),
            |desk| desk.controls.contains(&"user").then_some(()),
        )
        .await?;
        let slept = self.outcome(sleep).await?;
        if slept != "interrupted/user_input" {
            bail!("the sleep: {slept}");
        }
        self.outcome(after).await?;
        self.until("control to come back", Duration::from_secs(30), |desk| {
            (control_name(&desk.state.control) == "model").then_some(())
        })
        .await?;
        self.seen += self.probe_lines().len();
        self.click(squares["GREEN"]).await?;
        self.probe_says("a click in GREEN", |lines| {
            pressed(lines, "press 1 GREEN", "release 1 GREEN")
        })
        .await?;
        self.answered_once()?;
        Ok((
            (),
            format!(
                "control went {}; the sleep was cut; a click after it landed",
                self.controls.join(" -> ")
            ),
        ))
    }

    /// Where the probe's fields are, in the picture.
    fn probe_fields(&self) -> Result<HashMap<String, (f64, f64)>> {
        let (width, height) = self.picture.context("no picture")?;
        let text = std::fs::read_to_string(&self.probe)?;
        Ok(text
            .lines()
            .filter_map(|line| {
                let mut words = line.strip_prefix("place ")?.split(' ');
                let name = words.next()?.to_string();
                let x: f64 = words.next()?.parse().ok()?;
                let y: f64 = words.next()?.parse().ok()?;
                Some((name, (x * width as f64, y * height as f64)))
            })
            .collect())
    }
}

/// A move to a point of the picture.
fn to((x, y): (f64, f64)) -> Value {
    json!({"type": "computer.move", "x": {"absolute": x.round() as u32}, "y": {"absolute": y.round() as u32}})
}

/// Where `first` and then `then` are among the lines: how many lines that
/// reads.
fn pressed(lines: &[String], first: &str, then: &str) -> Option<(usize, ())> {
    let start = lines.iter().position(|line| line.starts_with(first))?;
    let end = start
        + lines[start..]
            .iter()
            .position(|line| line.starts_with(then))?;
    Some((end + 1, ()))
}

/// The centres of the probe's squares in an RGB frame, by colour.
fn find_squares(width: u32, rows: &[u8]) -> Squares {
    let mut sums: HashMap<&'static str, (f64, f64, u32)> = HashMap::new();
    for (at, [r, g, b]) in rows.as_chunks::<3>().0.iter().enumerate() {
        let (r, g, b) = (*r, *g, *b);
        let name = match (r > 170, g > 150, b > 170, r < 80, g < 80, b < 80) {
            (true, _, _, _, true, true) => "RED",
            (_, true, _, true, _, true) => "GREEN",
            (_, _, true, true, true, _) => "BLUE",
            (true, true, _, _, _, true) => "YELLOW",
            _ => continue,
        };
        let sum = sums.entry(name).or_default();
        sum.0 += (at as u32 % width) as f64;
        sum.1 += (at as u32 / width) as f64;
        sum.2 += 1;
    }
    sums.into_iter()
        .filter(|(_, (_, _, count))| *count >= 400)
        .map(|(name, (x, y, count))| (name, (x / count as f64, y / count as f64)))
        .collect()
}
