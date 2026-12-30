// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use cosmic::iced::core::text::{Ellipsize, EllipsizeHeightLimit};

const FOLDED_STATUS_WIDTH: f32 = 150.;

pub(super) fn official_usage(id: ProviderId) -> &'static str {
    match id {
        ProviderId::Claude => "https://claude.ai/settings/usage",
        ProviderId::Codex => "https://chatgpt.com/codex/settings/usage",
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum QuotaLook {
    Fresh(f32),
    Old(f32),
    Unknown,
}

fn quota_look(window: &QuotaWindow, now: DateTime<Utc>) -> QuotaLook {
    match summary::window_figure(window, now) {
        summary::WindowFigure::Unknown => QuotaLook::Unknown,
        summary::WindowFigure::Used(percent) if summary::fresh(window, now) => {
            QuotaLook::Fresh(percent)
        }
        summary::WindowFigure::Used(percent) => QuotaLook::Old(percent),
    }
}

fn reset_caption(window: &QuotaWindow, now: DateTime<Utc>, clock: bool) -> String {
    let Some(at) = window.resets_at else {
        return fl!("reset-none");
    };
    if clock {
        let local = at.with_timezone(&chrono::Local);
        let time = local.format("%H:%M").to_string();
        if local.date_naive() == now.with_timezone(&chrono::Local).date_naive() {
            fl!("home-reset-at", time = time)
        } else {
            let date = local.format(&fl!("date-pattern")).to_string();
            fl!("home-reset-on", date = date, time = time)
        }
    } else {
        let duration = reset_duration(at, now);
        fl!("home-reset-in", duration = duration)
    }
}

fn reset_duration(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let duration = fmt::reset_short((at - now).num_seconds(), &fl!("unit-day"));
    duration.strip_suffix(" 00").unwrap_or(&duration).to_owned()
}

pub(super) fn home_link(label: String, action: Message) -> Element<'static, Message> {
    widget::button::link(label)
        .padding(0)
        .class(button_style::link())
        .on_press(action)
        .into()
}

/// Folds or unfolds a source, at the right end of its header.
fn fold_button<'a>(open: bool, name: &str, action: Message) -> Element<'a, Message> {
    let icon = if open {
        "go-up-symbolic"
    } else {
        "go-down-symbolic"
    };
    let label = if open {
        fl!("fold-source", name = name)
    } else {
        fl!("unfold-source", name = name)
    };
    let button = widget::button::custom(widget::icon::from_name(icon).size(CHEVRON_SIZE))
        .class(cosmic::theme::Button::Icon)
        .padding(4)
        .name(label)
        .on_press(action);
    // Keep the chevron on the right edge shared with the other rows.
    widget::container(button).padding([-2., -4.]).into()
}

fn old_quota_bar_color(theme: &cosmic::Theme) -> Color {
    use widget::progress_bar::style::{Catalog, Class};

    let track = theme.style(&Class::default(), true, false).track_color;
    let text: Color = theme.cosmic().on_bg_color().into();
    let blend = |base, foreground| base * 0.7 + foreground * 0.3;
    Color::from_rgb(
        blend(track.r, text.r),
        blend(track.g, text.g),
        blend(track.b, text.b),
    )
}

/// Icon and name of a source: opens its details. The chevron after the name
/// tells it apart from the one that folds the source.
pub(super) fn title_row<'a>(
    icon: Option<widget::icon::Handle>,
    name: &'a str,
    details: Message,
) -> widget::Row<'a, Message, cosmic::Theme> {
    let title = header_button(
        line()
            .push_maybe(icon.map(|icon| widget::icon(icon).size(PROVIDER_ICON_SIZE)))
            .push(widget::text::heading(name).wrapping(Wrapping::None))
            .push(widget::icon::from_name("go-next-symbolic").size(12)),
        details,
    );
    // The hover background reaches past the title: keep it off the status.
    line().push(
        widget::container(title)
            .width(Length::Fill)
            .padding(cosmic::iced::Padding {
                right: CLICKABLE_ROW_INSET,
                ..Default::default()
            }),
    )
}

/// One client of the folded local section.
fn client_line<'a>(
    icon: Option<widget::icon::Handle>,
    name: String,
    (status, ok): (String, bool),
) -> Element<'a, Message> {
    line()
        .push_maybe(icon.map(|icon| widget::icon(icon).size(PROVIDER_ICON_SIZE)))
        .push(
            widget::text::body(name)
                .width(Length::Fill)
                .wrapping(Wrapping::WordOrGlyph),
        )
        .push_maybe((!ok).then(|| quota_level_icon(Level::Warning)).flatten())
        .push(legend(status))
        .into()
}

/// Label of a subscription limit, with its name when there are several.
fn window_name(window: &QuotaWindow) -> String {
    if window.limit_id.is_empty() || window.limit_id == "codex" {
        period(window)
    } else {
        format!("{} · {}", window.limit_id, period(window))
    }
}

/// `update` is the action of an old or unknown reading. `None` when the
/// caller shows a single link for all of its limits.
pub(super) fn quota_block<'a>(
    label: String,
    window: &QuotaWindow,
    now: DateTime<Utc>,
    prefs: Settings,
    theme: &cosmic::Theme,
    update: Option<Message>,
    forecast: Option<String>,
) -> Element<'a, Message> {
    let look = quota_look(window, now);
    let known = match look {
        QuotaLook::Fresh(used) | QuotaLook::Old(used) => Some(used),
        QuotaLook::Unknown => None,
    };
    let shown = known.map_or_else(
        || fl!("reset-none"),
        |used| {
            if prefs.remaining {
                fl!(
                    "remaining-percent",
                    percent = (100. - used).round().to_string()
                )
            } else {
                fl!("panel-percent", percent = used.round().to_string())
            }
        },
    );
    let (level, color) = match look {
        QuotaLook::Fresh(used) => {
            let level = prefs.level(used);
            (level, level_color(theme, level))
        }
        _ => (Level::Normal, legend_style(theme).color),
    };
    let mut value = widget::text::heading(shown);
    if let Some(color) = color {
        value = value.class(cosmic::theme::Text::Color(color));
    }
    let mut block = widget::Column::new().spacing(4).push(
        line()
            .push(widget::text::body(label).width(Length::Fill))
            .push_maybe(quota_level_icon(level))
            .push(value),
    );
    if let Some(used) = known {
        let fraction = used / 100.;
        let mut bar = widget::progress_bar::determinate_linear(if prefs.remaining {
            1. - fraction
        } else {
            fraction
        })
        .width(Length::Fill)
        .girth(6);
        if matches!(look, QuotaLook::Old(_)) {
            bar = bar.bar_color(old_quota_bar_color(theme));
        } else if let Some(color) = color {
            bar = bar.bar_color(color);
        }
        block = block.push(bar);
    }
    match look {
        QuotaLook::Fresh(_) => {
            if let Some(forecast) = forecast {
                let color = theme.cosmic().warning_color().into();
                block = block.push(legend(forecast).class(cosmic::theme::Text::Color(color)));
            } else {
                block = block.push(legend(reset_caption(window, now, prefs.clock)));
            }
        }
        _ => {
            block = block.push_maybe(update.map(|action| home_link(fl!("home-update"), action)));
        }
    }
    block.into()
}

impl AppModel {
    pub(super) fn home_forecast(
        &self,
        id: ProviderId,
        window: &QuotaWindow,
        now: DateTime<Utc>,
    ) -> Option<String> {
        if self.history.buffer.prefs.since == 0 {
            return None;
        }
        let forecast = self
            .history
            .forecasts
            .iter()
            .find(|f| f.matches_display(id, window, now))?;
        let range = fmt::forecast_range(forecast.hours, &fl!("unit-day"));
        let reset = reset_duration(window.resets_at?, now);
        Some(fl!("home-forecast", range = range, reset = reset))
    }

    fn provider_detected(&self, id: ProviderId, snapshot: &Snapshot) -> bool {
        if id == ProviderId::Claude && summary::claude_has_activity(&snapshot.claude) {
            return true;
        }
        self.discovery.as_ref().is_some_and(|report| {
            let (tool, files) = match id {
                ProviderId::Claude => {
                    (report.claude, report.claude_projects || report.claude_cache)
                }
                ProviderId::Codex => (report.codex, report.codex_sessions),
            };
            files || tool.binary.is_some() || tool.launcher || tool.appimage
        })
    }

    fn home_refresh_help(&self, id: ProviderId) -> Element<'_, Message> {
        match id {
            ProviderId::Claude => note(fl!("claude-statusline-refresh")),
            ProviderId::Codex if self.sources.online(id) => {
                let check = &self.codex_check;
                let result = if check.result.is_empty() {
                    fl!("waiting")
                } else {
                    check.result.clone()
                };
                widget::Column::new()
                    .spacing(4)
                    .push(key_value(fl!("home-codex-last-result"), result))
                    .push(key_value(fl!("next"), controls::time(check.next)))
                    .into()
            }
            ProviderId::Codex => widget::Column::new()
                .spacing(4)
                .push(note(fl!("home-codex-enable-help")))
                .push(home_link(
                    fl!("preferences-tab"),
                    Message::Show(Page::Preferences),
                ))
                .into(),
        }
    }

    /// One line for a folded subscription: its most used fresh limit.
    fn provider_status(
        &self,
        report: &collector::ProviderReport,
        now: DateTime<Utc>,
    ) -> (String, Level, bool) {
        match &report.status {
            ProviderStatus::Available(usage) if !usage.windows.is_empty() => usage
                .windows
                .iter()
                .filter(|w| summary::fresh(w, now))
                .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
                .map_or_else(
                    || (fl!("home-update"), Level::Normal, true),
                    |w| {
                        (
                            format!(
                                "{} · {}",
                                period(w),
                                controls::short_quota(w.used_percent, self.preferences.remaining)
                            ),
                            self.preferences.level(w.used_percent),
                            true,
                        )
                    },
                ),
            ProviderStatus::NoQuota { .. } => (fl!("extra-no-quota"), Level::Normal, true),
            _ => (fl!("home-configure"), Level::Normal, true),
        }
    }

    /// Header shared by the subscriptions and the integrations.
    fn source_header<'a>(
        &self,
        item: HomeItem,
        icon: IconId,
        name: &'a str,
        details: Message,
        (text, level, ok): (String, Level, bool),
        theme: &cosmic::Theme,
    ) -> Element<'a, Message> {
        let folded = self.preferences.folded(item);
        let mut row = title_row(self.section_icon(icon), name, details.clone());
        if text == fl!("home-update") {
            // Beside the name, open or not: no extra line under the limits.
            row = row.push(home_link(text, details));
        } else if folded {
            // The name and the chevron keep their place whatever the text.
            let mut text = legend(text)
                .wrapping(Wrapping::None)
                .ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
            if let Some(color) = level_color(theme, level) {
                text = text.class(cosmic::theme::Text::Color(color));
            }
            row = row
                .push_maybe(quota_level_icon(if ok { level } else { Level::Warning }))
                .push(widget::container(text).max_width(FOLDED_STATUS_WIDTH));
        }
        row.push(fold_button(
            !folded,
            name,
            Message::Preferences(self.preferences.toggle_fold(item)),
        ))
        .into()
    }

    fn home_provider<'a>(
        &'a self,
        id: ProviderId,
        item: HomeItem,
        snapshot: &'a Snapshot,
        now: DateTime<Utc>,
        theme: &cosmic::Theme,
    ) -> Option<Element<'a, Message>> {
        let report = snapshot.providers.iter().find(|r| r.id == id)?;
        let prefs = self.preferences;
        if !self.sources.providers.is_enabled(id)
            || !prefs.home_provider(id)
            || matches!(report.status, ProviderStatus::Disabled)
        {
            return None;
        }
        let known = match &report.status {
            ProviderStatus::Available(usage) => !usage.windows.is_empty(),
            ProviderStatus::NoQuota { .. } => true,
            _ => false,
        };
        if !known && !self.provider_detected(id, snapshot) {
            return None;
        }
        let mut col = widget::Column::new()
            .spacing(theme.cosmic().space_xs())
            .push(self.source_header(
                item,
                id.into(),
                summary::subscription_name(id),
                Message::Show(Page::ProviderDetail(id)),
                self.provider_status(report, now),
                theme,
            ));
        if prefs.folded(item) {
            return Some(col.into());
        }
        match &report.status {
            ProviderStatus::Available(usage) if known => {
                let shared_update = usage.windows.iter().all(|w| !summary::fresh(w, now));
                for window in summary::popup_windows(usage) {
                    col = col.push(quota_block(
                        window_name(window),
                        window,
                        now,
                        prefs,
                        theme,
                        (!shared_update).then_some(Message::Show(Page::ProviderDetail(id))),
                        self.home_forecast(id, window, now),
                    ));
                }
            }
            ProviderStatus::NoQuota { plan } => {
                col = col.push(note(if summary::no_quota_is_api_key(plan.as_deref()) {
                    fl!("no-quota-api")
                } else {
                    fl!("no-quota-unknown")
                }));
            }
            _ => {
                let route = match id {
                    ProviderId::Claude => Message::ClaudeHelp,
                    ProviderId::Codex => Message::Show(Page::Preferences),
                };
                col = col.push(
                    line()
                        .push(widget::text::body(fl!("reset-none")).width(Length::Fill))
                        .push(home_link(fl!("home-configure"), route)),
                );
            }
        }
        Some(col.into())
    }

    fn home_extra<'a>(
        &'a self,
        id: ExtraSource,
        item: HomeItem,
        theme: &cosmic::Theme,
    ) -> Option<Element<'a, Message>> {
        let config = &self.sources.extra;
        if !id.enabled(config) || config.hidden[id.index()] {
            return None;
        }
        let mut col = widget::Column::new()
            .spacing(theme.cosmic().space_xs())
            .push(self.source_header(
                item,
                id.into(),
                id.name(),
                Message::Show(Page::ExtraDetail(id)),
                (
                    self.extra_home_status(id),
                    self.extra_level(id),
                    self.extra_sources[id.index()].last_error.is_none(),
                ),
                theme,
            ));
        if !self.preferences.folded(item) {
            for row in self.extra_home_rows(id, theme) {
                col = col.push(row);
            }
        }
        Some(col.into())
    }

    /// Details of a subscription: how to refresh it, age, local tokens.
    pub(super) fn provider_detail(&self, id: ProviderId) -> Element<'_, Message> {
        let now = self.view_now();
        let mut col = widget::Column::new().spacing(10);
        let Some(snapshot) = &self.snapshot else {
            return col.push(note(fl!("loading"))).into();
        };
        let windows =
            snapshot
                .providers
                .iter()
                .find(|r| r.id == id)
                .and_then(|report| match &report.status {
                    ProviderStatus::Available(usage) => Some(usage.windows.as_slice()),
                    ProviderStatus::NoQuota { .. } => None,
                    _ => Some(&[]),
                });
        if windows.is_some_and(|w| w.is_empty() || w.iter().any(|w| !summary::fresh(w, now))) {
            col = col.push(self.home_refresh_help(id));
        }
        for window in windows.unwrap_or_default() {
            col = col.push(key_value(
                window_name(window),
                controls::format_time(window.captured_at, "%H:%M"),
            ));
        }
        if windows.is_some_and(|w| !w.is_empty()) {
            col = col.push(legend(fl!("detail-readings")));
        }
        col = col.push(home_link(
            fl!("home-official-usage"),
            Message::OpenUsage(id),
        ));
        let tokens = provider_details_rows(snapshot, id);
        if !tokens.is_empty() {
            col = col
                .push(widget::divider::horizontal::default())
                .push(widget::text::heading(fl!("home-claude-tokens-source")));
            for row in tokens {
                col = col.push(row);
            }
        }
        col.into()
    }

    fn show_ollama_home(&self) -> bool {
        self.sources.local.ollama && self.preferences.home_visible(Pin::Ollama)
    }

    fn show_lm_home(&self) -> bool {
        let config = &self.sources.extra;
        config.lm_studio && !config.hidden[ExtraSource::LmStudio.index()]
    }

    /// Loaded LM Studio instances, when it is shown and answers.
    fn lm_loaded(&self) -> Option<usize> {
        let models = self.lm_studio().filter(|_| self.show_lm_home())?;
        Some(models.iter().map(|m| m.contexts.len()).sum())
    }

    fn show_remote_home(&self) -> bool {
        self.sources.ollama_remote.enabled && self.preferences.home_visible(Pin::Ollama)
    }

    fn home_gpu<'a>(&self, snapshot: &'a Snapshot) -> Option<&'a GpuMemory> {
        self.preferences
            .home_visible(Pin::Gpu)
            .then(|| selected_gpu(snapshot, &self.sources))
            .flatten()
            .filter(|card| valid_memory(card))
    }

    pub(super) fn local_expanded(&self, snapshot: &Snapshot) -> bool {
        self.local_open.unwrap_or_else(|| {
            self.home_gpu(snapshot).is_some_and(|g| g.vram_used_bytes as f64 / g.vram_total_bytes as f64 >= 0.9)
                || self.show_ollama_home() && matches!(&snapshot.ollama, OllamaStatus::Running { models, .. } if !models.is_empty())
                || self.show_remote_home() && matches!(&self.remote.reading, Some((_, Ok(models))) if !models.is_empty())
                || self.lm_loaded().is_some_and(|n| n > 0)
        })
    }

    fn local_section<'a>(
        &'a self,
        snapshot: &'a Snapshot,
        theme: &cosmic::Theme,
    ) -> Option<Element<'a, Message>> {
        let show_gpu = self.sources.local.gpu && self.preferences.home_visible(Pin::Gpu);
        let show_ollama = self.show_ollama_home();
        let show_remote = self.show_remote_home();
        let show_lm = self.show_lm_home();
        if !show_gpu && !show_ollama && !show_remote && !show_lm {
            return None;
        }
        let open = self.local_expanded(snapshot);
        let icon = if open {
            "go-up-symbolic"
        } else {
            "go-down-symbolic"
        };
        let memory = self.home_gpu(snapshot).filter(|_| !open).map(|gpu| {
            legend(fl!(
                "local-summary-vram",
                used = fmt::gib(gpu.vram_used_bytes, &decimal()),
                total = fmt::gib(gpu.vram_total_bytes, &decimal())
            ))
        });
        let row = line()
            .push(widget::text::heading(fl!("local-title")).width(Length::Fill))
            .push_maybe(memory)
            .push(widget::icon::from_name(icon).size(CHEVRON_SIZE));
        let mut col = widget::Column::new()
            .spacing(6)
            .push(header_button(row, Message::LocalDetails));
        if !open {
            // Every client keeps its name: "no model" alone says nothing.
            if show_ollama {
                col = col.push(client_line(
                    self.section_icon(IconId::Ollama),
                    fl!("ollama"),
                    self.ollama_health(snapshot),
                ));
            }
            if show_remote {
                col = col.push(client_line(
                    self.section_icon(IconId::Ollama),
                    self.remote_name(),
                    self.remote_health(),
                ));
            }
            if show_lm {
                col = col.push(client_line(
                    self.section_icon(IconId::LmStudio),
                    ExtraSource::LmStudio.name().to_owned(),
                    self.lm_studio_health(),
                ));
            }
        }
        if open {
            if show_gpu {
                col = col.push(self.local_gpu_details(snapshot));
            }
            if show_ollama {
                let mut idle = 0;
                let rows = ollama_control_rows(snapshot, self, theme, &mut idle);
                let mut header = line()
                    .push_maybe(
                        self.section_icon(IconId::Ollama)
                            .map(|icon| widget::icon(icon).size(PROVIDER_ICON_SIZE)),
                    )
                    .push(widget::text::heading(fl!("ollama")).width(Length::Fill));
                if let OllamaStatus::Running { models, .. } = &snapshot.ollama
                    && !models.is_empty()
                    && idle > 0
                {
                    header = header.push(legend(fl!(
                        "catalog",
                        active = models.len().to_string(),
                        idle = idle.to_string()
                    )));
                    let chevron = if self.inventory_open {
                        "go-up-symbolic"
                    } else {
                        "go-down-symbolic"
                    };
                    col = col.push(header_button(
                        header.push(widget::icon::from_name(chevron).size(CHEVRON_SIZE)),
                        Message::Inventory,
                    ));
                } else {
                    let (status, _) = self.ollama_health(snapshot);
                    col = col.push(header.push(legend(status)));
                }
                for row in rows {
                    col = col.push(row);
                }
            }
            if show_remote {
                col = col.push(self.remote_link());
            }
            if show_lm {
                for row in self.lm_studio_rows() {
                    col = col.push(row);
                }
            }
        }
        Some(col.into())
    }

    fn local_gpu_details<'a>(&'a self, snapshot: &'a Snapshot) -> Element<'a, Message> {
        let cards = if self.sources.local.all_gpus {
            snapshot.gpus.as_slice()
        } else {
            selected_gpu(snapshot, &self.sources).map_or(&[][..], std::slice::from_ref)
        };
        let icon = gpu_icon();
        let header = line()
            .push(widget::icon(icon).size(PROVIDER_ICON_SIZE))
            .push(widget::text::heading(fl!("gpu-title")));
        let mut col = widget::Column::new()
            .spacing(4)
            .push(if cards.iter().any(valid_memory) {
                disclosure(header, self.gpu_details, Message::GpuDetails)
            } else {
                header.into()
            });
        if cards.is_empty() {
            col = col.push(note(fl!("gpu-missing")));
        }
        for card in cards {
            for row in gpu_rows(card, self.gpu_details) {
                col = col.push(row);
            }
            if self.gpu_details
                && let Some(s) = self.sensors.get(&card.card)
            {
                let mut values = vec![];
                if let Some(b) = card.busy_percent {
                    values.push(format!("GPU {}", percent(f32::from(b))));
                }
                if let Some(t) = s.celsius {
                    values.push(format!("{t} °C"));
                }
                if let Some(w) = s.watts {
                    values.push(format!("{w} W"));
                }
                if !values.is_empty() {
                    col = col.push(note(values.join("   ·   ")));
                }
            }
        }
        col.into()
    }
}

pub(super) fn popup_content<'a>(
    snapshot: &'a Snapshot,
    app: &'a AppModel,
    theme: &cosmic::Theme,
) -> Element<'a, Message> {
    let now = app.view_now();
    let mut col = widget::Column::new().spacing(theme.cosmic().space_m());
    let mut has_content = false;
    if app.collection_failed {
        col = col.push(note(fl!("collection-failed")));
    }
    // Sources reduced to one line stay close together.
    let mut lines = widget::Column::new().spacing(6);
    let mut pending = false;
    for item in app.preferences.order.iter() {
        let one_line = match item {
            HomeItem::Local => !app.local_expanded(snapshot),
            _ => app.preferences.folded(item),
        };
        let section = if let Some(id) = item.provider() {
            app.home_provider(id, item, snapshot, now, theme)
        } else if let Some(id) = item.extra() {
            app.home_extra(id, item, theme)
        } else {
            app.local_section(snapshot, theme)
        };
        let Some(section) = section else { continue };
        has_content = true;
        if one_line {
            lines = lines.push(section);
            pending = true;
            continue;
        }
        if std::mem::take(&mut pending) {
            col = col.push(std::mem::replace(
                &mut lines,
                widget::Column::new().spacing(6),
            ));
        }
        col = col.push(section);
    }
    if pending {
        col = col.push(lines);
    }
    if !has_content {
        if app.sources.providers.claude
            || app.sources.providers.codex
            || app.sources.local.ollama
            || app.sources.local.gpu
            || app.sources.ollama_remote.enabled
            || ExtraSource::ALL
                .into_iter()
                .any(|id| id.enabled(&app.sources.extra))
        {
            col = col.push(
                widget::Column::new()
                    .spacing(10)
                    .push(note(fl!("home-empty")))
                    .push(home_link(
                        fl!("arrange-title"),
                        Message::Show(Page::Arrange),
                    )),
            );
        } else {
            col = col.push(home_link(fl!("choose"), Message::Show(Page::Preferences)));
        }
    }
    col.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn stale_bar_is_distinct_from_its_track_and_more_muted_than_the_active_bar() {
        use widget::progress_bar::style::{Catalog, Class};

        let luminance = |color: Color| {
            let linear = |c: f32| {
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            linear(color.r) * 0.2126 + linear(color.g) * 0.7152 + linear(color.b) * 0.0722
        };
        let contrast = |a, b| {
            let a = luminance(a);
            let b = luminance(b);
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for theme in [cosmic::Theme::dark(), cosmic::Theme::light()] {
            let active = theme.style(&Class::default(), true, false);
            let muted = old_quota_bar_color(&theme);
            let ratio = contrast(muted, active.track_color);
            assert!(ratio >= 1.3, "{ratio}");
            assert!(ratio < contrast(active.bar_color, active.track_color));
        }
    }

    #[test]
    fn month_without_session_and_mixed_freshness_have_no_synthetic_zero() {
        let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let mut window = QuotaWindow::from_capture(
            WindowKind::Monthly,
            Some(43200),
            53.,
            Some(now + Duration::days(1)),
            now,
            now,
        );
        assert_eq!(quota_look(&window, now), QuotaLook::Fresh(53.));
        assert!(reset_caption(&window, now, false).contains(&fl!("unit-day")));
        assert!(reset_caption(&window, now, true).contains(':'));
        window.captured_at = now - Duration::minutes(31);
        assert_eq!(quota_look(&window, now), QuotaLook::Old(53.));
        window.resets_at = Some(now);
        assert_eq!(quota_look(&window, now), QuotaLook::Unknown);
    }
}
