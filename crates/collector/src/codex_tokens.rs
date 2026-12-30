// SPDX-License-Identifier: GPL-3.0-or-later

//! Codex token usage per model, read from the local rollout files.
//!
//! The files are `<codex_home>/sessions/YYYY/MM/DD/rollout-*.jsonl`, one JSON
//! event per line. They are only ever opened for reading. Compressed
//! archives (`.zst`) are ignored: they are old by nature.
//!
//! Lines used (everything else is ignored, unknown fields are tolerated):
//! - `turn_context`: `payload.model` is the model of the following turns;
//! - `event_msg` with `payload.type == "token_count"` and a non-null
//!   `payload.info`: `last_token_usage` is the usage of one turn.
//!
//! A `token_usage_record` event carries the same values as the
//! `token_count` of the same turn. It is a duplicate and is never counted
//! (recognised at the root `type` or at `payload.type`).
//!
//! Conversion to [`TokenCounts`]: `input = input_tokens - cached_input_tokens`,
//! `output = output_tokens` (reasoning tokens are not added),
//! `cache_read = cached_input_tokens`, `cache_creation =
//! cache_write_input_tokens`; a missing field counts as 0. This semantics
//! (cache included in the input, reasoning included in the output) is
//! DEDUCED from `total_tokens == input_tokens + output_tokens` on a thin
//! sample, not proven.
//!
//! An event whose root `timestamp` is absent or unreadable is ignored: it
//! cannot be placed in a window. An event without a known model is counted
//! under [`UNKNOWN_MODEL`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;

use crate::codex::{MAX_DAY_DIRS, numeric_dirs};
use crate::model::TokenCounts;

/// Key under which the tokens without a known model are counted.
pub const UNKNOWN_MODEL: &str = "unknown";

/// How far back events are kept in memory.
pub(crate) const RETENTION: Duration = Duration::hours(24);

/// Deduplication key: timestamp, discriminant, total. Discriminant 0 is a
/// real cumulative total (`total_token_usage.total_tokens`), 1 is the
/// fallback (this turn's total), so the two never collide.
type Key = (DateTime<Utc>, u8, u64);

#[derive(Debug)]
struct Event {
    timestamp: DateTime<Utc>,
    model: String,
    tokens: TokenCounts,
    key: Key,
}

/// What is remembered of one file between two polls.
#[derive(Debug, Default)]
struct FileState {
    /// Bytes already consumed.
    offset: u64,
    /// Model of the last `turn_context` read, `None` when unknown.
    model: Option<String>,
    // Codex can repeat the last turn at a new timestamp without any new tokens.
    previous_total: Option<u64>,
}

/// Follows the Codex rollout files and keeps the recent token events. Each
/// call to [`CodexTokenTracker::poll`] only reads what was appended since the
/// previous one.
#[derive(Debug)]
pub struct CodexTokenTracker {
    codex_home: PathBuf,
    files: HashMap<PathBuf, FileState>,
    events: Vec<Event>,
    seen: HashSet<Key>,
}

impl CodexTokenTracker {
    /// Creates a tracker. Nothing is read until the first poll.
    pub fn new(codex_home: PathBuf) -> Self {
        Self {
            codex_home,
            files: HashMap::new(),
            events: Vec::new(),
            seen: HashSet::new(),
        }
    }

    pub(crate) fn usage_events(
        &self,
    ) -> impl Iterator<Item = (DateTime<Utc>, &str, crate::TokenCounts)> {
        self.events
            .iter()
            .map(|e| (e.timestamp, e.model.as_str(), e.tokens))
    }

    /// Number of rollout files currently followed.
    pub fn tracked_files(&self) -> usize {
        self.files.len()
    }

    /// Reads the new lines, then returns the tokens per model of the events
    /// whose timestamp is in `[start, end)` (end excluded, like the Claude
    /// window). Only files modified within the retention period are read, in
    /// at most [`MAX_DAY_DIRS`] day directories, newest first.
    pub fn poll(
        &mut self,
        now: DateTime<Utc>,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> BTreeMap<String, TokenCounts> {
        let cutoff = now - RETENTION;
        let files = discover(&self.codex_home.join("sessions"), cutoff);
        self.files.retain(|path, _| files.contains(path));
        for path in &files {
            self.read_file(path, cutoff);
        }
        self.purge(cutoff);
        let mut out: BTreeMap<String, TokenCounts> = BTreeMap::new();
        for event in &self.events {
            if event.timestamp >= start && event.timestamp < end {
                *out.entry(event.model.clone()).or_default() += event.tokens;
            }
        }
        out
    }

    fn read_file(&mut self, path: &Path, cutoff: DateTime<Utc>) {
        let Ok(meta) = fs::metadata(path) else {
            return;
        };
        let size = meta.len();
        let mut state = self.files.remove(path).unwrap_or_default();
        if size < state.offset {
            // Shortened or replaced: start over, deduplication avoids
            // counting twice.
            state = FileState::default();
        }
        if size > state.offset {
            let consumed = read_lines(path, state.offset, |line| {
                self.add_line(line, &mut state, cutoff);
            });
            state.offset += consumed;
        }
        self.files.insert(path.to_path_buf(), state);
    }

    fn add_line(&mut self, line: &[u8], state: &mut FileState, cutoff: DateTime<Utc>) {
        // Cheap filter: some lines are very long and none of them matter.
        let is_context = contains(line, b"turn_context");
        if !is_context && !contains(line, b"token_count") {
            return;
        }
        let Ok(root) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let payload = &root["payload"];
        let root_type = root["type"].as_str();
        let payload_type = payload["type"].as_str();
        if root_type == Some("token_usage_record") || payload_type == Some("token_usage_record") {
            return;
        }
        if root_type == Some("turn_context") {
            state.model = payload["model"]
                .as_str()
                .filter(|m| !m.is_empty())
                .map(str::to_string);
            return;
        }
        if root_type != Some("event_msg") || payload_type != Some("token_count") {
            return;
        }
        let info = &payload["info"];
        let last = &info["last_token_usage"];
        if !last.is_object() {
            return;
        }
        let Some(timestamp) = root["timestamp"]
            .as_str()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.with_timezone(&Utc))
        else {
            return;
        };
        let total = info["total_token_usage"]["total_tokens"].as_u64();
        let repeated = total.is_some_and(|v| v > 0) && total == state.previous_total;
        state.previous_total = total;
        if timestamp < cutoff || repeated {
            return;
        }
        let key = match total {
            Some(total) => (timestamp, 0, total),
            None => {
                let fallback = last["total_tokens"]
                    .as_u64()
                    .unwrap_or_else(|| field(last, "input_tokens") + field(last, "output_tokens"));
                (timestamp, 1, fallback)
            }
        };
        if !self.seen.insert(key) {
            return;
        }
        let cached = field(last, "cached_input_tokens");
        self.events.push(Event {
            timestamp,
            model: state
                .model
                .clone()
                .unwrap_or_else(|| UNKNOWN_MODEL.to_string()),
            tokens: TokenCounts {
                input: field(last, "input_tokens").saturating_sub(cached),
                output: field(last, "output_tokens"),
                cache_creation: field(last, "cache_write_input_tokens"),
                cache_read: cached,
            },
            key,
        });
    }

    /// Drops old events and their keys so memory stays bounded.
    fn purge(&mut self, cutoff: DateTime<Utc>) {
        let before = self.events.len();
        self.events.retain(|e| e.timestamp >= cutoff);
        if self.events.len() != before {
            self.seen = self.events.iter().map(|e| e.key).collect();
        }
    }
}

fn field(object: &Value, name: &str) -> u64 {
    object[name].as_u64().unwrap_or(0)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// `.jsonl` files of `sessions/YYYY/MM/DD/`, newest day first, modified
/// since `cutoff`.
fn discover(sessions: &Path, cutoff: DateTime<Utc>) -> HashSet<PathBuf> {
    let mut out = HashSet::new();
    let mut day_dirs = 0;
    'outer: for (_, year) in numeric_dirs(sessions) {
        for (_, month) in numeric_dirs(&year) {
            for (_, day) in numeric_dirs(&month) {
                if day_dirs >= MAX_DAY_DIRS {
                    break 'outer;
                }
                day_dirs += 1;
                for entry in fs::read_dir(&day).into_iter().flatten().flatten() {
                    let path = entry.path();
                    if path.extension().is_none_or(|e| e != "jsonl") {
                        continue;
                    }
                    let Ok(meta) = entry.metadata() else { continue };
                    if !meta.is_file() {
                        continue;
                    }
                    let recent = meta
                        .modified()
                        .map(|m| DateTime::<Utc>::from(m) >= cutoff)
                        .unwrap_or(true);
                    if recent {
                        out.insert(path);
                    }
                }
            }
        }
    }
    out
}

/// Feeds the complete lines of `path`, from byte `start`, to `on_line`.
/// Returns the number of bytes consumed. A trailing line without `\n` is
/// left for a later call.
fn read_lines(path: &Path, start: u64, mut on_line: impl FnMut(&[u8])) -> u64 {
    let Ok(mut file) = File::open(path) else {
        return 0;
    };
    if file.seek(SeekFrom::Start(start)).is_err() {
        return 0;
    }
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut consumed = 0u64;
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(n) if n > 0 && buf.last() == Some(&b'\n') => {
                consumed += n as u64;
                on_line(&buf);
            }
            _ => return consumed,
        }
    }
}
