// SPDX-License-Identifier: GPL-3.0-or-later

//! Claude Code subscription usage, read from local files only.
//!
//! Two sources are supported:
//!
//! - the status line cache: Claude Code passes its rate-limit state to the
//!   status line command, and the `reliquat-statusline` script saves it
//!   to `rate_limits.json` (each window carries its own `captured_at`);
//! - an optional `claude-usage-api.json`, written by an external script, with
//!   `five_hour` / `seven_day` objects holding `utilization` (0-100) and
//!   `resets_at` (RFC 3339, may be null). Its capture time is the file mtime.
//!
//! [`ClaudeProvider`] takes each window from the source that captured it last
//! (ties prefer the status line). This module itself
//! touches neither the network nor any credential.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use serde::Deserialize;
use serde_json::Value;

use crate::model::{RateLimitWindow, RateLimits};
use crate::provider::{
    DataSource, Provider, ProviderId, ProviderStatus, ProviderUsage, QuotaWindow, WindowKind,
};

/// Default location of the cache file written by the status line script:
/// `$XDG_CACHE_HOME/reliquat/rate_limits.json`, or the same under
/// `$HOME/.cache`. `None` when neither variable is set.
pub fn default_cache_file() -> Option<PathBuf> {
    Some(
        crate::host::cache_dir()?
            .join("reliquat")
            .join("rate_limits.json"),
    )
}

/// Default location of the optional usage file written by an external
/// script: `claude-usage-api.json` directly in `$XDG_CACHE_HOME`, or in
/// `$HOME/.cache`. `None` when neither variable is set.
pub fn default_api_file() -> Option<PathBuf> {
    Some(crate::host::cache_dir()?.join("claude-usage-api.json"))
}

pub(crate) fn cache_dir() -> Option<PathBuf> {
    let non_empty = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    match non_empty("XDG_CACHE_HOME") {
        Some(dir) => Some(PathBuf::from(dir)),
        None => Some(PathBuf::from(non_empty("HOME")?).join(".cache")),
    }
}

/// Largest cache file we agree to read (the real one is under 1 KiB).
pub(crate) const MAX_FILE_SIZE: u64 = 64 * 1024;

/// Highest file format version understood by this reader.
const SUPPORTED_VERSION: u64 = 1;

#[derive(Deserialize)]
struct RawFile {
    version: Option<Value>,
    five_hour: Option<Value>,
    seven_day: Option<Value>,
}

/// A window as captured, before any expiry rule is applied.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RawWindow {
    pub(crate) used_percentage: f64,
    pub(crate) resets_at: Option<DateTime<Utc>>,
    pub(crate) captured_at: DateTime<Utc>,
}

/// Both windows of the cache file as captured. `None` when the content is
/// unusable.
fn parse_raw(json: &str) -> Option<(Option<RawWindow>, Option<RawWindow>)> {
    let raw = serde_json::from_str::<RawFile>(json).ok()?;
    if is_unknown_version(raw.version.as_ref()) {
        return None;
    }
    Some((
        raw.five_hour.as_ref().and_then(raw_window),
        raw.seven_day.as_ref().and_then(raw_window),
    ))
}

/// Parses the content of the cache file. Windows whose reset time is not
/// after `now` are dropped. Unusable content yields empty limits.
pub fn parse(json: &str, now: DateTime<Utc>) -> RateLimits {
    let Some((five_hour, seven_day)) = parse_raw(json) else {
        return RateLimits::default();
    };
    RateLimits {
        five_hour: five_hour.and_then(|w| live(w, now)),
        seven_day: seven_day.and_then(|w| live(w, now)),
    }
}

/// True when `version` is present and greater than the supported one.
fn is_unknown_version(version: Option<&Value>) -> bool {
    match version {
        Some(Value::Number(n)) => n.as_u64().map_or_else(
            || n.as_f64().is_some_and(|f| f > 1.0),
            |v| v > SUPPORTED_VERSION,
        ),
        _ => false,
    }
}

/// Converts one window; `None` when invalid.
fn raw_window(value: &Value) -> Option<RawWindow> {
    let obj = value.as_object()?;
    Some(RawWindow {
        used_percentage: finite(obj.get("used_percentage")?)?,
        resets_at: Some(timestamp(obj.get("resets_at")?)?),
        captured_at: timestamp(obj.get("captured_at")?)?,
    })
}

/// Keeps a window only when it has not ended yet.
fn live(w: RawWindow, now: DateTime<Utc>) -> Option<RateLimitWindow> {
    let resets_at = w.resets_at?;
    if resets_at <= now {
        return None;
    }
    Some(RateLimitWindow {
        used_percent: w.used_percentage.clamp(0.0, 100.0) as f32,
        resets_at,
        captured_at: w.captured_at,
    })
}

/// A JSON number as a finite `f64`.
fn finite(value: &Value) -> Option<f64> {
    value.as_f64().filter(|f| f.is_finite())
}

/// Unix seconds (integer or float, fraction ignored) as a UTC date.
fn timestamp(value: &Value) -> Option<DateTime<Utc>> {
    let secs = match value.as_i64() {
        Some(i) => i,
        None => {
            let f = finite(value)?.floor();
            if f.abs() > 1e15 {
                return None;
            }
            f as i64
        }
    };
    DateTime::from_timestamp(secs, 0)
}

/// Content of the cache file, `None` when missing, too large or unreadable.
pub(crate) fn read_content(file: &Path) -> Option<String> {
    let meta = std::fs::metadata(file).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_SIZE {
        return None;
    }
    std::fs::read_to_string(file).ok()
}

/// Reads the cache file. A missing or unreadable file yields empty limits.
pub fn read(file: &Path, now: DateTime<Utc>) -> RateLimits {
    match read_content(file) {
        Some(content) => parse(&content, now),
        None => RateLimits::default(),
    }
}

/// Windows of the API usage file as captured. `None` when the content is
/// not a JSON object.
fn parse_api(json: &str, captured_at: DateTime<Utc>) -> Option<[Option<RawWindow>; 2]> {
    let Value::Object(root) = serde_json::from_str::<Value>(json).ok()? else {
        return None;
    };
    let window = |key: &str| api_window(root.get(key)?, captured_at);
    Some([window("five_hour"), window("seven_day")])
}

/// Converts one API window; `None` when invalid.
pub(crate) fn api_window(value: &Value, captured_at: DateTime<Utc>) -> Option<RawWindow> {
    let obj = value.as_object()?;
    let resets_at = match obj.get("resets_at") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            Some(DateTime::parse_from_rfc3339(text).ok()?.with_timezone(&Utc))
        }
        Some(_) => return None,
    };
    Some(RawWindow {
        used_percentage: finite(obj.get("utilization")?)?,
        resets_at,
        captured_at,
    })
}

/// A usable source: its windows (five hour, seven day) and its freshness.
pub(crate) type Candidate = (DateTime<Utc>, [Option<RawWindow>; 2]);

fn status_line_candidate(file: &Path) -> Option<Candidate> {
    let (five_hour, seven_day) = parse_raw(&read_content(file)?)?;
    let windows = [five_hour, seven_day];
    let freshest = windows.iter().flatten().map(|w| w.captured_at).max()?;
    Some((freshest, windows))
}

fn api_candidate(file: &Path) -> Option<Candidate> {
    let meta = std::fs::metadata(file).ok()?;
    let captured_at: DateTime<Utc> = meta.modified().ok()?.into();
    let windows = parse_api(&read_content(file)?, captured_at)?;
    if windows.iter().all(Option::is_none) {
        return None;
    }
    Some((captured_at, windows))
}

/// Claude Code subscription quotas, read from the status line cache file or
/// from the optional API usage file, whichever was
/// captured last, window by window.
#[derive(Debug)]
pub struct ClaudeProvider {
    cache_file: Option<PathBuf>,
    api_file: Option<PathBuf>,
}

impl ClaudeProvider {
    /// A file set to `None` disables that source; both `None` means no quota
    /// data is available.
    pub fn new(cache_file: Option<PathBuf>, api_file: Option<PathBuf>) -> Self {
        Self {
            cache_file,
            api_file,
        }
    }
}

impl Provider for ClaudeProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Claude
    }

    fn source(&self) -> DataSource {
        DataSource::Local
    }

    fn poll(&mut self, now: DateTime<Utc>) -> ProviderStatus {
        let none = [None, None];
        let status_line = self
            .cache_file
            .as_deref()
            .and_then(status_line_candidate)
            .map_or(none, |(_, windows)| windows);
        let api = self
            .api_file
            .as_deref()
            .and_then(api_candidate)
            .map_or(none, |(_, windows)| windows);
        // Each window comes from the source that captured it last: the status
        // line script keeps a window untouched until Claude Code reports a
        // higher figure, so one of its windows can be much older than the
        // other. Equal capture times prefer the status line.
        let freshest = |i: usize| {
            [(status_line[i], "statusline"), (api[i], "external")]
                .into_iter()
                .filter_map(|(w, id)| w.map(|w| (w, id)))
                .reduce(|a, b| {
                    if b.0.captured_at > a.0.captured_at {
                        b
                    } else {
                        a
                    }
                })
        };
        let (five_hour, seven_day) = (freshest(0), freshest(1));
        if five_hour.is_none() && seven_day.is_none() {
            return ProviderStatus::Absent;
        }
        let convert = |(w, origin): (RawWindow, &'static str), kind, minutes| {
            let mut q = QuotaWindow::from_capture(
                kind,
                Some(minutes),
                w.used_percentage as f32,
                w.resets_at,
                w.captured_at,
                now,
            );
            q.origin = origin;
            q
        };
        let windows: Vec<QuotaWindow> = [
            five_hour.map(|w| convert(w, WindowKind::Session, 300)),
            seven_day.map(|w| convert(w, WindowKind::Weekly, 10_080)),
        ]
        .into_iter()
        .flatten()
        .collect();
        ProviderStatus::Available(ProviderUsage {
            plan: None,
            windows,
        })
    }
}
