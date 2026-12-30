// SPDX-License-Identifier: GPL-3.0-or-later

//! Display decisions that do not depend on the toolkit: severity levels, the
//! figure shown in the panel, and what the popup repeats or hides.

use crate::alerts::PanelQuotas;
use chrono::{DateTime, Utc};
use collector::codex_tokens::UNKNOWN_MODEL;
use collector::{
    ClaudeUsage, ModelUsage, ProviderId, ProviderReport, ProviderStatus, ProviderUsage,
    QuotaWindow, WindowKind,
};

/// The subscription being measured, independent of the local collector.
pub const fn subscription_name(id: ProviderId) -> &'static str {
    match id {
        ProviderId::Claude => "Claude",
        ProviderId::Codex => "ChatGPT",
    }
}

/// Usage at or above this percentage is shown as a warning.
pub const WARNING_PERCENT: f32 = 75.0;
/// Usage at or above this percentage is shown as critical.
pub const CRITICAL_PERCENT: f32 = 90.0;

/// How alarming a usage percentage is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Normal,
    Warning,
    Critical,
}

/// Severity of a usage percentage.
pub fn level(percent: f32) -> Level {
    if percent >= CRITICAL_PERCENT {
        Level::Critical
    } else if percent >= WARNING_PERCENT {
        Level::Warning
    } else {
        Level::Normal
    }
}

/// Age in seconds of the quota figures of a provider: time since its most
/// recent capture. Known as soon as the provider has figures, whatever
/// their age and even when every window has ended, so that the "captured …
/// ago" line of the popup never depends on a threshold.
pub fn quota_age_secs(usage: &ProviderUsage, now: DateTime<Utc>) -> Option<i64> {
    usage.age(now).map(|age| age.num_seconds())
}

/// A quota capture older than this (in seconds) is stale: once its window
/// has ended, nothing says the usage did not restart elsewhere.
pub const STALE_AFTER_SECS: i64 = 30 * 60;

/// Age of the oldest capture when it is stale, `None` when it is recent
/// or when the provider has no window.
pub fn stale_age_secs(usage: &ProviderUsage, now: DateTime<Utc>) -> Option<i64> {
    usage
        .windows
        .iter()
        .map(|w| w.age(now).num_seconds())
        .max()
        .filter(|&age| age > STALE_AFTER_SECS)
}

/// Below this age (in seconds) a quota capture counts as "just now".
pub const JUST_NOW_SECS: i64 = 60;

/// Whether a quota capture is recent enough to be shown as "just now"
/// instead of a duration. A negative age (skewed clock) counts as recent.
pub fn quota_age_is_just_now(age_secs: i64) -> bool {
    age_secs < JUST_NOW_SECS
}

/// Whether a model row stands for a Codex turn whose model could not be
/// read: it is shown as "unknown model" instead of the placeholder name.
pub fn model_is_unknown(usage: &ModelUsage) -> bool {
    usage.provider == ProviderId::Codex && usage.model == UNKNOWN_MODEL
}

/// Plan reported by a provider billed through an API key.
const API_PLAN: &str = "api";

/// Whether a provider without quota says why: only the plan `"api"` allows
/// to name the API key. Without plan (no `rate_limits` at all) or with any
/// other plan, the cause is unknown.
pub fn no_quota_is_api_key(plan: Option<&str>) -> bool {
    plan == Some(API_PLAN)
}

/// Windows shown in the popup: every received window, expired ones included,
/// in order. An expired window waits for a new observation; a window never
/// received is not in the list, so it is never invented. The panel looks
/// into the same list.
pub fn popup_windows(usage: &ProviderUsage) -> impl Iterator<Item = &QuotaWindow> {
    usage.windows.iter()
}

/// What the popup shows for one window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WindowFigure {
    /// A real usage percentage (a received 0 % is still `Used(0.0)`).
    Used(f32),
    /// An expired window is not a confirmed zero.
    Unknown,
}

pub fn window_figure(window: &QuotaWindow, now: DateTime<Utc>) -> WindowFigure {
    if window.expired || window.resets_at.is_some_and(|t| t <= now) {
        WindowFigure::Unknown
    } else {
        WindowFigure::Used(window.used_percent)
    }
}

pub fn fresh(w: &QuotaWindow, now: DateTime<Utc>) -> bool {
    !w.expired
        && w.resets_at.is_none_or(|t| t > now)
        && w.age(now).num_seconds() <= STALE_AFTER_SECS
        && w.captured_at <= now + chrono::Duration::minutes(1)
}

pub fn readings(
    providers: &[ProviderReport],
    now: DateTime<Utc>,
) -> impl Iterator<Item = (ProviderId, &QuotaWindow)> {
    providers.iter().flat_map(move |p| {
        let windows = match &p.status {
            ProviderStatus::Available(u) => u.windows.as_slice(),
            _ => &[],
        };
        windows
            .iter()
            .filter(move |w| fresh(w, now))
            .map(move |w| (p.id, w))
    })
}

/// Show the most consumed current quota, honoring a provider pin first.
/// Never splice together windows from two separate limit buckets.
pub fn focus(
    providers: &[ProviderReport],
    now: DateTime<Utc>,
    pin: Option<ProviderId>,
) -> Option<(ProviderId, &QuotaWindow, Option<&QuotaWindow>)> {
    let (id, first) = readings(providers, now).max_by_key(|(id, w)| {
        (
            Some(*id) == pin,
            (w.used_percent * 1000.) as u32,
            match w.kind {
                WindowKind::Session => 3,
                WindowKind::Weekly => 2,
                WindowKind::Monthly => 1,
                _ => 0,
            },
            std::cmp::Reverse(*id),
            w.captured_at,
        )
    })?;
    let week = readings(providers, now)
        .find(|(i, w)| {
            *i == id
                && first.kind == WindowKind::Session
                && w.limit_id == first.limit_id
                && w.kind == WindowKind::Weekly
        })
        .map(|(_, w)| w);
    Some((id, first, week))
}

/// Limits of the panel source, session first. A source without the chosen
/// limit shows the one it has.
pub fn panel_quotas(
    providers: &[ProviderReport],
    now: DateTime<Utc>,
    pin: Option<ProviderId>,
    show: PanelQuotas,
) -> Option<(ProviderId, Vec<&QuotaWindow>)> {
    let kind = match show {
        PanelQuotas::Session => Some(WindowKind::Session),
        PanelQuotas::Week => Some(WindowKind::Weekly),
        PanelQuotas::Both => None,
    };
    let (focused, first, _) = focus(providers, now, pin)?;
    if let Some(kind) = kind {
        // The automatic choice compares the limits that are shown.
        let best = readings(providers, now)
            .filter(|(id, w)| w.kind == kind && (pin != Some(focused) || *id == focused))
            .max_by_key(|(id, w)| {
                (
                    (w.used_percent * 1000.) as u32,
                    std::cmp::Reverse(*id),
                    w.captured_at,
                )
            });
        return Some(best.map_or((focused, vec![first]), |(id, w)| (id, vec![w])));
    }
    let pair: Vec<_> = [WindowKind::Session, WindowKind::Weekly]
        .into_iter()
        .filter_map(|kind| {
            readings(providers, now)
                .find(|(id, w)| *id == focused && w.kind == kind && w.limit_id == first.limit_id)
                .map(|(_, w)| w)
        })
        .collect();
    Some((focused, if pair.is_empty() { vec![first] } else { pair }))
}

#[cfg(test)]
/// Selected quota usage, rounded, when there is a fresh quota.
pub fn panel_percent(providers: &[ProviderReport], now: DateTime<Utc>) -> Option<u32> {
    focus(providers, now, None).map(|(_, w, _)| w.used_percent.round() as u32)
}

#[cfg(test)]
#[derive(Debug, PartialEq)]
struct PanelGauge {
    session: Option<f32>,
    weekly: Option<f32>,
}
#[cfg(test)]
fn panel_gauge(providers: &[ProviderReport], now: DateTime<Utc>) -> Option<PanelGauge> {
    let (_, first, week) = focus(providers, now, None)?;
    Some(PanelGauge {
        session: (first.kind == WindowKind::Session).then_some(first.used_percent),
        weekly: if first.kind == WindowKind::Weekly {
            Some(first.used_percent)
        } else {
            week.map(|w| w.used_percent)
        },
    })
}

/// Models always shown in the "By model" section (the global top); the
/// others are behind its chevron, except the best model of each provider.
pub const MODELS_SHOWN: usize = 3;

/// Lines of "By model" to show, in display order, and whether a chevron is
/// needed.
#[derive(Debug, PartialEq)]
pub struct ModelsView {
    /// Indices into the usage list, strictly increasing.
    pub shown: Vec<usize>,
    /// Whether the folded view hides at least one line.
    pub foldable: bool,
}

/// Which lines of `usage` (sorted by tokens, descending) to show. Folded:
/// the `MODELS_SHOWN` first, plus the first model of every provider missing
/// from them. Unfolded: all of them.
pub fn models_view(usage: &[ModelUsage], open: bool) -> ModelsView {
    let mut pinned: Vec<usize> = (0..usage.len().min(MODELS_SHOWN)).collect();
    let mut seen: Vec<ProviderId> = pinned.iter().map(|&i| usage[i].provider).collect();
    for (index, entry) in usage.iter().enumerate().skip(MODELS_SHOWN) {
        if !seen.contains(&entry.provider) {
            seen.push(entry.provider);
            pinned.push(index);
        }
    }
    let foldable = pinned.len() < usage.len();
    let shown = if open {
        (0..usage.len()).collect()
    } else {
        pinned
    };
    ModelsView { shown, foldable }
}

/// Whether the "Today" line adds information: it is hidden when it would
/// repeat the tokens of the current window.
pub fn show_today(claude: &ClaudeUsage) -> bool {
    let today = claude.today.input_output();
    match &claude.current {
        Some(window) => today != window.tokens.input_output(),
        None => today > 0,
    }
}

/// Claude Code left traces in the local logs: a current window or tokens
/// today.
pub fn claude_has_activity(claude: &ClaudeUsage) -> bool {
    claude.current.is_some() || claude.today.total() > 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, TimeZone, Utc};
    use collector::{
        ClaudeUsageWindow, DataSource, ProviderId, ProviderUsage, QuotaWindow, TokenCounts,
    };
    use std::collections::BTreeMap;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).unwrap()
    }

    fn window(kind: WindowKind, percent: f32, expired: bool) -> QuotaWindow {
        QuotaWindow {
            kind,
            label: "x".into(),
            origin: "local",
            limit_id: String::new(),
            window_minutes: None,
            used_percent: if expired { 0.0 } else { percent },
            resets_at: None,
            expired,
            captured_at: now(),
        }
    }

    fn report(id: ProviderId, status: ProviderStatus) -> ProviderReport {
        ProviderReport {
            id,
            name: id.display_name(),
            source: DataSource::Local,
            status,
        }
    }

    fn available(id: ProviderId, windows: Vec<QuotaWindow>) -> ProviderReport {
        report(
            id,
            ProviderStatus::Available(ProviderUsage {
                plan: None,
                windows,
            }),
        )
    }

    #[test]
    fn subscription_labels_leave_tool_labels_available() {
        assert_eq!(subscription_name(ProviderId::Claude), "Claude");
        assert_eq!(subscription_name(ProviderId::Codex), "ChatGPT");
        assert_eq!(ProviderId::Claude.display_name(), "Claude Code");
        assert_eq!(ProviderId::Codex.display_name(), "Codex");
    }

    #[test]
    fn levels_at_the_thresholds() {
        assert_eq!(level(0.0), Level::Normal);
        assert_eq!(level(74.9), Level::Normal);
        assert_eq!(level(75.0), Level::Warning);
        assert_eq!(level(89.9), Level::Warning);
        assert_eq!(level(90.0), Level::Critical);
        assert_eq!(level(100.0), Level::Critical);
    }

    #[test]
    fn panel_percent_without_providers() {
        assert_eq!(panel_percent(&[], now()), None);
    }

    #[test]
    fn panel_percent_ignores_absent_and_disabled() {
        let providers = [
            report(ProviderId::Claude, ProviderStatus::Disabled),
            report(ProviderId::Codex, ProviderStatus::Absent),
        ];
        assert_eq!(panel_percent(&providers, now()), None);
    }

    #[test]
    fn panel_percent_takes_the_maximum_rounded() {
        let providers = [
            available(
                ProviderId::Claude,
                vec![
                    window(WindowKind::Session, 41.4, false),
                    window(WindowKind::Weekly, 95.0, false),
                ],
            ),
            available(
                ProviderId::Codex,
                vec![window(WindowKind::Session, 62.5, false)],
            ),
        ];
        assert_eq!(panel_percent(&providers, now()), Some(95));
    }

    #[test]
    fn panel_percent_waits_for_confirmation() {
        let providers = [available(
            ProviderId::Claude,
            vec![window(WindowKind::Session, 80.0, true)],
        )];
        assert_eq!(panel_percent(&providers, now()), None);
    }

    #[test]
    fn panel_percent_can_show_a_week_without_a_session() {
        let providers = [available(
            ProviderId::Claude,
            vec![window(WindowKind::Weekly, 50.0, false)],
        )];
        assert_eq!(panel_percent(&providers, now()), Some(50));
    }

    #[test]
    fn panel_gauge_shows_a_critical_week_even_with_fresh_sessions() {
        let providers = [
            available(
                ProviderId::Claude,
                vec![
                    window(WindowKind::Session, 20.0, false),
                    window(WindowKind::Weekly, 95.0, false),
                ],
            ),
            available(
                ProviderId::Codex,
                vec![
                    window(WindowKind::Session, 62.6, false),
                    window(WindowKind::Weekly, 10.0, false),
                ],
            ),
        ];
        let (id, w, _) = focus(&providers, now(), None).unwrap();
        assert_eq!(
            (id, w.kind, level(w.used_percent)),
            (ProviderId::Claude, WindowKind::Weekly, Level::Critical)
        );
        assert_eq!(panel_percent(&providers, now()), Some(95));
        let (id, w, _) = focus(&providers, now(), Some(ProviderId::Codex)).unwrap();
        assert_eq!((id, w.kind), (ProviderId::Codex, WindowKind::Session));
    }

    #[test]
    fn panel_gauge_first_provider_wins_on_equal_sessions() {
        let providers = [
            available(
                ProviderId::Claude,
                vec![
                    window(WindowKind::Session, 40.0, false),
                    window(WindowKind::Weekly, 1.0, false),
                ],
            ),
            available(
                ProviderId::Codex,
                vec![
                    window(WindowKind::Session, 40.0, false),
                    window(WindowKind::Weekly, 2.0, false),
                ],
            ),
        ];
        assert_eq!(panel_gauge(&providers, now()).unwrap().weekly, Some(1.0));
    }

    #[test]
    fn panel_gauge_missing_window_gets_no_bar() {
        let session_only = [available(
            ProviderId::Claude,
            vec![window(WindowKind::Session, 30.0, false)],
        )];
        assert_eq!(
            panel_gauge(&session_only, now()),
            Some(PanelGauge {
                session: Some(30.0),
                weekly: None,
            })
        );
        let weekly_only = [available(
            ProviderId::Claude,
            vec![window(WindowKind::Weekly, 50.0, false)],
        )];
        assert_eq!(
            panel_gauge(&weekly_only, now()),
            Some(PanelGauge {
                session: None,
                weekly: Some(50.0),
            })
        );
    }

    #[test]
    fn panel_gauge_omits_expired_window() {
        let only_expired = [available(
            ProviderId::Claude,
            vec![window(WindowKind::Session, 80.0, true)],
        )];
        assert_eq!(panel_gauge(&only_expired, now()), None);
        let week_left = [available(
            ProviderId::Claude,
            vec![
                window(WindowKind::Session, 80.0, true),
                window(WindowKind::Weekly, 30.0, false),
            ],
        )];
        assert_eq!(
            panel_gauge(&week_left, now()),
            Some(PanelGauge {
                session: None,
                weekly: Some(30.0),
            })
        );
    }

    #[test]
    fn window_figure_distinguishes_reset_from_a_real_zero() {
        assert_eq!(
            window_figure(&window(WindowKind::Session, 0.0, true), now()),
            WindowFigure::Unknown
        );
        assert_eq!(
            window_figure(&window(WindowKind::Session, 0.0, false), now()),
            WindowFigure::Used(0.0)
        );
        assert_eq!(
            window_figure(&window(WindowKind::Weekly, 80.0, false), now()),
            WindowFigure::Used(80.0)
        );
    }

    fn window_captured(kind: WindowKind, expired: bool, age_secs: i64) -> QuotaWindow {
        QuotaWindow {
            captured_at: now() - chrono::Duration::seconds(age_secs),
            ..window(kind, 50.0, expired)
        }
    }

    #[test]
    fn window_figure_expired_depends_on_capture_age() {
        let figure = |expired, age| {
            window_figure(&window_captured(WindowKind::Session, expired, age), now())
        };
        assert_eq!(figure(true, 10 * 60), WindowFigure::Unknown);
        assert_eq!(figure(true, 30 * 60), WindowFigure::Unknown);
        assert_eq!(figure(true, 31 * 60), WindowFigure::Unknown);
        assert_eq!(figure(false, 14 * 3600), WindowFigure::Used(50.0));
    }

    #[test]
    fn panel_gauge_stale_expired_window_gets_no_bar() {
        let stale = [available(
            ProviderId::Claude,
            vec![
                window_captured(WindowKind::Session, true, 31 * 60),
                window_captured(WindowKind::Weekly, false, 31 * 60),
            ],
        )];
        assert_eq!(panel_gauge(&stale, now()), None);
        assert_eq!(panel_percent(&stale, now()), None);
        let fresh = [available(
            ProviderId::Claude,
            vec![window_captured(WindowKind::Session, true, 60)],
        )];
        assert_eq!(panel_gauge(&fresh, now()), None);
    }

    #[test]
    fn stale_age_only_past_the_threshold() {
        let age = |windows: &[(i64, bool)]| stale_age_secs(&usage_captured(windows), now());
        assert_eq!(age(&[(30 * 60, false)]), None);
        assert_eq!(age(&[(30 * 60 + 1, false)]), Some(30 * 60 + 1));
        // Warn even if another window was just updated.
        assert_eq!(age(&[(3 * 3600, true), (60, false)]), Some(10800));
        assert_eq!(age(&[]), None);
    }

    fn popup_kinds(windows: Vec<QuotaWindow>) -> Vec<WindowKind> {
        let report = available(ProviderId::Claude, windows);
        let ProviderStatus::Available(usage) = &report.status else {
            unreachable!();
        };
        popup_windows(usage).map(|w| w.kind).collect()
    }

    #[test]
    fn popup_windows_keep_expired_ones_in_order() {
        let kinds = popup_kinds(vec![
            window(WindowKind::Session, 0.0, true),
            window(WindowKind::Weekly, 30.0, false),
        ]);
        assert_eq!(kinds, [WindowKind::Session, WindowKind::Weekly]);
    }

    #[test]
    fn popup_windows_all_expired_is_not_empty() {
        let kinds = popup_kinds(vec![
            window(WindowKind::Session, 0.0, true),
            window(WindowKind::Weekly, 0.0, true),
        ]);
        assert_eq!(kinds.len(), 2);
    }

    #[test]
    fn popup_windows_empty_and_never_invented() {
        assert!(popup_kinds(vec![]).is_empty());
        assert_eq!(
            popup_kinds(vec![window(WindowKind::Weekly, 10.0, false)]),
            [WindowKind::Weekly]
        );
    }

    fn usage_captured(ages_secs: &[(i64, bool)]) -> ProviderUsage {
        ProviderUsage {
            plan: None,
            windows: ages_secs
                .iter()
                .map(|(age, expired)| QuotaWindow {
                    captured_at: now() - chrono::Duration::seconds(*age),
                    ..window(WindowKind::Session, 10.0, *expired)
                })
                .collect(),
        }
    }

    #[test]
    fn quota_age_is_known_however_recent_the_capture() {
        // A running Claude Code session refreshes the capture every few
        // seconds: the age must still be there (it used to be hidden under
        // five minutes, so the line never showed for Claude Code).
        assert_eq!(
            quota_age_secs(&usage_captured(&[(3, false)]), now()),
            Some(3)
        );
        assert_eq!(
            quota_age_secs(&usage_captured(&[(0, false)]), now()),
            Some(0)
        );
        // The most recent capture among the windows.
        assert_eq!(
            quota_age_secs(&usage_captured(&[(3, false), (310, false)]), now()),
            Some(3)
        );
        // Old data, and windows that have all ended: still an age.
        assert_eq!(
            quota_age_secs(&usage_captured(&[(756, false)]), now()),
            Some(756)
        );
        assert_eq!(
            quota_age_secs(&usage_captured(&[(7200, true)]), now()),
            Some(7200)
        );
        // No figure at all: no age.
        assert_eq!(quota_age_secs(&usage_captured(&[]), now()), None);
    }

    #[test]
    fn quota_age_under_a_minute_is_just_now() {
        for age in [0, 3, 59, -5] {
            assert!(quota_age_is_just_now(age), "{age}");
        }
        for age in [60, 61, 756] {
            assert!(!quota_age_is_just_now(age), "{age}");
        }
    }

    #[test]
    fn api_key_is_named_only_for_the_api_plan() {
        assert!(no_quota_is_api_key(Some("api")));
        // `rate_limits` null or absent: no plan, the cause is unknown.
        assert!(!no_quota_is_api_key(None));
        assert!(!no_quota_is_api_key(Some("plus")));
        assert!(!no_quota_is_api_key(Some("")));
        assert!(!no_quota_is_api_key(Some("API")));
    }

    #[test]
    fn provider_without_quota_never_counts_as_zero() {
        let providers = [
            report(ProviderId::Claude, ProviderStatus::Absent),
            report(
                ProviderId::Codex,
                ProviderStatus::NoQuota {
                    plan: Some("api".into()),
                },
            ),
        ];
        assert_eq!(panel_percent(&providers, now()), None);
        assert_eq!(panel_gauge(&providers, now()), None);
    }

    #[test]
    fn panel_gauge_without_any_window() {
        assert_eq!(panel_gauge(&[], now()), None);
        let providers = [
            report(ProviderId::Claude, ProviderStatus::Absent),
            available(ProviderId::Codex, vec![]),
        ];
        assert_eq!(panel_gauge(&providers, now()), None);
    }

    fn tokens(input: u64) -> TokenCounts {
        TokenCounts {
            input,
            ..Default::default()
        }
    }

    fn current(input: u64) -> ClaudeUsageWindow {
        ClaudeUsageWindow {
            start: now(),
            end: now(),
            is_active: true,
            estimated: true,
            tokens: tokens(input),
            by_model: BTreeMap::new(),
            message_count: 1,
            last_activity: now(),
        }
    }

    fn sorted_usage(providers: &[ProviderId]) -> Vec<ModelUsage> {
        let count = providers.len() as u64;
        providers
            .iter()
            .enumerate()
            .map(|(index, &provider)| ModelUsage {
                model: format!("model-{index}"),
                provider,
                tokens: tokens((count - index as u64) * 10),
            })
            .collect()
    }

    fn view(providers: &[ProviderId], open: bool) -> ModelsView {
        let usage = sorted_usage(providers);
        let view = models_view(&usage, open);
        assert!(
            view.shown.windows(2).all(|pair| pair[0] < pair[1]),
            "indices must be strictly increasing: {:?}",
            view.shown
        );
        assert!(view.shown.iter().all(|&i| i < usage.len()));
        view
    }

    const CL: ProviderId = ProviderId::Claude;
    const CX: ProviderId = ProviderId::Codex;

    #[test]
    fn models_view_pins_best_model_of_each_provider() {
        let v = view(&[CL, CL, CL, CX, CL], false);
        assert_eq!(v.shown, vec![0, 1, 2, 3]);
        assert!(v.foldable);
        assert_eq!(view(&[CL, CL, CL, CX, CL], true).shown, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn models_view_not_foldable_when_nothing_is_hidden() {
        let v = view(&[CL, CL, CL, CX], false);
        assert_eq!(v.shown, vec![0, 1, 2, 3]);
        assert!(!v.foldable);
    }

    #[test]
    fn models_view_pins_only_the_best_of_a_provider() {
        let v = view(&[CL, CL, CL, CX, CX], false);
        assert_eq!(v.shown, vec![0, 1, 2, 3]);
        assert!(v.foldable);
    }

    #[test]
    fn models_view_provider_already_in_top_is_not_duplicated() {
        let v = view(&[CX, CL, CL, CL, CX], false);
        assert_eq!(v.shown, vec![0, 1, 2]);
        assert!(v.foldable);
    }

    #[test]
    fn models_view_pins_far_away_best_model() {
        let v = view(&[CL, CL, CL, CL, CL, CL, CX, CX], false);
        assert_eq!(v.shown, vec![0, 1, 2, 6]);
        assert!(v.foldable);
    }

    #[test]
    fn models_view_small_lists_show_everything() {
        for providers in [&[][..], &[CL, CX][..], &[CL, CL, CX][..]] {
            for open in [false, true] {
                let v = view(providers, open);
                assert_eq!(v.shown, (0..providers.len()).collect::<Vec<_>>());
                assert!(!v.foldable);
            }
        }
    }

    #[test]
    fn models_view_provider_without_entry_adds_no_line() {
        let v = view(&[CL, CL, CL, CL], false);
        assert_eq!(v.shown, vec![0, 1, 2]);
        assert!(v.foldable);
    }

    #[test]
    fn only_codex_unknown_model_is_unknown() {
        let usage = |provider, model: &str| ModelUsage {
            model: model.into(),
            provider,
            tokens: TokenCounts::default(),
        };
        assert!(model_is_unknown(&usage(ProviderId::Codex, UNKNOWN_MODEL)));
        assert!(!model_is_unknown(&usage(ProviderId::Claude, UNKNOWN_MODEL)));
        assert!(!model_is_unknown(&usage(ProviderId::Codex, "gpt-x")));
    }

    #[test]
    fn today_shown_only_when_it_adds_information() {
        let same = ClaudeUsage {
            current: Some(current(100)),
            today: tokens(100),
        };
        assert!(!show_today(&same));
        let more = ClaudeUsage {
            current: Some(current(100)),
            today: tokens(300),
        };
        assert!(show_today(&more));
        let no_window = ClaudeUsage {
            current: None,
            today: tokens(5),
        };
        assert!(show_today(&no_window));
        let nothing = ClaudeUsage {
            current: None,
            today: TokenCounts::default(),
        };
        assert!(!show_today(&nothing));
    }

    #[test]
    fn claude_activity() {
        let nothing = ClaudeUsage {
            current: None,
            today: TokenCounts::default(),
        };
        assert!(!claude_has_activity(&nothing));
        let today_only = ClaudeUsage {
            current: None,
            today: tokens(1),
        };
        assert!(claude_has_activity(&today_only));
        let window = ClaudeUsage {
            current: Some(current(0)),
            today: TokenCounts::default(),
        };
        assert!(claude_has_activity(&window));
    }

    #[test]
    fn monthly_quota_can_take_focus_over_an_active_session() {
        let monthly = available(
            ProviderId::Codex,
            vec![window(WindowKind::Monthly, 98., false)],
        );
        let mut reports = vec![monthly];
        assert_eq!(focus(&reports, now(), None).unwrap().1.used_percent, 98.);
        reports.push(available(
            ProviderId::Claude,
            vec![window(WindowKind::Session, 15., false)],
        ));
        assert_eq!(focus(&reports, now(), None).unwrap().0, ProviderId::Codex);
        assert_eq!(
            readings(&reports, now())
                .filter(|(_, w)| w.used_percent >= 90.)
                .count(),
            1
        );
        assert_eq!(
            focus(&reports, now(), Some(ProviderId::Codex)).unwrap().0,
            ProviderId::Codex
        );
    }
    #[test]
    fn stale_or_unrelated_week_is_never_paired() {
        for mut week in [
            window_captured(WindowKind::Weekly, false, 14400),
            window(WindowKind::Weekly, 80., false),
        ] {
            if fresh(&week, now()) {
                week.limit_id = "another".into();
            }
            let reports = [available(
                ProviderId::Claude,
                vec![window(WindowKind::Session, 0., false), week],
            )];
            assert!(focus(&reports, now(), None).unwrap().2.is_none());
        }
    }
    #[test]
    fn notifications_skip_baseline_replay_and_suspension() {
        use crate::alerts::{Alerts, Settings};
        use collector::{ModelWindow, OllamaStatus, Snapshot};
        let cfg = Settings {
            renew: true,
            codex: true,
            ..Default::default()
        };
        let mut a = Alerts::default();
        let mut feed = |t: i64, percent: f32, key: &str| {
            let at = now() + chrono::Duration::seconds(t);
            let mut w = window(WindowKind::Session, percent, false);
            w.captured_at = at;
            w.window_minutes = Some(300);
            w.limit_id = key.into();
            w.resets_at = Some(
                now()
                    + chrono::Duration::seconds(if key == "renew" && t < 80 { 80 } else { 10800 }),
            );
            let s = Snapshot {
                taken_at: at,
                ollama: OllamaStatus::Disabled,
                gpus: vec![],
                claude: ClaudeUsage {
                    current: None,
                    today: Default::default(),
                },
                providers: vec![available(ProviderId::Codex, vec![w])],
                model_window: ModelWindow {
                    start: at,
                    end: at,
                    estimated: false,
                },
                codex_models: Default::default(),
            };
            a.observe(&s, cfg, None).len()
        };
        for (t, (p, n)) in [(74., 0), (76., 1), (91., 1), (89., 0), (92., 0)]
            .into_iter()
            .enumerate()
        {
            assert_eq!(feed(t as i64, p, "a"), n);
        }
        assert_eq!(feed(5, 74., "b"), 0);
        assert_eq!(feed(6, 92., "b"), 1);
        assert_eq!(feed(7, 74., "c"), 0);
        assert_eq!(feed(70, 92., "c"), 0);
        assert_eq!(feed(3, 95., "c"), 0);
        assert_eq!(feed(75, 96., "renew"), 0);
        assert_eq!(feed(79, 12., "renew"), 0);
        assert_eq!(feed(81, 2., "renew"), 1);
        assert_eq!(feed(82, 2., "renew"), 0);
    }
}
