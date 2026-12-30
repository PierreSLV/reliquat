// SPDX-License-Identifier: GPL-3.0-or-later

//! Common shape of a subscription quota source ("provider"): Claude Code,
//! Codex, and later others. A provider only ever exposes quota figures,
//! never conversation content.

use chrono::{DateTime, Utc};
use serde::Serialize;

/// Stable identifier of a provider, also used as its configuration key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    Claude,
    Codex,
}

impl ProviderId {
    /// Every known provider, in display order.
    pub const ALL: [ProviderId; 2] = [ProviderId::Claude, ProviderId::Codex];

    /// Configuration key and JSON value, e.g. `"codex"`.
    pub fn key(self) -> &'static str {
        match self {
            ProviderId::Claude => "claude",
            ProviderId::Codex => "codex",
        }
    }

    /// Name shown to the user.
    pub fn display_name(self) -> &'static str {
        match self {
            ProviderId::Claude => "Claude Code",
            ProviderId::Codex => "Codex",
        }
    }

    /// Short name, used next to a model name.
    pub fn short_name(self) -> &'static str {
        match self {
            ProviderId::Claude => "Claude",
            ProviderId::Codex => "Codex",
        }
    }
}

/// Where the figures come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DataSource {
    /// Read from files on this machine, no network involved.
    Local,
    /// Fetched from a remote service.
    Cloud,
}

/// Which quota window a figure belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowKind {
    /// Short rolling window (5 hours for Claude and Codex).
    Session,
    /// Long window (7 days for Claude and Codex).
    Weekly,
    /// 30-day window (Codex on a free ChatGPT account).
    Monthly,
    /// Anything else a provider reports.
    Other,
}

impl WindowKind {
    /// Kind of a window from its length alone: 300 minutes is a session,
    /// 10 080 a week, 43 200 a month, anything else (or unknown) `Other`.
    pub fn from_minutes(window_minutes: Option<u32>) -> Self {
        match window_minutes {
            Some(300) => WindowKind::Session,
            Some(10_080) => WindowKind::Weekly,
            Some(43_200) => WindowKind::Monthly,
            _ => WindowKind::Other,
        }
    }
}

/// One quota window of a provider.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuotaWindow {
    pub origin: &'static str,
    pub limit_id: String,
    pub kind: WindowKind,
    /// Short label, e.g. `"5 h"` or `"7 d"`, derived from the window length.
    pub label: String,
    /// Length of the window, when known.
    pub window_minutes: Option<u32>,
    /// Share of the window already used, between 0 and 100. Zero when
    /// `expired` is set.
    pub used_percent: f32,
    /// When the window ends. `None` when unknown or when `expired` is set.
    pub resets_at: Option<DateTime<Utc>>,
    /// The last known window has ended since the capture: the usage went back
    /// to zero and no newer figure is known yet. Not an error.
    pub expired: bool,
    /// When the figure was captured at the source.
    pub captured_at: DateTime<Utc>,
}

impl QuotaWindow {
    /// Builds a window from a captured figure, applying the common rules:
    /// the percentage is clamped to 0..=100, and a window whose `resets_at`
    /// is not after `now` is reported as expired (0 %, no reset time).
    pub fn from_capture(
        kind: WindowKind,
        window_minutes: Option<u32>,
        used_percent: f32,
        resets_at: Option<DateTime<Utc>>,
        captured_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Self {
        let expired = resets_at.is_some_and(|at| at <= now);
        Self {
            kind,
            origin: "local",
            limit_id: String::new(),
            label: window_label(kind, window_minutes),
            window_minutes,
            used_percent: if expired || !used_percent.is_finite() {
                0.0
            } else {
                used_percent.clamp(0.0, 100.0)
            },
            resets_at: if expired { None } else { resets_at },
            expired,
            captured_at,
        }
    }

    /// Time elapsed since the capture, never negative.
    pub fn age(&self, now: DateTime<Utc>) -> chrono::Duration {
        (now - self.captured_at).max(chrono::Duration::zero())
    }
}

/// `"5 h"`, `"7 d"`, `"90 min"`; falls back on the kind when the length is
/// unknown.
pub fn window_label(kind: WindowKind, window_minutes: Option<u32>) -> String {
    match window_minutes {
        Some(m) if m > 0 && m % 1440 == 0 => format!("{} d", m / 1440),
        Some(m) if m > 0 && m % 60 == 0 => format!("{} h", m / 60),
        Some(m) if m > 0 => format!("{m} min"),
        _ => match kind {
            WindowKind::Session => "session".to_string(),
            WindowKind::Weekly => "week".to_string(),
            WindowKind::Monthly => "month".to_string(),
            WindowKind::Other => "quota".to_string(),
        },
    }
}

/// Quota figures of a provider that has data.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProviderUsage {
    /// Subscription plan as reported by the provider, e.g. `"plus"`.
    pub plan: Option<String>,
    /// Known windows, shortest first. Never empty.
    pub windows: Vec<QuotaWindow>,
}

impl ProviderUsage {
    /// Age of the most recent capture among the windows.
    pub fn age(&self, now: DateTime<Utc>) -> Option<chrono::Duration> {
        self.windows.iter().map(|w| w.age(now)).min()
    }
}

/// State of a provider at snapshot time. Every variant is a normal state.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ProviderStatus {
    /// Turned off in the configuration: nothing was read.
    Disabled,
    /// Not installed, never used, or no quota figure recorded yet.
    Absent,
    /// In use, but the account has no subscription quota: the provider
    /// reports no window at all (API key billing).
    NoQuota {
        /// Plan as reported by the provider, e.g. `"api"`.
        plan: Option<String>,
    },
    Available(ProviderUsage),
}

/// What a snapshot carries for one provider.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProviderReport {
    pub id: ProviderId,
    pub name: &'static str,
    pub source: DataSource,
    #[serde(flatten)]
    pub status: ProviderStatus,
}

/// A source of subscription quota figures.
///
/// `poll` must be cheap enough to run every few seconds, must never fail
/// (missing or unreadable data is [`ProviderStatus::Absent`]) and must only
/// extract quota fields. It never returns [`ProviderStatus::Disabled`]: the
/// collector handles that without calling the provider.
pub trait Provider: Send + std::fmt::Debug {
    fn id(&self) -> ProviderId;
    fn source(&self) -> DataSource;
    fn poll(&mut self, now: DateTime<Utc>) -> ProviderStatus;

    /// Full report for a snapshot.
    fn report(&mut self, now: DateTime<Utc>) -> ProviderReport {
        ProviderReport {
            id: self.id(),
            name: self.id().display_name(),
            source: self.source(),
            status: self.poll(now),
        }
    }
}
