// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;

use chrono::{DateTime, Duration, TimeZone, Utc};
use collector::model::RateLimits;
use collector::rate_limits::{parse, read};

const NOW_TS: i64 = 1_768_478_400;

fn now() -> DateTime<Utc> {
    Utc.timestamp_opt(NOW_TS, 0).unwrap()
}

fn ts(secs: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(secs, 0).unwrap()
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/rate_limits")
        .join(name)
}

fn load(name: &str) -> String {
    std::fs::read_to_string(fixture_path(name)).unwrap()
}

fn parse_fixture(name: &str) -> RateLimits {
    parse(&load(name), now())
}

#[track_caller]
fn check(w: &Option<collector::model::RateLimitWindow>, pct: f32, reset: i64, cap: i64) {
    let w = w.as_ref().expect("window expected");
    assert_eq!(w.used_percent, pct);
    assert_eq!(w.resets_at, ts(reset));
    assert_eq!(w.captured_at, ts(cap));
}

const CAP: i64 = NOW_TS - 120;

#[test]
fn reference_instant_is_correct() {
    let expected = Utc.with_ymd_and_hms(2026, 1, 15, 12, 0, 0).unwrap();
    assert_eq!(expected.timestamp(), NOW_TS);
}

#[test]
fn both() {
    let r = parse_fixture("both.json");
    check(&r.five_hour, 72.5, NOW_TS + 3600, CAP);
    check(&r.seven_day, 25.0, NOW_TS + 3 * 86400, CAP);
}

#[test]
fn five_hour_expired() {
    let r = parse_fixture("five_hour_expired.json");
    assert!(r.five_hour.is_none());
    check(&r.seven_day, 25.0, NOW_TS + 3 * 86400, CAP);
}

#[test]
fn only_seven_day() {
    let r = parse_fixture("only_seven_day.json");
    assert!(r.five_hour.is_none());
    check(&r.seven_day, 25.0, NOW_TS + 3 * 86400, CAP);
}

#[test]
fn null_window() {
    let r = parse_fixture("null_window.json");
    assert!(r.five_hour.is_none());
    check(&r.seven_day, 25.0, NOW_TS + 3 * 86400, CAP);
}

#[test]
fn empty() {
    assert!(parse_fixture("empty.json").is_empty());
}

#[test]
fn invalid_window() {
    let r = parse_fixture("invalid_window.json");
    assert!(r.five_hour.is_none());
    check(&r.seven_day, 25.0, NOW_TS + 3 * 86400, CAP);
}

#[test]
fn missing_captured_at() {
    let r = parse_fixture("missing_captured_at.json");
    assert!(r.five_hour.is_none());
    check(&r.seven_day, 25.0, NOW_TS + 3 * 86400, CAP);
}

#[test]
fn out_of_range() {
    let r = parse_fixture("out_of_range.json");
    check(&r.five_hour, 100.0, NOW_TS + 3600, CAP);
    check(&r.seven_day, 0.0, NOW_TS + 3 * 86400, CAP);
}

#[test]
fn float_timestamps() {
    let r = parse_fixture("float_timestamps.json");
    check(&r.five_hour, 40.5, NOW_TS + 3600, CAP);
    check(&r.seven_day, 10.0, NOW_TS + 3 * 86400, CAP);
}

#[test]
fn unknown_fields() {
    let r = parse_fixture("unknown_fields.json");
    check(&r.five_hour, 72.5, NOW_TS + 3600, CAP);
    check(&r.seven_day, 25.0, NOW_TS + 3 * 86400, CAP);
}

#[test]
fn future_version() {
    assert!(parse_fixture("future_version.json").is_empty());
}

#[test]
fn malformed() {
    assert!(parse_fixture("malformed.json").is_empty());
}

#[test]
fn stale() {
    let r = parse_fixture("stale.json");
    let five = r.five_hour.as_ref().unwrap();
    check(&r.five_hour, 60.0, NOW_TS + 3600, NOW_TS - 3 * 3600);
    check(&r.seven_day, 30.0, NOW_TS + 3 * 86400, NOW_TS - 3 * 3600);
    assert_eq!(five.age(now()), Duration::hours(3));
}

#[test]
fn reset_exactly_now_is_expired() {
    let r = parse(&load("both.json"), ts(NOW_TS + 3600));
    assert!(r.five_hour.is_none());
    assert!(r.seven_day.is_some());
}

#[test]
fn everything_expired() {
    let r = parse(&load("both.json"), now() + Duration::days(10));
    assert!(r.five_hour.is_none() && r.seven_day.is_none());
    assert!(r.is_empty());
}

#[test]
fn future_capture_has_zero_age() {
    let r = parse(&load("both.json"), ts(NOW_TS - 3600));
    let five = r.five_hour.unwrap();
    assert_eq!(five.age(ts(NOW_TS - 3600)), Duration::zero());
}

#[test]
fn read_fixture() {
    let r = collector::rate_limits::read(&fixture_path("both.json"), now());
    check(&r.five_hour, 72.5, NOW_TS + 3600, CAP);
}

#[test]
fn read_missing_path() {
    assert!(read(&fixture_path("does_not_exist.json"), now()).is_empty());
}

#[test]
fn read_directory() {
    assert!(read(&fixture_path(""), now()).is_empty());
}

#[test]
fn read_oversized_file() {
    let dir = std::env::temp_dir().join(format!("rate_limits_test_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("big.json");
    let mut content = load("both.json");
    content.push_str(&" ".repeat(70 * 1024));
    std::fs::write(&file, content).unwrap();
    let r = read(&file, now());
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(r.is_empty());
}

#[test]
fn read_non_utf8() {
    let dir = std::env::temp_dir().join(format!("rate_limits_utf8_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("bad.json");
    std::fs::write(&file, [0xff, 0xfe, 0x7b]).unwrap();
    let r = read(&file, now());
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(r.is_empty());
}

#[test]
fn parse_non_object_roots() {
    for input in ["", "[]", "null", "42", "\"x\""] {
        assert!(parse(input, now()).is_empty(), "input {input:?}");
    }
}
