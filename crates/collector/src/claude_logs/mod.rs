// SPDX-License-Identifier: GPL-3.0-or-later

//! Claude Code token usage, read from the local session logs.
//!
//! The logs are JSON Lines files under `~/.claude/projects`. They are only
//! ever opened for reading.

use std::path::PathBuf;

use chrono::{DateTime, Duration, Utc};

use crate::model::TokenCounts;

mod parse;
mod tracker;
mod windows;

pub use tracker::Tracker;

/// Length of a Claude usage window.
pub(crate) const WINDOW: Duration = Duration::hours(5);

/// How far back usage events are kept. Older log lines are ignored.
pub(crate) const RETENTION: Duration = Duration::hours(48);

/// Usage of one assistant response, extracted from one log line.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct UsageEvent {
    pub timestamp: DateTime<Utc>,
    /// Deduplication key: the same response is logged on several lines.
    /// `None` when the line carries no usable identifier.
    pub key: Option<String>,
    pub model: String,
    pub tokens: TokenCounts,
}

/// Default location of the Claude Code logs: `$CLAUDE_CONFIG_DIR/projects`,
/// or `$HOME/.claude/projects`. `None` when neither variable is set.
pub fn default_projects_dir() -> Option<PathBuf> {
    let non_empty = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let config_dir = match non_empty("CLAUDE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(non_empty("HOME")?).join(".claude"),
    };
    Some(config_dir.join("projects"))
}
