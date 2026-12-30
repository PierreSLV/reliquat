// SPDX-License-Identifier: GPL-3.0-or-later

//! Library collecting local AI usage: Ollama loaded models, GPU VRAM via sysfs,
//! and Claude Code usage logs. It has no dependency on the desktop environment.

pub mod claude_logs;
pub mod codex;
pub mod codex_tokens;
pub mod codex_usage;
pub mod collector;
pub mod config;
pub mod discovery;
pub mod extra;
pub mod gpu;
pub mod host;
pub mod model;
pub mod ollama;
pub mod provider;
pub mod rate_limits;

pub use collector::Collector;
pub use config::{CodexConfig, Config, ProvidersConfig};
pub use model::{
    ClaudeUsage, ClaudeUsageWindow, Error, GpuMemory, InstalledModel, ModelUsage, ModelWindow,
    OllamaModel, OllamaStatus, RateLimitWindow, RateLimits, Snapshot, TokenCounts, primary_gpu,
};
pub use provider::{
    DataSource, Provider, ProviderId, ProviderReport, ProviderStatus, ProviderUsage, QuotaWindow,
    WindowKind,
};

mod poll_gate;
