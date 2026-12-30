// SPDX-License-Identifier: GPL-3.0-or-later

//! Diagnostic page: one foldable line per source, in the order and with the
//! logos of the home page.
use super::controls::{Freshness, StatusItem, group, health, quota_name, time};
use super::*;
use cosmic::iced::core::text::{Ellipsize, EllipsizeHeightLimit};

const STATUS_WIDTH: f32 = 190.;

impl AppModel {
    /// Same line as a folded source of the home page. `ok` is false when the
    /// source needs attention.
    fn status_line<'a>(
        &self,
        item: StatusItem,
        icon: Option<widget::icon::Handle>,
        name: String,
        (status, ok): (String, bool),
    ) -> Element<'a, Message> {
        let chevron = if self.expanded_status == Some(item) {
            "go-up-symbolic"
        } else {
            "go-down-symbolic"
        };
        header_button(
            line()
                .push_maybe(icon.map(|icon| widget::icon(icon).size(PROVIDER_ICON_SIZE)))
                .push(widget::text::heading(name).width(Length::Fill))
                .push_maybe((!ok).then(|| quota_level_icon(Level::Warning)).flatten())
                .push(
                    widget::container(
                        legend(status)
                            .wrapping(Wrapping::None)
                            .ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1))),
                    )
                    .max_width(STATUS_WIDTH),
                )
                .push(widget::icon::from_name(chevron).size(CHEVRON_SIZE)),
            Message::Status(item),
        )
    }

    /// The line, then its details when it is open, set back under the name.
    fn status_entry<'a>(
        &self,
        item: StatusItem,
        icon: Option<widget::icon::Handle>,
        name: String,
        status: (String, bool),
        details: impl FnOnce() -> Rows<'a>,
    ) -> Element<'a, Message> {
        let line = self.status_line(item, icon, name, status);
        if self.expanded_status != Some(item) {
            return line;
        }
        let mut list = widget::Column::new().spacing(6);
        for row in details() {
            list = list.push(row);
        }
        widget::Column::new()
            .spacing(6)
            .push(line)
            .push(widget::container(list).padding(cosmic::iced::Padding {
                left: 24.,
                bottom: 8.,
                ..Default::default()
            }))
            .into()
    }

    fn provider_health(&self, id: ProviderId, report: Option<&ProviderStatus>) -> (String, bool) {
        let check = &self.codex_check;
        if self.sources.online(id) {
            if check.pending {
                return (fl!("loading"), true);
            }
            if check.last != check.success && !check.result.is_empty() {
                return (check.result.clone(), false);
            }
        }
        match report {
            Some(ProviderStatus::Available(u)) => match health(&u.windows, self.view_now()) {
                Freshness::Fresh => (fl!("up-to-date"), true),
                Freshness::Partial => (fl!("partial"), false),
                Freshness::Waiting => (fl!("home-update"), false),
            },
            Some(ProviderStatus::NoQuota { .. }) => (fl!("extra-no-quota"), true),
            _ => (fl!("quotas-unavailable"), false),
        }
    }

    fn provider_diagnostic<'a>(&self, id: ProviderId, report: Option<&ProviderStatus>) -> Rows<'a> {
        let now = self.view_now();
        let check = &self.codex_check;
        let mut rows: Rows<'a> = vec![];
        if let Some(ProviderStatus::Available(usage)) = report {
            // Each stale window already has its own timestamp below.
            if summary::stale_age_secs(usage, now).is_none()
                && let Some(age) = summary::quota_age_secs(usage, now)
            {
                let value = if summary::quota_age_is_just_now(age) {
                    fl!("details-age-now")
                } else {
                    fl!(
                        "details-age-value",
                        duration = fmt::reset_short(age, &fl!("unit-day"))
                    )
                };
                rows.push(key_value(fl!("details-age"), value));
            }
            if let Some(plan) = usage.plan.as_deref().filter(|v| !v.trim().is_empty()) {
                let label = match plan {
                    "plus" => "Plus",
                    "pro" => "Pro",
                    "free" => "Free",
                    _ => plan,
                };
                rows.push(key_value(fl!("details-plan"), label.to_owned()));
            }
        }
        if id == ProviderId::Claude {
            for (label, modified) in [fl!("statusline"), fl!("external-cache")]
                .into_iter()
                .zip(self.cache_times)
            {
                rows.push(key_value(label, time(modified)));
            }
            let fresh = matches!(
                report,
                Some(ProviderStatus::Available(u)) if health(&u.windows, now) == Freshness::Fresh
            );
            if !fresh {
                if self.cache_times[0].is_some() {
                    rows.push(note(fl!("claude-statusline-refresh")));
                } else {
                    rows.push(note(fl!(
                        "claude-setup-help",
                        command = collector::host::statusline_command()
                    )));
                    rows.push(
                        widget::button::standard(fl!("copy-command"))
                            .on_press(Message::CopyClaudeSetup)
                            .into(),
                    );
                }
            }
        }
        if self.sources.online(id) {
            rows.push(note(fl!("remote-check")));
            if check.last.is_some() {
                rows.push(key_value(fl!("attempt"), time(check.last)));
            }
            if check.success.is_some() && check.success != check.last {
                rows.push(key_value(fl!("success"), time(check.success)));
            }
            rows.push(key_value(fl!("next"), time(check.next)));
        }
        match report {
            Some(ProviderStatus::Available(u)) => {
                for q in &u.windows {
                    let source = match q.origin {
                        "app-server" => fl!("origin-server"),
                        "statusline" => fl!("statusline"),
                        "external" => fl!("external-cache"),
                        _ => fl!("origin-log"),
                    };
                    rows.push(key_value(quota_name(q), time(Some(q.captured_at))));
                    rows.push(note(if q.expired {
                        format!("{source} · {}", fl!("waiting"))
                    } else if !summary::fresh(q, now) {
                        format!("{source} · {}", fl!("stale-window"))
                    } else {
                        source
                    }));
                }
            }
            Some(ProviderStatus::NoQuota { .. }) => rows.push(note(fl!("no-quota-unknown"))),
            _ => rows.push(note(fl!("quotas-unavailable"))),
        }
        rows
    }

    /// State of the Ollama server on this computer, shared with the home page.
    pub(super) fn ollama_health(&self, s: &Snapshot) -> (String, bool) {
        match (&s.ollama, &self.ollama_failure) {
            (OllamaStatus::Unreachable, _) | (_, Some((_, Failure::Unreachable, _))) => {
                (fl!("remote-unreachable"), false)
            }
            (_, Some(_)) => (fl!("local-action-failed"), false),
            (OllamaStatus::Running { models, .. }, _) => (loaded_status(models.len()), true),
            _ => (fl!("loading"), true),
        }
    }

    pub(super) fn remote_health(&self) -> (String, bool) {
        let ok = !matches!(&self.remote.reading, Some((_, Err(_))));
        (self.remote_status(), ok)
    }

    pub(super) fn lm_studio_health(&self) -> (String, bool) {
        match self.lm_studio() {
            Some(models) => (
                loaded_status(models.iter().map(|m| m.contexts.len()).sum()),
                true,
            ),
            None => self.extra_health(ExtraSource::LmStudio),
        }
    }

    pub(super) fn diagnostic_view<'a>(&'a self, s: &'a Snapshot) -> Element<'a, Message> {
        let src = &self.sources;
        let mut col = widget::Column::new().spacing(6);
        if let Some(state) = self.manual_refresh {
            col = col.push(note(match state {
                RefreshState::Pending => fl!("refresh-start"),
                RefreshState::Done(true) => fl!("refresh-done"),
                RefreshState::Done(false) => fl!("refresh-fail"),
            }));
            let next = self.codex_check.next;
            if src.online(ProviderId::Codex) && next.is_some_and(|t| t > self.view_now()) {
                col = col.push(key_value(
                    format!(
                        "{} · {}",
                        summary::subscription_name(ProviderId::Codex),
                        fl!("next")
                    ),
                    time(next),
                ));
            }
        }
        for item in self.arranged_items() {
            if let Some(id) = item.provider() {
                let report = s.providers.iter().find(|r| r.id == id).map(|p| &p.status);
                col = col.push(self.status_entry(
                    StatusItem::Provider(id),
                    self.section_icon(id.into()),
                    summary::subscription_name(id).to_owned(),
                    self.provider_health(id, report),
                    || self.provider_diagnostic(id, report),
                ));
            } else if let Some(id) = item.extra() {
                col = col.push(self.status_entry(
                    StatusItem::Extra(id),
                    self.section_icon(id.into()),
                    id.name().to_owned(),
                    self.extra_health(id),
                    || self.extra_diagnostic(id),
                ));
            }
        }
        if src.local.gpu || src.local.ollama || src.ollama_remote.enabled || src.extra.lm_studio {
            col = col.push(group(fl!("local-title")));
        }
        if src.local.gpu {
            let card = selected_gpu(s, src);
            col = col.push(self.status_entry(
                StatusItem::Gpu,
                Some(gpu_icon()),
                "GPU".to_owned(),
                card.map_or_else(
                    || (fl!("gpu-missing"), false),
                    |g| (short_gpu_name(g).to_owned(), true),
                ),
                || {
                    let mut rows = vec![key_value(fl!("card-count"), s.gpus.len().to_string())];
                    if let Some(g) = selected_gpu(s, src) {
                        rows.push(key_value(fl!("selected-card"), g.card.clone()));
                    }
                    for g in &s.gpus {
                        rows.push(key_value(
                            if g.display_name.is_some() {
                                format!("{} · {}", short_gpu_name(g), g.card)
                            } else {
                                g.card.clone()
                            },
                            fl!(
                                "ollama-vram",
                                size = fmt::gib(g.vram_total_bytes, &decimal())
                            ),
                        ));
                    }
                    rows
                },
            ));
        }
        if src.local.ollama {
            col = col.push(self.status_entry(
                StatusItem::Ollama,
                self.section_icon(IconId::Ollama),
                fl!("ollama"),
                self.ollama_health(s),
                || {
                    let mut rows = vec![key_value(
                        fl!("attempt"),
                        time(self.last_ollama.as_ref().map(|(_, t)| *t)),
                    )];
                    if !matches!(s.ollama, OllamaStatus::Running { .. }) {
                        rows.push(note(fl!("ollama-stopped")));
                        rows.push(key_value(fl!("success"), time(self.last_ok)));
                    }
                    rows
                },
            ));
        }
        if src.ollama_remote.enabled {
            col = col.push(self.status_entry(
                StatusItem::Remote,
                self.section_icon(IconId::Ollama),
                self.remote_name(),
                self.remote_health(),
                || {
                    vec![
                        key_value(
                            fl!("attempt"),
                            time(self.remote.reading.as_ref().map(|(at, _)| *at)),
                        ),
                        home::home_link(fl!("extra-open"), Message::Show(Page::Remote)),
                    ]
                },
            ));
        }
        if src.extra.lm_studio {
            col = col.push(self.status_entry(
                StatusItem::Extra(ExtraSource::LmStudio),
                self.section_icon(IconId::LmStudio),
                ExtraSource::LmStudio.name().to_owned(),
                self.lm_studio_health(),
                || self.extra_diagnostic(ExtraSource::LmStudio),
            ));
        }
        if self.arranged_items().is_empty() {
            col = col.push(note(fl!("paused")));
        }
        col.push(widget::divider::horizontal::default())
            .push(self.advanced_discovery())
            .into()
    }
}

fn loaded_status(count: usize) -> String {
    if count == 0 {
        fl!("no-loaded")
    } else {
        fl!("loaded-count", count = count.to_string())
    }
}
