// SPDX-License-Identifier: GPL-3.0-or-later

//! Codex app-server poller tests with a fake source: no Codex run, no
//! network, no real credentials. Only anonymised synthetic data.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::{DateTime, TimeZone, Utc};
use collector::codex::CodexProvider;
use collector::codex_usage::{
    AppServerSource, CodexUsagePoller, PollOutcome, RateLimitsSource, ReadError, parse_rate_limits,
    read_cache,
};
use collector::{
    Collector, Config, Provider, ProviderStatus, ProviderUsage, QuotaWindow, WindowKind,
};

const NOW_TS: i64 = 1_790_000_000;
const RESET_TS: i64 = NOW_TS + 20_000;
const RESET_WEEK_TS: i64 = NOW_TS + 400_000;

fn at(ts: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(ts, 0).unwrap()
}

fn now() -> DateTime<Utc> {
    at(NOW_TS)
}

type Replies = VecDeque<Result<String, ReadError>>;

#[derive(Clone, Default)]
struct Fake(Rc<RefCell<(Replies, u32)>>);

impl Fake {
    fn push(&self, r: Result<String, ReadError>) {
        self.0.borrow_mut().0.push_back(r);
    }
    fn reads(&self) -> u32 {
        self.0.borrow().1
    }
}

impl RateLimitsSource for Fake {
    fn read(&self) -> Result<String, ReadError> {
        let mut s = self.0.borrow_mut();
        s.1 += 1;
        s.0.pop_front().expect("unexpected read")
    }
}

fn window(pct: i64, minutes: i64, reset: i64) -> String {
    format!(r#"{{"usedPercent":{pct},"windowDurationMins":{minutes},"resetsAt":{reset}}}"#)
}

/// A whole `result` with a fake account id and e-mail around the limits.
fn reply(plan: &str, primary: &str, secondary: &str) -> String {
    format!(
        r#"{{"rateLimits":{{"planType":"{plan}","primary":{primary},"secondary":{secondary},"credits":null}},"accountId":"acct-test","email":"user@example.invalid"}}"#
    )
}

struct Setup {
    _dir: tempfile::TempDir,
    cache: PathBuf,
    home: PathBuf,
    fake: Fake,
    poller: CodexUsagePoller<Fake>,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache/codex_usage.json");
    let home = dir.path().join("codex-home");
    let fake = Fake::default();
    let poller = CodexUsagePoller::new(cache.clone(), fake.clone());
    Setup {
        _dir: dir,
        cache,
        home,
        fake,
        poller,
    }
}

fn usage(status: ProviderStatus) -> ProviderUsage {
    match status {
        ProviderStatus::Available(u) => u,
        other => panic!("expected Available, got {other:?}"),
    }
}

fn provider(s: &Setup) -> CodexProvider {
    CodexProvider::new(Some(s.home.clone())).with_own_cache(Some(s.cache.clone()))
}

fn by_kind(u: &ProviderUsage, kind: WindowKind) -> &QuotaWindow {
    u.windows.iter().find(|w| w.kind == kind).unwrap()
}

#[test]
fn parses_a_valid_reply() {
    let snap = parse_rate_limits(
        &reply(
            "plus",
            &window(12, 300, RESET_TS),
            &window(34, 10_080, RESET_WEEK_TS),
        ),
        now(),
    )
    .unwrap();
    assert_eq!(snap.plan.as_deref(), Some("plus"));
    let p = snap.primary.unwrap();
    assert_eq!(
        (p.used_percent, p.window_minutes, p.resets_at),
        (12.0, Some(300), Some(at(RESET_TS)))
    );
    assert_eq!(snap.secondary.unwrap().window_minutes, Some(10_080));
    // The bare rateLimits object is accepted too.
    let bare = r#"{"planType":null,"primary":{"usedPercent":5,"windowDurationMins":null,"resetsAt":null},"secondary":null}"#;
    let snap = parse_rate_limits(bare, now()).unwrap();
    assert_eq!(snap.plan, None);
    assert_eq!(snap.primary.unwrap().window_minutes, None);
}

#[test]
fn invalid_replies_are_rejected() {
    for bad in [
        "not json",
        "[]",
        r#"{"primary":{"windowDurationMins":300}}"#,
        r#"{"primary":"x"}"#,
        r#"{"planType":3}"#,
    ] {
        assert_eq!(
            parse_rate_limits(bad, now()),
            Err(ReadError::InvalidReply),
            "{bad}"
        );
    }
}

#[test]
fn free_account_has_a_single_monthly_window() {
    let mut s = setup();
    s.fake
        .push(Ok(reply("free", &window(0, 43_200, RESET_WEEK_TS), "null")));
    assert_eq!(s.poller.poll(now()), PollOutcome::Updated);
    let u = usage(provider(&s).poll(now()));
    assert_eq!(u.plan.as_deref(), Some("free"));
    assert_eq!(u.windows.len(), 1);
    let w = &u.windows[0];
    assert_eq!(w.kind, WindowKind::Monthly);
    assert_eq!(w.label, "30 d");
    assert_eq!(w.used_percent, 0.0);
    assert_eq!(w.captured_at, now());
}

#[test]
fn two_windows_are_labelled_from_their_length_not_their_position() {
    for swapped in [false, true] {
        let mut s = setup();
        let (a, b) = (window(10, 300, RESET_TS), window(60, 10_080, RESET_WEEK_TS));
        let (p, q) = if swapped { (&b, &a) } else { (&a, &b) };
        s.fake.push(Ok(reply("plus", p, q)));
        s.poller.poll(now());
        let u = usage(provider(&s).poll(now()));
        assert_eq!(u.windows.len(), 2);
        assert_eq!(by_kind(&u, WindowKind::Session).used_percent, 10.0);
        assert_eq!(by_kind(&u, WindowKind::Weekly).used_percent, 60.0);
        assert_eq!(u.windows[0].kind, WindowKind::Session);
    }
}

#[test]
fn no_window_means_no_quota() {
    let mut s = setup();
    s.fake.push(Ok(reply("api", "null", "null")));
    assert_eq!(s.poller.poll(now()), PollOutcome::Updated);
    assert_eq!(
        provider(&s).poll(now()),
        ProviderStatus::NoQuota {
            plan: Some("api".into())
        }
    );
}

#[test]
fn rpc_error_fails_keeps_the_cache_and_backs_off() {
    let mut s = setup();
    s.fake
        .push(Ok(reply("plus", &window(10, 300, RESET_TS), "null")));
    assert_eq!(s.poller.poll(now()), PollOutcome::Updated);
    let before = std::fs::read_to_string(&s.cache).unwrap();

    let mut t = NOW_TS + 300;
    // 5, 10, 20, 40, 60, 60 minutes.
    for minutes in [5, 10, 20, 40, 60, 60] {
        s.fake.push(Err(ReadError::Rpc));
        assert_eq!(s.poller.poll(at(t)), PollOutcome::Failed(ReadError::Rpc));
        assert_eq!(std::fs::read_to_string(&s.cache).unwrap(), before);
        // Not due one second before, due at the delay.
        assert_eq!(s.poller.poll(at(t + minutes * 60 - 1)), PollOutcome::NotDue);
        t += minutes * 60;
    }
}

#[test]
fn timeout_fails() {
    let mut s = setup();
    s.fake.push(Err(ReadError::Timeout));
    assert_eq!(
        s.poller.poll(now()),
        PollOutcome::Failed(ReadError::Timeout)
    );
    assert!(!s.cache.exists());
}

#[test]
fn invalid_reply_fails() {
    let mut s = setup();
    s.fake.push(Ok("garbage".into()));
    assert_eq!(
        s.poller.poll(now()),
        PollOutcome::Failed(ReadError::InvalidReply)
    );
    assert!(!s.cache.exists());
}

#[test]
fn missing_codex_is_not_a_failure() {
    let mut s = setup();
    s.fake.push(Err(ReadError::NotInstalled));
    assert_eq!(s.poller.poll(now()), PollOutcome::NotInstalled);
    assert_eq!(s.poller.poll(at(NOW_TS + 299)), PollOutcome::NotDue);
    // Next attempt after 5 minutes (not a backoff), then success resets all.
    s.fake.push(Err(ReadError::NotInstalled));
    assert_eq!(s.poller.poll(at(NOW_TS + 300)), PollOutcome::NotInstalled);
    s.fake.push(Err(ReadError::Rpc));
    assert_eq!(
        s.poller.poll(at(NOW_TS + 600)),
        PollOutcome::Failed(ReadError::Rpc)
    );
    // First failure: 5 minutes, which proves NotInstalled counted nothing.
    assert_eq!(s.poller.poll(at(NOW_TS + 600 + 299)), PollOutcome::NotDue);
    s.fake
        .push(Ok(reply("plus", &window(1, 300, RESET_TS), "null")));
    assert_eq!(s.poller.poll(at(NOW_TS + 900)), PollOutcome::Updated);
}

#[test]
fn not_due_within_five_minutes_and_after_restart() {
    let mut s = setup();
    s.fake
        .push(Ok(reply("plus", &window(10, 300, RESET_TS), "null")));
    assert_eq!(s.poller.poll(now()), PollOutcome::Updated);
    assert_eq!(s.poller.poll(at(NOW_TS + 299)), PollOutcome::NotDue);

    // Restart: a new poller on the same cache, cache 4 minutes old.
    let mut restarted = CodexUsagePoller::new(s.cache.clone(), s.fake.clone());
    assert_eq!(restarted.poll(at(NOW_TS + 240)), PollOutcome::NotDue);
    assert_eq!(restarted.poll(at(NOW_TS + 299)), PollOutcome::NotDue);
    assert_eq!(s.fake.reads(), 1);
    // Cache 6 minutes old: due.
    let mut restarted = CodexUsagePoller::new(s.cache.clone(), s.fake.clone());
    s.fake
        .push(Ok(reply("plus", &window(11, 300, RESET_TS), "null")));
    assert_eq!(restarted.poll(at(NOW_TS + 360)), PollOutcome::Updated);
}

#[test]
fn cache_holds_only_plan_and_windows_with_private_mode() {
    let mut s = setup();
    s.fake.push(Ok(reply(
        "plus",
        &window(10, 300, RESET_TS),
        &window(20, 10_080, RESET_WEEK_TS),
    )));
    s.poller.poll(now());
    let text = std::fs::read_to_string(&s.cache).unwrap();
    for leaked in [
        "acct-test",
        "example.invalid",
        "accountId",
        "email",
        "credits",
    ] {
        assert!(!text.contains(leaked), "{leaked} found in cache");
    }
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    let mut keys: Vec<_> = doc.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["captured_at", "plan", "primary", "secondary"]);
    assert_eq!(doc["captured_at"], NOW_TS);
    assert_eq!(doc["primary"]["resets_at"], RESET_TS);
    let mode = std::fs::metadata(&s.cache).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(read_cache(&s.cache).unwrap().plan.as_deref(), Some("plus"));
}

fn write_rollout(home: &Path, captured: i64, pct: i64, plan: &str) {
    write_rollout_minutes(home, captured, pct, plan, 300);
}

fn write_rollout_minutes(home: &Path, captured: i64, pct: i64, plan: &str, minutes: i64) {
    let day = home.join("sessions/2026/01/15");
    std::fs::create_dir_all(&day).unwrap();
    let ts = at(captured).format("%Y-%m-%dT%H:%M:%S%.3fZ");
    let line = format!(
        r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":null,"rate_limits":{{"primary":{{"used_percent":{pct},"window_minutes":{minutes},"resets_at":{RESET_TS}}},"secondary":null,"plan_type":"{plan}"}}}}}}"#
    );
    std::fs::write(day.join("rollout-synthetic.jsonl"), format!("{line}\n")).unwrap();
}

#[test]
fn merge_takes_the_freshest_capture_of_each_window() {
    // Fresh own cache beats a stale session file.
    let mut s = setup();
    write_rollout(&s.home, NOW_TS - 3 * 3600, 80, "plus");
    s.fake
        .push(Ok(reply("pro", &window(10, 300, RESET_TS), "null")));
    s.poller.poll(at(NOW_TS - 60));
    let u = usage(provider(&s).poll(now()));
    assert_eq!(u.windows.len(), 1);
    assert_eq!(u.windows[0].used_percent, 10.0);
    assert_eq!(u.plan.as_deref(), Some("pro"));

    // And the reverse: fresh session file beats a stale own cache, even
    // though its figure is higher or lower, with no ordering rule.
    let mut s = setup();
    write_rollout(&s.home, NOW_TS - 60, 80, "plus");
    s.fake
        .push(Ok(reply("pro", &window(10, 300, RESET_TS), "null")));
    s.poller.poll(at(NOW_TS - 3 * 3600));
    let u = usage(provider(&s).poll(now()));
    assert_eq!(u.windows[0].used_percent, 80.0);
    assert_eq!(u.plan.as_deref(), Some("plus"));
}

#[test]
fn merge_keeps_windows_present_in_only_one_source() {
    let mut s = setup();
    write_rollout(&s.home, NOW_TS - 60, 80, "plus");
    s.fake.push(Ok(reply(
        "plus",
        "null",
        &window(30, 10_080, RESET_WEEK_TS),
    )));
    s.poller.poll(at(NOW_TS - 3600));
    let u = usage(provider(&s).poll(now()));
    assert_eq!(u.windows.len(), 2);
    assert_eq!(by_kind(&u, WindowKind::Session).used_percent, 80.0);
    assert_eq!(by_kind(&u, WindowKind::Weekly).used_percent, 30.0);
}

#[test]
fn live_no_window_drops_older_session_windows() {
    let mut s = setup();
    write_rollout(&s.home, NOW_TS - 3600, 80, "plus");
    s.fake.push(Ok(reply("api", "null", "null")));
    s.poller.poll(now());
    assert_eq!(
        provider(&s).poll(now()),
        ProviderStatus::NoQuota {
            plan: Some("api".into())
        }
    );
}

#[test]
fn newer_session_window_beats_live_no_window() {
    let mut s = setup();
    write_rollout(&s.home, NOW_TS + 600, 80, "plus");
    s.fake.push(Ok(reply("api", "null", "null")));
    s.poller.poll(now());
    let u = usage(provider(&s).poll(at(NOW_TS + 700)));
    assert_eq!(u.windows.len(), 1);
    assert_eq!(u.windows[0].used_percent, 80.0);
}

#[test]
fn failed_live_reading_keeps_session_windows() {
    let s = setup();
    assert!(!s.cache.exists());
    write_rollout(&s.home, NOW_TS - 3600, 80, "plus");
    let u = usage(provider(&s).poll(now()));
    assert_eq!(u.windows.len(), 1);
    assert_eq!(u.windows[0].used_percent, 80.0);
}

#[test]
fn live_free_window_is_not_duplicated_by_older_same_length_file() {
    let mut s = setup();
    write_rollout_minutes(&s.home, NOW_TS - 3600, 90, "free", 43_200);
    s.fake
        .push(Ok(reply("free", &window(5, 43_200, RESET_WEEK_TS), "null")));
    s.poller.poll(now());
    let u = usage(provider(&s).poll(now()));
    assert_eq!(u.windows.len(), 1);
    assert_eq!(u.windows[0].used_percent, 5.0);
}

#[test]
fn live_two_windows_beat_older_session_file() {
    let mut s = setup();
    write_rollout(&s.home, NOW_TS - 3600, 90, "plus");
    s.fake.push(Ok(reply(
        "plus",
        &window(10, 300, RESET_TS),
        &window(60, 10_080, RESET_WEEK_TS),
    )));
    s.poller.poll(now());
    let u = usage(provider(&s).poll(now()));
    assert_eq!(u.windows.len(), 2);
    assert_eq!(by_kind(&u, WindowKind::Session).used_percent, 10.0);
    assert_eq!(by_kind(&u, WindowKind::Weekly).used_percent, 60.0);
}

#[test]
fn older_session_window_of_another_length_is_dropped() {
    let mut s = setup();
    write_rollout(&s.home, NOW_TS - 3600, 90, "plus");
    s.fake
        .push(Ok(reply("free", &window(5, 43_200, RESET_WEEK_TS), "null")));
    s.poller.poll(now());
    let u = usage(provider(&s).poll(now()));
    assert_eq!(u.windows.len(), 1);
    assert_eq!(u.windows[0].kind, WindowKind::Monthly);
}

#[test]
fn own_cache_is_ignored_when_the_option_is_off() {
    let mut s = setup();
    s.fake
        .push(Ok(reply("plus", &window(10, 300, RESET_TS), "null")));
    s.poller.poll(now());
    let mut off = CodexProvider::new(Some(s.home.clone()));
    assert_eq!(off.poll(now()), ProviderStatus::Absent);

    // Through the collector configuration.
    let mut c = Collector::with_sources(
        "http://127.0.0.1:1",
        s.home.join("no-drm"),
        None,
        None,
        None,
        Some(s.home.clone()),
        Some(s.cache.clone()),
    );
    let report = |c: &mut Collector| c.snapshot().providers[1].status.clone();
    assert_eq!(report(&mut c), ProviderStatus::Absent);
    let mut config = Config::default();
    config.codex.app_server_usage = true;
    c.set_config(config);
    // The reset time is in 2026-11 (fixture): only the shape matters here.
    assert!(!matches!(report(&mut c), ProviderStatus::Absent));
}

// --- AppServerSource against a fake executable ---------------------------

/// Writing then executing a script while another test forks gives
/// "text file busy": script tests run one at a time.
static SCRIPT_LOCK: Mutex<()> = Mutex::new(());

fn script(dir: &Path, body: &str) -> PathBuf {
    let file = dir.join("codex");
    std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    file
}

const CANNED: &str = r#"while IFS= read -r line; do
  case "$line" in
    *account/rateLimits/read*)
      printf '%s\n' '{"jsonrpc":"2.0","method":"remoteControl/status/changed","params":{}}'
      printf '%s\n' 'not json at all'
      printf '%s\n' '{"id":1,"result":{}}'
      printf '%s\n' '{"id":2,"result":{"rateLimits":{"planType":"free","primary":{"usedPercent":7,"windowDurationMins":43200,"resetsAt":1790400000},"secondary":null},"accountId":"acct-test"}}'
      ;;
  esac
done"#;

#[test]
fn app_server_source_reads_the_canned_reply() {
    let _guard = SCRIPT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let source = AppServerSource::with_binary(script(dir.path(), CANNED));
    let raw = source.read().unwrap();
    assert!(!raw.contains("acct-test"));
    let snap = parse_rate_limits(&raw, now()).unwrap();
    assert_eq!(snap.plan.as_deref(), Some("free"));
    assert_eq!(snap.primary.unwrap().window_minutes, Some(43_200));
    assert!(snap.secondary.is_none());
}

#[test]
fn app_server_source_reports_rpc_errors_and_missing_binary() {
    let _guard = SCRIPT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let body = r#"while IFS= read -r line; do
  case "$line" in
    *account/rateLimits/read*) printf '%s\n' '{"id":2,"error":{"code":-1,"message":"secret detail"}}';;
  esac
done"#;
    let source = AppServerSource::with_binary(script(dir.path(), body));
    assert_eq!(source.read(), Err(ReadError::Rpc));
    let missing = AppServerSource::with_binary(dir.path().join("absent"));
    assert_eq!(missing.read(), Err(ReadError::NotInstalled));
    // A process that exits without replying.
    let source = AppServerSource::with_binary(script(dir.path(), "exit 0"));
    assert!(matches!(
        source.read(),
        Err(ReadError::Rpc | ReadError::InvalidReply)
    ));
}

#[test]
fn app_server_source_times_out_and_reaps_a_hung_process() {
    let _guard = SCRIPT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let source = AppServerSource::with_binary(script(dir.path(), "exec sleep 1000"))
        .with_timeout(Duration::from_secs(1));
    let start = Instant::now();
    assert_eq!(source.read(), Err(ReadError::Timeout));
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn separate_equal_duration_buckets_survive_cache_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("limits.json");
    let fake = Fake::default();
    fake.push(Ok(
        serde_json::json!({"rateLimits":{},"rateLimitsByLimitId":{
 "codex":{"primary":{"usedPercent":12,"windowDurationMins":300,"resetsAt":RESET_TS}},
 "other":{"primary":{"usedPercent":95,"windowDurationMins":300,"resetsAt":RESET_TS}}}})
        .to_string(),
    ));
    let mut poller = CodexUsagePoller::new(cache.clone(), fake);
    assert_eq!(poller.poll(now()), PollOutcome::Updated);
    let snap = read_cache(&cache).unwrap();
    assert_eq!(snap.primary.unwrap().used_percent, 12.);
    assert_eq!(snap.extra.len(), 1);
    assert_eq!(snap.extra[0].limit_id, "other");
    assert_eq!(snap.extra[0].primary.as_ref().unwrap().used_percent, 95.);
}

#[test]
fn newer_plan_does_not_inherit_the_previous_week() {
    let mut s = setup();
    write_rollout(&s.home, NOW_TS - 5, 12, "plus");
    s.fake
        .push(Ok(reply("pro", "null", &window(95, 10080, RESET_WEEK_TS))));
    s.poller.poll(at(NOW_TS - 200));
    let u = usage(provider(&s).poll(now()));
    assert_eq!(u.windows.len(), 1);
    assert_eq!(u.windows[0].kind, WindowKind::Session);
}

#[test]
fn panels_share_refresh_and_backoff() {
    let mut s = setup();
    let mut b = CodexUsagePoller::new(s.cache.clone(), s.fake.clone());
    for x in [20, 30] {
        s.fake
            .push(Ok(reply("plus", &window(x, 300, RESET_TS), "null")));
    }
    for t in [now(), at(NOW_TS + 300)] {
        assert_eq!(s.poller.poll(t), PollOutcome::Updated);
        assert_eq!(b.poll(t), PollOutcome::NotDue);
    }
    assert_eq!(s.fake.reads(), 2);
    for _ in 0..2 {
        s.fake.push(Err(ReadError::Rpc));
    }
    assert_eq!(
        s.poller.poll(at(NOW_TS + 600)),
        PollOutcome::Failed(ReadError::Rpc)
    );
    assert_eq!(b.poll(at(NOW_TS + 600)), PollOutcome::NotDue);
    assert_eq!(
        b.poll(at(NOW_TS + 900)),
        PollOutcome::Failed(ReadError::Rpc)
    );
    assert_eq!(s.poller.poll(at(NOW_TS + 1200)), PollOutcome::NotDue);
    assert_eq!(s.fake.reads(), 4);
}
