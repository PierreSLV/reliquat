// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the incremental Claude log tracker, on fixtures and temp dirs.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration as StdDuration, SystemTime};

use chrono::{DateTime, Duration, TimeZone, Utc};
use collector::claude_logs::Tracker;
use collector::model::ClaudeUsage;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("reliquat-test-{}-{}", std::process::id(), label));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn utc(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

fn ts(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S.000Z").to_string()
}

/// Builds one synthetic assistant log line (without trailing newline).
fn line(n: u32, t: DateTime<Utc>, model: &str, tokens: (u64, u64, u64, u64)) -> String {
    format!(
        r#"{{"type":"assistant","uuid":"u{n}","timestamp":"{}","requestId":"req_test_{n}","message":{{"id":"msg_test_{n}","model":"{model}","usage":{{"input_tokens":{},"output_tokens":{},"cache_creation_input_tokens":{},"cache_read_input_tokens":{}}}}}}}"#,
        ts(t),
        tokens.0,
        tokens.1,
        tokens.2,
        tokens.3
    )
}

fn simple(n: u32, t: DateTime<Utc>) -> String {
    line(n, t, "test-model", (1, 1, 1, 1))
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn append(path: &Path, content: &str) {
    let mut f = OpenOptions::new().append(true).open(path).unwrap();
    f.write_all(content.as_bytes()).unwrap();
}

fn count(usage: &ClaudeUsage) -> u32 {
    usage.current.as_ref().map_or(0, |w| w.message_count)
}

fn now() -> DateTime<Utc> {
    utc("2026-01-15T12:00:00Z")
}

fn day() -> DateTime<Utc> {
    utc("2026-01-15T00:00:00Z")
}

fn poll(tracker: &mut Tracker) -> ClaudeUsage {
    tracker.poll_with_day_start(now(), day())
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude/projects")
}

#[test]
fn fixtures_afternoon() {
    let mut tracker = Tracker::new(fixtures());
    let now = Utc.with_ymd_and_hms(2026, 1, 15, 14, 30, 0).unwrap();
    let usage = tracker.poll_with_day_start(now, day());
    assert_eq!(
        (
            usage.today.input,
            usage.today.output,
            usage.today.cache_creation,
            usage.today.cache_read
        ),
        (1618, 829, 1040, 13051)
    );
    assert_eq!(usage.today.total(), 16538);
    let w = usage.current.unwrap();
    assert_eq!(w.start, utc("2026-01-15T14:00:00Z"));
    assert_eq!(w.end, utc("2026-01-15T19:00:00Z"));
    assert_eq!(w.message_count, 1);
    assert_eq!(
        (
            w.tokens.input,
            w.tokens.output,
            w.tokens.cache_creation,
            w.tokens.cache_read
        ),
        (1, 2, 3, 4)
    );
    assert_eq!(w.last_activity, utc("2026-01-15T14:05:00Z"));
    assert_eq!(w.by_model.len(), 1);
    assert!(w.by_model.contains_key("claude-sonnet-5-5"));
}

#[test]
fn fixtures_noon_and_idempotent() {
    let mut tracker = Tracker::new(fixtures());
    let usage = poll(&mut tracker);
    let w = usage.current.clone().unwrap();
    assert_eq!(w.start, utc("2026-01-15T08:00:00Z"));
    assert_eq!(w.end, utc("2026-01-15T13:00:00Z"));
    assert_eq!(w.message_count, 6);
    let t = |c: &collector::TokenCounts| (c.input, c.output, c.cache_creation, c.cache_read);
    assert_eq!(t(&w.tokens), (1617, 827, 1037, 13047));
    assert_eq!(t(&w.by_model["claude-sonnet-5-5"]), (110, 70, 1030, 5040));
    assert_eq!(t(&w.by_model["claude-opus-5-5"]), (507, 257, 7, 8007));
    assert_eq!(t(&w.by_model["claude-haiku-5-5"]), (1000, 500, 0, 0));
    assert_eq!(usage.today, w.tokens);
    assert_eq!(tracker.tracked_files(), 3);
    assert_eq!(poll(&mut tracker), usage);
}

#[test]
fn incremental_append() {
    let dir = TempDir::new("append");
    let file = dir.path().join("p/s.jsonl");
    let t = now() - Duration::hours(1);
    write(&file, &format!("{}\n{}\n", simple(1, t), simple(2, t)));
    let mut tracker = Tracker::new(dir.path().to_path_buf());
    assert_eq!(count(&poll(&mut tracker)), 2);
    append(&file, &format!("{}\n", simple(3, t)));
    assert_eq!(count(&poll(&mut tracker)), 3);
}

#[test]
fn partial_line_is_deferred() {
    let dir = TempDir::new("partial");
    let file = dir.path().join("p/s.jsonl");
    let t = now() - Duration::hours(1);
    let full = simple(1, t);
    let (a, b) = full.split_at(40);
    write(&file, a);
    let mut tracker = Tracker::new(dir.path().to_path_buf());
    assert_eq!(count(&poll(&mut tracker)), 0);
    append(&file, &format!("{b}\n"));
    assert_eq!(count(&poll(&mut tracker)), 1);
    assert_eq!(count(&poll(&mut tracker)), 1);
}

#[test]
fn duplicates_across_files() {
    let dir = TempDir::new("dups");
    let t = now() - Duration::hours(1);
    let l = simple(1, t);
    write(&dir.path().join("p/a.jsonl"), &format!("{l}\n{l}\n{l}\n"));
    write(&dir.path().join("p/b.jsonl"), &format!("{l}\n"));
    let mut tracker = Tracker::new(dir.path().to_path_buf());
    assert_eq!(count(&poll(&mut tracker)), 1);
}

#[test]
fn truncated_file_is_reread() {
    let dir = TempDir::new("trunc");
    let file = dir.path().join("p/s.jsonl");
    let t = now() - Duration::hours(1);
    write(&file, &format!("{}\n{}\n", simple(1, t), simple(2, t)));
    let mut tracker = Tracker::new(dir.path().to_path_buf());
    assert_eq!(count(&poll(&mut tracker)), 2);
    write(&file, &format!("{}\n", simple(3, t)));
    assert_eq!(count(&poll(&mut tracker)), 3);
}

#[test]
fn new_file_between_polls() {
    let dir = TempDir::new("newfile");
    let t = now() - Duration::hours(1);
    write(
        &dir.path().join("p/a.jsonl"),
        &format!("{}\n", simple(1, t)),
    );
    let mut tracker = Tracker::new(dir.path().to_path_buf());
    assert_eq!(count(&poll(&mut tracker)), 1);
    write(
        &dir.path().join("p/b.jsonl"),
        &format!("{}\n", simple(2, t)),
    );
    assert_eq!(count(&poll(&mut tracker)), 2);
    assert_eq!(tracker.tracked_files(), 2);
}

#[test]
fn removed_file_is_dropped() {
    let dir = TempDir::new("removed");
    let t = now() - Duration::hours(1);
    write(
        &dir.path().join("p/a.jsonl"),
        &format!("{}\n", simple(1, t)),
    );
    write(
        &dir.path().join("p/b.jsonl"),
        &format!("{}\n", simple(2, t)),
    );
    let mut tracker = Tracker::new(dir.path().to_path_buf());
    poll(&mut tracker);
    assert_eq!(tracker.tracked_files(), 2);
    fs::remove_file(dir.path().join("p/b.jsonl")).unwrap();
    let usage = poll(&mut tracker);
    assert_eq!(tracker.tracked_files(), 1);
    // Events already read are kept.
    assert_eq!(count(&usage), 2);
}

#[test]
fn old_events_ignored_and_purged() {
    let dir = TempDir::new("retention");
    let file = dir.path().join("p/s.jsonl");
    let old = now() - Duration::hours(49);
    let recent = now() - Duration::hours(1);
    write(
        &file,
        &format!("{}\n{}\n", simple(1, old), simple(2, recent)),
    );
    let mut tracker = Tracker::new(dir.path().to_path_buf());
    assert_eq!(count(&poll(&mut tracker)), 1);
    let later = now() + Duration::days(3);
    let usage = tracker.poll_with_day_start(later, later - Duration::hours(12));
    assert!(usage.current.is_none());
    assert_eq!(usage.today.total(), 0);
}

#[test]
fn old_file_skipped_then_only_new_tail_read() {
    let dir = TempDir::new("oldfile");
    let file = dir.path().join("p/s.jsonl");
    let now = Utc::now();
    let day = now - Duration::hours(24);
    // Recent content in a file whose modification time is old: not read.
    write(&file, &format!("{}\n", simple(1, now - Duration::hours(1))));
    let old = SystemTime::now() - StdDuration::from_secs(72 * 3600);
    File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let mut tracker = Tracker::new(dir.path().to_path_buf());
    assert_eq!(count(&tracker.poll_with_day_start(now, day)), 0);
    assert_eq!(tracker.tracked_files(), 1);
    append(
        &file,
        &format!("{}\n", simple(2, now - Duration::minutes(30))),
    );
    assert_eq!(count(&tracker.poll_with_day_start(now, day)), 1);
}

#[test]
fn extension_and_depth() {
    let dir = TempDir::new("depth");
    let t = now() - Duration::hours(1);
    let l = |n| format!("{}\n", simple(n, t));
    write(&dir.path().join("a.txt"), &l(1));
    write(&dir.path().join("p/s/subagents/agent-x.jsonl"), &l(2));
    // 5 directory levels below the projects dir.
    write(&dir.path().join("a/b/c/d/e/deep.jsonl"), &l(3));
    let mut tracker = Tracker::new(dir.path().to_path_buf());
    assert_eq!(count(&poll(&mut tracker)), 1);
    assert_eq!(tracker.tracked_files(), 1);
}

#[cfg(unix)]
#[test]
fn symlinks_are_not_followed() {
    let outside = TempDir::new("symlink-outside");
    let dir = TempDir::new("symlink");
    let t = now() - Duration::hours(1);
    write(
        &outside.path().join("x.jsonl"),
        &format!("{}\n", simple(1, t)),
    );
    fs::create_dir_all(dir.path().join("p")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("x.jsonl"), dir.path().join("p/l.jsonl"))
        .unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("linkdir")).unwrap();
    let mut tracker = Tracker::new(dir.path().to_path_buf());
    assert_eq!(count(&poll(&mut tracker)), 0);
    assert_eq!(tracker.tracked_files(), 0);
}

#[test]
fn missing_dir_is_empty() {
    let dir = TempDir::new("missing");
    let mut tracker = Tracker::new(dir.path().join("nope"));
    let usage = poll(&mut tracker);
    assert!(usage.current.is_none());
    assert_eq!(usage.today.total(), 0);
}

fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().flatten().collect();
        entries.sort_by_key(|e| e.path());
        for e in entries {
            let p = e.path();
            if p.is_dir() {
                out.push((p.clone(), Vec::new()));
                walk(&p, out);
            } else {
                let data = fs::read(&p).unwrap();
                out.push((p, data));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out
}

#[test]
fn polling_is_read_only() {
    let dir = TempDir::new("readonly");
    let t = now() - Duration::hours(1);
    write(
        &dir.path().join("p/a.jsonl"),
        &format!("{}\n", simple(1, t)),
    );
    write(&dir.path().join("p/s/subagents/b.jsonl"), "garbage\n");
    let before = snapshot(dir.path());
    let mut tracker = Tracker::new(dir.path().to_path_buf());
    poll(&mut tracker);
    poll(&mut tracker);
    assert_eq!(snapshot(dir.path()), before);
}

#[test]
fn window_follows_the_real_session_when_known() {
    let now = Utc.with_ymd_and_hms(2026, 1, 15, 14, 30, 0).unwrap();
    let estimate = Tracker::new(fixtures()).poll_with_day_start(now, day());
    let estimated = estimate.current.clone().expect("estimated window");
    assert!(estimated.estimated);

    // Without reset time: the estimate, unchanged.
    assert_eq!(
        Tracker::new(fixtures()).poll_with(now, day(), None),
        estimate
    );

    // Session ending at 15:10: the window is exactly 10:10-15:10.
    let end = Utc.with_ymd_and_hms(2026, 1, 15, 15, 10, 0).unwrap();
    let usage = Tracker::new(fixtures()).poll_with(now, day(), Some(end));
    assert_eq!(usage.today, estimate.today);
    if let Some(w) = usage.current {
        assert!(!w.estimated);
        assert_eq!(w.end, end);
        assert_eq!(
            w.start,
            Utc.with_ymd_and_hms(2026, 1, 15, 10, 10, 0).unwrap()
        );
        assert!(w.start <= w.last_activity && w.last_activity < w.end);
        let sum: u64 = w.by_model.values().map(|t| t.total()).sum();
        assert_eq!(sum, w.tokens.total());
    }

    // A reset time already past is not a running session: estimate again.
    let past = Utc.with_ymd_and_hms(2026, 1, 15, 14, 0, 0).unwrap();
    assert_eq!(
        Tracker::new(fixtures()).poll_with(now, day(), Some(past)),
        estimate
    );
}
