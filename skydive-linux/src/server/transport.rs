//! The HTTP side of a session, as macOS does it: the offer goes up to
//! `realtime/sd` and the answer comes down; the primary dot is looked up
//! once a run; usage is read from `wham/usage`.
//!
//! One client, no redirects (macOS refuses them: the bearer must not
//! follow one), no cookies. Every request is one future; dropping it drops
//! the request.

use std::time::Duration;

use anyhow::Result;
use serde_json::{Value, json};

use super::auth::Credentials;
use super::wire::{COMMAND_EXTENSIONS, DRAWING};

const SIGNALLING: &str = "https://chatgpt.com/realtime/sd";
const PRIMARY_DOT: &str = "https://chatgpt.com/backend-api/tbo/primary";
const USAGE: &str = "https://chatgpt.com/backend-api/wham/usage";
/// The macOS client's version; the server asks for one it knows.
pub const CLIENT_VERSION: &str = "26.1213.1002518";
const USER_AGENT: &str = "Skydive/1.0 (Linux) SkydiveEvents/1";
/// macOS's deadlines.
pub const HTTP_DEADLINE: Duration = Duration::from_secs(20);
const PRIMARY_DOT_DEADLINE: Duration = Duration::from_secs(3);
const USAGE_DEADLINE: Duration = Duration::from_secs(10);
/// The largest answer macOS reads, and the largest error body it decodes.
const LONGEST_ANSWER: usize = 1 << 20;
const LONGEST_ERROR: usize = 64 << 10;
/// The longest context the server takes.
pub const LONGEST_CONTEXT: usize = 32_768;

/// What a session asks the server for.
pub struct Ask<'a> {
    pub sdp: &'a str,
    pub context: &'a str,
    /// The client answers `computer.inspect` (there is an inspect size).
    pub inspect: bool,
    pub dot_id: Option<&'a str>,
    /// The history session and the task state the session continues.
    pub memory: Option<&'a crate::memory::Offer>,
}

/// macOS's Default model speed: no `model`, this effort.
const REASONING_EFFORT: &str = "xhigh";

/// The offer body, keys as macOS writes them. The keyboard profile is the
/// server's `windows` one. `history` and `state_snapshot` carry the
/// memory, on a fresh session and on a resumed one alike; `input`
/// is empty: a request typed before the session opens goes as
/// `input.text.append` after `session.created`. `instant_connect` is sent
/// on every offer, as macOS sends it: the answer may be kept until a
/// request comes (a held session).
pub fn offer(ask: &Ask) -> Value {
    let mut computer = json!({
        "platform": "windows",
        "reasoning_effort": REASONING_EFFORT,
        "command_extensions": COMMAND_EXTENSIONS,
        "timing": {
            "sleep_mode": "relative",
            "client_monotonic": true,
            "client_action_freshness": true,
        },
        "previews": ["label_text"],
        "drawing": { "supported": DRAWING },
    });
    if ask.inspect {
        computer["inspect"] = json!(true);
    }
    let mut session = json!({
        "type": "skydive",
        "computer": computer,
        "frame_telemetry": true,
        "input": [],
    });
    if !ask.context.is_empty() {
        session["context"] = json!(ask.context);
    }
    if let Some(dot) = ask.dot_id {
        session["dot_id"] = json!(dot);
    }
    if let Some(memory) = ask.memory {
        session["history"] = memory.history.encode();
        session["state_snapshot"] = memory.state.clone();
    }
    let transport = json!({ "type": "webrtc", "dcid": 0, "sdp": ask.sdp, "instant_connect": true });
    json!({ "session": session, "transport": transport })
}

/// The server's answer to an offer.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub session_id: String,
    pub sdp: String,
}

/// What the server's `error.code` means, as macOS sorts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorClass {
    Forbidden,
    /// `main_dot_unavailable`, `main_dot_recap_unavailable`.
    ModelUnavailable,
    /// `service_unavailable_error` with `internal_error` or `model_busy`.
    Transient,
    Other,
}

pub fn classify(code: &str, kind: Option<&str>) -> ErrorClass {
    match code {
        "forbidden" => ErrorClass::Forbidden,
        "main_dot_unavailable" | "main_dot_recap_unavailable" => ErrorClass::ModelUnavailable,
        "internal_error" | "model_busy" if kind == Some("service_unavailable_error") => {
            ErrorClass::Transient
        }
        _ => ErrorClass::Other,
    }
}

/// Why an offer got no answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    /// 401: the credentials need renewing.
    Unauthorized,
    /// The server's error, by its body.
    Server {
        status: u16,
        code: String,
        class: ErrorClass,
        message: String,
    },
    /// No error body to read.
    Status(u16),
    /// A 201 whose body is not an answer.
    InvalidAnswer,
    /// The request did not complete (network, deadline).
    Network(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Unauthorized => f.write_str("Transceiver rejected the credentials (HTTP 401)"),
            Refusal::Server { message, .. } => f.write_str(message),
            Refusal::Status(status) => {
                write!(f, "Transceiver rejected the WebRTC offer (HTTP {status})")
            }
            Refusal::InvalidAnswer => f.write_str("Invalid Skydive session answer."),
            Refusal::Network(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Refusal {}

fn client(deadline: Duration) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(deadline)
        .build()?)
}

fn authorised(
    request: reqwest::RequestBuilder,
    credentials: &Credentials,
) -> reqwest::RequestBuilder {
    request
        .bearer_auth(&credentials.access_token)
        .header("ChatGPT-Account-ID", &credentials.account_id)
}

/// Read an error body as macOS does: `{error: {code, message, type?}}`.
fn server_error(status: u16, body: &[u8]) -> Refusal {
    if body.len() > LONGEST_ERROR {
        return Refusal::Status(status);
    }
    let value: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let error = &value["error"];
    match (error["code"].as_str(), error["message"].as_str()) {
        (Some(code), Some(message)) => Refusal::Server {
            status,
            code: code.to_string(),
            class: classify(code, error["type"].as_str()),
            message: message.to_string(),
        },
        _ => Refusal::Status(status),
    }
}

/// POST the offer. 201 with `{session: {id}, transport: {type, sdp}}` is
/// the only answer.
pub async fn exchange(credentials: &Credentials, body: &Value) -> Result<Answer, Refusal> {
    let network = |err: reqwest::Error| Refusal::Network(format!("{err}"));
    let response = authorised(
        client(HTTP_DEADLINE)
            .map_err(|err| Refusal::Network(format!("{err:#}")))?
            .post(SIGNALLING),
        credentials,
    )
    .header("OAI-Client-Version", CLIENT_VERSION)
    .header("User-Agent", USER_AGENT)
    .json(body)
    .send()
    .await
    .map_err(network)?;
    let status = response.status().as_u16();
    let body = response.bytes().await.map_err(network)?;
    read_answer(status, &body)
}

/// The response to an offer, by its status and body.
fn read_answer(status: u16, body: &[u8]) -> Result<Answer, Refusal> {
    match status {
        201 => {
            if body.len() > LONGEST_ANSWER {
                return Err(Refusal::InvalidAnswer);
            }
            let value: Value = serde_json::from_slice(body).map_err(|_| Refusal::InvalidAnswer)?;
            match (
                value["session"]["id"].as_str(),
                value["transport"]["sdp"].as_str(),
            ) {
                (Some(id), Some(sdp)) => Ok(Answer {
                    session_id: id.to_string(),
                    sdp: sdp.to_string(),
                }),
                _ => Err(Refusal::InvalidAnswer),
            }
        }
        401 => Err(Refusal::Unauthorized),
        403 => match server_error(status, body) {
            refusal @ Refusal::Server {
                class: ErrorClass::Forbidden,
                ..
            } => Err(refusal),
            // A 403 without `forbidden` takes macOS's credentials path.
            _ => Err(Refusal::Unauthorized),
        },
        _ => Err(server_error(status, body)),
    }
}

/// The account's primary dot (`aeon_id`), when the server selected one.
/// Anything but a clear answer within 3 s is none.
pub async fn primary_dot(credentials: &Credentials) -> Option<String> {
    let response = authorised(
        client(PRIMARY_DOT_DEADLINE).ok()?.get(PRIMARY_DOT),
        credentials,
    )
    .header("X-OpenAI-Product-Sku", "aeon")
    .header("Accept", "application/json")
    .send()
    .await
    .inspect_err(|err| eprintln!("skydive: primary model: {err}"))
    .ok()?;
    if !response.status().is_success() {
        eprintln!("skydive: primary model: HTTP {}", response.status());
        return None;
    }
    let value: Value = response.json().await.ok()?;
    let dot = dot_of(&value);
    if dot.is_none() {
        eprintln!(
            "skydive: primary model: none available ({})",
            value["selection"]
        );
    }
    dot
}

fn dot_of(value: &Value) -> Option<String> {
    let selection = &value["selection"];
    (selection["available"].as_bool() == Some(true))
        .then(|| selection["aeon_id"].as_str().map(str::to_string))
        .flatten()
}

/// The account's usage, as `wham/usage` reports it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    /// The plan's limit is reached.
    pub limit_reached: bool,
    /// When the limit lifts, Unix seconds.
    pub resets_at: Option<u64>,
    /// Work goes on on credits.
    pub using_credits: bool,
}

pub async fn usage(credentials: &Credentials) -> Option<Usage> {
    let response = authorised(client(USAGE_DEADLINE).ok()?.get(USAGE), credentials)
        .header("originator", "Codex Desktop")
        .header("OAI-App-Brand", "chatgpt")
        .header("x-openai-codex-pricing-chooser", "1")
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    usage_of(&response.json().await.ok()?)
}

/// `{rate_limit: {limit_reached, primary_window, secondary_window},
/// credits: {has_credits, unlimited}}`, Codex's shape of it.
fn usage_of(value: &Value) -> Option<Usage> {
    let limit = value.get("rate_limit")?;
    let limit_reached = limit["limit_reached"].as_bool().unwrap_or(false)
        || limit["allowed"].as_bool() == Some(false);
    let resets_at = ["primary_window", "secondary_window"]
        .iter()
        .filter_map(|window| {
            let window = &limit[*window];
            let used = window["used_percent"].as_f64()?;
            (used >= 100.0).then(|| window["reset_at"].as_u64())?
        })
        .max();
    let credits = &value["credits"];
    let has_credits = credits["has_credits"].as_bool() == Some(true)
        || credits["unlimited"].as_bool() == Some(true);
    Some(Usage {
        limit_reached: limit_reached && !has_credits,
        resets_at,
        using_credits: limit_reached && has_credits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask<'a>() -> Ask<'a> {
        Ask {
            sdp: "v=0",
            context: "Screen 1024×576, inspect 1504×846.",
            inspect: true,
            dot_id: None,
            memory: None,
        }
    }

    #[test]
    fn the_offer_is_macos_offer_with_the_windows_profile() {
        let body = offer(&ask());
        let session = &body["session"];
        assert_eq!(session["type"], "skydive");
        assert_eq!(session["computer"]["platform"], "windows");
        assert_eq!(session["computer"]["reasoning_effort"], "xhigh");
        assert_eq!(session["computer"]["inspect"], true);
        assert_eq!(
            session["computer"]["timing"],
            json!({"sleep_mode":"relative","client_monotonic":true,"client_action_freshness":true})
        );
        assert_eq!(
            session["computer"]["drawing"],
            json!({"supported": ["ink", "annotations.clear"]})
        );
        assert_eq!(session["computer"]["previews"], json!(["label_text"]));
        assert_eq!(session["frame_telemetry"], true);
        assert_eq!(session["input"], json!([]));
        assert!(session.get("history").is_none() && session.get("dot_id").is_none());
        assert_eq!(
            body["transport"],
            json!({"type":"webrtc","dcid":0,"sdp":"v=0","instant_connect":true})
        );
        let mut asked = ask();
        asked.inspect = false;
        asked.dot_id = Some("dot");
        let body = offer(&asked);
        assert!(body["session"]["computer"].get("inspect").is_none());
        assert_eq!(body["session"]["dot_id"], "dot");
    }

    #[test]
    fn the_offer_carries_the_memory_as_macos_does() {
        let fresh = crate::memory::Offer {
            history: crate::memory::record::HistorySession {
                id: "H".into(),
                number: 12,
                resume: false,
                retention_days: 30,
                remaining_items: 0,
                last_item_sequence: None,
            },
            state: json!({"tasks":[],"version":1,"files":[],"next_task_id":1,"revision":0}),
            revision: 0,
        };
        let mut asked = ask();
        asked.memory = Some(&fresh);
        let session = &offer(&asked)["session"];
        // The capture of macOS's offer (`offer-body.json`).
        assert_eq!(
            session["history"],
            json!({"id":"H","number":12,"resume":false,"retention_days":30,"remaining_items":0})
        );
        assert_eq!(
            session["state_snapshot"],
            json!({"tasks":[],"version":1,"files":[],"next_task_id":1,"revision":0})
        );
        assert!(session.get("state_checkpoint").is_none());
        let resumed = crate::memory::Offer {
            history: crate::memory::record::HistorySession {
                resume: true,
                last_item_sequence: Some(7),
                ..fresh.history.clone()
            },
            state: json!({"revision": 4, "last_update_id": "u"}),
            revision: 4,
        };
        asked.memory = Some(&resumed);
        let session = &offer(&asked)["session"];
        assert_eq!(session["history"]["resume"], true);
        assert_eq!(session["history"]["last_item_sequence"], 7);
        // "The last item sequence requires a resumed client snapshot."
        assert_eq!(session["state_snapshot"]["revision"], 4);
        assert!(session.get("state_checkpoint").is_none());
    }

    #[test]
    fn errors_are_sorted_by_code() {
        assert_eq!(classify("forbidden", None), ErrorClass::Forbidden);
        assert_eq!(
            classify("main_dot_recap_unavailable", None),
            ErrorClass::ModelUnavailable
        );
        assert_eq!(
            classify("model_busy", Some("service_unavailable_error")),
            ErrorClass::Transient
        );
        assert_eq!(classify("model_busy", None), ErrorClass::Other);
        assert_eq!(
            server_error(400, br#"{"error":{"code":"x","message":"Bad offer"}}"#).to_string(),
            "Bad offer"
        );
        assert_eq!(
            server_error(502, b"<html>").to_string(),
            "Transceiver rejected the WebRTC offer (HTTP 502)"
        );
    }

    #[test]
    fn only_a_201_with_a_session_and_an_sdp_is_an_answer() {
        let answer = br#"{"session":{"id":"s1"},"transport":{"type":"webrtc","sdp":"v=0"}}"#;
        assert_eq!(
            read_answer(201, answer),
            Ok(Answer {
                session_id: "s1".into(),
                sdp: "v=0".into()
            })
        );
        // Another success code is not an answer, whatever its body.
        assert_eq!(read_answer(200, answer), Err(Refusal::Status(200)));
        assert_eq!(
            read_answer(201, br#"{"session":{"id":"s1"}}"#),
            Err(Refusal::InvalidAnswer)
        );
        assert_eq!(read_answer(201, b"nope"), Err(Refusal::InvalidAnswer));
        // 401 renews the credentials; so does a 403 that is not
        // `forbidden`, as on macOS. A `forbidden` 403 is no access.
        assert_eq!(read_answer(401, b""), Err(Refusal::Unauthorized));
        assert_eq!(
            read_answer(403, br#"{"error":{"code":"token_expired","message":"x"}}"#),
            Err(Refusal::Unauthorized)
        );
        assert!(matches!(
            read_answer(403, br#"{"error":{"code":"forbidden","message":"No."}}"#),
            Err(Refusal::Server {
                status: 403,
                class: ErrorClass::Forbidden,
                ..
            })
        ));
        // An error body too large to read is only its status.
        let huge = format!(
            r#"{{"error":{{"code":"x","message":"{}"}}}}"#,
            "m".repeat(LONGEST_ERROR)
        );
        assert_eq!(read_answer(500, huge.as_bytes()), Err(Refusal::Status(500)));
    }

    #[test]
    fn the_primary_dot_and_usage_are_read() {
        assert_eq!(
            dot_of(&json!({"selection":{"available":true,"aeon_id":"a1"}})).as_deref(),
            Some("a1")
        );
        assert_eq!(
            dot_of(&json!({"selection":{"available":false,"aeon_id":"a1"}})),
            None
        );
        let usage = usage_of(&json!({"rate_limit":{"allowed":false,"limit_reached":true,
            "primary_window":{"used_percent":100,"reset_at":1797400000}},
            "credits":{"has_credits":false}}))
        .unwrap();
        assert_eq!(
            usage,
            Usage {
                limit_reached: true,
                resets_at: Some(1797400000),
                using_credits: false
            }
        );
        let usage = usage_of(&json!({"rate_limit":{"limit_reached":true},
            "credits":{"has_credits":true}}))
        .unwrap();
        assert!(usage.using_credits && !usage.limit_reached);
    }
}
