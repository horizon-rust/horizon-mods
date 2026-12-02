//! The players who passed: address, name and UUID, kept in the mod's data folder. A login is
//! matched on address and name, since the UUID is not proven yet at Login Start.
use std::{collections::HashMap, net::IpAddr};

use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
struct Row {
    address: IpAddr,
    name: String,
    uuid: String,
    /// Unix seconds.
    until: u64,
}

#[derive(Default)]
pub(crate) struct Verified {
    /// By address and lower-case name: the UUID and when the entry runs out.
    players: HashMap<(IpAddr, String), (u128, u64)>,
    pub changed: bool,
}

impl Verified {
    pub fn len(&self) -> usize {
        self.players.len()
    }

    pub fn contains(&self, address: IpAddr, name: &str, now: u64) -> bool {
        self.players
            .get(&(address, name.to_ascii_lowercase()))
            .is_some_and(|(_, until)| *until > now)
    }

    pub fn remove(&mut self, address: IpAddr, name: &str) {
        let key = (address, name.to_ascii_lowercase());
        self.changed |= self.players.remove(&key).is_some();
    }

    pub fn has_address(&self, address: IpAddr, now: u64) -> bool {
        self.players
            .iter()
            .any(|((other, _), (_, until))| *other == address && *until > now)
    }

    /// Remembers a player until `until`. At `max` entries the one running out first goes.
    pub fn insert(&mut self, address: IpAddr, name: &str, uuid: u128, until: u64, max: usize) {
        let key = (address, name.to_ascii_lowercase());
        if !self.players.contains_key(&key) && self.players.len() >= max {
            let first = self
                .players
                .iter()
                .min_by_key(|(_, (_, until))| *until)
                .map(|(key, _)| key.clone());
            if let Some(first) = first {
                self.players.remove(&first);
            }
        }
        if max > 0 {
            self.players.insert(key, (uuid, until));
            self.changed = true;
        }
    }

    pub fn to_json(&self, now: u64) -> Vec<u8> {
        let rows: Vec<Row> = self
            .players
            .iter()
            .filter(|(_, (_, until))| *until > now)
            .map(|((address, name), (uuid, until))| Row {
                address: *address,
                name: name.clone(),
                uuid: format!("{uuid:032x}"),
                until: *until,
            })
            .collect();
        serde_json::to_vec(&rows).expect("rows of strings and numbers")
    }

    pub fn from_json(bytes: &[u8], now: u64) -> Result<Self, String> {
        let rows: Vec<Row> = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        let players = rows
            .into_iter()
            .filter(|row| row.until > now)
            .map(|row| {
                let uuid = u128::from_str_radix(&row.uuid, 16).map_err(|e| e.to_string())?;
                Ok(((row.address, row.name), (uuid, row.until)))
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            players,
            changed: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_survive_a_save_until_they_run_out() {
        let home: IpAddr = "203.0.113.4".parse().unwrap();
        let mut store = Verified::default();
        store.insert(home, "Alex", 7, 1000, 10);
        store.insert(home, "Bea", 8, 500, 10);
        let loaded = Verified::from_json(&store.to_json(0), 600).unwrap();
        assert!(loaded.contains(home, "aLEX", 999));
        assert!(!loaded.contains(home, "Alex", 1000));
        assert!(!loaded.contains("203.0.113.5".parse().unwrap(), "Alex", 0));
        assert_eq!(loaded.len(), 1, "Bea ran out before the load");
    }

    #[test]
    fn a_full_store_drops_the_entry_that_runs_out_first() {
        let home: IpAddr = "::1".parse().unwrap();
        let mut store = Verified::default();
        store.insert(home, "old", 1, 100, 2);
        store.insert(home, "new", 2, 300, 2);
        store.insert(home, "newer", 3, 200, 2);
        assert!(!store.contains(home, "old", 0));
        assert!(store.contains(home, "new", 0) && store.contains(home, "newer", 0));
    }
}
