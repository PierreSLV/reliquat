// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use chrono::Local;
use collector::Config as Sources;

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub(crate) enum Page {
    #[default]
    Main,
    Model,
    Remote,
    ExtraDetail(ExtraSource),
    ProviderDetail(ProviderId),
    Arrange,
    Preferences,
    Alerts,
    Health,
    History,
    HistorySettings,
    HistoryExport,
}
/// Entry of the Diagnostic page, one per source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusItem {
    Provider(ProviderId),
    Extra(ExtraSource),
    Gpu,
    Ollama,
    Remote,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsFold {
    Preferences,
    Alerts,
    Discovery,
}
impl SettingsFold {
    pub(super) fn page(self) -> Page {
        match self {
            Self::Preferences => Page::Preferences,
            Self::Alerts => Page::Alerts,
            Self::Discovery => Page::Health,
        }
    }
}

impl Page {
    pub(super) fn settings(self) -> bool {
        matches!(self, Self::Preferences | Self::Alerts | Self::Health)
    }
    pub(super) fn parent(self) -> Option<Self> {
        match self {
            Self::Main => None,
            Self::Remote
            | Self::Model
            | Self::History
            | Self::ExtraDetail(_)
            | Self::ProviderDetail(_)
            | Self::Arrange
            | Self::Preferences
            | Self::Alerts
            | Self::Health => Some(Self::Main),
            Self::HistorySettings | Self::HistoryExport => Some(Self::History),
        }
    }
}
#[derive(Default)]
pub(super) struct CodexCheck {
    pub generation: u64,
    pub pending: bool,
    pub poller: Arc<Mutex<Option<codex_usage::DefaultCodexPoller>>>,
    pub last: Option<DateTime<Utc>>,
    pub success: Option<DateTime<Utc>>,
    pub next: Option<DateTime<Utc>>,
    pub result: String,
}
impl CodexCheck {
    fn reset_diagnostics(&mut self) {
        self.generation += 1;
        self.last = None;
        self.success = None;
        self.next = None;
        self.result.clear();
    }
}

type ResultInfo = (Option<(String, bool)>, Option<DateTime<Utc>>);
pub(super) fn poll(poller: Arc<Mutex<Option<codex_usage::DefaultCodexPoller>>>) -> ResultInfo {
    use codex_usage::{PollOutcome::*, ReadError};
    let now = Utc::now();
    let missing = || {
        (
            Some((fl!("poll-failed"), false)),
            Some(now + chrono::Duration::minutes(5)),
        )
    };
    let Ok(mut lock) = poller.lock() else {
        return missing();
    };
    if lock.is_none() {
        *lock = codex_usage::default_poller();
    }
    let Some(p) = lock.as_mut() else {
        return missing();
    };
    let result = match p.poll(now) {
        NotDue => None,
        Updated => Some((fl!("poll-ok"), true)),
        NotInstalled | Failed(ReadError::NotInstalled) => Some((fl!("no-cli"), false)),
        Failed(ReadError::Timeout) => Some((fl!("ollama-failure-timeout"), false)),
        Failed(ReadError::Rpc) => Some((fl!("rpc-error"), false)),
        Failed(_) => Some((fl!("poll-failed"), false)),
    };
    (result, p.next_attempt())
}
pub(super) fn selected_gpu<'a>(s: &'a Snapshot, c: &Sources) -> Option<&'a GpuMemory> {
    if !c.local.gpu {
        return None;
    }
    if c.local.card.is_empty() {
        s.primary_gpu()
    } else {
        s.gpus.iter().find(|g| g.card == c.local.card)
    }
}
pub(crate) fn period(w: &QuotaWindow) -> String {
    match w.kind {
        WindowKind::Session => fl!("window-session"),
        WindowKind::Weekly => fl!("window-week"),
        WindowKind::Monthly => fl!("window-month"),
        WindowKind::Other => fmt::window_length(w.window_minutes, &fl!("unit-day"))
            .unwrap_or_else(|| w.label.clone()),
    }
}
pub(super) fn quota_name(q: &QuotaWindow) -> String {
    if q.limit_id.is_empty() || q.limit_id == "codex" {
        period(q)
    } else {
        format!("{} · {}", q.limit_id, period(q))
    }
}
#[derive(PartialEq, Debug)]
pub(super) enum Freshness {
    Waiting,
    Fresh,
    Partial,
}
pub(super) fn health(windows: &[QuotaWindow], now: DateTime<Utc>) -> Freshness {
    match windows.iter().filter(|w| summary::fresh(w, now)).count() {
        0 => Freshness::Waiting,
        n if n == windows.len() => Freshness::Fresh,
        _ => Freshness::Partial,
    }
}

pub(super) fn session_tip(
    id: ProviderId,
    q: &QuotaWindow,
    now: DateTime<Utc>,
    prefs: Settings,
) -> String {
    let mut line = format!(
        "{} · {} · {}",
        summary::subscription_name(id),
        period(q),
        quota_value(q.used_percent, prefs.remaining)
    );
    if let Some(at) = q.resets_at.filter(|at| *at > now) {
        let reset = if prefs.clock
            && at.with_timezone(&Local).date_naive() == now.with_timezone(&Local).date_naive()
        {
            at.with_timezone(&Local).format("%H:%M").to_string()
        } else {
            fmt::reset_short((at - now).num_seconds(), &fl!("unit-day"))
        };
        line.push_str(&format!(" ↻ {reset}"));
    }
    line
}
/// Panel text beside the logo of the subscription.
pub(super) fn quota_captions(windows: &[&QuotaWindow], prefs: Settings) -> String {
    match windows {
        [one] => quota_caption(one, prefs),
        // Two limits: a space inside each one, a dot between them.
        all => all
            .iter()
            .map(|w| quota_caption(w, prefs).replace(" · ", " "))
            .collect::<Vec<_>>()
            .join(" · "),
    }
}
pub(super) fn quota_caption(window: &QuotaWindow, prefs: Settings) -> String {
    let label = match window.kind {
        WindowKind::Session => fl!("panel-session"),
        WindowKind::Weekly => fl!("panel-week"),
        WindowKind::Monthly => fl!("panel-month"),
        WindowKind::Other => period(window),
    };
    let value = if prefs.remaining {
        100. - window.used_percent
    } else {
        window.used_percent
    };
    format!("{label} · {}", percent(value))
}

pub(super) fn quota_value(used: f32, remaining: bool) -> String {
    let (value, unit) = if remaining {
        (100. - used, fl!("left-unit"))
    } else {
        (used, fl!("used"))
    };
    format!("{} {unit}", percent(value))
}

/// Same figure as beside a bar, for a source folded on one line.
pub(super) fn short_quota(used: f32, remaining: bool) -> String {
    let value = if remaining { 100. - used } else { used };
    let percent = value.round().to_string();
    if remaining {
        fl!("remaining-percent", percent = percent)
    } else {
        fl!("panel-percent", percent = percent)
    }
}

pub(super) fn format_time(at: DateTime<Utc>, clock: &str) -> String {
    let local = at.with_timezone(&Local);
    format!(
        "{} {}",
        local.format(&fl!("date-pattern")),
        local.format(clock)
    )
}

pub(super) fn time(t: Option<DateTime<Utc>>) -> String {
    t.map(|at| format_time(at, "%H:%M"))
        .unwrap_or_else(|| "—".into())
}

pub(super) fn button<'a>(label: impl Into<Cow<'a, str>>, action: Message) -> Element<'a, Message> {
    widget::button::standard(label).on_press(action).into()
}
pub(super) fn switch<'a>(
    name: impl Into<Cow<'a, str>> + 'a,
    enabled: bool,
    msg: Message,
) -> Element<'a, Message> {
    widget::toggler(enabled)
        .label(name.into().into_owned())
        .width(Length::Fill)
        .text_size(14)
        .spacing(8)
        .on_toggle(move |_| msg.clone())
        .into()
}
pub(super) fn group<'a>(label: String) -> Element<'a, Message> {
    widget::Column::new()
        .spacing(8)
        .push(widget::divider::horizontal::default())
        .push(widget::text::heading(label))
        .into()
}

fn alert_groups(s: &Sources, p: Settings) -> (bool, bool) {
    (
        (s.providers.claude && p.claude) || (s.providers.codex && p.codex),
        (s.local.gpu && p.gpu) || (s.local.ollama && p.server),
    )
}
// Only skip unchanged display preferences and alert rules. Source permissions
// and read-only mode must still be re-evaluated every cycle.
pub(super) type SettingsStamp = [Option<(i64, i64, u64)>; 2];
fn settings_stamp(path: &std::path::Path) -> Option<SettingsStamp> {
    use std::os::unix::fs::MetadataExt;
    let mut stamp = [None; 2];
    for (slot, file) in stamp.iter_mut().zip(["windows.json", "display.json"]) {
        match std::fs::metadata(path.with_file_name(file)) {
            Ok(m) => *slot = Some((m.ctime(), m.ctime_nsec(), m.ino())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return None,
        }
    }
    Some(stamp)
}
impl AppModel {
    pub(super) fn reload(&mut self, settings: bool) {
        if settings {
            self.reload_settings();
        }
        let cfg = match Sources::read_default() {
            Ok(s) => {
                self.config_error = None;
                s
            }
            Err(e) => {
                self.config_error = Some(e.to_string());
                Sources::suspended()
            }
        };
        self.apply_sources(cfg);
    }

    fn reload_settings(&mut self) {
        let stamp = collector::config::default_config_file()
            .as_deref()
            .and_then(settings_stamp);
        if stamp.is_none() || stamp != self.settings_stamp {
            self.settings_stamp = stamp;
            let rules = alerts::read("windows.json");
            if rules != self.alerts.rules {
                self.alerts.rules = rules;
                self.alerts.pause();
            }
            let prefs = Settings::load();
            if prefs != self.preferences {
                self.apply_preferences(prefs);
            }
        }
    }

    pub(super) fn apply_sources(&mut self, cfg: Sources) {
        let old = &self.sources;
        if cfg.providers != old.providers
            || cfg.local.gpu != old.local.gpu
            || cfg.local.ollama != old.local.ollama
            || cfg.codex != old.codex
        {
            self.generation += 1;
        }
        let codex_changed = cfg.online(ProviderId::Codex) != old.online(ProviderId::Codex);
        if codex_changed {
            self.codex_check.reset_diagnostics();
        }
        for id in ExtraSource::ALL {
            if id.enabled(&cfg.extra) != id.enabled(&old.extra)
                || id == ExtraSource::LmStudio
                    && cfg.extra.lm_studio_port != old.extra.lm_studio_port
            {
                let state = &mut self.extra_sources[id.index()];
                *state = super::extra_ui::State {
                    epoch: state.epoch + 1,
                    ..Default::default()
                };
            }
        }
        if cfg.ollama_remote.enabled != old.ollama_remote.enabled
            || cfg.ollama_remote.url != old.ollama_remote.url
        {
            self.remote.epoch += 1;
            self.remote.pending = false;
            self.remote.reading = None;
            self.remote.started = None;
        }
        if cfg.local.ollama != old.local.ollama {
            self.local_generation += 1;
            self.last_ollama = None;
            self.last_ok = None;
            self.installed = None;
            self.listed_at = None;
            self.ollama_failure = None;
            self.model = Default::default();
            self.hold.clear();
            if self.page == Page::Model {
                self.page = Page::Main;
            }
        }
        if cfg.local.read_only != old.local.read_only {
            self.hold.clear();
        }
        if cfg.providers.claude != old.providers.claude
            || cfg.providers.codex != old.providers.codex
        {
            self.rolling
                .retain(|m| cfg.providers.is_enabled(m.provider));
        }
        if let Some(s) = &mut self.snapshot {
            for report in &mut s.providers {
                if !cfg.providers.is_enabled(report.id) {
                    report.status = ProviderStatus::Disabled;
                } else if (report.id == ProviderId::Codex && codex_changed)
                    || matches!(report.status, ProviderStatus::Disabled)
                {
                    report.status = ProviderStatus::Absent;
                }
            }
            if !cfg.local.ollama {
                s.ollama = OllamaStatus::Disabled;
            }
            if !cfg.local.gpu {
                s.gpus.clear();
            }
        }
        self.sources = cfg;
    }
    pub(super) fn combined_example(&self, snapshot: &Snapshot, pin: Pin, local: String) -> String {
        if let Some((label, ..)) = pin
            .extra()
            .and_then(|id| self.extra_panel(self.view_now(), Some(id)))
        {
            return format!("{label} · {local}");
        }
        summary::panel_quotas(
            &snapshot.providers,
            self.view_now(),
            match pin {
                Pin::Claude => Some(ProviderId::Claude),
                Pin::Codex => Some(ProviderId::Codex),
                _ => None,
            },
            self.preferences.panel_quotas,
        )
        .map(|(_, windows)| format!("{} · {local}", quota_captions(&windows, self.preferences)))
        .unwrap_or(local)
    }
    pub(super) fn local_label(&self, s: &Snapshot) -> Option<(String, String, f32)> {
        let gpu = selected_gpu(s, &self.sources)
            .filter(|g| g.vram_total_bytes > 0 && g.vram_used_bytes <= g.vram_total_bytes);
        let models = if let OllamaStatus::Running { models, .. } = &s.ollama {
            Some((
                format!("{} AI", models.len()),
                format!(
                    "Ollama · {}",
                    if models.is_empty() {
                        fl!("no-loaded")
                    } else {
                        fl!("loaded-count", count = models.len().to_string())
                    }
                ),
                0.,
            ))
        } else {
            None
        };
        if self.preferences.panel() == Pin::Ollama && models.is_some() {
            return models;
        }
        gpu.map(|g| {
            let free = fmt::gib(g.vram_total_bytes - g.vram_used_bytes, &decimal());
            let pct = fmt::percent(g.vram_used_bytes, g.vram_total_bytes);
            (
                format!("GPU {}", fl!("panel-percent", percent = pct.to_string())),
                format!("VRAM · {free} {}", fl!("free-gib")),
                f32::from(pct),
            )
        })
        .or(models)
    }
    pub(super) fn panel_idle_tip(&self) -> String {
        if self.config_error.is_some() {
            return fl!("setup-error");
        }
        if self.collection_failed {
            return fl!("collection-failed");
        }
        if self.snapshot.as_ref().is_some_and(|s| {
            s.providers.iter().any(|r| {
                matches!(&r.status, ProviderStatus::Available(usage)
                if !usage.windows.is_empty())
            })
        }) {
            return fl!("panel-stale");
        }
        if self.sources.providers.claude
            || self.sources.providers.codex
            || self.sources.local.gpu
            || self.sources.local.ollama
            || self.sources.ollama_remote.enabled
            || ExtraSource::ALL
                .into_iter()
                .any(|id| id.enabled(&self.sources.extra))
        {
            fl!("panel-waiting")
        } else {
            fl!("panel-no-sources")
        }
    }

    pub(super) fn panel<'a>(
        &'a self,
        s: &Snapshot,
        handle: widget::icon::Handle,
        theme: &cosmic::Theme,
    ) -> Element<'a, Message> {
        let a = &self.core.applet;
        let prefs = self.preferences;
        let now = self.view_now();
        let chosen = self.active_pin();
        let pin = match chosen {
            Pin::Claude => Some(ProviderId::Claude),
            Pin::Codex => Some(ProviderId::Codex),
            _ => None,
        };
        // A chosen integration without a usable reading falls back to the
        // automatic choice, like a subscription.
        let pinned_extra = chosen
            .extra()
            .and_then(|id| self.extra_panel(now, Some(id)));
        let extra_pinned = pinned_extra.is_some();
        let local = (now - s.taken_at <= chrono::Duration::seconds(30))
            .then(|| self.local_label(s))
            .flatten();
        let resource = matches!(chosen, Pin::Gpu | Pin::Ollama);
        let fallback = pinned_extra.or_else(|| {
            (pin.is_none() && !resource)
                .then(|| self.extra_panel(now, None))
                .flatten()
        });
        let focus = summary::panel_quotas(&s.providers, now, pin, prefs.panel_quotas)
            .filter(|_| local.is_none() || !resource);
        let (w, h) = a.suggested_size(true);
        let (major, minor) = a.suggested_padding(true);
        let horizontal = a.is_horizontal();
        let height = f32::from(h);
        let mut tip = None;
        // Source shown in the panel, identified by its logo.
        let mut logo = None;

        let mut values = vec![];
        let mut text = String::new();
        let prioritize_extra = fallback.as_ref().is_some_and(|(_, _, p, _)| {
            extra_pinned
                || focus.is_none()
                || p.iter().any(|p| {
                    focus
                        .as_ref()
                        .is_some_and(|(_, shown)| shown.iter().all(|w| *p > w.used_percent))
                })
        });
        let focus = focus.filter(|_| !prioritize_extra);
        if let Some((id, shown)) = &focus {
            values.extend(shown.iter().map(|q| q.used_percent));
            tip = Some(
                shown
                    .iter()
                    .map(|q| session_tip(*id, q, now, prefs))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            text = quota_captions(shown, prefs);
            logo = self.section_icon((*id).into());
        }
        let mut extra_quota = false;
        if prioritize_extra
            && let Some((label, tooltip, used, id)) = fallback
            && (extra_pinned || !used.is_empty() || local.is_none())
        {
            text = label;
            logo = self.section_icon(id.into());
            tip = Some(tooltip);
            extra_quota = !used.is_empty();
            values.extend(used);
        }
        let shows_quota = focus.is_some() || extra_quota;
        if let Some((v, t, p)) = local {
            if tip.is_none() {
                tip = Some(t);
                if let Some(percent) = v.strip_prefix("GPU ") {
                    text = percent.to_owned();
                    logo = Some(gpu_icon());
                    values.push(p);
                } else {
                    text = v;
                    logo = self.section_icon(IconId::Ollama);
                }
            } else if shows_quota && prefs.combined && horizontal {
                text.push_str(&format!(" · {v}"));
            }
        }
        let mut bars = widget::Column::new()
            .spacing((height * PANEL_BAR_SPACING).round().max(1.))
            .align_x(Alignment::Center);
        if values.is_empty() && logo.is_none() {
            bars = bars.push(widget::icon(handle).size(h));
        }
        for v in values.iter().copied() {
            bars = bars.push(panel_bar(
                v,
                if horizontal {
                    f32::from(w) * PANEL_BAR_WIDTH
                } else {
                    f32::from(w)
                },
                (height * PANEL_BAR_GIRTH).round().max(2.),
                shows_quota && prefs.remaining,
                if shows_quota {
                    prefs.level(v)
                } else {
                    summary::level(v)
                },
                theme,
            ));
        }
        // Vertical panels only reserve an icon's width. The tooltip keeps the full reading.
        // A source without a gauge keeps its logo and its figure.
        let gauges = !values.is_empty();
        let no_text = prefs.compact && gauges;
        let period_tag = (!no_text && !horizontal)
            .then(|| {
                let (_, shown) = focus.as_ref()?;
                let [only] = shown.as_slice() else {
                    return None;
                };
                match only.kind {
                    WindowKind::Session => Some("5h".to_owned()),
                    WindowKind::Weekly => Some(format!("7{}", fl!("unit-day"))),
                    WindowKind::Monthly => Some(format!("30{}", fl!("unit-day"))),
                    WindowKind::Other => None,
                }
            })
            .flatten();
        let caption = if no_text || !horizontal {
            String::new()
        } else {
            text
        };
        let highest = values.iter().copied().fold(0., f32::max);
        let label = (!caption.is_empty()).then(|| {
            let mut l = a.text(caption).wrapping(Wrapping::None);
            if let Some(color) = level_color(
                theme,
                if shows_quota {
                    prefs.level(highest)
                } else {
                    summary::level(highest)
                },
            ) {
                l = l.class(cosmic::theme::Text::Color(color));
            }
            l
        });
        let bars = (gauges || logo.is_none()).then_some(bars);
        let logo = logo
            .filter(|_| !(gauges && prefs.compact && prefs.bare))
            .map(|logo| widget::icon(logo).size(h));
        let content: Element<'_, Message> = if horizontal {
            widget::Row::new()
                .push_maybe(logo)
                .push_maybe(bars)
                .push_maybe(label)
                .spacing(4)
                .align_y(Alignment::Center)
                .into()
        } else {
            widget::Column::new()
                .push_maybe(logo)
                .push_maybe(bars)
                .push_maybe(period_tag.map(|tag| legend(tag).size(10).wrapping(Wrapping::None)))
                .spacing(2)
                .align_x(Alignment::Center)
                .into()
        };
        let button = widget::button::custom(content)
            .padding(if horizontal {
                [minor, major]
            } else {
                [major, minor]
            })
            .class(cosmic::theme::Button::AppletIcon)
            .on_press(Message::TogglePopup);
        a.autosize_window(a.applet_tooltip(
            button,
            tip.unwrap_or_else(|| self.panel_idle_tip()),
            self.popup.is_some(),
            Message::Surface,
            self.core.main_window_id(),
        ))
        .into()
    }
    pub(super) fn settings_tabs(&self) -> Element<'_, Message> {
        let mut tabs = line().spacing(4);
        for (page, name) in [
            (Page::Preferences, fl!("preferences-tab")),
            (Page::Alerts, fl!("alerts")),
            (Page::Health, fl!("diagnostic-tab")),
        ] {
            tabs = tabs.push(
                widget::button::custom(
                    widget::text::body(name)
                        .size(13)
                        .width(Length::Fill)
                        .align_x(Horizontal::Center),
                )
                .width(Length::Fill)
                .padding([6, 2])
                .class(button_style::tab(self.page == page))
                .on_press(Message::Show(page)),
            );
        }
        tabs.into()
    }

    pub(super) fn advanced(&self, fold: SettingsFold, warning: bool) -> Element<'_, Message> {
        disclosure(
            line()
                .push(widget::text::heading(fl!("advanced")))
                .push_maybe(warning.then(|| legend(fl!("advanced-warning")))),
            self.settings_fold == Some(fold),
            Message::FoldSettings(fold),
        )
    }

    pub(super) fn advanced_discovery(&self) -> Element<'_, Message> {
        let mut section = widget::Column::new()
            .spacing(10)
            .push(self.advanced(SettingsFold::Discovery, self.discovery_failed));
        if self.settings_fold == Some(SettingsFold::Discovery) {
            section = section
                .push(widget::text::heading(fl!("detect-title")))
                .push(self.discovery_view())
                .push(
                    widget::button::link(fl!("detect-refresh"))
                        .padding(0)
                        .class(button_style::link())
                        .on_press_maybe((!self.discovery_pending).then_some(Message::Discover)),
                );
        }
        section.into()
    }

    pub(super) fn nav_header(&self) -> Element<'_, Message> {
        let title = match self.page {
            Page::Main => {
                let mut gear = widget::icon::from_svg_bytes(include_bytes!(
                    "../../resources/settings-symbolic.svg"
                ));
                gear.symbolic = true;
                let title = fl!("app-name");
                let header = line()
                    .push(widget::text::heading(title))
                    .push(widget::space::horizontal());
                let edit = widget::button::icon(arrange::edit_symbol())
                    .extra_small()
                    .tooltip(fl!("arrange-title"))
                    .on_press(Message::Show(Page::Arrange));
                let mut history_icon = widget::icon::from_svg_bytes(include_bytes!(
                    "../../resources/tokens-symbolic.svg"
                ));
                history_icon.symbolic = true;
                return header
                    .push_maybe((!self.arranged_items().is_empty()).then_some(edit))
                    .push(
                        widget::button::icon(history_icon)
                            .extra_small()
                            .tooltip(fl!("hist-title"))
                            .on_press(Message::Show(Page::History)),
                    )
                    .push(
                        widget::button::icon(gear)
                            .extra_small()
                            .tooltip(fl!("settings"))
                            .on_press(Message::Show(Page::Preferences)),
                    )
                    .into();
            }
            Page::Arrange => {
                return line()
                    .push(widget::text::heading(fl!("arrange-title")))
                    .push(widget::space::horizontal())
                    .push(
                        widget::button::icon(arrange::done_symbol())
                            .extra_small()
                            .tooltip(fl!("arrange-done"))
                            .on_press(Message::Show(Page::Main)),
                    )
                    .into();
            }
            Page::ProviderDetail(id) => summary::subscription_name(id).to_owned(),
            Page::Model => fl!("model-info"),
            Page::Remote => fl!("remote-ollama"),
            Page::ExtraDetail(source) => source.name().to_owned(),
            Page::History => fl!("hist-title"),
            Page::HistorySettings => fl!("hist-options"),
            Page::HistoryExport => fl!("export-title"),
            Page::Preferences | Page::Alerts | Page::Health => fl!("settings"),
        };
        let mut header = line()
            .push(
                widget::button::icon(widget::icon::from_name("go-previous-symbolic"))
                    .extra_small()
                    .tooltip(fl!("back"))
                    .on_press(Message::Show(self.back_page().unwrap_or(Page::Main))),
            )
            .push(widget::text::heading(title));
        if self.page == Page::History {
            let mut handle = widget::icon::from_svg_bytes(include_bytes!(
                "../../resources/settings-symbolic.svg"
            ));
            handle.symbolic = true;
            header = header.push(widget::space::horizontal());
            if self
                .history
                .data
                .as_ref()
                .is_some_and(|data| data.exportable())
            {
                let mut export = widget::icon::from_svg_bytes(include_bytes!(
                    "../../resources/export-symbolic.svg"
                ));
                export.symbolic = true;
                header = header.push(
                    widget::button::icon(export)
                        .extra_small()
                        .tooltip(fl!("export-title"))
                        .on_press_maybe(
                            (!self.history.busy).then_some(Message::Show(Page::HistoryExport)),
                        ),
                );
            }
            header = header.push(
                widget::button::icon(handle)
                    .extra_small()
                    .tooltip(fl!("hist-options"))
                    .on_press(Message::Show(Page::HistorySettings)),
            );
        }
        if self.page == Page::Health {
            header = header.push(widget::space::horizontal()).push(
                widget::button::icon(widget::icon::from_name("view-refresh-symbolic"))
                    .extra_small()
                    .tooltip(fl!("refresh-local"))
                    .on_press(Message::Retry),
            );
        }
        header.into()
    }
    pub(super) fn page_view(&self, theme: &cosmic::Theme) -> Element<'_, Message> {
        // Settings use the same compact rhythm on every tab.
        let compact = matches!(self.page, Page::Preferences | Page::Alerts | Page::Health);
        let mut col = widget::Column::new().spacing(if compact { 4 } else { 10 });
        if self.save_error {
            col = col.push(widget::text::body(fl!("save-error")));
        }
        if let Some(error) = &self.config_error {
            return col
                .push(widget::text::body(fl!("config-bad")))
                .push(legend(error.clone()))
                .push(button(fl!("retry"), Message::Retry))
                .push_maybe((self.page == Page::Health).then(|| self.advanced_discovery()))
                .into();
        }
        let Some(s) = self.snapshot.as_ref() else {
            return col
                .push(legend(fl!("loading")))
                .push_maybe((self.page == Page::Health).then(|| self.advanced_discovery()))
                .into();
        };
        let src = &self.sources;
        let pref = self.preferences;
        let online = src.providers.claude || src.providers.codex;
        let local = src.local.gpu || src.local.ollama;
        let remote = src.ollama_remote.enabled;
        let extra = ExtraSource::ALL
            .into_iter()
            .any(|id| id.enabled(&src.extra));
        if !online && !local && !remote && !extra && matches!(self.page, Page::Alerts) {
            return home::home_link(fl!("choose"), Message::Show(Page::Preferences));
        }
        match self.page {
            Page::History | Page::HistorySettings | Page::HistoryExport => {
                return self.history_view(theme);
            }
            Page::Model => return self.model_view(s),
            Page::Remote => return self.remote_view(),
            Page::ExtraDetail(source) => return self.extra_detail(source, theme),
            Page::ProviderDetail(id) => return self.provider_detail(id),
            Page::Arrange => {
                col = col.push(self.arrange_view());
            }
            Page::Main => col = col.push(popup_content(s, self, theme)),
            Page::Preferences => col = col.push(self.preferences_view(s)),
            Page::Alerts => {
                macro_rules! opt {
                    ($title:expr,$key:ident) => {
                        col = col.push(switch(
                            $title,
                            pref.$key,
                            Message::Preferences(Settings {
                                $key: !pref.$key,
                                ..pref
                            }),
                        ))
                    };
                }
                let (watch_online, watch_local) = alert_groups(src, pref);
                if online {
                    col = col.push(widget::text::heading(fl!("cloud-title")));
                }
                if src.providers.claude {
                    col = col.push(self.source_switch(
                        self.section_icon(ProviderId::Claude.into()),
                        summary::subscription_name(ProviderId::Claude).to_owned(),
                        pref.claude,
                        None,
                        Message::Preferences(Settings {
                            claude: !pref.claude,
                            ..pref
                        }),
                    ));
                }
                if src.providers.codex {
                    col = col.push(self.source_switch(
                        self.section_icon(ProviderId::Codex.into()),
                        summary::subscription_name(ProviderId::Codex).to_owned(),
                        pref.codex,
                        None,
                        Message::Preferences(Settings {
                            codex: !pref.codex,
                            ..pref
                        }),
                    ));
                }
                if watch_online {
                    col = col.push(group(fl!("thresholds")));
                    for (name, threshold, min, max, critical) in [
                        (fl!("warning"), pref.warn, 5, pref.critical - 5, false),
                        (fl!("critical"), pref.critical, pref.warn + 5, 100, true),
                    ] {
                        let change = |v| {
                            Message::Preferences(if critical {
                                Settings {
                                    critical: v,
                                    ..pref
                                }
                            } else {
                                Settings { warn: v, ..pref }
                            })
                        };
                        col = col.push(
                            line()
                                .push(widget::text::body(name))
                                .push(widget::space::horizontal())
                                .push(button("−", change(threshold.saturating_sub(5).max(min))))
                                .push(widget::text::body(fl!(
                                    "panel-percent",
                                    percent = threshold.to_string()
                                )))
                                .push(button("+", change((threshold + 5).min(max)))),
                        );
                    }
                }
                if local {
                    col = col.push(if online {
                        group(fl!("local-title"))
                    } else {
                        widget::text::heading(fl!("local-title")).into()
                    });
                }
                if src.local.gpu {
                    opt!(format!("VRAM ≥ {} · 30 s", percent(90.)), gpu);
                }
                if src.local.ollama {
                    opt!(fl!("server-alert"), server);
                }
                if extra {
                    col = col.push(legend(fl!("alerts-integrations")));
                }
                if !watch_online && !watch_local {
                    if online || local || !extra {
                        col = col.push(legend(fl!("alerts-off")));
                    }
                    return col.into();
                }
                col = col.push(widget::divider::horizontal::default());
                let now = Utc::now().timestamp();
                let muted = pref.until > now;
                col = col.push(button(
                    if muted {
                        format!(
                            "{} · {}",
                            fl!("resume"),
                            time(DateTime::from_timestamp(pref.until, 0))
                        )
                    } else {
                        fl!("pause")
                    },
                    Message::Preferences(Settings {
                        until: if muted { 0 } else { now + 3600 },
                        ..pref
                    }),
                ));
                if muted {
                    col = col.push(
                        line()
                            .push(button(
                                "− 15 min",
                                Message::Preferences(Settings {
                                    until: pref.until.saturating_sub(900).max(now),
                                    ..pref
                                }),
                            ))
                            .push(button(
                                "+ 15 min",
                                Message::Preferences(Settings {
                                    until: pref.until.saturating_add(900),
                                    ..pref
                                }),
                            )),
                    );
                }
                if watch_online {
                    let forecast_unavailable = pref.predictive
                        && (pref.weekly || pref.other)
                        && self.history.buffer.prefs.since == 0;
                    col = col
                        .push(widget::divider::horizontal::default())
                        .push(self.advanced(SettingsFold::Alerts, forecast_unavailable));
                }
                if watch_online && self.settings_fold == Some(SettingsFold::Alerts) {
                    col = col.push(widget::text::heading(fl!("periods")));
                    opt!(fl!("window-session"), session);
                    opt!(fl!("window-week"), weekly);
                    opt!(fl!("other-limits"), other);
                    opt!(fl!("notify-renew"), renew);
                    if pref.weekly || pref.other {
                        opt!(fl!("forecast-toggle"), predictive);
                        col = col.push(legend(if self.history.buffer.prefs.since == 0 {
                            fl!("forecast-disabled")
                        } else {
                            fl!("forecast-info")
                        }));
                    }
                    let readings = summary::readings(&s.providers, self.view_now())
                        .filter(|(id, q)| {
                            pref.watches(*id, q.kind)
                                && q.window_minutes.is_some()
                                && q.resets_at.is_some()
                        })
                        .collect::<Vec<_>>();
                    if !readings.is_empty() {
                        col = col.push(disclosure(
                            line().push(widget::text::body(fl!("per-limit"))),
                            self.rules_open,
                            Message::Rules,
                        ));
                    }
                    if self.rules_open {
                        for (id, q) in readings {
                            let Some(m) = q.window_minutes else { continue };
                            if !pref.watches(id, q.kind) || q.resets_at.is_none() {
                                continue;
                            }
                            let key = format!("{}:{}:{}", id.key(), q.limit_id, m);
                            let (thresholds, renew) =
                                self.alerts.rules.get(&key).copied().unwrap_or((true, true));
                            col = col
                                .push(legend(format!(
                                    "{} · {}",
                                    summary::subscription_name(id),
                                    quota_name(q)
                                )))
                                .push(switch(
                                    fl!("global-rule"),
                                    thresholds,
                                    Message::Rule(key.clone(), !thresholds, renew),
                                ));
                            if pref.renew {
                                col = col.push(switch(
                                    fl!("notify-renew"),
                                    renew,
                                    Message::Rule(key, thresholds, !renew),
                                ));
                            }
                        }
                    }
                }
            }
            Page::Health => col = col.push(self.diagnostic_view(s)),
        }
        col.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_cache_notices_atomic_replacements_and_removal() {
        let dir = std::env::temp_dir().join(format!("cosmic-settings-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let config = dir.join("config.toml");
        let prefs = dir.join("display.json");
        let empty = settings_stamp(&config);
        std::fs::write(&prefs, "{}").unwrap();
        let first = settings_stamp(&config);
        assert_ne!(empty, first);
        let tmp = dir.join("new");
        std::fs::write(&tmp, "{}").unwrap();
        std::fs::rename(tmp, &prefs).unwrap();
        assert_ne!(first, settings_stamp(&config));
        std::fs::remove_file(prefs).unwrap();
        assert_eq!(empty, settings_stamp(&config));
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn catalog_schedule_for_two_panels() {
        for (expanded, expected) in [(false, 2), (true, 8)] {
            let mut last = None;
            let mut calls = 0;
            for t in (0u64..60).step_by(5) {
                if catalog_due(last.map(|l| Duration::from_secs(t - l)), expanded) {
                    calls += 2;
                    last = Some(t);
                }
            }
            assert_eq!(calls, expected);
        }
    }
    #[test]
    fn partial_readings_are_not_fresh() {
        let now = DateTime::from_timestamp(1800000000, 0).unwrap();
        let mut windows = [300, 10080].map(|minutes| {
            QuotaWindow::from_capture(
                WindowKind::from_minutes(Some(minutes)),
                Some(minutes),
                30.,
                Some(now + chrono::Duration::days(1)),
                now,
                now,
            )
        });
        assert_eq!(health(&[], now), Freshness::Waiting);
        assert_eq!(health(&windows, now), Freshness::Fresh);
        windows[1].captured_at = now - chrono::Duration::hours(4);
        assert_eq!(health(&windows, now), Freshness::Partial);
        windows[0].expired = true;
        assert_eq!(health(&windows, now), Freshness::Waiting);
    }
    #[test]
    fn only_active_sources_unlock_notifications() {
        let mut cfg = Sources::default();
        let pref = Settings {
            codex: true,
            gpu: true,
            ..Default::default()
        };
        assert_eq!(alert_groups(&cfg, Settings::default()), (false, false));
        assert_eq!(alert_groups(&cfg, pref), (true, true));
        cfg.profile(false, true);
        assert_eq!(alert_groups(&cfg, pref), (false, true));
        cfg.local.gpu = false;
        assert_eq!(alert_groups(&cfg, pref), (false, false));
        cfg.profile(true, false);
        assert_eq!(alert_groups(&cfg, pref), (true, false));
    }
}
