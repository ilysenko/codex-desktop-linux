//! The records of Skydive's memory, as macOS's `SkydiveTransceiver`
//! decodes and encodes them: tasks, files, history items, the task-state
//! mutation and the history session.
//!
//! Keys and types are macOS's (`TaskStateTask`, `TaskStateFile`,
//! `HistoryItem`, `HistoryAttachment`, `TaskStateMutation`,
//! `HistorySession`, with their snake-case coding keys). Decoding is as
//! strict as Swift's `Decodable`: a missing required key or a mistyped
//! value is an error; an optional key may be missing or null; a
//! `HistoryList` (items, attachments, item ids) may be missing and is then
//! empty. Keys macOS does not know are dropped, as re-encoding a Swift
//! value drops them. Encoding leaves out what is nil and empty lists of a
//! `HistoryList`, as macOS's encoder does.

use serde_json::{Map, Value, json};

/// Why a record could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid(pub String);

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Invalid {}

fn invalid(what: &str, key: &str) -> Invalid {
    Invalid(format!("{what}: `{key}` is missing or has the wrong type"))
}

/// One JSON object, read key by key.
struct Fields<'a> {
    what: &'static str,
    object: &'a Map<String, Value>,
}

impl<'a> Fields<'a> {
    fn of(value: &'a Value, what: &'static str) -> Result<Self, Invalid> {
        value
            .as_object()
            .map(|object| Self { what, object })
            .ok_or_else(|| Invalid(format!("{what} is not an object")))
    }

    fn get(&self, key: &str) -> Option<&'a Value> {
        self.object.get(key).filter(|value| !value.is_null())
    }

    fn string(&self, key: &str) -> Result<String, Invalid> {
        self.optional_string(key)?
            .ok_or_else(|| invalid(self.what, key))
    }

    fn optional_string(&self, key: &str) -> Result<Option<String>, Invalid> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(invalid(self.what, key)),
        }
    }

    fn int(&self, key: &str) -> Result<i64, Invalid> {
        self.optional_int(key)?
            .ok_or_else(|| invalid(self.what, key))
    }

    /// Swift's `Int`: a JSON number without a fraction.
    fn optional_int(&self, key: &str) -> Result<Option<i64>, Invalid> {
        match self.get(key) {
            None => Ok(None),
            Some(value) => value
                .as_i64()
                .map(Some)
                .ok_or_else(|| invalid(self.what, key)),
        }
    }

    fn double(&self, key: &str) -> Result<f64, Invalid> {
        self.optional_double(key)?
            .ok_or_else(|| invalid(self.what, key))
    }

    fn optional_double(&self, key: &str) -> Result<Option<f64>, Invalid> {
        match self.get(key) {
            None => Ok(None),
            Some(value) => value
                .as_f64()
                .map(Some)
                .ok_or_else(|| invalid(self.what, key)),
        }
    }

    fn bool(&self, key: &str) -> Result<bool, Invalid> {
        self.get(key)
            .and_then(Value::as_bool)
            .ok_or_else(|| invalid(self.what, key))
    }

    /// A required array.
    fn list<T>(
        &self,
        key: &str,
        item: impl Fn(&Value) -> Result<T, Invalid>,
    ) -> Result<Vec<T>, Invalid> {
        match self.get(key) {
            Some(Value::Array(values)) => values.iter().map(item).collect(),
            _ => Err(invalid(self.what, key)),
        }
    }

    /// A `HistoryList`: missing is empty.
    fn history_list<T>(
        &self,
        key: &str,
        item: impl Fn(&Value) -> Result<T, Invalid>,
    ) -> Result<Vec<T>, Invalid> {
        match self.get(key) {
            None => Ok(Vec::new()),
            Some(_) => self.list(key, item),
        }
    }
}

fn int_of(value: &Value) -> Result<i64, Invalid> {
    value
        .as_i64()
        .ok_or_else(|| Invalid("an id is not an integer".into()))
}

fn string_of(value: &Value) -> Result<String, Invalid> {
    value
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| Invalid("an id is not a string".into()))
}

/// Put `value` under `key` unless it is nil.
fn put<T: Into<Value>>(object: &mut Value, key: &str, value: Option<T>) {
    if let Some(value) = value {
        object[key] = value.into();
    }
}

// ------------------------------------------------------------------ tasks

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Typed,
    SpokenSummary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    Active,
    Queued,
    Done,
}

/// Why this client ended a task the server had not: macOS's reasons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// Its session stopped.
    Paused,
    /// Skydive quit.
    AppQuit,
    /// Its session never ended: Skydive crashed or was killed.
    UnexpectedExit,
}

impl Ending {
    fn reason(self) -> &'static str {
        match self {
            Ending::Paused => "paused",
            Ending::AppQuit => "appQuit",
            Ending::UnexpectedExit => "unexpectedExit",
        }
    }
}

/// `TaskStateTask`. Times are the server's seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: i64,
    pub title: String,
    pub request: String,
    pub source: Source,
    pub state: TaskState,
    pub hidden: bool,
    pub created: f64,
    pub changed: Option<f64>,
    pub activated: Option<f64>,
    pub deactivated: Option<f64>,
    pub reason: Option<String>,
    pub submission_id: Option<String>,
    pub last_accessed: Option<f64>,
    pub origin_item_id: Option<String>,
}

impl Task {
    /// Whether the server still has work to do on it: it works on active
    /// tasks and takes up queued ones by itself.
    pub fn open(&self) -> bool {
        self.state != TaskState::Done
    }

    /// End an open task, field for field as macOS does.
    pub fn end(&mut self, why: Ending, now: f64) {
        if self.state == TaskState::Active {
            self.deactivated = Some(now);
        }
        self.state = TaskState::Done;
        self.hidden = false;
        self.changed = Some(now);
        self.reason = Some(why.reason().to_string());
    }

    pub fn decode(value: &Value) -> Result<Self, Invalid> {
        let fields = Fields::of(value, "task")?;
        Ok(Self {
            id: fields.int("id")?,
            title: fields.string("title")?,
            request: fields.string("request")?,
            source: match fields.string("source")?.as_str() {
                "typed" => Source::Typed,
                "spoken_summary" => Source::SpokenSummary,
                _ => return Err(invalid("task", "source")),
            },
            state: match fields.string("state")?.as_str() {
                "active" => TaskState::Active,
                "queued" => TaskState::Queued,
                "done" => TaskState::Done,
                _ => return Err(invalid("task", "state")),
            },
            hidden: fields.bool("hidden")?,
            created: fields.double("created")?,
            changed: fields.optional_double("changed")?,
            activated: fields.optional_double("activated")?,
            deactivated: fields.optional_double("deactivated")?,
            reason: fields.optional_string("reason")?,
            submission_id: fields.optional_string("submission_id")?,
            last_accessed: fields.optional_double("last_accessed")?,
            origin_item_id: fields.optional_string("origin_item_id")?,
        })
    }

    pub fn encode(&self) -> Value {
        let mut task = json!({
            "id": self.id,
            "title": self.title,
            "request": self.request,
            "source": match self.source {
                Source::Typed => "typed",
                Source::SpokenSummary => "spoken_summary",
            },
            "state": match self.state {
                TaskState::Active => "active",
                TaskState::Queued => "queued",
                TaskState::Done => "done",
            },
            "hidden": self.hidden,
            "created": self.created,
        });
        put(&mut task, "changed", self.changed);
        put(&mut task, "activated", self.activated);
        put(&mut task, "deactivated", self.deactivated);
        put(&mut task, "reason", self.reason.clone());
        put(&mut task, "submission_id", self.submission_id.clone());
        put(&mut task, "last_accessed", self.last_accessed);
        put(&mut task, "origin_item_id", self.origin_item_id.clone());
        task
    }
}

// ------------------------------------------------------------------ files

/// `TaskStateFile`: a note the server wrote, sealed with its own key. The
/// client keeps `ciphertext` as it came.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub id: String,
    pub ciphertext: String,
    pub revision: i64,
    /// None: shared between tasks (a shared note).
    pub owner_task_id: Option<i64>,
    pub referenced_task_ids: Vec<i64>,
    pub referenced_item_ids: Vec<String>,
}

impl File {
    pub fn decode(value: &Value) -> Result<Self, Invalid> {
        let fields = Fields::of(value, "file")?;
        Ok(Self {
            id: fields.string("id")?,
            ciphertext: fields.string("ciphertext")?,
            revision: fields.int("revision")?,
            owner_task_id: fields.optional_int("owner_task_id")?,
            referenced_task_ids: fields.list("referenced_task_ids", int_of)?,
            referenced_item_ids: fields.history_list("referenced_item_ids", string_of)?,
        })
    }

    pub fn encode(&self) -> Value {
        let mut file = json!({
            "id": self.id,
            "ciphertext": self.ciphertext,
            "revision": self.revision,
            "referenced_task_ids": self.referenced_task_ids,
        });
        put(&mut file, "owner_task_id", self.owner_task_id);
        if !self.referenced_item_ids.is_empty() {
            file["referenced_item_ids"] = json!(self.referenced_item_ids);
        }
        file
    }
}

// ------------------------------------------------------------------ items

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    UserText,
    AssistantText,
    Reasoning,
    Command,
    CommandResult,
    Observation,
    ImageHeader,
    SystemPrompt,
}

impl Kind {
    const NAMES: [(Kind, &'static str); 8] = [
        (Kind::UserText, "user_text"),
        (Kind::AssistantText, "assistant_text"),
        (Kind::Reasoning, "reasoning"),
        (Kind::Command, "command"),
        (Kind::CommandResult, "command_result"),
        (Kind::Observation, "observation"),
        (Kind::ImageHeader, "image_header"),
        (Kind::SystemPrompt, "system_prompt"),
    ];

    fn named(name: &str) -> Option<Kind> {
        Self::NAMES
            .iter()
            .find(|(_, known)| *known == name)
            .map(|(kind, _)| *kind)
    }

    pub fn name(self) -> &'static str {
        Self::NAMES
            .iter()
            .find(|(kind, _)| *kind == self)
            .map_or("", |(_, name)| name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaType {
    Jpeg,
    Wav,
}

impl MediaType {
    pub fn name(self) -> &'static str {
        match self {
            MediaType::Jpeg => "jpeg",
            MediaType::Wav => "wav",
        }
    }
}

/// `HistoryAttachment`: a picture or a sound an item cites. Its bytes go
/// by `memory.attachment.*`.
#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub id: String,
    pub media_type: MediaType,
    pub byte_count: i64,
}

/// macOS's limit for one attachment (`history_blobs.byte_count`).
pub const LONGEST_ATTACHMENT: i64 = 8 << 20;

impl Attachment {
    fn decode(value: &Value) -> Result<Self, Invalid> {
        let fields = Fields::of(value, "attachment")?;
        let byte_count = fields.int("byte_count")?;
        if !(1..=LONGEST_ATTACHMENT).contains(&byte_count) {
            return Err(invalid("attachment", "byte_count"));
        }
        Ok(Self {
            id: fields.string("id")?,
            media_type: match fields.string("media_type")?.as_str() {
                "jpeg" => MediaType::Jpeg,
                "wav" => MediaType::Wav,
                _ => return Err(invalid("attachment", "media_type")),
            },
            byte_count,
        })
    }

    fn encode(&self) -> Value {
        json!({ "id": self.id, "media_type": self.media_type.name(), "byte_count": self.byte_count })
    }
}

/// `HistoryItem`: one entry of the conversation, as the server keeps it
/// for the next session. Its text is plain or sealed.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub task_ids: Vec<i64>,
    pub created: f64,
    pub expires_at: f64,
    pub revision: i64,
    pub text: Option<String>,
    pub ciphertext: Option<String>,
    pub attachments: Vec<Attachment>,
}

impl Item {
    pub fn decode(value: &Value) -> Result<Self, Invalid> {
        let fields = Fields::of(value, "history item")?;
        Ok(Self {
            id: fields.string("id")?,
            kind: Kind::named(&fields.string("kind")?)
                .ok_or_else(|| invalid("history item", "kind"))?,
            task_ids: fields.list("task_ids", int_of)?,
            created: fields.double("created")?,
            expires_at: fields.double("expires_at")?,
            revision: fields.int("revision")?,
            text: fields.optional_string("text")?,
            ciphertext: fields.optional_string("ciphertext")?,
            attachments: fields.history_list("attachments", Attachment::decode)?,
        })
    }

    pub fn encode(&self) -> Value {
        let mut item = json!({
            "id": self.id,
            "kind": self.kind.name(),
            "task_ids": self.task_ids,
            "created": self.created,
            "expires_at": self.expires_at,
            "revision": self.revision,
        });
        put(&mut item, "text", self.text.clone());
        put(&mut item, "ciphertext", self.ciphertext.clone());
        if !self.attachments.is_empty() {
            item["attachments"] = self.attachments.iter().map(Attachment::encode).collect();
        }
        item
    }

    /// The item's place in its window: `session<N>/window<W>/item<NNNNNN>`
    /// gives (N, W, NNNNNN), macOS's item identity.
    pub fn sequence(&self) -> Option<(u64, u64, u64)> {
        let rest = self.id.strip_prefix("session")?;
        let (session, rest) = rest.split_once("/window")?;
        let (window, item) = rest.split_once("/item")?;
        let number = |digits: &str| {
            (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
                .then(|| digits.parse().ok())
                .flatten()
        };
        (item.len() == 6).then_some(())?;
        Some((number(session)?, number(window)?, number(item)?))
    }
}

// --------------------------------------------------------------- mutation

/// `TaskStateMutation`: one edit of the task state, by the server.
#[derive(Clone, Debug, PartialEq)]
pub struct Mutation {
    pub update_id: String,
    pub base_revision: i64,
    pub origin_event_id: Option<String>,
    pub next_task_id: i64,
    pub upsert_tasks: Vec<Task>,
    pub delete_task_ids: Vec<i64>,
    pub upsert_files: Vec<File>,
    pub delete_file_ids: Vec<String>,
    pub upsert_items: Vec<Item>,
    pub delete_item_ids: Vec<String>,
}

impl Mutation {
    pub fn decode(value: &Value) -> Result<Self, Invalid> {
        let fields = Fields::of(value, "memory update")?;
        Ok(Self {
            update_id: fields.string("update_id")?,
            base_revision: fields.int("base_revision")?,
            origin_event_id: fields.optional_string("origin_event_id")?,
            next_task_id: fields.int("next_task_id")?,
            upsert_tasks: fields.list("upsert_tasks", Task::decode)?,
            delete_task_ids: fields.list("delete_task_ids", int_of)?,
            upsert_files: fields.list("upsert_files", File::decode)?,
            delete_file_ids: fields.list("delete_file_ids", string_of)?,
            upsert_items: fields.history_list("upsert_items", Item::decode)?,
            delete_item_ids: fields.history_list("delete_item_ids", string_of)?,
        })
    }

    pub fn encode(&self) -> Value {
        let mut mutation = json!({
            "update_id": self.update_id,
            "base_revision": self.base_revision,
            "next_task_id": self.next_task_id,
            "upsert_tasks": self.upsert_tasks.iter().map(Task::encode).collect::<Vec<_>>(),
            "delete_task_ids": self.delete_task_ids,
            "upsert_files": self.upsert_files.iter().map(File::encode).collect::<Vec<_>>(),
            "delete_file_ids": self.delete_file_ids,
        });
        put(
            &mut mutation,
            "origin_event_id",
            self.origin_event_id.clone(),
        );
        if !self.upsert_items.is_empty() {
            mutation["upsert_items"] = self.upsert_items.iter().map(Item::encode).collect();
        }
        if !self.delete_item_ids.is_empty() {
            mutation["delete_item_ids"] = json!(self.delete_item_ids);
        }
        mutation
    }

    /// What tells a retry of this edit from another edit with its id: a
    /// hash of its canonical text (keys sorted).
    pub fn digest(&self) -> String {
        format!("{:016x}", fnv1a(self.encode().to_string().as_bytes()))
    }
}

/// FNV-1a, 64 bits: stable across builds, unlike the standard hasher.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

// ---------------------------------------------------------------- history

/// `HistorySession`: which conversation a session writes to.
#[derive(Clone, Debug, PartialEq)]
pub struct HistorySession {
    pub id: String,
    pub number: i64,
    pub resume: bool,
    pub retention_days: i64,
    pub remaining_items: i64,
    pub last_item_sequence: Option<i64>,
}

impl HistorySession {
    pub fn decode(value: &Value) -> Result<Self, Invalid> {
        let fields = Fields::of(value, "history session")?;
        Ok(Self {
            id: fields.string("id")?,
            number: fields.int("number")?,
            resume: fields.bool("resume")?,
            retention_days: fields.int("retention_days")?,
            remaining_items: fields.int("remaining_items")?,
            last_item_sequence: fields.optional_int("last_item_sequence")?,
        })
    }

    pub fn encode(&self) -> Value {
        let mut session = json!({
            "id": self.id,
            "number": self.number,
            "resume": self.resume,
            "retention_days": self.retention_days,
            "remaining_items": self.remaining_items,
        });
        put(&mut session, "last_item_sequence", self.last_item_sequence);
        session
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn task(id: i64, state: &str) -> Value {
        json!({"id": id, "title": format!("Task {id}"), "request": "Open the calculator",
               "source": "typed", "state": state, "hidden": false, "created": 1_797_000_000.5})
    }

    #[test]
    fn tasks_decode_as_swift_does_and_encode_without_nils() {
        let mut value = task(3, "queued");
        value["reason"] = Value::Null;
        value["last_accessed"] = json!(1_797_000_100);
        value["unknown"] = json!("dropped");
        let decoded = Task::decode(&value).unwrap();
        assert_eq!(decoded.state, TaskState::Queued);
        assert_eq!(decoded.last_accessed, Some(1_797_000_100.0));
        let encoded = decoded.encode();
        assert!(encoded.get("reason").is_none() && encoded.get("unknown").is_none());
        assert_eq!(encoded["last_accessed"], json!(1_797_000_100.0));
        assert_eq!(Task::decode(&encoded).unwrap(), decoded);

        for (key, bad) in [
            ("id", json!(1.5)),
            ("source", json!("spokenSummary")),
            ("state", json!("finished")),
            ("hidden", json!(0)),
            ("created", json!("now")),
        ] {
            let mut value = task(1, "done");
            value[key] = bad;
            assert!(Task::decode(&value).is_err(), "{key}");
        }
        let mut value = task(1, "done");
        value.as_object_mut().unwrap().remove("title");
        assert!(Task::decode(&value).is_err());
    }

    #[test]
    fn files_and_items_keep_their_history_lists_optional() {
        let file = File::decode(&json!({"id": "f1", "ciphertext": "sealed", "revision": 1,
            "referenced_task_ids": [1]}))
        .unwrap();
        assert_eq!(file.owner_task_id, None);
        assert!(file.referenced_item_ids.is_empty());
        assert!(file.encode().get("referenced_item_ids").is_none());
        assert!(
            File::decode(&json!({"id": "f1", "ciphertext": "x", "revision": 1})).is_err(),
            "referenced_task_ids is required"
        );

        let item = Item::decode(
            &json!({"id": "session2/window0/item000007", "kind": "observation",
            "task_ids": [], "created": 1.0, "expires_at": 2.0, "revision": 3,
            "attachments": [{"id": "a", "media_type": "jpeg", "byte_count": 10}]}),
        )
        .unwrap();
        assert_eq!(item.sequence(), Some((2, 0, 7)));
        assert_eq!(Item::decode(&item.encode()).unwrap(), item);
        assert!(
            Item::decode(&json!({"id": "x", "kind": "userText", "task_ids": [],
            "created": 1.0, "expires_at": 2.0, "revision": 3}))
            .is_err()
        );
        let mut odd = item.clone();
        odd.id = "session2/window0/item7".into();
        assert_eq!(odd.sequence(), None);
    }

    #[test]
    fn mutations_decode_strictly_and_digest_canonically() {
        let value = json!({"update_id": "u1", "base_revision": 0, "next_task_id": 2,
            "upsert_tasks": [task(1, "active")], "delete_task_ids": [],
            "upsert_files": [], "delete_file_ids": []});
        let mutation = Mutation::decode(&value).unwrap();
        assert!(mutation.upsert_items.is_empty());
        let mut reordered: Value = serde_json::from_str(&value.to_string()).unwrap();
        reordered["origin_event_id"] = Value::Null;
        assert_eq!(
            Mutation::decode(&reordered).unwrap().digest(),
            mutation.digest()
        );
        let mut other = mutation.clone();
        other.next_task_id = 3;
        assert_ne!(other.digest(), mutation.digest());
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove("delete_task_ids");
        assert!(Mutation::decode(&missing).is_err());
    }

    #[test]
    fn history_sessions_round_trip() {
        let session = HistorySession {
            id: "H".into(),
            number: 12,
            resume: false,
            retention_days: 30,
            remaining_items: 0,
            last_item_sequence: None,
        };
        assert_eq!(
            session.encode(),
            json!({"id":"H","number":12,"resume":false,"retention_days":30,"remaining_items":0})
        );
        assert_eq!(HistorySession::decode(&session.encode()).unwrap(), session);
    }
}
