// SPDX-License-Identifier: GPL-3.0-or-later

//! Order of the sources on the home page.
//!
//! The order always lists every known source, enabled or not, so that
//! turning one off and on again puts it back where it was.

use collector::{ProviderId, extra::Source};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// One movable entry of the home page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HomeItem {
    Claude,
    Codex,
    Copilot,
    Antigravity,
    OpenRouter,
    /// GPU, Ollama and LM Studio, grouped.
    Local,
}

impl HomeItem {
    pub const ALL: [Self; 6] = [
        Self::Claude,
        Self::Codex,
        Self::Copilot,
        Self::Antigravity,
        Self::OpenRouter,
        Self::Local,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Copilot => "copilot",
            Self::Antigravity => "antigravity",
            Self::OpenRouter => "openrouter",
            Self::Local => "local",
        }
    }

    pub fn provider(self) -> Option<ProviderId> {
        match self {
            Self::Claude => Some(ProviderId::Claude),
            Self::Codex => Some(ProviderId::Codex),
            _ => None,
        }
    }

    /// The integration shown by this entry. LM Studio is part of `Local`.
    pub fn extra(self) -> Option<Source> {
        match self {
            Self::Copilot => Some(Source::Copilot),
            Self::Antigravity => Some(Source::Antigravity),
            Self::OpenRouter => Some(Source::OpenRouter),
            _ => None,
        }
    }
}

/// Order chosen by the user. Stored as a list of names: an unknown name is
/// skipped and a missing one is appended, so that adding or removing a
/// source in a later version never invalidates the other preferences.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HomeOrder([HomeItem; HomeItem::ALL.len()]);

impl Default for HomeOrder {
    fn default() -> Self {
        Self(HomeItem::ALL)
    }
}

impl HomeOrder {
    pub fn iter(&self) -> impl Iterator<Item = HomeItem> {
        self.0.into_iter()
    }

    fn from_items(items: impl IntoIterator<Item = HomeItem>) -> Self {
        let mut order: Vec<HomeItem> = Vec::with_capacity(HomeItem::ALL.len());
        for item in items.into_iter().chain(HomeItem::ALL) {
            if !order.contains(&item) {
                order.push(item);
            }
        }
        Self(order.try_into().unwrap_or(HomeItem::ALL))
    }

    /// Applies a new order of the listed entries. The others keep their slot.
    pub fn rearranged(self, listed: &[HomeItem]) -> Self {
        let mut next = listed
            .iter()
            .copied()
            .filter(|item| self.0.contains(item))
            .collect::<Vec<_>>()
            .into_iter();
        Self::from_items(self.0.into_iter().filter_map(|item| {
            if listed.contains(&item) {
                next.next()
            } else {
                Some(item)
            }
        }))
    }
}

impl Serialize for HomeOrder {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|item| item.key()))
    }
}

impl<'de> Deserialize<'de> for HomeOrder {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let names = value.as_array().map(Vec::as_slice).unwrap_or_default();
        Ok(Self::from_items(names.iter().filter_map(|name| {
            let name = name.as_str()?;
            HomeItem::ALL.into_iter().find(|item| item.key() == name)
        })))
    }
}

/// Moves one entry of a list by `step` places, stopping at both ends.
pub fn shifted(items: &[HomeItem], item: HomeItem, step: isize) -> Option<Vec<HomeItem>> {
    let from = items.iter().position(|i| *i == item)?;
    let to = from.checked_add_signed(step).filter(|i| *i < items.len())?;
    let mut items = items.to_vec();
    let moved = items.remove(from);
    items.insert(to, moved);
    Some(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use HomeItem::*;

    #[test]
    fn unknown_duplicate_and_missing_names_never_lose_a_source() {
        let order: HomeOrder =
            serde_json::from_str(r#"["local","future","codex","local",3]"#).unwrap();
        assert_eq!(
            order.iter().collect::<Vec<_>>(),
            [Local, Codex, Claude, Copilot, Antigravity, OpenRouter]
        );
        let text = serde_json::to_string(&order).unwrap();
        assert_eq!(serde_json::from_str::<HomeOrder>(&text).unwrap(), order);
        for invalid in ["null", "{}", "7", "[]"] {
            assert_eq!(
                serde_json::from_str::<HomeOrder>(invalid).unwrap(),
                HomeOrder::default()
            );
        }
    }

    #[test]
    fn sources_turned_off_keep_their_slot() {
        // Copilot, Antigravity and OpenRouter are off and not listed.
        let order = HomeOrder::default().rearranged(&[Local, Codex, Claude]);
        assert_eq!(
            order.iter().collect::<Vec<_>>(),
            [Local, Codex, Copilot, Antigravity, OpenRouter, Claude]
        );
        assert_eq!(order.rearranged(&[]), order);
    }

    #[test]
    fn keyboard_moves_stop_at_both_ends() {
        let items = [Claude, Codex, Local];
        assert_eq!(shifted(&items, Local, -1).unwrap(), [Claude, Local, Codex]);
        assert_eq!(shifted(&items, Claude, -1), None);
        assert_eq!(shifted(&items, Local, 1), None);
        assert_eq!(shifted(&items, Copilot, 1), None);
    }
}
