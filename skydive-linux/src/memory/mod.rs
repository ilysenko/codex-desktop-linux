//! Skydive's memory: what the server keeps of a conversation between
//! sessions, held by the client as macOS holds it.
//!
//! The server edits the task state (tasks, sealed notes, history items)
//! with `memory.update`; the client keeps each edit on disk before it
//! answers `memory.updated`. Every fresh session offers a new history
//! session (`history`, numbered); a session that lost its connection offers
//! the same history session with `resume` and the last item it holds of it
//! (`last_item_sequence`). Either offers the task state as macOS does: the
//! snapshot (`state_snapshot`) holds the ten most recent visible tasks and
//! their files, and the sizes of the rest; the rest comes as restore pages
//! when the server asks (`memory.history.request`): page 0 the tasks left
//! out, page 1 their files, then the whole history, newest first, every
//! page sent at once from the one asked for. Attachment bytes go both ways
//! by `memory.attachment.*`.
//!
//! [`record`] holds the records, [`store`] the disk, and [`Conversation`]
//! one session's side of the exchange.

pub mod record;
pub mod store;

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;

use anyhow::Result;
use base64::Engine;
use serde_json::Value;

use record::{HistorySession, Invalid, Mutation};
pub use store::{Applied, Current, Offered, Pause, Store};

/// The largest memory update macOS assembles from chunks, and the largest
/// set of attachment bytes it takes for one.
const LONGEST_UPDATE: usize = 32 << 20;
/// A restore page's largest body ("History item exceeds the maximum
/// restore page size."), before compression.
pub const PAGE_LIMIT: usize = 0x40000;
/// The bytes of one chunk of a page or an attachment.
pub const CHUNK: usize = 32 << 10;
/// The binary page stream macOS speaks.
pub const GZIP_STREAM: &str = "gzip-binary-v1";

/// Where every account's memory is kept.
pub fn root() -> PathBuf {
    crate::config::state_dir().join("memory")
}

/// Now, in the server's seconds (Unix).
pub fn now() -> f64 {
    crate::clock::unix_ms_now() as f64 / 1000.0
}

/// A body of `memory.update`: the edit whole, or one chunk of its JSON.
#[derive(Clone, Debug, PartialEq)]
pub enum UpdateBody {
    Whole(Mutation),
    Chunk {
        update_id: String,
        index: i64,
        count: i64,
        data: Vec<u8>,
    },
}

/// What a session offers of its memory.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub history: HistorySession,
    /// `state_snapshot`.
    pub state: Value,
    pub revision: i64,
}

/// One chunk of a restore page.
#[derive(Clone, Debug, PartialEq)]
pub struct PageChunk {
    pub origin_revision: i64,
    pub page_index: i64,
    pub chunk_index: usize,
    pub chunk_count: usize,
    pub data: Vec<u8>,
    /// Sent as a binary frame of the gzip stream, not as JSON.
    pub binary: bool,
}

impl PageChunk {
    /// The binary frame: a big-endian header (u64 origin revision, u64
    /// page, u32 chunk, u32 chunks) and the chunk's bytes.
    pub fn frame(&self) -> Vec<u8> {
        let mut frame = Vec::with_capacity(24 + self.data.len());
        frame.extend((self.origin_revision as u64).to_be_bytes());
        frame.extend((self.page_index as u64).to_be_bytes());
        frame.extend((self.chunk_index as u32).to_be_bytes());
        frame.extend((self.chunk_count as u32).to_be_bytes());
        frame.extend(&self.data);
        frame
    }
}

/// Why the server's `session.created` does not continue what was offered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotRestored {
    History,
    Revision,
}

struct Assembly {
    update_id: String,
    count: i64,
    next: i64,
    bytes: Vec<u8>,
}

struct Transfer {
    attachment_id: String,
    count: i64,
    next: i64,
    bytes: Vec<u8>,
}

/// One session's side of the memory exchange, over the account's store.
pub struct Conversation {
    store: Store,
    /// What the last offer said, for `session.created` and the pages.
    offer: Option<Offer>,
    /// The restore pages of that offer, as JSON arrays.
    pages: Vec<Vec<u8>>,
    assembly: Option<Assembly>,
    transfers: HashMap<String, Transfer>,
}

impl Conversation {
    pub fn open(account: &str) -> Self {
        Self::over(Store::open(&root(), account))
    }

    pub fn over(store: Store) -> Self {
        Self {
            store,
            offer: None,
            pages: Vec::new(),
            assembly: None,
            transfers: HashMap::new(),
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// The offer of a fresh session (a new history session) or of a
    /// resume (the same one, from its last item), with the whole state. A
    /// resume without a history session to resume is none.
    pub fn offer(&mut self, resume: bool, now: f64) -> Result<Offer> {
        self.assembly = None;
        self.transfers.clear();
        let current = match (resume, self.store.current.clone()) {
            (true, Some(current)) => current,
            (true, None) => anyhow::bail!("no history session to resume"),
            (false, _) => {
                // A task still under way was left by a session that never
                // ended: the helper crashed or was killed.
                self.store.pause_unfinished(Pause::Crashed, now)?;
                self.store.begin()?
            }
        };
        let offered = self.store.offer(now);
        let offer = Offer {
            history: self.store.history(&current, resume, offered.items.len()),
            state: offered.snapshot,
            revision: offered.revision,
        };
        self.pages = vec![array(&offered.tasks), array(&offered.files)];
        self.pages.extend(history_pages(&offered.items));
        self.offer = Some(offer.clone());
        Ok(offer)
    }

    /// The session is over for good: what is under way waits for the
    /// user to ask for it again.
    pub fn ended(&mut self, now: f64) {
        if let Err(err) = self.store.pause_unfinished(Pause::Quit, now) {
            eprintln!("skydive: memory: {err:#}");
        }
    }

    /// `session.created`: the server must continue the offered history
    /// session and task state exactly.
    pub fn created(
        &mut self,
        history: Option<&HistorySession>,
        state_revision: Option<i64>,
        window: Option<i64>,
    ) -> Result<(), NotRestored> {
        let Some(offer) = &self.offer else {
            return Ok(());
        };
        if history != Some(&offer.history) {
            return Err(NotRestored::History);
        }
        if state_revision != Some(offer.revision) {
            return Err(NotRestored::Revision);
        }
        if let Some(window) = window {
            self.store.window(window);
        }
        Ok(())
    }

    /// An update is coming in chunks: no command may come in between.
    pub fn editing(&self) -> bool {
        self.assembly.is_some()
    }

    /// One `memory.update`. A whole edit, or the last chunk of one, is
    /// applied and answered: the edit and how it came out.
    pub fn update(&mut self, body: UpdateBody) -> Result<Option<(Mutation, Applied)>, Invalid> {
        let mutation = match body {
            UpdateBody::Whole(mutation) => {
                if self.assembly.is_some() {
                    return Err(Invalid("Interleaved Skydive memory updates.".into()));
                }
                mutation
            }
            UpdateBody::Chunk {
                update_id,
                index,
                count,
                data,
            } => match self.assemble(update_id, index, count, data) {
                Ok(Some(mutation)) => mutation,
                Ok(None) => return Ok(None),
                Err(invalid) => {
                    self.assembly = None;
                    return Err(invalid);
                }
            },
        };
        let applied = self.store.apply(&mutation);
        Ok(Some((mutation, applied)))
    }

    /// One chunk of an update; the edit once the last one is in.
    fn assemble(
        &mut self,
        update_id: String,
        index: i64,
        count: i64,
        data: Vec<u8>,
    ) -> Result<Option<Mutation>, Invalid> {
        let chunk = || Invalid("Invalid Skydive memory update chunk.".into());
        if count < 1 || index < 0 || index >= count {
            return Err(chunk());
        }
        let assembly = self.assembly.get_or_insert_with(|| Assembly {
            update_id: update_id.clone(),
            count,
            next: 0,
            bytes: Vec::new(),
        });
        if assembly.update_id != update_id {
            return Err(Invalid("Interleaved Skydive memory updates.".into()));
        }
        if assembly.count != count || assembly.next != index {
            return Err(chunk());
        }
        assembly.bytes.extend(data);
        assembly.next += 1;
        if assembly.bytes.len() > LONGEST_UPDATE {
            return Err(chunk());
        }
        if assembly.next < assembly.count {
            return Ok(None);
        }
        let assembly = self.assembly.take().expect("assembled");
        let value: Value = serde_json::from_slice(&assembly.bytes).map_err(|_| chunk())?;
        let mutation = Mutation::decode(&value)?;
        if mutation.update_id != assembly.update_id {
            return Err(Invalid(
                "Skydive memory update ID differs from its chunks.".into(),
            ));
        }
        Ok(Some(mutation))
    }

    /// The memory was edited since the last offer, or another history
    /// session began: that offer would not restore what is kept.
    pub fn moved_on(&self) -> bool {
        self.offer.as_ref().is_some_and(|offer| {
            offer.revision != self.store.state.revision
                || self.store.current.as_ref().map(|current| current.number)
                    != Some(offer.history.number)
        })
    }

    /// `memory.history.request`: the restore pages from the one asked for
    /// to the last, as macOS streams them. With the gzip stream each page
    /// is compressed and goes as binary frames; otherwise as JSON chunks.
    pub fn pages(
        &self,
        origin_revision: i64,
        page_index: i64,
        stream: Option<&str>,
    ) -> Result<Vec<PageChunk>, Invalid> {
        let revision = self.offer.as_ref().map(|offer| offer.revision);
        if revision != Some(origin_revision) || page_index < 0 {
            return Err(Invalid(format!(
                "history page {page_index} of revision {origin_revision}, offered {revision:?}"
            )));
        }
        let binary = stream == Some(GZIP_STREAM);
        let mut chunks = Vec::new();
        for (page, body) in self.pages.iter().enumerate().skip(page_index as usize) {
            let bytes = if binary { gzip(body) } else { body.clone() };
            let count = bytes.len().div_ceil(CHUNK);
            chunks.extend(
                bytes
                    .chunks(CHUNK)
                    .enumerate()
                    .map(|(index, data)| PageChunk {
                        origin_revision,
                        page_index: page as i64,
                        chunk_index: index,
                        chunk_count: count,
                        data: data.to_vec(),
                        binary,
                    }),
            );
        }
        Ok(chunks)
    }

    /// The bytes of an attachment the server asks for, if kept here.
    pub fn attachment(&self, attachment_id: &str) -> Option<Vec<u8>> {
        self.store.attachment(attachment_id)
    }

    /// One chunk of an attachment from the server. A whole attachment a
    /// kept item cites is kept; anything else is dropped.
    pub fn attachment_chunk(
        &mut self,
        transfer_id: &str,
        attachment_id: &str,
        index: i64,
        count: i64,
        data: Vec<u8>,
    ) -> Result<(), Invalid> {
        let unexpected = || Invalid("Unexpected Skydive attachment chunk.".into());
        if count < 1 || index < 0 || index >= count {
            return Err(unexpected());
        }
        let transfer = self
            .transfers
            .entry(transfer_id.to_string())
            .or_insert_with(|| Transfer {
                attachment_id: attachment_id.to_string(),
                count,
                next: 0,
                bytes: Vec::new(),
            });
        if transfer.attachment_id != attachment_id
            || transfer.count != count
            || transfer.next != index
        {
            self.transfers.remove(transfer_id);
            return Err(unexpected());
        }
        transfer.bytes.extend(data);
        transfer.next += 1;
        if transfer.bytes.len() as i64 > record::LONGEST_ATTACHMENT {
            self.transfers.remove(transfer_id);
            return Err(unexpected());
        }
        if transfer.next < transfer.count {
            return Ok(());
        }
        let transfer = self.transfers.remove(transfer_id).expect("transferred");
        match self.store.cited(attachment_id) {
            Some(cited) if cited.byte_count == transfer.bytes.len() as i64 => {
                if let Err(err) = self.store.keep_attachment(attachment_id, &transfer.bytes) {
                    eprintln!("skydive: memory: {err:#}");
                }
            }
            Some(cited) => eprintln!(
                "skydive: memory: attachment {attachment_id} is {} bytes, cited as {}",
                transfer.bytes.len(),
                cited.byte_count
            ),
            None => eprintln!("skydive: memory: attachment {attachment_id} is cited by no item"),
        }
        Ok(())
    }

    /// The server has no bytes for a transfer.
    pub fn attachment_unavailable(&mut self, transfer_id: &str) {
        self.transfers.remove(transfer_id);
    }
}

/// A JSON array of records already in JSON.
fn array<S: AsRef<str>>(records: &[S]) -> Vec<u8> {
    let mut bytes = vec![b'['];
    for (index, record) in records.iter().enumerate() {
        if index > 0 {
            bytes.push(b',');
        }
        bytes.extend(record.as_ref().as_bytes());
    }
    bytes.push(b']');
    bytes
}

/// The history pages: items in order, as many as fit [`PAGE_LIMIT`] bytes
/// to a page (one larger item is a page of its own).
fn history_pages(items: &[String]) -> Vec<Vec<u8>> {
    let mut pages = Vec::new();
    let mut page: Vec<&str> = Vec::new();
    let mut size = 2;
    for item in items {
        if !page.is_empty() && size + 1 + item.len() > PAGE_LIMIT {
            pages.push(array(&page));
            page.clear();
            size = 2;
        }
        size += item.len() + usize::from(!page.is_empty());
        page.push(item);
    }
    if !page.is_empty() {
        pages.push(array(&page));
    }
    pages
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes).expect("writing to memory");
    encoder.finish().expect("writing to memory")
}

/// Base64 of a chunk, as the JSON events carry it.
pub fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The bytes of a base64 field.
pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

#[cfg(test)]
mod tests {
    use super::record::tests::task;
    use super::*;
    use serde_json::json;
    use std::io::Read;

    fn conversation(name: &str) -> (Conversation, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "skydive-conversation-{name}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        (Conversation::over(Store::open(&root, "acct")), root)
    }

    fn edit(update: &str, base: i64, tasks: Value) -> Value {
        json!({"update_id": update, "base_revision": base, "next_task_id": 3,
               "upsert_tasks": tasks, "delete_task_ids": [], "upsert_files": [],
               "delete_file_ids": []})
    }

    #[test]
    fn a_resume_offers_the_same_history_session_and_the_whole_state() {
        let (mut conversation, root) = conversation("offer");
        let fresh = conversation.offer(false, 1e9).unwrap();
        assert_eq!(fresh.history.number, 1);
        assert!(!fresh.history.resume && fresh.history.last_item_sequence.is_none());
        assert_eq!(fresh.state["revision"], 0);
        // The server echoes the history session: anything else is not a
        // restore.
        assert_eq!(
            conversation.created(None, Some(0), Some(0)),
            Err(NotRestored::History)
        );
        assert_eq!(
            conversation.created(Some(&fresh.history), Some(1), Some(0)),
            Err(NotRestored::Revision)
        );
        let mut other = fresh.history.clone();
        other.remaining_items = 1;
        assert_eq!(
            conversation.created(Some(&other), Some(0), Some(0)),
            Err(NotRestored::History)
        );
        conversation
            .created(Some(&fresh.history), Some(0), Some(0))
            .unwrap();

        let whole = Mutation::decode(&edit("u1", 0, json!([task(1, "active")]))).unwrap();
        assert_eq!(
            conversation
                .update(UpdateBody::Whole(whole))
                .unwrap()
                .map(|(mutation, applied)| (mutation.update_id, applied)),
            Some(("u1".into(), Applied::Committed(1)))
        );
        let resumed = conversation.offer(true, 1e9).unwrap();
        assert_eq!(
            (
                resumed.state["revision"].as_i64(),
                &resumed.state["last_update_id"]
            ),
            (Some(1), &json!("u1"))
        );
        assert_eq!(resumed.state["tasks"][0]["id"], 1);
        assert_eq!(
            (
                resumed.history.id.as_str(),
                resumed.history.number,
                resumed.history.resume
            ),
            (fresh.history.id.as_str(), 1, true)
        );
        let next = conversation.offer(false, 1e9).unwrap();
        assert_eq!(next.history.number, 2);
        assert_ne!(next.history.id, fresh.history.id);
        assert_eq!(next.state["tasks"][0]["id"], 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_task_left_under_way_waits_for_the_user() {
        let (mut conversation, root) = conversation("paused");
        conversation.offer(false, 1e9).unwrap();
        let tasks = json!([task(1, "active"), task(2, "done")]);
        let whole = Mutation::decode(&edit("u1", 0, tasks)).unwrap();
        conversation.update(UpdateBody::Whole(whole)).unwrap();
        let state = |offer: &Offer, id: usize| {
            let task = &offer.state["tasks"][id];
            (task["state"].clone(), task["reason"].clone())
        };
        // A lost connection resumes the task as it was.
        let resumed = conversation.offer(true, 1e9).unwrap();
        assert_eq!(state(&resumed, 0).0, "active");

        // The session ends: the task is paused, on the disk.
        conversation.ended(1_797_000_100.0);
        let mut reopened = Conversation::over(Store::open(&root, "acct"));
        let next = reopened.offer(false, 1_797_000_200.0).unwrap();
        let (paused, why) = state(&next, 0);
        assert_eq!(paused, "queued");
        assert!(why.as_str().unwrap().contains("the user quit the app"));
        assert_eq!(next.state["tasks"][0]["deactivated"], 1_797_000_100.0);
        assert_eq!(state(&next, 1), (json!("done"), Value::Null));

        // A session that never ended (a crash) leaves it active: the next
        // fresh session pauses it.
        let again = Mutation::decode(&edit("u2", 1, json!([task(1, "active")]))).unwrap();
        reopened.update(UpdateBody::Whole(again)).unwrap();
        let after_crash = reopened.offer(false, 1_797_000_300.0).unwrap();
        let (paused, why) = state(&after_crash, 0);
        assert_eq!(paused, "queued");
        assert!(why.as_str().unwrap().contains("the app crashed"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn chunked_updates_assemble_in_order() {
        let (mut conversation, root) = conversation("chunks");
        conversation.offer(false, 1e9).unwrap();
        let text = edit("u1", 0, json!([task(1, "active")])).to_string();
        let (a, b) = text.as_bytes().split_at(text.len() / 2);
        let chunk = |id: &str, index, data: &[u8]| UpdateBody::Chunk {
            update_id: id.into(),
            index,
            count: 2,
            data: data.to_vec(),
        };
        assert!(conversation.update(chunk("u1", 0, a)).unwrap().is_none());
        assert!(conversation.editing());
        assert_eq!(
            conversation
                .update(chunk("u1", 1, b))
                .unwrap()
                .map(|(mutation, applied)| (mutation.update_id, applied)),
            Some(("u1".into(), Applied::Committed(1)))
        );
        assert!(!conversation.editing());

        // Out of order, interleaved, or not the id inside.
        assert!(conversation.update(chunk("u2", 1, a)).is_err());
        assert!(conversation.update(chunk("u2", 0, a)).unwrap().is_none());
        // A whole edit while one is assembled is interleaved.
        let whole = Mutation::decode(&edit("u4", 1, json!([]))).unwrap();
        assert!(conversation.update(UpdateBody::Whole(whole)).is_err());
        assert!(conversation.update(chunk("u3", 1, b)).is_err());
        let (mut other, other_root) = super::tests::conversation("chunks-id");
        let text = edit("u9", 0, json!([])).to_string();
        let (a, b) = text.as_bytes().split_at(10);
        other.update(chunk("u8", 0, a)).unwrap();
        assert!(other.update(chunk("u8", 1, b)).is_err());
        std::fs::remove_dir_all(root).unwrap();
        let _ = std::fs::remove_dir_all(other_root);
    }

    fn items(count: usize, size: usize) -> Vec<String> {
        (0..count)
            .map(|n| {
                json!({"id": format!("i{n}"), "kind": "assistant_text", "task_ids": [],
                       "created": 1.0, "expires_at": 2.0, "revision": 1,
                       "text": "y".repeat(size)})
                .to_string()
            })
            .collect()
    }

    fn ids(page: &[u8]) -> Vec<String> {
        serde_json::from_slice::<Value>(page)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn history_pages_hold_whole_items_up_to_the_limit() {
        let pages = history_pages(&items(5, PAGE_LIMIT / 3));
        let pages: Vec<Vec<String>> = pages.iter().map(|page| ids(page)).collect();
        assert_eq!(pages, [vec!["i0", "i1"], vec!["i2", "i3"], vec!["i4"]]);
        for page in history_pages(&items(9, 1000)) {
            assert!(page.len() <= PAGE_LIMIT);
        }
        let huge = history_pages(&items(2, PAGE_LIMIT));
        assert_eq!(
            (ids(&huge[0]), ids(&huge[1])),
            (vec!["i0".into()], vec!["i1".into()])
        );
        assert!(history_pages(&[]).is_empty());
    }

    /// Reassemble a stream of binary frames into its pages.
    fn unframe(frames: &[PageChunk]) -> Vec<(u64, Value)> {
        let mut pages: Vec<(u64, Vec<u8>)> = Vec::new();
        for chunk in frames {
            let frame = chunk.frame();
            let page = u64::from_be_bytes(frame[8..16].try_into().unwrap());
            let index = u32::from_be_bytes(frame[16..20].try_into().unwrap());
            assert_eq!(&frame[0..8], &chunk.origin_revision.to_be_bytes());
            if index == 0 {
                pages.push((page, Vec::new()));
            }
            let last = pages.last_mut().unwrap();
            assert_eq!(last.0, page);
            last.1.extend(&frame[24..]);
        }
        pages
            .into_iter()
            .map(|(page, gzipped)| {
                let mut body = String::new();
                flate2::read::GzDecoder::new(&gzipped[..])
                    .read_to_string(&mut body)
                    .unwrap();
                (page, serde_json::from_str(&body).unwrap())
            })
            .collect()
    }

    #[test]
    fn one_request_streams_every_page_from_the_one_asked() {
        let (mut conversation, root) = conversation("pages");
        // Eleven visible tasks: the oldest is left out, with its file.
        let tasks: Vec<Value> = (1..=11).map(|id| task(id, "done")).collect();
        let mut value = edit("u1", 0, json!(tasks));
        value["next_task_id"] = json!(12);
        value["upsert_files"] = json!([{"id": "f", "ciphertext": "c", "revision": 1,
                                         "owner_task_id": 1, "referenced_task_ids": [1]}]);
        value["upsert_items"] = (0..40)
            .map(|n| {
                json!({"id": format!("session1/window0/item{n:06}"), "kind": "user_text",
                            "task_ids": [1], "created": 1e9 + n as f64, "expires_at": 1e12,
                            "revision": 1, "text": "z".repeat(20_000)})
            })
            .collect();
        conversation.offer(false, 1e9).unwrap();
        conversation
            .update(UpdateBody::Whole(Mutation::decode(&value).unwrap()))
            .unwrap();
        let offer = conversation.offer(false, 1e9).unwrap();
        assert_eq!(offer.history.remaining_items, 40);
        assert_eq!(offer.state["deferred_tasks"]["ids"], json!([1]));
        assert!(conversation.pages(5, 0, Some(GZIP_STREAM)).is_err());

        let frames = conversation.pages(1, 0, Some(GZIP_STREAM)).unwrap();
        assert!(
            frames
                .iter()
                .all(|chunk| chunk.binary && chunk.data.len() <= CHUNK)
        );
        let pages = unframe(&frames);
        assert_eq!(
            pages.iter().map(|(page, _)| *page).collect::<Vec<_>>(),
            [0, 1, 2, 3, 4, 5]
        );
        assert_eq!(pages[0].1[0]["id"], 1);
        assert_eq!(pages[1].1[0]["id"], "f");
        let history: Vec<&Value> = pages[2..]
            .iter()
            .flat_map(|(_, page)| page.as_array().unwrap())
            .collect();
        assert_eq!(history.len(), 40);
        assert_eq!(history[0]["id"], "session1/window0/item000039");

        // Asked from a later page, the stream starts there; as JSON chunks
        // without the gzip stream.
        let later = conversation.pages(1, 4, None).unwrap();
        assert!(later.iter().all(|chunk| !chunk.binary));
        assert_eq!(later[0].page_index, 4);
        assert!(conversation.pages(1, 9, None).unwrap().is_empty());
        assert!(!conversation.moved_on());
        let mut again = edit("u2", 1, json!([]));
        again["next_task_id"] = json!(12);
        let again = Mutation::decode(&again).unwrap();
        assert_eq!(
            conversation
                .update(UpdateBody::Whole(again))
                .unwrap()
                .map(|(mutation, applied)| (mutation.update_id, applied)),
            Some(("u2".into(), Applied::Committed(2)))
        );
        assert!(conversation.moved_on());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn attachments_arrive_in_order_and_only_when_cited() {
        let (mut conversation, root) = conversation("attach");
        conversation.offer(false, 1e9).unwrap();
        let mut value = edit("u1", 0, json!([]));
        value["upsert_items"] = json!([{"id": "i", "kind": "observation", "task_ids": [],
            "created": 1.0, "expires_at": 1e12, "revision": 1,
            "attachments": [{"id": "a1", "media_type": "jpeg", "byte_count": 4}]}]);
        conversation
            .update(UpdateBody::Whole(Mutation::decode(&value).unwrap()))
            .unwrap();
        conversation
            .attachment_chunk("t1", "a1", 0, 2, b"ab".to_vec())
            .unwrap();
        assert!(
            conversation
                .attachment_chunk("t1", "a1", 0, 2, b"ab".to_vec())
                .is_err()
        );
        conversation
            .attachment_chunk("t2", "a1", 0, 2, b"ab".to_vec())
            .unwrap();
        conversation
            .attachment_chunk("t2", "a1", 1, 2, b"cd".to_vec())
            .unwrap();
        assert_eq!(conversation.attachment("a1").as_deref(), Some(&b"abcd"[..]));
        // Uncited, or the wrong size: dropped.
        conversation
            .attachment_chunk("t3", "zz", 0, 1, b"x".to_vec())
            .unwrap();
        assert_eq!(conversation.attachment("zz"), None);
        conversation
            .attachment_chunk("t4", "a1", 0, 2, b"x".to_vec())
            .unwrap();
        conversation.attachment_unavailable("t4");
        assert!(conversation.transfers.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}
