//! `/ignore`: whose public lines a player is not sent. Kept in
//! `horizon-mod-data/chat_guard/ignores.json`.
use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

/// The most players one player can ignore.
pub const LIMIT: usize = 200;

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    /// Player UUID to the ignored UUIDs and the names they had then.
    players: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Debug, Default)]
pub struct Ignores(HashMap<u128, BTreeMap<u128, String>>);

impl Ignores {
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        let saved: Saved = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        let id = |text: &str| u128::from_str_radix(&text.replace('-', ""), 16).ok();
        Ok(Self(
            saved
                .players
                .iter()
                .filter_map(|(player, ignored)| {
                    let ignored = ignored
                        .iter()
                        .filter_map(|(other, name)| Some((id(other)?, name.clone())))
                        .collect();
                    Some((id(player)?, ignored))
                })
                .collect(),
        ))
    }

    pub fn to_json(&self) -> Vec<u8> {
        let saved = Saved {
            players: self
                .0
                .iter()
                .map(|(player, ignored)| {
                    let ignored = ignored
                        .iter()
                        .map(|(other, name)| (crate::log::uuid(*other), name.clone()))
                        .collect();
                    (crate::log::uuid(*player), ignored)
                })
                .collect(),
        };
        serde_json::to_vec_pretty(&saved).unwrap_or_default()
    }

    pub fn ignores(&self, player: u128, other: u128) -> bool {
        self.0.get(&player).is_some_and(|i| i.contains_key(&other))
    }

    /// False when the list is full.
    pub fn add(&mut self, player: u128, other: u128, name: &str) -> bool {
        let list = self.0.entry(player).or_default();
        if list.len() >= LIMIT && !list.contains_key(&other) {
            return false;
        }
        list.insert(other, name.to_owned());
        true
    }

    /// Removes by name, whatever its case; the name as kept, if it was there.
    pub fn remove(&mut self, player: u128, name: &str) -> Option<String> {
        let list = self.0.get_mut(&player)?;
        let other = *list
            .iter()
            .find(|(_, kept)| kept.eq_ignore_ascii_case(name))?
            .0;
        let removed = list.remove(&other);
        if list.is_empty() {
            self.0.remove(&player);
        }
        removed
    }

    pub fn names(&self, player: u128) -> Vec<&str> {
        self.0
            .get(&player)
            .map(|list| list.values().map(String::as_str).collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_survives_a_save_and_is_removed_by_name() {
        let mut ignores = Ignores::default();
        assert!(ignores.add(1, 2, "Bob"));
        let mut ignores = Ignores::from_json(&ignores.to_json()).unwrap();
        assert!(ignores.ignores(1, 2));
        assert!(!ignores.ignores(2, 1));
        assert_eq!(ignores.remove(1, "bob").as_deref(), Some("Bob"));
        assert!(!ignores.ignores(1, 2));
    }
}
