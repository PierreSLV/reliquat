// SPDX-License-Identifier: GPL-3.0-or-later

//! Public data types returned by the collector.
//!
//! All sizes are in bytes. All timestamps are UTC.

use std::collections::BTreeMap;
use std::ops::AddAssign;

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::provider::{ProviderId, ProviderReport};

/// One reading of every source, taken at a single point in time.
///
/// A source being unavailable (Ollama stopped, no supported GPU) is a normal
/// state carried by the fields, never an error.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Snapshot {
    pub taken_at: DateTime<Utc>,
    pub ollama: OllamaStatus,
    /// Empty when no GPU exposes VRAM counters.
    pub gpus: Vec<GpuMemory>,
    pub claude: ClaudeUsage,
    /// One report per provider, in `ProviderId::ALL` order.
    pub providers: Vec<ProviderReport>,
    /// Period covered by the per-model token figures.
    pub model_window: ModelWindow,
    /// Codex tokens per model within `model_window`. Empty when Codex is
    /// disabled, absent, or has no event in the window.
    pub codex_models: BTreeMap<String, TokenCounts>,
}

/// Time window covered by the per-model token figures.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ModelWindow {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub estimated: bool,
}

impl Snapshot {
    /// The GPU to show first: the one with the most VRAM. On equal sizes the
    /// first card wins. `None` when no GPU was found.
    ///
    /// This is what separates a discrete card from an integrated one, which
    /// only reports a small amount of dedicated memory.
    pub fn primary_gpu(&self) -> Option<&GpuMemory> {
        primary_gpu(&self.gpus)
    }

    /// Tokens per model of the current usage windows, for every provider
    /// that has a per-model breakdown, sorted by input + output tokens,
    /// largest first, all providers together (ties: `ProviderId::ALL` order
    /// then model name). A provider without breakdown gives no entry. Claude
    /// entries come from the current 5-hour window and add up to
    /// `ClaudeUsageWindow::tokens`; Codex entries come from `codex_models`,
    /// covering `model_window`.
    pub fn model_usage(&self) -> Vec<ModelUsage> {
        let mut out = Vec::new();
        if let Some(window) = &self.claude.current {
            out.extend(window.by_model.iter().map(|(model, tokens)| ModelUsage {
                model: model.clone(),
                provider: ProviderId::Claude,
                tokens: *tokens,
            }));
        }
        out.extend(self.codex_models.iter().map(|(model, tokens)| ModelUsage {
            model: model.clone(),
            provider: ProviderId::Codex,
            tokens: *tokens,
        }));
        // Stable sort: the ties keep the order built above.
        out.sort_by_key(|usage| std::cmp::Reverse(usage.tokens.input_output()));
        out
    }
}

/// Tokens used by one model of one provider.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelUsage {
    pub model: String,
    pub provider: ProviderId,
    pub tokens: TokenCounts,
}

/// Same as [`Snapshot::primary_gpu`], on a plain list.
pub fn primary_gpu(gpus: &[GpuMemory]) -> Option<&GpuMemory> {
    gpus.iter().rev().max_by_key(|gpu| gpu.vram_total_bytes)
}

/// State of the local Ollama server.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum OllamaStatus {
    Disabled,
    /// Connection refused, timeout, or unusable response.
    Unreachable,
    Running {
        version: Option<String>,
        models: Vec<OllamaModel>,
    },
}

/// A model currently loaded by Ollama, as reported by `GET /api/ps`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OllamaModel {
    pub name: String,
    /// Total memory used by the model (RAM + VRAM).
    pub size_bytes: u64,
    /// Part of `size_bytes` that lives in VRAM.
    pub size_vram_bytes: u64,
    /// `None` when Ollama reports 0 or omits the field.
    pub context_length: Option<u32>,
    /// Human-readable parameter count, e.g. `"8.0B"`.
    pub parameter_size: Option<String>,
    /// Quantization level, e.g. `"Q4_K_M"`.
    pub quantization: Option<String>,
    /// When the model will be unloaded. `None` means never (infinite
    /// keep-alive) or an unreadable date.
    pub expires_at: Option<DateTime<Utc>>,
}

impl OllamaModel {
    /// Fraction of the model loaded on the GPU, between 0.0 and 1.0.
    ///
    /// Mirrors `ollama ps`: returns `None` (unknown) when the total size is 0
    /// or when the VRAM size exceeds the total size.
    pub fn gpu_fraction(&self) -> Option<f32> {
        if self.size_bytes == 0 || self.size_vram_bytes > self.size_bytes {
            return None;
        }
        Some((self.size_vram_bytes as f64 / self.size_bytes as f64) as f32)
    }
}

/// A model installed in the local Ollama store (`GET /api/tags`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstalledModel {
    pub name: String,
    /// Size on disk.
    pub size_bytes: u64,
    pub parameter_size: Option<String>,
    pub quantization: Option<String>,
    /// `None` when absent or unreadable.
    pub modified_at: Option<DateTime<Utc>>,
}

/// VRAM counters of one GPU, read from sysfs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GpuMemory {
    /// DRM card name, e.g. `"card1"`.
    pub card: String,
    /// Kernel driver, e.g. `"amdgpu"`.
    pub driver: Option<String>,
    /// PCI vendor and device id, e.g. `"1002:7550"`.
    pub pci_id: Option<String>,
    /// Human-readable name for the applet. Keep the CLI JSON schema stable.
    #[serde(skip)]
    pub display_name: Option<String>,
    pub vram_used_bytes: u64,
    pub vram_total_bytes: u64,
    /// GPU load in percent (0 to 100), when the driver exposes it.
    pub busy_percent: Option<u8>,
}

impl GpuMemory {
    pub fn label(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.card)
    }
}

/// Token counters, as found in the `usage` object of Claude Code logs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct TokenCounts {
    pub input: u64,
    pub output: u64,
    pub cache_creation: u64,
    pub cache_read: u64,
}

impl TokenCounts {
    /// Sum of the four counters.
    pub fn total(&self) -> u64 {
        self.input_output() + self.cache()
    }

    /// Tokens sent and generated, without the cache. This is the figure to
    /// show first: cache reads dwarf everything else and say little.
    pub fn input_output(&self) -> u64 {
        self.input + self.output
    }

    /// Tokens written to and read from the prompt cache.
    pub fn cache(&self) -> u64 {
        self.cache_creation + self.cache_read
    }
}

impl AddAssign for TokenCounts {
    fn add_assign(&mut self, rhs: Self) {
        self.input += rhs.input;
        self.output += rhs.output;
        self.cache_creation += rhs.cache_creation;
        self.cache_read += rhs.cache_read;
    }
}

/// Claude Code usage within one 5-hour window.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClaudeUsageWindow {
    /// Start of the window. Real session: its reset time minus 5 hours.
    /// Local estimate: first message of the window, floored to the hour.
    pub start: DateTime<Utc>,
    /// `start` plus 5 hours.
    pub end: DateTime<Utc>,
    pub is_active: bool,
    /// `false` when the window is the real session of the account (its
    /// reset time is known), `true` when it is estimated from the logs.
    pub estimated: bool,
    pub tokens: TokenCounts,
    /// Same counters, split by model name.
    pub by_model: BTreeMap<String, TokenCounts>,
    /// Number of assistant responses, after deduplication.
    pub message_count: u32,
    pub last_activity: DateTime<Utc>,
}

/// Claude Code usage summary.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClaudeUsage {
    /// `None` when no window is currently active.
    pub current: Option<ClaudeUsageWindow>,
    /// Tokens used since local midnight.
    pub today: TokenCounts,
}

/// Usage of one subscription rate-limit window, as reported by Claude Code
/// to its status line command.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RateLimitWindow {
    /// Share of the window already used, between 0 and 100.
    pub used_percent: f32,
    /// When the window ends and the usage goes back to zero.
    pub resets_at: DateTime<Utc>,
    /// When this value was captured. The figure only changes when a Claude
    /// Code session is active, so it can be old.
    pub captured_at: DateTime<Utc>,
}

impl RateLimitWindow {
    /// Time elapsed since the capture, never negative.
    pub fn age(&self, now: DateTime<Utc>) -> chrono::Duration {
        (now - self.captured_at).max(chrono::Duration::zero())
    }
}

/// Subscription usage captured by the status line script.
///
/// A window is `None` when it was never captured or when its reset time has
/// passed: both are normal states, not errors. Claude Code reports no daily
/// limit and no per-model weekly limit.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RateLimits {
    /// Rolling 5-hour session window.
    pub five_hour: Option<RateLimitWindow>,
    /// Weekly window, all models together.
    pub seven_day: Option<RateLimitWindow>,
}

impl RateLimits {
    /// True when neither window is known.
    pub fn is_empty(&self) -> bool {
        self.five_hour.is_none() && self.seven_day.is_none()
    }
}

/// Errors returned by the parsing functions of the collector.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid Ollama response: {0}")]
    OllamaParse(#[from] serde_json::Error),
    #[error("invalid configuration: {0}")]
    Config(String),
    #[error("refused non-local Ollama URL: {0}")]
    NotLocal(String),
    #[error("Ollama is unreachable")]
    OllamaUnreachable,
    #[error("Ollama did not answer in time")]
    OllamaTimeout,
    #[error("Ollama error (HTTP {status}): {message}")]
    OllamaHttp { status: u16, message: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(size: u64, vram: u64) -> OllamaModel {
        OllamaModel {
            name: "m".into(),
            size_bytes: size,
            size_vram_bytes: vram,
            context_length: None,
            parameter_size: None,
            quantization: None,
            expires_at: None,
        }
    }

    #[test]
    fn gpu_fraction_cases() {
        assert_eq!(model(100, 100).gpu_fraction(), Some(1.0));
        assert_eq!(model(100, 0).gpu_fraction(), Some(0.0));
        assert_eq!(model(400, 100).gpu_fraction(), Some(0.25));
        assert_eq!(model(0, 0).gpu_fraction(), None);
        assert_eq!(model(100, 200).gpu_fraction(), None);
    }

    fn gpu(card: &str, total: u64) -> GpuMemory {
        GpuMemory {
            card: card.into(),
            driver: None,
            display_name: None,
            pci_id: None,
            vram_used_bytes: 0,
            vram_total_bytes: total,
            busy_percent: None,
        }
    }

    #[test]
    fn primary_gpu_is_the_largest() {
        assert_eq!(primary_gpu(&[]), None);
        let gpus = [gpu("card0", 512), gpu("card1", 16_000), gpu("card2", 8_000)];
        assert_eq!(primary_gpu(&gpus).map(|g| g.card.as_str()), Some("card1"));
        let tie = [gpu("card0", 8_000), gpu("card1", 8_000)];
        assert_eq!(primary_gpu(&tie).map(|g| g.card.as_str()), Some("card0"));
    }

    fn snapshot_with(current: Option<ClaudeUsageWindow>) -> Snapshot {
        Snapshot {
            taken_at: DateTime::UNIX_EPOCH,
            ollama: OllamaStatus::Unreachable,
            gpus: Vec::new(),
            claude: ClaudeUsage {
                current,
                today: TokenCounts::default(),
            },
            providers: Vec::new(),
            model_window: ModelWindow {
                start: DateTime::UNIX_EPOCH,
                end: DateTime::UNIX_EPOCH,
                estimated: true,
            },
            codex_models: BTreeMap::new(),
        }
    }

    #[test]
    fn model_usage_mixes_claude_and_codex() {
        let counts = |input| TokenCounts {
            input,
            ..Default::default()
        };
        let window = ClaudeUsageWindow {
            start: DateTime::UNIX_EPOCH,
            end: DateTime::UNIX_EPOCH,
            is_active: true,
            estimated: true,
            tokens: TokenCounts::default(),
            by_model: BTreeMap::from([
                ("claude-a".to_string(), counts(10)),
                ("claude-b".to_string(), counts(50)),
            ]),
            message_count: 1,
            last_activity: DateTime::UNIX_EPOCH,
        };
        let mut snapshot = snapshot_with(Some(window));
        snapshot.codex_models = BTreeMap::from([
            ("codex-a".to_string(), counts(10)),
            ("codex-b".to_string(), counts(70)),
        ]);
        let usage = snapshot.model_usage();
        let order: Vec<(&str, ProviderId)> = usage
            .iter()
            .map(|u| (u.model.as_str(), u.provider))
            .collect();
        // Tie at 10: Claude before Codex.
        assert_eq!(
            order,
            [
                ("codex-b", ProviderId::Codex),
                ("claude-b", ProviderId::Claude),
                ("claude-a", ProviderId::Claude),
                ("codex-a", ProviderId::Codex),
            ]
        );
    }

    #[test]
    fn model_usage_has_codex_without_claude_window() {
        let mut snapshot = snapshot_with(None);
        snapshot
            .codex_models
            .insert("codex-a".into(), TokenCounts::default());
        assert_eq!(snapshot.model_usage().len(), 1);
    }

    #[test]
    fn model_usage_sorts_by_input_output_then_name() {
        let counts = |input, cache_read| TokenCounts {
            input,
            output: 1,
            cache_creation: 0,
            cache_read,
        };
        // Input + output: a = 11, b = 21, c = 11, d = 6 (its cache does not count).
        let by_model = BTreeMap::from([
            ("model-c".to_string(), counts(10, 0)),
            ("model-b".to_string(), counts(20, 900)),
            ("model-a".to_string(), counts(10, 0)),
            ("model-d".to_string(), counts(5, 5000)),
        ]);
        let window = ClaudeUsageWindow {
            start: DateTime::UNIX_EPOCH,
            end: DateTime::UNIX_EPOCH,
            is_active: true,
            estimated: true,
            tokens: TokenCounts::default(),
            by_model,
            message_count: 2,
            last_activity: DateTime::UNIX_EPOCH,
        };
        let usage = snapshot_with(Some(window)).model_usage();
        let names: Vec<&str> = usage.iter().map(|u| u.model.as_str()).collect();
        assert_eq!(names, ["model-b", "model-a", "model-c", "model-d"]);
        assert!(usage.iter().all(|u| u.provider == ProviderId::Claude));
        // The cache stays out of the input + output figure.
        assert_eq!(usage[0].tokens.input_output(), 21);
        assert_eq!(usage[0].tokens.cache_read, 900);
    }

    #[test]
    fn model_usage_is_empty_without_breakdown() {
        assert!(snapshot_with(None).model_usage().is_empty());
    }

    #[test]
    fn token_counts_add_and_total() {
        let mut a = TokenCounts {
            input: 1,
            output: 2,
            cache_creation: 3,
            cache_read: 4,
        };
        a += a;
        assert_eq!(a.total(), 20);
        assert_eq!(a.input_output(), 6);
        assert_eq!(a.cache(), 14);
    }
}
