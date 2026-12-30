// SPDX-License-Identifier: GPL-3.0-or-later

use cosmic::cosmic_config::{self, CosmicConfigEntry, cosmic_config_derive::CosmicConfigEntry};

/// A collapsible part of the popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    /// The "By model" section.
    Models,
}

/// Settings persisted between runs. Everything is collapsed by default.
#[derive(Debug, Default, Clone, CosmicConfigEntry, Eq, PartialEq)]
#[version = 1]
pub struct Config {
    /// The "By model" section is expanded.
    pub models_open: bool,
}

impl Config {
    pub fn is_open(&self, fold: Fold) -> bool {
        match fold {
            Fold::Models => self.models_open,
        }
    }

    pub fn toggle(&mut self, fold: Fold) {
        match fold {
            Fold::Models => self.models_open = !self.models_open,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_are_collapsed_by_default_and_toggle() {
        let mut config = Config::default();
        assert!(!config.is_open(Fold::Models));
        config.toggle(Fold::Models);
        assert!(config.is_open(Fold::Models));
        config.toggle(Fold::Models);
        assert!(!config.is_open(Fold::Models));
    }
}
