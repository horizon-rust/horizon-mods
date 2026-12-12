//! Stacks `/invsee` took out of an inventory and could not put back: kept in `owed.json` for their owner.
//!
//! A move between two regions is a take where the stack is and a give where it goes. When the give is refused and
//! the way back is shut too (the owner left, their inventory is full, the world is closing), the stack is not
//! dropped: it is written here, atomically, before anything else happens, and handed back the next time its owner
//! is on and has room (`invsee_glue::deliver_owed`). The entry leaves the file only once the stack is in the
//! inventory, so a restart between the two keeps it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::store;

/// One stack owed to a player.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// The owner, as a UUID string.
    pub owner: String,
    /// Which of their inventories it goes back to: `player` or `ender`.
    pub kind: String,
    /// The stack as the game saves it (hex of its network NBT), so it comes back with every component.
    pub saved: String,
    /// What it is, for the log and the line the owner reads.
    pub item: String,
    pub count: u32,
    pub why: String,
    pub at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct File {
    owed: Vec<Entry>,
}

/// The owed stacks, in `owed.json`.
#[derive(Debug)]
pub struct Owed {
    path: PathBuf,
    entries: Vec<Entry>,
}

impl Owed {
    /// Reads the file; a damaged one is set aside (`read_json_or_salvage`) and nothing in it is lost silently.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("owed.json");
        let file: File =
            store::read_json_or_salvage(&path, |_| File::default()).unwrap_or_else(|e| {
                eprintln!("[staff-tools] !! owed stacks can't be read: {e}");
                File::default()
            });
        Self {
            path,
            entries: file.owed,
        }
    }

    /// Writes `entry` down. It is kept in memory even when the file can't be written (and the error says so), so
    /// the next change writes it.
    pub fn add(&mut self, entry: Entry) -> Result<(), String> {
        self.entries.push(entry);
        self.write()
    }

    /// The players something is owed to.
    pub fn owners(&self) -> Vec<String> {
        let mut owners: Vec<String> = self.entries.iter().map(|e| e.owner.clone()).collect();
        owners.sort();
        owners.dedup();
        owners
    }

    /// What is owed to `owner`, oldest first.
    pub fn of(&self, owner: &str) -> Vec<Entry> {
        self.entries
            .iter()
            .filter(|e| e.owner == owner)
            .cloned()
            .collect()
    }

    /// Takes `entry` off the list, once its stack is in the owner's inventory. False when it was not there.
    pub fn paid(&mut self, entry: &Entry) -> Result<bool, String> {
        let Some(i) = self.entries.iter().position(|e| e == entry) else {
            return Ok(false);
        };
        self.entries.remove(i);
        self.write().map(|()| true)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    fn write(&self) -> Result<(), String> {
        let file = File {
            owed: self.entries.clone(),
        };
        store::write_json(&self.path, &file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(owner: &str, saved: &str) -> Entry {
        Entry {
            owner: owner.into(),
            kind: "player".into(),
            saved: saved.into(),
            item: "minecraft:diamond".into(),
            count: 3,
            why: "they left".into(),
            at: 7,
        }
    }

    #[test]
    fn a_stack_owed_survives_a_restart_until_it_is_paid() {
        let dir = store::scratch("owed-restart");
        let mut owed = Owed::open(&dir);
        owed.add(entry("a", "0a")).expect("written");
        owed.add(entry("b", "0b")).expect("written");
        owed.add(entry("a", "0c")).expect("written");

        // A restart: only the file is left.
        let mut again = Owed::open(&dir);
        assert_eq!(again.len(), 3);
        assert_eq!(again.owners(), ["a", "b"]);
        let mine = again.of("a");
        assert_eq!(
            mine.iter().map(|e| e.saved.as_str()).collect::<Vec<_>>(),
            ["0a", "0c"]
        );

        // Paid once, gone for good; paying twice takes nothing more.
        assert_eq!(again.paid(&mine[0]), Ok(true));
        assert_eq!(again.paid(&mine[0]), Ok(false));
        let third = Owed::open(&dir);
        assert_eq!(third.len(), 2);
        assert_eq!(third.of("a"), [mine[1].clone()]);
        assert_eq!(third.of("b").len(), 1);
    }

    #[test]
    fn identical_stacks_are_paid_one_at_a_time() {
        let dir = store::scratch("owed-twins");
        let mut owed = Owed::open(&dir);
        owed.add(entry("a", "0a")).expect("written");
        owed.add(entry("a", "0a")).expect("written");
        let e = owed.of("a")[0].clone();
        assert_eq!(owed.paid(&e), Ok(true));
        assert_eq!(owed.of("a").len(), 1, "the other copy is still owed");
    }

    #[test]
    fn a_damaged_file_is_set_aside_not_overwritten_silently() {
        let dir = store::scratch("owed-damaged");
        std::fs::write(dir.join("owed.json"), b"{ not json").expect("written");
        let mut owed = Owed::open(&dir);
        assert_eq!(owed.len(), 0);
        assert!(
            dir.join("owed.json.broken").exists(),
            "the damaged copy is kept"
        );
        owed.add(entry("a", "0a")).expect("written");
        assert_eq!(Owed::open(&dir).len(), 1);
    }
}
