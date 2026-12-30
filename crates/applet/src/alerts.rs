// SPDX-License-Identifier: GPL-3.0-or-later
//! Observe confirmed readings only. Never infer a refill from a clock tick.
use crate::arrangement::{HomeItem, HomeOrder};
use crate::{fl, summary};
use collector::{ProviderId, Snapshot, WindowKind, extra::Source as ExtraSource};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pin {
    #[default]
    Auto,
    Claude,
    Codex,
    Gpu,
    Ollama,
    Copilot,
    Antigravity,
    LmStudio,
    OpenRouter,
}
impl Pin {
    pub fn extra(self) -> Option<ExtraSource> {
        match self {
            Self::Copilot => Some(ExtraSource::Copilot),
            Self::Antigravity => Some(ExtraSource::Antigravity),
            Self::LmStudio => Some(ExtraSource::LmStudio),
            Self::OpenRouter => Some(ExtraSource::OpenRouter),
            _ => None,
        }
    }
    /// A local resource: shown in the panel without a quota.
    pub fn local(self) -> bool {
        matches!(self, Self::Gpu | Self::Ollama | Self::LmStudio)
    }
}
impl From<ProviderId> for Pin {
    fn from(id: ProviderId) -> Self {
        match id {
            ProviderId::Claude => Self::Claude,
            ProviderId::Codex => Self::Codex,
        }
    }
}
impl From<ExtraSource> for Pin {
    fn from(id: ExtraSource) -> Self {
        match id {
            ExtraSource::Copilot => Self::Copilot,
            ExtraSource::Antigravity => Self::Antigravity,
            ExtraSource::LmStudio => Self::LmStudio,
            ExtraSource::OpenRouter => Self::OpenRouter,
        }
    }
}
/// A source unknown to this version falls back to the automatic choice
/// instead of discarding every other preference.
fn known_pin<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Pin, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(Pin::deserialize(value).unwrap_or_default())
}
/// Limits shown in the panel for a subscription that has both.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelQuotas {
    Session,
    Week,
    #[default]
    Both,
}
fn known_quotas<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<PanelQuotas, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(PanelQuotas::deserialize(value).unwrap_or_default())
}
/// Keeps the default of a source this list does not know yet.
fn known_folds<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<[bool; 5], D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let mut folded = Settings::default().folded;
    for (fold, value) in folded
        .iter_mut()
        .zip(value.as_array().into_iter().flatten())
    {
        *fold = value.as_bool().unwrap_or(*fold);
    }
    Ok(folded)
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    /// Panel source, limited to the names 0.9.1 can read. See `panel`.
    #[serde(deserialize_with = "known_pin")]
    pub pin: Pin,
    /// Integration shown in the panel, `Auto` when there is none. Kept apart
    /// so that a rollback to 0.9.1 still reads every other preference.
    #[serde(deserialize_with = "known_pin")]
    pub integration: Pin,
    pub hidden_home: [bool; 4],
    pub order: HomeOrder,
    /// Home entries reduced to one line: Claude, ChatGPT, Copilot,
    /// Antigravity, OpenRouter.
    #[serde(deserialize_with = "known_folds")]
    pub folded: [bool; 5],
    #[serde(deserialize_with = "known_quotas")]
    pub panel_quotas: PanelQuotas,
    pub remaining: bool,
    pub clock: bool,
    /// Panel without its text. `bare` also removes the logo.
    pub compact: bool,
    pub bare: bool,
    pub combined: bool,
    pub claude: bool,
    pub codex: bool,
    pub session: bool,
    pub weekly: bool,
    pub other: bool,
    pub renew: bool,
    pub predictive: bool,
    pub gpu: bool,
    pub server: bool,
    pub warn: u8,
    pub critical: u8,
    pub until: i64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            pin: Pin::Auto,
            integration: Pin::Auto,
            hidden_home: [false; 4],
            order: HomeOrder::default(),
            folded: [false, false, true, true, true],
            panel_quotas: PanelQuotas::Both,
            remaining: false,
            clock: false,
            compact: false,
            bare: false,
            combined: false,
            claude: false,
            codex: false,
            session: true,
            weekly: true,
            other: true,
            renew: false,
            predictive: false,
            gpu: false,
            server: false,
            warn: 75,
            critical: 90,
            until: 0,
        }
    }
}
impl Settings {
    /// The source chosen for the panel.
    pub fn panel(&self) -> Pin {
        if self.integration == Pin::Auto {
            self.pin
        } else {
            self.integration
        }
    }
    pub fn with_panel(self, pin: Pin) -> Self {
        let (pin, integration) = if pin.extra().is_some() {
            (Pin::Auto, pin)
        } else {
            (pin, Pin::Auto)
        };
        Self {
            pin,
            integration,
            ..self
        }
    }
    pub fn home_visible(&self, pin: Pin) -> bool {
        Self::home_index(pin).is_none_or(|i| !self.hidden_home[i])
    }
    fn home_index(pin: Pin) -> Option<usize> {
        Some(match pin {
            Pin::Claude => 0,
            Pin::Codex => 1,
            Pin::Gpu => 2,
            Pin::Ollama => 3,
            _ => return None,
        })
    }
    pub fn toggle_home(mut self, pin: Pin) -> Self {
        if let Some(i) = Self::home_index(pin) {
            self.hidden_home[i] = !self.hidden_home[i];
        }
        self
    }
    pub fn home_provider(&self, id: ProviderId) -> bool {
        self.home_visible(id.into())
    }
    fn fold_index(item: HomeItem) -> Option<usize> {
        match item {
            HomeItem::Claude => Some(0),
            HomeItem::Codex => Some(1),
            HomeItem::Copilot => Some(2),
            HomeItem::Antigravity => Some(3),
            HomeItem::OpenRouter => Some(4),
            HomeItem::Local => None,
        }
    }
    pub fn folded(&self, item: HomeItem) -> bool {
        Self::fold_index(item).is_some_and(|i| self.folded[i])
    }
    pub fn toggle_fold(mut self, item: HomeItem) -> Self {
        if let Some(i) = Self::fold_index(item) {
            self.folded[i] = !self.folded[i];
        }
        self
    }
    /// Same settings apart from how the home page is laid out.
    pub fn same_behavior(self, other: Self) -> bool {
        self == Self {
            hidden_home: self.hidden_home,
            order: self.order,
            folded: self.folded,
            panel_quotas: self.panel_quotas,
            ..other
        }
    }

    pub fn load() -> Self {
        let mut s: Self = read("display.json");
        if !(5..=95).contains(&s.warn) || !(s.warn + 5..=100).contains(&s.critical) {
            s.warn = 75;
            s.critical = 90;
        }
        s
    }
    pub fn level(&self, used: f32) -> summary::Level {
        if used >= f32::from(self.critical) {
            summary::Level::Critical
        } else if used >= f32::from(self.warn) {
            summary::Level::Warning
        } else {
            summary::Level::Normal
        }
    }
    pub fn watches(&self, id: ProviderId, kind: WindowKind) -> bool {
        (match id {
            ProviderId::Claude => self.claude,
            ProviderId::Codex => self.codex,
        }) && match kind {
            WindowKind::Session => self.session,
            WindowKind::Weekly => self.weekly,
            _ => self.other,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
struct Sample {
    end: i64,
    observed: i64,
    peak: u8,
    #[serde(default)]
    initial: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<Threshold>,
    #[serde(default)]
    predicted: bool,
    #[serde(default)]
    plan: Option<String>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
struct Threshold {
    level: u8,
    percent: f32,
}

fn same_reset(a: i64, b: i64) -> bool {
    a.abs_diff(b) < 60
}

#[derive(Default)]
struct Observation {
    events: Vec<String>,
    thresholds: Vec<(String, u8)>,
    predictions: Vec<String>,
}

impl Observation {
    fn delivered(&self, windows: &mut BTreeMap<String, Sample>) {
        for (key, level) in &self.thresholds {
            if let Some(window) = windows.get_mut(key) {
                window.peak = *level;
                window.pending = None;
            }
        }
        for key in &self.predictions {
            if let Some(window) = windows.get_mut(key) {
                window.predicted = true;
            }
        }
    }
}

impl Sample {
    fn track_threshold(&mut self, thresholds: bool, level: u8, percent: f32) {
        if !thresholds {
            self.pending = None;
            self.initial = self.initial.max(level);
        } else if level > self.initial.max(self.peak)
            && self.pending.is_none_or(|pending| level > pending.level)
        {
            self.pending = Some(Threshold { level, percent });
        }
    }
}
#[derive(Default)]
struct Sustained {
    since: Option<i64>,
    latched: bool,
}
impl Sustained {
    fn check(&mut self, now: i64, high: bool, low: bool, delay: i64, rearm: i64) -> bool {
        if (!self.latched && high) || (self.latched && low) {
            let start = *self.since.get_or_insert(now);
            if now - start >= if self.latched { rearm } else { delay } {
                self.latched = !self.latched;
                self.since = None;
                return self.latched;
            }
        } else {
            self.since = None;
        }
        false
    }
}

#[derive(Default)]
pub struct Alerts {
    observer: Arc<Mutex<Observer>>,
    leader: bool,
    busy: bool,
    reset_pending: bool,
    pub forecasts: Vec<crate::history::Forecast>,
    pub rules: BTreeMap<String, (bool, bool)>,
}

#[derive(Default)]
struct Observer {
    windows: BTreeMap<String, Sample>,
    lock: Option<std::fs::File>,
    dirty: bool,
    baseline: i64,
    last: Option<i64>,
    gpu: Sustained,
    server: Sustained,
    seen_server: bool,
    card: String,
}

// Panel processes share these files. Apply only the UI intent to the latest
// state under the same advisory lock as the atomic replacement.
fn edit_at<T: serde::de::DeserializeOwned + Serialize + Default>(
    path: &std::path::Path,
    merge: impl FnOnce(&mut T) -> bool,
) -> Option<T> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path.parent()?)
        .ok()?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path.with_added_extension("lock"))
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(40);
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(2))
            }
            Err(_) => return None,
        }
    }
    let mut current = match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).ok()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => T::default(),
        _ => return None,
    };
    if !merge(&mut current) {
        return None;
    }
    collector::config::save_private(path, &serde_json::to_vec(&current).ok()?).ok()?;
    Some(current)
}
fn merge_field<T: Copy + PartialEq>(current: &mut T, old: T, new: T) -> bool {
    if old != new {
        if *current != old && *current != new {
            return false;
        }
        *current = new;
    }
    true
}
impl Settings {
    fn merge(&mut self, old: Self, new: Self) -> bool {
        macro_rules! fields { ($($f:ident),*)=>{$(if !merge_field(&mut self.$f,old.$f,new.$f){return false;})*}; }
        fields!(
            pin,
            integration,
            order,
            panel_quotas,
            remaining,
            clock,
            compact,
            bare,
            combined,
            claude,
            codex,
            session,
            weekly,
            other,
            renew,
            predictive,
            gpu,
            server,
            warn,
            critical,
            until
        );
        for i in 0..4 {
            if !merge_field(
                &mut self.hidden_home[i],
                old.hidden_home[i],
                new.hidden_home[i],
            ) {
                return false;
            }
        }
        for i in 0..self.folded.len() {
            if !merge_field(&mut self.folded[i], old.folded[i], new.folded[i]) {
                return false;
            }
        }
        (5..=95).contains(&self.warn) && (self.warn + 5..=100).contains(&self.critical)
    }
    pub fn commit(self, new: Self) -> Option<Self> {
        let file = collector::config::default_config_file()?.with_file_name("display.json");
        edit_at(&file, |latest: &mut Self| latest.merge(self, new))
    }
}
type Rules = BTreeMap<String, (bool, bool)>;
pub fn commit_rule(old: &Rules, key: String, new: (bool, bool)) -> Option<Rules> {
    let file = collector::config::default_config_file()?.with_file_name("windows.json");
    let prev = old.get(&key).copied().unwrap_or((true, true));
    edit_at(&file, |latest: &mut Rules| {
        let current = latest.entry(key).or_insert((true, true));
        merge_field(&mut current.0, prev.0, new.0) && merge_field(&mut current.1, prev.1, new.1)
    })
}

pub fn read<T: serde::de::DeserializeOwned + Default>(name: &str) -> T {
    collector::config::default_config_file()
        .and_then(|p| std::fs::read(p.with_file_name(name)).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}
fn save(name: &str, value: &impl Serialize) -> bool {
    let Some(p) = collector::config::default_config_file() else {
        return false;
    };
    serde_json::to_vec(value)
        .is_ok_and(|bytes| collector::config::save_private(&p.with_file_name(name), &bytes).is_ok())
}

impl Alerts {
    pub fn wants_forecasts(&self, cfg: Settings) -> bool {
        self.leader && cfg.predictive && (cfg.codex || cfg.claude) && (cfg.weekly || cfg.other)
    }
    pub fn pause(&mut self) {
        self.forecasts.clear();
        self.reset_pending = true;
    }
    pub fn update(
        &mut self,
        s: &Snapshot,
        cfg: Settings,
        card: Option<&collector::GpuMemory>,
    ) -> Option<AlertJob> {
        if self.busy || (!self.leader && !alerts_enabled(cfg)) {
            return None;
        }
        self.busy = true;
        Some(AlertJob {
            observer: Arc::clone(&self.observer),
            snapshot: s.clone(),
            cfg,
            card: card.cloned(),
            rules: self.rules.clone(),
            forecasts: self.forecasts.clone(),
            reset_pending: std::mem::take(&mut self.reset_pending),
        })
    }
    pub fn finish(&mut self, result: Option<AlertResult>) {
        self.busy = false;
        if let Some(result) = result {
            self.leader = result.leader;
        } else {
            self.pause();
        }
    }
    #[cfg(test)]
    pub(crate) fn observe(
        &mut self,
        s: &Snapshot,
        cfg: Settings,
        card: Option<&collector::GpuMemory>,
    ) -> Vec<String> {
        let mut observer = self.observer.lock().unwrap();
        if std::mem::take(&mut self.reset_pending) {
            observer.pause();
        }
        let result = observer.observe(s, cfg, card, &self.rules, &self.forecasts);
        result.delivered(&mut observer.windows);
        result.events
    }
}

fn alerts_enabled(cfg: Settings) -> bool {
    cfg.claude || cfg.codex || cfg.server || cfg.gpu
}

impl Observer {
    fn pause(&mut self) {
        self.last = None;
        self.seen_server = false;
        self.gpu = Sustained::default();
        self.server = Sustained::default();
    }
    fn observe(
        &mut self,
        s: &Snapshot,
        cfg: Settings,
        card: Option<&collector::GpuMemory>,
        rules: &Rules,
        forecasts: &[crate::history::Forecast],
    ) -> Observation {
        let now = s.taken_at.timestamp();
        let resumed = self.last.is_none_or(|t| !(0..=30).contains(&(now - t)));
        if resumed {
            self.baseline = now;
        }
        let quiet = resumed || now < cfg.until;
        if quiet {
            self.gpu.since = None;
            self.server.since = None;
        }
        self.last = Some(now);
        let mut result = Observation::default();

        self.windows.retain(|_, v| v.end > now - 86400 * 35);
        for (id, w) in summary::readings(&s.providers, s.taken_at) {
            if !cfg.watches(id, w.kind) {
                continue;
            }
            let (Some(end), Some(minutes)) = (w.resets_at.map(|t| t.timestamp()), w.window_minutes)
            else {
                continue;
            };
            let at = w.captured_at.timestamp();
            let key = format!("{}:{}:{}", id.key(), w.limit_id, minutes);
            let (thresholds, renew) = rules.get(&key).copied().unwrap_or((true, true));
            let level = if w.used_percent >= cfg.critical as f32 {
                2
            } else if w.used_percent >= cfg.warn as f32 {
                1
            } else {
                0
            };
            let plan = s
                .providers
                .iter()
                .find(|r| r.id == id)
                .and_then(|r| match &r.status {
                    collector::ProviderStatus::Available(u) => u.plan.clone(),
                    _ => None,
                });
            let mut next = Sample {
                plan,
                end,
                observed: at,
                initial: level,
                ..Sample::default()
            };
            let Some(prev) = self.windows.get_mut(&key) else {
                self.windows.insert(key, next);
                continue;
            };
            // The history task finishes asynchronously. Only notify on an
            // exact live match, once per limit and reset, before fixed alerts.
            if cfg.predictive
                && thresholds
                && !prev.predicted
                && !quiet
                && level == 0
                && prev.peak == 0
                && prev.initial == 0
                && prev.pending.is_none()
                && same_reset(prev.end, end)
                && prev.plan == next.plan
                && at == prev.observed
                && at > self.baseline.max(cfg.until)
                && let Some(f) = forecasts.iter().find(|f| f.matches_live(id, w, s.taken_at))
            {
                let range = crate::fmt::forecast_range(f.hours, &fl!("unit-day"));
                let period = if minutes == 10080 {
                    fl!("window-week")
                } else {
                    fl!("window-month")
                };
                let limit = if w.limit_id.is_empty() || w.limit_id == "codex" {
                    period
                } else {
                    format!("{period} · {}", w.limit_id)
                };
                result.events.push(format!(
                    "{} · {} · {}",
                    summary::subscription_name(id),
                    limit,
                    fl!("forecast-warning", range = range)
                ));
                result.predictions.push(key.clone());
            }
            let same = same_reset(prev.end, end);
            if at < prev.observed || (!same && (end < prev.end || at == prev.observed)) {
                continue;
            }
            if prev.plan != next.plan {
                if at > prev.observed {
                    *prev = next;
                }
                continue;
            }
            let title = || {
                format!(
                    "{} · {}",
                    summary::subscription_name(id),
                    crate::app::window_label(w)
                )
            };
            if !same {
                if at >= prev.end && end - at <= i64::from(minutes) * 60 + 60 {
                    if renew && cfg.renew && !quiet && at - prev.end < 1800 {
                        result
                            .events
                            .push(format!("{} · {}", title(), fl!("new-period")));
                    }
                    // A confirmed new period can cross a threshold before
                    // its first reading, including during suspension.
                    next.initial = 0;
                }
                *prev = next;
            }
            prev.track_threshold(thresholds, level, w.used_percent);
            if !quiet && let Some(pending) = prev.pending {
                result.events.push(format!(
                    "{} · {}",
                    title(),
                    crate::app::percent(pending.percent)
                ));
                result.thresholds.push((key, pending.level));
            }
            prev.observed = at;
        }

        if let Some(g) = card.filter(|g| {
            cfg.gpu && g.vram_total_bytes > 0 && g.vram_used_bytes <= g.vram_total_bytes
        }) {
            if self.card != g.card {
                self.gpu = Sustained::default();
                self.card.clone_from(&g.card);
            }
            let p = g.vram_used_bytes as f64 / g.vram_total_bytes as f64;
            if !quiet && self.gpu.check(now, p >= 0.9, p < 0.85, 30, 60) {
                result.events.push(format!(
                    "{} · VRAM {}",
                    g.label(),
                    crate::app::percent((p * 100.) as f32)
                ));
            }
        } else {
            self.gpu = Sustained::default();
        }
        if cfg.server {
            let up = matches!(s.ollama, collector::OllamaStatus::Running { .. });
            self.seen_server |= up;
            let down = matches!(s.ollama, collector::OllamaStatus::Unreachable);
            if self.seen_server && !quiet && self.server.check(now, down, up, 120, 0) {
                result
                    .events
                    .push(format!("Ollama · {}", fl!("ollama-stopped")));
            }
        }
        result
    }

    fn claim_leadership(&mut self) -> Option<()> {
        if self.lock.is_some() {
            return Some(());
        }
        let path = collector::config::default_config_file()?;
        self.claim_leadership_at(&path)
    }

    fn claim_leadership_at(&mut self, path: &std::path::Path) -> Option<()> {
        // One panel instance owns notifications across all monitors. The OS
        // releases the lock on exit. On takeover the first sample is silent.
        if self.lock.is_none() {
            use std::os::unix::fs::OpenOptionsExt;
            let Ok(file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(path.with_file_name("notifications.lock"))
            else {
                return None;
            };
            if file.try_lock().is_err() {
                return None;
            }
            self.lock = Some(file);
            self.windows = std::fs::read(path.with_file_name("notification-state.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default();
            self.pause();
        }
        Some(())
    }
}

pub struct AlertJob {
    observer: Arc<Mutex<Observer>>,
    snapshot: Snapshot,
    cfg: Settings,
    card: Option<collector::GpuMemory>,
    rules: Rules,
    forecasts: Vec<crate::history::Forecast>,
    reset_pending: bool,
}

#[derive(Clone, Debug, Default)]
pub struct AlertResult {
    leader: bool,
    pub(crate) open: bool,
}

impl AlertJob {
    pub fn run(self) -> AlertResult {
        let mut observer = self
            .observer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !alerts_enabled(self.cfg) {
            observer.lock = None;
            return AlertResult::default();
        }
        if observer.claim_leadership().is_none() {
            return AlertResult::default();
        }
        if self.reset_pending {
            observer.pause();
        }
        let before = observer.windows.clone();
        let was_high = observer.gpu.latched;
        let pending = observer.observe(
            &self.snapshot,
            self.cfg,
            self.card.as_ref(),
            &self.rules,
            &self.forecasts,
        );
        let mut open = false;
        if !pending.events.is_empty() {
            let details = !was_high
                && observer.gpu.latched
                && matches!(&self.snapshot.ollama, collector::OllamaStatus::Running{models,..} if !models.is_empty());
            if let Some(clicked) = send(&pending.events.join("\n"), details) {
                pending.delivered(&mut observer.windows);
                open = clicked;
            }
        }
        if observer.dirty || observer.windows != before {
            observer.dirty = !save("notification-state.json", &observer.windows);
        }
        AlertResult { leader: true, open }
    }
}

fn send(body: &str, details: bool) -> Option<bool> {
    send_with(
        "/usr/bin/notify-send".as_ref(),
        std::time::Duration::from_secs(20),
        body,
        details,
    )
}

fn send_with(
    program: &std::path::Path,
    timeout: std::time::Duration,
    body: &str,
    details: bool,
) -> Option<bool> {
    use std::io::Read;
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    // A nonblocking reader does not extend the deadline even if another
    // process inherited the notification command's stdout.
    let (mut output, writer) = UnixStream::pair().ok()?;
    output.set_nonblocking(true).ok()?;
    let mut cmd = collector::host::command(program);
    cmd.args([
        "--app-name=Reliquat",
        "--urgency=normal",
        "--hint=boolean:transient:true",
    ]);
    if details {
        cmd.arg(format!("--action=open={}", fl!("open-details")))
            .arg("--expire-time=15000");
    }
    cmd.args(["--", "Reliquat"])
        .arg(
            body.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;"),
        )
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::from(OwnedFd::from(writer)));
    let mut child = cmd.spawn().ok()?;
    drop(cmd);

    let started = Instant::now();
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return status.success().then(|| {
                    let mut action = [0; 6];
                    output.read(&mut action).ok() == Some(5) && &action[..5] == b"open\n"
                });
            }
            Err(_) => break None,
            Ok(None) => {}
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            // With a button, notify-send waits for an action after delivery.
            break details.then_some(false);
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    };

    let _ = child.kill();
    let _ = child.wait();
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Utc};

    fn snapshot(now: i64, capture: i64, end: i64, percent: f32) -> Snapshot {
        let at = |offset| DateTime::<Utc>::from_timestamp(1_700_000_000 + offset, 0).unwrap();
        let window = collector::QuotaWindow::from_capture(
            WindowKind::Weekly,
            Some(10080),
            percent,
            Some(at(end)),
            at(capture),
            at(now),
        );
        Snapshot {
            taken_at: at(now),
            ollama: collector::OllamaStatus::Disabled,
            gpus: vec![],
            claude: collector::ClaudeUsage {
                current: None,
                today: Default::default(),
            },
            providers: vec![collector::ProviderReport {
                id: ProviderId::Claude,
                name: ProviderId::Claude.display_name(),
                source: collector::DataSource::Local,
                status: collector::ProviderStatus::Available(collector::ProviderUsage {
                    plan: None,
                    windows: vec![window],
                }),
            }],
            model_window: collector::ModelWindow {
                start: at(now),
                end: at(now),
                estimated: false,
            },
            codex_models: BTreeMap::new(),
        }
    }

    const KEY: &str = "claude::10080";

    struct FakeNotify {
        dir: std::path::PathBuf,
        command: std::path::PathBuf,
    }

    impl FakeNotify {
        fn new(body: &str) -> Self {
            use std::os::unix::fs::DirBuilderExt;
            use std::os::unix::fs::PermissionsExt;
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "cosmic-notify-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            let command = dir.join("notify-test");
            std::fs::write(
                &command,
                format!("#!/bin/sh\nprintf '%s' \"$$\" > \"$0.pid\"\n{body}\n"),
            )
            .unwrap();
            std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o700)).unwrap();
            Self { dir, command }
        }

        fn send(&self, details: bool) -> Option<bool> {
            send_with(
                &self.command,
                std::time::Duration::from_millis(150),
                "Test",
                details,
            )
        }

        fn assert_reaped(&self) {
            let pid = std::fs::read_to_string(self.command.with_extension("pid")).unwrap();
            assert!(pid.parse::<u32>().is_ok());
            assert!(!std::path::Path::new("/proc").join(pid).exists());
        }
    }

    impl Drop for FakeNotify {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn notification_process_with_action_times_out_as_delivered() {
        let notifier = FakeNotify::new("exec /usr/bin/sleep 2");
        let start = std::time::Instant::now();
        assert_eq!(notifier.send(true), Some(false));
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
        notifier.assert_reaped();
    }

    #[test]
    fn timed_out_notification_without_action_keeps_the_threshold_pending() {
        let notifier = FakeNotify::new("exec /usr/bin/sleep 2");
        let mut state = Observer::default();
        observe(&mut state, snapshot(0, 0, 300, 74.), cfg());
        let crossed = observe(&mut state, snapshot(5, 5, 300, 79.), cfg());
        assert_eq!(crossed.events.len(), 1);
        assert_eq!(notifier.send(false), None);
        notifier.assert_reaped();
        assert_eq!(state.windows[KEY].peak, 0);
        assert_eq!(
            observe(&mut state, snapshot(10, 5, 300, 79.), cfg()).events,
            crossed.events
        );
    }

    #[test]
    fn notification_open_action_is_returned() {
        let notifier = FakeNotify::new("printf 'open\\n'");
        assert_eq!(notifier.send(true), Some(true));
    }

    #[test]
    fn failed_notification_can_be_delivered_on_the_next_pass() {
        let fails = FakeNotify::new("exit 12");
        let succeeds = FakeNotify::new("exit 0");
        let mut state = Observer::default();
        observe(&mut state, snapshot(0, 0, 300, 74.), cfg());
        let crossed = observe(&mut state, snapshot(5, 5, 300, 79.), cfg());
        assert_eq!(crossed.events.len(), 1);
        assert_eq!(fails.send(false), None);
        assert_eq!(state.windows[KEY].peak, 0);
        let retry = observe(&mut state, snapshot(10, 5, 300, 79.), cfg());
        assert_eq!(retry.events, crossed.events);
        assert_eq!(succeeds.send(false), Some(false));
        retry.delivered(&mut state.windows);
        assert_eq!(state.windows[KEY].peak, 1);
    }

    #[test]
    fn a_hung_notification_does_not_prevent_the_next_crossing() {
        let notifier = FakeNotify::new("exec /usr/bin/sleep 2");
        let mut state = Observer::default();
        observe(&mut state, snapshot(0, 0, 300, 74.), cfg());
        let warning = observe(&mut state, snapshot(5, 5, 300, 79.), cfg());
        let start = std::time::Instant::now();
        assert_eq!(notifier.send(true), Some(false));
        warning.delivered(&mut state.windows);
        let critical = observe(&mut state, snapshot(10, 10, 300, 91.), cfg());
        assert_eq!(critical.events.len(), 1);
        assert!(critical.events[0].ends_with(&crate::app::percent(91.)));
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    fn cfg() -> Settings {
        Settings {
            claude: true,
            renew: true,
            ..Settings::default()
        }
    }

    fn observe(state: &mut Observer, snapshot: Snapshot, cfg: Settings) -> Observation {
        state.observe(&snapshot, cfg, None, &BTreeMap::new(), &[])
    }

    #[test]
    fn paused_threshold_is_retried_until_delivered() {
        let mut state = Observer::default();
        assert!(
            observe(&mut state, snapshot(0, 0, 299, 74.), cfg())
                .events
                .is_empty()
        );
        let mut paused = cfg();
        paused.until = snapshot(20, 20, 300, 91.).taken_at.timestamp();
        // Jitter of one second across a minute boundary identifies the same quota.
        assert!(
            observe(&mut state, snapshot(5, 5, 300, 80.), paused)
                .events
                .is_empty()
        );
        assert!(
            observe(&mut state, snapshot(10, 10, 299, 91.), paused)
                .events
                .is_empty()
        );
        assert_eq!(state.windows[KEY].peak, 0);

        let pending = observe(&mut state, snapshot(20, 10, 300, 91.), cfg());
        assert_eq!(pending.events.len(), 1);
        assert!(pending.events[0].ends_with(&crate::app::percent(91.)));
        assert_eq!(state.windows[KEY].peak, 0);

        let retry = observe(&mut state, snapshot(25, 10, 299, 91.), cfg());
        assert_eq!(retry.events, pending.events);
        retry.delivered(&mut state.windows);
        assert_eq!(state.windows[KEY].peak, 2);
        assert!(
            observe(&mut state, snapshot(30, 30, 300, 92.), cfg())
                .events
                .is_empty()
        );
    }

    #[test]
    fn waking_up_retains_the_crossing_on_the_same_capture() {
        let mut state = Observer::default();
        observe(&mut state, snapshot(0, 0, 300, 74.), cfg());
        assert!(
            observe(&mut state, snapshot(90, 90, 300, 91.), cfg())
                .events
                .is_empty()
        );
        assert_eq!(state.windows[KEY].peak, 0);
        let retry = observe(&mut state, snapshot(95, 90, 300, 91.), cfg());
        assert_eq!(retry.events.len(), 1);
        retry.delivered(&mut state.windows);
        assert!(
            observe(&mut state, snapshot(100, 90, 300, 91.), cfg())
                .events
                .is_empty()
        );
    }

    #[test]
    fn expired_pending_threshold_is_replaced_by_a_confirmed_new_period() {
        let mut state = Observer::default();
        observe(&mut state, snapshot(0, 0, 90, 74.), cfg());
        let mut paused = cfg();
        paused.until = snapshot(95, 95, 1000, 0.).taken_at.timestamp();
        observe(&mut state, snapshot(5, 5, 90, 91.), paused);
        assert!(
            observe(&mut state, snapshot(90, 90, 90, 91.), paused)
                .events
                .is_empty()
        );
        let renewed = observe(&mut state, snapshot(95, 95, 1000, 2.), cfg());
        assert_eq!(renewed.events.len(), 1);
        assert!(!renewed.events[0].contains("91 %"));
        assert!(state.windows[KEY].pending.is_none());
        assert_eq!(
            observe(&mut state, snapshot(100, 100, 1000, 77.), cfg())
                .events
                .len(),
            1
        );
    }

    #[test]
    fn persisted_legacy_peak_prevents_replaying_a_threshold_after_jitter() {
        let mut state = Observer::default();
        let snapshot = snapshot(5, 5, 300, 91.);
        let legacy = serde_json::json!({
            "end": snapshot.taken_at.timestamp() + 294,
            "observed": snapshot.taken_at.timestamp() - 5,
            "peak": 2
        });
        state
            .windows
            .insert(KEY.to_owned(), serde_json::from_value(legacy).unwrap());
        assert!(
            observe(&mut state, snapshot.clone(), cfg())
                .events
                .is_empty()
        );
        let mut next = snapshot;
        next.taken_at += chrono::Duration::seconds(5);
        assert!(observe(&mut state, next, cfg()).events.is_empty());
        assert_eq!(state.windows[KEY].peak, 2);
    }

    #[test]
    fn a_forecast_carried_to_a_newer_reading_stays_silent() {
        let cfg = Settings {
            predictive: true,
            ..cfg()
        };
        let sampled = snapshot(5, 5, 300, 58.);
        let forecast = crate::history::Forecast {
            key: KEY.into(),
            at: sampled.taken_at,
            end: sampled.taken_at.timestamp() + 295,
            used: 58.,
            hours: (4, 7),
        };
        let mut observer = Observer::default();
        observe(&mut observer, snapshot(0, 0, 300, 50.), cfg);
        observe(&mut observer, sampled, cfg);

        let current = snapshot(10, 10, 300, 60.);
        let (_, window) = summary::readings(&current.providers, current.taken_at)
            .next()
            .unwrap();
        assert!(forecast.matches_display(ProviderId::Claude, window, current.taken_at));
        assert!(!forecast.matches_live(ProviderId::Claude, window, current.taken_at));
        let forecasts = [forecast];
        let rules = BTreeMap::new();
        for _ in 0..2 {
            let result = observer.observe(&current, cfg, None, &rules, &forecasts);
            assert!(result.events.is_empty());
            assert!(result.predictions.is_empty());
        }
    }

    #[test]
    fn two_panels_only_let_the_leader_deliver_the_forecast_once() {
        let scratch = FakeNotify::new("exit 0");
        let path = scratch.dir.join("config.toml");
        let (mut first, mut second) = (Observer::default(), Observer::default());
        let cfg = Settings {
            predictive: true,
            ..cfg()
        };
        let latest = snapshot(5, 5, 300, 58.);
        let forecasts = [crate::history::Forecast {
            key: KEY.into(),
            at: latest.taken_at,
            end: latest.taken_at.timestamp() + 295,
            used: 58.,
            hours: (4, 7),
        }];
        let rules = BTreeMap::new();
        let mut events = 0;
        for panel in [&mut first, &mut second] {
            if panel.claim_leadership_at(&path).is_none() {
                continue;
            }
            observe(panel, snapshot(0, 0, 300, 50.), cfg);
            observe(panel, latest.clone(), cfg);
            let prediction = panel.observe(&latest, cfg, None, &rules, &forecasts);
            events += prediction.events.len();
            assert_eq!(prediction.predictions, [KEY]);
            prediction.delivered(&mut panel.windows);
            assert!(
                panel
                    .observe(&latest, cfg, None, &rules, &forecasts)
                    .events
                    .is_empty()
            );
        }
        assert_eq!(events, 1);
    }

    #[test]
    fn server_must_stay_down_two_minutes() {
        let mut server = Sustained::default();
        for t in 0..120 {
            assert!(!server.check(t, true, false, 120, 0));
        }
        assert!(server.check(120, true, false, 120, 0));
        assert!(!server.check(130, true, false, 120, 0));
        assert!(!server.check(135, false, true, 120, 0));
        assert!(!server.check(140, true, false, 120, 0));
    }
    #[test]
    fn sustained_load_and_hysteresis() {
        let mut a = Sustained::default();
        for t in 0..30 {
            assert!(!a.check(t, true, false, 30, 60));
        }
        assert!(a.check(30, true, false, 30, 60));
        assert!(!a.check(40, true, false, 30, 60));
        a.check(41, false, true, 30, 60);
        a.check(101, false, true, 30, 60);
        assert!(!a.check(102, true, false, 30, 60));
        assert!(a.check(132, true, false, 30, 60));
    }
}

#[test]
fn old_display_settings_keep_sources_and_home_filters_round_trip() {
    let prefs: Settings = serde_json::from_str(r#"{"pin":"Codex","codex":true}"#).unwrap();
    assert_eq!(prefs.hidden_home, [false; 4]);
    let chosen = prefs
        .toggle_home(Pin::Claude)
        .toggle_home(Pin::Gpu)
        .toggle_home(Pin::Ollama);
    assert_eq!(chosen.hidden_home, [true, false, true, true]);
    assert!(chosen.home_provider(ProviderId::Codex) && !chosen.home_provider(ProviderId::Claude));
    assert_eq!(chosen.pin, Pin::Codex);
    assert!(chosen.codex);
    assert_eq!(
        serde_json::from_slice::<Settings>(&serde_json::to_vec(&chosen).unwrap()).unwrap(),
        chosen
    );
}

#[test]
fn panels_merge_independent_changes_on_disk() {
    let dir = std::env::temp_dir().join(format!("ai-prefs-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("display.json");
    let original = Settings::default();
    let mut a = original;
    let mut b = original;
    a.hidden_home[0] = true;
    b.hidden_home[1] = true;
    b.clock = !original.clock;
    edit_at(&path, |current: &mut Settings| current.merge(original, a)).unwrap();
    let merged = edit_at(&path, |current: &mut Settings| current.merge(original, b)).unwrap();
    assert!(merged.hidden_home[0] && merged.hidden_home[1]);
    assert_eq!(merged.clock, b.clock);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn legacy_claude_pin_and_alert_key_still_deserialize() {
    let setup: Settings =
        serde_json::from_str(r#"{"pin":"Claude","claude":true,"codex":false}"#).unwrap();
    assert_eq!(setup.pin, Pin::Claude);
    assert!(setup.claude && !setup.codex);
}

#[test]
fn home_layout_survives_older_and_newer_files() {
    // A 0.9.1 file has neither an order nor folded sources.
    let old: Settings = serde_json::from_str(
        r#"{"pin":"Codex","hidden_home":[true,false,false,false],"warn":60,"critical":80}"#,
    )
    .unwrap();
    assert_eq!(old.panel(), Pin::Codex);
    assert_eq!(old.order, HomeOrder::default());
    assert!(!old.folded(HomeItem::Claude) && old.folded(HomeItem::Copilot));
    assert!(!old.home_visible(Pin::Claude) && old.warn == 60);
    // A source added later must not reset the thresholds.
    let newer: Settings = serde_json::from_str(
        r#"{"pin":"Future","order":["future","local"],"warn":60,
            "folded":[true,false,false,true,true,true,"x"]}"#,
    )
    .unwrap();
    assert_eq!(newer.panel(), Pin::Auto);
    assert_eq!(newer.folded, [true, false, false, true, true]);
    assert_eq!(newer.warn, 60);
    assert_eq!(newer.order.iter().next(), Some(HomeItem::Local));
    for id in ExtraSource::ALL {
        let pinned = Settings::default()
            .with_panel(Pin::Codex)
            .with_panel(id.into());
        let text = serde_json::to_string(&pinned).unwrap();
        // The only field with a closed list of names in 0.9.1.
        assert!(text.contains(r#""pin":"Auto""#), "{text}");
        assert_eq!(serde_json::from_str::<Settings>(&text).unwrap(), pinned);
        assert_eq!(pinned.panel().extra(), Some(id));
        assert_eq!(pinned.with_panel(Pin::Gpu).panel(), Pin::Gpu);
    }
}

#[test]
fn layout_changes_merge_between_panels_and_do_not_pause_alerts() {
    let base = Settings::default();
    let folded = base.toggle_fold(HomeItem::Claude);
    let ordered = Settings {
        order: base.order.rearranged(&[HomeItem::Local, HomeItem::Claude]),
        ..base
    };
    let mut merged = ordered;
    assert!(merged.merge(base, folded));
    assert_eq!(merged.order, ordered.order);
    assert!(merged.folded(HomeItem::Claude));
    assert!(base.same_behavior(merged.toggle_home(Pin::Gpu)));
    assert!(!base.same_behavior(Settings { warn: 60, ..base }));
}
