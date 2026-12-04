//! Who is frozen (`frozen.json`), so a freeze lasts over a rejoin and a restart, and what a
//! frozen player may still do: look around, fall, and run the allowed commands.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::store;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Frozen {
    pub name: String,
    /// Who froze them, and when.
    pub by_name: String,
    pub at: i64,
}

pub struct Freeze {
    path: PathBuf,
    data: BTreeMap<String, Frozen>,
}

impl Freeze {
    pub fn open(dir: &Path) -> Result<Self, String> {
        let path = dir.join("frozen.json");
        let data = store::read_json(&path)?;
        Ok(Self { path, data })
    }

    pub fn is(&self, uuid: u128) -> bool {
        self.data.contains_key(&store::uuid_string(uuid))
    }

    /// Freezes: false when they are frozen already.
    pub fn freeze(&mut self, uuid: u128, entry: Frozen) -> Result<bool, String> {
        let key = store::uuid_string(uuid);
        if self.data.contains_key(&key) {
            return Ok(false);
        }
        self.data.insert(key.clone(), entry);
        if let Err(e) = store::write_json(&self.path, &self.data) {
            self.data.remove(&key);
            return Err(e);
        }
        Ok(true)
    }

    /// Unfreezes: false when they weren't frozen.
    pub fn unfreeze(&mut self, uuid: u128) -> Result<bool, String> {
        let key = store::uuid_string(uuid);
        let Some(entry) = self.data.remove(&key) else {
            return Ok(false);
        };
        if let Err(e) = store::write_json(&self.path, &self.data) {
            self.data.insert(key, entry);
            return Err(e);
        }
        Ok(true)
    }
}

/// Whether a frozen player's move is refused: anywhere but straight down, so one caught in
/// mid-air lands (and isn't kicked for floating). Looking around is no move.
pub fn blocks_move(from: [f64; 3], to: [f64; 3]) -> bool {
    to[0] != from[0] || to[2] != from[2] || to[1] > from[1]
}

/// Whether a frozen player may run `line` (no slash).
pub fn command_allowed(line: &str, allowed: &[String]) -> bool {
    let root = line.split_whitespace().next().unwrap_or_default();
    allowed.iter().any(|a| a == root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_falling_and_looking_are_left() {
        let from = [1.0, 80.0, 1.0];
        assert!(!blocks_move(from, from), "a turn");
        assert!(!blocks_move(from, [1.0, 79.5, 1.0]), "a fall");
        assert!(blocks_move(from, [1.0, 80.4, 1.0]), "a jump");
        assert!(
            blocks_move(from, [1.1, 79.5, 1.0]),
            "drifting while falling"
        );
    }
}
