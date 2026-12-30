// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use history::{Action as Change, Query, Risk, View, export::Format};
#[derive(Default)]
pub(super) enum ExportState {
    #[default]
    Ready,
    Writing,
    Saved(std::path::PathBuf),
    Failed(history::Failure),
}
use std::fmt::Write as _;

#[derive(Default)]
pub(super) struct State {
    pub buffer: history::local::Buffer,
    pub forecasts: Vec<history::Forecast>,
    pub query: Query,
    pub queued: Option<Query>,
    pub data: Option<Box<View>>,
    pub model: String,
    pub details: Option<(String, u32)>,
    pub busy: bool,
    pub confirm: Option<Change>,
    pub export: ExportState,
    pub error: Option<history::Failure>,
}

fn span(days: i64) -> String {
    match days {
        7 => fl!("hist-days7"),
        30 => fl!("hist-days30"),
        90 => fl!("hist-days90"),
        _ => fl!("hist-hour"),
    }
}

fn chart<'a>(theme: &cosmic::Theme, values: &[Option<f64>], max: f64) -> Element<'a, Message> {
    // Rectangular chart with gaps for missing samples. Never interpolate a
    // missing quota or connect an old window to its replacement.
    use cosmic::iced::widget::svg;
    let color: Color = theme.cosmic().accent_color().into();
    let [r, g, b, _] = color.into_rgba8();
    let mut image = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="402" height="48" viewBox="0 0 402 48" fill="#{r:02x}{g:02x}{b:02x}">"##
    );
    let step = 402. / values.len() as f64;
    for (index, value) in values.iter().enumerate() {
        let x = step * index as f64 + 1.;
        let w = step - 2.;
        if let Some(value) = value {
            let h = (value / max.max(1.) * 46.).clamp(2., 46.);
            let y = 47. - h;
            let _ = write!(
                image,
                r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="1"/>"#
            );
        } else {
            let _ = write!(
                image,
                r#"<rect x="{x}" y="45" width="{w}" height="2" opacity=".22"/>"#
            );
        }
    }
    image.push_str("</svg>");
    svg::Svg::new(svg::Handle::from_memory(image.into_bytes()))
        .width(Length::Fill)
        .height(Length::Fixed(48.))
        .into()
}

fn axis<'a>(query: Query, now: i64) -> Element<'a, Message> {
    let date_format = fl!("date-pattern");
    let label = |ts| {
        DateTime::from_timestamp(ts, 0)
            .unwrap()
            .with_timezone(&chrono::Local)
            .format(if query.days == 1 {
                "%H:%M"
            } else {
                &date_format
            })
            .to_string()
    };
    line()
        .push(legend(label(query.start(now))))
        .push(widget::space::horizontal())
        .push(legend(label((query.start(now) + now) / 2)))
        .push(widget::space::horizontal())
        .push(legend(fl!("hist-now")))
        .into()
}

impl AppModel {
    pub(super) fn history_visible(&self) -> bool {
        matches!(
            self.page,
            Page::History | Page::HistorySettings | Page::HistoryExport
        )
    }
    pub(super) fn history_task(&mut self, action: Change) -> Task<cosmic::Action<Message>> {
        if self.history.busy {
            return Task::none();
        }
        let Some(s) = self.snapshot.as_ref() else {
            return Task::none();
        };
        let visible = self.history_visible() && self.popup.is_some();
        if action != Change::Sample && !visible {
            return Task::none();
        }
        if matches!(action, Change::Clear | Change::ForgetNames)
            && (self.page != Page::HistorySettings || self.history.confirm != Some(action))
        {
            return Task::none();
        }
        if action != Change::Sample {
            self.history.confirm = None;
        }
        self.history.busy = true;
        let buffer = self.history.buffer.clone();
        let s = s.clone();
        let query = visible.then_some(self.history.query);
        let collector = self.collector.clone();
        cosmic::task::future(async move {
            let result = tokio::task::spawn_blocking(move || {
                history::run(action, query, &collector, &s, &buffer)
            })
            .await;
            Message::HistoryDone(
                result.map_err(|_| history::Failure::Other).and_then(|v| {
                    v.map(Box::new)
                        .map_err(|e| history::Failure::classify(e.as_ref()))
                }),
                visible,
            )
        })
    }

    pub(super) fn export_task(&mut self, format: Format) -> Task<cosmic::Action<Message>> {
        if self.popup.is_none()
            || self.page != Page::HistoryExport
            || matches!(self.history.export, ExportState::Writing)
        {
            return Task::none();
        }
        let Some(data) = self.history.data.as_ref().filter(|v| v.exportable()) else {
            return Task::none();
        };
        let model = data.selected_model(&self.history.model).to_owned();
        let data = data.clone();
        self.history.export = ExportState::Writing;
        cosmic::task::future(async move {
            let result =
                tokio::task::spawn_blocking(move || history::export::save(&data, &model, format))
                    .await;
            Message::ExportDone(
                result
                    .map_err(|_| history::Failure::Other)
                    .and_then(|v| v.map_err(|e| history::Failure::classify(&e))),
            )
        })
    }
    pub(super) fn history_view(&self, theme: &cosmic::Theme) -> Element<'_, Message> {
        let history = self.history_content(theme);
        if self.page != Page::History || self.rolling.is_empty() {
            return history;
        }
        let mut col = widget::Column::new()
            .spacing(10)
            .push(history)
            .push(widget::divider::horizontal::default());
        let open = self.config.is_open(Fold::Models);
        let models = summary::models_view(&self.rolling, open);
        let title = widget::text::heading(fl!("rolling-tokens"));
        col = col
            .push(if models.foldable {
                disclosure(line().push(title), open, Message::ToggleFold(Fold::Models))
            } else {
                title.into()
            })
            .push(legend(fl!("rolling-source")));
        for row in model_rows(models.shown.iter().map(|&i| &self.rolling[i])) {
            col = col.push(row);
        }
        col.into()
    }

    fn history_content(&self, theme: &cosmic::Theme) -> Element<'_, Message> {
        let state = &self.history;
        let mut col = widget::Column::new().spacing(10);
        let Some(data) = state.data.as_deref() else {
            if state.busy {
                return col.push(note(fl!("loading"))).into();
            }
            return col
                .push(widget::text::body(match state.error {
                    Some(history::Failure::Busy) => fl!("hist-locked"),
                    Some(history::Failure::Full) => fl!("hist-full"),
                    _ => fl!("hist-error"),
                }))
                .push(
                    widget::button::standard(fl!("retry"))
                        .on_press(Message::History(Change::Sample)),
                )
                .into();
        };
        if state.busy
            && (self.page == Page::HistorySettings || !data.has_data && data.prefs.since == 0)
        {
            return note(fl!("loading"));
        }
        if self.page == Page::HistoryExport {
            if !data.exportable() {
                return note(fl!("hist-empty"));
            }
            let q = data.query;
            let source = if q.local {
                fl!("hist-local")
            } else {
                summary::subscription_name(q.source).to_owned()
            };
            col = col
                .push(key_value(fl!("export-source"), source))
                .push(key_value(fl!("export-period"), span(q.days)));
            if !q.local && !data.tokens.is_empty() {
                let model = data.selected_model(&state.model);
                col = col.push(key_value(
                    fl!("export-model"),
                    if model.is_empty() {
                        fl!("hist-total")
                    } else {
                        model.to_owned()
                    },
                ));
            }
            col = col
                .push(widget::divider::horizontal::default())
                .push(legend(fl!("export-hint")));
            col = col.push(legend(if data.includes_names(&state.model) {
                fl!("export-names")
            } else {
                fl!("export-anonymous")
            }));
            let mut formats = line().spacing(14);
            for format in [Format::Csv, Format::Json] {
                let mut b = widget::button::standard(format.extension().to_uppercase());
                if !matches!(state.export, ExportState::Writing) {
                    b = b.on_press(Message::Export(format));
                }
                formats = formats.push(b);
            }
            col = col.push(formats);
            match &state.export {
                ExportState::Ready => (),
                ExportState::Writing => col = col.push(legend(fl!("export-writing"))),
                ExportState::Saved(path) => {
                    col = col.push(widget::text::heading(fl!("export-saved"))).push(
                        widget::text::body(path.display().to_string())
                            .wrapping(Wrapping::WordOrGlyph),
                    )
                }
                ExportState::Failed(e) => {
                    col = col.push(note(if *e == history::Failure::Full {
                        fl!("hist-full")
                    } else {
                        fl!("export-error")
                    }))
                }
            }
            return col.into();
        }
        let p = data.prefs;
        let enabled = p.since > 0;
        if self.page == Page::HistorySettings {
            col = col
                .push(controls::switch(
                    fl!("hist-enable"),
                    enabled,
                    Message::History(Change::Enable(!enabled)),
                ))
                .push(legend(fl!("hist-privacy")));
            if enabled {
                col = col
                    .push(controls::switch(
                        fl!("hist-models"),
                        p.detail > 0,
                        Message::History(Change::Models(p.detail == 0)),
                    ))
                    .push(legend(fl!("hist-paused-model")));
            }
            if enabled || data.has_data {
                let mut row = line().spacing(14);
                for days in [7, 30, 90] {
                    row = row.push(
                        widget::radio(widget::text::body(span(days)), days, Some(p.days), |d| {
                            Message::History(Change::Keep(d))
                        })
                        .size(16)
                        .spacing(6)
                        .width(Length::Shrink),
                    );
                }
                col = col
                    .push(widget::divider::horizontal::default())
                    .push(widget::text::heading(fl!("hist-keep")))
                    .push(row)
                    .push(legend(fl!("hist-retention")));
            }
            if data.has_data {
                col = col.push(widget::divider::horizontal::default());
                if let Some(action) = state.confirm {
                    let names = action == Change::ForgetNames;
                    col = col
                        .push(widget::text::body(if names {
                            fl!("hist-forget-warn")
                        } else {
                            fl!("hist-warn")
                        }))
                        .push(
                            line()
                                .push(
                                    widget::button::standard(fl!("hist-cancel"))
                                        .on_press(Message::HistoryConfirm(None)),
                                )
                                .push(
                                    widget::button::destructive(if names {
                                        fl!("hist-forget-ok")
                                    } else {
                                        fl!("hist-erase")
                                    })
                                    .on_press(Message::History(action)),
                                ),
                        );
                } else {
                    if data.has_names {
                        col = col.push(home::home_link(
                            fl!("hist-forget"),
                            Message::HistoryConfirm(Some(Change::ForgetNames)),
                        ));
                    }
                    col = col.push(home::home_link(
                        fl!("hist-clear"),
                        Message::HistoryConfirm(Some(Change::Clear)),
                    ));
                }
            }
            return col.into();
        }
        if !enabled && !data.has_data {
            return col
                .push(widget::text::heading(fl!("hist-intro")))
                .push(widget::text::body(fl!("hist-privacy")))
                .push(legend(fl!("hist-opt")))
                .push(
                    widget::button::suggested(fl!("hist-start"))
                        .on_press(Message::History(Change::Enable(true))),
                )
                .into();
        }
        if !enabled {
            col = col
                .push(widget::text::heading(fl!("hist-pause")))
                .push(legend(fl!("hist-paused")));
        }
        let q = if state.busy {
            state.queued.unwrap_or(state.query)
        } else {
            data.query
        };
        let mut sources = line().spacing(14);
        for id in ProviderId::ALL.map(Some).into_iter().chain([None]) {
            sources = sources.push(
                widget::radio(
                    widget::text::body(id.map_or_else(
                        || fl!("hist-local"),
                        |id| summary::subscription_name(id).to_owned(),
                    )),
                    id,
                    Some((!q.local).then_some(q.source)),
                    move |choice| {
                        Message::HistoryFilter(Query {
                            source: choice.unwrap_or(q.source),
                            local: choice.is_none(),
                            ..q
                        })
                    },
                )
                .size(16)
                .spacing(6)
                .width(Length::Shrink),
            );
        }
        let mut period = line().spacing(14);
        for days in [1, 7, 30] {
            if days <= p.days {
                period = period.push(
                    widget::radio(
                        widget::text::body(span(days)),
                        days,
                        Some(q.days),
                        move |days| Message::HistoryFilter(Query { days, ..q }),
                    )
                    .size(16)
                    .spacing(6)
                    .width(Length::Shrink),
                );
            }
        }
        col = col
            .push(sources)
            .push(period)
            .push(widget::divider::horizontal::default());
        if state.busy
            && (q.days != data.query.days
                || q.source != data.query.source
                || q.local != data.query.local)
        {
            return col.push(note(fl!("loading"))).into();
        }
        if q.local {
            let report = &data.local;
            let gib = |bytes| fl!("ollama-vram", size = fmt::gib(bytes, &decimal()));
            for (name, card) in &report.cards {
                col = col
                    .push(widget::text::heading(format!("{name} · VRAM")))
                    .push(chart(theme, &card.series, card.capacity as f64))
                    .push(axis(q, data.now))
                    .push(
                        line()
                            .push(widget::text::body(format!(
                                "{}  {}",
                                fl!("hist-mean"),
                                gib(card.mean)
                            )))
                            .push(widget::space::horizontal())
                            .push(widget::text::body(format!(
                                "{}  {}",
                                fl!("hist-peak"),
                                gib(card.peak)
                            ))),
                    );
            }
            if let Some(count) = report.loaded {
                if !report.cards.is_empty() {
                    col = col.push(widget::divider::horizontal::default());
                }
                col = col
                    .push(widget::text::heading("Ollama"))
                    .push(key_value(fl!("hist-loaded"), count.to_string()));
                for (name, &seconds) in &report.seconds {
                    let duration = if seconds < 60 {
                        format!("{seconds} s")
                    } else {
                        fmt::reset_short(seconds as i64, &fl!("unit-day"))
                    };
                    col = col.push(key_value(
                        if name.is_empty() {
                            fl!("hist-residence")
                        } else {
                            name.clone()
                        },
                        duration,
                    ));
                }
                if !report.seconds.is_empty() {
                    col = col.push(legend(fl!("hist-resident")));
                }
            }
            if let Some((name, before, after)) = &report.change {
                col = col
                    .push(widget::divider::horizontal::default())
                    .push(widget::text::heading(fl!("hist-unload")))
                    .push(key_value(
                        name.clone(),
                        format!(
                            "{} → {}  ({}{})",
                            gib(*before),
                            gib(*after),
                            if after < before {
                                "−"
                            } else if after > before {
                                "+"
                            } else {
                                ""
                            },
                            gib(after.abs_diff(*before))
                        ),
                    ))
                    .push(legend(fl!("hist-shared")));
            }
            if report.cards.is_empty() && report.loaded.is_none() && report.change.is_none() {
                col = col
                    .push(widget::text::heading(fl!("hist-empty")))
                    .push(legend(fl!("hist-wait")));
            }
            return col.into();
        }
        if data.tokens.is_empty() && data.quotas.is_empty() {
            return col
                .push(widget::text::heading(fl!("hist-empty")))
                .push(legend(fl!("hist-wait")))
                .into();
        }
        if !data.quotas.is_empty() {
            col = col.push(widget::text::heading(fl!("hist-quotas")));
        }
        let mut explain = false;
        for ((id, minutes), points) in &data.quotas {
            let Some(last) = points.last() else { continue };
            let mut name = match *minutes {
                300 => fl!("window-session"),
                10080 => fl!("window-week"),
                43200 => fl!("window-month"),
                _ => fmt::window_length(Some(*minutes), &fl!("unit-day"))
                    .unwrap_or_else(|| fl!("other-limits")),
            };
            if !id.is_empty() && id != "codex" {
                name = format!("{id} · {name}");
            }
            let bars = data.quota_bins(points);
            col = col
                .push(key_value(name, percent(last.used as f32)))
                .push(chart(theme, &bars, 100.))
                .push(axis(q, data.now));
            if data.now - last.at > 1800 || last.end > 0 && last.end <= data.now {
                col = col.push(legend(fl!("hist-old")));
            } else if last.used >= 100. {
                col = col.push(legend(fl!("hist-reached")));
            } else if enabled && matches!(*minutes, 10080 | 43200) {
                let key = (id.clone(), *minutes);
                let details = self.history.details.as_ref() == Some(&key);
                let allowance =
                    history::budget(*last, *minutes, data.now).filter(|_| last.at >= p.since);
                if details && let Some(allowance) = allowance {
                    let horizon = if last.end - data.now < history::DAY {
                        fl!("budget-reset")
                    } else {
                        fl!("budget-day")
                    };
                    let value = if allowance > 0. && allowance < 0.1 {
                        "< 0.1".to_string()
                    } else {
                        format!("{:.1}", (allowance * 10.).floor() / 10.)
                    };
                    col = col.push(key_value(
                        horizon,
                        format!("{} pts", value.replace('.', &decimal())),
                    ));
                    explain = true;
                }
                let start = points.partition_point(|pt| pt.at < p.since);
                if let Some(pace) = history::pace(&points[start..], *minutes, data.now) {
                    let risk = match pace.risk {
                        Risk::Low => fl!("hist-low"),
                        Risk::High => fl!("hist-high"),
                        Risk::Uncertain => fl!("hist-variable"),
                        Risk::Unknown => fl!("hist-unknown"),
                    };
                    col = col.push(key_value(fl!("hist-risk"), risk));
                    if let Some((low, high)) = pace.hours {
                        col = col.push(key_value(fl!("hist-estimate"), format!("{low}–{high} h")));
                    }
                    if details && let Some(rate) = pace.points_hour {
                        col = col.push(key_value(
                            fl!("recent-rate"),
                            format!("{rate:.1} pts/h").replace('.', &decimal()),
                        ));
                    }
                    if details {
                        col = col.push(key_value(
                            fl!("hist-diff"),
                            format!("{:+.0} pts", pace.difference),
                        ));
                        explain = true;
                    }
                } else {
                    col = col.push(legend(fl!("hist-unknown")));
                }
                if details && allowance.is_some() {
                    let comparison = data
                        .previous
                        .get(&(id.clone(), *minutes))
                        .map(|previous| {
                            let diff = last.used - previous;
                            format!("{diff:+.1} pts").replace('.', &decimal())
                        })
                        .unwrap_or_else(|| fl!("comparison-missing"));
                    col = col.push(key_value(
                        if *minutes == 10080 {
                            fl!("previous-week")
                        } else {
                            fl!("previous-month")
                        },
                        comparison,
                    ));
                }
                col = col.push(disclosure(
                    line().push(widget::text::body(fl!("history-more"))),
                    details,
                    Message::HistoryDetails(key),
                ));
            }
        }
        if explain {
            col = col.push(legend(fl!("hist-explain")));
        }
        let selected = data.selected_model(&state.model);
        if let Some(series) = data.tokens.get(selected) {
            let mut total = collector::TokenCounts::default();
            let bars: Vec<_> = series
                .iter()
                .map(|t| {
                    total += *t;
                    (t.total() > 0).then_some(t.input_output() as f64)
                })
                .collect();
            let max = bars.iter().flatten().copied().fold(0., f64::max);
            let tokens = |n| fmt::tokens(n, &decimal());
            col = col.push(widget::divider::horizontal::default()).push(
                line()
                    .push(widget::text::heading(fl!("hist-token")))
                    .push(widget::space::horizontal())
                    .push(widget::text::heading(tokens(total.input_output()))),
            );
            if !selected.is_empty() {
                col = col.push(legend(selected.to_owned()));
            }
            col = col.push(chart(theme, &bars, max)).push(axis(q, data.now));
            for (name, value) in [
                (fl!("hist-input"), total.input),
                (fl!("hist-output"), total.output),
                (fl!("hist-cache"), total.cache()),
            ] {
                col = col.push(key_value(name, tokens(value)));
            }
            if data.tokens.len() > 1 {
                col = col
                    .push(widget::divider::horizontal::default())
                    .push(widget::text::heading(fl!("hist-by-model")));
                for (id, values) in &data.tokens {
                    let amount = values.iter().map(|t| t.input_output()).sum();
                    let name = if id.is_empty() {
                        fl!("hist-total")
                    } else {
                        id.clone()
                    };
                    col = col.push(
                        line()
                            .push(
                                widget::radio(
                                    widget::text::body(name),
                                    id.as_str(),
                                    Some(selected),
                                    |v| Message::HistoryModel(v.to_owned()),
                                )
                                .size(16)
                                .spacing(6)
                                .width(Length::Fill),
                            )
                            .push(legend(tokens(amount))),
                    );
                }
            }
        }
        col.into()
    }
}
