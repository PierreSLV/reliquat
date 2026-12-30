// SPDX-License-Identifier: GPL-3.0-or-later

//! Incremental reader of the Claude Code log files.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Local, NaiveTime, TimeZone, Utc};

use super::parse::parse_line;
use super::windows::summarize_session;
use super::{RETENTION, UsageEvent};
use crate::model::ClaudeUsage;

/// Maximum number of directory levels below the projects directory.
const MAX_DEPTH: usize = 4;

/// Follows the log files under a projects directory and keeps the recent
/// usage events. Each call to [`Tracker::poll`] only reads what was appended
/// since the previous one.
#[derive(Debug)]
pub struct Tracker {
    projects_dir: PathBuf,
    /// Bytes already consumed, per file.
    offsets: HashMap<PathBuf, u64>,
    events: Vec<UsageEvent>,
    seen_keys: HashSet<String>,
}

impl Tracker {
    /// Creates a tracker. Nothing is read until the first poll.
    pub fn new(projects_dir: PathBuf) -> Self {
        Self {
            projects_dir,
            offsets: HashMap::new(),
            events: Vec::new(),
            seen_keys: HashSet::new(),
        }
    }

    pub(crate) fn usage_events(
        &self,
    ) -> impl Iterator<Item = (DateTime<Utc>, &str, crate::TokenCounts)> {
        self.events
            .iter()
            .map(|e| (e.timestamp, e.model.as_str(), e.tokens))
    }

    /// Number of log files currently followed.
    pub fn tracked_files(&self) -> usize {
        self.offsets.len()
    }

    /// Reads new log lines and returns the usage as of `now`. The day starts
    /// at midnight in the local time zone.
    pub fn poll(&mut self, now: DateTime<Utc>) -> ClaudeUsage {
        self.poll_with_day_start(now, local_midnight(now))
    }

    /// Same as [`Tracker::poll`], with an explicit start of the current day.
    pub fn poll_with_day_start(
        &mut self,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
    ) -> ClaudeUsage {
        self.poll_with(now, today_start, None)
    }

    /// Same as [`Tracker::poll`], with the current window aligned on the
    /// real session of the account when its reset time is known. Without
    /// it the window is estimated from the logs.
    pub fn poll_session(
        &mut self,
        now: DateTime<Utc>,
        session_end: Option<DateTime<Utc>>,
    ) -> ClaudeUsage {
        self.poll_with(now, local_midnight(now), session_end)
    }

    /// Explicit start of the day and reset time of the session.
    pub fn poll_with(
        &mut self,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
        session_end: Option<DateTime<Utc>>,
    ) -> ClaudeUsage {
        let cutoff = now - RETENTION;
        let mut files = Vec::new();
        discover(&self.projects_dir, 0, &mut files);
        let present: HashSet<&PathBuf> = files.iter().collect();
        self.offsets.retain(|path, _| present.contains(path));
        for path in &files {
            self.read_file(path, cutoff);
        }
        self.purge(cutoff);
        summarize_session(&self.events, now, today_start, session_end)
    }

    /// Reads the new complete lines of one file.
    fn read_file(&mut self, path: &Path, cutoff: DateTime<Utc>) {
        let Ok(meta) = fs::metadata(path) else {
            return;
        };
        let size = meta.len();
        let start = match self.offsets.get(path) {
            Some(&offset) if size == offset => return,
            Some(&offset) if size > offset => offset,
            Some(_) => 0,
            None => {
                if is_older_than(&meta, cutoff) {
                    self.offsets.insert(path.to_path_buf(), size);
                    return;
                }
                0
            }
        };
        let consumed = read_lines(path, start, |line| self.add_line(line, cutoff));
        self.offsets.insert(path.to_path_buf(), start + consumed);
    }

    /// Parses one line and keeps its event unless old or duplicated.
    fn add_line(&mut self, line: &str, cutoff: DateTime<Utc>) {
        let Some(event) = parse_line(line) else {
            return;
        };
        if event.timestamp < cutoff {
            return;
        }
        if let Some(key) = &event.key
            && !self.seen_keys.insert(key.clone())
        {
            return;
        }
        self.events.push(event);
    }

    /// Drops old events and rebuilds the key set so memory stays bounded.
    fn purge(&mut self, cutoff: DateTime<Utc>) {
        let before = self.events.len();
        self.events.retain(|e| e.timestamp >= cutoff);
        if self.events.len() != before {
            self.seen_keys = self.events.iter().filter_map(|e| e.key.clone()).collect();
        }
    }
}

/// True when the file's modification time is known and before `cutoff`.
fn is_older_than(meta: &fs::Metadata, cutoff: DateTime<Utc>) -> bool {
    meta.modified()
        .map(|m: SystemTime| DateTime::<Utc>::from(m) < cutoff)
        .unwrap_or(false)
}

/// Collects the `.jsonl` regular files under `dir`, without following
/// symbolic links. Unreadable directories are skipped.
fn discover(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_dir() {
            if depth < MAX_DEPTH {
                discover(&path, depth + 1, out);
            }
        } else if file_type.is_file() && path.extension().is_some_and(|e| e == "jsonl") {
            out.push(path);
        }
    }
}

/// Feeds the complete lines of `path`, from byte `start`, to `on_line`, one
/// at a time. Returns the number of bytes consumed. A trailing line without
/// `\n` is left for a later call.
fn read_lines(path: &Path, start: u64, mut on_line: impl FnMut(&str)) -> u64 {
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
                on_line(&String::from_utf8_lossy(&buf));
            }
            _ => return consumed,
        }
    }
}

/// Midnight of the local day containing `now`.
fn local_midnight(now: DateTime<Utc>) -> DateTime<Utc> {
    let local_date = now.with_timezone(&Local).date_naive();
    Local
        .from_local_datetime(&local_date.and_time(NaiveTime::MIN))
        .earliest()
        .map_or(now, |midnight| midnight.with_timezone(&Utc))
}
