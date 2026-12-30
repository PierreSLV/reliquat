// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use collector::{
    OllamaModel,
    config::RemoteOllama,
    ollama::{RemoteError, remote_models, remote_origin},
};

pub type Reading = Result<Vec<OllamaModel>, RemoteError>;

#[derive(Default)]
pub(super) struct State {
    pub epoch: u64,
    pub draft: RemoteOllama,
    pub pending: bool,
    pub started: Option<Instant>,
    pub reading: Option<(DateTime<Utc>, Reading)>,
}

pub(super) fn valid_unchanged_server(saved: &RemoteOllama, draft: &RemoteOllama) -> bool {
    saved.url == draft.url && saved.name == draft.name && remote_origin(&saved.url).is_some()
}

impl AppModel {
    pub(super) fn remote_task(&mut self, force: bool) -> Task<cosmic::Action<Message>> {
        let config = &self.sources.ollama_remote;
        if !config.enabled
            || self.remote.pending
            || !force
                && self
                    .remote
                    .started
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(30))
        {
            return Task::none();
        }
        let url = config.url.clone();
        let epoch = self.remote.epoch;
        self.remote.pending = true;
        self.remote.started = Some(Instant::now());
        cosmic::task::future(async move {
            let reading = tokio::task::spawn_blocking(move || remote_models(&url))
                .await
                .unwrap_or(Err(RemoteError::Connection));
            Message::RemoteRead(epoch, reading)
        })
    }

    pub(super) fn remote_status(&self) -> String {
        match self.remote.reading.as_ref().map(|(_, reading)| reading) {
            None => fl!("loading"),
            Some(Ok(models)) => fl!("remote-model-count", count = models.len().to_string()),
            Some(Err(RemoteError::Address)) => fl!("remote-bad-url"),
            Some(Err(RemoteError::Connection)) => fl!("remote-unreachable"),
            Some(Err(RemoteError::Http(code))) => format!("HTTP {code}"),
            Some(Err(RemoteError::Response)) => fl!("remote-bad-response"),
        }
    }

    pub(super) fn remote_name(&self) -> String {
        let name = self.sources.ollama_remote.name.trim();
        if name.is_empty() {
            fl!("remote-ollama")
        } else {
            name.to_owned()
        }
    }

    pub(super) fn remote_link(&self) -> Element<'_, Message> {
        use cosmic::iced::core::text::Wrapping;
        header_button(
            line()
                .push(
                    widget::text::heading(self.remote_name())
                        .width(Length::Fill)
                        .wrapping(Wrapping::WordOrGlyph),
                )
                .push(legend(self.remote_status()))
                .push(widget::icon::from_name("go-next-symbolic").size(CHEVRON_SIZE)),
            Message::Show(Page::Remote),
        )
    }

    pub(super) fn remote_view(&self) -> Element<'_, Message> {
        let mut col = widget::Column::new().spacing(10);
        if !self.sources.ollama_remote.enabled {
            return col.push(note(fl!("remote-disabled"))).into();
        }
        col = col
            .push(widget::text::heading(self.remote_name()).wrapping(Wrapping::WordOrGlyph))
            .push(legend(fl!("remote-read-only")))
            .push(note(self.remote_status()));
        if let Some((at, reading)) = &self.remote.reading {
            let at = at
                .with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string();
            col = col.push(key_value(fl!("attempt"), at));
            if let Ok(models) = reading {
                let now = Utc::now();
                for model in models {
                    col = col.push(widget::divider::horizontal::default()).push(
                        widget::text::heading(model.name.clone()).wrapping(Wrapping::WordOrGlyph),
                    );
                    if model.gpu_fraction().is_some() {
                        let size = fmt::gib(model.size_vram_bytes, &decimal());
                        col = col.push(key_value("VRAM".into(), fl!("ollama-vram", size = size)));
                    }
                    if let Some(n) = model.context_length {
                        col = col.push(key_value(fl!("model-context"), n.to_string()));
                    }
                    if let Some(at) = model.expires_at {
                        col = col.push(key_value(fl!("model-expiry"), model_ui::expiry(at, now)));
                    }
                }
            }
        }
        col.into()
    }

    pub(super) fn remote_settings(&self) -> Element<'_, Message> {
        let draft = &self.remote.draft;
        let valid = !draft.enabled || remote_origin(&draft.url).is_some();
        widget::Column::new()
            .spacing(10)
            .push(controls::switch(
                fl!("remote-enable"),
                draft.enabled,
                Message::RemoteEnabled,
            ))
            .push(widget::text::body(fl!("remote-name")))
            .push(
                widget::text_input::text_input(fl!("remote-ollama"), &draft.name)
                    .on_input(Message::RemoteName),
            )
            .push(widget::text::body(fl!("remote-url")))
            .push(
                widget::text_input::text_input("http://ollama.lan:11434", &draft.url)
                    .on_input(Message::RemoteUrl),
            )
            .push(legend(fl!("remote-read-only")))
            .push_maybe((!valid).then(|| note(fl!("remote-bad-url"))))
            .push_maybe((draft != &self.sources.ollama_remote).then(|| {
                widget::button::suggested(fl!("remote-save"))
                    .on_press_maybe(valid.then_some(Message::RemoteSave))
            }))
            .into()
    }
}
