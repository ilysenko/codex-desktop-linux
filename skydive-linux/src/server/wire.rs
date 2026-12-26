//! The data channel's events, typed, both ways, as macOS reads and writes
//! them.
//!
//! Inbound, every type macOS decodes is decoded here with macOS's rules:
//! an event over 64 KiB, text that is not JSON, or a known type with a
//! missing or mistyped field is a protocol error that ends the session;
//! an unknown type is ignored. Commands are decoded with macOS's validation
//! (the JSON-to-command converter and the command parser) into
//! [`Command`]; anything it refuses is `failed/invalid_command`.
//!
//! Outbound, every event is built here; event ids are uppercase UUIDs.
//! Results carry only the status, the code, the `succeeded` timestamp
//! (session clock seconds) and the review output: the server takes no text
//! in them.

use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::clock::{self, Seconds};
use crate::input::{Button, Keysym, keysym_for_key, typing::keysym_for_char};
use crate::memory::record::{HistorySession, Mutation};
use crate::memory::{self, Applied, PageChunk, UpdateBody};

/// What the offer says this client does beyond the base commands.
pub const COMMAND_EXTENSIONS: [&str; 2] = ["confirm", "hangup"];
/// The drawing the offer asks for, as macOS does: the ink profile.
pub const DRAWING: [&str; 2] = ["ink", "annotations.clear"];
/// The largest event macOS takes from the server.
pub const LONGEST_EVENT: usize = 65_536;
/// "Skydive input must contain 1 to 8192 UTF-8 bytes."
pub const LONGEST_INPUT: usize = 8192;
/// How far ahead a `wait` may point.
const LONGEST_WAIT_AHEAD: f64 = 1200.0;
/// The longest `sleep`, in milliseconds: a day. macOS names no limit; a
/// longer one is cut to this, because a `Duration` or the clock cannot hold
/// every finite number.
const LONGEST_SLEEP: f64 = 86_400_000.0;
/// The review's longest wait.
const LONGEST_REVIEW: f64 = 10_000.0;
/// Review targets are within this square.
const REVIEW_SPACE: f64 = 32_768.0;
/// `client.error` texts, macOS's.
pub const INVALID_COMMAND: &str = "Invalid Skydive command.";

/// A new client event id: an uppercase UUID, as `UUID().uuidString`.
pub fn event_id() -> String {
    uuid::Uuid::new_v4().hyphenated().to_string().to_uppercase()
}

// ---------------------------------------------------------------- inbound

/// Why an event ended the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Malformed(pub String);

impl std::fmt::Display for Malformed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Malformed {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    ClientClosed,
    Expired,
    ProtocolError,
    ServerClosed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Safety {
    Allowed,
    Blocked,
    /// The check was called off: held commands are dropped quietly.
    Cancelled,
    /// The check could not be made: the task stops.
    Unavailable,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    /// `session.created`: the session's id, the history session it writes
    /// to and the task state revision it continues, as the server restored
    /// them, and the window its history items are numbered in.
    Created {
        session_id: String,
        history: Option<HistorySession>,
        state_revision: Option<i64>,
        window_index: Option<i64>,
    },
    Closed(CloseReason),
    Label {
        label_id: String,
        title: Option<String>,
    },
    SafetyStarted {
        check_id: String,
    },
    SafetyFinished {
        check_id: String,
        outcome: Safety,
        explanation: Option<String>,
    },
    /// A tool the client never declared: answered "Tool not declared".
    ToolCall {
        call_id: String,
    },
    /// An input of ours reached the model.
    Accepted {
        client_event_id: String,
        submission_id: Option<String>,
    },
    Error {
        code: String,
        message: String,
        kind: Option<String>,
        client_event_id: Option<String>,
    },
    /// The model looks closer at the frame captured then (NTP ms).
    InspectStarted {
        capture_ntp_ms: u64,
    },
    Commands {
        batch: u64,
        updates: Vec<Update>,
    },
    /// `memory.update`: an edit of the task state, whole or in chunks.
    MemoryUpdate(UpdateBody),
    /// `memory.history.request`: a page of the items the snapshot left out.
    HistoryRequest {
        origin_revision: i64,
        page_index: i64,
        stream: Option<String>,
    },
    /// `memory.attachment.request`: the bytes of an attachment kept here.
    AttachmentRequest {
        transfer_id: String,
        attachment_id: String,
        update_id: Option<String>,
    },
    /// `memory.attachment.chunk`: bytes of an attachment from the server.
    AttachmentChunk {
        transfer_id: String,
        attachment_id: String,
        index: i64,
        count: i64,
        data: Vec<u8>,
    },
    /// `memory.attachment.unavailable`: the server has no such bytes.
    AttachmentUnavailable {
        transfer_id: String,
        attachment_id: String,
    },
    /// A type this client does not act on (frame telemetry, anything
    /// new): logged and ignored.
    Ignored(String),
}

/// One update of a `computer.commands` batch.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub command_id: String,
    pub op: Op,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Text,
    Points,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// A command starts to stream in: its type, the capture time (NTP ms)
    /// of the frame the model plans it on, and for ink the preview.
    Begin {
        command_type: Option<String>,
        capture_ntp_ms: Option<u64>,
        preview: Option<Value>,
    },
    Delta {
        field: Field,
        /// A string for `text`, strings for `points`.
        append: Value,
    },
    /// The whole command, and the capture time (NTP ms) of the frame the
    /// model planned it on.
    Ready {
        capture_ntp_ms: Option<u64>,
        command: Value,
    },
    Cancelled,
}

fn malformed(what: &str) -> Malformed {
    Malformed(format!("Invalid Skydive {what}."))
}

fn string(value: &Value, key: &str, what: &str) -> Result<String, Malformed> {
    value[key]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| malformed(what))
}

fn optional_string(value: &Value, key: &str, what: &str) -> Result<Option<String>, Malformed> {
    match &value[key] {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text.clone())),
        _ => Err(malformed(what)),
    }
}

fn int(value: &Value, key: &str, what: &str) -> Result<i64, Malformed> {
    value[key].as_i64().ok_or_else(|| malformed(what))
}

fn optional_int(value: &Value, key: &str, what: &str) -> Result<Option<i64>, Malformed> {
    match &value[key] {
        Value::Null => Ok(None),
        number => number.as_i64().map(Some).ok_or_else(|| malformed(what)),
    }
}

/// A `Data` field: base64, as Foundation's decoder reads it.
fn data(value: &Value, key: &str, what: &str) -> Result<Vec<u8>, Malformed> {
    value[key]
        .as_str()
        .and_then(memory::unbase64)
        .ok_or_else(|| malformed(what))
}

/// A memory record that does not decode is a protocol error, in macOS's
/// words where it has them.
fn record<T>(decoded: Result<T, memory::record::Invalid>, what: &str) -> Result<T, Malformed> {
    decoded.map_err(|invalid| {
        eprintln!("skydive: {what}: {invalid}");
        malformed(what)
    })
}

impl Incoming {
    /// One data channel message.
    pub fn decode(text: &str) -> Result<Incoming, Malformed> {
        if text.len() > LONGEST_EVENT {
            return Err(Malformed("Skydive event is too large.".into()));
        }
        let value: Value = serde_json::from_str(text).map_err(|_| malformed("event"))?;
        let kind = value["type"].as_str().ok_or_else(|| malformed("event"))?;
        Ok(match kind {
            "session.created" => {
                let session = &value["session"];
                let history = match &session["history"] {
                    Value::Null => None,
                    history => Some(record(
                        HistorySession::decode(history),
                        "Skydive history session",
                    )?),
                };
                Incoming::Created {
                    session_id: string(session, "id", "session")?,
                    history,
                    state_revision: optional_int(session, "state_revision", "session")?,
                    window_index: optional_int(session, "window_index", "session")?,
                }
            }
            "memory.update" => {
                // "A Skydive memory update must have one body."
                let body = match (&value["update"], &value["chunk"]) {
                    (update @ Value::Object(_), Value::Null) => UpdateBody::Whole(record(
                        Mutation::decode(update),
                        "Skydive memory update",
                    )?),
                    (Value::Null, chunk @ Value::Object(_)) => {
                        let what = "Skydive memory update chunk";
                        UpdateBody::Chunk {
                            update_id: string(chunk, "update_id", what)?,
                            index: int(chunk, "index", what)?,
                            count: int(chunk, "count", what)?,
                            data: data(chunk, "data", what)?,
                        }
                    }
                    _ => return Err(malformed("memory update")),
                };
                Incoming::MemoryUpdate(body)
            }
            "memory.history.request" => {
                let what = "history request";
                Incoming::HistoryRequest {
                    origin_revision: int(&value, "origin_revision", what)?,
                    page_index: int(&value, "page_index", what)?,
                    stream: optional_string(&value, "stream", what)?,
                }
            }
            "memory.attachment.request" => {
                let what = "attachment request";
                Incoming::AttachmentRequest {
                    transfer_id: string(&value, "transfer_id", what)?,
                    attachment_id: string(&value, "attachment_id", what)?,
                    update_id: optional_string(&value, "update_id", what)?,
                }
            }
            "memory.attachment.chunk" => {
                let what = "attachment chunk";
                Incoming::AttachmentChunk {
                    transfer_id: string(&value, "transfer_id", what)?,
                    attachment_id: string(&value, "attachment_id", what)?,
                    index: int(&value, "index", what)?,
                    count: int(&value, "count", what)?,
                    data: data(&value, "data", what)?,
                }
            }
            "memory.attachment.unavailable" => {
                let what = "attachment";
                Incoming::AttachmentUnavailable {
                    transfer_id: string(&value, "transfer_id", what)?,
                    attachment_id: string(&value, "attachment_id", what)?,
                }
            }
            "session.closed" => Incoming::Closed(match value["reason"].as_str() {
                Some("client_closed") => CloseReason::ClientClosed,
                Some("expired") => CloseReason::Expired,
                Some("protocol_error") => CloseReason::ProtocolError,
                Some("server_closed") => CloseReason::ServerClosed,
                _ => return Err(malformed("close")),
            }),
            "computer.label.updated" => Incoming::Label {
                label_id: string(&value, "label_id", "label")?,
                title: optional_string(&value, "title", "label")?,
            },
            "computer.safety.started" => Incoming::SafetyStarted {
                check_id: string(&value, "check_id", "safety check")?,
            },
            "computer.safety.finished" => Incoming::SafetyFinished {
                check_id: string(&value, "check_id", "safety check")?,
                outcome: match value["outcome"].as_str() {
                    Some("allowed") => Safety::Allowed,
                    Some("blocked") => Safety::Blocked,
                    Some("cancelled") => Safety::Cancelled,
                    Some("unavailable") => Safety::Unavailable,
                    _ => return Err(malformed("safety check")),
                },
                // Read leniently, as macOS does (`try?`).
                explanation: value["explanation"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .map(str::to_string),
            },
            "tool.call" => Incoming::ToolCall {
                call_id: string(&value, "call_id", "tool call")?,
            },
            "input.accepted" => {
                if value["delivery"].as_str() != Some("inference_transport") {
                    return Err(malformed("input receipt"));
                }
                Incoming::Accepted {
                    client_event_id: string(&value, "client_event_id", "input receipt")?,
                    submission_id: optional_string(&value, "submission_id", "input receipt")?,
                }
            }
            "error" => {
                let error = &value["error"];
                Incoming::Error {
                    code: string(error, "code", "error")?,
                    message: string(error, "message", "error")?,
                    kind: optional_string(error, "type", "error")?,
                    client_event_id: optional_string(&value, "client_event_id", "error")?,
                }
            }
            "computer.inspect.started" => Incoming::InspectStarted {
                capture_ntp_ms: value["input_video_capture_ntp_ms"]
                    .as_u64()
                    .ok_or_else(|| malformed("inspection"))?,
            },
            "computer.commands" => Incoming::Commands {
                batch: value["batch_seq"]
                    .as_u64()
                    .ok_or_else(|| malformed("command batch"))?,
                updates: value["updates"]
                    .as_array()
                    .ok_or_else(|| malformed("command batch"))?
                    .iter()
                    .map(Update::decode)
                    .collect::<Result<_, _>>()?,
            },
            other => Incoming::Ignored(other.to_string()),
        })
    }
}

/// An update's `input_video_capture_ntp_ms`, where it has one.
fn capture_ntp_ms(value: &Value) -> Result<Option<u64>, Malformed> {
    match &value["input_video_capture_ntp_ms"] {
        Value::Null => Ok(None),
        ms => Ok(Some(
            ms.as_u64().ok_or_else(|| malformed("command update"))?,
        )),
    }
}

impl Update {
    fn decode(value: &Value) -> Result<Update, Malformed> {
        let command_id = string(value, "command_id", "command update")?;
        let op = match value["op"].as_str() {
            Some("begin") => Op::Begin {
                command_type: optional_string(value, "command_type", "command update")?,
                capture_ntp_ms: capture_ntp_ms(value)?,
                preview: value.get("preview").filter(|p| !p.is_null()).cloned(),
            },
            Some("delta") => {
                let field = match value["field"].as_str() {
                    Some("text") => Field::Text,
                    Some("points") => Field::Points,
                    _ => return Err(malformed("command update")),
                };
                let append = value["append"].clone();
                let fits = match field {
                    Field::Text => append.is_string(),
                    Field::Points => append
                        .as_array()
                        .is_some_and(|points| points.iter().all(Value::is_string)),
                };
                if !fits {
                    return Err(malformed("command update"));
                }
                Op::Delta { field, append }
            }
            Some("ready") => Op::Ready {
                capture_ntp_ms: capture_ntp_ms(value)?,
                command: match &value["command"] {
                    Value::Object(_) => value["command"].clone(),
                    _ => return Err(malformed("command update")),
                },
            },
            Some("cancelled") => Op::Cancelled,
            _ => return Err(malformed("command update")),
        };
        Ok(Update { command_id, op })
    }
}

// --------------------------------------------------------------- commands

/// A coordinate of a move: picture pixels, or an offset from where the
/// pointer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Absolute(u32),
    Relative(i32),
}

/// One command, decoded and checked as macOS checks it. Picture
/// coordinates are in the picture the command was decoded against.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Move {
        x: Axis,
        y: Axis,
    },
    Click(Button),
    /// Press and keep the button down until `Release`.
    Drag(Button),
    Press(Keysym),
    Hold(Keysym),
    Release,
    Text(String),
    /// Wheel pixels as the profile counts them: positive is up and right
    /// (the Windows wheel's way, as live sessions send it).
    Scroll {
        dx: i32,
        dy: i32,
    },
    Sleep(Duration),
    /// Until this time of the session clock.
    Wait(Seconds),
    Inspect,
    Stop,
    Hangup,
    /// A risky action is coming: put the pointer there and give the user
    /// this long to stop it.
    Confirm {
        at: (f64, f64),
        wait: Duration,
        action: String,
    },
    ConfirmCancel,
    /// `computer.ink`, for the ink engine to read.
    Ink(Value),
    /// `computer.annotations.clear`.
    ClearAnnotations,
}

impl Command {
    /// The command's name in the debug panel and the log.
    pub fn kind(&self) -> &'static str {
        match self {
            Command::Move { .. } => "move",
            Command::Click(_) => "click",
            Command::Drag(_) => "drag",
            Command::Press(_) => "press",
            Command::Hold(_) => "hold",
            Command::Release => "release",
            Command::Text(_) => "text",
            Command::Scroll { .. } => "scroll",
            Command::Sleep(_) => "sleep",
            Command::Wait(_) => "wait",
            Command::Inspect => "inspect",
            Command::Stop => "stop",
            Command::Hangup => "hangup",
            Command::Confirm { .. } => "confirm",
            Command::ConfirmCancel => "confirm.cancel",
            Command::Ink(_) => "ink",
            Command::ClearAnnotations => "annotations.clear",
        }
    }
}

/// Why a command was refused before it ran, in macOS's words, for the
/// log. The model gets `failed/invalid_command` and a `client.error` with
/// [`INVALID_COMMAND`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid(pub String);

fn invalid(why: impl Into<String>) -> Invalid {
    Invalid(why.into())
}

/// The confirm action macOS keeps; anything else is "continue".
fn review_action(action: &str) -> String {
    let mark = |c: char| matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F);
    let mut chars = action.chars();
    let first_is_letter = chars.next().is_some_and(char::is_alphabetic);
    let rest_fits =
        chars.all(|c| c.is_alphabetic() || mark(c) || matches!(c, ' ' | '\'' | '’' | '-'));
    if first_is_letter && rest_fits && action.chars().count() <= 32 {
        action.to_string()
    } else {
        "continue".to_string()
    }
}

/// The only keys a command type may carry besides `type`.
fn only(command: &Map<String, Value>, keys: &[&str]) -> Result<(), Invalid> {
    match command
        .keys()
        .find(|key| *key != "type" && !keys.contains(&key.as_str()))
    {
        Some(key) => Err(invalid(format!("Unexpected argument {key}."))),
        None => Ok(()),
    }
}

impl Command {
    /// A command as the server sent it, against the picture the model sees
    /// (absolute coordinates must be inside it) and the session clock now
    /// (a `wait` must not point too far ahead).
    pub fn decode(value: &Value, picture: (u32, u32), now: Seconds) -> Result<Command, Invalid> {
        let Some(command) = value.as_object() else {
            return Err(invalid("Invalid Skydive command."));
        };
        let kind = command
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(name) = kind.strip_prefix("computer.") else {
            return Err(invalid(format!("Unsupported Skydive command {kind}.")));
        };
        let button = || match command.get("button") {
            None | Some(Value::Null) => Ok(Button::Left),
            Some(Value::String(name)) => Button::named(name)
                .ok_or_else(|| invalid("Choose left, right, or middle for a mouse button.")),
            Some(_) => Err(invalid("Invalid Skydive command argument.")),
        };
        let key = || {
            let name = match (command.get("key"), command.get("character")) {
                (Some(Value::String(key)), _) => key.as_str(),
                (None | Some(Value::Null), Some(Value::String(character))) => character.as_str(),
                _ => return Err(invalid("Invalid Skydive command argument.")),
            };
            if name.is_empty() || name.chars().any(char::is_whitespace) {
                return Err(invalid("Invalid Skydive command argument."));
            }
            if command.get("key").is_some_and(Value::is_string) {
                keysym_for_key(name).ok_or_else(|| invalid(format!("Unknown key {name}.")))
            } else {
                let mut chars = name.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => Ok(keysym_for_char(c)),
                    _ => Err(invalid("Invalid Skydive command argument.")),
                }
            }
        };
        let axis = |key: &str, size: u32| -> Result<Axis, Invalid> {
            let coordinate = command.get(key).and_then(Value::as_object);
            let out_of_picture = || {
                invalid(
                    "Absolute mouse coordinates must be within the picture. Use + or - in \
                     move for relative offsets.",
                )
            };
            match coordinate {
                Some(c) if c.get("absolute").is_some() => {
                    let at = c["absolute"].as_u64().ok_or_else(out_of_picture)?;
                    if at >= size as u64 {
                        return Err(out_of_picture());
                    }
                    Ok(Axis::Absolute(at as u32))
                }
                Some(c) => c
                    .get("relative")
                    .and_then(Value::as_i64)
                    .and_then(|by| i32::try_from(by).ok())
                    .map(Axis::Relative)
                    .ok_or_else(|| invalid("Use moveX,Y with two finite coordinates.")),
                None => Err(invalid("Use moveX,Y with two finite coordinates.")),
            }
        };
        let integer = |key: &str| {
            command
                .get(key)
                .and_then(Value::as_i64)
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(|| invalid("Use scrollDY or scrollDY,DX with integer pixels."))
        };
        Ok(match name {
            "move" => {
                only(command, &["x", "y"])?;
                Command::Move {
                    x: axis("x", picture.0)?,
                    y: axis("y", picture.1)?,
                }
            }
            "click" => {
                only(command, &["button"])?;
                Command::Click(button()?)
            }
            "drag" => {
                only(command, &["button"])?;
                Command::Drag(button()?)
            }
            "press" => {
                only(command, &["key", "character"])?;
                Command::Press(key()?)
            }
            "hold" => {
                only(command, &["key", "character"])?;
                Command::Hold(key()?)
            }
            "release" => {
                only(command, &[])?;
                Command::Release
            }
            "text" => {
                only(command, &["text"])?;
                match command.get("text") {
                    Some(Value::String(text)) => Command::Text(text.clone()),
                    _ => return Err(invalid("Invalid Skydive command argument.")),
                }
            }
            "scroll" => {
                only(command, &["dx", "dy"])?;
                Command::Scroll {
                    dx: integer("dx")?,
                    dy: integer("dy")?,
                }
            }
            "sleep" => {
                only(command, &["ms"])?;
                let ms = command
                    .get("ms")
                    .and_then(Value::as_f64)
                    .filter(|ms| ms.is_finite() && *ms >= 0.0)
                    .ok_or_else(|| {
                        invalid("Duration must be a finite, non-negative number of milliseconds.")
                    })?;
                Command::Sleep(Duration::from_secs_f64(ms.min(LONGEST_SLEEP) / 1000.0))
            }
            "wait" => {
                only(command, &["timestamp"])?;
                let at = command
                    .get("timestamp")
                    .and_then(Value::as_f64)
                    .filter(|at| at.is_finite() && *at >= 0.0)
                    .ok_or_else(|| invalid("Invalid Skydive wait timestamp."))?;
                if at - now.0 > LONGEST_WAIT_AHEAD {
                    return Err(invalid("The wait timestamp is too large."));
                }
                Command::Wait(Seconds(at))
            }
            "inspect" => {
                only(command, &[])?;
                Command::Inspect
            }
            "stop" => {
                only(command, &[])?;
                Command::Stop
            }
            "hangup" => {
                only(command, &[])?;
                Command::Hangup
            }
            "confirm" => {
                only(command, &["at", "ms", "action"])?;
                let review = || invalid("Invalid Skydive review target or duration.");
                let at = match command.get("at").and_then(Value::as_array) {
                    Some(at) if at.len() == 2 => {
                        let mut both = at.iter().map(|n| {
                            n.as_f64()
                                .filter(|n| (0.0..=REVIEW_SPACE).contains(n))
                                .ok_or_else(review)
                        });
                        (both.next().unwrap()?, both.next().unwrap()?)
                    }
                    _ => return Err(review()),
                };
                let ms = command
                    .get("ms")
                    .and_then(Value::as_f64)
                    .filter(|ms| *ms > 0.0 && *ms <= LONGEST_REVIEW)
                    .ok_or_else(review)?;
                let action = match command.get("action") {
                    Some(Value::String(action))
                        if (1..=32).contains(&action.chars().count())
                            && !action.contains(['\n', '\r']) =>
                    {
                        review_action(action)
                    }
                    _ => return Err(review()),
                };
                Command::Confirm {
                    at,
                    wait: Duration::from_secs_f64(ms / 1000.0),
                    action,
                }
            }
            "confirm.cancel" => {
                only(command, &[])?;
                Command::ConfirmCancel
            }
            "ink" => Command::Ink(value.clone()),
            "annotations.clear" => {
                only(command, &[])?;
                Command::ClearAnnotations
            }
            // The shape tools, canvases, tasks and hotkeys are macOS's
            // other profiles; this client does not offer them.
            _ => return Err(invalid(format!("Unsupported Skydive command {kind}."))),
        })
    }
}

// ---------------------------------------------------------------- results

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewEnd {
    /// The review ran its time.
    Elapsed,
    /// The user let the action go ahead (Tab).
    Continued,
}

/// How a command ended: macOS's statuses and codes, and nothing else.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    /// When it began, on the session clock (for an inspection: when the
    /// inspection began).
    Succeeded {
        at: Seconds,
        review: Option<ReviewEnd>,
    },
    Failed(Failure),
    Interrupted(Interruption),
    Skipped(Skip),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    InvalidCommand,
    ExecutionFailed,
    InspectionTimeout,
    /// A pending inspection the display change made pointless.
    StaleContext,
    /// A pending inspection the end of the turn made pointless.
    TurnEnded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interruption {
    UserInput,
    ReviewCancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    /// Planned on a picture the screen no longer shows: the display
    /// changed, there is no picture, or the user's hand came after it.
    StaleContext,
    InspectionPending,
    NoMoreDetail,
}

impl Outcome {
    pub fn status(&self) -> &'static str {
        match self {
            Outcome::Succeeded { .. } => "succeeded",
            Outcome::Failed(_) => "failed",
            Outcome::Interrupted(_) => "interrupted",
            Outcome::Skipped(_) => "skipped",
        }
    }

    pub fn code(&self) -> Option<&'static str> {
        Some(match self {
            Outcome::Succeeded { .. } => return None,
            Outcome::Failed(failure) => match failure {
                Failure::InvalidCommand => "invalid_command",
                Failure::ExecutionFailed => "execution_failed",
                Failure::InspectionTimeout => "inspection_timeout",
                Failure::StaleContext => "stale_context",
                Failure::TurnEnded => "turn_ended",
            },
            Outcome::Interrupted(interruption) => match interruption {
                Interruption::UserInput => "user_input",
                Interruption::ReviewCancelled => "review_cancelled",
            },
            Outcome::Skipped(skip) => match skip {
                Skip::StaleContext => "stale_context",
                Skip::InspectionPending => "inspection_pending",
                Skip::NoMoreDetail => "no_more_detail",
            },
        })
    }
}

// --------------------------------------------------------------- outbound

/// The literal macOS sends when it stops sending the user's voice.
pub const AUDIO_CLEAR: &str = r#"{"type":"audio_clear"}"#;

/// `computer.command.results` for one command. `held` is what is still
/// held down, by the server's names: always there, empty or not, as macOS
/// sends it.
pub fn result(command_id: &str, outcome: &Outcome, held: &[&str]) -> (String, Value) {
    let mut result = json!({ "command_id": command_id, "status": outcome.status() });
    if let Some(code) = outcome.code() {
        result["code"] = json!(code);
    }
    if let Outcome::Succeeded { at, review } = outcome {
        result["timestamp"] = json!(at.0);
        if let Some(review) = review {
            result["output"] = json!({ "review": match review {
                ReviewEnd::Elapsed => "elapsed",
                ReviewEnd::Continued => "continued",
            }});
        }
    }
    let id = event_id();
    let message = json!({
        "type": "computer.command.results",
        "event_id": id,
        "results": [result],
        "held_modifiers": held,
    });
    (id, message)
}

/// The user's typed text. With a submission it carries the id of that
/// submission as its event id; otherwise a fresh one.
pub fn text_input(text: &str, submission_id: Option<&str>) -> (String, Value) {
    let id = submission_id.map_or_else(event_id, str::to_string);
    let mut message = json!({
        "type": "input.text.append",
        "text": text,
        "source": "typed",
        "event_id": id,
    });
    if let Some(submission) = submission_id {
        message["submission_id"] = json!(submission);
    }
    (id, message)
}

/// `memory.updated`: how an edit of the task state came out.
pub fn memory_updated(update_id: &str, applied: &Applied) -> Value {
    let mut event = json!({
        "type": "memory.updated",
        "event_id": event_id(),
        "update_id": update_id,
    });
    match applied {
        Applied::Committed(revision) => {
            event["outcome"] = json!("committed");
            event["revision"] = json!(revision);
        }
        Applied::Rejected { revision, reason } => {
            event["outcome"] = json!("rejected");
            event["revision"] = json!(revision);
            event["reason"] = json!(reason);
        }
    }
    event
}

/// One JSON chunk of a restore page (`memory.history.page`).
pub fn history_page(chunk: &PageChunk) -> Value {
    json!({
        "type": "memory.history.page",
        "event_id": event_id(),
        "origin_revision": chunk.origin_revision,
        "page_index": chunk.page_index,
        "chunk_index": chunk.chunk_index,
        "chunk_count": chunk.chunk_count,
        "data": memory::base64(&chunk.data),
    })
}

/// The bytes of an attachment, in chunks (`memory.attachment.chunk`).
pub fn attachment_chunks(transfer_id: &str, attachment_id: &str, bytes: &[u8]) -> Vec<Value> {
    let chunks: Vec<&[u8]> = bytes.chunks(memory::CHUNK).collect();
    let count = chunks.len();
    chunks
        .into_iter()
        .enumerate()
        .map(|(index, data)| {
            json!({
                "type": "memory.attachment.chunk",
                "event_id": event_id(),
                "transfer_id": transfer_id,
                "attachment_id": attachment_id,
                "index": index,
                "count": count,
                "data": memory::base64(data),
            })
        })
        .collect()
}

/// No bytes here for the attachment asked for.
pub fn attachment_unavailable(transfer_id: &str, attachment_id: &str) -> Value {
    json!({
        "type": "memory.attachment.unavailable",
        "event_id": event_id(),
        "transfer_id": transfer_id,
        "attachment_id": attachment_id,
    })
}

pub fn close() -> Value {
    json!({ "type": "session.close", "event_id": event_id() })
}

/// The answer to a `tool.call`.
pub fn tool_not_declared(call_id: &str) -> Value {
    json!({
        "type": "tool.result.submit",
        "event_id": event_id(),
        "call_id": call_id,
        "status": "failed",
        "output": "Tool not declared by Skydive.",
    })
}

/// What macOS sends beside a refused command.
pub fn client_error(command_id: Option<&str>, message: Option<&str>) -> Value {
    let mut event = json!({
        "type": "client.error",
        "event_id": event_id(),
        "observed_at_ntp_ms": clock::ntp_ms_now(),
        "code": "command_failed",
    });
    if let Some(id) = command_id {
        event["command_id"] = json!(id.chars().take(128).collect::<String>());
    }
    if let Some(message) = message {
        event["message"] = json!(message.chars().take(1024).collect::<String>());
    }
    event
}

#[cfg(test)]
mod tests {
    use super::*;

    const PICTURE: (u32, u32) = (1024, 576);

    fn decode(command: Value) -> Result<Command, Invalid> {
        Command::decode(&command, PICTURE, Seconds(100.0))
    }

    fn refused(command: Value) -> bool {
        decode(command).is_err()
    }

    #[test]
    fn commands_decode_as_macos_converts_them() {
        assert_eq!(
            decode(json!({"type":"computer.move","x":{"absolute":512},"y":{"relative":-5}})),
            Ok(Command::Move {
                x: Axis::Absolute(512),
                y: Axis::Relative(-5)
            })
        );
        assert_eq!(
            decode(json!({"type":"computer.click","button":"right"})),
            Ok(Command::Click(Button::Right))
        );
        assert_eq!(
            decode(json!({"type":"computer.press","key":"enter"})),
            Ok(Command::Press(Keysym::Return))
        );
        assert_eq!(
            decode(json!({"type":"computer.press","character":"w"})),
            Ok(Command::Press(Keysym::w))
        );
        assert_eq!(
            decode(json!({"type":"computer.scroll","dy":-600,"dx":0})),
            Ok(Command::Scroll { dx: 0, dy: -600 })
        );
        assert_eq!(
            decode(json!({"type":"computer.wait","timestamp":130.5})),
            Ok(Command::Wait(Seconds(130.5)))
        );
        assert_eq!(
            decode(json!({"type":"computer.sleep","ms":80.0})),
            Ok(Command::Sleep(Duration::from_millis(80)))
        );
        assert_eq!(
            decode(
                json!({"type":"computer.confirm","at":[256.0,370.0],"ms":10000.0,
                "action":"discard document"})
            ),
            Ok(Command::Confirm {
                at: (256.0, 370.0),
                wait: Duration::from_secs(10),
                action: "discard document".into()
            })
        );
        assert!(matches!(
            decode(json!({"type":"computer.ink","tool":"pen","points":["1,2"]})),
            Ok(Command::Ink(_))
        ));
    }

    #[test]
    fn what_macos_refuses_is_refused() {
        // Outside the picture, negative absolute, fractional absolute.
        assert!(refused(
            json!({"type":"computer.move","x":{"absolute":1024},"y":{"absolute":0}})
        ));
        assert!(refused(
            json!({"type":"computer.move","x":{"absolute":-1},"y":{"absolute":0}})
        ));
        assert!(refused(
            json!({"type":"computer.move","x":{"absolute":1.5},"y":{"absolute":0}})
        ));
        assert!(refused(json!({"type":"computer.move","x":500,"y":20})));
        // A whitespace character, an unknown key, a bad button.
        assert!(refused(json!({"type":"computer.press","character":" "})));
        assert!(refused(json!({"type":"computer.hold","key":"hyper"})));
        assert!(refused(json!({"type":"computer.click","button":"side"})));
        // Scroll needs both integers.
        assert!(refused(json!({"type":"computer.scroll","dy":-600})));
        assert!(refused(json!({"type":"computer.scroll","dy":1.5,"dx":0})));
        // Confirm limits.
        assert!(refused(
            json!({"type":"computer.confirm","at":[1,2],"ms":0,"action":"go"})
        ));
        assert!(refused(
            json!({"type":"computer.confirm","at":[1,2],"ms":10001,"action":"go"})
        ));
        assert!(refused(
            json!({"type":"computer.confirm","at":[1,40000],"ms":5,"action":"go"})
        ));
        assert!(refused(
            json!({"type":"computer.confirm","at":[1,2],"ms":5,"action":""})
        ));
        // Arguments where there are none; types not offered.
        assert!(refused(json!({"type":"computer.inspect","zoom":2})));
        assert!(refused(
            json!({"type":"computer.hotkey","name":"spotlight"})
        ));
        assert!(refused(
            json!({"type":"computer.rect","from":[1,2],"to":[3,4]})
        ));
        assert!(refused(json!({"type":"navigate"})));
        // A wait too far ahead.
        assert!(refused(json!({"type":"computer.wait","timestamp":1300.5})));
        // A relative offset past i32, a missing axis, an unexpected key.
        assert!(refused(
            json!({"type":"computer.move","x":{"relative":5_000_000_000_i64},"y":{"relative":0}})
        ));
        assert!(refused(json!({"type":"computer.move","x":{"absolute":1}})));
        assert!(refused(
            json!({"type":"computer.move","x":{"absolute":1},"y":{"absolute":1},"z":0})
        ));
        // Two characters, a negative or missing sleep, text that is not text.
        assert!(refused(json!({"type":"computer.press","character":"ab"})));
        assert!(refused(json!({"type":"computer.sleep","ms":-1})));
        assert!(refused(json!({"type":"computer.sleep"})));
        // Any finite length is taken, and is one the clock can hold.
        for ms in [1e19, 1e300] {
            assert_eq!(
                decode(json!({"type":"computer.sleep","ms":ms})),
                Ok(Command::Sleep(Duration::from_secs(86_400)))
            );
        }
        assert!(refused(json!({"type":"computer.text","text":["a"]})));
    }

    #[test]
    fn the_last_pixel_and_a_key_beside_a_character_are_taken() {
        // Absolute coordinates are picture pixels: the last row and column
        // are inside it.
        assert_eq!(
            decode(json!({"type":"computer.move","x":{"absolute":1023},"y":{"absolute":575}})),
            Ok(Command::Move {
                x: Axis::Absolute(1023),
                y: Axis::Absolute(575)
            })
        );
        // `key` wins over `character`, as macOS's converter reads them.
        assert_eq!(
            decode(json!({"type":"computer.press","key":"tab","character":"x"})),
            Ok(Command::Press(Keysym::Tab))
        );
        // A wait right at the limit ahead of now is still a wait.
        assert_eq!(
            decode(json!({"type":"computer.wait","timestamp":1300.0})),
            Ok(Command::Wait(Seconds(1300.0)))
        );
        // No button is the left one.
        assert_eq!(
            decode(json!({"type":"computer.drag"})),
            Ok(Command::Drag(Button::Left))
        );
    }

    #[test]
    fn a_confirm_action_that_is_not_words_is_continue() {
        let action = |action: &str| match decode(
            json!({"type":"computer.confirm","at":[1,2],"ms":5,"action":action}),
        ) {
            Ok(Command::Confirm { action, .. }) => action,
            other => panic!("{other:?}"),
        };
        assert_eq!(action("discard document"), "discard document");
        assert_eq!(action("l’envoyer"), "l’envoyer");
        assert_eq!(action("delete #3"), "continue");
        assert_eq!(action("2fa"), "continue");
    }

    #[test]
    fn events_decode_strictly() {
        assert_eq!(
            Incoming::decode(
                r#"{"type":"session.created","session":{"id":"s","history":{"id":"h"}}}"#
            ),
            Err(malformed("Skydive history session"))
        );
        assert_eq!(
            Incoming::decode(
                r#"{"type":"session.created","session":{"id":"s","state_revision":2,"window_index":0,
                    "history":{"id":"H","number":3,"resume":false,"retention_days":30,"remaining_items":0}}}"#
            ),
            Ok(Incoming::Created {
                session_id: "s".into(),
                history: Some(HistorySession {
                    id: "H".into(),
                    number: 3,
                    resume: false,
                    retention_days: 30,
                    remaining_items: 0,
                    last_item_sequence: None,
                }),
                state_revision: Some(2),
                window_index: Some(0),
            })
        );
        assert_eq!(
            Incoming::decode(
                r#"{"type":"computer.safety.finished","check_id":"c","outcome":"cancelled"}"#
            ),
            Ok(Incoming::SafetyFinished {
                check_id: "c".into(),
                outcome: Safety::Cancelled,
                explanation: None
            })
        );
        assert_eq!(
            Incoming::decode(r#"{"type":"telemetry.frame","frame_id":1}"#),
            Ok(Incoming::Ignored("telemetry.frame".into()))
        );
        for bad in [
            "not json",
            r#"{"type":"session.created","session":{}}"#,
            r#"{"type":"computer.commands","updates":[]}"#,
            r#"{"type":"computer.label.updated","title":"x"}"#,
            r#"{"type":"input.accepted","delivery":"other","client_event_id":"x"}"#,
            r#"{"type":"computer.commands","batch_seq":1,"updates":[{"op":"delta","command_id":"a","field":"text","append":[1]}]}"#,
        ] {
            assert!(Incoming::decode(bad).is_err(), "{bad}");
        }
        assert!(
            Incoming::decode(&format!(
                "{{\"type\":\"x\",\"pad\":\"{}\"}}",
                "a".repeat(LONGEST_EVENT)
            ))
            .is_err()
        );
    }

    #[test]
    fn a_batch_streams_in_as_begin_delta_ready_and_cancelled() {
        let batch = r#"{"type":"computer.commands","batch_seq":2,"updates":[
            {"op":"begin","command_id":"a","command_type":"computer.ink",
             "preview":{"type":"computer.ink","tool":"pen","points":["912,579"]}},
            {"op":"delta","command_id":"a","field":"points","append":["928,581"]},
            {"op":"ready","command_id":"a","input_video_capture_ntp_ms":4006342677998,
             "command":{"type":"computer.stop"}},
            {"op":"cancelled","command_id":"b","reason":"incomplete"}]}"#;
        let Ok(Incoming::Commands { batch: 2, updates }) = Incoming::decode(batch) else {
            panic!()
        };
        assert!(matches!(
            updates[0].op,
            Op::Begin {
                preview: Some(_),
                ..
            }
        ));
        assert_eq!(
            updates[1].op,
            Op::Delta {
                field: Field::Points,
                append: json!(["928,581"])
            }
        );
        assert!(matches!(
            updates[2].op,
            Op::Ready {
                capture_ntp_ms: Some(4006342677998),
                ..
            }
        ));
        assert_eq!(updates[3].op, Op::Cancelled);
    }

    #[test]
    fn results_carry_status_code_seconds_and_review() {
        let (_, sent) = result(
            "a",
            &Outcome::Succeeded {
                at: Seconds(12.5),
                review: Some(ReviewEnd::Elapsed),
            },
            &["ctrl"],
        );
        assert_eq!(
            sent["results"],
            json!([{"command_id":"a","status":"succeeded","timestamp":12.5,
                "output":{"review":"elapsed"}}])
        );
        assert_eq!(sent["held_modifiers"], json!(["ctrl"]));
        let (_, sent) = result("b", &Outcome::Skipped(Skip::StaleContext), &[]);
        assert_eq!(
            sent["results"],
            json!([{"command_id":"b","status":"skipped","code":"stale_context"}])
        );
        assert_eq!(sent["held_modifiers"], json!([]));
        let (_, sent) = result(
            "c",
            &Outcome::Interrupted(Interruption::ReviewCancelled),
            &[],
        );
        assert_eq!(sent["results"][0]["code"], "review_cancelled");
    }

    #[test]
    fn memory_events_decode_as_macos_reads_them() {
        let edit = json!({"update_id": "u1", "base_revision": 0, "next_task_id": 1,
            "upsert_tasks": [], "delete_task_ids": [], "upsert_files": [], "delete_file_ids": []});
        let decoded =
            Incoming::decode(&json!({"type": "memory.update", "update": edit}).to_string());
        assert!(matches!(
            decoded,
            Ok(Incoming::MemoryUpdate(UpdateBody::Whole(ref m))) if m.update_id == "u1"
        ));
        assert_eq!(
            Incoming::decode(
                r#"{"type":"memory.update","chunk":{"update_id":"u1","index":0,"count":2,"data":"e30="}}"#
            ),
            Ok(Incoming::MemoryUpdate(UpdateBody::Chunk {
                update_id: "u1".into(),
                index: 0,
                count: 2,
                data: b"{}".to_vec(),
            }))
        );
        assert_eq!(
            Incoming::decode(
                r#"{"type":"memory.history.request","origin_revision":4,"page_index":0,"stream":"gzip-binary-v1"}"#
            ),
            Ok(Incoming::HistoryRequest {
                origin_revision: 4,
                page_index: 0,
                stream: Some("gzip-binary-v1".into()),
            })
        );
        assert_eq!(
            Incoming::decode(
                r#"{"type":"memory.attachment.chunk","transfer_id":"t","attachment_id":"a","index":0,"count":1,"data":"YWI="}"#
            ),
            Ok(Incoming::AttachmentChunk {
                transfer_id: "t".into(),
                attachment_id: "a".into(),
                index: 0,
                count: 1,
                data: b"ab".to_vec(),
            })
        );
        assert!(matches!(
            Incoming::decode(
                r#"{"type":"memory.attachment.request","transfer_id":"t","attachment_id":"a"}"#
            ),
            Ok(Incoming::AttachmentRequest {
                update_id: None,
                ..
            })
        ));
        for bad in [
            json!({"type": "memory.update"}),
            json!({"type": "memory.update", "update": edit, "chunk": {}}),
            json!({"type": "memory.update", "update": {"update_id": "u1"}}),
            json!({"type": "memory.update", "chunk": {"update_id": "u", "index": 0, "count": 1, "data": "!"}}),
            json!({"type": "memory.history.request", "origin_revision": "4", "page_index": 0}),
            json!({"type": "memory.attachment.unavailable", "transfer_id": "t"}),
        ] {
            assert!(Incoming::decode(&bad.to_string()).is_err(), "{bad}");
        }
    }

    #[test]
    fn memory_answers_are_macos_shapes() {
        let committed = memory_updated("u1", &Applied::Committed(3));
        assert_eq!(committed["type"], "memory.updated");
        assert!(committed["event_id"].is_string());
        assert_eq!(
            (
                &committed["update_id"],
                &committed["outcome"],
                &committed["revision"]
            ),
            (&json!("u1"), &json!("committed"), &json!(3))
        );
        assert!(committed.get("reason").is_none());
        let rejected = memory_updated(
            "u2",
            &Applied::Rejected {
                revision: 3,
                reason: "revision_conflict",
            },
        );
        assert_eq!(
            (
                &rejected["outcome"],
                &rejected["revision"],
                &rejected["reason"]
            ),
            (&json!("rejected"), &json!(3), &json!("revision_conflict"))
        );
        let page = history_page(&PageChunk {
            origin_revision: 2,
            page_index: 1,
            chunk_index: 0,
            chunk_count: 1,
            data: b"[]".to_vec(),
            binary: false,
        });
        assert_eq!(
            (
                &page["type"],
                &page["origin_revision"],
                &page["page_index"],
                &page["data"]
            ),
            (
                &json!("memory.history.page"),
                &json!(2),
                &json!(1),
                &json!("W10=")
            )
        );
        let chunks = attachment_chunks("t", "a", &vec![7u8; memory::CHUNK + 1]);
        assert_eq!(chunks.len(), 2);
        assert_eq!(
            (&chunks[1]["index"], &chunks[1]["count"]),
            (&json!(1), &json!(2))
        );
        assert!(chunks[0].to_string().len() < LONGEST_EVENT);
        assert_eq!(
            attachment_unavailable("t", "a")["type"],
            "memory.attachment.unavailable"
        );
    }

    #[test]
    fn outbound_events_are_macos_shapes() {
        // Event ids are fresh uppercase UUIDs, as `UUID().uuidString`.
        let id = event_id();
        assert_eq!((id.len(), id.to_uppercase()), (36, id.clone()));
        assert_ne!(id, event_id());
        // A typed request is watched by its event id until `input.accepted`
        // names it: with a submission, the submission's id.
        let (id, text) = text_input("hi", None);
        assert_eq!(text["event_id"], json!(id));
        assert!(text.get("submission_id").is_none());
        let (id, text) = text_input("hi", Some("SUB"));
        assert_eq!(
            (id.as_str(), &text["event_id"], &text["submission_id"]),
            ("SUB", &json!("SUB"), &json!("SUB"))
        );
        // `client.error` is stamped on the NTP clock and keeps its fields
        // within macOS's lengths.
        let error = client_error(Some(&"c".repeat(200)), Some(INVALID_COMMAND));
        assert_eq!(error["code"], "command_failed");
        assert_eq!(error["command_id"].as_str().unwrap().len(), 128);
        assert!(error["observed_at_ntp_ms"].as_u64().unwrap() > 3_900_000_000_000);
        let answer = tool_not_declared("call");
        assert_eq!(
            (&answer["call_id"], &answer["status"]),
            (&json!("call"), &json!("failed"))
        );
    }

    #[test]
    fn every_server_event_decodes_to_what_the_session_acts_on() {
        let cases = [
            (
                r#"{"type":"session.closed","reason":"expired"}"#,
                Incoming::Closed(CloseReason::Expired),
            ),
            (
                r#"{"type":"computer.label.updated","label_id":"l","title":null}"#,
                Incoming::Label {
                    label_id: "l".into(),
                    title: None,
                },
            ),
            (
                r#"{"type":"computer.safety.started","check_id":"c"}"#,
                Incoming::SafetyStarted {
                    check_id: "c".into(),
                },
            ),
            (
                // The explanation is read leniently, as macOS reads it.
                r#"{"type":"computer.safety.finished","check_id":"c","outcome":"blocked","explanation":7}"#,
                Incoming::SafetyFinished {
                    check_id: "c".into(),
                    outcome: Safety::Blocked,
                    explanation: None,
                },
            ),
            (
                r#"{"type":"tool.call","call_id":"t"}"#,
                Incoming::ToolCall {
                    call_id: "t".into(),
                },
            ),
            (
                r#"{"type":"input.accepted","delivery":"inference_transport","client_event_id":"E"}"#,
                Incoming::Accepted {
                    client_event_id: "E".into(),
                    submission_id: None,
                },
            ),
            (
                r#"{"type":"error","client_event_id":"E","error":{"code":"model_busy","message":"Busy.","type":"service_unavailable_error"}}"#,
                Incoming::Error {
                    code: "model_busy".into(),
                    message: "Busy.".into(),
                    kind: Some("service_unavailable_error".into()),
                    client_event_id: Some("E".into()),
                },
            ),
            (
                r#"{"type":"computer.inspect.started","input_video_capture_ntp_ms":4006342677998}"#,
                Incoming::InspectStarted {
                    capture_ntp_ms: 4006342677998,
                },
            ),
            (
                r#"{"type":"memory.attachment.unavailable","transfer_id":"t","attachment_id":"a"}"#,
                Incoming::AttachmentUnavailable {
                    transfer_id: "t".into(),
                    attachment_id: "a".into(),
                },
            ),
            // Anything new is ignored, not a protocol error.
            (
                r#"{"type":"response.audio.delta","delta":"AAAA"}"#,
                Incoming::Ignored("response.audio.delta".into()),
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(Incoming::decode(text), Ok(expected), "{text}");
        }
        // A known type with a field macOS cannot read ends the session.
        for bad in [
            r#"{"type":"session.closed","reason":"bored"}"#,
            r#"{"type":"computer.safety.finished","check_id":"c","outcome":"maybe"}"#,
            r#"{"type":"error","error":{"code":"x"}}"#,
            r#"{"type":"computer.inspect.started","input_video_capture_ntp_ms":-1}"#,
            r#"{"type":"computer.commands","batch_seq":1,"updates":[{"op":"ready","command_id":"a","command":"computer.stop"}]}"#,
            r#"{"type":"computer.commands","batch_seq":1,"updates":[{"op":"shout","command_id":"a"}]}"#,
            r#"{"type":"computer.commands","batch_seq":1,"updates":[{"op":"cancelled"}]}"#,
            r#"{"no":"type"}"#,
        ] {
            assert!(Incoming::decode(bad).is_err(), "{bad}");
        }
    }
}
