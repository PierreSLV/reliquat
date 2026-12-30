// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone, Utc};
use collector::rate_limits::{self, ClaudeProvider};
use collector::{
    Collector, Config, DataSource, Provider, ProviderId, ProviderStatus, ProvidersConfig,
    WindowKind,
};

const NOW_TS: i64 = 1_768_478_400;

fn now() -> DateTime<Utc> {
    Utc.timestamp_opt(NOW_TS, 0).unwrap()
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/rate_limits")
        .join(name)
}

fn poll(file: PathBuf) -> ProviderStatus {
    ClaudeProvider::new(Some(file), None).poll(now())
}

#[test]
fn claude_two_windows() {
    let mut p = ClaudeProvider::new(Some(fixture("both.json")), None);
    assert_eq!(p.id(), ProviderId::Claude);
    assert_eq!(p.source(), DataSource::Local);
    let ProviderStatus::Available(usage) = p.poll(now()) else {
        panic!("expected available");
    };
    assert_eq!(usage.plan, None);
    assert_eq!(usage.windows.len(), 2);
    let (s, w) = (&usage.windows[0], &usage.windows[1]);
    assert_eq!(s.kind, WindowKind::Session);
    assert_eq!(s.label, "5 h");
    assert_eq!(s.window_minutes, Some(300));
    assert_eq!(s.used_percent, 72.5);
    assert!(!s.expired);
    assert_eq!(
        s.resets_at,
        Some(Utc.timestamp_opt(1_768_482_000, 0).unwrap())
    );
    assert_eq!(w.kind, WindowKind::Weekly);
    assert_eq!(w.label, "7 d");
    assert_eq!(w.window_minutes, Some(10_080));
    assert_eq!(w.used_percent, 25.0);
}

#[test]
fn claude_expired_window_resets_to_zero() {
    let file = fixture("five_hour_expired.json");
    assert!(rate_limits::read(&file, now()).five_hour.is_none());
    let ProviderStatus::Available(usage) = poll(file) else {
        panic!("expected available");
    };
    let s = &usage.windows[0];
    assert_eq!(s.kind, WindowKind::Session);
    assert!(s.expired);
    assert_eq!(s.used_percent, 0.0);
    assert_eq!(s.resets_at, None);
    assert!(!usage.windows[1].expired);
}

#[test]
fn claude_absent_cases() {
    assert_eq!(poll(fixture("does_not_exist.json")), ProviderStatus::Absent);
    assert_eq!(poll(fixture("malformed.json")), ProviderStatus::Absent);
    assert_eq!(poll(fixture("future_version.json")), ProviderStatus::Absent);
    assert_eq!(poll(fixture("empty.json")), ProviderStatus::Absent);
    assert_eq!(
        ClaudeProvider::new(None, None).poll(now()),
        ProviderStatus::Absent
    );
}

fn collector_with(cache: &Path, config: Config) -> Collector {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Collector::with_sources(
        "http://127.0.0.1:1",
        dir.path().join("no-drm"),
        Some(dir.path().join("no-projects")),
        Some(cache.to_path_buf()),
        None,
        None,
        None,
    );
    c.set_config(config);
    c
}

/// Cache file with windows that end far in the future.
fn live_cache(dir: &Path) -> PathBuf {
    let file = dir.join("rate_limits.json");
    let far = Utc::now().timestamp() + 86_400;
    let cap = Utc::now().timestamp();
    std::fs::write(
        &file,
        format!(
            r#"{{"version":1,"five_hour":{{"used_percentage":40,"resets_at":{far},"captured_at":{cap}}}}}"#
        ),
    )
    .unwrap();
    file
}

fn disabled(claude: bool, codex: bool) -> Config {
    Config {
        providers: ProvidersConfig { claude, codex },
        ..Config::default()
    }
}

#[test]
fn snapshot_has_one_report_per_provider_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = collector_with(&live_cache(dir.path()), Config::default());
    let snap = c.snapshot();
    let ids: Vec<_> = snap.providers.iter().map(|r| r.id).collect();
    assert_eq!(ids, ProviderId::ALL);
    assert!(matches!(
        snap.providers[0].status,
        ProviderStatus::Available(_)
    ));
    assert_eq!(snap.providers[0].name, "Claude Code");
    assert_eq!(snap.providers[1].status, ProviderStatus::Absent);
}

#[test]
fn disabled_provider_is_reported_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = collector_with(&live_cache(dir.path()), disabled(true, false));
    assert!(!c.config().providers.codex);
    let snap = c.snapshot();
    assert_eq!(snap.providers[1].status, ProviderStatus::Disabled);
    assert_eq!(snap.providers[1].id, ProviderId::Codex);
    assert!(matches!(
        snap.providers[0].status,
        ProviderStatus::Available(_)
    ));
}

#[test]
fn disabled_claude_reads_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = collector_with(&live_cache(dir.path()), disabled(false, true));
    let snap = c.snapshot();
    assert_eq!(snap.providers[0].status, ProviderStatus::Disabled);
    assert!(snap.claude.current.is_none());
    assert_eq!(snap.claude.today, Default::default());
}

#[test]
fn provider_report_json_shape() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = collector_with(&live_cache(dir.path()), disabled(true, false));
    let json = serde_json::to_value(c.snapshot().providers).unwrap();
    assert_eq!(json[0]["id"], "claude");
    assert_eq!(json[0]["name"], "Claude Code");
    assert_eq!(json[0]["source"], "local");
    assert_eq!(json[0]["state"], "available");
    assert_eq!(json[0]["windows"][0]["kind"], "session");
    assert_eq!(
        json[1],
        serde_json::json!({"id":"codex","name":"Codex","source":"local","state":"disabled"})
    );
}

// Cases that could not be observed: fixtures built from the public
// documentation ("synthétique, d'après la doc, non observé").

fn windows_of(name: &str) -> Vec<collector::QuotaWindow> {
    match poll(fixture(name)) {
        ProviderStatus::Available(usage) => usage.windows,
        other => panic!("{name}: expected available, got {other:?}"),
    }
}

#[test]
fn unobserved_claude_without_rate_limits_is_absent() {
    // No window at all: the provider is absent, never "0 %".
    assert_eq!(
        poll(fixture(
            "synthetic_from_docs_unobserved_claude_no_rate_limits.json"
        )),
        ProviderStatus::Absent
    );
}

#[test]
fn unobserved_claude_single_window_has_no_twin_at_zero() {
    let five = windows_of("synthetic_from_docs_unobserved_claude_five_hour_only.json");
    assert_eq!(five.len(), 1);
    assert_eq!(
        (five[0].kind, five[0].used_percent),
        (WindowKind::Session, 41.0)
    );
    assert!(!five[0].expired);

    let seven = windows_of("synthetic_from_docs_unobserved_claude_seven_day_only.json");
    assert_eq!(seven.len(), 1);
    assert_eq!(
        (seven[0].kind, seven[0].used_percent),
        (WindowKind::Weekly, 12.0)
    );
    assert!(!seven[0].expired);
}

#[test]
fn unobserved_claude_past_reset_leaves_one_valid_window() {
    let windows = windows_of("synthetic_from_docs_unobserved_claude_five_hour_past_reset.json");
    // The window whose reset time is past is flagged: the displays skip it.
    let valid: Vec<_> = windows.iter().filter(|w| !w.expired).collect();
    assert_eq!(valid.len(), 1);
    assert_eq!(
        (valid[0].kind, valid[0].used_percent),
        (WindowKind::Weekly, 12.0)
    );
    let expired: Vec<_> = windows.iter().filter(|w| w.expired).collect();
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].kind, WindowKind::Session);
    assert_eq!(expired[0].resets_at, None);
}

#[test]
fn unobserved_claude_unknown_fields_are_ignored() {
    let windows = windows_of("synthetic_from_docs_unobserved_claude_unknown_fields.json");
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].used_percent, 41.0);
    assert_eq!(windows[1].used_percent, 12.0);
}

/// Projects directory with one assistant response logged `age_secs` ago.
fn projects_with_recent_response(dir: &Path, age_secs: i64) -> PathBuf {
    let project = dir.join("projects").join("-synthetic-project");
    std::fs::create_dir_all(&project).unwrap();
    let ts = (Utc::now() - chrono::Duration::seconds(age_secs)).format("%Y-%m-%dT%H:%M:%S%.3fZ");
    let line = format!(
        r#"{{"type":"assistant","uuid":"u1","sessionId":"s1","timestamp":"{ts}","requestId":"req_1","message":{{"id":"msg_1","role":"assistant","model":"synthetic-model","usage":{{"input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}}}}}}"#
    );
    std::fs::write(project.join("s1.jsonl"), format!("{line}\n")).unwrap();
    dir.join("projects")
}

fn collector_on(projects: PathBuf, cache: PathBuf) -> Collector {
    Collector::with_sources(
        "http://127.0.0.1:1",
        projects.join("no-drm"),
        Some(projects),
        Some(cache),
        None,
        None,
        None,
    )
}

#[test]
fn unobserved_claude_without_rate_limits_falls_back_on_the_estimate() {
    let dir = tempfile::tempdir().unwrap();
    let projects = projects_with_recent_response(dir.path(), 600);
    let cache = fixture("synthetic_from_docs_unobserved_claude_no_rate_limits.json");
    let snap = collector_on(projects, cache).snapshot();
    assert_eq!(snap.providers[0].status, ProviderStatus::Absent);
    // The tokens are still there, on a window marked as estimated.
    let window = snap.claude.current.as_ref().expect("estimated window");
    assert!(window.estimated);
    assert_eq!(window.tokens.input_output(), 150);
    assert_eq!(snap.model_usage().len(), 1);
}

#[test]
fn claude_with_a_running_session_uses_the_real_window() {
    let dir = tempfile::tempdir().unwrap();
    let projects = projects_with_recent_response(dir.path(), 600);
    let resets = Utc::now().timestamp() + 3600;
    let cache = dir.path().join("rate_limits.json");
    std::fs::write(
        &cache,
        format!(
            r#"{{"version":1,"five_hour":{{"used_percentage":40,"resets_at":{resets},"captured_at":{}}}}}"#,
            Utc::now().timestamp()
        ),
    )
    .unwrap();
    let snap = collector_on(projects, cache).snapshot();
    let window = snap.claude.current.expect("session window");
    assert!(!window.estimated);
    assert_eq!(window.end.timestamp(), resets);
    assert_eq!((window.end - window.start).num_hours(), 5);
    assert_eq!(window.tokens.input_output(), 150);
}
