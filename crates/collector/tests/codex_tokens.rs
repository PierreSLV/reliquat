// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of the Codex per-model token tracker.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration as StdDuration, SystemTime};

use chrono::{DateTime, Duration, TimeZone, Utc};
use collector::TokenCounts;
use collector::codex_tokens::{CodexTokenTracker, UNKNOWN_MODEL};
use tempfile::TempDir;

const PREFIX: &str = "synthetic_from_thin_real_sample_";

fn at(h: u32, m: u32, s: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 15, h, m, s).unwrap()
}

/// 10:00 to 15:00, `now` at 12:00.
fn poll(t: &mut CodexTokenTracker) -> BTreeMap<String, TokenCounts> {
    t.poll(at(12, 0, 0), at(10, 0, 0), at(15, 0, 0))
}

fn counts(input: u64, output: u64, cache_creation: u64, cache_read: u64) -> TokenCounts {
    TokenCounts {
        input,
        output,
        cache_creation,
        cache_read,
    }
}

fn day_dir(home: &Path) -> PathBuf {
    let dir = home.join("sessions/2026/01/15");
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A home holding the given fixtures as `rollout-<n>.jsonl`.
fn home_with(fixtures: &[&str]) -> TempDir {
    let home = tempfile::tempdir().unwrap();
    let day = day_dir(home.path());
    for (i, name) in fixtures.iter().enumerate() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/codex_tokens")
            .join(format!("{PREFIX}{name}.jsonl"));
        fs::copy(src, day.join(format!("rollout-{i}.jsonl"))).unwrap();
    }
    home
}

fn tracker(home: &TempDir) -> CodexTokenTracker {
    CodexTokenTracker::new(home.path().to_path_buf())
}

fn token_count(ts: &str, input: u64, cached: u64, output: u64, cumulative: u64) -> String {
    format!(
        r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"total_tokens":{cumulative}}},"last_token_usage":{{"input_tokens":{input},"cached_input_tokens":{cached},"output_tokens":{output},"total_tokens":{}}}}}}}}}"#,
        input + output
    )
}

fn append(path: &Path, text: &str) {
    let mut f = fs::OpenOptions::new().append(true).open(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

#[test]
fn duplicate_record_is_not_counted() {
    let home = home_with(&["duplicate_record"]);
    let got = poll(&mut tracker(&home));
    // Turn 1: input 1000 - 400 cached = 600, output 200 (reasoning 50 not
    // added), cache_read 400, cache_creation 30.
    // Turn 2: input 500 - 100 = 400, output 100, cache_read 100.
    // Sum: 1000 / 300 / 30 / 500.
    assert_eq!(
        got,
        BTreeMap::from([("model-alpha".into(), counts(1000, 300, 30, 500))])
    );
}

#[test]
fn model_changes_within_a_session() {
    let home = home_with(&["model_switch"]);
    let got = poll(&mut tracker(&home));
    // alpha: input 100, output 50.
    // beta: input (200-50)+(300-100) = 350, output 50, cache_read 150.
    assert_eq!(got["model-alpha"], counts(100, 50, 0, 0));
    assert_eq!(got["model-beta"], counts(350, 50, 0, 150));
    assert_eq!(got.len(), 2);
}

#[test]
fn window_start_included_end_excluded() {
    let home = home_with(&["window_cut"]);
    let got = poll(&mut tracker(&home));
    // 09:59:59.999 before, 10:00:00 in (20/2), 14:59:59.999 in (30/3),
    // 15:00:00 excluded, 16:00 after: input 50, output 5.
    assert_eq!(
        got,
        BTreeMap::from([("model-alpha".into(), counts(50, 5, 0, 0))])
    );
}

#[test]
fn tolerates_garbage_and_missing_fields() {
    let home = home_with(&["tolerant"]);
    let mut t = tracker(&home);
    let got = poll(&mut t);
    // Kept: 10:01 (fallback key, input 100, output 10) and 10:05
    // (input 200 - 50 = 150, output 20, cache_read 50).
    // Ignored: null info, non-JSON, no or bad timestamp, no last usage,
    // truncated last line.
    assert_eq!(
        got,
        BTreeMap::from([("model-alpha".into(), counts(250, 30, 0, 50))])
    );
    // The truncated line is left for later: completing it counts it.
    let file = day_dir(home.path()).join("rollout-0.jsonl");
    append(&file, r#"0,"output_tokens":1}}}}"#);
    append(&file, "\n");
    assert_eq!(poll(&mut t)["model-alpha"], counts(340, 31, 0, 50));
}

#[test]
fn overlapping_files_are_deduplicated() {
    let home = home_with(&["overlap_a", "overlap_b"]);
    let got = poll(&mut tracker(&home));
    // Distinct events: 10:00:05 (100/20), 10:05:05 (200/30), 10:10:05 (300/40).
    assert_eq!(
        got,
        BTreeMap::from([("model-alpha".into(), counts(600, 90, 0, 0))])
    );
}

#[test]
fn no_turn_context_gives_unknown_model() {
    let home = home_with(&["no_context"]);
    let got = poll(&mut tracker(&home));
    // 100 + 50 input, 10 + 5 output.
    assert_eq!(
        got,
        BTreeMap::from([(UNKNOWN_MODEL.into(), counts(150, 15, 0, 0))])
    );
}

#[test]
fn fallback_key_does_not_collide_with_a_cumulative_total() {
    let home = tempfile::tempdir().unwrap();
    let day = day_dir(home.path());
    let ts = "2026-01-15T10:00:00.000Z";
    let with_total = token_count(ts, 100, 0, 50, 150);
    let without_total = format!(
        r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"last_token_usage":{{"input_tokens":10,"output_tokens":5,"total_tokens":150}}}}}}}}"#
    );
    fs::write(
        day.join("rollout-a.jsonl"),
        format!("{with_total}\n{without_total}\n"),
    )
    .unwrap();
    let got = poll(&mut tracker(&home));
    // Same timestamp and same total (150), but one is a real cumulative
    // total and the other a fallback: both counted.
    assert_eq!(got[UNKNOWN_MODEL], counts(110, 55, 0, 0));
}

#[test]
fn cache_write_and_saturating_input() {
    let home = tempfile::tempdir().unwrap();
    let day = day_dir(home.path());
    let line = r#"{"timestamp":"2026-01-15T10:00:00.000Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":10,"cached_input_tokens":25,"cache_write_input_tokens":7,"output_tokens":3,"reasoning_output_tokens":99,"total_tokens":13}}}}"#;
    fs::write(day.join("rollout-a.jsonl"), format!("{line}\n")).unwrap();
    // input 10 - 25 saturates at 0; output 3; creation 7; read 25.
    assert_eq!(
        poll(&mut tracker(&home))[UNKNOWN_MODEL],
        counts(0, 3, 7, 25)
    );
}

#[test]
fn incremental_polls_use_the_remembered_model() {
    let home = tempfile::tempdir().unwrap();
    let file = day_dir(home.path()).join("rollout-a.jsonl");
    fs::write(
        &file,
        format!(
            "{}\n{}\n",
            r#"{"timestamp":"2026-01-15T10:00:00.000Z","type":"turn_context","payload":{"model":"model-beta"}}"#,
            token_count("2026-01-15T10:00:05.000Z", 100, 0, 10, 110)
        ),
    )
    .unwrap();
    let mut t = tracker(&home);
    assert_eq!(poll(&mut t)["model-beta"], counts(100, 10, 0, 0));
    assert_eq!(t.tracked_files(), 1);
    // Only a token_count is appended: it belongs to the turn_context read
    // by the previous poll.
    append(
        &file,
        &token_count("2026-01-15T10:05:00.000Z", 50, 0, 5, 165),
    );
    append(&file, "\n");
    let got = poll(&mut t);
    assert_eq!(
        got,
        BTreeMap::from([("model-beta".into(), counts(150, 15, 0, 0))])
    );
    // A poll without change changes nothing.
    assert_eq!(poll(&mut t), got);
}

#[test]
fn repeated_cumulative_total_is_not_a_new_turn() {
    let home = tempfile::tempdir().unwrap();
    let file = day_dir(home.path()).join("rollout-synthetic.jsonl");
    fs::write(&file, "").unwrap();
    let mut t = tracker(&home);
    for stamp in ["2026-01-15T10:00:00Z", "2026-01-15T10:05:00Z"] {
        append(&file, &format!("{}\n", token_count(stamp, 10, 2, 3, 13)));
        assert_eq!(poll(&mut t).values().next(), Some(&counts(8, 3, 0, 2)));
    }
    assert_eq!(poll(&mut tracker(&home)), poll(&mut t));
}
#[test]
fn shortened_file_is_not_counted_twice() {
    let home = tempfile::tempdir().unwrap();
    let file = day_dir(home.path()).join("rollout-a.jsonl");
    let first = token_count("2026-01-15T10:00:05.000Z", 100, 0, 10, 110);
    let second = token_count("2026-01-15T10:05:05.000Z", 50, 0, 5, 165);
    fs::write(&file, format!("{first}\n{second}\n")).unwrap();
    let mut t = tracker(&home);
    assert_eq!(poll(&mut t)[UNKNOWN_MODEL], counts(150, 15, 0, 0));
    // Rewritten shorter (the third event only): the reader starts over, the
    // third is new, the first two are remembered and not doubled.
    let third = token_count("2026-01-15T10:07:00.000Z", 1, 0, 1, 167);
    fs::write(&file, format!("{third}\n")).unwrap();
    assert!(fs::metadata(&file).unwrap().len() < (first.len() + second.len() + 2) as u64);
    assert_eq!(poll(&mut t)[UNKNOWN_MODEL], counts(151, 16, 0, 0));
    // Rewritten again with the first event: already known, nothing changes.
    fs::write(&file, format!("{first}\n")).unwrap();
    assert_eq!(poll(&mut t)[UNKNOWN_MODEL], counts(151, 16, 0, 0));
}

#[test]
fn empty_file_and_missing_sessions_give_nothing() {
    let home = tempfile::tempdir().unwrap();
    assert!(poll(&mut tracker(&home)).is_empty());
    fs::write(day_dir(home.path()).join("rollout-a.jsonl"), "").unwrap();
    let mut t = tracker(&home);
    assert!(poll(&mut t).is_empty());
    assert_eq!(t.tracked_files(), 1);
}

#[test]
fn old_and_non_jsonl_files_are_ignored() {
    let home = tempfile::tempdir().unwrap();
    let day = day_dir(home.path());
    let line = format!(
        "{}\n",
        token_count("2026-01-15T10:00:05.000Z", 100, 0, 10, 110)
    );
    let old = day.join("rollout-old.jsonl");
    fs::write(&old, &line).unwrap();
    let month_ago = SystemTime::now() - StdDuration::from_secs(30 * 86_400);
    fs::OpenOptions::new()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(month_ago)
        .unwrap();
    fs::write(day.join("rollout-z.jsonl.zst"), &line).unwrap();
    fs::write(day.join("notes.txt"), &line).unwrap();
    // `now` is real time here: the old file is outside the retention.
    let mut t = tracker(&home);
    let now = Utc::now();
    assert!(t.poll(now, now - Duration::hours(5), now).is_empty());
    assert_eq!(t.tracked_files(), 0);
}

#[test]
fn events_older_than_retention_are_dropped() {
    let home = tempfile::tempdir().unwrap();
    let file = day_dir(home.path()).join("rollout-a.jsonl");
    fs::write(
        &file,
        format!(
            "{}\n",
            token_count("2026-01-15T10:00:05.000Z", 100, 0, 10, 110)
        ),
    )
    .unwrap();
    let mut t = tracker(&home);
    assert!(!poll(&mut t).is_empty());
    // 30 h later the event is past the 24 h retention.
    let now = at(10, 0, 5) + Duration::hours(30);
    assert!(t.poll(now, at(10, 0, 0), at(15, 0, 0)).is_empty());
}
