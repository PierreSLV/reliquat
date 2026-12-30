// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use cosmic::Application;

#[derive(Default)]
pub(super) struct State {
    pub name: String,
    pub waiting: bool,
    pub meta: Option<Architecture>,
    pub context: Option<u32>,
    pub keep: Retention,
    pub applied: bool,
}

pub(super) fn expiry(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    match (at - now).num_seconds() {
        n if n <= 0 => fl!("reset-none"),
        n if n < 60 => format!("{n} s"),
        n => fmt::reset_short(n, &fl!("unit-day")),
    }
}

fn placement(m: &collector::OllamaModel) -> String {
    match m.gpu_fraction() {
        None => fl!("reset-none"),
        Some(_) if m.size_vram_bytes == m.size_bytes => fl!("model-full"),
        Some(_) if m.size_vram_bytes == 0 => fl!("model-no-vram"),
        Some(f) => format!(
            "GPU {} · RAM {}",
            percent((f * 100.).round().clamp(1., 99.)),
            percent(100. - (f * 100.).round().clamp(1., 99.))
        ),
    }
}

// The quantized file already includes the packed weights. Approximate
// runtime overhead and one full FP16 KV cache, without parallel slots.
fn estimate(bytes: u64, meta: Architecture, ctx: Option<u32>) -> Option<u64> {
    if bytes == 0 {
        return None;
    }
    if let (Some(kv), Some(tokens)) = (meta.kv_bytes, ctx) {
        bytes
            .checked_add(bytes / 8)?
            .checked_add(kv.checked_mul(u64::from(tokens))?)
    } else {
        Some(ollama_control::estimated_vram(bytes))
    }
}

impl AppModel {
    pub(super) fn inspect_model(&mut self, name: String) -> Task<cosmic::Action<Message>> {
        if !self.sources.local.ollama || self.popup.is_none() {
            return Task::none();
        }
        self.model = State {
            name: name.clone(),
            waiting: true,
            ..Default::default()
        };
        let epoch = self.local_generation;
        let nav = self.update(Message::Show(Page::Model));
        Task::batch([
            nav,
            cosmic::task::future(async move {
                let model = name.clone();
                let data = tokio::task::spawn_blocking(move || {
                    collector::ollama::architecture(collector::ollama::DEFAULT_BASE_URL, &model)
                })
                .await
                .ok()
                .and_then(Result::ok);
                Message::Metadata(epoch, name, data)
            }),
        ])
    }
    pub(super) fn apply_model(&mut self, expected_loaded: bool) -> Task<cosmic::Action<Message>> {
        let name = self.model.name.clone();
        let Some(s) = self.snapshot.as_ref() else {
            return Task::none();
        };
        let OllamaStatus::Running { models, .. } = &s.ollama else {
            return Task::none();
        };
        let current = models.iter().find(|m| m.name == name);
        if self.popup.is_none()
            || self.page != Page::Model
            || !self.sources.control()
            || self.model.meta.is_none_or(|m| m.remote)
            || current.is_some() != expected_loaded
            || current.is_none() && !self.installed.iter().flatten().any(|m| m.name == name)
            || current.is_some() && self.model.keep == Retention::Server
        {
            return Task::none();
        }
        if let Some(m) = current {
            self.model.context = m.context_length;
        }
        self.model.applied = false;
        self.ollama_action(name, Action::Load)
    }
    pub(super) fn model_view(&self, s: &Snapshot) -> Element<'_, Message> {
        let mut col = widget::Column::new().spacing(10);
        let state = &self.model;
        let name = &state.name;
        col = col
            .push(widget::text::heading(name.clone()).wrapping(Wrapping::WordOrGlyph))
            .push_maybe(state.applied.then(|| note(fl!("model-applied"))));
        if self
            .ollama_failure
            .as_ref()
            .is_some_and(|(target, _, _)| target == name)
        {
            col = col.push(self.ollama_error(name, &cosmic::theme::active()));
        }
        let OllamaStatus::Running { models, .. } = &s.ollama else {
            return col.push(note(fl!("ollama-stopped"))).into();
        };
        let active = models.iter().find(|m| &m.name == name);
        let disk = self.installed.iter().flatten().find(|m| &m.name == name);
        if active.is_none() && disk.is_none() {
            return col.push(note(fl!("model-gone"))).into();
        }
        let params = active
            .and_then(|m| m.parameter_size.as_deref())
            .or_else(|| disk.and_then(|m| m.parameter_size.as_deref()));
        let quant = active
            .and_then(|m| m.quantization.as_deref())
            .or_else(|| disk.and_then(|m| m.quantization.as_deref()));
        let mut tags: Vec<_> = [params, quant]
            .into_iter()
            .flatten()
            .map(str::to_owned)
            .collect();
        if state.meta.is_some_and(|m| m.embedding_only) {
            tags.push(fl!("model-embedding"));
        }
        if !tags.is_empty() {
            col = col.push(note(tags.join(" · ")));
        }
        let gib = |n| fl!("ollama-vram", size = fmt::gib(n, &decimal()));
        if state.meta.is_some_and(|m| m.remote) {
            return col.push(note(fl!("model-remote"))).into();
        }
        if let Some(m) = active {
            col = col.push(key_value(fl!("model-placement"), placement(m)));
            if m.size_vram_bytes > 0 && m.gpu_fraction().is_some() {
                col = col
                    .push(key_value("VRAM".into(), gib(m.size_vram_bytes)))
                    .push(key_value(
                        "RAM".into(),
                        gib(m.size_bytes - m.size_vram_bytes),
                    ));
            }
            if let Some(n) = m.context_length {
                col = col.push(key_value(fl!("model-context"), n.to_string()));
            }
            col = col.push(key_value(
                fl!("model-expiry"),
                m.expires_at
                    .map_or_else(|| fl!("model-no-expiry"), |at| expiry(at, s.taken_at)),
            ));
        } else if let Some(m) = disk {
            let meta = state.meta.unwrap_or_default();
            if m.size_bytes > 0 {
                col = col.push(key_value(fl!("model-disk"), gib(m.size_bytes)));
            }
            if meta.kv_bytes.is_some() {
                col = col.push(widget::text::heading(fl!("model-context")));
                let mut row = line().spacing(14);
                for ctx in [None, Some(4096), Some(8192), Some(16384), Some(32768)] {
                    if ctx.zip(meta.max_context).is_some_and(|(n, max)| n > max) {
                        continue;
                    }
                    row = row.push(
                        widget::radio(
                            widget::text::body(
                                ctx.map_or_else(|| "Auto".into(), |n| format!("{}k", n / 1024)),
                            ),
                            ctx,
                            Some(state.context),
                            Message::Context,
                        )
                        .size(16)
                        .spacing(6)
                        .width(Length::Shrink),
                    );
                }
                col = col.push(row);
            }
            if let Some(needed) = estimate(m.size_bytes, meta, state.context) {
                col = col.push(key_value(fl!("model-estimate"), gib(needed)));
                if let Some(card) = selected_gpu(s, &self.sources).filter(|g| valid_memory(g)) {
                    let free = card.vram_total_bytes - card.vram_used_bytes;
                    col = col.push(key_value(
                        short_gpu_name(card).to_owned(),
                        fl!("model-free", size = fmt::gib(free, &decimal())),
                    ));
                    let advice = if needed <= free {
                        fl!("model-fit")
                    } else if let Some(n) = [16384, 8192, 4096].into_iter().find(|&n| {
                        meta.kv_bytes.is_some()
                            && n <= meta.max_context.unwrap_or(32768)
                            && state.context.is_none_or(|c| n < c)
                            && estimate(m.size_bytes, meta, Some(n)).is_some_and(|v| v <= free)
                    }) {
                        fl!("model-smaller", size = (n / 1024).to_string())
                    } else {
                        fl!("model-tight")
                    };
                    col = col.push(note(advice));
                }
                col = col.push(legend(if state.context.is_some() {
                    fl!("model-kv")
                } else {
                    fl!("model-auto")
                }));
            }
        }
        if state.waiting {
            return col.push(note(fl!("loading"))).into();
        }
        if state.meta.is_none() {
            return col.push(note(fl!("model-unavailable"))).into();
        }
        if !self.sources.control() {
            return col.push(note(fl!("model-readonly"))).into();
        }
        if self.pending.contains_key(name) {
            return col.push(note(fl!("ollama-loading"))).into();
        }
        col = col
            .push(widget::divider::horizontal::default())
            .push(widget::text::heading(fl!("model-keep")));
        let mut row = line().spacing(14);
        for (value, label) in [
            (Retention::Server, "Auto".into()),
            (Retention::Five, "5 min".into()),
            (Retention::Thirty, "30 min".into()),
            (Retention::Always, fl!("model-always")),
        ] {
            if active.is_some() && value == Retention::Server {
                continue;
            }
            row = row.push(
                widget::radio(
                    widget::text::body(label),
                    value,
                    Some(state.keep),
                    Message::Retain,
                )
                .size(16)
                .spacing(6)
                .width(Length::Shrink),
            );
        }
        col = col.push(row);
        if active.is_some() || state.keep == Retention::Always {
            col = col.push(legend(fl!("model-temporary")));
        }
        let loaded = active.is_some();
        let ready = !loaded || state.keep != Retention::Server;
        col = col.push(
            widget::button::standard(if loaded {
                fl!("model-apply")
            } else {
                fl!("ollama-load")
            })
            .on_press_maybe(ready.then_some(Message::ApplyModel(loaded))),
        );

        col.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_accounts_for_context_and_falls_back_without_metadata() {
        let meta = Architecture {
            kv_bytes: Some(163840),
            ..Default::default()
        };
        let size = 8u64 << 30;
        assert_eq!(
            estimate(size, meta, Some(8192)),
            Some((9u64 << 30) + 163840 * 8192)
        );
        assert_eq!(
            estimate(size, meta, None),
            Some(ollama_control::estimated_vram(size))
        );
        assert_eq!(estimate(0, meta, None), None);
        assert!(estimate(u64::MAX, meta, Some(4096)).is_none());
    }
}
