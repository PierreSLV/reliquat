// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use collector::extra::{Budget, Data, Error, Failure, Group, Limit, PollReport, Reading, Source};

#[derive(Default)]
pub(super) struct State {
    pub epoch: u64,
    pub pending: bool,
    pub started: Option<Instant>,
    pub reading: Option<Reading>,
    pub last_error: Option<Failure>,
    pub(super) retry_at: Option<DateTime<Utc>>,
}

impl State {
    fn lm_studio_offline(&self, source: Source) -> bool {
        source == Source::LmStudio && self.last_error.is_some()
    }

    pub fn observe(&mut self, report: PollReport) {
        if let Some(good) = report.good
            && self.reading.as_ref().is_none_or(|old| good.at >= old.at)
        {
            self.reading = Some(good);
        }
        if let Some(failure) = report.failure
            && self.last_error.is_none_or(|old| failure.at >= old.at)
        {
            self.last_error = Some(failure);
            self.retry_at = report.retry_at;
        }
        if let (Some(good), Some(failure)) = (&self.reading, self.last_error)
            && good.at >= failure.at
        {
            self.last_error = None;
            self.retry_at = None;
        }
    }

    fn retry_deadline(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.retry_at.filter(|at| *at > now)
    }
}

fn quota_name(limit: &Limit, source: Source) -> String {
    if source == Source::Antigravity {
        return match limit.window.as_str() {
            "5h" => fl!("window-session"),
            "weekly" => fl!("window-week"),
            "monthly" => fl!("window-month"),
            _ => limit.key.clone(),
        };
    }
    match limit.key.as_str() {
        "premium_interactions" => fl!("extra-premium"),
        "chat" => fl!("extra-chat"),
        "completions" => fl!("extra-completions"),
        "ai_credits" => fl!("extra-credits"),
        _ => limit.key.replace('_', " "),
    }
}

fn usd(value: f64) -> String {
    format!("{value:.2} USD").replace('.', &decimal())
}

pub(super) fn detail_time(at: DateTime<Utc>) -> String {
    controls::format_time(at, "%H:%M")
}

fn error_text(error: Error) -> String {
    match error {
        Error::MissingCli => fl!("extra-missing-cli"),
        Error::MissingKey => fl!("extra-missing-key"),
        Error::Timeout => fl!("extra-timeout"),
        Error::Unreachable => fl!("remote-unreachable"),
        Error::Http(code) => format!("HTTP {code}"),
        Error::Invalid => fl!("extra-invalid"),
        Error::Cache => fl!("extra-cache"),
        Error::Cli => fl!("extra-cli-error"),
    }
}

fn picked_group<'a>(groups: &'a [Group], selection: &str) -> Option<&'a Group> {
    groups
        .iter()
        .find(|g| g.name == selection)
        .or(groups.first())
}

fn fresh_reading(at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    (chrono::Duration::zero()..=chrono::Duration::minutes(30)).contains(&(now - at))
}

fn active_limit(limit: &Limit, at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    !limit.unlimited
        && limit.remaining_percent.is_some()
        && limit.reset.is_none_or(|t| t > now)
        && fresh_reading(at, now)
}

/// A limit as a quota window, to share the look and the freshness rules of
/// the subscriptions. `None` for an unlimited or unreported allowance.
fn limit_window(limit: &Limit, at: DateTime<Utc>, now: DateTime<Utc>) -> Option<QuotaWindow> {
    let remaining = limit.remaining_percent.filter(|_| !limit.unlimited)?;
    let minutes = match limit.window.as_str() {
        "5h" => Some(300),
        "weekly" => Some(10080),
        "monthly" => Some(43200),
        _ => None,
    };
    Some(QuotaWindow::from_capture(
        WindowKind::from_minutes(minutes),
        minutes,
        100. - remaining,
        limit.reset,
        at,
        now,
    ))
}

fn limit_row<'a>(
    limit: &Limit,
    source: Source,
    at: DateTime<Utc>,
    now: DateTime<Utc>,
    prefs: Settings,
    theme: &cosmic::Theme,
) -> Element<'a, Message> {
    let name = quota_name(limit, source);
    if limit.unlimited {
        return key_value(name, fl!("extra-unlimited"));
    }
    match limit_window(limit, at, now) {
        Some(window) => home::quota_block(name, &window, now, prefs, theme, None, None),
        None => key_value(name, fl!("reset-none")),
    }
}

/// Budget of an API key. The bar shows the spent share, when capped.
fn budget_block<'a>(budget: &Budget) -> Element<'a, Message> {
    let mut col = widget::Column::new().spacing(4).push(
        line()
            .push(widget::text::body(fl!("extra-key-budget")).width(Length::Fill))
            .push(widget::text::heading(budget_status(budget))),
    );
    if let (Some(remaining), Some(limit)) = (budget.remaining, budget.limit)
        && limit > 0.
    {
        let spent = (1. - remaining / limit).clamp(0., 1.) as f32;
        col = col.push(
            widget::progress_bar::determinate_linear(spent)
                .width(Length::Fill)
                .girth(6),
        );
    }
    col.into()
}

fn budget_status(b: &Budget) -> String {
    match (b.remaining, b.limit) {
        (Some(n), _) => fl!("extra-budget-left", amount = usd(n)),
        (None, None) => fl!("extra-no-cap"),
        (None, Some(_)) => fl!("extra-no-quota"),
    }
}

impl AppModel {
    pub(super) fn extra_tasks(&mut self, force: bool) -> Task<cosmic::Action<Message>> {
        let mut tasks = Vec::new();
        for source in Source::ALL {
            if !force || self.extra_sources[source.index()].last_error.is_some() {
                tasks.push(self.extra_task(source, force));
            }
        }
        Task::batch(tasks)
    }

    pub(super) fn extra_task(
        &mut self,
        source: Source,
        force: bool,
    ) -> Task<cosmic::Action<Message>> {
        let now = self.view_now();
        let config = &self.sources.extra;
        let state = &mut self.extra_sources[source.index()];
        let throttled = !force
            && state
                .started
                .is_some_and(|t| t.elapsed() < Duration::from_secs(30));
        if self.config_error.is_some()
            || !source.enabled(config)
            || state.pending
            || throttled
            || force && state.retry_deadline(now).is_some()
        {
            return Task::none();
        }
        state.started = Some(Instant::now());
        state.pending = true;
        let epoch = state.epoch;
        let config = config.clone();
        cosmic::task::future(async move {
            let report =
                tokio::task::spawn_blocking(move || collector::extra::poll(source, &config, force))
                    .await
                    .unwrap_or_else(|_| {
                        Some(PollReport::from_attempt(Reading {
                            at: Utc::now(),
                            result: Err(Error::Cache),
                        }))
                    });
            Message::ExtraRead(epoch, source, report)
        })
    }

    fn extra_now(&self) -> DateTime<Utc> {
        self.view_now()
    }

    /// Panel reading of the integrations: the chosen one, or the most
    /// constrained when `only` is `None`.
    pub(super) fn extra_panel(
        &self,
        now: DateTime<Utc>,
        only: Option<Source>,
    ) -> Option<(String, String, Vec<f32>, Source)> {
        let config = &self.sources.extra;
        let mut quota = None;
        let mut other = None;
        for id in Source::ALL
            .into_iter()
            .filter(|id| id.enabled(config) && only.is_none_or(|only| only == *id))
        {
            let state = &self.extra_sources[id.index()];
            if state.lm_studio_offline(id) {
                continue;
            }
            let Some(Reading {
                at,
                result: Ok(data),
            }) = &state.reading
            else {
                continue;
            };
            if !fresh_reading(*at, now) {
                continue;
            }
            let name = match id {
                Source::Copilot => "Copilot",
                _ => id.name(),
            };
            match data {
                Data::Quotas(groups) => {
                    let Some(group) = picked_group(groups, &config.antigravity_group) else {
                        continue;
                    };
                    let used = |l: &Limit| 100. - l.remaining_percent.unwrap_or(100.);
                    let active: Vec<_> = group
                        .limits
                        .iter()
                        .filter(|l| active_limit(l, *at, now))
                        .collect();
                    // Antigravity has the two limits of a subscription.
                    let kinds: &[&str] = match self.preferences.panel_quotas {
                        PanelQuotas::Session => &["5h"],
                        PanelQuotas::Week => &["weekly"],
                        PanelQuotas::Both => &["5h", "weekly"],
                    };
                    let mut shown: Vec<_> = kinds
                        .iter()
                        .filter(|_| id == Source::Antigravity)
                        .filter_map(|kind| active.iter().copied().find(|l| l.window == *kind))
                        .collect();
                    if shown.is_empty() {
                        shown.extend(
                            active
                                .iter()
                                .copied()
                                .max_by(|a, b| used(a).total_cmp(&used(b))),
                        );
                    }
                    let highest = shown.iter().map(|l| used(l)).fold(0., f32::max);
                    if shown.is_empty()
                        || quota
                            .as_ref()
                            .is_some_and(|(_, _, last, _)| highest <= *last)
                    {
                        continue;
                    }
                    let text = if id == Source::Antigravity {
                        let windows: Vec<_> = shown
                            .iter()
                            .filter_map(|l| limit_window(l, *at, now))
                            .collect();
                        controls::quota_captions(
                            &windows.iter().collect::<Vec<_>>(),
                            self.preferences,
                        )
                    } else {
                        let value = if self.preferences.remaining {
                            100. - highest
                        } else {
                            highest
                        };
                        percent(value)
                    };
                    let tip = shown
                        .iter()
                        .map(|l| {
                            format!(
                                "{name} · {} · {}",
                                quota_name(l, id),
                                controls::quota_value(used(l), self.preferences.remaining)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    let bars: Vec<_> = shown.iter().map(|l| used(l)).collect();
                    quota = Some((text, tip, highest, (bars, id)));
                }
                Data::Models(models) => {
                    let n: usize = models.iter().map(|m| m.contexts.len()).sum();
                    other.get_or_insert_with(|| {
                        (
                            format!("{n} AI"),
                            format!("{name} · {}", fl!("extra-instances", count = n.to_string())),
                            vec![],
                            id,
                        )
                    });
                }
                Data::Budget(budget) => {
                    let status = budget_status(budget);
                    let caption = budget.remaining.map_or_else(String::new, usd);
                    other = Some((caption, format!("{name} · {status}"), vec![], id));
                }
            }
        }
        quota
            .map(|(text, tip, _, (bars, id))| (text, tip, bars, id))
            .or(other)
    }

    pub(super) fn extra_home_status(&self, id: Source) -> String {
        let state = &self.extra_sources[id.index()];
        if let Some(failure) = state.last_error {
            return error_text(failure.error);
        }
        let Some(reading) = &state.reading else {
            return fl!("loading");
        };
        let now = self.extra_now();
        if !fresh_reading(reading.at, now) {
            return fl!("home-update");
        }
        match &reading.result {
            Ok(Data::Quotas(groups)) => {
                let Some(group) = picked_group(groups, &self.sources.extra.antigravity_group)
                else {
                    return fl!("extra-no-quota");
                };
                if let Some((limit, remaining)) = group
                    .limits
                    .iter()
                    .filter(|limit| active_limit(limit, reading.at, now))
                    .filter_map(|limit| limit.remaining_percent.map(|percent| (limit, percent)))
                    .min_by(|(_, a), (_, b)| a.total_cmp(b))
                {
                    format!(
                        "{} · {}",
                        quota_name(limit, id),
                        controls::short_quota(100. - remaining, self.preferences.remaining)
                    )
                } else if group
                    .limits
                    .iter()
                    .any(|limit| limit.reset.is_some_and(|at| at <= now))
                {
                    fl!("home-update")
                } else if group.limits.iter().any(|limit| limit.unlimited) {
                    fl!("extra-unlimited")
                } else {
                    fl!("extra-no-quota")
                }
            }
            Ok(Data::Models(models)) => {
                let n: usize = models.iter().map(|m| m.contexts.len()).sum();
                fl!("extra-instances", count = n.to_string())
            }
            Ok(Data::Budget(budget)) => budget_status(budget),
            Err(error) => error_text(*error),
        }
    }

    /// Bars of an integration on the home page, like those of a subscription.
    pub(super) fn extra_home_rows<'a>(&self, id: Source, theme: &cosmic::Theme) -> Rows<'a> {
        let state = &self.extra_sources[id.index()];
        let now = self.extra_now();
        let mut rows: Rows<'a> = vec![];
        match state.reading.as_ref().map(|r| (r.at, &r.result)) {
            Some((at, Ok(Data::Quotas(groups)))) => {
                let Some(group) = picked_group(groups, &self.sources.extra.antigravity_group)
                else {
                    return vec![note(fl!("extra-no-quota"))];
                };
                if groups.len() > 1 && !group.name.is_empty() {
                    rows.push(note(group.name.clone()));
                }
                let windows: Vec<_> = group
                    .limits
                    .iter()
                    .filter_map(|l| Some((quota_name(l, id), limit_window(l, at, now)?)))
                    .collect();
                let update = Message::Show(Page::ExtraDetail(id));
                // The header already says it when every limit is old.
                let shared = windows.iter().all(|(_, w)| !summary::fresh(w, now));
                for (name, window) in &windows {
                    rows.push(home::quota_block(
                        name.clone(),
                        window,
                        now,
                        self.preferences,
                        theme,
                        (!shared).then(|| update.clone()),
                        None,
                    ));
                }
                if windows.is_empty() {
                    rows.push(note(if group.limits.iter().any(|limit| limit.unlimited) {
                        fl!("extra-unlimited")
                    } else {
                        fl!("extra-no-quota")
                    }));
                }
            }
            Some((at, Ok(Data::Budget(budget)))) if fresh_reading(at, now) => {
                rows.push(budget_block(budget));
            }
            Some((_, Ok(_))) => {}
            _ if state.last_error.is_none() => rows.push(note(fl!("loading"))),
            _ => {}
        }
        if let Some(failure) = state.last_error {
            rows.push(note(error_text(failure.error)));
        }
        rows
    }

    /// Level of the most constrained fresh limit of an integration.
    pub(super) fn extra_level(&self, id: Source) -> Level {
        let state = &self.extra_sources[id.index()];
        if state.last_error.is_some() {
            return Level::Normal;
        }
        self.extra_panel(self.extra_now(), Some(id))
            .and_then(|(_, _, used, _)| used.into_iter().reduce(f32::max))
            .map_or(Level::Normal, |used| self.preferences.level(used))
    }

    /// LM Studio inventory, only while the server answers.
    pub(super) fn lm_studio(&self) -> Option<&[collector::extra::Model]> {
        let state = &self.extra_sources[Source::LmStudio.index()];
        if state.last_error.is_some() {
            return None;
        }
        let reading = state.reading.as_ref()?;
        match &reading.result {
            Ok(Data::Models(models)) if fresh_reading(reading.at, self.extra_now()) => Some(models),
            _ => None,
        }
    }

    /// LM Studio part of the local section: read only, details on its page.
    pub(super) fn lm_studio_rows<'a>(&'a self) -> Rows<'a> {
        let models = self.lm_studio();
        let loaded = models.map_or(0, |models| {
            models.iter().map(|m| m.contexts.len()).sum::<usize>()
        });
        let status = match models {
            None => self.extra_home_status(Source::LmStudio),
            Some(_) if loaded == 0 => fl!("no-loaded"),
            Some(_) => fl!("loaded-count", count = loaded.to_string()),
        };
        let mut rows: Rows<'a> = vec![
            home::title_row(
                self.section_icon(IconId::LmStudio),
                Source::LmStudio.name(),
                Message::Show(Page::ExtraDetail(Source::LmStudio)),
            )
            .push(legend(status))
            .into(),
        ];
        let Some(models) = models else {
            return rows;
        };
        for model in models {
            for context in &model.contexts {
                rows.push(
                    line()
                        .push(
                            widget::text::body(model.name.clone())
                                .width(Length::Fill)
                                .wrapping(Wrapping::WordOrGlyph),
                        )
                        .push_maybe(context.map(|n| {
                            legend(format!("{} · {n}", fl!("model-context")))
                                .wrapping(Wrapping::None)
                        }))
                        .into(),
                );
            }
        }
        let idle: Vec<_> = models.iter().filter(|m| m.contexts.is_empty()).collect();
        if !idle.is_empty() {
            rows.push(disclosure(
                line().push(widget::text::body(fl!(
                    "idle-models",
                    count = idle.len().to_string()
                ))),
                self.lm_inventory_open,
                Message::LmInventory,
            ));
        }
        if self.lm_inventory_open {
            for model in idle {
                rows.push(
                    line()
                        .push(
                            widget::text::body(model.name.clone())
                                .width(Length::Fill)
                                .wrapping(Wrapping::WordOrGlyph),
                        )
                        .push_maybe(model.size_bytes.map(|size| {
                            legend(fl!("disk-size", size = fmt::gib(size, &decimal())))
                                .wrapping(Wrapping::None)
                        }))
                        .into(),
                );
            }
        }
        rows
    }

    /// Whether the last reading is usable, for the Diagnostic page.
    pub(super) fn extra_health(&self, id: Source) -> (String, bool) {
        let state = &self.extra_sources[id.index()];
        if let Some(failure) = state.last_error {
            return (error_text(failure.error), false);
        }
        match &state.reading {
            None => (fl!("loading"), true),
            Some(reading) if !fresh_reading(reading.at, self.extra_now()) => {
                (fl!("home-update"), false)
            }
            Some(reading) => match &reading.result {
                Ok(_) => (fl!("up-to-date"), true),
                Err(error) => (error_text(*error), false),
            },
        }
    }

    /// Times and retry of an integration, without its figures.
    pub(super) fn extra_diagnostic<'a>(&self, id: Source) -> Rows<'a> {
        let state = &self.extra_sources[id.index()];
        let mut rows: Rows<'a> = vec![];
        if let Some(reading) = &state.reading {
            rows.push(key_value(fl!("details-age"), detail_time(reading.at)));
        }
        if let Some(failure) = state.last_error {
            let next = state.retry_deadline(self.view_now());
            rows.push(key_value(fl!("attempt"), detail_time(failure.at)));
            if let Some(at) = next {
                rows.push(key_value(
                    fl!("next"),
                    controls::format_time(at, "%H:%M:%S"),
                ));
            }
            rows.push(
                widget::button::standard(fl!("retry"))
                    .on_press_maybe(
                        (!state.pending && next.is_none()).then_some(Message::RetryExtra(id)),
                    )
                    .into(),
            );
        }
        rows.push(home::home_link(
            fl!("extra-open"),
            Message::Show(Page::ExtraDetail(id)),
        ));
        rows
    }

    pub(super) fn extra_detail(&self, id: Source, theme: &cosmic::Theme) -> Element<'_, Message> {
        let mut col = widget::Column::new().spacing(10);
        if !id.enabled(&self.sources.extra) {
            return col.push(note(fl!("extra-disabled"))).into();
        }
        let state = &self.extra_sources[id.index()];
        if let Some(failure) = state.last_error {
            let next = state.retry_deadline(self.view_now());
            col = col
                .push(note(error_text(failure.error)))
                .push(key_value(fl!("attempt"), detail_time(failure.at)))
                .push_maybe(
                    next.map(|at| key_value(fl!("next"), controls::format_time(at, "%H:%M:%S"))),
                )
                .push(widget::button::standard(fl!("retry")).on_press_maybe(
                    (!state.pending && next.is_none()).then_some(Message::RetryExtra(id)),
                ));
        }
        let Some(reading) = &state.reading else {
            if state.last_error.is_some() {
                let help = match id {
                    Source::Copilot => fl!("extra-copilot-help"),
                    Source::Antigravity => fl!("extra-agy-help"),
                    Source::LmStudio => fl!("extra-lm-help"),
                    Source::OpenRouter => fl!("extra-router-help"),
                };
                return col.push(legend(help)).into();
            }
            return col.push(note(fl!("loading"))).into();
        };
        col = col.push(key_value(fl!("details-age"), detail_time(reading.at)));
        if state.lm_studio_offline(id) {
            return col.into();
        }
        let Ok(data) = &reading.result else {
            return col.into();
        };
        let now = self.extra_now();
        if !fresh_reading(reading.at, now) {
            return col.push(note(fl!("extra-stale"))).into();
        }
        match data {
            Data::Quotas(groups) => {
                if groups.is_empty() || groups.iter().all(|g| g.limits.is_empty()) {
                    col = col.push(note(fl!("extra-no-quota")));
                }
                let selected = picked_group(groups, &self.sources.extra.antigravity_group);
                for group in groups {
                    if !group.name.is_empty() {
                        let group_name = group.name.clone();
                        let mut config = self.sources.clone();
                        config.extra.antigravity_group.clone_from(&group_name);
                        let is_selected = selected.is_some_and(|g| g.name == group_name);
                        col = col.push(
                            widget::radio(
                                widget::text::body(group_name),
                                true,
                                Some(is_selected),
                                move |_| Message::Sources(config.clone()),
                            )
                            .size(16)
                            .spacing(6)
                            .width(Length::Fill),
                        );
                    }
                    for l in &group.limits {
                        col = col.push(limit_row(l, id, reading.at, now, self.preferences, theme));
                    }
                }
            }
            Data::Models(models) => {
                let mut models: Vec<_> = models.iter().collect();
                models.sort_by_key(|m| m.contexts.is_empty());
                col = col.push(legend(fl!("extra-lm-inventory")));
                for model in models {
                    col = col.push(widget::divider::horizontal::default()).push(
                        widget::text::heading(model.name.clone()).wrapping(Wrapping::WordOrGlyph),
                    );
                    if let Some(q) = &model.quantization {
                        col = col.push(note(q.clone()));
                    }
                    if let Some(size) = model.size_bytes {
                        col = col.push(key_value(
                            fl!("model-disk"),
                            fl!("ollama-vram", size = fmt::gib(size, &decimal())),
                        ));
                    }
                    if model.contexts.is_empty() {
                        col = col.push(legend(fl!("extra-not-loaded")));
                    } else {
                        col = col.push(note(fl!(
                            "extra-instances",
                            count = model.contexts.len().to_string()
                        )));
                        for context in model.contexts.iter().flatten() {
                            col = col.push(key_value(fl!("model-context"), context.to_string()));
                        }
                    }
                }
            }
            Data::Budget(b) => {
                col = col
                    .push(widget::text::heading(fl!("extra-key-budget")))
                    .push(note(budget_status(b)));
                if let Some(limit) = b.limit {
                    col = col.push(key_value(fl!("extra-key-limit"), usd(limit)));
                }
                if let Some(period) = &b.reset_period {
                    let period = match period.as_str() {
                        "daily" => fl!("extra-daily"),
                        "weekly" => fl!("window-week"),
                        "monthly" => fl!("window-month"),
                        _ => period.clone(),
                    };
                    col = col.push(key_value(fl!("extra-renewal"), period));
                }
                col = col.push(key_value(fl!("extra-total-spent"), usd(b.spent)));
                for (title, cost) in [
                    (fl!("extra-daily"), b.daily),
                    (fl!("window-week"), b.weekly),
                    (fl!("window-month"), b.monthly),
                ] {
                    if let Some(n) = cost {
                        col = col.push(key_value(title, usd(n)));
                    }
                }
            }
        }
        col.into()
    }
}
