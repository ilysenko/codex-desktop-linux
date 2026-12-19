//! The model's commands in words, for the debug panel.
//!
//! Read from the command as the server sent it, not from what the helper
//! made of it: a command the helper does not understand is shown as it
//! came, and its result says why it was refused.

use serde_json::Value;

use crate::server::wire::{Incoming, Op};
use crate::state::{DebugKind, DebugLog};

/// The longest text the panel quotes.
const QUOTED: usize = 60;

fn number(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{n:.0}")
    } else {
        format!("{n:.1}")
    }
}

fn point(value: &Value) -> Option<String> {
    let list = value.as_array()?;
    Some(format!(
        "{}, {}",
        number(list.first()?.as_f64()?),
        number(list.get(1)?.as_f64()?)
    ))
}

fn at(value: &Value) -> String {
    point(value).unwrap_or_else(|| "?".into())
}

/// One coordinate of a move: a place, or a step from where the pointer is.
fn coord(value: &Value) -> String {
    if let Some(to) = value["absolute"].as_f64() {
        number(to)
    } else if let Some(by) = value["relative"].as_f64() {
        format!("{}{}", if by < 0.0 { "−" } else { "+" }, number(by.abs()))
    } else {
        "?".into()
    }
}

/// Text in quotes, on one line, cut short.
pub fn quote(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| match c {
            '\n' => '⏎',
            '\t' => '⇥',
            c => c,
        })
        .collect();
    let count = flat.chars().count();
    if count > QUOTED {
        let cut: String = flat.chars().take(QUOTED).collect();
        format!("“{cut}…” ({count} chars)")
    } else {
        format!("“{flat}”")
    }
}

/// The JSON as it came, cut short.
fn raw(command: &Value) -> String {
    let text = command.to_string();
    if text.chars().count() > 90 {
        format!("{}…", text.chars().take(90).collect::<String>())
    } else {
        text
    }
}

/// What the server said, in the debug log. A command is logged as it
/// came, before it runs; its result marks it later.
pub fn log_incoming(text: &str, incoming: &Incoming, log: &mut DebugLog) {
    match incoming {
        Incoming::Created { .. } => log.add(DebugKind::Server, "session created"),
        Incoming::Closed(reason) => log.add(
            DebugKind::Server,
            format!("the server closed the session ({reason:?})"),
        ),
        Incoming::Label { title, .. } => log.add(
            DebugKind::Server,
            format!("title: {}", title.as_deref().unwrap_or("")),
        ),
        Incoming::SafetyStarted { .. } => log.add(DebugKind::Server, "safety check…"),
        Incoming::SafetyFinished {
            outcome,
            explanation,
            ..
        } => log.add(
            DebugKind::Server,
            format!(
                "safety check: {outcome:?}{}",
                explanation
                    .as_ref()
                    .map_or(String::new(), |why| format!(" ({why})"))
            ),
        ),
        Incoming::ToolCall { .. } => log.add(DebugKind::Server, "a tool call (not declared)"),
        Incoming::Accepted { .. } => log.add(DebugKind::Server, "request accepted"),
        Incoming::Error { code, message, .. } => {
            log.add(DebugKind::Server, format!("error {code}: {message}"))
        }
        Incoming::InspectStarted { .. } => log.add(DebugKind::Server, "the model looks closer"),
        Incoming::Commands { updates, .. } => {
            for update in updates {
                match &update.op {
                    Op::Ready { command, .. } => log.command(&update.command_id, describe(command)),
                    Op::Cancelled => log.add(
                        DebugKind::Model,
                        "a command was taken back before it was whole",
                    ),
                    Op::Begin { .. } | Op::Delta { .. } => {}
                }
            }
        }
        Incoming::MemoryUpdate(body) => log.add(
            DebugKind::Server,
            match body {
                crate::memory::UpdateBody::Whole(edit) => format!(
                    "memory: edit on revision {}: {} tasks, {} files, {} items",
                    edit.base_revision,
                    edit.upsert_tasks.len(),
                    edit.upsert_files.len(),
                    edit.upsert_items.len()
                ),
                crate::memory::UpdateBody::Chunk { index, count, .. } => {
                    format!("memory: edit chunk {}/{count}", index + 1)
                }
            },
        ),
        Incoming::HistoryRequest { page_index, .. } => log.add(
            DebugKind::Server,
            format!("memory: history page {page_index} asked"),
        ),
        Incoming::AttachmentRequest { .. }
        | Incoming::AttachmentChunk { .. }
        | Incoming::AttachmentUnavailable { .. } => {
            log.add(DebugKind::Server, "memory: attachment")
        }
        Incoming::Ignored(kind) => {
            let _ = text;
            log.add(DebugKind::Server, kind.clone());
        }
    }
}

/// What a command asks for, in words.
pub fn describe(command: &Value) -> String {
    let kind = command["type"].as_str().unwrap_or("");
    let str_field = |field: &str| command[field].as_str();
    let button = || str_field("button").unwrap_or("left");
    match kind {
        "computer.move" => {
            let relative =
                command["x"].get("relative").is_some() && command["y"].get("relative").is_some();
            format!(
                "move {} {}, {}",
                if relative { "by" } else { "to" },
                coord(&command["x"]),
                coord(&command["y"])
            )
        }
        "computer.click" => format!("click {}", button()),
        "computer.drag" => format!("drag: hold {} button", button()),
        "computer.press" => match (str_field("character"), str_field("key")) {
            (Some(character), _) => format!("press {}", quote(character)),
            (None, Some(key)) => format!("press {key}"),
            _ => format!("press ? {}", raw(command)),
        },
        "computer.hold" => format!("hold {}", str_field("key").unwrap_or("?")),
        "computer.release" => "release everything held".into(),
        "computer.text" => format!("type {}", quote(str_field("text").unwrap_or_default())),
        "computer.scroll" => {
            let part = |field: &str| command[field].as_f64().filter(|n| *n != 0.0).map(number);
            match (part("dx"), part("dy")) {
                (None, None) => "scroll by nothing".into(),
                (dx, dy) => {
                    let mut steps = Vec::new();
                    if let Some(dy) = dy {
                        steps.push(format!("dy {dy}"));
                    }
                    if let Some(dx) = dx {
                        steps.push(format!("dx {dx}"));
                    }
                    format!("scroll {}", steps.join(", "))
                }
            }
        }
        "computer.sleep" => format!(
            "wait {} ms",
            command["ms"].as_f64().map_or("?".into(), number)
        ),
        "computer.stop" => "end of turn".into(),
        "computer.hangup" => "hang up".into(),
        "computer.confirm" => format!(
            "review {} at {} for {} s",
            quote(str_field("action").unwrap_or_default()),
            at(&command["at"]),
            command["ms"]
                .as_f64()
                .map_or("?".into(), |ms| number(ms / 1000.0))
        ),
        "computer.confirm.cancel" => "take the review back".into(),
        "computer.wait" => format!(
            "wait until {}",
            command["timestamp"]
                .as_f64()
                .map_or("?".into(), |at| format!("{} s", number(at)))
        ),
        "computer.inspect" => "look closer".into(),
        "computer.ink" => {
            crate::ink::words(command).unwrap_or_else(|| format!("ink ? {}", raw(command)))
        }
        "computer.annotations.clear" => "clear the drawings".into(),
        _ => format!(
            "{} {}",
            if kind.is_empty() { "?" } else { kind },
            raw(command)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_commands_read_as_what_they_do() {
        let cases = [
            (
                json!({"type":"computer.move","x":{"absolute":512},"y":{"absolute":300.5}}),
                "move to 512, 300.5",
            ),
            (
                json!({"type":"computer.move","x":{"relative":-4},"y":{"relative":10}}),
                "move by −4, +10",
            ),
            (
                json!({"type":"computer.click","button":"right"}),
                "click right",
            ),
            (json!({"type":"computer.click"}), "click left"),
            (
                json!({"type":"computer.press","key":"enter"}),
                "press enter",
            ),
            (
                json!({"type":"computer.press","character":"w"}),
                "press “w”",
            ),
            (json!({"type":"computer.hold","key":"ctrl"}), "hold ctrl"),
            (
                json!({"type":"computer.text","text":"hi\nthere"}),
                "type “hi⏎there”",
            ),
            (
                json!({"type":"computer.scroll","dx":0,"dy":-600}),
                "scroll dy -600",
            ),
            (json!({"type":"computer.sleep","ms":500}), "wait 500 ms"),
            (
                json!({"type":"computer.confirm","at":[256.0,370.0],"ms":10000.0,"action":"discard document"}),
                "review “discard document” at 256, 370 for 10 s",
            ),
            (
                json!({"type":"computer.ink","tool":"pen","points":["1,2","3,4","5,6"],"color":"red","size":4.0}),
                "pen 1, 2 → 5, 6 (3 points)",
            ),
            (
                json!({"type":"computer.ink","tool":"text1","points":["10,20"],"color":"red","size":18.0,"text":"total"}),
                "write “total” at 10, 20",
            ),
            (
                json!({"type":"computer.wait","timestamp":130.5}),
                "wait until 130.5 s",
            ),
            (json!({"type":"computer.inspect"}), "look closer"),
            (
                json!({"type":"computer.annotations.clear"}),
                "clear the drawings",
            ),
            (json!({"type":"computer.stop"}), "end of turn"),
        ];
        for (command, words) in cases {
            assert_eq!(describe(&command), words);
        }
    }

    #[test]
    fn unknown_commands_show_as_they_came_and_long_text_is_cut() {
        let unknown = describe(&json!({"type":"computer.hotkey","name":"spotlight"}));
        assert!(unknown.starts_with("computer.hotkey {"), "{unknown}");
        assert!(unknown.contains(r#""name":"spotlight""#), "{unknown}");
        let long = "x".repeat(100);
        assert_eq!(
            quote(&long),
            format!("“{}…” (100 chars)", "x".repeat(QUOTED))
        );
    }
}
