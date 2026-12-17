//! A task recording: what went over the data channel in one session, kept
//! for looking into a task afterwards.
//!
//! Written only while the "Save task recordings" setting is on. A recording
//! holds the context, the requests and everything the model did, so it
//! stays on this computer, in the state directory, and only the last few
//! are kept.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Value, json};

use crate::config;

/// How many sessions are kept.
const KEPT: usize = 20;

pub fn directory() -> PathBuf {
    config::state_dir().join("sessions")
}

/// The recordings that have to go so that, with a new one, `kept` remain:
/// the oldest by name, and the names begin with the time.
fn stale(mut names: Vec<String>, kept: usize) -> Vec<String> {
    names.retain(|name| name.ends_with(".jsonl"));
    names.sort();
    let excess = (names.len() + 1).saturating_sub(kept);
    names.truncate(excess);
    names
}

fn open(dir: &Path, at_s: u64) -> std::io::Result<File> {
    std::fs::create_dir_all(dir)?;
    let names = std::fs::read_dir(dir)?
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    for name in stale(names, KEPT) {
        let _ = std::fs::remove_file(dir.join(name));
    }
    File::create(dir.join(format!("{at_s}.jsonl")))
}

/// The recording of one session, or nothing where the setting is off.
pub struct Record(Option<(File, Instant)>);

impl Record {
    pub fn start(enabled: bool) -> Self {
        if !enabled {
            return Self(None);
        }
        match open(&directory(), crate::clock::unix_ms_now() / 1000) {
            Ok(file) => Self(Some((file, Instant::now()))),
            Err(err) => {
                eprintln!("skydive: no task recording: {err}");
                Self(None)
            }
        }
    }

    /// One line: `what` is "context", "in" or "out".
    pub fn write(&mut self, what: &str, message: &Value) {
        if let Some((file, started)) = &mut self.0 {
            let line = json!({
                "dir": what,
                "at_ms": started.elapsed().as_millis() as u64,
                "msg": message,
            });
            let _ = writeln!(file, "{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_recordings_make_room() {
        let names = |range: std::ops::Range<u32>| -> Vec<String> {
            range.map(|n| format!("17000000{n:02}.jsonl")).collect()
        };
        assert!(stale(names(0..19), 20).is_empty());
        assert_eq!(stale(names(0..20), 20), names(0..1));
        assert_eq!(stale(names(0..25), 20), names(0..6));
        let mut mixed = names(0..20);
        mixed.push("notes.txt".into());
        assert_eq!(stale(mixed, 20), names(0..1));
    }
}
