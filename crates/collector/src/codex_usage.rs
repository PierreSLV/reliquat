// SPDX-License-Identifier: GPL-3.0-or-later

//! Optional second source of Codex subscription quotas: the local
//! `codex app-server` (JSON-RPC over stdio, method `account/rateLimits/read`).
//! Opt-in (`[codex] app_server_usage`).
//!
//! Codex authenticates and renews its own token: this module never reads
//! `~/.codex/auth.json` nor handles any token, and talks to no network
//! itself. Rules kept here:
//!
//! - only `planType` and the two windows are kept; the account identifier,
//!   error messages and every other key of the reply are dropped at once;
//! - one `codex app-server` run per poll, always reaped;
//! - only the plan and the two windows are written to the cache file.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::codex::{QuotaSnapshot, RawWindow};
use crate::discovery::find_binary;
use crate::poll_gate::{MIN_INTERVAL, backoff, write_private};
use crate::rate_limits;

/// Total time allowed for one `codex app-server` exchange.
pub const READ_TIMEOUT: Duration = Duration::from_secs(20);
/// Time given to the process to exit after its stdin is closed.
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// A longer line from the server is ignored.
const MAX_LINE: usize = 1024 * 1024;
const REQUEST_ID: i64 = 2;

/// `<cache dir>/reliquat/codex_usage.json`.
pub fn default_cache_file() -> Option<PathBuf> {
    Some(
        rate_limits::cache_dir()?
            .join("reliquat")
            .join("codex_usage.json"),
    )
}

/// Why a read failed. Never holds any message text from Codex.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// No `codex` executable found.
    NotInstalled,
    /// No reply within the time limit.
    Timeout,
    /// Codex answered with an error, or closed the connection.
    Rpc,
    /// The reply is not the expected document.
    InvalidReply,
}

/// Provides the raw `rateLimits` JSON document.
pub trait RateLimitsSource {
    /// The `result.rateLimits` object of the reply, as JSON text (the whole
    /// `result` object is also accepted by [`parse_rate_limits`]).
    fn read(&self) -> Result<String, ReadError>;
}

/// The real source: runs `codex app-server`.
#[derive(Debug, Clone)]
pub struct AppServerSource {
    binary: Option<PathBuf>,
    timeout: Duration,
}

impl Default for AppServerSource {
    fn default() -> Self {
        Self::new()
    }
}

impl AppServerSource {
    /// Looks `codex` up in `$PATH`, then `$HOME/.local/bin`, at each read.
    pub fn new() -> Self {
        Self {
            binary: None,
            timeout: READ_TIMEOUT,
        }
    }

    /// Uses this executable instead of looking `codex` up.
    pub fn with_binary(binary: PathBuf) -> Self {
        Self {
            binary: Some(binary),
            timeout: READ_TIMEOUT,
        }
    }

    /// Replaces the total timeout.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

/// Reads one line of at most [`MAX_LINE`] bytes; longer lines are skipped
/// whole. `None` at end of stream.
fn next_line<R: BufRead>(reader: &mut R, buf: &mut Vec<u8>) -> Option<bool> {
    buf.clear();
    let mut too_long = false;
    loop {
        let mut chunk = Vec::new();
        let n = reader
            .by_ref()
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut chunk)
            .ok()?;
        if n == 0 {
            // End of stream: a last line without newline still counts.
            return (!buf.is_empty() || too_long).then_some(!too_long);
        }
        let complete = chunk.last() == Some(&b'\n');
        if !too_long {
            if buf.len() + chunk.len() > MAX_LINE + 1 {
                too_long = true;
                buf.clear();
            } else {
                buf.extend_from_slice(&chunk);
            }
        }
        if complete {
            return Some(!too_long);
        }
    }
}

/// Waits for the process to exit after its stdin was closed, then kills it.
/// Always reaps.
fn finish(mut child: Child) {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if start.elapsed() < EXIT_GRACE => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
    }
}

impl RateLimitsSource for AppServerSource {
    fn read(&self) -> Result<String, ReadError> {
        let binary = self
            .binary
            .clone()
            .or_else(|| find_binary("codex"))
            .ok_or(ReadError::NotInstalled)?;
        let mut child = crate::host::command(binary)
            .arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => ReadError::NotInstalled,
                _ => ReadError::Rpc,
            })?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            finish(child);
            return Err(ReadError::Rpc);
        };

        // Reader thread: forwards the id-2 reply only. It ends with the
        // process (end of stream) and is never joined.
        let (tx, rx) = mpsc::channel::<Value>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut buf = Vec::new();
            while let Some(ok) = next_line(&mut reader, &mut buf) {
                if !ok {
                    continue;
                }
                let Ok(value) = serde_json::from_slice::<Value>(&buf) else {
                    continue;
                };
                if value.get("id").and_then(Value::as_i64) == Some(REQUEST_ID) {
                    let _ = tx.send(value);
                    return;
                }
            }
        });

        let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "clientInfo":{"name":"reliquat","version":env!("CARGO_PKG_VERSION")}}});
        let initialized = json!({"jsonrpc":"2.0","method":"initialized"});
        let request = json!({"jsonrpc":"2.0","id":REQUEST_ID,"method":"account/rateLimits/read","params":null});
        let sent = writeln!(stdin, "{init}")
            .and_then(|()| writeln!(stdin, "{initialized}"))
            .and_then(|()| writeln!(stdin, "{request}"))
            .and_then(|()| stdin.flush());

        let reply = match sent {
            Ok(()) => rx.recv_timeout(self.timeout).map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => ReadError::Timeout,
                mpsc::RecvTimeoutError::Disconnected => ReadError::Rpc,
            }),
            Err(_) => Err(ReadError::Rpc),
        };
        drop(stdin);
        finish(child);

        let reply = reply?;
        if reply.get("error").is_some() {
            return Err(ReadError::Rpc);
        }
        match reply.get("result") {
            Some(Value::Object(result)) => match result.get("rateLimits") {
                Some(Value::Object(limits)) => Ok(json!({
                "rateLimits":limits,"rateLimitsByLimitId":result.get("rateLimitsByLimitId")
                })
                .to_string()),
                _ => Err(ReadError::InvalidReply),
            },
            _ => Err(ReadError::InvalidReply),
        }
    }
}

fn parse_window(value: Option<&Value>) -> Result<Option<RawWindow>, ReadError> {
    let obj = match value {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Object(obj)) => obj,
        Some(_) => return Err(ReadError::InvalidReply),
    };
    let used_percent = obj
        .get("usedPercent")
        .and_then(Value::as_f64)
        .filter(|p| p.is_finite())
        .ok_or(ReadError::InvalidReply)?;
    let window_minutes = match obj.get("windowDurationMins") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .filter(|m| *m > 0)
                .and_then(|m| u32::try_from(m).ok())
                .ok_or(ReadError::InvalidReply)?,
        ),
    };
    let resets_at = match obj.get("resetsAt") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_i64()
                .and_then(|s| DateTime::from_timestamp(s, 0))
                .ok_or(ReadError::InvalidReply)?,
        ),
    };
    Ok(Some(RawWindow {
        used_percent,
        window_minutes,
        resets_at,
    }))
}

/// Parses the `rateLimits` document (or the whole `result` containing it)
/// into the same snapshot type as the session files. Both windows `None`
/// means "no limit reported". Everything but the plan and the windows is
/// ignored.
pub fn parse_rate_limits(
    json: &str,
    captured_at: DateTime<Utc>,
) -> Result<QuotaSnapshot, ReadError> {
    let Ok(Value::Object(mut root)) = serde_json::from_str::<Value>(json) else {
        return Err(ReadError::InvalidReply);
    };
    let map = root.remove("rateLimitsByLimitId");
    if let Some(inner) = root.remove("rateLimits") {
        let Value::Object(inner) = inner else {
            return Err(ReadError::InvalidReply);
        };
        root = inner;
    }
    let limit_id = root
        .get("limitId")
        .and_then(Value::as_str)
        .unwrap_or("codex")
        .to_owned();
    let mut extra = Vec::new();
    if map.as_ref().is_some_and(|v| !v.is_null() && !v.is_object()) {
        return Err(ReadError::InvalidReply);
    }
    if let Some(Value::Object(buckets)) = map {
        for (id, bucket) in buckets {
            let Value::Object(mut obj) = bucket else {
                return Err(ReadError::InvalidReply);
            };
            if id == limit_id {
                root = obj;
                continue;
            }
            obj.remove("rateLimitsByLimitId");
            obj.remove("rateLimits");
            let mut snapshot = parse_rate_limits(&Value::Object(obj).to_string(), captured_at)?;
            snapshot.limit_id = id;
            extra.push(snapshot);
        }
    }
    let plan = match root.get("planType") {
        None | Some(Value::Null) => None,
        Some(Value::String(p)) => Some(p.clone()),
        Some(_) => return Err(ReadError::InvalidReply),
    };
    Ok(QuotaSnapshot {
        limit_id,
        extra,
        captured_at,
        plan,
        primary: parse_window(root.get("primary"))?,
        secondary: parse_window(root.get("secondary"))?,
    })
}

fn window_json(w: &RawWindow) -> Value {
    json!({
        "used_percent": w.used_percent,
        "window_minutes": w.window_minutes,
        "resets_at": w.resets_at.map(|t| t.timestamp()),
    })
}

fn cache_json(s: &QuotaSnapshot) -> String {
    cache_value(s).to_string()
}
fn cache_value(s: &QuotaSnapshot) -> Value {
    let mut obj = json!({
        "captured_at": s.captured_at.timestamp(),
        "plan": s.plan,
        "primary": s.primary.as_ref().map(window_json),
        "secondary": s.secondary.as_ref().map(window_json),
    });
    if s.limit_id != "codex" {
        obj["limit_id"] = json!(s.limit_id);
    }
    if !s.extra.is_empty() {
        obj["buckets"] = json!(s.extra.iter().map(cache_value).collect::<Vec<_>>());
    }
    obj
}

fn cache_window(value: Option<&Value>) -> Option<Option<RawWindow>> {
    let obj = match value {
        None | Some(Value::Null) => return Some(None),
        Some(Value::Object(obj)) => obj,
        Some(_) => return None,
    };
    let secs = |key: &str| match obj.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(v) => v.as_i64().map(Some),
    };
    Some(Some(RawWindow {
        used_percent: obj
            .get("used_percent")?
            .as_f64()
            .filter(|p| p.is_finite())?,
        window_minutes: secs("window_minutes")?.and_then(|m| u32::try_from(m).ok()),
        resets_at: secs("resets_at")?.and_then(|s| DateTime::from_timestamp(s, 0)),
    }))
}

fn parse_cache(json: &str) -> Option<QuotaSnapshot> {
    cache_bucket(&serde_json::from_str::<Value>(json).ok()?, true)
}
fn cache_bucket(value: &Value, top: bool) -> Option<QuotaSnapshot> {
    let root = value.as_object()?;
    let extra = match root.get("buckets") {
        None => vec![],
        Some(Value::Array(rows)) if top => rows
            .iter()
            .map(|row| cache_bucket(row, false))
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    Some(QuotaSnapshot {
        limit_id: root
            .get("limit_id")
            .and_then(Value::as_str)
            .unwrap_or("codex")
            .to_string(),
        extra,
        captured_at: DateTime::from_timestamp(root.get("captured_at")?.as_i64()?, 0)?,
        plan: root.get("plan").and_then(Value::as_str).map(str::to_owned),
        primary: cache_window(root.get("primary"))?,
        secondary: cache_window(root.get("secondary"))?,
    })
}

/// Reads the poller cache; `None` when missing or unusable.
pub fn read_cache(file: &Path) -> Option<QuotaSnapshot> {
    parse_cache(&rate_limits::read_content(file)?)
}

/// Result of one [`CodexUsagePoller::poll`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollOutcome {
    NotDue,
    NotInstalled,
    Updated,
    Failed(ReadError),
}

/// Reads the quotas at a polite rhythm and keeps the last good reading in a
/// cache file.
pub struct CodexUsagePoller<S: RateLimitsSource> {
    cache_file: PathBuf,
    source: S,
    next_attempt: Option<DateTime<Utc>>,
    failures: u32,
}

pub type DefaultCodexPoller = CodexUsagePoller<AppServerSource>;

/// Poller on the default cache file; `None` when it cannot be located.
pub fn default_poller() -> Option<DefaultCodexPoller> {
    Some(CodexUsagePoller::new(
        default_cache_file()?,
        AppServerSource::new(),
    ))
}

impl<S: RateLimitsSource> CodexUsagePoller<S> {
    pub fn new(cache_file: PathBuf, source: S) -> Self {
        Self {
            cache_file,
            source,
            next_attempt: None,
            failures: 0,
        }
    }

    /// One polling step: at most one `codex app-server` run.
    pub fn next_attempt(&self) -> Option<DateTime<Utc>> {
        self.next_attempt
    }
    pub fn poll(&mut self, now: DateTime<Utc>) -> PollOutcome {
        use crate::poll_gate::Gate;
        let gate = match Gate::enter(
            &self.cache_file,
            now,
            &mut self.next_attempt,
            &mut self.failures,
        ) {
            Ok(Some(g)) => g,
            Ok(None) => return PollOutcome::NotDue,
            Err(_) => {
                self.next_attempt = Some(now + MIN_INTERVAL);
                return PollOutcome::Failed(ReadError::InvalidReply);
            }
        };
        if let Some(next) = Gate::recent(read_cache(&self.cache_file).map(|s| s.captured_at), now) {
            self.next_attempt = Some(next);
            self.failures = 0;
            return PollOutcome::NotDue;
        }
        let outcome = self.fetch_due(now);
        if gate.finish(self.next_attempt, self.failures).is_err() {
            return PollOutcome::Failed(ReadError::InvalidReply);
        }
        outcome
    }
    fn fetch_due(&mut self, now: DateTime<Utc>) -> PollOutcome {
        let snapshot = match self
            .source
            .read()
            .and_then(|raw| parse_rate_limits(&raw, now))
        {
            Ok(snapshot) => snapshot,
            Err(ReadError::NotInstalled) => {
                // Not a failure: look again later, no backoff.
                self.next_attempt = Some(now + MIN_INTERVAL);
                return PollOutcome::NotInstalled;
            }
            Err(e) => return self.fail(now, e),
        };
        // A cache that cannot be written is reported as `InvalidReply` (no
        // better variant, and no detail kept).
        match write_private(&self.cache_file, cache_json(&snapshot).as_bytes()) {
            Ok(()) => {
                self.failures = 0;
                self.next_attempt = Some(now + MIN_INTERVAL);
                PollOutcome::Updated
            }
            Err(_) => self.fail(now, ReadError::InvalidReply),
        }
    }

    /// Records a failure and schedules the next attempt. The cache file is
    /// left as it is.
    fn fail(&mut self, now: DateTime<Utc>, error: ReadError) -> PollOutcome {
        self.failures = self.failures.saturating_add(1);
        self.next_attempt = Some(now + backoff(self.failures));
        PollOutcome::Failed(error)
    }
}
