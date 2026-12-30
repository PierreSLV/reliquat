// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use collector::{
    discovery::Tool,
    extra::{Data, Source},
};

/// Where the program was found does not matter to the user: the readings use
/// the same search as this scan.
fn installation(tool: Tool, needs_cli: bool, data: bool) -> String {
    let app = tool.launcher || tool.appimage;
    if tool.binary.is_some() || (app && !needs_cli) {
        fl!("detect-found")
    } else if app {
        fl!("detect-app-only")
    } else if data {
        fl!("detect-data-only")
    } else {
        fl!("detect-none")
    }
}

impl AppModel {
    pub(super) fn discovery_task(&mut self) -> Task<cosmic::Action<Message>> {
        if self.discovery_pending {
            return Task::none();
        }
        self.discovery_pending = true;
        cosmic::task::future(async {
            let report = tokio::task::spawn_blocking(collector::discovery::scan)
                .await
                .ok();
            Message::Discovered(report.map(Box::new))
        })
    }

    pub(super) fn discovery_view(&self) -> Element<'_, Message> {
        let mut col = widget::Column::new().spacing(6);
        let Some(report) = &self.discovery else {
            return col
                .push(note(if self.discovery_pending {
                    fl!("loading")
                } else {
                    fl!("detect-unavailable")
                }))
                .into();
        };
        let row = |name: &str, status: String| {
            line()
                .push(widget::text::body(name.to_owned()).width(Length::Fill))
                .push(
                    widget::text::body(status)
                        .width(Length::Fixed(162.))
                        .wrapping(Wrapping::WordOrGlyph)
                        .align_x(Horizontal::Right),
                )
        };
        let copilot =
            if report.copilot_editor && report.copilot.binary.is_none() && !report.copilot.launcher
            {
                fl!("detect-extension-only")
            } else {
                installation(report.copilot, true, false)
            };
        col = col
            .push(row(
                "Claude Code",
                installation(
                    report.claude,
                    true,
                    report.claude_projects || report.claude_cache,
                ),
            ))
            .push(row(
                "Codex",
                installation(report.codex, true, report.codex_sessions),
            ))
            .push(row("GitHub Copilot", copilot))
            .push(row(
                "Antigravity",
                installation(report.antigravity, true, false),
            ))
            .push(widget::divider::horizontal::default());
        let responds = |at: DateTime<Utc>| (0..=60).contains(&(Utc::now() - at).num_seconds());
        let ollama_server = self.sources.local.ollama
            && self.last_ollama.as_ref().is_some_and(|(status, at)| {
                matches!(status, OllamaStatus::Running { .. }) && responds(*at)
            });
        let lm_server = self.sources.extra.lm_studio
            && self.extra_sources[Source::LmStudio.index()]
                .reading
                .as_ref()
                .is_some_and(|r| matches!(&r.result, Ok(Data::Models(_))) && responds(r.at));
        col = col
            .push(row(
                "Ollama",
                if ollama_server {
                    fl!("detect-responds")
                } else if report.ollama_unit {
                    fl!("detect-found")
                } else {
                    installation(report.ollama, false, false)
                },
            ))
            .push(row(
                "LM Studio",
                if lm_server {
                    fl!("detect-responds")
                } else {
                    installation(report.lm_studio, false, false)
                },
            ))
            .push(row(
                "OpenRouter",
                if report.openrouter_key {
                    fl!("detect-key-found")
                } else {
                    fl!("extra-missing-key")
                },
            ))
            .push(legend(fl!("detect-note")));
        col.into()
    }
}
