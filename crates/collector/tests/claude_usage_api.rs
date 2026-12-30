// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, TimeZone, Utc};
use collector::rate_limits::ClaudeProvider;
use collector::{Provider, ProviderStatus, QuotaWindow, WindowKind};

const NOW_TS: i64 = 1_768_478_400;

fn now() -> DateTime<Utc> {
    Utc.timestamp_opt(NOW_TS, 0).unwrap()
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/rate_limits")
        .join(name)
}

/// Copies a fixture into `dir` and sets its mtime to `NOW_TS + offset`.
fn api_copy(dir: &Path, name: &str, offset: i64) -> PathBuf {
    let dest = dir.join("claude-usage-api.json");
    std::fs::copy(fixture(name), &dest).unwrap();
    let mtime = SystemTime::UNIX_EPOCH + Duration::from_secs((NOW_TS + offset) as u64);
    std::fs::File::options()
        .write(true)
        .open(&dest)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    dest
}

/// Status line cache with both windows captured at `NOW_TS + offset`.
fn status_line(dir: &Path, offset: i64) -> PathBuf {
    let dest = dir.join("rate_limits.json");
    let cap = NOW_TS + offset;
    std::fs::write(
        &dest,
        format!(
            r#"{{"version":1,
"five_hour":{{"used_percentage":70,"resets_at":{r5},"captured_at":{cap}}},
"seven_day":{{"used_percentage":25,"resets_at":{r7},"captured_at":{cap}}}}}"#,
            r5 = NOW_TS + 3600,
            r7 = NOW_TS + 86_400
        ),
    )
    .unwrap();
    dest
}

fn windows(cache: Option<PathBuf>, api: Option<PathBuf>) -> Vec<QuotaWindow> {
    match ClaudeProvider::new(cache, api).poll(now()) {
        ProviderStatus::Available(usage) => {
            assert_eq!(usage.plan, None);
            usage.windows
        }
        other => panic!("expected available, got {other:?}"),
    }
}

fn is_absent(cache: Option<PathBuf>, api: Option<PathBuf>) -> bool {
    matches!(
        ClaudeProvider::new(cache, api).poll(now()),
        ProviderStatus::Absent
    )
}

fn ts(secs: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(secs, 0).unwrap()
}

#[test]
fn api_alone_gives_two_windows() {
    let dir = tempfile::tempdir().unwrap();
    let api = api_copy(dir.path(), "usage_api_both.json", -60);
    let w = windows(None, Some(api));
    assert_eq!(w.len(), 2);
    assert_eq!(w[0].kind, WindowKind::Session);
    assert_eq!(w[0].window_minutes, Some(300));
    assert_eq!(w[0].used_percent, 33.0);
    assert_eq!(
        w[0].resets_at,
        Some(
            DateTime::parse_from_rfc3339("2026-01-15T14:30:00.719582+00:00")
                .unwrap()
                .with_timezone(&Utc)
        )
    );
    assert_eq!(w[0].captured_at, ts(NOW_TS - 60));
    assert!(!w[0].expired);
    assert_eq!(w[1].kind, WindowKind::Weekly);
    assert_eq!(w[1].window_minutes, Some(10_080));
    assert_eq!(w[1].used_percent, 42.5);
    assert_eq!(w[1].resets_at, Some(ts(1_768_737_600)));
    assert_eq!(w[1].captured_at, ts(NOW_TS - 60));
}

#[test]
fn api_null_reset_keeps_window_not_expired() {
    let dir = tempfile::tempdir().unwrap();
    let api = api_copy(dir.path(), "usage_api_null_reset.json", 0);
    let w = windows(None, Some(api));
    assert_eq!(w.len(), 2);
    for (win, pct) in w.iter().zip([10.0, 20.0]) {
        assert_eq!(win.resets_at, None);
        assert!(!win.expired);
        assert_eq!(win.used_percent, pct);
    }
}

#[test]
fn api_invalid_windows_are_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let api = api_copy(dir.path(), "usage_api_bad.json", 0);
    assert!(is_absent(None, Some(api)));

    let api = api_copy(dir.path(), "usage_api_one_bad.json", 0);
    let w = windows(None, Some(api));
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].kind, WindowKind::Weekly);
}

#[test]
fn api_invalid_json_or_root_is_unusable() {
    let dir = tempfile::tempdir().unwrap();
    let api = dir.path().join("claude-usage-api.json");
    for content in ["{not json", "[1, 2]", "null", "", "{}"] {
        std::fs::write(&api, content).unwrap();
        assert!(is_absent(None, Some(api.clone())), "{content:?}");
    }
    assert!(is_absent(None, Some(dir.path().join("missing.json"))));
}

#[test]
fn api_newer_than_status_line_wins() {
    let dir = tempfile::tempdir().unwrap();
    let cache = status_line(dir.path(), -120);
    let api = api_copy(dir.path(), "usage_api_both.json", -60);
    let w = windows(Some(cache), Some(api));
    assert_eq!(w.len(), 2);
    assert_eq!(w[0].used_percent, 33.0);
    assert_eq!(w[1].used_percent, 42.5);
}

#[test]
fn status_line_newer_than_api_wins() {
    let dir = tempfile::tempdir().unwrap();
    let cache = status_line(dir.path(), -60);
    let api = api_copy(dir.path(), "usage_api_both.json", -120);
    let w = windows(Some(cache), Some(api));
    assert_eq!(w[0].used_percent, 70.0);
    assert_eq!(w[1].used_percent, 25.0);
}

#[test]
fn equal_freshness_prefers_status_line() {
    let dir = tempfile::tempdir().unwrap();
    let cache = status_line(dir.path(), -60);
    let api = api_copy(dir.path(), "usage_api_both.json", -60);
    let w = windows(Some(cache), Some(api));
    assert_eq!(w[0].used_percent, 70.0);
}

#[test]
fn window_missing_from_the_newer_source_comes_from_the_other() {
    // The newer API file has only the weekly window: the five hour window
    // still comes from the status line.
    let dir = tempfile::tempdir().unwrap();
    let cache = status_line(dir.path(), -120);
    let api = api_copy(dir.path(), "usage_api_one_bad.json", -60);
    let w = windows(Some(cache), Some(api));
    assert_eq!(w.len(), 2);
    assert_eq!(w[0].kind, WindowKind::Session);
    assert_eq!(w[0].used_percent, 70.0);
    assert_eq!(w[0].captured_at, ts(NOW_TS - 120));
    assert_eq!(w[1].kind, WindowKind::Weekly);
    assert_eq!(w[1].used_percent, 42.0);
    assert_eq!(w[1].captured_at, ts(NOW_TS - 60));
}

#[test]
fn each_window_comes_from_its_latest_capture() {
    // Status line: fresh five hour window, weekly window kept from the day
    // before (the script only replaces it with a higher figure). The API
    // file sits in between: weekly from the API, five hour from the status
    // line.
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("rate_limits.json");
    std::fs::write(
        &cache,
        format!(
            r#"{{"version":1,
"five_hour":{{"used_percentage":70,"resets_at":{r5},"captured_at":{fresh}}},
"seven_day":{{"used_percentage":25,"resets_at":{r7},"captured_at":{old}}}}}"#,
            r5 = NOW_TS + 3600,
            r7 = NOW_TS + 86_400,
            fresh = NOW_TS - 10,
            old = NOW_TS - 86_000,
        ),
    )
    .unwrap();
    let api = api_copy(dir.path(), "usage_api_both.json", -60);
    let w = windows(Some(cache), Some(api));
    assert_eq!(w.len(), 2);
    assert_eq!(w[0].used_percent, 70.0);
    assert_eq!(w[0].captured_at, ts(NOW_TS - 10));
    assert_eq!(w[1].captured_at, ts(NOW_TS - 60));
    assert_ne!(w[1].used_percent, 25.0);
}

#[test]
fn unusable_newer_api_falls_back_on_status_line() {
    let dir = tempfile::tempdir().unwrap();
    let cache = status_line(dir.path(), -120);
    let api = api_copy(dir.path(), "usage_api_bad.json", 0);
    let w = windows(Some(cache), Some(api));
    assert_eq!(w[0].used_percent, 70.0);
}

#[test]
fn status_line_with_missing_api_file_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let cache = status_line(dir.path(), -60);
    let w = windows(Some(cache), Some(dir.path().join("nope.json")));
    assert_eq!(w.len(), 2);
    assert_eq!(w[0].used_percent, 70.0);
    assert_eq!(w[0].captured_at, ts(NOW_TS - 60));
}

#[test]
fn expired_api_window_resets_to_zero() {
    let dir = tempfile::tempdir().unwrap();
    let api = api_copy(dir.path(), "usage_api_expired.json", 0);
    let w = windows(None, Some(api));
    assert_eq!(w.len(), 2);
    assert!(w[0].expired);
    assert_eq!(w[0].used_percent, 0.0);
    assert_eq!(w[0].resets_at, None);
    assert!(!w[1].expired);
}
