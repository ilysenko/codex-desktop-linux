//! The memory kept on this computer, one store per ChatGPT account: the
//! task state the server edits (tasks, sealed files, history items, the
//! revision), the attachments of the items, and the history sessions'
//! numbering.
//!
//! The state is `memory.json`, replaced whole by a temporary file and a
//! rename, so that a crash leaves the old state or the new one, and
//! `journal.jsonl`, the server's edits committed since, one line each,
//! on the disk before the edit is answered. The server edits often (an
//! edit for every reasoning step of the model), so an edit costs one
//! appended line; the journal is folded into `memory.json` when the store
//! opens, when a session begins and when it grows long. A line a crash cut
//! short was never answered and is dropped. An attachment is its own file
//! under `attachments/`, written atomically. A state file that cannot be
//! read is put aside and the store starts empty: the server takes whatever
//! state the client offers.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{Value, json};

use super::record::{File, HistorySession, Invalid, Item, Kind, Mutation, Task, TaskState};

/// macOS keeps the history this many days.
pub const RETENTION_DAYS: i64 = 30;
const DAY: f64 = 86_400.0;
/// The format of `memory.json`.
const FORMAT: i64 = 1;
/// The journal is folded into the state file past this size.
const JOURNAL_LIMIT: u64 = 8 << 20;
/// How many tasks the snapshot carries: the most recent visible ones,
/// as macOS offers them. The others, their files and the whole history go
/// as restore pages.
const SNAPSHOT_TASKS: usize = 10;

/// The task state, as the server last committed it here.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub revision: i64,
    pub last_update_id: Option<String>,
    /// The committed edit's digest: a retry of it is answered again.
    pub last_digest: Option<String>,
    pub next_task_id: i64,
    pub tasks: BTreeMap<i64, Task>,
    pub files: BTreeMap<String, File>,
    pub items: BTreeMap<String, Item>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            revision: 0,
            last_update_id: None,
            last_digest: None,
            next_task_id: 1,
            tasks: BTreeMap::new(),
            files: BTreeMap::new(),
            items: BTreeMap::new(),
        }
    }
}

/// The history session the last session wrote to.
#[derive(Clone, Debug, PartialEq)]
pub struct Current {
    pub id: String,
    pub number: i64,
    /// `session.created`'s `window_index`, once the server named it.
    pub window: Option<i64>,
}

/// How an edit came out: macOS's `memory.updated` outcomes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Applied {
    /// Kept at this revision.
    Committed(i64),
    /// Not kept; the state stays at this revision. `revision_conflict` or
    /// `storage_failure`.
    Rejected { revision: i64, reason: &'static str },
}

/// What one session offers of the state: the snapshot, and the records
/// left out of it as their JSON, in the order of the restore pages.
#[derive(Clone, Debug, PartialEq)]
pub struct Offered {
    /// `state_snapshot`.
    pub snapshot: Value,
    pub revision: i64,
    /// The tasks left out, newest first (`deferred_tasks`).
    pub tasks: Vec<String>,
    /// Their files, by the task (`deferred_files`).
    pub files: Vec<String>,
    /// Every history item, newest first (`remaining_items`).
    pub items: Vec<String>,
}

pub struct Store {
    dir: PathBuf,
    /// The bytes in the journal.
    journal: u64,
    /// An append failed part way: the journal may end in a broken line,
    /// which would hide every line after it. The state is written whole
    /// (and the journal removed) before the next append.
    torn: bool,
    /// The last history session's number; the next fresh one is one more.
    pub number: i64,
    pub current: Option<Current>,
    pub state: State,
}

/// The store's directory name for an account: its id, kept to the safe
/// characters.
fn account_dir(account: &str) -> String {
    let name: String = account
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    if name.is_empty() {
        "default".into()
    } else {
        name
    }
}

/// An attachment's file name: its id in hex, whatever it holds.
fn attachment_file(id: &str) -> String {
    id.bytes().map(|byte| format!("{byte:02x}")).collect()
}

/// Write a file whole, or leave the old one.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    private_dir(dir)?;
    let temporary = dir.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("memory"),
        std::process::id()
    ));
    let written = (|| {
        let mut file = private_file().write(true).truncate(true).open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)?;
        // The rename itself must reach the disk.
        std::fs::File::open(dir)?.sync_all()
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// The memory holds what the user asked in plain text: only the user
/// reads it. A directory is made 0700, and its parents up to the memory
/// root too.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // One made before, by an earlier build, too.
    let permissions = std::fs::metadata(dir)?.permissions();
    if permissions.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// A file only the user reads (0600), created if missing.
fn private_file() -> std::fs::OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = std::fs::OpenOptions::new();
    options.create(true).mode(0o600);
    options
}

impl State {
    fn encode(&self) -> Value {
        let mut state = json!({
            "revision": self.revision,
            "next_task_id": self.next_task_id,
            "tasks": self.tasks.values().map(Task::encode).collect::<Vec<_>>(),
            "files": self.files.values().map(File::encode).collect::<Vec<_>>(),
            "items": self.items.values().map(Item::encode).collect::<Vec<_>>(),
        });
        if let Some(id) = &self.last_update_id {
            state["last_update_id"] = json!(id);
        }
        if let Some(digest) = &self.last_digest {
            state["last_digest"] = json!(digest);
        }
        state
    }

    fn decode(value: &Value) -> Result<Self, Invalid> {
        let list = |key: &str| {
            value[key]
                .as_array()
                .cloned()
                .ok_or_else(|| Invalid(format!("the stored state has no {key}")))
        };
        let int = |key: &str| {
            value[key]
                .as_i64()
                .ok_or_else(|| Invalid(format!("the stored state has no {key}")))
        };
        Ok(Self {
            revision: int("revision")?,
            last_update_id: value["last_update_id"].as_str().map(str::to_string),
            last_digest: value["last_digest"].as_str().map(str::to_string),
            next_task_id: int("next_task_id")?,
            tasks: list("tasks")?
                .iter()
                .map(|task| Task::decode(task).map(|task| (task.id, task)))
                .collect::<Result<_, _>>()?,
            files: list("files")?
                .iter()
                .map(|file| File::decode(file).map(|file| (file.id.clone(), file)))
                .collect::<Result<_, _>>()?,
            items: list("items")?
                .iter()
                .map(|item| Item::decode(item).map(|item| (item.id.clone(), item)))
                .collect::<Result<_, _>>()?,
        })
    }

    /// Whether an edit whose base is this state can be carried out:
    /// macOS's "Invalid revision or task allocation in a task mutation."
    fn check(&self, mutation: &Mutation) -> Result<(), &'static str> {
        let allocated = |id: i64| 0 < id && id < mutation.next_task_id;
        if mutation.update_id.is_empty()
            || self.revision == i64::MAX
            || mutation.next_task_id < self.next_task_id
            || !mutation.upsert_tasks.iter().all(|task| allocated(task.id))
        {
            return Err("invalid revision or task allocation");
        }
        Ok(())
    }

    /// Carry out an edit that passed [`State::check`].
    fn edit(&mut self, mutation: &Mutation) {
        for task in &mutation.upsert_tasks {
            self.tasks.insert(task.id, task.clone());
        }
        for file in &mutation.upsert_files {
            self.files.insert(file.id.clone(), file.clone());
        }
        for id in &mutation.delete_file_ids {
            self.files.remove(id);
        }
        for id in &mutation.delete_task_ids {
            self.tasks.remove(id);
            // A file goes with the task that owns it.
            self.files.retain(|_, file| file.owner_task_id != Some(*id));
        }
        for item in &mutation.upsert_items {
            self.items.insert(item.id.clone(), item.clone());
        }
        for id in &mutation.delete_item_ids {
            self.items.remove(id);
        }
        self.revision += 1;
        self.last_update_id = Some(mutation.update_id.clone());
        self.last_digest = Some(mutation.digest());
        self.next_task_id = mutation.next_task_id;
    }

    /// The tasks kept by macOS's retention: what is not done, what was
    /// used within the cutoff, what a shared note cites, and what the
    /// notes of kept tasks cite.
    fn kept_tasks(&self, cutoff: f64) -> std::collections::BTreeSet<i64> {
        let mut kept: std::collections::BTreeSet<i64> = self
            .tasks
            .values()
            .filter(|task| {
                task.state != TaskState::Done || task.last_accessed.unwrap_or(task.created) > cutoff
            })
            .map(|task| task.id)
            .collect();
        for file in self.files.values() {
            if file.owner_task_id.is_none() {
                kept.extend(&file.referenced_task_ids);
            }
        }
        loop {
            let more: Vec<i64> = self
                .files
                .values()
                .filter(|file| {
                    file.owner_task_id
                        .is_some_and(|owner| kept.contains(&owner))
                })
                .flat_map(|file| file.referenced_task_ids.iter().copied())
                .filter(|id| !kept.contains(id))
                .collect();
            if more.is_empty() {
                return kept;
            }
            kept.extend(more);
        }
    }

    fn drop_tasks_but(&mut self, kept: &std::collections::BTreeSet<i64>) -> bool {
        let before = (self.tasks.len(), self.files.len());
        self.tasks.retain(|id, _| kept.contains(id));
        self.files
            .retain(|_, file| file.owner_task_id.is_none_or(|owner| kept.contains(&owner)));
        before != (self.tasks.len(), self.files.len())
    }

    /// macOS's retention at `now` (server seconds): items past their
    /// expiry and conversation text older than the retention, done tasks
    /// nobody used within it. Whether anything went.
    fn prune(&mut self, now: f64) -> bool {
        let cutoff = now - RETENTION_DAYS as f64 * DAY;
        let items = self.items.len();
        self.items.retain(|_, item| {
            !(item.expires_at <= now
                || (matches!(item.kind, Kind::UserText | Kind::AssistantText)
                    && item.created <= cutoff))
        });
        let kept = self.kept_tasks(cutoff);
        self.drop_tasks_but(&kept) || items != self.items.len()
    }

    /// Put the tasks still under way aside, as macOS does when it quits
    /// or comes back after a crash: queued, with the reason the model
    /// reads, so that a new session does not take them up by itself.
    /// Whether any was.
    fn pause_unfinished(&mut self, reason: &str, now: f64) -> bool {
        let mut paused = false;
        for task in self.tasks.values_mut() {
            if task.state == TaskState::Active {
                task.state = TaskState::Queued;
                task.changed = Some(now);
                task.deactivated = Some(now);
                task.reason = Some(reason.to_string());
                paused = true;
            }
        }
        paused
    }

    /// "Reset Skydive's memory": shared notes, completed tasks and the
    /// session history go; unfinished tasks, their notes and the items
    /// those still cite stay.
    fn reset(&mut self) {
        self.files.retain(|_, file| file.owner_task_id.is_some());
        self.tasks.retain(|_, task| task.state != TaskState::Done);
        let kept: std::collections::BTreeSet<i64> = self.tasks.keys().copied().collect();
        self.drop_tasks_but(&kept);
        let cited: std::collections::BTreeSet<&str> = self
            .files
            .values()
            .flat_map(|file| file.referenced_item_ids.iter().map(String::as_str))
            .chain(
                self.tasks
                    .values()
                    .filter_map(|task| task.origin_item_id.as_deref()),
            )
            .collect();
        self.items.retain(|id, _| cited.contains(id.as_str()));
    }

    /// `state_snapshot`: the most recent visible tasks and their files,
    /// with the sizes of what is left out; the rest goes as restore pages.
    fn offer(&self) -> Offered {
        let recent: std::collections::BTreeSet<i64> = self
            .tasks
            .values()
            .rev()
            .filter(|task| !task.hidden)
            .take(SNAPSHOT_TASKS)
            .map(|task| task.id)
            .collect();
        let in_snapshot = |file: &File| {
            file.owner_task_id
                .is_none_or(|owner| recent.contains(&owner))
        };
        let deferred_tasks: Vec<&Task> = self
            .tasks
            .values()
            .rev()
            .filter(|task| !recent.contains(&task.id))
            .collect();
        let tasks: Vec<String> = deferred_tasks
            .iter()
            .map(|task| task.encode().to_string())
            .collect();
        // The files of the tasks left out, by the task, newest task first.
        let mut owners: BTreeMap<i64, Vec<String>> = BTreeMap::new();
        for file in self.files.values().filter(|file| !in_snapshot(file)) {
            let owner = file.owner_task_id.expect("a left-out file has an owner");
            owners
                .entry(owner)
                .or_default()
                .push(file.encode().to_string());
        }
        let deferred_files: Vec<Value> = owners
            .iter()
            .rev()
            .map(|(task, files)| {
                json!({
                    "task_id": task,
                    "count": files.len(),
                    "wire_bytes": files.iter().map(String::len).sum::<usize>(),
                })
            })
            .collect();
        let mut snapshot = json!({
            "version": 1,
            "revision": self.revision,
            "next_task_id": self.next_task_id,
            "tasks": self
                .tasks
                .values()
                .filter(|task| recent.contains(&task.id))
                .map(Task::encode)
                .collect::<Vec<_>>(),
            "files": self
                .files
                .values()
                .filter(|file| in_snapshot(file))
                .map(File::encode)
                .collect::<Vec<_>>(),
            "deferred_tasks": {
                "ids": deferred_tasks.iter().map(|task| task.id).collect::<Vec<_>>(),
                "visible_count": deferred_tasks.iter().filter(|task| !task.hidden).count(),
                "wire_bytes": tasks.iter().map(String::len).sum::<usize>(),
                "submission_ids": deferred_tasks
                    .iter()
                    .filter_map(|task| task.submission_id.as_deref())
                    .collect::<Vec<_>>(),
            },
            "deferred_files": deferred_files,
        });
        if let Some(id) = &self.last_update_id {
            snapshot["last_update_id"] = json!(id);
        }
        // History newest first, as macOS streams it (`created DESC, id
        // ASC`).
        let mut items: Vec<&Item> = self.items.values().collect();
        items.sort_by(|a, b| b.created.total_cmp(&a.created).then(a.id.cmp(&b.id)));
        Offered {
            snapshot,
            revision: self.revision,
            tasks,
            files: owners.into_values().rev().flatten().collect(),
            items: items.iter().map(|item| item.encode().to_string()).collect(),
        }
    }
}

/// Why the tasks still under way are paused, in macOS's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pause {
    /// The session ended with a task under way.
    Quit,
    /// A fresh session finds a task under way: the last one never ended.
    Crashed,
}

impl Pause {
    fn reason(self) -> &'static str {
        match self {
            Pause::Quit => {
                "This task was automatically paused because the user quit the app. Resume this task on user request."
            }
            Pause::Crashed => {
                "This task was automatically paused because the app crashed. Resume this task on user request."
            }
        }
    }
}

impl Store {
    /// The store of `account` under `root`.
    pub fn open(root: &Path, account: &str) -> Self {
        let dir = root.join(account_dir(account));
        let mut store = Self {
            dir,
            journal: 0,
            torn: false,
            number: 0,
            current: None,
            state: State::default(),
        };
        let path = store.path();
        let read = match std::fs::read(&path) {
            Ok(text) => serde_json::from_slice::<Value>(&text)
                .map_err(|err| Invalid(err.to_string()))
                .and_then(|value| store.read(&value)),
            // A store that never folded its journal has only the journal.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => {
                eprintln!("skydive: memory: {}: {err}", path.display());
                return store;
            }
        };
        match read {
            Ok(()) => {
                if store.replay() {
                    // Folded in, the journal can go.
                    if let Err(err) = store.save() {
                        eprintln!("skydive: memory: {err:#}");
                    }
                }
            }
            Err(why) => {
                let suffix = format!("unreadable-{}", std::process::id());
                eprintln!(
                    "skydive: memory: {} is unreadable ({why}); starting empty, the old files end in .{suffix}",
                    path.display(),
                );
                for old in [store.path(), store.journal_path()] {
                    let mut aside = old.clone().into_os_string();
                    aside.push(format!(".{suffix}"));
                    let _ = std::fs::rename(&old, aside);
                }
                store.number = 0;
                store.current = None;
                store.state = State::default();
            }
        }
        store
    }

    fn path(&self) -> PathBuf {
        self.dir.join("memory.json")
    }

    fn journal_path(&self) -> PathBuf {
        self.dir.join("journal.jsonl")
    }

    /// Carry out the journal's edits that follow the state file. Whether
    /// there was a journal.
    fn replay(&mut self) -> bool {
        let Ok(text) = std::fs::read(self.journal_path()) else {
            return false;
        };
        self.journal = text.len() as u64;
        for line in text.split(|byte| *byte == b'\n') {
            let Ok(entry) = serde_json::from_slice::<Value>(line) else {
                // Cut short by a crash: it was never answered.
                break;
            };
            let Ok(mutation) = Mutation::decode(&entry["update"]) else {
                break;
            };
            let revision = entry["revision"].as_i64().unwrap_or(0);
            if revision <= self.state.revision {
                // Already in the state file.
                continue;
            }
            if revision != self.state.revision + 1
                || mutation.base_revision != self.state.revision
                || self.state.check(&mutation).is_err()
            {
                eprintln!("skydive: memory: the journal does not follow the state at {revision}");
                break;
            }
            self.state.edit(&mutation);
        }
        true
    }

    /// Append one committed edit to the journal, on the disk.
    fn journal_append(&mut self, mutation: &Mutation, revision: i64) -> std::io::Result<()> {
        let mut line =
            serde_json::to_vec(&json!({ "revision": revision, "update": mutation.encode() }))?;
        line.push(b'\n');
        if self.torn {
            self.save().map_err(std::io::Error::other)?;
        }
        private_dir(&self.dir)?;
        let mut file = private_file().append(true).open(self.journal_path())?;
        if self.journal == 0 {
            // The journal's own name reaches the disk before any line.
            std::fs::File::open(&self.dir)?.sync_all()?;
        }
        if let Err(err) = file.write_all(&line).and_then(|()| file.sync_data()) {
            // Whatever part of the line got there must not stay: the state
            // as it was, written whole, takes the journal's place.
            self.torn = true;
            if self.save().is_ok() {
                self.torn = false;
            }
            return Err(err);
        }
        self.journal += line.len() as u64;
        Ok(())
    }

    fn read(&mut self, value: &Value) -> Result<(), Invalid> {
        if value["format"].as_i64() != Some(FORMAT) {
            return Err(Invalid(format!("format {}", value["format"])));
        }
        let history = &value["history"];
        self.number = history["number"].as_i64().unwrap_or(0);
        let current = &history["current"];
        self.current = current["id"].as_str().map(|id| Current {
            id: id.to_string(),
            number: current["number"].as_i64().unwrap_or(self.number),
            window: current["window"].as_i64(),
        });
        self.state = State::decode(&value["state"])?;
        Ok(())
    }

    fn encode(&self) -> Value {
        let current = self.current.as_ref().map(|current| {
            let mut value = json!({ "id": current.id, "number": current.number });
            if let Some(window) = current.window {
                value["window"] = json!(window);
            }
            value
        });
        json!({
            "format": FORMAT,
            "history": { "number": self.number, "current": current },
            "state": self.state.encode(),
        })
    }

    /// Write the whole state; the journal is then folded in.
    pub fn save(&mut self) -> Result<()> {
        let text = serde_json::to_vec(&self.encode())?;
        write_atomically(&self.path(), &text)
            .with_context(|| format!("writing {}", self.path().display()))?;
        match std::fs::remove_file(self.journal_path()) {
            Ok(()) => (self.journal, self.torn) = (0, false),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                (self.journal, self.torn) = (0, false)
            }
            // The state is on the disk; the journal's lines are in it and
            // a replay skips them. Until the journal goes, an append writes
            // the state whole first, so that nothing follows a line that
            // may be broken.
            Err(err) => {
                eprintln!("skydive: memory: removing the journal: {err}");
                self.torn = true;
            }
        }
        Ok(())
    }

    /// Answer one edit of the server's, as macOS does: an edit on the
    /// current revision is kept (and on the disk) before it is answered; a
    /// retry of the last one is answered again; anything else conflicts.
    pub fn apply(&mut self, mutation: &Mutation) -> Applied {
        let revision = self.state.revision;
        let rejected = |reason| Applied::Rejected { revision, reason };
        if self.state.last_update_id.as_deref() == Some(mutation.update_id.as_str()) {
            return if self.state.last_digest.as_deref() == Some(mutation.digest().as_str()) {
                Applied::Committed(revision)
            } else {
                // "Conflicting retry of a committed task mutation."
                rejected("storage_failure")
            };
        }
        if mutation.base_revision != revision {
            return rejected("revision_conflict");
        }
        if let Err(why) = self.state.check(mutation) {
            eprintln!("skydive: memory: {why} in update {}", mutation.update_id);
            return rejected("storage_failure");
        }
        if let Err(err) = self.journal_append(mutation, revision + 1) {
            eprintln!("skydive: memory: {}: {err}", self.journal_path().display());
            return rejected("storage_failure");
        }
        self.state.edit(mutation);
        if self.journal > JOURNAL_LIMIT
            && let Err(err) = self.save()
        {
            eprintln!("skydive: memory: {err:#}");
        }
        if !mutation.delete_item_ids.is_empty() {
            self.forget_unused_attachments();
        }
        Applied::Committed(self.state.revision)
    }

    /// The history session of a fresh session: the next number, a new id.
    /// Kept before it is offered, so that a number is never used twice.
    pub fn begin(&mut self) -> Result<Current> {
        let current = Current {
            id: uuid::Uuid::new_v4().hyphenated().to_string().to_uppercase(),
            number: self.number + 1,
            window: None,
        };
        let (number, previous) = (self.number, self.current.take());
        self.number = current.number;
        self.current = Some(current.clone());
        if let Err(err) = self.save() {
            self.number = number;
            self.current = previous;
            return Err(err);
        }
        Ok(current)
    }

    /// The server named the window the session writes in.
    pub fn window(&mut self, window: i64) {
        if let Some(current) = &mut self.current
            && current.window != Some(window)
        {
            current.window = Some(window);
            if let Err(err) = self.save() {
                eprintln!("skydive: memory: {err:#}");
            }
        }
    }

    /// The last item of the current session's window, for a resume.
    pub fn last_item_sequence(&self) -> Option<i64> {
        let current = self.current.as_ref()?;
        let window = current.window.unwrap_or(0) as u64;
        self.state
            .items
            .values()
            .filter_map(Item::sequence)
            .filter(|(number, in_window, _)| {
                *number == current.number as u64 && *in_window == window
            })
            .map(|(_, _, item)| item as i64)
            .max()
    }

    /// The `history` of an offer.
    pub fn history(&self, current: &Current, resume: bool, remaining: usize) -> HistorySession {
        HistorySession {
            id: current.id.clone(),
            number: current.number,
            resume,
            retention_days: RETENTION_DAYS,
            remaining_items: remaining as i64,
            last_item_sequence: if resume {
                self.last_item_sequence()
            } else {
                None
            },
        }
    }

    /// `state_snapshot`, after the retention has run.
    pub fn offer(&mut self, now: f64) -> Offered {
        if self.state.prune(now) {
            if let Err(err) = self.save() {
                eprintln!("skydive: memory: {err:#}");
            }
            self.forget_unused_attachments();
        }
        self.state.offer()
    }

    /// The tasks still under way are paused (see [`Pause`]), on the disk.
    pub fn pause_unfinished(&mut self, why: Pause, now: f64) -> Result<()> {
        if !self.state.pause_unfinished(why.reason(), now) {
            return Ok(());
        }
        self.save()
    }

    /// "Reset Skydive's memory".
    pub fn reset(&mut self) -> Result<()> {
        let before = self.state.clone();
        self.state.reset();
        if let Err(err) = self.save() {
            self.state = before;
            return Err(err);
        }
        self.forget_unused_attachments();
        Ok(())
    }

    fn attachments_dir(&self) -> PathBuf {
        self.dir.join("attachments")
    }

    /// Whether an item kept here cites this attachment, and as what.
    pub fn cited(&self, id: &str) -> Option<&super::record::Attachment> {
        self.state
            .items
            .values()
            .flat_map(|item| &item.attachments)
            .find(|attachment| attachment.id == id)
    }

    pub fn keep_attachment(&self, id: &str, bytes: &[u8]) -> Result<()> {
        let path = self.attachments_dir().join(attachment_file(id));
        write_atomically(&path, bytes).with_context(|| format!("writing {}", path.display()))
    }

    pub fn attachment(&self, id: &str) -> Option<Vec<u8>> {
        std::fs::read(self.attachments_dir().join(attachment_file(id))).ok()
    }

    /// Attachments no kept item cites go.
    fn forget_unused_attachments(&self) {
        let Ok(entries) = std::fs::read_dir(self.attachments_dir()) else {
            return;
        };
        let cited: std::collections::BTreeSet<String> = self
            .state
            .items
            .values()
            .flat_map(|item| &item.attachments)
            .map(|attachment| attachment_file(&attachment.id))
            .collect();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') && !cited.contains(&name) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Reset the memory of every account kept under `root`.
pub fn reset_all(root: &Path) -> Result<()> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        if entry.path().join("memory.json").exists() {
            let name = entry.file_name().to_string_lossy().into_owned();
            Store::open(root, &name).reset()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::record::tests::task;
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "skydive-memory-{name}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mutation(update: &str, base: i64, value: Value) -> Mutation {
        let mut body = json!({"update_id": update, "base_revision": base, "next_task_id": 1,
            "upsert_tasks": [], "delete_task_ids": [], "upsert_files": [], "delete_file_ids": []});
        for (key, value) in value.as_object().unwrap() {
            body[key] = value.clone();
        }
        Mutation::decode(&body).unwrap()
    }

    fn item(id: &str, kind: &str, created: f64, expires: f64) -> Value {
        json!({"id": id, "kind": kind, "task_ids": [], "created": created,
               "expires_at": expires, "revision": 1, "text": "hello"})
    }

    #[test]
    fn edits_commit_in_order_and_survive_a_reopen() {
        let root = scratch("apply");
        let mut store = Store::open(&root, "acct-1");
        let first = mutation(
            "u1",
            0,
            json!({"next_task_id": 2, "upsert_tasks": [task(1, "active")],
                   "upsert_items": [item("session1/window0/item000001", "user_text", 10.0, 1e12)]}),
        );
        assert_eq!(store.apply(&first), Applied::Committed(1));
        let reopened = Store::open(&root, "acct-1");
        assert_eq!(reopened.state, store.state);
        assert_eq!(reopened.state.last_update_id.as_deref(), Some("u1"));

        // A retry of the committed edit is answered again, unchanged.
        assert_eq!(store.apply(&first), Applied::Committed(1));
        // The same id with other contents is not a retry.
        let mut altered = first.clone();
        altered.next_task_id = 5;
        assert_eq!(
            store.apply(&altered),
            Applied::Rejected {
                revision: 1,
                reason: "storage_failure"
            }
        );
        // A stale base conflicts and changes nothing.
        let stale = mutation("u2", 0, json!({"next_task_id": 2}));
        assert_eq!(
            store.apply(&stale),
            Applied::Rejected {
                revision: 1,
                reason: "revision_conflict"
            }
        );
        // Ids beyond the allocation, or a shrinking allocation, are refused.
        let overreach = mutation(
            "u3",
            1,
            json!({"next_task_id": 2, "upsert_tasks": [task(2, "queued")]}),
        );
        assert_eq!(
            store.apply(&overreach),
            Applied::Rejected {
                revision: 1,
                reason: "storage_failure"
            }
        );
        let second = mutation(
            "u4",
            1,
            json!({"next_task_id": 3, "upsert_tasks": [task(2, "queued")],
                   "upsert_files": [{"id": "f", "ciphertext": "c", "revision": 1,
                                     "owner_task_id": 1, "referenced_task_ids": []}],
                   "delete_item_ids": ["session1/window0/item000001"]}),
        );
        assert_eq!(store.apply(&second), Applied::Committed(2));
        assert!(store.state.items.is_empty());
        // Deleting a task takes the files it owns.
        let third = mutation("u5", 2, json!({"next_task_id": 3, "delete_task_ids": [1]}));
        assert_eq!(store.apply(&third), Applied::Committed(3));
        assert!(store.state.files.is_empty());
        assert_eq!(store.state.tasks.keys().copied().collect::<Vec<_>>(), [2]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn edits_go_to_the_journal_and_a_torn_line_is_dropped() {
        let root = scratch("journal");
        let mut store = Store::open(&root, "a");
        store.begin().unwrap();
        for (n, update) in ["u1", "u2"].iter().enumerate() {
            let edit = mutation(
                update,
                n as i64,
                json!({"next_task_id": 2, "upsert_tasks": [task(1, "active")]}),
            );
            assert_eq!(store.apply(&edit), Applied::Committed(n as i64 + 1));
        }
        let journal = root.join("a/journal.jsonl");
        let base: Value =
            serde_json::from_slice(&std::fs::read(root.join("a/memory.json")).unwrap()).unwrap();
        assert_eq!(
            base["state"]["revision"], 0,
            "edits are not rewritten whole"
        );
        assert_eq!(
            std::fs::read_to_string(&journal).unwrap().lines().count(),
            2
        );
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&root.join("a")), 0o700);
            assert_eq!(mode(&root.join("a/memory.json")), 0o600);
            assert_eq!(mode(&journal), 0o600);
        }
        // A crash in the middle of a third line.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&journal)
            .unwrap();
        file.write_all(br#"{"revision":3,"update":{"upd"#).unwrap();
        drop(file);
        let reopened = Store::open(&root, "a");
        assert_eq!(reopened.state, store.state);
        assert_eq!(reopened.state.last_update_id.as_deref(), Some("u2"));
        assert!(!journal.exists(), "folded into the state file when opened");
        // A retry of the last edit after a restart is still recognised.
        let mut reopened = reopened;
        let retry = mutation(
            "u2",
            1,
            json!({"next_task_id": 2, "upsert_tasks": [task(1, "active")]}),
        );
        assert_eq!(reopened.apply(&retry), Applied::Committed(2));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_replay_skips_what_the_state_holds_and_stops_at_a_gap() {
        let root = scratch("replay");
        let mut store = Store::open(&root, "a");
        for (n, update) in ["u1", "u2"].iter().enumerate() {
            let edit = mutation(update, n as i64, json!({}));
            assert_eq!(store.apply(&edit), Applied::Committed(n as i64 + 1));
        }
        // The state was written whole but the journal could not be removed:
        // its lines are in the state file already.
        let journal = root.join("a/journal.jsonl");
        let lines = std::fs::read(&journal).unwrap();
        store.save().unwrap();
        let mut journal_text = lines.clone();
        // An edit committed after the fold follows them; then one whose
        // base is not the state's revision, which must not apply.
        let line = |revision: i64, edit: Mutation| {
            let mut line =
                serde_json::to_vec(&json!({"revision": revision, "update": edit.encode()}))
                    .unwrap();
            line.push(b'\n');
            line
        };
        journal_text.extend(line(3, mutation("u3", 2, json!({"next_task_id": 4}))));
        journal_text.extend(line(6, mutation("u9", 5, json!({"next_task_id": 9}))));
        std::fs::write(&journal, journal_text).unwrap();
        let reopened = Store::open(&root, "a");
        assert_eq!(reopened.state.revision, 3);
        assert_eq!(reopened.state.last_update_id.as_deref(), Some("u3"));
        assert_eq!(reopened.state.next_task_id, 4);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failed_write_keeps_the_old_state() {
        let root = scratch("readonly");
        // The store's directory is a file: nothing can be written there.
        std::fs::write(root.join("acct"), b"").unwrap();
        let mut store = Store::open(&root, "acct");
        let edit = mutation(
            "u1",
            0,
            json!({"next_task_id": 2, "upsert_tasks": [task(1, "active")]}),
        );
        assert_eq!(
            store.apply(&edit),
            Applied::Rejected {
                revision: 0,
                reason: "storage_failure"
            }
        );
        assert_eq!(store.state, State::default());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unreadable_file_is_put_aside() {
        let root = scratch("corrupt");
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::write(root.join("a/memory.json"), b"{not json").unwrap();
        let store = Store::open(&root, "a");
        assert_eq!(store.state, State::default());
        assert!(!root.join("a/memory.json").exists());
        assert_eq!(std::fs::read_dir(root.join("a")).unwrap().count(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn history_sessions_count_up_and_resume_from_the_last_item() {
        let root = scratch("history");
        let mut store = Store::open(&root, "a");
        let first = store.begin().unwrap();
        let second = store.begin().unwrap();
        assert_eq!((first.number, second.number), (1, 2));
        assert_ne!(first.id, second.id);
        assert_eq!(second.id, second.id.to_uppercase());
        store.window(0);
        let edit = mutation(
            "u1",
            0,
            json!({"upsert_items": [
                item("session2/window0/item000004", "assistant_text", 1.0, 1e12),
                item("session2/window0/item000009", "user_text", 2.0, 1e12),
                item("session1/window0/item000050", "user_text", 0.5, 1e12)]}),
        );
        assert_eq!(store.apply(&edit), Applied::Committed(1));
        let reopened = Store::open(&root, "a");
        assert_eq!(reopened.number, 2);
        assert_eq!(reopened.current.as_ref().unwrap().window, Some(0));
        let resumed = reopened.history(reopened.current.as_ref().unwrap(), true, 0);
        assert_eq!(resumed.last_item_sequence, Some(9));
        assert!(resumed.resume && resumed.retention_days == 30);
        let fresh = reopened.history(reopened.current.as_ref().unwrap(), false, 3);
        assert_eq!((fresh.last_item_sequence, fresh.remaining_items), (None, 3));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retention_drops_what_macos_drops() {
        let now = 1_800_000_000.0;
        let old = now - 31.0 * DAY;
        let recent = now - DAY;
        let mut state = State::default();
        let mut done = Task::decode(&task(1, "done")).unwrap();
        done.created = old;
        let mut used = done.clone();
        used.id = 2;
        used.last_accessed = Some(recent);
        let mut cited = done.clone();
        cited.id = 3;
        let mut active = done.clone();
        active.id = 4;
        active.state = TaskState::Active;
        for task in [done, used, cited, active] {
            state.tasks.insert(task.id, task);
        }
        let shared = File::decode(&json!({"id": "notes", "ciphertext": "c", "revision": 1,
            "referenced_task_ids": [3]}))
        .unwrap();
        let owned = File::decode(&json!({"id": "of1", "ciphertext": "c", "revision": 1,
            "owner_task_id": 1, "referenced_task_ids": []}))
        .unwrap();
        state.files.insert(shared.id.clone(), shared);
        state.files.insert(owned.id.clone(), owned);
        for value in [
            item("expired", "observation", recent, now - 1.0),
            item("old-text", "user_text", old, now + DAY),
            item("old-command", "command", old, now + DAY),
            item("fresh-text", "assistant_text", recent, now + DAY),
        ] {
            let item = Item::decode(&value).unwrap();
            state.items.insert(item.id.clone(), item);
        }
        assert!(state.prune(now));
        assert_eq!(state.tasks.keys().copied().collect::<Vec<_>>(), [2, 3, 4]);
        assert_eq!(state.files.keys().cloned().collect::<Vec<_>>(), ["notes"]);
        assert_eq!(
            state.items.keys().cloned().collect::<Vec<_>>(),
            ["fresh-text", "old-command"]
        );
        assert!(!state.prune(now));
    }

    #[test]
    fn reset_keeps_unfinished_tasks_and_what_they_cite() {
        let mut state = State::default();
        for (id, kind) in [(1, "done"), (2, "active")] {
            let task = Task::decode(&task(id, kind)).unwrap();
            state.tasks.insert(task.id, task);
        }
        state.tasks.get_mut(&2).unwrap().origin_item_id = Some("origin".into());
        for value in [
            json!({"id": "shared", "ciphertext": "c", "revision": 1, "referenced_task_ids": []}),
            json!({"id": "mine", "ciphertext": "c", "revision": 1, "owner_task_id": 2,
                   "referenced_task_ids": [], "referenced_item_ids": ["cited"]}),
            json!({"id": "theirs", "ciphertext": "c", "revision": 1, "owner_task_id": 1,
                   "referenced_task_ids": []}),
        ] {
            let file = File::decode(&value).unwrap();
            state.files.insert(file.id.clone(), file);
        }
        for id in ["origin", "cited", "chatter"] {
            let item = Item::decode(&item(id, "user_text", 1.0, 2.0)).unwrap();
            state.items.insert(item.id.clone(), item);
        }
        state.revision = 7;
        state.reset();
        assert_eq!(state.tasks.keys().copied().collect::<Vec<_>>(), [2]);
        assert_eq!(state.files.keys().cloned().collect::<Vec<_>>(), ["mine"]);
        assert_eq!(
            state.items.keys().cloned().collect::<Vec<_>>(),
            ["cited", "origin"]
        );
        assert_eq!(state.revision, 7);
    }

    #[test]
    fn the_snapshot_carries_the_ten_latest_visible_tasks_as_macos_does() {
        let empty = State::default().offer();
        assert_eq!(
            empty.snapshot,
            json!({"version": 1, "revision": 0, "next_task_id": 1, "tasks": [], "files": [],
                   "deferred_tasks": {"ids": [], "visible_count": 0, "wire_bytes": 0,
                                      "submission_ids": []},
                   "deferred_files": []})
        );

        // Fourteen tasks; 13 and 2 hidden, 3 with a submission.
        let mut state = State::default();
        for id in 1..=14 {
            let mut value = task(id, "done");
            value["hidden"] = json!(id == 13 || id == 2);
            if id == 3 {
                value["submission_id"] = json!("S3");
            }
            state.tasks.insert(id, Task::decode(&value).unwrap());
        }
        let file = |id: &str, owner: Option<i64>| {
            File::decode(&json!({"id": id, "ciphertext": "c", "revision": 1,
                                 "owner_task_id": owner, "referenced_task_ids": []}))
            .unwrap()
        };
        for (id, owner) in [
            ("f1", Some(14)),
            ("f2", Some(3)),
            ("f3", Some(3)),
            ("f4", Some(1)),
            ("f5", None),
        ] {
            state.files.insert(id.into(), file(id, owner));
        }
        for (id, created) in [("b", 2.0), ("a", 2.0), ("c", 1.0), ("d", 3.0)] {
            let item = Item::decode(&item(id, "user_text", created, 1e12)).unwrap();
            state.items.insert(id.into(), item);
        }
        let offered = state.offer();
        let snapshot = &offered.snapshot;
        let ids = |list: &Value, key: &str| -> Vec<Value> {
            list.as_array()
                .unwrap()
                .iter()
                .map(|entry| entry[key].clone())
                .collect()
        };
        // Visible, newest first, ten of them; listed by id.
        assert_eq!(
            json!(ids(&snapshot["tasks"], "id")),
            json!([4, 5, 6, 7, 8, 9, 10, 11, 12, 14])
        );
        assert_eq!(json!(ids(&snapshot["files"], "id")), json!(["f1", "f5"]));
        let deferred = &snapshot["deferred_tasks"];
        assert_eq!(deferred["ids"], json!([13, 3, 2, 1]));
        assert_eq!(deferred["visible_count"], 2);
        assert_eq!(deferred["submission_ids"], json!(["S3"]));
        // Sizes are of the compact JSON each record goes as.
        assert_eq!(
            deferred["wire_bytes"],
            offered.tasks.iter().map(String::len).sum::<usize>()
        );
        assert_eq!(offered.tasks.len(), 4);
        let f2 = file("f2", Some(3)).encode().to_string().len();
        let f4 = file("f4", Some(1)).encode().to_string().len();
        assert_eq!(
            snapshot["deferred_files"],
            json!([{"task_id": 3, "count": 2, "wire_bytes": 2 * f2},
                   {"task_id": 1, "count": 1, "wire_bytes": f4}])
        );
        // No items in the snapshot: every one is paged, newest first.
        assert!(snapshot.get("items").is_none());
        let order: Vec<String> = offered
            .items
            .iter()
            .map(|item| {
                serde_json::from_str::<Value>(item).unwrap()["id"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(order, ["d", "a", "b", "c"]);
    }

    #[test]
    fn attachments_outlive_nothing_that_cites_them() {
        let root = scratch("attachments");
        let mut store = Store::open(&root, "a");
        let mut cited = item("i1", "observation", 1.0, 1e12);
        cited["attachments"] = json!([{"id": "pic/1", "media_type": "jpeg", "byte_count": 3}]);
        assert_eq!(
            store.apply(&mutation("u1", 0, json!({"upsert_items": [cited]}))),
            Applied::Committed(1)
        );
        assert_eq!(store.cited("pic/1").unwrap().byte_count, 3);
        store.keep_attachment("pic/1", b"abc").unwrap();
        assert_eq!(store.attachment("pic/1").as_deref(), Some(&b"abc"[..]));
        assert_eq!(
            store.apply(&mutation("u2", 1, json!({"delete_item_ids": ["i1"]}))),
            Applied::Committed(2)
        );
        assert_eq!(store.attachment("pic/1"), None);
        reset_all(&root).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
}
