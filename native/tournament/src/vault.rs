//! A fighter's own things, in `players/<uuid>.json` from before the kit until they have them back.
//!
//! The game saves players and the mod its file at different moments, so after a crash the player's
//! own file decides. While their things are here the player carries a marker, saved with them: a
//! player who joins with it holds the kit and gets their things back; one without it was saved
//! before the kit or after the return, and keeps what they have. So the file stays until a join
//! has seen the player without the marker.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::store;

/// Main inventory 0..36, armour 36..40 (feet first), off hand 40.
pub const SLOTS: usize = 41;

/// The filled slots: (slot, the stack's network NBT in hex).
pub type SavedSlots = Vec<(u32, String)>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub dimension: String,
    pub pos: [f64; 3],
    /// Yaw and pitch.
    pub rotation: [f32; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub id: String,
    pub duration: i32,
    pub amplifier: i32,
    pub ambient: bool,
    pub visible: bool,
    pub show_icon: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub name: String,
    /// Given back; kept until a join has seen the player's own file.
    pub returned: bool,
    pub slots: SavedSlots,
    pub place: Place,
    pub health: f32,
    pub food: i32,
    pub saturation: f32,
    pub exhaustion: f32,
    pub xp_level: i32,
    pub xp_progress: f32,
    pub effects: Vec<Effect>,
    /// 0 survival, 1 creative, 2 adventure, 3 spectator.
    pub game_mode: u8,
}

#[derive(Clone)]
pub struct Vault {
    dir: PathBuf,
}

impl Vault {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.join("players"),
        }
    }

    pub fn path(&self, uuid: u128) -> PathBuf {
        self.dir.join(format!("{uuid:032x}.json"))
    }

    pub fn load(&self, uuid: u128) -> Result<Option<Saved>, String> {
        store::read_json(&self.path(uuid))
    }

    /// Whether a join has to look at this player. A folder that can't be read counts.
    pub fn has(&self, uuid: u128) -> bool {
        self.path(uuid).try_exists().unwrap_or(true)
    }

    /// An error while things not given back yet are here: those are never written over.
    pub fn may_save(&self, uuid: u128) -> Result<(), String> {
        match self.load(uuid)? {
            Some(old) if !old.returned => {
                Err("their own things are still saved from before".into())
            }
            _ => Ok(()),
        }
    }

    /// On an error the file from the match before may still be here, and has to stay: the player's
    /// own file can be from when they held that match's kit.
    pub fn save(&self, uuid: u128, saved: &Saved) -> Result<(), String> {
        self.may_save(uuid)?;
        store::write_json(&self.path(uuid), saved)
    }

    pub fn returned(&self, uuid: u128, mut saved: Saved) -> Result<(), String> {
        saved.returned = true;
        store::write_json(&self.path(uuid), &saved)
    }

    /// What a joining player gets back, or None when their own file is the right one.
    pub fn joined(&self, uuid: u128, marked: bool) -> Result<Option<Saved>, String> {
        let Some(saved) = self.load(uuid)? else {
            return match marked {
                true => Err(format!("{} is missing", self.path(uuid).display())),
                false => Ok(None),
            };
        };
        if marked {
            return Ok(Some(saved));
        }
        let path = self.path(uuid);
        let result = if saved.returned {
            std::fs::remove_file(&path)
        } else {
            // From before the kit. A copy stays, in case staff have to look.
            std::fs::rename(&path, path.with_extension("unused.json"))
        };
        result.map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(None)
    }

    /// Notes stacks that no longer read (an item gone from the game) beside the file.
    pub fn set_aside(&self, uuid: u128, slots: &SavedSlots) -> Result<(), String> {
        let path = self.path(uuid).with_extension("unreadable.json");
        let mut all: SavedSlots = store::read_json(&path)?.unwrap_or_default();
        // A return that is tried again brings the same ones.
        let new: SavedSlots = slots.iter().filter(|s| !all.contains(s)).cloned().collect();
        if new.is_empty() {
            return Ok(());
        }
        all.extend(new);
        store::write_json(&path, &all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn vault(name: &str) -> (Dir, Vault) {
        let dir = std::env::temp_dir().join(format!("tournament-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let vault = Vault::new(&dir);
        (Dir(dir), vault)
    }

    fn things(item: &str) -> Saved {
        Saved {
            name: "A".into(),
            returned: false,
            slots: vec![(3, item.into())],
            place: Place {
                dimension: "minecraft:the_nether".into(),
                pos: [1.5, 64.0, -3.25],
                rotation: [90.0, 10.0],
            },
            health: 13.0,
            food: 17,
            saturation: 2.5,
            exhaustion: 0.5,
            xp_level: 30,
            xp_progress: 0.25,
            effects: Vec::new(),
            game_mode: 0,
        }
    }

    #[test]
    fn a_crash_while_fighting_gives_the_saved_things_back() {
        let (_dir, vault) = vault("fighting");
        vault.save(1, &things("a")).unwrap();
        assert_eq!(vault.joined(1, true).unwrap(), Some(things("a")));
        assert!(vault.has(1), "kept until the return has been saved");
    }

    #[test]
    fn a_player_saved_before_the_kit_keeps_what_they_have() {
        let (_dir, vault) = vault("before");
        vault.save(1, &things("a")).unwrap();
        assert_eq!(vault.joined(1, false).unwrap(), None);
        assert!(!vault.has(1));
        vault.save(1, &things("b")).expect("they can fight again");
    }

    #[test]
    fn a_crash_after_the_return_but_before_the_players_save_returns_them_again() {
        let (_dir, vault) = vault("after");
        vault.save(1, &things("a")).unwrap();
        vault.returned(1, things("a")).unwrap();
        let again = vault.joined(1, true).unwrap().expect("returned again");
        assert_eq!(again.slots, things("a").slots);
        assert_eq!(vault.joined(1, false).unwrap(), None);
        assert!(!vault.has(1), "no longer needed");
    }

    #[test]
    fn unreadable_stacks_are_noted_once_however_often_the_return_is_tried() {
        let (_dir, vault) = vault("aside");
        let slots: SavedSlots = vec![(3, "gone".into())];
        vault.set_aside(1, &slots).unwrap();
        vault.set_aside(1, &slots).unwrap();
        let path = vault.path(1).with_extension("unreadable.json");
        assert_eq!(store::read_json::<SavedSlots>(&path), Ok(Some(slots)));
    }

    #[test]
    fn things_not_returned_are_never_overwritten() {
        let (_dir, vault) = vault("overwrite");
        vault.save(1, &things("a")).unwrap();
        assert!(vault.save(1, &things("kit")).is_err());
        assert_eq!(vault.load(1).unwrap(), Some(things("a")));
        vault.returned(1, things("a")).unwrap();
        vault.save(1, &things("b")).unwrap();
        assert_eq!(vault.load(1).unwrap(), Some(things("b")));
    }

    #[test]
    fn a_failed_second_entry_keeps_the_first_ones_things() {
        let (_dir, vault) = vault("second");
        vault.save(1, &things("a")).unwrap();
        vault.returned(1, things("a")).unwrap();
        std::fs::create_dir(vault.path(1).with_extension("json.tmp")).unwrap();
        assert!(vault.save(1, &things("b")).is_err());
        let back = vault.joined(1, true).unwrap().expect("still there");
        assert_eq!(back.slots, things("a").slots);
    }

    #[test]
    fn a_player_with_the_kit_but_no_file_is_an_error() {
        let (_dir, vault) = vault("missing");
        assert!(vault.joined(1, true).is_err());
        assert_eq!(vault.joined(1, false), Ok(None));
    }

    #[test]
    fn a_damaged_file_is_an_error_and_stays() {
        let (_dir, vault) = vault("damaged");
        vault.save(1, &things("a")).unwrap();
        std::fs::write(vault.path(1), "{").unwrap();
        assert!(vault.joined(1, false).is_err() && vault.save(1, &things("b")).is_err());
        assert!(vault.has(1));
    }
}
