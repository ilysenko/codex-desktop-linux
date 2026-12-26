//! The model's turn, as the server tells it, not as a guess from quiet.
//!
//! A request (typed or spoken) makes the server set a task `active` in
//! `memory.update`, at once and with an empty title, then with its title;
//! the task becomes `done` (reason `success`) when the model ends it,
//! right after `computer.stop` when it stops the session. A turn is under
//! way from the request until no task is active. The task's title is the
//! status pill's. The memory's items say what the model does meanwhile:
//! `reasoning` and `command` are it working, `assistant_text` is it
//! saying something to the user, after which it waits for them. Where the
//! server has told of no task at all, the model's commands are the turn,
//! until it speaks to the user or stops.

use std::time::Instant;

use crate::memory::record::{Kind, Mutation, TaskState};

/// How a turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// The task is done (`success`).
    Done,
    /// It ended otherwise: cancelled, failed, put aside.
    Otherwise,
}

#[derive(Debug, Default)]
pub struct Turn {
    /// The tasks the server holds active: id, title, and when it became
    /// active here.
    active: Vec<(i64, String, Instant)>,
    /// A request went that no task has taken up yet.
    asked: bool,
    /// The model's last word was to the user.
    said: bool,
    /// The newest title of the turn, kept after its task ends.
    title: String,
    /// The server has told of a task: tasks are the turn.
    tracked: bool,
}

impl Turn {
    /// A request went to the server.
    pub fn asked(&mut self) {
        self.asked = true;
        self.said = false;
    }

    /// The model sent commands: it is at work. Only where no task tells
    /// the turn do they start one.
    pub fn commanded(&mut self) {
        if !self.tracked && self.active.is_empty() {
            self.asked = true;
        }
        self.said = false;
    }

    /// What a `memory.update` says of the turn: how it ended, if it did.
    pub fn update(&mut self, mutation: &Mutation, now: Instant) -> Option<Ended> {
        let was = self.on();
        let mut ended = None;
        self.tracked |= !mutation.upsert_tasks.is_empty();
        for task in &mutation.upsert_tasks {
            let at = self.active.iter().position(|(id, ..)| *id == task.id);
            match (task.state, at) {
                // A request the running task takes up (Continue task, a
                // follow-up the server folds in) is that task's from now.
                (TaskState::Active, Some(at)) => {
                    self.active[at].1 = task.title.clone();
                    self.asked = false;
                }
                (TaskState::Active, None) => {
                    self.active.push((task.id, task.title.clone(), now));
                    self.asked = false;
                }
                (_, Some(at)) => {
                    self.active.remove(at);
                    ended = Some(match (task.state, task.reason.as_deref()) {
                        (TaskState::Done, Some("success")) => Ended::Done,
                        _ => Ended::Otherwise,
                    });
                }
                (_, None) => {}
            }
            if task.state == TaskState::Active && !task.title.is_empty() {
                self.title = task.title.clone();
            }
        }
        for id in &mutation.delete_task_ids {
            self.active.retain(|(active, ..)| active != id);
        }
        for item in &mutation.upsert_items {
            match item.kind {
                Kind::AssistantText => {
                    self.said = true;
                    // An answer with no task: the request was a question.
                    if self.active.is_empty() {
                        self.asked = false;
                    }
                }
                Kind::Reasoning | Kind::Command | Kind::UserText => self.said = false,
                _ => {}
            }
        }
        if was && !self.on() {
            ended.or(Some(Ended::Otherwise))
        } else {
            None
        }
    }

    /// The model's own `computer.stop`: whatever it was doing is done.
    pub fn stopped(&mut self) -> bool {
        let was = self.on();
        self.active.clear();
        self.asked = false;
        was
    }

    pub fn on(&self) -> bool {
        self.asked || !self.active.is_empty()
    }

    /// The model waits for the user's answer.
    pub fn said(&self) -> bool {
        self.said
    }

    /// The title of the newest active task that has one, else the last
    /// one the turn had.
    pub fn title(&self) -> &str {
        self.active
            .iter()
            .rev()
            .map(|(_, title, _)| title.as_str())
            .find(|title| !title.is_empty())
            .unwrap_or(&self.title)
    }

    /// A new title from `computer.label.updated`.
    pub fn label(&mut self, title: String) {
        self.title = title;
    }

    /// A turn starts with nothing of the last one's.
    pub fn clear_title(&mut self) {
        if !self.on() {
            self.title.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn update(tasks: serde_json::Value, items: &[&str]) -> Mutation {
        let items: Vec<_> = items
            .iter()
            .enumerate()
            .map(|(i, kind)| {
                json!({
                    "id": format!("i{i}"), "kind": kind, "task_ids": [],
                    "created": 1.0, "expires_at": 9e9, "revision": i
                })
            })
            .collect();
        Mutation::decode(&json!({
            "update_id": "u", "base_revision": 1, "next_task_id": 50,
            "upsert_tasks": tasks, "delete_task_ids": [], "upsert_files": [],
            "delete_file_ids": [], "upsert_items": items, "delete_item_ids": []
        }))
        .unwrap()
    }

    fn task(id: i64, state: &str, title: &str, reason: Option<&str>) -> serde_json::Value {
        let mut task = json!({
            "id": id, "title": title, "request": "", "source": "typed",
            "state": state, "hidden": false, "created": 1.0
        });
        if let Some(reason) = reason {
            task["reason"] = json!(reason);
        }
        task
    }

    #[test]
    fn a_turn_runs_from_the_request_until_its_task_is_done() {
        // As macOS's session 3: active untitled, titled, done after stop.
        let now = Instant::now();
        let mut turn = Turn::default();
        assert!(!turn.on());
        turn.asked();
        assert!(turn.on());
        let first = update(json!([task(43, "active", "", None)]), &["user_text"]);
        assert_eq!(turn.update(&first, now), None);
        assert!(turn.on());
        assert_eq!(turn.title(), "");
        // Another task, done long ago, is no news.
        let other = update(
            json!([task(42, "done", "Safari versions", Some("success"))]),
            &["reasoning"],
        );
        assert_eq!(turn.update(&other, now), None);
        let titled = update(
            json!([task(43, "active", "Finder, TextEdit and settings", None)]),
            &[],
        );
        turn.update(&titled, now);
        assert_eq!(turn.title(), "Finder, TextEdit and settings");
        // Commands and their results go by; the turn goes on.
        turn.update(&update(json!([]), &["command", "command_result"]), now);
        assert!(turn.on());
        let done = update(
            json!([task(
                43,
                "done",
                "Finder, TextEdit and settings",
                Some("success")
            )]),
            &[],
        );
        assert_eq!(turn.update(&done, now), Some(Ended::Done));
        assert!(!turn.on());
        // The title stays for the pill to say it is done.
        assert_eq!(turn.title(), "Finder, TextEdit and settings");
    }

    #[test]
    fn a_task_put_aside_ends_the_turn_otherwise_and_an_answer_ends_a_question() {
        let now = Instant::now();
        let mut turn = Turn::default();
        turn.asked();
        turn.update(&update(json!([task(1, "active", "Mail", None)]), &[]), now);
        let aside = update(json!([task(1, "queued", "Mail", Some("paused"))]), &[]);
        assert_eq!(turn.update(&aside, now), Some(Ended::Otherwise));
        // A question with no task: the answer ends it.
        turn.asked();
        assert!(turn.on());
        turn.update(&update(json!([]), &["reasoning"]), now);
        assert!(turn.on() && !turn.said());
        assert_eq!(
            turn.update(&update(json!([]), &["assistant_text"]), now),
            Some(Ended::Otherwise)
        );
        assert!(!turn.on());
        // With a task, an answer is the model waiting for the user: the
        // turn goes on.
        turn.asked();
        turn.update(&update(json!([task(2, "active", "Trip", None)]), &[]), now);
        turn.update(&update(json!([]), &["assistant_text"]), now);
        assert!(turn.on() && turn.said());
        turn.update(&update(json!([]), &["reasoning"]), now);
        assert!(!turn.said());
        assert!(turn.stopped());
        assert!(!turn.on());
    }

    #[test]
    fn a_request_the_running_task_takes_up_ends_with_that_task() {
        let now = Instant::now();
        let mut turn = Turn::default();
        turn.asked();
        turn.update(&update(json!([task(7, "active", "Sheet", None)]), &[]), now);
        // Continue task: the server keeps task 7 and works on.
        turn.asked();
        turn.update(
            &update(json!([task(7, "active", "Sheet", None)]), &["reasoning"]),
            now,
        );
        let done = update(json!([task(7, "done", "Sheet", Some("success"))]), &[]);
        assert_eq!(turn.update(&done, now), Some(Ended::Done));
        assert!(!turn.on());
    }

    #[test]
    fn commands_are_the_turn_only_where_no_task_tells_it() {
        let now = Instant::now();
        // No task ever: the commands are the turn, an answer ends it.
        let mut turn = Turn::default();
        turn.commanded();
        assert!(turn.on());
        assert_eq!(
            turn.update(&update(json!([]), &["assistant_text"]), now),
            Some(Ended::Otherwise)
        );
        // Tasks tell the turn: a stray command after the task is no turn.
        turn.asked();
        turn.update(&update(json!([task(5, "active", "Desk", None)]), &[]), now);
        turn.update(
            &update(json!([task(5, "done", "Desk", Some("success"))]), &[]),
            now,
        );
        turn.commanded();
        assert!(!turn.on());
    }
}
