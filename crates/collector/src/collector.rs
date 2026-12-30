// SPDX-License-Identifier: GPL-3.0-or-later

//! Entry point gathering every source into a [`Snapshot`].

use std::path::PathBuf;

use chrono::{DateTime, Duration, Utc};

use crate::claude_logs::{self, Tracker};
use crate::codex::{self, CodexProvider};
use crate::codex_tokens::CodexTokenTracker;
use crate::codex_usage;
use crate::config::Config;
use crate::model::{ClaudeUsage, ClaudeUsageWindow, ModelWindow, Snapshot, TokenCounts};
use crate::provider::{Provider, ProviderId, ProviderReport, ProviderStatus, WindowKind};
use crate::rate_limits::ClaudeProvider;
use crate::{gpu, ollama, rate_limits};

/// Reads every source. Keep one instance alive between snapshots: it holds
/// the incremental state of the Claude Code log reader.
#[derive(Debug)]
pub struct Collector {
    gpu_names: gpu::Names,
    ollama_url: String,
    sysfs_drm: PathBuf,
    tracker: Option<Tracker>,
    codex_tokens: Option<CodexTokenTracker>,
    config: Config,
    codex_home: Option<PathBuf>,
    codex_cache_file: Option<PathBuf>,
    /// One provider per `ProviderId::ALL` entry, in the same order.
    providers: Vec<Box<dyn Provider>>,
}

impl Collector {
    /// Collector reading the default locations of the current user, with the
    /// configuration file at its default location. Invalid TOML suspends all
    /// collection until the configuration can be read again.
    pub fn new() -> Self {
        let mut collector = Self::with_sources(
            ollama::DEFAULT_BASE_URL,
            PathBuf::from(gpu::DEFAULT_SYSFS_DRM),
            claude_logs::default_projects_dir(),
            rate_limits::default_cache_file(),
            rate_limits::default_api_file(),
            codex::default_home(),
            codex_usage::default_cache_file(),
        );
        let config = Config::read_default().unwrap_or_else(|_| Config::suspended());
        collector.set_config(config);
        collector
    }

    /// Collector reading explicit locations, with the default configuration.
    /// `projects_dir` set to `None` disables the Claude Code logs,
    /// `rate_limits_file` set to `None` disables the Claude subscription
    /// usage from the status line cache and `claude_api_file` the optional
    /// API usage file. Each quota window comes from
    /// the source that captured it last. `codex_home` set to `None` disables
    /// Codex; `codex_cache_file` is the Codex poller cache (only read when
    /// `[codex] app_server_usage` is true).
    #[allow(clippy::too_many_arguments)]
    pub fn with_sources(
        ollama_url: &str,
        sysfs_drm: PathBuf,
        projects_dir: Option<PathBuf>,
        rate_limits_file: Option<PathBuf>,
        claude_api_file: Option<PathBuf>,
        codex_home: Option<PathBuf>,
        codex_cache_file: Option<PathBuf>,
    ) -> Self {
        Self {
            gpu_names: gpu::Names::default(),
            ollama_url: ollama_url.to_string(),
            sysfs_drm,
            tracker: projects_dir.map(Tracker::new),
            codex_tokens: codex_home.clone().map(CodexTokenTracker::new),
            providers: vec![
                Box::new(ClaudeProvider::new(rate_limits_file, claude_api_file)),
                Box::new(CodexProvider::new(codex_home.clone())),
            ],
            config: Config::default(),
            codex_home,
            codex_cache_file,
        }
    }

    /// Replaces the configuration. Takes effect at the next snapshot.
    pub fn set_config(&mut self, config: Config) {
        if config.codex == self.config.codex {
            self.config = config;
            return;
        }
        let codex_cache = self
            .codex_cache_file
            .clone()
            .filter(|_| config.codex.app_server_usage);
        if let Some(slot) = self
            .providers
            .iter_mut()
            .find(|p| p.id() == ProviderId::Codex)
        {
            *slot =
                Box::new(CodexProvider::new(self.codex_home.clone()).with_own_cache(codex_cache));
        }
        self.config = config;
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Reads every source once. Blocking: the Ollama request can take up to
    /// its timeout when the server does not answer.
    pub fn snapshot(&mut self) -> Snapshot {
        let mut s = self.snapshot_without_ollama();
        if self.config.local.ollama {
            s.ollama = ollama::fetch(&self.ollama_url);
        }
        s
    }
    /// Visit already deduplicated usage counters without reading files or
    /// exposing session ids, paths, prompts or response content.
    pub fn visit_usage(&self, mut visit: impl FnMut(ProviderId, DateTime<Utc>, &str, TokenCounts)) {
        if self.config.providers.claude
            && let Some(reader) = &self.tracker
        {
            for (at, model, tokens) in reader.usage_events() {
                visit(ProviderId::Claude, at, model, tokens);
            }
        }
        if self.config.providers.codex
            && let Some(reader) = &self.codex_tokens
        {
            for (at, model, tokens) in reader.usage_events() {
                visit(ProviderId::Codex, at, model, tokens);
            }
        }
    }

    /// Comparable rolling totals for the panel, independent of subscription
    /// windows. Keep the existing session-aligned CLI snapshot unchanged.
    pub fn rolling_models(&self, now: DateTime<Utc>) -> Vec<crate::ModelUsage> {
        let mut totals = std::collections::BTreeMap::new();
        let start = now - MODEL_WINDOW;
        self.visit_usage(|provider, at, name, tokens| {
            if at >= start && at <= now {
                *totals
                    .entry((provider, name.to_owned()))
                    .or_insert_with(TokenCounts::default) += tokens;
            }
        });
        let mut out: Vec<_> = totals
            .into_iter()
            .map(|((provider, model), tokens)| crate::ModelUsage {
                provider,
                model,
                tokens,
            })
            .collect();
        out.sort_by_key(|m| std::cmp::Reverse(m.tokens.input_output()));
        out
    }

    pub fn snapshot_without_ollama(&mut self) -> Snapshot {
        let taken_at = Utc::now();
        let claude_enabled = self.config.providers.is_enabled(ProviderId::Claude);
        let providers: Vec<ProviderReport> = self
            .providers
            .iter_mut()
            .map(|p| {
                if self.config.providers.is_enabled(p.id()) {
                    p.report(taken_at)
                } else {
                    ProviderReport {
                        id: p.id(),
                        name: p.id().display_name(),
                        source: p.source(),
                        status: ProviderStatus::Disabled,
                    }
                }
            })
            .collect();
        // The token window follows the real session when Claude Code
        // reported its reset time; otherwise it is estimated from the logs.
        let session_end = claude_session_end(&providers);
        let claude = match &mut self.tracker {
            Some(tracker) if claude_enabled => tracker.poll_session(taken_at, session_end),
            _ => ClaudeUsage {
                current: None,
                today: TokenCounts::default(),
            },
        };
        let model_window = model_window(taken_at, session_end, claude.current.as_ref());
        let codex_models = match &mut self.codex_tokens {
            Some(tracker) if self.config.providers.is_enabled(ProviderId::Codex) => {
                tracker.poll(taken_at, model_window.start, model_window.end)
            }
            _ => Default::default(),
        };
        Snapshot {
            taken_at,
            ollama: crate::OllamaStatus::Disabled,
            gpus: if self.config.local.gpu {
                let mut cards = gpu::read_gpus(&self.sysfs_drm);
                if self.sysfs_drm == std::path::Path::new(gpu::DEFAULT_SYSFS_DRM) {
                    self.gpu_names.resolve(&self.sysfs_drm, &mut cards);
                }
                cards
            } else {
                Vec::new()
            },
            claude,
            providers,
            model_window,
            codex_models,
        }
    }
}

/// Length of the per-model window, same as the Claude one.
const MODEL_WINDOW: Duration = Duration::hours(5);

/// Period over which the per-model figures are summed: the current Claude
/// window when there is one (Codex and Claude then cover the same period),
/// else the real Claude session ending at `session_end`, else the last five
/// hours up to `now`. The end is exclusive, so the rolling window ends 1 ms
/// after `now` to count an event dated exactly `now`.
fn model_window(
    now: DateTime<Utc>,
    session_end: Option<DateTime<Utc>>,
    claude_current: Option<&ClaudeUsageWindow>,
) -> ModelWindow {
    if let Some(window) = claude_current {
        return ModelWindow {
            start: window.start,
            end: window.end,
            estimated: window.estimated,
        };
    }
    if let Some(end) = session_end {
        return ModelWindow {
            start: end - MODEL_WINDOW,
            end,
            estimated: false,
        };
    }
    ModelWindow {
        start: now - MODEL_WINDOW,
        end: now + Duration::milliseconds(1),
        estimated: true,
    }
}

/// Reset time of the running Claude session, as reported by Claude Code.
fn claude_session_end(providers: &[ProviderReport]) -> Option<DateTime<Utc>> {
    let report = providers.iter().find(|r| r.id == ProviderId::Claude)?;
    let ProviderStatus::Available(usage) = &report.status else {
        return None;
    };
    usage
        .windows
        .iter()
        .find(|w| w.kind == WindowKind::Session && !w.expired)?
        .resets_at
}

impl Default for Collector {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;
    use crate::provider::{DataSource, ProviderUsage, QuotaWindow};

    fn window(kind: WindowKind, resets_at: Option<DateTime<Utc>>, expired: bool) -> QuotaWindow {
        QuotaWindow {
            kind,
            label: "x".into(),
            origin: "local",
            limit_id: String::new(),
            window_minutes: None,
            used_percent: 10.0,
            resets_at,
            expired,
            captured_at: Utc.timestamp_opt(0, 0).unwrap(),
        }
    }

    fn report(id: ProviderId, windows: Vec<QuotaWindow>) -> ProviderReport {
        ProviderReport {
            id,
            name: id.display_name(),
            source: DataSource::Local,
            status: ProviderStatus::Available(ProviderUsage {
                plan: None,
                windows,
            }),
        }
    }

    fn claude_window(estimated: bool) -> ClaudeUsageWindow {
        ClaudeUsageWindow {
            start: Utc.timestamp_opt(10_000, 0).unwrap(),
            end: Utc.timestamp_opt(28_000, 0).unwrap(),
            is_active: true,
            estimated,
            tokens: TokenCounts::default(),
            by_model: Default::default(),
            message_count: 1,
            last_activity: Utc.timestamp_opt(10_000, 0).unwrap(),
        }
    }

    #[test]
    fn model_window_three_branches() {
        let now = Utc.timestamp_opt(20_000, 0).unwrap();
        let end = Utc.timestamp_opt(30_000, 0).unwrap();
        let w = claude_window(true);
        // Claude window wins, with its own `estimated` flag.
        let got = model_window(now, Some(end), Some(&w));
        assert_eq!((got.start, got.end, got.estimated), (w.start, w.end, true));
        let w = claude_window(false);
        assert!(!model_window(now, None, Some(&w)).estimated);
        // Real session without Claude window.
        let got = model_window(now, Some(end), None);
        assert_eq!(got.start, end - Duration::hours(5));
        assert_eq!(got.end, end);
        assert!(!got.estimated);
        // Rolling window: an event at `now` exactly is inside.
        let got = model_window(now, None, None);
        assert_eq!(got.start, now - Duration::hours(5));
        assert!(got.end > now);
        assert!(got.estimated);
    }

    #[test]
    fn codex_disabled_gives_no_models() {
        let dir = tempfile::tempdir().unwrap();
        let day = dir.path().join("sessions/2026/01/15");
        std::fs::create_dir_all(&day).unwrap();
        let line = r#"{"timestamp":"2026-01-15T10:00:00.000Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":5,"output_tokens":5}}}}"#;
        std::fs::write(day.join("rollout-x.jsonl"), format!("{line}\n")).unwrap();
        let mut collector = Collector::with_sources(
            "http://127.0.0.1:1",
            dir.path().join("no-drm"),
            None,
            None,
            None,
            Some(dir.path().to_path_buf()),
            None,
        );
        let mut config = Config::default();
        config.providers.codex = false;
        collector.set_config(config);
        assert!(collector.snapshot().codex_models.is_empty());
    }

    #[test]
    fn session_end_is_the_reset_of_the_claude_session() {
        let end = Utc.timestamp_opt(1_000, 0).unwrap();
        let other = Utc.timestamp_opt(2_000, 0).unwrap();
        let providers = [
            report(
                ProviderId::Claude,
                vec![
                    window(WindowKind::Weekly, Some(other), false),
                    window(WindowKind::Session, Some(end), false),
                ],
            ),
            report(
                ProviderId::Codex,
                vec![window(WindowKind::Session, Some(other), false)],
            ),
        ];
        assert_eq!(claude_session_end(&providers), Some(end));
    }

    #[test]
    fn no_session_end_without_a_running_claude_session() {
        let end = Utc.timestamp_opt(1_000, 0).unwrap();
        // Expired session, session without reset time, weekly only, Codex only.
        for windows in [
            vec![window(WindowKind::Session, Some(end), true)],
            vec![window(WindowKind::Session, None, false)],
            vec![window(WindowKind::Weekly, Some(end), false)],
        ] {
            assert_eq!(
                claude_session_end(&[report(ProviderId::Claude, windows)]),
                None
            );
        }
        let codex = [report(
            ProviderId::Codex,
            vec![window(WindowKind::Session, Some(end), false)],
        )];
        assert_eq!(claude_session_end(&codex), None);
        let absent = [ProviderReport {
            id: ProviderId::Claude,
            name: "x",
            source: DataSource::Local,
            status: ProviderStatus::Absent,
        }];
        assert_eq!(claude_session_end(&absent), None);
    }
}
