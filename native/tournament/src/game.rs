//! The tournament's rules, with no game in them: who fights when, who is held, and what the glue
//! has to do about it ([`Out`]). Time is counted in server ticks.

use std::collections::{BTreeMap, BTreeSet};

use crate::bracket::Bracket;

pub const MAX_PLAYERS: usize = 64;
const SECOND: u64 = 20;
/// How long a called fighter has to be standing in the arena (they may be on the death screen).
const GATHER: u64 = 30 * SECOND;
const COUNTDOWN: u64 = 5 * SECOND;
const BREAK: u64 = 10 * SECOND;
/// The SMP's combat log tags a player for 20 seconds after a hit and kills them if they log out.
/// Own items go back only once that has run out, so that death can't drop them.
pub const COOLDOWN: u64 = 21 * SECOND;

/// What a held player may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// In the arena, waiting for the countdown: can't move or be hurt.
    Frozen,
    Fighting,
    /// Out of the fight, waiting for their own items: can't be hurt.
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    All(String),
    /// The announcement that links to `/tournament join`.
    Open,
    /// A line above the hotbar.
    Bar(u128, String),
    /// Put the player at their spawn with the kit, their own things saved away.
    Enter(u128),
    /// Take the kit and put the player at the spectator spot.
    Bench(u128),
    /// Give the player their own things back and send them home.
    Release(u128),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Gathering { until: u64 },
    Countdown { until: u64 },
    Live,
}

#[derive(Clone, Debug)]
struct Fight {
    round: usize,
    index: usize,
    players: [u128; 2],
    ready: [bool; 2],
    wins: [u8; 2],
    /// Games to win: 1, or 2 in the final.
    need: u8,
    stage: Stage,
}

#[derive(Clone, Debug, Default)]
enum Phase {
    #[default]
    Idle,
    Signup,
    Running(Bracket),
}

#[derive(Default)]
pub struct Game {
    phase: Phase,
    names: BTreeMap<u128, String>,
    withdrawn: BTreeSet<u128>,
    fight: Option<Fight>,
    now: u64,
    next_at: u64,
    held: BTreeMap<u128, Role>,
    cooling: BTreeMap<u128, u64>,
}

type Answer = Result<Vec<Out>, &'static str>;

impl Game {
    pub fn name(&self, uuid: u128) -> &str {
        self.names.get(&uuid).map_or("?", String::as_str)
    }

    pub fn role(&self, uuid: u128) -> Option<Role> {
        self.held.get(&uuid).copied()
    }

    /// Ticks since the server started.
    pub fn now(&self) -> u64 {
        self.now
    }

    /// Which spawn a player of the current match has.
    pub fn side(&self, uuid: u128) -> Option<usize> {
        self.fight.as_ref()?.players.iter().position(|&p| p == uuid)
    }

    pub fn are_opponents(&self, a: u128, b: u128) -> bool {
        a != b && self.side(a).is_some() && self.side(b).is_some()
    }

    pub fn is_idle(&self) -> bool {
        matches!(self.phase, Phase::Idle)
    }

    pub fn open(&mut self) -> Answer {
        if !self.is_idle() {
            return Err("A tournament is already open or running.");
        }
        self.names.clear();
        self.withdrawn.clear();
        self.phase = Phase::Signup;
        Ok(vec![Out::Open])
    }

    pub fn join(&mut self, uuid: u128, name: &str) -> Answer {
        match self.phase {
            Phase::Idle => return Err("No tournament is open."),
            Phase::Running(_) => return Err("The tournament has already started."),
            Phase::Signup => {}
        }
        if self.names.contains_key(&uuid) {
            return Err("You have already joined.");
        }
        if self.names.len() >= MAX_PLAYERS {
            return Err("The tournament is full.");
        }
        self.names.insert(uuid, name.to_owned());
        Ok(vec![Out::All(format!(
            "&e{name} &7joined the tournament &8({}/{MAX_PLAYERS})",
            self.names.len()
        ))])
    }

    /// `/tournament leave`: off the list, or out of the running tournament.
    pub fn leave(&mut self, uuid: u128) -> Answer {
        if !self.names.contains_key(&uuid) {
            return Err("You aren't in the tournament.");
        }
        match &self.phase {
            Phase::Idle => return Err("No tournament is open."),
            Phase::Signup => {
                let name = self.names.remove(&uuid).unwrap_or_default();
                return Ok(vec![Out::All(format!("&e{name} &7left the tournament."))]);
            }
            Phase::Running(_) => {}
        }
        if !self.withdrawn.insert(uuid) {
            return Err("You have already withdrawn.");
        }
        let mut out = vec![Out::All(format!(
            "&e{} &7withdrew from the tournament.",
            self.name(uuid)
        ))];
        self.lose(uuid, &mut out);
        Ok(out)
    }

    pub fn entrants(&self) -> Vec<u128> {
        self.names.keys().copied().collect()
    }

    /// Starts with the players in `order`, the seeding.
    pub fn start(&mut self, order: &[u128]) -> Answer {
        match self.phase {
            Phase::Idle => return Err("No tournament is open: /tournament open first."),
            Phase::Running(_) => return Err("The tournament has already started."),
            Phase::Signup => {}
        }
        if order.len() < 2 {
            return Err("At least 2 players have to join first.");
        }
        self.phase = Phase::Running(Bracket::new(order));
        self.next_at = self.now + BREAK;
        Ok(vec![Out::All(format!(
            "&6The tournament starts with {} players! &7See &e/tournament bracket",
            order.len()
        ))])
    }

    pub fn cancel(&mut self) -> Answer {
        if self.is_idle() {
            return Err("No tournament is open.");
        }
        let mut out = vec![Out::All("&cThe tournament was cancelled.".into())];
        if let Some(fight) = self.fight.take() {
            self.bench(fight.players, &mut out);
        }
        self.phase = Phase::Idle;
        Ok(out)
    }

    /// Staff decide the current match.
    pub fn force_win(&mut self, name: &str) -> Answer {
        let Some(fight) = &self.fight else {
            return Err("No match is being fought.");
        };
        let winner = fight
            .players
            .into_iter()
            .find(|&p| self.name(p).eq_ignore_ascii_case(name))
            .ok_or("That player isn't in the current match.")?;
        let mut out = Vec::new();
        self.end_match(Some(winner), &mut out);
        Ok(out)
    }

    /// The glue has put a called fighter in the arena, or can't.
    pub fn entered(&mut self, uuid: u128, ok: bool) -> Vec<Out> {
        let mut out = Vec::new();
        if ok {
            if let (Some(side), Some(fight)) = (self.side(uuid), &mut self.fight) {
                fight.ready[side] = true;
            }
        } else {
            self.lose(uuid, &mut out);
        }
        out
    }

    /// A fighter's health ran out.
    pub fn defeated(&mut self, loser: u128) -> Vec<Out> {
        let mut out = Vec::new();
        let Some(side) = self.side(loser) else {
            return out;
        };
        let now = self.now;
        let Some(fight) = &mut self.fight else {
            return out;
        };
        if fight.stage != Stage::Live {
            return out;
        }
        let winner = fight.players[1 - side];
        fight.wins[1 - side] += 1;
        if fight.wins[1 - side] >= fight.need {
            self.end_match(Some(winner), &mut out);
            return out;
        }
        // The final's next game: both start over with a fresh kit.
        let (players, wins) = (fight.players, fight.wins);
        fight.ready = [false; 2];
        fight.stage = Stage::Gathering {
            until: now + GATHER,
        };
        for p in players {
            self.held.insert(p, Role::Frozen);
            out.push(Out::Enter(p));
        }
        out.push(Out::All(format!(
            "&e{} &7wins the game. &6{} {} - {} {}",
            self.name(winner),
            self.name(players[0]),
            wins[0],
            wins[1],
            self.name(players[1])
        )));
        out
    }

    /// A player is leaving the server: a loss if it is their match. Their own things wait for
    /// their next join.
    pub fn left(&mut self, uuid: u128) -> Vec<Out> {
        let mut out = Vec::new();
        self.lose(uuid, &mut out);
        self.free(uuid);
        out.retain(|o| *o != Out::Bench(uuid));
        out
    }

    /// The player has their own things again.
    pub fn free(&mut self, uuid: u128) {
        self.held.remove(&uuid);
        self.cooling.remove(&uuid);
    }

    /// Lets go of a player whose own things are back, unless a later match has called them.
    pub fn release(&mut self, uuid: u128) {
        if self.role(uuid) == Some(Role::Done) {
            self.free(uuid);
        }
    }

    /// Keeps a player's hands off the world until [`Game::free`] (a join with items to restore).
    pub fn hold(&mut self, uuid: u128) {
        self.held.insert(uuid, Role::Done);
    }

    /// The match is lost by `uuid`, if it is theirs.
    fn lose(&mut self, uuid: u128, out: &mut Vec<Out>) {
        if let (Some(side), Some(fight)) = (self.side(uuid), &self.fight) {
            let winner = fight.players[1 - side];
            self.end_match(Some(winner), out);
        }
    }

    fn bench(&mut self, players: [u128; 2], out: &mut Vec<Out>) {
        for p in players {
            // Whoever left the server isn't held any more.
            if let Some(role) = self.held.get_mut(&p) {
                *role = Role::Done;
                self.cooling.insert(p, self.now + COOLDOWN);
                out.push(Out::Bench(p));
            }
        }
    }

    fn end_match(&mut self, winner: Option<u128>, out: &mut Vec<Out>) {
        let Some(fight) = self.fight.take() else {
            return;
        };
        match winner {
            Some(winner) => {
                let loser = fight.players[usize::from(fight.players[0] == winner)];
                out.push(Out::All(format!(
                    "&a{} &7beat &c{}&7.",
                    self.name(winner),
                    self.name(loser)
                )));
            }
            None => out.push(Out::All(format!(
                "&7Neither &e{} &7nor &e{} &7turned up.",
                self.name(fight.players[0]),
                self.name(fight.players[1])
            ))),
        }
        self.bench(fight.players, out);
        self.settle(fight.round, fight.index, winner, out);
    }

    fn settle(&mut self, round: usize, index: usize, winner: Option<u128>, out: &mut Vec<Out>) {
        let Phase::Running(bracket) = &mut self.phase else {
            return;
        };
        bracket.settle(round, index, winner);
        self.next_at = self.now + BREAK;
        if bracket.next().is_some() {
            return;
        }
        let line = match bracket.champion() {
            Some(champion) => {
                out.push(Out::Bar(champion, "&6Champion!".into()));
                format!("&6&e{} &6wins the tournament!", self.name(champion))
            }
            None => "&7The tournament ended without a winner.".into(),
        };
        out.push(Out::All(line));
        self.phase = Phase::Idle;
    }

    /// One server tick. `online` says who can be called.
    pub fn tick(&mut self, online: impl Fn(u128) -> bool) -> Vec<Out> {
        self.now += 1;
        let now = self.now;
        let mut out = Vec::new();
        let due: Vec<u128> = self
            .cooling
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(u, _)| *u)
            .collect();
        for uuid in due {
            self.cooling.remove(&uuid);
            out.push(Out::Release(uuid));
        }
        let Some(fight) = &mut self.fight else {
            if now >= self.next_at {
                self.call(online, &mut out);
            }
            return out;
        };
        let players = fight.players;
        match fight.stage {
            Stage::Gathering { until } => {
                if fight.ready == [true; 2] {
                    fight.stage = Stage::Countdown {
                        until: now + COUNTDOWN,
                    };
                } else if now >= until {
                    let winner = match fight.ready {
                        [true, false] => Some(players[0]),
                        [false, true] => Some(players[1]),
                        _ => None,
                    };
                    self.end_match(winner, &mut out);
                }
            }
            Stage::Countdown { until } if now >= until => {
                fight.stage = Stage::Live;
                for p in players {
                    self.held.insert(p, Role::Fighting);
                    out.push(Out::Bar(p, "&cFight!".into()));
                }
            }
            Stage::Countdown { until } if (until - now).is_multiple_of(SECOND) => {
                let line = format!("&e{}", (until - now) / SECOND);
                out.extend(players.map(|p| Out::Bar(p, line.clone())));
            }
            Stage::Countdown { .. } | Stage::Live => {}
        }
        out
    }

    /// Calls the next match. Whoever isn't there has lost.
    fn call(&mut self, online: impl Fn(u128) -> bool, out: &mut Vec<Out>) {
        let Phase::Running(bracket) = &self.phase else {
            return;
        };
        let Some((round, index, players)) = bracket.next() else {
            return;
        };
        let need = if bracket.is_final(round) { 2 } else { 1 };
        let title = bracket.round_name(round);
        let here = players.map(|p| online(p) && !self.withdrawn.contains(&p));
        let [a, b] = players.map(|p| self.name(p).to_owned());
        out.push(Out::All(format!("&6{title}: &e{a} &7vs &e{b}")));
        if here != [true; 2] {
            let winner = players.into_iter().zip(here).find(|x| x.1).map(|x| x.0);
            out.push(Out::All(match winner {
                Some(w) => format!("&a{} &7goes through: no opponent.", self.name(w)),
                None => "&7Neither of them is here.".into(),
            }));
            self.settle(round, index, winner, out);
            return;
        }
        self.fight = Some(Fight {
            round,
            index,
            players,
            ready: [false; 2],
            wins: [0; 2],
            need,
            stage: Stage::Gathering {
                until: self.now + GATHER,
            },
        });
        for p in players {
            self.held.insert(p, Role::Frozen);
            self.cooling.remove(&p);
            out.push(Out::Enter(p));
        }
    }

    pub fn bracket_lines(&self) -> Vec<String> {
        let bracket = match &self.phase {
            Phase::Idle => return vec!["&7No tournament is open.".into()],
            Phase::Signup => {
                let names: Vec<&str> = self.names.values().map(String::as_str).collect();
                return vec![format!(
                    "&6Joined &7({}/{MAX_PLAYERS}): &f{}",
                    names.len(),
                    names.join(", ")
                )];
            }
            Phase::Running(bracket) => bracket,
        };
        let mut lines = Vec::new();
        for (r, round) in bracket.rounds.iter().enumerate() {
            lines.push(format!("&6{}", bracket.round_name(r)));
            for m in round {
                let show = |p: Option<u128>| match p {
                    Some(p) if m.winner == Some(p) => format!("&a{}", self.name(p)),
                    Some(p) if m.done => format!("&8{}", self.name(p)),
                    Some(p) => format!("&f{}", self.name(p)),
                    None if r == 0 || m.done => "&8bye".into(),
                    None => "&8?".into(),
                };
                let [a, b] = m.players.map(show);
                lines.push(format!("  {a} &7vs {b}"));
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running(players: u128) -> Game {
        let mut game = Game::default();
        game.open().unwrap();
        for p in 1..=players {
            game.join(p, &format!("P{p}")).unwrap();
        }
        let order = game.entrants();
        game.start(&order).unwrap();
        game
    }

    /// Ticks until `want` shows up in what comes out, answering every `Enter`.
    fn until(game: &mut Game, want: impl Fn(&Out) -> bool) -> Vec<Out> {
        let mut all = Vec::new();
        for _ in 0..2000 {
            let out = game.tick(|_| true);
            for o in &out {
                if let Out::Enter(p) = o {
                    game.entered(*p, true);
                }
            }
            let found = out.iter().any(&want);
            all.extend(out);
            if found {
                return all;
            }
        }
        panic!("never came: {all:?}");
    }

    fn fight(game: &mut Game) -> [u128; 2] {
        until(game, |o| matches!(o, Out::Bar(_, t) if t == "&cFight!"));
        game.fight.as_ref().unwrap().players
    }

    #[test]
    fn the_final_takes_two_wins_and_other_matches_one() {
        let mut game = running(3);
        let [a, b] = fight(&mut game);
        assert!(game.are_opponents(a, b));
        game.defeated(a);
        assert_eq!(game.side(b), None, "one win ends a semi-final");
        let [a, b] = fight(&mut game);
        let again = game.defeated(a);
        assert!(again.contains(&Out::Enter(a)) && again.contains(&Out::Enter(b)));
        assert_eq!(game.role(a), Some(Role::Frozen));
        assert!(game.defeated(a).is_empty(), "no loss before the next game");
        for p in [a, b] {
            game.entered(p, true);
        }
        fight(&mut game);
        let end = game.defeated(a);
        assert!(end.contains(&Out::Bar(b, "&6Champion!".into())));
        assert!(game.is_idle());
    }

    #[test]
    fn a_player_who_is_offline_when_called_loses() {
        let mut game = running(2);
        let mut out = Vec::new();
        while !game.is_idle() {
            out.extend(game.tick(|p| p == 2));
        }
        assert!(out.contains(&Out::Bar(2, "&6Champion!".into())));
        assert!(!out.iter().any(|o| matches!(o, Out::Enter(_))));
    }

    #[test]
    fn leaving_the_server_mid_fight_loses_at_once_and_frees_the_leaver() {
        let mut game = running(2);
        let [a, b] = fight(&mut game);
        let out = game.left(a);
        assert!(out.contains(&Out::Bar(b, "&6Champion!".into())));
        assert!(out.contains(&Out::Bench(b)) && !out.contains(&Out::Bench(a)));
        assert_eq!((game.role(a), game.role(b)), (None, Some(Role::Done)));
    }

    #[test]
    fn own_items_come_back_only_after_the_combat_log_has_let_go() {
        let mut game = running(2);
        let [a, _] = fight(&mut game);
        game.cancel().unwrap();
        for _ in 1..COOLDOWN {
            assert_eq!(game.tick(|_| true), []);
        }
        assert!(game.tick(|_| true).contains(&Out::Release(a)));
        assert_eq!(
            game.role(a),
            Some(Role::Done),
            "held until the items are back"
        );
        game.free(a);
        assert_eq!(game.role(a), None);
    }

    #[test]
    fn a_fighter_who_never_reaches_the_arena_loses() {
        let mut game = running(2);
        let mut out = Vec::new();
        while !game.is_idle() {
            let step = game.tick(|_| true);
            if step.contains(&Out::Enter(1)) {
                game.entered(1, true);
            }
            out.extend(step);
        }
        assert!(out.contains(&Out::Bar(1, "&6Champion!".into())));
    }

    #[test]
    fn a_late_release_leaves_the_role_of_the_next_match() {
        let mut game = running(2);
        let [a, _] = fight(&mut game);
        game.release(a);
        assert_eq!(game.role(a), Some(Role::Fighting));
        game.cancel().unwrap();
        game.release(a);
        assert_eq!(game.role(a), None);
    }

    #[test]
    fn a_withdrawn_player_is_never_called() {
        let mut game = running(4);
        game.leave(4).unwrap();
        let mut out = Vec::new();
        while !game.is_idle() {
            let step = game.tick(|_| true);
            for o in &step {
                if let Out::Enter(p) = o {
                    game.entered(*p, true);
                }
            }
            if let Some(f) = &game.fight
                && f.stage == Stage::Live
            {
                let loser = f.players[0];
                out.extend(game.defeated(loser));
            }
            out.extend(step);
        }
        assert!(!out.contains(&Out::Enter(4)));
    }

    #[test]
    fn signing_up_is_once_each_and_only_before_the_start() {
        let mut game = Game::default();
        assert!(game.join(1, "A").is_err());
        game.open().unwrap();
        assert!(game.open().is_err());
        game.join(1, "A").unwrap();
        assert!(game.join(1, "A").is_err());
        assert!(game.start(&[1]).is_err(), "one player is no tournament");
        for p in 2..=MAX_PLAYERS as u128 {
            game.join(p, "X").unwrap();
        }
        assert!(game.join(99, "Late").is_err(), "full");
        game.start(&game.entrants()).unwrap();
        assert!(game.join(99, "Late").is_err());
    }
}
