// SPDX-License-Identifier: GPL-3.0-or-later

//! Codex (ChatGPT) subscription quota, read locally from the session
//! rollout files. Only quota fields are extracted.
//!
//! Rollout files hold private conversations and can weigh hundreds of MB.
//! They are therefore never read whole: each file is scanned backwards from
//! its end, line by line, with bounded memory and a bounded read budget. Only
//! structs declaring the quota fields are deserialized and no raw line is
//! ever kept.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::Value;

use crate::provider::{
    DataSource, Provider, ProviderId, ProviderStatus, ProviderUsage, QuotaWindow, WindowKind,
};

/// Size of the blocks read from a file.
pub const BLOCK_SIZE: usize = 64 * 1024;
/// A line longer than this is skipped, never accumulated.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;
/// Maximum number of bytes read from one file in one pass.
pub const READ_BUDGET: u64 = 32 * 1024 * 1024;
/// Day directories (containing at least one rollout) examined, newest first.
pub const MAX_DAY_DIRS: usize = 10;
/// `.jsonl` files examined per poll.
pub const MAX_JSONL_FILES: usize = 5;
/// `.jsonl.zst` files examined when no `.jsonl` gave a result.
pub const MAX_ZST_FILES: usize = 2;

/// `$CODEX_HOME`, else `$HOME/.codex`.
pub fn default_home() -> Option<PathBuf> {
    default_home_from(std::env::var_os("CODEX_HOME"), std::env::var_os("HOME"))
}

/// Pure form of [`default_home`]: empty values count as unset.
pub fn default_home_from(codex_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    if let Some(h) = codex_home.filter(|h| !h.is_empty()) {
        return Some(PathBuf::from(h));
    }
    home.filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".codex"))
}

/// One quota window as captured, before any dependency on the current time.
#[derive(Debug, Clone, PartialEq)]
pub struct RawWindow {
    pub used_percent: f64,
    pub window_minutes: Option<u32>,
    pub resets_at: Option<DateTime<Utc>>,
}

/// The quota figures of one `token_count` line.
#[derive(Debug, Clone, PartialEq)]
pub struct QuotaSnapshot {
    pub limit_id: String,
    pub extra: Vec<QuotaSnapshot>,
    pub captured_at: DateTime<Utc>,
    pub plan: Option<String>,
    pub primary: Option<RawWindow>,
    pub secondary: Option<RawWindow>,
}

// Only the quota fields are declared: serde ignores everything else.
#[derive(Deserialize)]
struct LineDe {
    timestamp: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    payload: Option<PayloadDe>,
}

#[derive(Deserialize)]
struct PayloadDe {
    #[serde(rename = "type")]
    kind: Option<String>,
    rate_limits: Option<RateLimitsDe>,
}

#[derive(Deserialize)]
struct RateLimitsDe {
    limit_id: Option<String>,
    primary: Option<WindowDe>,
    secondary: Option<WindowDe>,
    plan_type: Option<String>,
}

#[derive(Deserialize)]
struct WindowDe {
    used_percent: Option<Value>,
    window_minutes: Option<Value>,
    resets_at: Option<Value>,
    resets_in_seconds: Option<Value>,
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn instant_from_secs(secs: f64) -> Option<DateTime<Utc>> {
    if !secs.is_finite() {
        return None;
    }
    // Values above 1e11 are milliseconds.
    let millis = if secs.abs() > 1e11 {
        secs
    } else {
        secs * 1000.0
    };
    if millis.abs() > 1e15 {
        return None;
    }
    DateTime::from_timestamp_millis(millis.round() as i64)
}

fn parse_window(w: WindowDe, captured_at: DateTime<Utc>) -> Option<RawWindow> {
    let used_percent = w.used_percent?.as_f64().filter(|p| p.is_finite())?;
    let window_minutes = w
        .window_minutes
        .and_then(|v| v.as_f64())
        .filter(|m| m.is_finite() && *m > 0.0 && *m <= f64::from(u32::MAX))
        .map(|m| m.round() as u32);
    let resets_at = match w.resets_at {
        Some(Value::Number(n)) => n.as_f64().and_then(instant_from_secs),
        Some(Value::String(s)) => DateTime::parse_from_rfc3339(&s)
            .ok()
            .map(|d| d.with_timezone(&Utc)),
        _ => None,
    }
    .or_else(|| {
        let secs = w.resets_in_seconds?.as_f64().filter(|s| s.is_finite())?;
        if secs.abs() > 1e10 {
            return None;
        }
        captured_at.checked_add_signed(Duration::milliseconds((secs * 1000.0) as i64))
    });
    Some(RawWindow {
        used_percent,
        window_minutes,
        resets_at,
    })
}

/// Parses one line; `None` when it is not a `token_count` event carrying at
/// least one valid window.
pub fn parse_line(line: &[u8], fallback: DateTime<Utc>) -> Option<QuotaSnapshot> {
    match classify_line(line, fallback) {
        Line::Quota(snapshot) => Some(snapshot),
        Line::NoQuota(_) | Line::Other => None,
    }
}

/// A `token_count` event that carries no quota window: `rate_limits` absent
/// or null, or present without any usable window (API key billing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoQuota {
    pub plan: Option<String>,
}

/// What one rollout line says about the quotas.
enum Line {
    Quota(QuotaSnapshot),
    NoQuota(NoQuota),
    /// Not a `token_count` event.
    Other,
}

fn classify_line(line: &[u8], fallback: DateTime<Utc>) -> Line {
    match classify(line, fallback) {
        Some(line) => line,
        None => Line::Other,
    }
}

fn classify(line: &[u8], fallback: DateTime<Utc>) -> Option<Line> {
    if !contains(line, b"\"token_count\"") {
        return None;
    }
    let de: LineDe = serde_json::from_slice(line).ok()?;
    if de.kind.as_deref() != Some("event_msg") {
        return None;
    }
    let payload = de.payload?;
    if payload.kind.as_deref() != Some("token_count") {
        return None;
    }
    let Some(limits) = payload.rate_limits else {
        return Some(Line::NoQuota(NoQuota { plan: None }));
    };
    let captured_at = de
        .timestamp
        .and_then(|t| DateTime::parse_from_rfc3339(&t).ok())
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or(fallback);
    let primary = limits.primary.and_then(|w| parse_window(w, captured_at));
    let secondary = limits.secondary.and_then(|w| parse_window(w, captured_at));
    if primary.is_none() && secondary.is_none() {
        return Some(Line::NoQuota(NoQuota {
            plan: limits.plan_type,
        }));
    }
    Some(Line::Quota(QuotaSnapshot {
        limit_id: limits.limit_id.unwrap_or_else(|| "codex".into()),
        extra: Vec::new(),
        captured_at,
        plan: limits.plan_type,
        primary,
        secondary,
    }))
}

/// Outcome of one backward scan.
#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    /// The most recent valid snapshot in the scanned range.
    pub snapshot: Option<QuotaSnapshot>,
    /// The most recent `token_count` event without quota met before the
    /// scan ended. Only meaningful when no snapshot exists anywhere.
    pub no_quota: Option<NoQuota>,
    /// Offset just after the last `\n` of the file (or the lower bound of the
    /// scan when none was met): everything before it is complete lines.
    pub complete_end: u64,
}

/// Scans `reader` backwards over `[stop_at, len)`: from the end, block by
/// block, line by line from the most recent to the oldest. The first valid
/// snapshot met is returned. `stop_at` must be 0 or the offset right after a
/// `\n`. Reads at most [`READ_BUDGET`] bytes (plus one block) and keeps at
/// most [`MAX_LINE_BYTES`] of line data in memory. I/O errors end the scan.
pub fn scan_backwards<R: Read + Seek>(
    reader: &mut R,
    len: u64,
    stop_at: u64,
    fallback: DateTime<Utc>,
) -> Scan {
    let mut complete_end: Option<u64> = None;
    let mut pos = len;
    let mut consumed: u64 = 0;
    // Bytes of the line whose start has not been seen yet (forward order).
    let mut carry: Vec<u8> = Vec::new();
    let mut skipping = false;
    let mut buf = vec![0u8; BLOCK_SIZE];

    let mut no_quota: Option<NoQuota> = None;
    let finish =
        |snapshot: Option<QuotaSnapshot>, no_quota: Option<NoQuota>, complete_end: Option<u64>| {
            Scan {
                snapshot,
                no_quota,
                complete_end: complete_end.unwrap_or(stop_at),
            }
        };

    while pos > stop_at {
        if consumed >= READ_BUDGET {
            return finish(None, no_quota, complete_end);
        }
        let start = pos.saturating_sub(BLOCK_SIZE as u64).max(stop_at);
        let n = (pos - start) as usize;
        if reader.seek(SeekFrom::Start(start)).is_err() || reader.read_exact(&mut buf[..n]).is_err()
        {
            return finish(None, no_quota, complete_end);
        }
        consumed += n as u64;
        pos = start;
        let block = &buf[..n];
        let mut end = n;
        loop {
            match block[..end].iter().rposition(|b| *b == b'\n') {
                Some(i) => {
                    if complete_end.is_none() {
                        complete_end = Some(start + i as u64 + 1);
                    }
                    let piece = &block[i + 1..end];
                    if !skipping && carry.len() + piece.len() <= MAX_LINE_BYTES {
                        let mut line = Vec::with_capacity(carry.len() + piece.len());
                        line.extend_from_slice(piece);
                        line.extend_from_slice(&carry);
                        match classify_line(&line, fallback) {
                            Line::Quota(s) => return finish(Some(s), no_quota, complete_end),
                            // Lines are met from the most recent: keep the first.
                            Line::NoQuota(n) => {
                                no_quota.get_or_insert(n);
                            }
                            Line::Other => {}
                        }
                    }
                    carry.clear();
                    skipping = false;
                    end = i;
                }
                None => {
                    let piece = &block[..end];
                    if !skipping {
                        if carry.len() + piece.len() > MAX_LINE_BYTES {
                            skipping = true;
                            carry.clear();
                        } else {
                            let mut line = Vec::with_capacity(carry.len() + piece.len());
                            line.extend_from_slice(piece);
                            line.extend_from_slice(&carry);
                            carry = line;
                        }
                    }
                    break;
                }
            }
        }
    }
    // `carry` now holds a line starting exactly at `stop_at`.
    let snapshot = if skipping {
        None
    } else {
        match classify_line(&carry, fallback) {
            Line::Quota(s) => Some(s),
            Line::NoQuota(n) => {
                no_quota.get_or_insert(n);
                None
            }
            Line::Other => None,
        }
    };
    finish(snapshot, no_quota, complete_end)
}

/// Streams a zstd-compressed rollout and keeps the last valid snapshot, and
/// the last `token_count` event without quota.
fn scan_zst<R: Read>(
    source: R,
    fallback: DateTime<Utc>,
) -> (Option<QuotaSnapshot>, Option<NoQuota>) {
    let Ok(mut decoder) = ruzstd::decoding::StreamingDecoder::new(source) else {
        return (None, None);
    };
    let mut buf = vec![0u8; BLOCK_SIZE];
    let mut line: Vec<u8> = Vec::new();
    let mut skipping = false;
    let mut last = None;
    let mut no_quota = None;
    let mut handle = |line: &mut Vec<u8>, skipping: &mut bool| {
        if !*skipping {
            match classify_line(line, fallback) {
                Line::Quota(s) => last = Some(s),
                Line::NoQuota(n) => no_quota = Some(n),
                Line::Other => {}
            }
        }
        line.clear();
        *skipping = false;
    };
    loop {
        let n = match decoder.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let mut rest = &buf[..n];
        while !rest.is_empty() {
            match rest.iter().position(|b| *b == b'\n') {
                Some(i) => {
                    if !skipping && line.len() + i <= MAX_LINE_BYTES {
                        line.extend_from_slice(&rest[..i]);
                    } else {
                        skipping = true;
                    }
                    handle(&mut line, &mut skipping);
                    rest = &rest[i + 1..];
                }
                None => {
                    if !skipping && line.len() + rest.len() <= MAX_LINE_BYTES {
                        line.extend_from_slice(rest);
                    } else {
                        skipping = true;
                        line.clear();
                    }
                    break;
                }
            }
        }
    }
    handle(&mut line, &mut skipping);
    (last, no_quota)
}

/// Counts the bytes read through it.
struct CountingFile<'a> {
    file: File,
    counter: &'a mut u64,
}

impl Read for CountingFile<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read(buf)?;
        *self.counter += n as u64;
        Ok(n)
    }
}

impl Seek for CountingFile<'_> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.file.seek(pos)
    }
}

#[derive(Debug, Clone)]
struct CacheEntry {
    size: u64,
    mtime: Option<SystemTime>,
    complete_end: u64,
    snapshot: Option<QuotaSnapshot>,
    no_quota: Option<NoQuota>,
}

#[derive(Debug, Clone)]
struct Candidate {
    path: PathBuf,
    size: u64,
    mtime: Option<SystemTime>,
}

/// Reads the latest quota figures written by Codex.
#[derive(Debug)]
pub struct CodexProvider {
    home: Option<PathBuf>,
    own_cache_file: Option<PathBuf>,
    cache: HashMap<PathBuf, CacheEntry>,
    bytes_read: u64,
}

impl CodexProvider {
    /// `home` is the Codex home directory; `None` means Codex is absent.
    pub fn new(home: Option<PathBuf>) -> Self {
        Self {
            home,
            own_cache_file: None,
            cache: HashMap::new(),
            bytes_read: 0,
        }
    }

    /// Adds the applet's own poller cache (see [`crate::codex_usage`]) as a
    /// second source. `None` (the default) ignores it.
    pub fn with_own_cache(mut self, file: Option<PathBuf>) -> Self {
        self.own_cache_file = file;
        self
    }

    /// Total number of rollout bytes read from disk by this provider so far
    /// (compressed bytes for `.zst` files).
    pub fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    /// Quota figures of one file, and its most recent `token_count` event
    /// without quota.
    fn snapshot_of(
        &mut self,
        c: &Candidate,
        zst: bool,
    ) -> (Option<QuotaSnapshot>, Option<NoQuota>) {
        if let Some(e) = self.cache.get(&c.path)
            && e.size == c.size
            && e.mtime == c.mtime
        {
            return (e.snapshot.clone(), e.no_quota.clone());
        }
        let fallback = c
            .mtime
            .map(DateTime::<Utc>::from)
            .unwrap_or(DateTime::UNIX_EPOCH);
        let file = File::open(&c.path).ok();
        let entry = if zst {
            let (snapshot, no_quota) = match file {
                Some(file) => scan_zst(
                    CountingFile {
                        file,
                        counter: &mut self.bytes_read,
                    },
                    fallback,
                ),
                None => (None, None),
            };
            CacheEntry {
                size: c.size,
                mtime: c.mtime,
                complete_end: c.size,
                snapshot,
                no_quota,
            }
        } else {
            let Some(file) = file else {
                return (None, None);
            };
            let previous = self.cache.get(&c.path).cloned();
            let (stop_at, old, old_no_quota) = match previous {
                Some(p) if c.size > p.size => (p.complete_end.min(c.size), p.snapshot, p.no_quota),
                _ => (0, None, None),
            };
            let mut reader = CountingFile {
                file,
                counter: &mut self.bytes_read,
            };
            let scan = scan_backwards(&mut reader, c.size, stop_at, fallback);
            CacheEntry {
                size: c.size,
                mtime: c.mtime,
                complete_end: scan.complete_end,
                snapshot: scan.snapshot.or(old),
                // The new lines are more recent than the cached ones.
                no_quota: scan.no_quota.or(old_no_quota),
            }
        };
        let found = (entry.snapshot.clone(), entry.no_quota.clone());
        self.cache.insert(c.path.clone(), entry);
        found
    }
}

pub(crate) fn numeric_dirs(dir: &Path) -> Vec<(u32, PathBuf)> {
    let mut out: Vec<(u32, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let n = e.file_name().to_str()?.parse::<u32>().ok()?;
            Some((n, e.path()))
        })
        .collect();
    out.sort_by_key(|a| std::cmp::Reverse(a.0));
    out
}

/// Rollout candidates: `(jsonl, zst)`, before ordering and truncation.
fn collect_candidates(sessions: &Path) -> (Vec<Candidate>, Vec<Candidate>) {
    let mut jsonl = Vec::new();
    let mut zst = Vec::new();
    let mut day_dirs = 0;
    'outer: for (_, year) in numeric_dirs(sessions) {
        for (_, month) in numeric_dirs(&year) {
            for (_, day) in numeric_dirs(&month) {
                let mut names: Vec<(String, Candidate)> = Vec::new();
                for entry in fs::read_dir(&day).into_iter().flatten().flatten() {
                    let Ok(name) = entry.file_name().into_string() else {
                        continue;
                    };
                    if !name.starts_with("rollout-")
                        || !(name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"))
                    {
                        continue;
                    }
                    let Ok(meta) = entry.metadata() else { continue };
                    if !meta.is_file() {
                        continue;
                    }
                    names.push((
                        name,
                        Candidate {
                            path: entry.path(),
                            size: meta.len(),
                            mtime: meta.modified().ok(),
                        },
                    ));
                }
                if names.is_empty() {
                    continue;
                }
                let plain: HashSet<&str> = names
                    .iter()
                    .map(|(n, _)| n.as_str())
                    .filter(|n| n.ends_with(".jsonl"))
                    .collect();
                let dropped: HashSet<String> = names
                    .iter()
                    .filter_map(|(n, _)| n.strip_suffix(".zst"))
                    .filter(|base| plain.contains(base))
                    .map(|b| format!("{b}.zst"))
                    .collect();
                for (name, c) in names {
                    if dropped.contains(&name) {
                        continue;
                    }
                    if name.ends_with(".zst") {
                        zst.push((name, c));
                    } else {
                        jsonl.push((name, c));
                    }
                }
                day_dirs += 1;
                if day_dirs >= MAX_DAY_DIRS {
                    break 'outer;
                }
            }
        }
    }
    // Newest mtime first, then name descending.
    jsonl.sort_by(|a, b| b.1.mtime.cmp(&a.1.mtime).then_with(|| b.0.cmp(&a.0)));
    zst.sort_by(|a, b| b.0.cmp(&a.0));
    (
        jsonl
            .into_iter()
            .take(MAX_JSONL_FILES)
            .map(|x| x.1)
            .collect(),
        zst.into_iter().take(MAX_ZST_FILES).map(|x| x.1).collect(),
    )
}

/// A window with the time it was captured.
type Captured<'a> = (&'a RawWindow, DateTime<Utc>);

fn build_usage(plan: Option<String>, raws: &[Captured<'_>], now: DateTime<Utc>) -> ProviderUsage {
    let mut windows: Vec<(usize, QuotaWindow)> = Vec::new();
    let mut first_kind = None;
    for (i, (raw, captured_at)) in raws.iter().enumerate() {
        // The kind comes from the length alone, never from the position:
        // `primary` is a month on a free plan and a session on a paid one.
        let mut kind = WindowKind::from_minutes(raw.window_minutes);
        if first_kind == Some(kind) {
            kind = WindowKind::Other;
        }
        first_kind.get_or_insert(kind);
        windows.push((
            i,
            QuotaWindow::from_capture(
                kind,
                raw.window_minutes,
                raw.used_percent as f32,
                raw.resets_at,
                *captured_at,
                now,
            ),
        ));
    }
    // Shortest first; unknown lengths last, in primary then secondary order.
    windows.sort_by_key(|(i, w)| (w.window_minutes.unwrap_or(u32::MAX), *i));
    ProviderUsage {
        plan,
        windows: windows.into_iter().map(|(_, w)| w).collect(),
    }
}

/// Windows of a snapshot in position order. A null window (`secondary` on a
/// free plan) is normal: no entry.
fn captured_windows(s: &QuotaSnapshot) -> Vec<Captured<'_>> {
    [&s.primary, &s.secondary]
        .into_iter()
        .flatten()
        .map(|w| (w, s.captured_at))
        .collect()
}

/// Merges the own cache and the session-file snapshot. The own cache is only
/// written after a successful live reply, so when it exists it is
/// authoritative up to its capture time: every session-file window not
/// strictly newer than it is dropped, whatever its length (a live "no
/// limit" or a different set of windows replaces older file data). Remaining
/// windows are matched by length: the latest capture wins (tie: own cache).
/// Windows of unknown length come from the fresher source only. Without own
/// cache, the session file is used as is.
fn merge_windows<'a>(
    own: Option<&'a QuotaSnapshot>,
    file: Option<&'a QuotaSnapshot>,
) -> Vec<Captured<'a>> {
    let own_w = own.map(captured_windows).unwrap_or_default();
    let mut file_w = file.map(captured_windows).unwrap_or_default();
    if let Some(o) = own {
        file_w.retain(|(_, at)| *at > o.captured_at);
    }
    let mut out: Vec<Captured<'a>> = Vec::new();
    let mut lengths: Vec<u32> = Vec::new();
    for (w, _) in own_w.iter().chain(file_w.iter()) {
        if let Some(m) = w.window_minutes
            && !lengths.contains(&m)
        {
            lengths.push(m);
        }
    }
    let pick = |m: u32| {
        let of =
            |v: &Vec<Captured<'a>>| v.iter().find(|(w, _)| w.window_minutes == Some(m)).copied();
        match (of(&own_w), of(&file_w)) {
            (Some(a), Some(b)) => Some(if b.1 > a.1 { b } else { a }),
            (a, b) => a.or(b),
        }
    };
    out.extend(lengths.into_iter().filter_map(pick));
    // Unknown lengths: whole set from the fresher source (tie: own).
    let unknown = |v: &Vec<Captured<'a>>| {
        v.iter()
            .filter(|(w, _)| w.window_minutes.is_none())
            .copied()
            .collect::<Vec<_>>()
    };
    let (u_own, u_file) = (unknown(&own_w), unknown(&file_w));
    match (u_own.first(), u_file.first()) {
        (Some(a), Some(b)) if b.1 > a.1 => out.extend(u_file),
        (Some(_), _) => out.extend(u_own),
        (None, _) => out.extend(u_file),
    }
    out
}

impl Provider for CodexProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Codex
    }

    fn source(&self) -> DataSource {
        DataSource::Local
    }

    fn poll(&mut self, now: DateTime<Utc>) -> ProviderStatus {
        let Some(home) = self.home.clone() else {
            return ProviderStatus::Absent;
        };
        let (jsonl, zst) = collect_candidates(&home.join("sessions"));
        let keep: HashSet<&PathBuf> = jsonl.iter().chain(zst.iter()).map(|c| &c.path).collect();
        self.cache.retain(|p, _| keep.contains(p));

        // Files are visited from the most recent: the first quota found
        // wins. Without any, the most recent `token_count` event without
        // quota says that Codex is in use on an account that has none.
        let mut found = None;
        let mut no_quota: Option<NoQuota> = None;
        for (c, is_zst) in jsonl
            .iter()
            .map(|c| (c, false))
            .chain(zst.iter().map(|c| (c, true)))
        {
            let (snapshot, without) = self.snapshot_of(c, is_zst);
            if let Some(s) = snapshot {
                found = Some(s);
                break;
            }
            if no_quota.is_none() {
                no_quota = without;
            }
        }
        let own = self
            .own_cache_file
            .as_deref()
            .and_then(crate::codex_usage::read_cache);
        let mut windows = Vec::new();
        let latest = found
            .as_ref()
            .filter(|s| own.as_ref().is_none_or(|o| s.captured_at > o.captured_at));
        // Do not splice a newer session from another plan into older live limits.
        let incompatible = latest
            .and_then(|s| s.plan.as_ref())
            .zip(own.as_ref().and_then(|o| o.plan.as_ref()))
            .is_some_and(|(a, b)| a != b);
        let buckets: Vec<_> = own
            .iter()
            .filter(|_| !incompatible)
            .flat_map(|o| std::iter::once(o).chain(&o.extra))
            .collect();
        let mut append =
            |live: Option<&QuotaSnapshot>, session: Option<&QuotaSnapshot>, id: &str| {
                let merged = merge_windows(live, session);
                let mut u = build_usage(None, &merged, now);
                for w in &mut u.windows {
                    w.limit_id = id.to_owned();
                    w.origin = if live.is_some_and(|o| o.captured_at == w.captured_at) {
                        "app-server"
                    } else {
                        "session"
                    };
                    if id != "codex" {
                        w.label = format!("{} {}", id, w.label);
                    }
                }
                windows.extend(u.windows);
            };
        for b in &buckets {
            append(
                Some(b),
                latest.filter(|s| s.limit_id == b.limit_id),
                &b.limit_id,
            );
        }
        if let Some(s) = latest
            && !buckets.iter().any(|b| b.limit_id == s.limit_id)
        {
            append(None, Some(s), &s.limit_id);
        }
        if !windows.is_empty() {
            let plan = latest
                .and_then(|s| s.plan.clone())
                .or_else(|| own.as_ref()?.plan.clone())
                .or_else(|| found.as_ref()?.plan.clone());
            return ProviderStatus::Available(ProviderUsage { plan, windows });
        }
        // No window survives: the own cache (a successful live reply) says
        // "no limit" and no session-file window is newer than it, or only a
        // quota-less event exists.
        match (own, no_quota) {
            (Some(o), n) => ProviderStatus::NoQuota {
                plan: o.plan.or_else(|| n.and_then(|n| n.plan)),
            },
            (None, Some(n)) => ProviderStatus::NoQuota { plan: n.plan },
            (None, None) => ProviderStatus::Absent,
        }
    }
}
