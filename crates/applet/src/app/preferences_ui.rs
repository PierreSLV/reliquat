// SPDX-License-Identifier: GPL-3.0-or-later

//! Preferences page: sources first, then display, rare options folded.
use super::controls::{group, switch};
use super::*;

/// A sub-option starts under the name of its source.
const SUB_INDENT: f32 = 24.;

impl AppModel {
    /// One line per source: logo, name and switch. The name opens the
    /// details of a source that is turned on.
    pub(super) fn source_switch<'a>(
        &self,
        icon: Option<widget::icon::Handle>,
        name: String,
        enabled: bool,
        details: Option<Message>,
        toggle: Message,
    ) -> Element<'a, Message> {
        let title = line()
            .push_maybe(icon.map(|icon| widget::icon(icon).size(PROVIDER_ICON_SIZE)))
            .push(widget::text::body(name));
        let title: Element<'a, Message> = match details.filter(|_| enabled) {
            Some(details) => widget::container(header_button(
                title.push(widget::icon::from_name("go-next-symbolic").size(12)),
                details,
            ))
            .padding(cosmic::iced::Padding {
                right: CLICKABLE_ROW_INSET,
                ..Default::default()
            })
            .width(Length::Fill)
            .into(),
            None => title.width(Length::Fill).into(),
        };
        line()
            .push(title)
            .push(widget::toggler(enabled).on_toggle(move |_| toggle.clone()))
            .into()
    }

    fn extra_source_switch<'a>(&self, id: ExtraSource) -> Element<'a, Message> {
        let mut next = self.sources.clone();
        let enabled = id.enabled(&next.extra);
        id.set_enabled(&mut next.extra, !enabled);
        self.source_switch(
            self.section_icon(id.into()),
            id.name().to_owned(),
            enabled,
            Some(Message::Show(Page::ExtraDetail(id))),
            Message::Sources(next),
        )
    }

    /// A name and its choices on one line.
    fn panel_choice<'a, V: Copy + Eq + 'static>(
        name: String,
        selected: V,
        choices: [(String, V); 3],
        change: impl Fn(V) -> Settings + Copy + 'static,
    ) -> Element<'a, Message> {
        let mut row = line()
            .spacing(12)
            .push(widget::text::body(name).width(Length::Fill));
        for (title, value) in choices {
            row = row.push(
                widget::radio(
                    widget::text::body(title),
                    value,
                    Some(selected),
                    move |value| Message::Preferences(change(value)),
                )
                .size(16)
                .spacing(6)
                .width(Length::Shrink),
            );
        }
        row.into()
    }

    fn panel_quota_choice<'a>(&self) -> Element<'a, Message> {
        let pref = self.preferences;
        Self::panel_choice(
            fl!("panel-name"),
            pref.panel_quotas,
            [
                (fl!("panel-show-session"), PanelQuotas::Session),
                (fl!("panel-show-week"), PanelQuotas::Week),
                (fl!("panel-show-both"), PanelQuotas::Both),
            ],
            move |panel_quotas| Settings {
                panel_quotas,
                ..pref
            },
        )
    }

    /// Everything, no text, or the gauges alone.
    fn panel_content_choice<'a>(&self) -> Element<'a, Message> {
        let pref = self.preferences;
        Self::panel_choice(
            fl!("panel-content"),
            (pref.compact, pref.compact && pref.bare),
            [
                (fl!("panel-content-all"), (false, false)),
                (fl!("panel-content-logo"), (true, false)),
                (fl!("panel-content-bars"), (true, true)),
            ],
            move |(compact, bare)| Settings {
                compact,
                bare,
                ..pref
            },
        )
    }

    pub(super) fn preferences_view<'a>(&'a self, s: &'a Snapshot) -> Element<'a, Message> {
        let src = &self.sources;
        let pref = self.preferences;
        let with = |change: fn(&mut collector::Config)| {
            let mut next = src.clone();
            change(&mut next);
            Message::Sources(next)
        };
        let local = src.local.gpu || src.local.ollama;
        let any = !self.arranged_items().is_empty();

        let mut col = widget::Column::new()
            .spacing(4)
            .push(widget::text::heading(fl!("sources")));
        if !any {
            col = col.push(legend(fl!("paused")));
        }
        for item in pref.order.iter() {
            if let Some(id) = item.provider() {
                col = col.push(self.source_switch(
                    self.section_icon(id.into()),
                    summary::subscription_name(id).to_owned(),
                    src.providers.is_enabled(id),
                    Some(Message::Show(Page::ProviderDetail(id))),
                    match id {
                        ProviderId::Claude => with(|c| c.providers.claude = !c.providers.claude),
                        ProviderId::Codex => with(|c| c.providers.codex = !c.providers.codex),
                    },
                ));
                if id == ProviderId::Codex && src.providers.codex {
                    let live = src.codex.app_server_usage;
                    let toggle = with(|c| c.codex.app_server_usage = !c.codex.app_server_usage);
                    let mut sub = widget::Column::new().spacing(4).push(switch(
                        fl!("codex-cli-toggle"),
                        live,
                        toggle,
                    ));
                    if !live {
                        sub = sub.push(note(fl!("quota-source-help")));
                    }
                    col = col.push(widget::container(sub).padding(cosmic::iced::Padding {
                        left: SUB_INDENT,
                        ..Default::default()
                    }));
                }
            } else if let Some(id) = item.extra() {
                col = col.push(self.extra_source_switch(id));
            }
        }

        col = col
            .push(group(fl!("local-title")))
            .push(self.source_switch(
                Some(gpu_icon()),
                fl!("gpu-title"),
                src.local.gpu,
                None,
                with(|c| c.local.gpu = !c.local.gpu),
            ))
            .push(self.source_switch(
                self.section_icon(IconId::Ollama),
                fl!("ollama"),
                src.local.ollama,
                None,
                with(|c| c.local.ollama = !c.local.ollama),
            ))
            .push(self.extra_source_switch(ExtraSource::LmStudio));

        if any {
            col = col
                .push(group(fl!("display")))
                .push(header_button(
                    line()
                        .push(widget::text::body(fl!("arrange-link")).width(Length::Fill))
                        .push(widget::icon::from_name("go-next-symbolic").size(CHEVRON_SIZE)),
                    Message::Show(Page::Arrange),
                ))
                .push_maybe(
                    (src.providers.claude || src.providers.codex || src.extra.antigravity)
                        .then(|| self.panel_quota_choice()),
                )
                .push(self.panel_content_choice())
                .push(switch(
                    fl!("remaining"),
                    pref.remaining,
                    Message::Preferences(Settings {
                        remaining: !pref.remaining,
                        ..pref
                    }),
                ))
                .push(switch(
                    fl!("clock"),
                    pref.clock,
                    Message::Preferences(Settings {
                        clock: !pref.clock,
                        ..pref
                    }),
                ));
        }

        let gpu_missing = src.local.gpu
            && !src.local.card.is_empty()
            && !s.gpus.iter().any(|gpu| gpu.card == src.local.card);
        let remote_failed =
            src.ollama_remote.enabled && matches!(&self.remote.reading, Some((_, Err(_))));
        col = col
            .push(widget::divider::horizontal::default())
            .push(self.advanced(SettingsFold::Preferences, gpu_missing || remote_failed));
        if self.settings_fold != Some(SettingsFold::Preferences) {
            return col.into();
        }

        if any && self.core.applet.is_horizontal() {
            let active = self.active_pin();
            if (src.providers.claude || src.providers.codex)
                && local
                && !pref.compact
                && !active.local()
                && active != Pin::OpenRouter
            {
                col = col.push(switch(
                    fl!("combined"),
                    pref.combined,
                    Message::Preferences(Settings {
                        combined: !pref.combined,
                        ..pref
                    }),
                ));
                if pref.combined
                    && let Some((value, _, _)) = self.local_label(s)
                {
                    col = col.push(legend(self.combined_example(s, active, value)));
                }
            }
        }
        if src.local.ollama {
            col = col.push(switch(
                fl!("read-only"),
                src.local.read_only,
                with(|c| c.local.read_only = !c.local.read_only),
            ));
        }
        if src.local.gpu {
            let mut cards = vec![""];
            cards.extend(s.gpus.iter().map(|g| g.card.as_str()));
            let selected = cards.iter().position(|v| *v == src.local.card);
            col = col
                .push(group(fl!("selected-card")))
                .push(legend(fl!("gpu-role")));
            if selected.is_none() {
                col = col.push(legend(fl!("gpu-missing")));
            }
            for i in 0..cards.len() {
                let name = if i == 0 {
                    fl!("automatic")
                } else {
                    s.gpus[i - 1].label().to_owned()
                };
                col = col.push(
                    widget::radio(widget::text::body(name), i, selected, |idx| {
                        let mut next = src.clone();
                        next.local.card = cards[idx].into();
                        Message::Sources(next)
                    })
                    .size(16)
                    .spacing(6)
                    .width(Length::Fill),
                );
            }
            col = col.push(switch(
                fl!("all-gpu"),
                src.local.all_gpus,
                with(|c| c.local.all_gpus = !c.local.all_gpus),
            ));
        }
        col = col.push(group(fl!("remote-ollama")));
        if remote_failed {
            col = col.push(note(self.remote_status()));
        }
        col.push(self.remote_settings()).into()
    }
}
