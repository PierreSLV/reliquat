// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional usage sources. Cash amounts, quota observations and model inventory
//! have separate types so they cannot be confused in the panel.
mod parsers;

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    config::ExtraConfig,
    discovery::find_binary,
    poll_gate::{Gate, write_private},
};
use parsers::{antigravity, copilot, lm_studio, openrouter};

const MAX_RESPONSE: usize = 1024 * 1024;
const MANUAL_RETRY_DELAY: chrono::Duration = chrono::Duration::seconds(15);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Copilot,
    Antigravity,
    LmStudio,
    OpenRouter,
}
impl Source {
    pub const ALL: [Self; 4] = [
        Self::Copilot,
        Self::Antigravity,
        Self::LmStudio,
        Self::OpenRouter,
    ];
    pub fn index(self) -> usize {
        self as usize
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Copilot => "copilot",
            Self::Antigravity => "antigravity",
            Self::LmStudio => "lm_studio",
            Self::OpenRouter => "openrouter",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Copilot => "GitHub Copilot",
            Self::Antigravity => "Antigravity",
            Self::LmStudio => "LM Studio",
            Self::OpenRouter => "OpenRouter",
        }
    }
    pub fn enabled(self, c: &ExtraConfig) -> bool {
        match self {
            Self::Copilot => c.copilot,
            Self::Antigravity => c.antigravity,
            Self::LmStudio => c.lm_studio,
            Self::OpenRouter => c.openrouter,
        }
    }
    pub fn set_enabled(self, c: &mut ExtraConfig, enabled: bool) {
        *match self {
            Self::Copilot => &mut c.copilot,
            Self::Antigravity => &mut c.antigravity,
            Self::LmStudio => &mut c.lm_studio,
            Self::OpenRouter => &mut c.openrouter,
        } = enabled;
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Limit {
    pub key: String,
    pub window: String,
    pub remaining_percent: Option<f32>,
    pub unlimited: bool,
    pub reset: Option<DateTime<Utc>>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Group {
    pub name: String,
    pub limits: Vec<Limit>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Model {
    pub name: String,
    pub quantization: Option<String>,
    pub size_bytes: Option<u64>,
    pub contexts: Vec<Option<u32>>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Budget {
    pub remaining: Option<f64>,
    pub limit: Option<f64>,
    pub reset_period: Option<String>,
    pub spent: f64,
    pub daily: Option<f64>,
    pub weekly: Option<f64>,
    pub monthly: Option<f64>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum Data {
    Quotas(Vec<Group>),
    Models(Vec<Model>),
    Budget(Budget),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Error {
    MissingCli,
    MissingKey,
    Timeout,
    Unreachable,
    Http(u16),
    Invalid,
    Cache,
    Cli,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Reading {
    pub at: DateTime<Utc>,
    pub result: Result<Data, Error>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Failure {
    pub at: DateTime<Utc>,
    pub error: Error,
}

#[derive(Clone, Debug, Default)]
pub struct PollReport {
    pub good: Option<Reading>,
    pub failure: Option<Failure>,
    /// Earliest manual retry for the active failure. Automatic polling
    /// keeps its own backoff. An elapsed date is still useful to consumers.
    pub retry_at: Option<DateTime<Utc>>,
}

impl PollReport {
    pub fn from_attempt(reading: Reading) -> Self {
        match reading.result {
            Ok(_) => Self {
                good: Some(reading),
                failure: None,
                retry_at: None,
            },
            Err(error) => Self {
                good: None,
                failure: Some(Failure {
                    at: reading.at,
                    error,
                }),
                retry_at: Some(reading.at + MANUAL_RETRY_DELAY),
            },
        }
    }

    pub fn active_failure(&self) -> Option<Failure> {
        self.failure
            .filter(|failure| self.good.as_ref().is_none_or(|good| failure.at > good.at))
    }

    fn from_cache(path: &Path, schedule: Option<(DateTime<Utc>, u32)>, now: DateTime<Utc>) -> Self {
        // Read the failure first so a concurrent success takes precedence.
        let error = std::fs::read(path.with_extension("error.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Failure>(&bytes).ok());
        let mut report = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Reading>(&bytes).ok())
            .map(Self::from_attempt)
            .unwrap_or_default();
        if error.is_some_and(|new| report.failure.is_none_or(|old| new.at >= old.at)) {
            report.failure = error;
        }
        let active = report.active_failure();
        // Compare with the recorded attempt, whose precision is milliseconds.
        let scheduled_failure = schedule
            .filter(|&(_, count)| count > 0)
            .map(|(next, count)| (next - retry_delay(count), next));
        if let Some((at, next)) = scheduled_failure
            && next > now
            && active.is_none_or(|f| f.at < at)
            && report.good.as_ref().is_none_or(|good| good.at < at)
        {
            // The error could have been rate limiting if its sidecar was lost.
            report.failure = Some(Failure {
                at,
                error: Error::Cache,
            });
            report.retry_at = Some(next);
        } else {
            report.retry_at = active.map(|failure| {
                if matches!(failure.error, Error::Http(429) | Error::Cache)
                    && let Some((next, _)) = schedule
                    && next > failure.at
                {
                    next
                } else {
                    failure.at + MANUAL_RETRY_DELAY
                }
            });
        }
        report
    }
}

/// The LM Studio endpoint is loopback-only. Cloud reads share their
/// cooldown and normalized observations between both panel processes.
pub fn poll(source: Source, c: &ExtraConfig, force: bool) -> Option<PollReport> {
    if !source.enabled(c) {
        return None;
    }
    let fetch = || {
        let result = read(source, c);
        Reading {
            at: Utc::now(),
            result,
        }
    };
    if source == Source::LmStudio {
        return Some(PollReport::from_attempt(fetch()));
    }
    let now = Utc::now();
    let report = crate::codex_usage::default_cache_file()
        .map(|p| p.with_file_name(format!("{}.json", source.key())))
        .map_or_else(
            || {
                PollReport::from_attempt(Reading {
                    at: now,
                    result: Err(Error::Cache),
                })
            },
            |path| poll_at(&path, now, force, fetch),
        );
    Some(report)
}

fn poll_at(
    path: &Path,
    now: DateTime<Utc>,
    force: bool,
    fetch: impl FnOnce() -> Reading,
) -> PollReport {
    let gate = Gate::lock(path);
    let schedule = match &gate {
        Ok(Some(gate)) => gate.schedule(now),
        _ => Gate::read_schedule(&path.with_added_extension("schedule"), now),
    };
    let mut stored = PollReport::from_cache(path, schedule, now);
    let gate = match gate {
        Ok(Some(gate)) => gate,
        Ok(None) => return stored,
        Err(_) => {
            if stored.active_failure().is_none() {
                stored.failure = Some(Failure {
                    at: now,
                    error: Error::Cache,
                });
                stored.retry_at = Some(now + MANUAL_RETRY_DELAY);
            }
            return stored;
        }
    };
    let cooling_down = schedule.is_some_and(|(next, _)| next > now);
    if cooling_down && !force
        || force && stored.retry_at.is_some_and(|at| at > now)
        || stored.active_failure().is_none()
            && Gate::recent(stored.good.as_ref().map(|good| good.at), now).is_some()
    {
        return stored;
    }

    let reading = fetch();
    let at = reading.at;
    let error_path = path.with_extension("error.json");
    let (failures, use_schedule) = match reading.result {
        Ok(_) => {
            if serde_json::to_vec(&reading).is_ok_and(|bytes| write_private(path, &bytes).is_ok()) {
                let _ = std::fs::remove_file(error_path);
            }
            stored = PollReport::from_attempt(reading);
            (0, false)
        }
        Err(error) => {
            let failure = Failure { at, error };
            let saved = serde_json::to_vec(&failure)
                .is_ok_and(|bytes| write_private(&error_path, &bytes).is_ok());
            stored.failure = Some(failure);
            (
                schedule.map_or(1, |(_, n)| n.saturating_add(1)),
                error == Error::Http(429) || !saved,
            )
        }
    };
    let next = at + retry_delay(failures);
    // The returned date must equal the date read back by the other panel.
    let next = DateTime::from_timestamp_millis(next.timestamp_millis()).unwrap_or(next);
    let _ = gate.finish(Some(next), failures);
    stored.retry_at = stored.active_failure().map(|failure| {
        if use_schedule {
            next
        } else {
            failure.at + MANUAL_RETRY_DELAY
        }
    });
    stored
}

fn retry_delay(failures: u32) -> chrono::Duration {
    chrono::Duration::minutes(5 * (1_i64 << failures.saturating_sub(1).min(3)))
}

fn read(source: Source, config: &ExtraConfig) -> Result<Data, Error> {
    match source {
        Source::Copilot => copilot(&cli(
            "copilot",
            &["--headless", "--no-auto-update", "--stdio"],
            true,
        )?),
        Source::Antigravity => antigravity(&cli("agy", &["usage", "--json"], false)?),
        Source::LmStudio => {
            let token = secret("LM_API_TOKEN", "lm-studio.token");
            let url = format!("http://127.0.0.1:{}/api/v1/models", config.lm_studio_port);
            lm_studio(&get(&url, token.as_deref())?)
        }
        Source::OpenRouter => {
            let token = secret("OPENROUTER_API_KEY", "openrouter.key").ok_or(Error::MissingKey)?;
            openrouter(&get("https://openrouter.ai/api/v1/key", Some(&token))?)
        }
    }
}

fn secret(env: &str, filename: &str) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    // Refuse unsafe permissions and boundedly read the already-open inode.
    let from_file = || {
        let path = crate::config::default_config_file()?.with_file_name(filename);
        let mut file = std::fs::OpenOptions::new().read(true).open(path).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.len() > 4096 {
            return None;
        }
        let mut value = String::new();
        (&mut file).take(4097).read_to_string(&mut value).ok()?;
        Some(value)
    };
    let value = std::env::var(env)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(from_file)?;
    let value = value.trim();
    (!value.is_empty() && value.len() <= 4096 && value.bytes().all(|b| b.is_ascii_graphic()))
        .then(|| value.to_owned())
}

fn get(url: &str, token: Option<&str>) -> Result<Value, Error> {
    let conf = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(2)))
        .timeout_global(Some(Duration::from_secs(5)))
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .build();
    let agent = ureq::Agent::new_with_config(conf);
    let mut request = agent.get(url);
    if let Some(token) = token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let mut response = request.call().map_err(|e| {
        if matches!(e, ureq::Error::Timeout(_)) {
            Error::Timeout
        } else {
            Error::Unreachable
        }
    })?;
    if !response.status().is_success() {
        return Err(Error::Http(response.status().as_u16()));
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE as u64)
        .read_to_vec()
        .map_err(|_| Error::Invalid)?;
    serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)
}

fn cli(program: &str, args: &[&str], rpc: bool) -> Result<Value, Error> {
    let path = find_binary(program).ok_or(Error::MissingCli)?;
    let mut cmd = crate::host::command(path);
    cmd.args(args)
        .current_dir("/")
        .stdin(if rpc { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|_| Error::Cli)?;
    let result = (|| {
        let stdout = child.stdout.take().ok_or(Error::Cli)?;
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = if rpc {
                rpc_response(BufReader::new(stdout))
            } else {
                let mut out = Vec::new();
                stdout
                    .take(MAX_RESPONSE as u64 + 1)
                    .read_to_end(&mut out)
                    .map_err(|_| Error::Cli)
                    .and_then(|_| {
                        if out.len() > MAX_RESPONSE {
                            return Err(Error::Invalid);
                        }
                        serde_json::from_slice(&out).map_err(|_| Error::Invalid)
                    })
            };
            let _ = send.send(result);
        });
        // Keep stdin open until the framed response has arrived.
        let mut stdin = child.stdin.take();
        if rpc {
            let stdin = stdin.as_mut().ok_or(Error::Cli)?;
            let request = br#"{"jsonrpc":"2.0","id":1,"method":"account.getQuota","params":{}}"#;
            write!(stdin, "Content-Length: {}\r\n\r\n", request.len())
                .and_then(|_| stdin.write_all(request))
                .and_then(|_| stdin.flush())
                .map_err(|_| Error::Cli)?;
        }
        receive.recv_timeout(COMMAND_TIMEOUT).map_err(|e| match e {
            std::sync::mpsc::RecvTimeoutError::Timeout => Error::Timeout,
            std::sync::mpsc::RecvTimeoutError::Disconnected => Error::Cli,
        })?
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn rpc_response(mut reader: impl BufRead) -> Result<Value, Error> {
    for _ in 0..32 {
        let mut length = None;
        for _ in 0..8 {
            let mut line = String::new();
            if reader
                .by_ref()
                .take(1024)
                .read_line(&mut line)
                .map_err(|_| Error::Cli)?
                == 0
            {
                return Err(Error::Cli);
            }
            if line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((key, value)) = line.split_once(':')
                && key.eq_ignore_ascii_case("Content-Length")
            {
                length = value.trim().parse::<usize>().ok();
            }
        }
        let size = length
            .filter(|&n| n <= MAX_RESPONSE)
            .ok_or(Error::Invalid)?;
        let mut bytes = vec![0; size];
        reader.read_exact(&mut bytes).map_err(|_| Error::Cli)?;
        let reply: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
        if reply.get("id").and_then(Value::as_u64) == Some(1) {
            return reply.get("result").cloned().ok_or(Error::Cli);
        }
    }
    Err(Error::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copilot_frames_allow_unsolicited_notifications_before_reply() {
        let notice = r#"{"jsonrpc":"2.0","method":"notice"}"#;
        let reply = r#"{"jsonrpc":"2.0","id":1,"result":{"quotaSnapshots":{}}}"#;
        let bytes = format!(
            "Content-Length: {}\r\n\r\n{notice}Content-Length: {}\r\n\r\n{reply}",
            notice.len(),
            reply.len()
        );
        assert_eq!(
            rpc_response(bytes.as_bytes()).unwrap(),
            serde_json::json!({"quotaSnapshots":{}})
        );
        assert!(matches!(
            rpc_response(b"Content-Length: 9000000\r\n\r\n".as_slice()),
            Err(Error::Invalid)
        ));
    }

    #[test]
    fn new_sources_need_explicit_opt_in() {
        let config = ExtraConfig::default();
        for source in Source::ALL {
            assert!(poll(source, &config, false).is_none());
        }
    }
}

#[cfg(test)]
mod poll_tests {
    use super::*;
    use std::{
        cell::Cell,
        fs,
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
    };

    struct Cache {
        _dir: tempfile::TempDir,
        file: PathBuf,
    }

    fn instant(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + seconds, 0).unwrap()
    }

    fn success() -> Data {
        Data::Quotas(vec![Group {
            name: "Synthetic quota".into(),
            limits: vec![],
        }])
    }

    struct Seen {
        good: Option<DateTime<Utc>>,
        failure: Option<(DateTime<Utc>, Error)>,
    }

    fn probe(
        cache: &Path,
        time: i64,
        force: bool,
        read: impl FnOnce() -> Result<Data, Error>,
    ) -> Seen {
        let at = instant(time);
        let report = poll_at(cache, at, force, || Reading { at, result: read() });
        let failure = report.active_failure().map(|f| (f.at, f.error));
        Seen {
            good: report.good.map(|r| r.at),
            failure,
        }
    }

    impl Cache {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("copilot.json");
            Self { _dir: dir, file }
        }

        fn poll(&self, time: i64, force: bool, read: impl FnOnce() -> Result<Data, Error>) -> Seen {
            probe(&self.file, time, force, read)
        }

        fn fail(&self, time: i64, error: Error) {
            assert_eq!(
                self.poll(time, false, || Err(error)).failure,
                Some((instant(time), error))
            );
        }
    }

    #[test]
    fn both_panels_share_the_failure_during_cooldown() {
        let cache = Cache::new();
        cache.fail(0, Error::MissingCli);
        let other = cache.poll(30, false, || panic!("duplicate read"));
        assert_eq!(other.failure, Some((instant(0), Error::MissingCli)));
        assert_eq!(other.good, None);
    }

    #[test]
    fn a_restarted_panel_can_read_the_failure_from_disk() {
        let cache = Cache::new();
        cache.fail(0, Error::MissingKey);
        let reopened = cache.file.clone();
        let other = probe(&reopened, 120, false, || panic!("cooldown"));
        assert_eq!(other.failure, Some((instant(0), Error::MissingKey)));
    }

    #[test]
    fn repeated_cached_readings_keep_the_last_success_and_the_failure() {
        let cache = Cache::new();
        cache.poll(0, false, || Ok(success()));
        let before = fs::read(&cache.file).unwrap();
        cache.fail(300, Error::Timeout);
        for time in [330, 360, 390] {
            let result = cache.poll(time, false, || panic!("cooldown"));
            assert_eq!(result.good, Some(instant(0)));
            assert_eq!(result.failure, Some((instant(300), Error::Timeout)));
        }
        assert_eq!(fs::read(&cache.file).unwrap(), before);
    }

    #[test]
    fn a_success_clears_the_failure_for_both_panels() {
        let cache = Cache::new();
        cache.fail(0, Error::MissingCli);
        assert!(cache.file.with_extension("error.json").is_file());
        assert_eq!(
            cache.poll(300, false, || Ok(success())).good,
            Some(instant(300))
        );
        assert!(!cache.file.with_extension("error.json").exists());
        let other = cache.poll(330, false, || panic!("cache remains valid"));
        assert_eq!(other.good, Some(instant(300)));
        assert_eq!(other.failure, None);
    }

    #[test]
    fn force_reads_once_after_fifteen_seconds() {
        let cache = Cache::new();
        cache.fail(0, Error::MissingCli);
        let calls = Cell::new(0);
        let poll = |time| {
            cache.poll(time, true, || {
                calls.set(calls.get() + 1);
                Ok(success())
            })
        };
        poll(14);
        assert_eq!(calls.get(), 0);
        poll(15);
        assert_eq!(calls.get(), 1);
        poll(16);
        assert_eq!(calls.get(), 1);

        // A valid but older success must not short-circuit an active error.
        let sidecar = cache.file.with_extension("error.json");
        write_private(
            &sidecar,
            &serde_json::to_vec(&Failure {
                at: instant(30),
                error: Error::Timeout,
            })
            .unwrap(),
        )
        .unwrap();
        poll(44);
        assert_eq!(calls.get(), 1);
        poll(45);
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn force_preserves_http_rate_limit_until_its_deadline() {
        let cache = Cache::new();
        cache.fail(0, Error::Http(429));
        let blocked = cache.poll(299, true, || panic!("429 cooldown"));
        assert_eq!(blocked.failure, Some((instant(0), Error::Http(429))));
        assert_eq!(
            cache.poll(300, true, || Ok(success())).good,
            Some(instant(300))
        );
    }

    #[test]
    fn force_does_not_read_while_the_lock_is_held() {
        let cache = Cache::new();
        let mut next = None;
        let mut failures = 0;
        let held = Gate::enter(&cache.file, instant(0), &mut next, &mut failures)
            .unwrap()
            .unwrap();
        assert_eq!(
            cache.poll(15, true, || panic!("lock was bypassed")).good,
            None
        );
        drop(held);
        assert_eq!(
            cache.poll(15, true, || Ok(success())).good,
            Some(instant(15))
        );
    }

    #[test]
    fn legacy_error_is_read_and_corrupt_files_are_ignored() {
        let cache = Cache::new();
        cache.poll(0, false, || Ok(success()));
        fs::write(
            &cache.file,
            serde_json::to_vec(&Reading {
                at: instant(0),
                result: Err(Error::Timeout),
            })
            .unwrap(),
        )
        .unwrap();
        fs::write(cache.file.with_extension("error.json"), b"broken json").unwrap();
        let legacy = cache.poll(15, false, || panic!("cooldown"));
        assert_eq!(legacy.failure, Some((instant(0), Error::Timeout)));
        assert_eq!(legacy.good, None);
        fs::write(&cache.file, b"broken json").unwrap();
        let corrupt = cache.poll(30, false, || panic!("cooldown"));
        assert_eq!((corrupt.good, corrupt.failure), (None, None));
    }

    #[test]
    fn the_cache_files_are_private_and_hold_only_normalized_data() {
        let cache = Cache::new();
        cache.poll(0, false, || Ok(success()));
        cache.fail(300, Error::MissingKey);
        let error = cache.file.with_extension("error.json");
        for path in [&cache.file, &error] {
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let bytes = fs::read(error).unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"at": instant(300), "error": "MissingKey"})
        );
        let cached: Value = serde_json::from_slice(&fs::read(&cache.file).unwrap()).unwrap();
        assert_eq!(
            cached,
            serde_json::json!({"at": instant(0), "result": success_as_result()})
        );
    }

    #[test]
    fn an_unwritable_sidecar_does_not_make_an_unknown_cooldown_bypassable() {
        let cache = Cache::new();
        fs::create_dir(cache.file.with_extension("error.json")).unwrap();
        cache.fail(0, Error::Http(429));
        let blocked = cache.poll(30, true, || panic!("unknown cooldown was bypassed"));
        assert_eq!(blocked.failure, Some((instant(0), Error::Cache)));
        fs::remove_dir(cache.file.with_extension("error.json")).unwrap();
        assert_eq!(
            cache.poll(300, true, || Ok(success())).good,
            Some(instant(300))
        );
    }

    fn success_as_result() -> Result<Data, Error> {
        Ok(success())
    }
}

#[cfg(test)]
mod retry_deadline_tests {
    use super::*;
    use chrono::Duration;

    fn start() -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 123_456_789).unwrap()
    }

    fn fail(path: &Path, error: Error) -> PollReport {
        let at = start();
        poll_at(path, at, false, || Reading {
            at,
            result: Err(error),
        })
    }

    #[test]
    fn ordinary_failure_shares_the_fifteen_second_retry_boundary() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("copilot.json");
        let first = fail(&path, Error::Timeout);
        let retry = start() + Duration::seconds(15);
        assert_eq!(first.retry_at, Some(retry));
        let peer = poll_at(&path, retry - Duration::milliseconds(1), true, || {
            panic!("too early")
        });
        assert_eq!(peer.retry_at, first.retry_at);
        let ready = poll_at(&path, retry, true, || Reading {
            at: retry,
            result: Ok(Data::Quotas(vec![])),
        });
        assert!(ready.good.is_some());
        assert_eq!(ready.retry_at, None);
    }

    #[test]
    fn http_429_reports_the_exact_persisted_schedule_to_a_locked_peer() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("openrouter.json");
        let first = fail(&path, Error::Http(429));
        let lock = Gate::lock(&path).unwrap().unwrap();
        let (deadline, _) = lock.schedule(start()).unwrap();
        assert_eq!(first.retry_at, Some(deadline));
        let peer = poll_at(&path, start() + Duration::seconds(30), true, || {
            panic!("still locked")
        });
        assert_eq!(peer.retry_at, first.retry_at);
        drop(lock);
        let peer = poll_at(&path, start() + Duration::seconds(30), true, || {
            panic!("rate limited")
        });
        assert_eq!(peer.retry_at, first.retry_at);
    }

    #[test]
    fn http_429_uses_a_recorded_deadline_different_from_the_default_backoff() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("openrouter.json");
        fail(&path, Error::Http(429));
        let next = DateTime::from_timestamp(1_800_000_120, 0).unwrap();
        let gate = Gate::lock(&path).unwrap().unwrap();
        gate.finish(Some(next), 1).unwrap();
        drop(gate);

        let peer = poll_at(&path, start() + Duration::seconds(30), true, || {
            panic!("a persisted rate limit must not be bypassed")
        });
        assert_eq!(peer.retry_at, Some(next));
    }

    #[test]
    fn unknown_failure_uses_the_recorded_schedule() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("antigravity.json");
        std::fs::create_dir(path.with_extension("error.json")).unwrap();
        let first = fail(&path, Error::Timeout);
        let lock = Gate::lock(&path).unwrap().unwrap();
        let (deadline, _) = lock.schedule(start()).unwrap();
        let peer = poll_at(&path, start() + Duration::seconds(30), true, || {
            panic!("unknown cause")
        });
        assert_eq!(peer.retry_at, Some(deadline));
        assert_eq!(peer.active_failure().map(|f| f.error), Some(Error::Cache));
        drop(lock);
        let peer = poll_at(&path, deadline - Duration::milliseconds(1), true, || {
            panic!("too early")
        });
        assert_eq!(peer.retry_at, Some(deadline));
        assert_eq!(first.retry_at, Some(deadline));
        // The panel that performed the failed fetch may still know its exact cause.
        assert_eq!(
            first.active_failure().map(|f| f.error),
            Some(Error::Timeout)
        );
    }

    #[test]
    fn direct_lm_studio_failure_allows_retry_after_fifteen_seconds() {
        let at = start();
        let report = PollReport::from_attempt(Reading {
            at,
            result: Err(Error::Http(429)),
        });
        assert_eq!(report.retry_at, Some(at + Duration::seconds(15)));
    }
}
