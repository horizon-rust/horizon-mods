//! What the mod knows while the server runs.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

use mod_api::ItemStack;
use serde::{Deserialize, Serialize};

use crate::game::{Game, Out, Role};
use crate::store;
use crate::vault::{Place, Saved, SavedSlots, Vault};

/// How far from the stand somebody still counts as being there.
pub const STAND: f64 = 64.0;

/// The arena and the kit, in `setup.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Setup {
    pub kit: SavedSlots,
    pub spawns: [Option<Place>; 2],
    pub spectator: Option<Place>,
    /// How far from the middle of the spawns a fighter may go.
    pub radius: f64,
    /// A fighter below this height has lost (sumo).
    #[serde(default)]
    pub min_y: Option<i32>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            kit: Vec::new(),
            spawns: [None, None],
            spectator: None,
            radius: 40.0,
            min_y: None,
        }
    }
}

/// The distance on the ground.
pub fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0]).hypot(a[2] - b[2])
}

impl Setup {
    /// Whether matches can be fought, or what is missing.
    pub fn ready(&self) -> Result<(), String> {
        let command = if self.kit.is_empty() {
            "setkit"
        } else if self.spawns[0].is_none() {
            "setspawn 1"
        } else if self.spawns[1].is_none() {
            "setspawn 2"
        } else if self.spectator.is_none() {
            "setspectator"
        } else {
            return match &self.spawns {
                [Some(a), Some(b)] if a.dimension != b.dimension => {
                    Err("The two spawns are in different dimensions.".into())
                }
                [Some(a), _] if !self.in_arena(a.pos, 0.0) => {
                    Err("The spawns are further apart than /tournament setradius allows.".into())
                }
                [Some(a), Some(b)] if self.is_too_low(a.pos) || self.is_too_low(b.pos) => {
                    Err("A spawn is below the height /tournament setminy allows.".into())
                }
                _ => Ok(()),
            };
        };
        Err(format!("First set the arena up: /tournament {command}"))
    }

    pub fn distance_to_middle(&self, pos: [f64; 3]) -> f64 {
        let [Some(a), Some(b)] = &self.spawns else {
            return 0.0;
        };
        let middle = [0, 1, 2].map(|i| (a.pos[i] + b.pos[i]) / 2.0);
        distance(pos, middle)
    }

    /// Whether a fighter there has fallen off.
    pub fn is_too_low(&self, pos: [f64; 3]) -> bool {
        self.min_y.is_some_and(|y| pos[1] < y.into())
    }

    pub fn in_arena(&self, pos: [f64; 3], slack: f64) -> bool {
        self.distance_to_middle(pos) <= self.radius + slack
    }

    pub fn lines(&self) -> Vec<String> {
        let show = |name: &str, place: &Option<Place>| match place {
            Some(p) => {
                let [x, y, z] = p.pos;
                format!("&7{name}: &f{x:.1} {y:.1} {z:.1} &8({})", p.dimension)
            }
            None => format!("&7{name}: &cnot set"),
        };
        vec![
            format!("&7Kit: &f{} stacks", self.kit.len()),
            show("Spawn 1", &self.spawns[0]),
            show("Spawn 2", &self.spawns[1]),
            show("Stand", &self.spectator),
            format!("&7Radius: &f{} blocks", self.radius),
            match self.min_y {
                Some(y) => format!("&7Lowest height: &f{y}"),
                None => "&7Lowest height: &fnone".into(),
            },
        ]
    }
}

/// Something to do to a player, by the part of the world that runs them.
#[derive(Debug)]
pub enum Job {
    /// Into the arena with the kit.
    Enter,
    /// Out of the fight, to the stand.
    Bench,
    /// Their own things back, and home.
    Release,
    /// They joined with things saved: see the vault.
    Joined,
    /// They tossed this.
    Give(ItemStack),
    Go(Place),
    /// Home, tried until this tick.
    Home(Place, u64),
    /// Their things are back, but the vault couldn't note it.
    Record(Saved),
    /// Their inventory becomes the kit.
    SetKit,
}

/// A player whose own things are in the vault.
pub struct Inside {
    pub entity: u32,
    /// Not checked for having left the arena before this tick: a teleport is on its way.
    pub settled_at: u64,
}

pub struct State {
    dir: PathBuf,
    pub vault: Vault,
    pub setup: Setup,
    /// Why setup.json can't be read. No tournament then, but saved things still go back.
    broken: Option<String>,
    pub game: Game,
    pub outbox: Vec<Out>,
    pub jobs: Vec<(u128, Job)>,
    /// Being handed a tossed stack back: what doesn't fit isn't returned again.
    pub giving: HashSet<u128>,
    /// Whose jobs wait until this tick: the disk refused one.
    pub retry_at: HashMap<u128, u64>,
    pub inside: HashMap<u128, Inside>,
    /// Left the server while inside: what a combat log makes them drop isn't theirs.
    pub away: HashSet<u128>,
    /// Where `/tournament spectate` takes them back to.
    pub watching: HashMap<u128, Place>,
    /// The tick each entity last hit or was hit by another.
    pub last_hit: HashMap<u32, u64>,
}

impl State {
    pub fn load(dir: PathBuf) -> Self {
        let (setup, broken) = match store::read_json::<Setup>(&dir.join("setup.json")) {
            Ok(setup) => (setup.unwrap_or_default(), None),
            Err(e) => (Setup::default(), Some(e)),
        };
        if let Some(e) = &broken {
            eprintln!(
                "[tournament] no tournaments until this is fixed and the server restarted: {e}"
            );
        }
        Self {
            vault: Vault::new(&dir),
            setup,
            broken,
            dir,
            game: Game::default(),
            outbox: Vec::new(),
            jobs: Vec::new(),
            giving: HashSet::new(),
            retry_at: HashMap::new(),
            inside: HashMap::new(),
            away: HashSet::new(),
            watching: HashMap::new(),
            last_hit: HashMap::new(),
        }
    }

    fn check_setup(&self) -> Result<(), String> {
        match &self.broken {
            Some(_) => Err("setup.json can't be read: see the server log".into()),
            None => Ok(()),
        }
    }

    /// Whether a tournament can be held.
    pub fn ready(&self) -> Result<(), String> {
        self.check_setup()?;
        self.setup.ready()
    }

    pub fn change_setup(&mut self, change: impl FnOnce(&mut Setup)) -> Result<(), String> {
        self.check_setup()?;
        let mut setup = self.setup.clone();
        change(&mut setup);
        store::write_json(&self.dir.join("setup.json"), &setup)?;
        self.setup = setup;
        Ok(())
    }

    pub fn is_inside(&self, uuid: u128) -> bool {
        self.inside.contains_key(&uuid)
    }

    /// The role of a player who is inside.
    pub fn role(&self, uuid: u128) -> Option<Role> {
        self.is_inside(uuid)
            .then(|| self.game.role(uuid).unwrap_or(Role::Done))
    }

    pub fn by_entity(&self, entity: u32) -> Option<u128> {
        self.inside
            .iter()
            .find(|(_, i)| i.entity == entity)
            .map(|(u, _)| *u)
    }

    /// Whether a hit on `victim` by `attacker` (0 for none) does nothing. Fighters are hurt by their
    /// opponent and by what has no owner; nobody outside is hurt by a fighter.
    pub fn harmless(&self, victim: u32, attacker: u32) -> bool {
        let hits = self.by_entity(attacker);
        let Some(uuid) = self.by_entity(victim) else {
            return hits.is_some();
        };
        self.role(uuid) != Some(Role::Fighting)
            || !(attacker == 0
                || attacker == victim
                || hits.is_some_and(|by| self.game.are_opponents(uuid, by)))
    }
}

/// None until a dedicated server starts.
static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Runs `f` on the state. Never call the host inside: a host call may run another of this mod's
/// hooks, which takes the state too.
pub fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .map(f)
}

pub fn set(state: Option<State>) {
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = state;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(x: f64) -> Place {
        Place {
            dimension: "minecraft:overworld".into(),
            pos: [x, 64.0, 0.0],
            rotation: [0.0; 2],
        }
    }

    #[test]
    fn an_arena_is_ready_once_everything_is_set_and_the_spawns_are_inside_it() {
        let mut setup = Setup {
            kit: vec![(0, "00".into())],
            ..Setup::default()
        };
        assert_eq!(
            setup.ready().unwrap_err(),
            "First set the arena up: /tournament setspawn 1"
        );
        setup.spawns = [Some(place(0.0)), Some(place(30.0))];
        assert!(setup.ready().is_err(), "no stand");
        setup.spectator = Some(place(50.0));
        assert_eq!(setup.ready(), Ok(()));
        setup.radius = 10.0;
        assert!(setup.ready().is_err());
        setup.radius = 40.0;
        setup.min_y = Some(65);
        assert!(
            setup.ready().is_err(),
            "fighters would lose where they start"
        );
        setup.min_y = Some(64);
        assert_eq!(setup.ready(), Ok(()));
        setup.spawns[1].as_mut().unwrap().dimension = "minecraft:the_end".into();
        assert!(setup.ready().is_err());
    }

    #[test]
    fn only_the_opponent_and_ownerless_damage_hurt_a_fighter() {
        let mut state = State::load(PathBuf::from("/nonexistent/tournament"));
        let game = &mut state.game;
        game.open().unwrap();
        game.join(1, "A").unwrap();
        game.join(2, "B").unwrap();
        game.start(&[1, 2]).unwrap();
        while game.side(1).is_none() {
            game.tick(|_| true);
        }
        for uuid in [1, 2] {
            game.entered(uuid, true);
        }
        for (uuid, entity) in [(1, 11), (2, 12)] {
            let inside = Inside {
                entity,
                settled_at: 0,
            };
            state.inside.insert(uuid, inside);
        }
        assert!(state.harmless(11, 12), "frozen");
        while state.role(1) != Some(Role::Fighting) {
            state.game.tick(|_| true);
        }
        assert!(!state.harmless(11, 12) && !state.harmless(12, 11));
        assert!(!state.harmless(11, 0), "fall damage");
        assert!(!state.harmless(11, 11), "their own arrow");
        assert!(state.harmless(11, 99), "an outsider's hit");
        assert!(state.harmless(99, 11), "a hit on an outsider");
        assert!(!state.harmless(98, 99), "nobody of ours");
        state.game.cancel().unwrap();
        assert!(state.harmless(11, 12), "over");
    }

    #[test]
    fn a_damaged_setup_stops_tournaments_but_not_returns() {
        let dir = std::env::temp_dir().join(format!("tournament-{}-setup", std::process::id()));
        std::fs::create_dir_all(dir.join("players")).unwrap();
        std::fs::write(dir.join("setup.json"), "{").unwrap();
        std::fs::write(dir.join("players").join(format!("{:032x}.json", 1)), "{}").unwrap();
        let mut state = State::load(dir.clone());
        assert!(state.ready().is_err() && state.vault.has(1));
        assert!(state.change_setup(|s| s.radius = 5.0).is_err());
        let kept = std::fs::read_to_string(dir.join("setup.json")).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(kept, "{", "never written over");
    }
}
