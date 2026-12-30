// SPDX-License-Identifier: GPL-3.0-or-later

//! Codex quota provider tests. Trees are built in temporary directories from
//! synthetic fixtures or generated on the fly; `now` is always injected.

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, TimeZone, Utc};
use collector::codex::{BLOCK_SIZE, CodexProvider, READ_BUDGET, default_home_from, scan_backwards};
use collector::{Provider, ProviderStatus, ProviderUsage, WindowKind};

const MARKER: &str = "SECRET_CONVERSATION_MARKER";

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 9, 30, 0).unwrap()
}

fn fixture(name: &str) -> Vec<u8> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/codex")
        .join(name);
    fs::read(p).unwrap()
}

fn at(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
}

fn set_mtime(path: &Path, t: SystemTime) {
    OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

/// Writes `<home>/sessions/<day>/<name>` and returns its path.
fn put(home: &Path, day: &str, name: &str, content: &[u8]) -> PathBuf {
    let dir = home.join("sessions").join(day);
    fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    fs::write(&p, content).unwrap();
    p
}

fn tc_line(ts: &str, used: f64, resets: u64) -> String {
    format!(
        "{{\"timestamp\":\"{ts}\",\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"rate_limits\":{{\"primary\":{{\"used_percent\":{used},\"window_minutes\":300,\"resets_at\":{resets}}},\"plan_type\":\"plus\"}}}}}}\n"
    )
}

fn usage_of(home: &Path) -> Option<ProviderUsage> {
    match CodexProvider::new(Some(home.to_path_buf())).poll(now()) {
        ProviderStatus::Available(u) => Some(u),
        ProviderStatus::Absent | ProviderStatus::NoQuota { .. } => None,
        ProviderStatus::Disabled => panic!("provider never returns Disabled"),
    }
}

fn single(name: &str) -> ProviderUsage {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "2026/01/01", "rollout-a.jsonl", &fixture(name));
    usage_of(dir.path()).expect("available")
}

fn t(h: u32, m: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, h, m, 0).unwrap()
}

#[test]
fn current_format_two_windows_and_plan() {
    let u = single("current.jsonl");
    assert_eq!(u.plan.as_deref(), Some("plus"));
    assert_eq!(u.windows.len(), 2);
    let (s, w) = (&u.windows[0], &u.windows[1]);
    assert_eq!(s.kind, WindowKind::Session);
    assert_eq!(s.window_minutes, Some(300));
    assert_eq!(s.used_percent, 12.5);
    assert_eq!(s.resets_at, Some(t(10, 0)));
    assert_eq!(s.captured_at, t(9, 0));
    assert!(!s.expired);
    assert_eq!(w.kind, WindowKind::Weekly);
    assert_eq!(w.window_minutes, Some(10080));
    assert_eq!(w.used_percent, 3.0);
}

#[test]
fn v0169_free_plan_has_one_monthly_window() {
    let u = single("v0169_free_monthly.jsonl");
    assert_eq!(u.plan.as_deref(), Some("free"));
    // `secondary` is null: one window only, no empty bar for it.
    assert_eq!(u.windows.len(), 1);
    let w = &u.windows[0];
    // `primary` is a month here: the kind comes from `window_minutes`.
    assert_eq!(w.kind, WindowKind::Monthly);
    assert_eq!(w.window_minutes, Some(43_200));
    assert_eq!(w.label, "30 d");
    assert_eq!(w.used_percent, 0.0);
    assert!(!w.expired);
    assert_eq!(
        w.resets_at,
        Some(Utc.with_ymd_and_hms(2026, 1, 31, 9, 0, 0).unwrap())
    );
    assert_eq!(w.captured_at, t(9, 0));
}

#[test]
fn v0169_paid_plan_has_session_and_week() {
    let u = single("v0169_paid_two_windows.jsonl");
    assert_eq!(u.plan.as_deref(), Some("plus"));
    assert_eq!(u.windows.len(), 2);
    let (s, w) = (&u.windows[0], &u.windows[1]);
    assert_eq!((s.kind, s.window_minutes), (WindowKind::Session, Some(300)));
    assert_eq!(s.label, "5 h");
    assert_eq!(s.used_percent, 37.5);
    assert_eq!(s.resets_at, Some(t(10, 0)));
    assert_eq!(
        (w.kind, w.window_minutes),
        (WindowKind::Weekly, Some(10_080))
    );
    assert_eq!(w.label, "7 d");
    assert_eq!(w.used_percent, 8.0);
}

#[test]
fn kind_follows_the_length_not_the_position() {
    // Week in `primary`, session in `secondary`, then a length that is none
    // of the known ones.
    let dir = tempfile::tempdir().unwrap();
    let line = "{\"timestamp\":\"2026-01-01T09:00:00Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_percent\":1,\"window_minutes\":10080,\"resets_at\":1767776400},\"secondary\":{\"used_percent\":2,\"window_minutes\":300,\"resets_at\":1767261600}}}}\n";
    put(dir.path(), "2026/01/01", "rollout-a.jsonl", line.as_bytes());
    let u = usage_of(dir.path()).unwrap();
    assert_eq!(u.windows[0].kind, WindowKind::Session);
    assert_eq!(u.windows[0].used_percent, 2.0);
    assert_eq!(u.windows[1].kind, WindowKind::Weekly);

    for (minutes, kind, label) in [
        (300, WindowKind::Session, "5 h"),
        (10_080, WindowKind::Weekly, "7 d"),
        (43_200, WindowKind::Monthly, "30 d"),
        (1_440, WindowKind::Other, "1 d"),
        (180, WindowKind::Other, "3 h"),
        (299, WindowKind::Other, "299 min"),
    ] {
        assert_eq!(WindowKind::from_minutes(Some(minutes)), kind);
        assert_eq!(
            collector::provider::window_label(kind, Some(minutes)),
            label
        );
    }
    assert_eq!(WindowKind::from_minutes(None), WindowKind::Other);
}

#[test]
fn legacy_resets_in_seconds() {
    let u = single("legacy.jsonl");
    assert_eq!(u.plan, None);
    assert_eq!(u.windows[0].used_percent, 40.0);
    assert_eq!(u.windows[0].resets_at, Some(t(10, 0)));
    assert_eq!(
        u.windows[1].resets_at,
        Some(Utc.with_ymd_and_hms(2026, 1, 3, 9, 0, 0).unwrap())
    );
}

#[test]
fn resets_at_in_milliseconds_and_string() {
    let u = single("resets_ms.jsonl");
    assert_eq!(u.windows[0].resets_at, Some(t(10, 0)));
    let u = single("resets_string.jsonl");
    assert_eq!(u.windows[0].resets_at, Some(t(10, 0)));
    assert_eq!(u.plan.as_deref(), Some("pro"));
}

#[test]
fn primary_only() {
    let u = single("primary_only.jsonl");
    assert_eq!(u.windows.len(), 1);
    assert_eq!(u.windows[0].kind, WindowKind::Session);
    assert_eq!(u.windows[0].used_percent, 7.0);
}

#[test]
fn null_rate_limits_on_last_line_keeps_earlier_valid_one() {
    let u = single("null_last.jsonl");
    assert_eq!(u.windows[0].used_percent, 12.5);
    assert_eq!(u.windows.len(), 2);
}

#[test]
fn most_recent_token_count_of_file_wins() {
    // current.jsonl holds an older 5 % and a newer 12.5 %, plus a truncated tail.
    let u = single("current.jsonl");
    assert_eq!(u.windows[0].used_percent, 12.5);
}

#[test]
fn truncated_final_line_and_noise_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = tc_line("2026-01-01T09:00:00Z", 11.0, 1767261600).into_bytes();
    c.extend_from_slice(b"garbage\n\n{\"type\":\"event_msg\"}\n{\"timestamp\":\"x\",\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_perc");
    put(dir.path(), "2026/01/01", "rollout-a.jsonl", &c);
    assert_eq!(usage_of(dir.path()).unwrap().windows[0].used_percent, 11.0);
}

#[test]
fn expired_window_resets_to_zero_while_other_stays() {
    let u = single("expired.jsonl");
    let s = &u.windows[0];
    assert!(s.expired);
    assert_eq!(s.used_percent, 0.0);
    assert_eq!(s.resets_at, None);
    let w = &u.windows[1];
    assert!(!w.expired);
    assert_eq!(w.used_percent, 30.0);
}

#[test]
fn same_kind_second_window_becomes_other() {
    let dir = tempfile::tempdir().unwrap();
    let line = "{\"timestamp\":\"2026-01-01T09:00:00Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_percent\":1,\"window_minutes\":300,\"resets_at\":1767261600},\"secondary\":{\"used_percent\":2,\"window_minutes\":60,\"resets_at\":1767261600}}}}\n";
    put(dir.path(), "2026/01/01", "rollout-a.jsonl", line.as_bytes());
    let u = usage_of(dir.path()).unwrap();
    // Sorted shortest first: the 60 min window (Other) comes before the 5 h one.
    assert_eq!(u.windows[0].window_minutes, Some(60));
    assert_eq!(u.windows[0].kind, WindowKind::Other);
    assert_eq!(u.windows[1].kind, WindowKind::Session);
}

#[test]
fn unknown_durations_follow_primary_then_secondary() {
    let dir = tempfile::tempdir().unwrap();
    let line = "{\"timestamp\":\"2026-01-01T09:00:00Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_percent\":1.5},\"secondary\":{\"used_percent\":2,\"window_minutes\":null}}}}\n";
    put(dir.path(), "2026/01/01", "rollout-a.jsonl", line.as_bytes());
    let u = usage_of(dir.path()).unwrap();
    // Without a length, the position says nothing about the kind.
    assert_eq!(u.windows[0].kind, WindowKind::Other);
    assert_eq!(u.windows[0].used_percent, 1.5);
    assert_eq!(u.windows[1].kind, WindowKind::Other);
    assert_eq!(u.windows[1].used_percent, 2.0);
    assert_eq!(u.windows[0].resets_at, None);
}

#[test]
fn absent_cases() {
    assert_eq!(CodexProvider::new(None).poll(now()), ProviderStatus::Absent);
    let dir = tempfile::tempdir().unwrap();
    assert!(usage_of(&dir.path().join("missing")).is_none());
    assert!(usage_of(dir.path()).is_none());
    fs::create_dir_all(dir.path().join("sessions")).unwrap();
    assert!(usage_of(dir.path()).is_none());
    // Archived sessions are ignored.
    put(
        dir.path(),
        "../archived_sessions/2026/01/01",
        "rollout-a.jsonl",
        &fixture("current.jsonl"),
    );
    assert!(usage_of(dir.path()).is_none());
}

#[test]
fn default_home_precedence() {
    let o = |s: &str| Some(s.into());
    assert_eq!(
        default_home_from(o("/c"), o("/h")),
        Some(PathBuf::from("/c"))
    );
    assert_eq!(
        default_home_from(o(""), o("/h")),
        Some(PathBuf::from("/h/.codex"))
    );
    assert_eq!(
        default_home_from(None, o("/h")),
        Some(PathBuf::from("/h/.codex"))
    );
    assert_eq!(default_home_from(None, o("")), None);
    assert_eq!(default_home_from(None, None), None);
}

#[test]
fn newest_mtime_wins_even_in_older_day_directory() {
    let dir = tempfile::tempdir().unwrap();
    let new_day = put(
        dir.path(),
        "2026/01/02",
        "rollout-b.jsonl",
        tc_line("2026-01-01T08:00:00Z", 10.0, 1767261600).as_bytes(),
    );
    let old_day = put(
        dir.path(),
        "2026/01/01",
        "rollout-a.jsonl",
        tc_line("2026-01-01T09:00:00Z", 20.0, 1767261600).as_bytes(),
    );
    set_mtime(&new_day, at(1_000));
    set_mtime(&old_day, at(2_000));
    assert_eq!(usage_of(dir.path()).unwrap().windows[0].used_percent, 20.0);
}

#[test]
fn falls_back_on_next_file_when_newest_has_no_quota() {
    let dir = tempfile::tempdir().unwrap();
    let newest = put(
        dir.path(),
        "2026/01/02",
        "rollout-b.jsonl",
        b"{\"type\":\"session_meta\"}\n",
    );
    let older = put(
        dir.path(),
        "2026/01/01",
        "rollout-a.jsonl",
        tc_line("2026-01-01T09:00:00Z", 20.0, 1767261600).as_bytes(),
    );
    set_mtime(&newest, at(2_000));
    set_mtime(&older, at(1_000));
    assert_eq!(usage_of(dir.path()).unwrap().windows[0].used_percent, 20.0);
}

fn zst(data: &str) -> Vec<u8> {
    ruzstd::encoding::compress_to_vec(data.as_bytes(), ruzstd::encoding::CompressionLevel::Fastest)
}

#[test]
fn jsonl_takes_priority_over_zst() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "2026/01/01",
        "rollout-a.jsonl",
        tc_line("2026-01-01T09:00:00Z", 20.0, 1767261600).as_bytes(),
    );
    put(
        dir.path(),
        "2026/01/01",
        "rollout-a.jsonl.zst",
        &zst(&tc_line("2026-01-01T09:00:00Z", 77.0, 1767261600)),
    );
    assert_eq!(usage_of(dir.path()).unwrap().windows[0].used_percent, 20.0);
}

#[test]
fn zst_alone_is_read_and_keeps_last_valid_line() {
    let dir = tempfile::tempdir().unwrap();
    let data = format!(
        "{}garbage\n{}{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"rate_limits\":null}}}}\n",
        tc_line("2026-01-01T08:00:00Z", 5.0, 1767261600),
        tc_line("2026-01-01T09:00:00Z", 33.0, 1767261600),
    );
    put(dir.path(), "2026/01/01", "rollout-a.jsonl.zst", &zst(&data));
    let u = usage_of(dir.path()).unwrap();
    assert_eq!(u.windows[0].used_percent, 33.0);
    assert_eq!(u.plan.as_deref(), Some("plus"));
}

#[test]
fn zst_used_only_when_no_jsonl_has_quota() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "2026/01/02", "rollout-b.jsonl", b"nothing\n");
    put(
        dir.path(),
        "2026/01/01",
        "rollout-a.jsonl.zst",
        &zst(&tc_line("2026-01-01T09:00:00Z", 44.0, 1767261600)),
    );
    assert_eq!(usage_of(dir.path()).unwrap().windows[0].used_percent, 44.0);
}

#[test]
fn cache_avoids_rereads_and_follows_growth() {
    let dir = tempfile::tempdir().unwrap();
    let p = put(
        dir.path(),
        "2026/01/01",
        "rollout-a.jsonl",
        tc_line("2026-01-01T09:00:00Z", 10.0, 1767261600).as_bytes(),
    );
    let mut prov = CodexProvider::new(Some(dir.path().to_path_buf()));
    let used = |s: ProviderStatus| match s {
        ProviderStatus::Available(u) => u.windows[0].used_percent,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(used(prov.poll(now())), 10.0);
    let first = prov.bytes_read();
    assert!(first > 0);
    assert_eq!(used(prov.poll(now())), 10.0);
    assert_eq!(prov.bytes_read(), first, "unchanged file must not be read");

    let append = |s: &str, mtime: u64| {
        let mut f = OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(s.as_bytes()).unwrap();
        f.set_modified(at(mtime)).unwrap();
    };
    append(&tc_line("2026-01-01T09:10:00Z", 25.0, 1767261600), 5_000);
    assert_eq!(used(prov.poll(now())), 25.0);
    let after_growth = prov.bytes_read();
    assert!(after_growth - first < 1000, "only the new bytes are read");

    append("{\"type\":\"response_item\"}\n", 6_000);
    assert_eq!(
        used(prov.poll(now())),
        25.0,
        "no new quota keeps the old value"
    );
    // Expiry is recomputed at each poll from the cached raw value.
    let later = Utc.with_ymd_and_hms(2026, 1, 1, 11, 0, 0).unwrap();
    match prov.poll(later) {
        ProviderStatus::Available(u) => assert!(u.windows[0].expired),
        other => panic!("unexpected {other:?}"),
    }

    // A truncated file is re-read from scratch.
    fs::write(&p, tc_line("2026-01-01T09:20:00Z", 3.0, 1767261600)).unwrap();
    set_mtime(&p, at(7_000));
    assert_eq!(used(prov.poll(now())), 3.0);
}

struct Counting<R> {
    inner: R,
    bytes: u64,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes += n as u64;
        Ok(n)
    }
}

impl<R: Seek> Seek for Counting<R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

fn filler_line() -> Vec<u8> {
    let mut l = vec![b'x'; 1023];
    l.push(b'\n');
    l
}

fn write_filler(w: &mut impl Write, bytes: usize) {
    let l = filler_line();
    for _ in 0..bytes / l.len() {
        w.write_all(&l).unwrap();
    }
}

#[test]
fn huge_file_is_scanned_from_the_end_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions/2026/01/01/rollout-big.jsonl");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    {
        let mut w = BufWriter::new(File::create(&path).unwrap());
        // Decoy at the very start.
        w.write_all(tc_line("2026-01-01T08:00:00Z", 99.0, 1767261600).as_bytes())
            .unwrap();
        let mut big = vec![b'y'; 3 * 1024 * 1024];
        big.push(b'\n');
        for _ in 0..4 {
            write_filler(&mut w, 50 * 1024 * 1024);
            w.write_all(&big).unwrap();
        }
        w.write_all(tc_line("2026-01-01T09:00:00Z", 42.0, 1767261600).as_bytes())
            .unwrap();
        write_filler(&mut w, 1024 * 1024);
        w.flush().unwrap();
    }
    let len = fs::metadata(&path).unwrap().len();
    assert!(len >= 200 * 1024 * 1024);

    let mut reader = Counting {
        inner: File::open(&path).unwrap(),
        bytes: 0,
    };
    let scan = scan_backwards(&mut reader, len, 0, now());
    assert_eq!(scan.snapshot.unwrap().primary.unwrap().used_percent, 42.0);
    assert!(
        reader.bytes < 4 * 1024 * 1024,
        "read {} bytes",
        reader.bytes
    );

    let mut prov = CodexProvider::new(Some(dir.path().to_path_buf()));
    match prov.poll(now()) {
        ProviderStatus::Available(u) => assert_eq!(u.windows[0].used_percent, 42.0),
        other => panic!("unexpected {other:?}"),
    }
    assert!(prov.bytes_read() < 4 * 1024 * 1024);
}

#[test]
fn oversized_final_line_stops_at_the_budget() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions/2026/01/01/rollout-big.jsonl");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    {
        let mut w = BufWriter::new(File::create(&path).unwrap());
        w.write_all(tc_line("2026-01-01T08:00:00Z", 99.0, 1767261600).as_bytes())
            .unwrap();
        let chunk = vec![b'z'; 1024 * 1024];
        for _ in 0..40 {
            w.write_all(&chunk).unwrap();
        }
        w.write_all(b"\n").unwrap();
        w.flush().unwrap();
    }
    let len = fs::metadata(&path).unwrap().len();
    let mut reader = Counting {
        inner: File::open(&path).unwrap(),
        bytes: 0,
    };
    let scan = scan_backwards(&mut reader, len, 0, now());
    assert!(scan.snapshot.is_none());
    assert!(
        reader.bytes <= READ_BUDGET + BLOCK_SIZE as u64,
        "read {}",
        reader.bytes
    );

    let mut prov = CodexProvider::new(Some(dir.path().to_path_buf()));
    assert_eq!(prov.poll(now()), ProviderStatus::Absent);
    assert!(prov.bytes_read() <= READ_BUDGET + BLOCK_SIZE as u64);
}

#[test]
fn conversation_text_never_reaches_the_output() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "2026/01/01",
        "rollout-a.jsonl",
        &fixture("current.jsonl"),
    );
    put(
        dir.path(),
        "2026/01/01",
        "rollout-b.jsonl.zst",
        &zst(&String::from_utf8(fixture("current.jsonl")).unwrap()),
    );
    assert!(
        String::from_utf8(fixture("current.jsonl"))
            .unwrap()
            .contains(MARKER)
    );
    let status = CodexProvider::new(Some(dir.path().to_path_buf())).poll(now());
    assert!(matches!(status, ProviderStatus::Available(_)));
    assert!(!format!("{status:?}").contains(MARKER));
    assert!(!serde_json::to_string(&status).unwrap().contains(MARKER));
    // Same for a zst-only tree.
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "2026/01/01",
        "rollout-b.jsonl.zst",
        &zst(&String::from_utf8(fixture("current.jsonl")).unwrap()),
    );
    let status = CodexProvider::new(Some(dir.path().to_path_buf())).poll(now());
    assert!(matches!(status, ProviderStatus::Available(_)));
    assert!(!serde_json::to_string(&status).unwrap().contains(MARKER));
}

// Account types that could not be observed: fixtures built from the public
// documentation ("synthétique, d'après la doc, non observé").

fn status_of(name: &str) -> ProviderStatus {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "2026/01/01", "rollout-a.jsonl", &fixture(name));
    CodexProvider::new(Some(dir.path().to_path_buf())).poll(now())
}

#[test]
fn unobserved_paid_plan_gives_session_and_week() {
    let u = single("synthetic_from_docs_unobserved_codex_plus.jsonl");
    assert_eq!(u.plan.as_deref(), Some("plus"));
    assert_eq!(u.windows.len(), 2);
    let (s, w) = (&u.windows[0], &u.windows[1]);
    assert_eq!((s.kind, s.used_percent), (WindowKind::Session, 18.0));
    assert_eq!(s.window_minutes, Some(300));
    assert_eq!((w.kind, w.used_percent), (WindowKind::Weekly, 6.0));
    assert_eq!(w.window_minutes, Some(10_080));
    assert!(!s.expired && !w.expired);
}

#[test]
fn unobserved_api_key_has_no_quota_and_no_window() {
    // Not an error, not "absent", and above all not a window at 0 %.
    assert_eq!(
        status_of("synthetic_from_docs_unobserved_codex_api_key_plan_api.jsonl"),
        ProviderStatus::NoQuota {
            plan: Some("api".to_string())
        }
    );
    for name in [
        "synthetic_from_docs_unobserved_codex_api_key_null_rate_limits.jsonl",
        "synthetic_from_docs_unobserved_codex_api_key_no_rate_limits.jsonl",
    ] {
        assert_eq!(
            status_of(name),
            ProviderStatus::NoQuota { plan: None },
            "{name}"
        );
    }
}

#[test]
fn no_quota_needs_a_token_count_event() {
    // A session without any `token_count` event says nothing: absent.
    let dir = tempfile::tempdir().unwrap();
    let line = "{\"timestamp\":\"2026-01-01T09:00:00Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"task_started\"}}\n";
    put(dir.path(), "2026/01/01", "rollout-a.jsonl", line.as_bytes());
    assert_eq!(
        CodexProvider::new(Some(dir.path().to_path_buf())).poll(now()),
        ProviderStatus::Absent
    );
}

#[test]
fn a_quota_in_an_older_file_wins_over_no_quota() {
    let dir = tempfile::tempdir().unwrap();
    let old = put(
        dir.path(),
        "2026/01/01",
        "rollout-old.jsonl",
        tc_line("2026-01-01T08:00:00Z", 30.0, 1767261600).as_bytes(),
    );
    let new = put(
        dir.path(),
        "2026/01/01",
        "rollout-new.jsonl",
        &fixture("synthetic_from_docs_unobserved_codex_api_key_null_rate_limits.jsonl"),
    );
    set_mtime(&old, at(1_000));
    set_mtime(&new, at(2_000));
    assert_eq!(usage_of(dir.path()).unwrap().windows[0].used_percent, 30.0);
}

#[test]
fn no_quota_survives_the_cache_and_file_growth() {
    let dir = tempfile::tempdir().unwrap();
    let path = put(
        dir.path(),
        "2026/01/01",
        "rollout-a.jsonl",
        &fixture("synthetic_from_docs_unobserved_codex_api_key_plan_api.jsonl"),
    );
    let mut provider = CodexProvider::new(Some(dir.path().to_path_buf()));
    let api = ProviderStatus::NoQuota {
        plan: Some("api".to_string()),
    };
    assert_eq!(provider.poll(now()), api);
    assert_eq!(provider.poll(now()), api);
    // A line that is not a `token_count` is appended: still no quota.
    let mut file = OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(b"{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_complete\"}}\n")
        .unwrap();
    drop(file);
    assert_eq!(provider.poll(now()), api);
}

#[test]
fn unobserved_unknown_fields_are_ignored() {
    let u = single("synthetic_from_docs_unobserved_codex_unknown_fields.jsonl");
    assert_eq!(u.plan.as_deref(), Some("plus"));
    assert_eq!(u.windows.len(), 2);
    assert_eq!(u.windows[0].used_percent, 18.0);
    assert_eq!(u.windows[1].used_percent, 6.0);
}
