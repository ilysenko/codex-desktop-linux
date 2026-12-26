//! The task state as a session offers it: the snapshot in the offer
//! (`state_snapshot`) and the restore pages with the rest, which the server
//! asks for once the session is there.
//!
//! The snapshot holds the recent tasks with their files, the files of no
//! task, and the sizes of what is left out. The pages hold that, in this
//! order: the tasks left out, their files, and the whole history.

use std::cmp::{Ordering, Reverse};
use std::collections::BTreeSet;
use std::io::Write;

use serde_json::{Value, json};

use super::CHUNK;
use super::record::{File, Item, Task, TaskState};
use super::store::State;

/// How many visible tasks count as recent, as on macOS.
const RECENT_TASKS: usize = 10;
/// A restore page's largest body ("History item exceeds the maximum
/// restore page size."), before compression.
const PAGE_LIMIT: usize = 0x40000;

pub struct Snapshot {
    /// `state_snapshot`.
    pub value: Value,
    /// The restore pages, each a JSON array.
    pub pages: Vec<Vec<u8>>,
}

impl Snapshot {
    pub fn of(state: &State) -> Self {
        let recent = recent_tasks(state);
        let (tasks, mut left_tasks): (Vec<&Task>, Vec<&Task>) = state
            .tasks
            .values()
            .partition(|task| recent.contains(&task.id));
        let (files, mut left_files): (Vec<&File>, Vec<&File>) =
            state.files.values().partition(|file| {
                file.owner_task_id
                    .is_none_or(|owner| recent.contains(&owner))
            });
        // Newest first, the files by their task, the history as macOS
        // streams it.
        left_tasks.sort_by_key(|task| Reverse(task.id));
        left_files.sort_by_key(|file| Reverse(file.owner_task_id));
        let mut items: Vec<&Item> = state.items.values().collect();
        items.sort_by(|a, b| b.created.total_cmp(&a.created).then(a.id.cmp(&b.id)));

        let mut value = json!({
            "version": 1,
            "revision": state.revision,
            "next_task_id": state.next_task_id,
            "tasks": tasks.into_iter().map(Task::encode).collect::<Vec<_>>(),
            "files": files.into_iter().map(File::encode).collect::<Vec<_>>(),
        });
        if let Some(id) = &state.last_update_id {
            value["last_update_id"] = json!(id);
        }
        // The server refuses `deferred_tasks` without a task.
        if !left_tasks.is_empty() {
            value["deferred_tasks"] = json!({
                "ids": left_tasks.iter().map(|task| task.id).collect::<Vec<_>>(),
                "visible_count": left_tasks.iter().filter(|task| !task.hidden).count(),
                "wire_bytes": wire_bytes(&left_tasks, Task::encode),
                "submission_ids": left_tasks
                    .iter()
                    .filter_map(|task| task.submission_id.as_deref())
                    .collect::<Vec<_>>(),
            });
            value["deferred_files"] = left_files
                .chunk_by(|a, b| a.owner_task_id == b.owner_task_id)
                .map(|files| {
                    json!({
                        "task_id": files[0].owner_task_id,
                        "count": files.len(),
                        "wire_bytes": wire_bytes(files, File::encode),
                    })
                })
                .collect();
        }
        let pages = [
            pages(&left_tasks, Task::encode),
            pages(&left_files, File::encode),
            pages(&items, Item::encode),
        ]
        .concat();
        Self { value, pages }
    }
}

/// The tasks the snapshot holds: the visible ones that came up last, and
/// every open one. The server checks the pages against it: a task left out
/// that came up later than one of these ends the session ("Invalid session
/// stream.").
fn recent_tasks(state: &State) -> BTreeSet<i64> {
    let mut visible: Vec<&Task> = state.tasks.values().filter(|task| !task.hidden).collect();
    // Stable: equals stay in the order of their ids.
    visible.sort_by(|a, b| latest_first(a, b));
    visible.truncate(RECENT_TASKS);
    let open = state.tasks.values().filter(|task| task.open());
    visible
        .into_iter()
        .chain(open)
        .map(|task| task.id)
        .collect()
}

/// macOS's order of tasks: the ones under way, then by when they last came
/// up. Reading one (`last_accessed`) does not count.
fn latest_first(a: &Task, b: &Task) -> Ordering {
    let under_way = |task: &Task| task.state == TaskState::Active && task.deactivated.is_none();
    let came_up = |task: &Task| {
        [task.changed, task.activated, task.deactivated]
            .into_iter()
            .flatten()
            .fold(task.created, f64::max)
    };
    let activated = |task: &Task| task.activated.unwrap_or(0.0);
    under_way(b)
        .cmp(&under_way(a))
        .then(came_up(b).total_cmp(&came_up(a)))
        .then(activated(b).total_cmp(&activated(a)))
}

/// The size of the records as the pages hold them.
fn wire_bytes<T>(records: &[&T], encode: fn(&T) -> Value) -> usize {
    records
        .iter()
        .map(|record| encode(record).to_string().len())
        .sum()
}

/// One kind of record in pages, in order, as many to a page as fit
/// [`PAGE_LIMIT`] (a larger one has its own).
fn pages<T>(records: &[&T], encode: fn(&T) -> Value) -> Vec<Vec<u8>> {
    let mut pages: Vec<Vec<u8>> = Vec::new();
    for record in records {
        let record = encode(record).to_string();
        match pages.last_mut() {
            // The comma, and the bracket that closes the page.
            Some(page) if page.len() + record.len() + 2 <= PAGE_LIMIT => page.push(b','),
            _ => pages.push(vec![b'[']),
        }
        let page = pages.last_mut().expect("a page was begun");
        page.extend(record.as_bytes());
    }
    for page in &mut pages {
        page.push(b']');
    }
    pages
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
    /// The chunks of one page: gzipped for the binary stream, or as it is.
    pub fn split(origin_revision: i64, page: usize, body: &[u8], binary: bool) -> Vec<Self> {
        let bytes = if binary { gzip(body) } else { body.to_vec() };
        let chunk_count = bytes.len().div_ceil(CHUNK);
        bytes
            .chunks(CHUNK)
            .enumerate()
            .map(|(chunk_index, data)| Self {
                origin_revision,
                page_index: page as i64,
                chunk_index,
                chunk_count,
                data: data.to_vec(),
                binary,
            })
            .collect()
    }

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

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes).expect("writing to memory");
    encoder.finish().expect("writing to memory")
}

#[cfg(test)]
mod tests {
    use super::super::record::tests::task;
    use super::*;

    fn state(tasks: &[Value]) -> State {
        let tasks = tasks.iter().map(|value| Task::decode(value).unwrap());
        State {
            tasks: tasks.map(|task| (task.id, task)).collect(),
            ..State::default()
        }
    }

    /// A done task with no time but `created`, and what `with` says.
    fn done(id: i64, created: f64, with: Value) -> Value {
        let mut value = task(id, "done");
        for key in ["changed", "activated", "deactivated", "last_accessed"] {
            value.as_object_mut().unwrap().remove(key);
        }
        value["created"] = json!(created);
        for (key, field) in with.as_object().unwrap() {
            value[key] = field.clone();
        }
        value
    }

    fn file(id: &str, owner: Option<i64>) -> File {
        File::decode(&json!({"id": id, "ciphertext": "c", "revision": 1,
                             "owner_task_id": owner, "referenced_task_ids": []}))
        .unwrap()
    }

    fn item(id: &str, created: f64, size: usize) -> Item {
        Item::decode(
            &json!({"id": id, "kind": "user_text", "task_ids": [], "created": created,
                             "expires_at": 1e12, "revision": 1, "text": "y".repeat(size)}),
        )
        .unwrap()
    }

    fn ids(records: &Value) -> Vec<Value> {
        let records = records.as_array().unwrap().iter();
        records.map(|record| record["id"].clone()).collect()
    }

    fn page_ids(pages: &[Vec<u8>]) -> Vec<Vec<Value>> {
        let pages = pages.iter();
        pages
            .map(|page| ids(&serde_json::from_slice(page).unwrap()))
            .collect()
    }

    #[test]
    fn an_empty_state_leaves_nothing_out() {
        let snapshot = Snapshot::of(&State::default());
        assert_eq!(
            snapshot.value,
            json!({"version": 1, "revision": 0, "next_task_id": 1, "tasks": [], "files": []})
        );
        assert!(snapshot.pages.is_empty());
    }

    #[test]
    fn what_the_snapshot_leaves_out_is_counted_and_paged() {
        // Fourteen tasks; 13 and 2 hidden, 3 with a submission.
        let tasks: Vec<Value> = (1..=14)
            .map(|id| {
                let mut value = done(id, id as f64, json!({"hidden": id == 13 || id == 2}));
                if id == 3 {
                    value["submission_id"] = json!("S3");
                }
                value
            })
            .collect();
        let mut state = state(&tasks);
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
            state.items.insert(id.into(), item(id, created, 5));
        }
        let Snapshot { value, pages } = Snapshot::of(&state);
        assert_eq!(
            json!(ids(&value["tasks"])),
            json!([4, 5, 6, 7, 8, 9, 10, 11, 12, 14])
        );
        assert_eq!(json!(ids(&value["files"])), json!(["f1", "f5"]));
        // No item is in the snapshot: every one is paged.
        assert!(value.get("items").is_none());
        assert_eq!(
            json!(page_ids(&pages)),
            json!([[13, 3, 2, 1], ["f2", "f3", "f4"], ["d", "a", "b", "c"]])
        );
        // Sizes are of the records alone, without the array around them.
        assert_eq!(
            value["deferred_tasks"],
            json!({"ids": [13, 3, 2, 1], "visible_count": 2, "submission_ids": ["S3"],
                   "wire_bytes": pages[0].len() - 5})
        );
        let size = |id, owner| file(id, Some(owner)).encode().to_string().len();
        assert_eq!(
            value["deferred_files"],
            json!([{"task_id": 3, "count": 2, "wire_bytes": 2 * size("f2", 3)},
                   {"task_id": 1, "count": 1, "wire_bytes": size("f4", 1)}])
        );
    }

    /// An old task taken up again is a recent one: left out by its id, it
    /// would end the session.
    #[test]
    fn recent_goes_by_when_a_task_came_up_not_by_its_id() {
        let mut tasks: Vec<Value> = (6..=16).map(|id| done(id, id as f64, json!({}))).collect();
        tasks.extend([
            done(1, 1.0, json!({"changed": 100.0})),
            done(2, 2.0, json!({"activated": 90.0, "deactivated": 101.0})),
            // Read, not taken up.
            done(3, 3.0, json!({"last_accessed": 102.0})),
            // Open: never left out, hidden or not.
            done(4, 4.0, json!({"state": "queued"})),
            done(5, 5.0, json!({"state": "queued", "hidden": true})),
        ]);
        let value = Snapshot::of(&state(&tasks)).value;
        assert_eq!(
            json!(ids(&value["tasks"])),
            json!([1, 2, 4, 5, 9, 10, 11, 12, 13, 14, 15, 16])
        );
        assert_eq!(value["deferred_tasks"]["ids"], json!([8, 7, 6, 3]));
    }

    #[test]
    fn a_page_holds_whole_records_up_to_the_limit() {
        let paged = |count: usize, size| {
            let items: Vec<Item> = (0..count)
                .map(|n| item(&format!("i{n}"), 1.0, size))
                .collect();
            pages(&items.iter().collect::<Vec<_>>(), Item::encode)
        };
        assert_eq!(
            json!(page_ids(&paged(5, PAGE_LIMIT / 3))),
            json!([["i0", "i1"], ["i2", "i3"], ["i4"]])
        );
        assert!(paged(900, 1000).iter().all(|page| page.len() <= PAGE_LIMIT));
        assert_eq!(
            json!(page_ids(&paged(2, PAGE_LIMIT))),
            json!([["i0"], ["i1"]])
        );
    }
}
