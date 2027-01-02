//! `/tournament …`

use std::hash::BuildHasher;

use mod_api::{
    Command, CommandArgumentValue, CommandInvocation, CommandSource, NodeCommand, ServerHost,
};

use crate::fighter;
use crate::state::{Job, State, with};
use crate::{messages, perm};

const USAGES: [(&str, &str, &str); 15] = [
    (perm::PLAY, "tournament", ""),
    (perm::PLAY, "tournament join", "join the open tournament"),
    (
        perm::PLAY,
        "tournament leave",
        "leave it (a loss, once it runs)",
    ),
    (perm::PLAY, "tournament bracket", "who fights whom"),
    (
        perm::PLAY,
        "tournament spectate",
        "go to the stand, and back",
    ),
    (perm::ADMIN, "tournament open", "let players join"),
    (perm::ADMIN, "tournament start", "start with who has joined"),
    (perm::ADMIN, "tournament cancel", "end it without a winner"),
    (
        perm::ADMIN,
        "tournament win <player:player_name>",
        "decide the current match",
    ),
    (
        perm::ADMIN,
        "tournament setkit",
        "your inventory becomes the kit",
    ),
    (
        perm::ADMIN,
        "tournament setspawn <side:integer>",
        "fighter 1 or 2 starts here",
    ),
    (perm::ADMIN, "tournament setspectator", "the stand is here"),
    (
        perm::ADMIN,
        "tournament setradius <blocks:integer>",
        "how far from the middle fighters may go",
    ),
    (
        perm::ADMIN,
        "tournament setminy <y:integer>",
        "falling below this height loses the game",
    ),
    (perm::ADMIN, "tournament setup", "what is set up"),
];

/// Ticks after a hit during which `/tournament spectate` is refused.
const COMBAT: u64 = crate::game::COOLDOWN;

pub fn usages(commands: &mut Vec<NodeCommand>) {
    for (node, usage, _) in USAGES {
        commands.push(Command::op(usage, perm::level(node)).with_node(&perm::node(node)));
    }
}

fn reply(host: &mut dyn ServerHost, line: &str) {
    let _ = host.commands().feedback(messages::text(line));
}

/// Runs one of the mod's commands; false when `inv` isn't one.
pub fn run(host: &mut dyn ServerHost, source: &CommandSource, inv: &CommandInvocation) -> bool {
    let literals: Vec<&str> = inv.literals.iter().map(String::as_str).collect();
    let what = match literals.as_slice() {
        ["tournament"] => "",
        ["tournament", what] => what,
        _ => return false,
    };
    let node = USAGES
        .iter()
        .find(|u| u.1.split(' ').nth(1).unwrap_or("") == what)
        .map_or(perm::ADMIN, |u| u.0);
    if !perm::allowed(host, source, node) {
        reply(host, "&cYou don't have permission to do that.");
        return true;
    }
    let player = match source {
        CommandSource::Player { player, .. } => Some(player.uuid()),
        _ => None,
    };
    match answer(host, source, player, what, inv) {
        Ok(lines) => lines.iter().for_each(|l| reply(host, l)),
        Err(line) => reply(host, &format!("&c{line}")),
    }
    true
}

fn answer(
    host: &mut dyn ServerHost,
    source: &CommandSource,
    player: Option<u128>,
    what: &str,
    inv: &CommandInvocation,
) -> Result<Vec<String>, String> {
    let you = || player.ok_or_else(|| "Only a player can do that.".to_owned());
    let number = |name| match inv.argument(name) {
        Some(CommandArgumentValue::Integer(n)) => Ok(*n),
        _ => Err("That isn't a number.".to_owned()),
    };
    // A change to the tournament; everyone hears of it from its announcements.
    let game = |f: &mut dyn FnMut(&mut State) -> Result<Vec<crate::game::Out>, String>| {
        state(|s| {
            let out = f(s)?;
            s.outbox.extend(out);
            Ok(Vec::new())
        })
    };
    match what {
        "" => {
            let staff = perm::allowed(host, source, perm::ADMIN);
            let mut lines = vec!["&6Tournament".to_owned()];
            for (node, usage, text) in &USAGES[1..] {
                if staff || *node == perm::PLAY {
                    let usage = usage.replace(":player_name", "").replace(":integer", "");
                    lines.push(format!("&e/{usage} &7{text}"));
                }
            }
            Ok(lines)
        }
        "join" => {
            let uuid = you()?;
            let name = host
                .player(uuid)
                .and_then(|p| p.name(host))
                .ok_or("You aren't here.")?;
            game(&mut |s| Ok(s.game.join(uuid, &name)?))
        }
        "leave" => {
            let uuid = you()?;
            game(&mut |s| Ok(s.game.leave(uuid)?))
        }
        "bracket" => state(|s| Ok(s.game.bracket_lines())),
        "spectate" => spectate(host, you()?),
        "open" => game(&mut |s| {
            s.ready()?;
            Ok(s.game.open()?)
        }),
        "start" => {
            let seeds = std::collections::hash_map::RandomState::new();
            game(&mut |s| {
                s.ready()?;
                let mut order = s.game.entrants();
                order.sort_by_cached_key(|u| seeds.hash_one(u));
                Ok(s.game.start(&order)?)
            })
        }
        "cancel" => game(&mut |s| Ok(s.game.cancel()?)),
        "win" => {
            let Some(CommandArgumentValue::String(name)) = inv.argument("player") else {
                return Err("Name one of the two fighters.".into());
            };
            game(&mut |s| Ok(s.game.force_win(name)?))
        }
        "setkit" => {
            let uuid = you()?;
            // Their inventory can't be read while their own command runs.
            state(|s| {
                s.jobs.push((uuid, Job::SetKit));
                Ok(Vec::new())
            })
        }
        "setspawn" => {
            let place = fighter::place(host, you()?)?;
            let side = match number("side")? {
                n @ 1..=2 => n as usize - 1,
                _ => return Err("The side is 1 or 2.".into()),
            };
            state(|s| s.change_setup(|setup| setup.spawns[side] = Some(place)))?;
            Ok(vec![format!("&aFighter {} starts here.", side + 1)])
        }
        "setspectator" => {
            let place = fighter::place(host, you()?)?;
            state(|s| s.change_setup(|setup| setup.spectator = Some(place)))?;
            Ok(vec!["&aThe stand is here.".into()])
        }
        "setradius" => {
            let radius = number("blocks")?;
            if !(5..=500).contains(&radius) {
                return Err("The radius is 5 to 500 blocks.".into());
            }
            state(|s| s.change_setup(|setup| setup.radius = radius.into()))?;
            Ok(vec![format!(
                "&aFighters stay within {radius} blocks of the middle."
            )])
        }
        "setminy" => {
            let y = number("y")?;
            state(|s| s.change_setup(|setup| setup.min_y = Some(y)))?;
            Ok(vec![format!("&aA fighter who falls below y {y} loses.")])
        }
        "setup" => state(|s| Ok(s.setup.lines())),
        _ => Err("Unknown command.".into()),
    }
}

/// Runs `f` on the state, which there is on a dedicated server only.
fn state<R>(f: impl FnOnce(&mut State) -> Result<R, String>) -> Result<R, String> {
    with(f).ok_or("Tournaments run on dedicated servers only.")?
}

/// To the stand, or back to where the player came from.
fn spectate(host: &mut dyn ServerHost, uuid: u128) -> Result<Vec<String>, String> {
    let here = fighter::place(host, uuid)?;
    let entity = host.player(uuid).map(|p| p.entity().id());
    state(|s| {
        if s.is_inside(uuid) {
            return Err("You are in a match.".into());
        }
        let now = s.game.now();
        if entity
            .and_then(|e| s.last_hit.get(&e))
            .is_some_and(|at| now < at + COMBAT)
        {
            return Err("You can't do that in combat.".into());
        }
        let stand = s.setup.spectator.clone().ok_or("There is no stand yet.")?;
        // Back only from the stand: anywhere else it would be a free teleport.
        let at_stand = here.dimension == stand.dimension
            && crate::state::distance(here.pos, stand.pos) <= crate::state::STAND;
        if let Some(back) = s.watching.remove(&uuid)
            && at_stand
        {
            s.jobs.push((uuid, Job::Go(back)));
            return Ok(vec!["&7Back to where you were.".into()]);
        }
        if s.game.is_idle() {
            return Err("No tournament is open.".into());
        }
        s.watching.insert(uuid, here);
        s.jobs.push((uuid, Job::Go(stand)));
        Ok(vec![
            "&7Type &e/tournament spectate &7again to go back.".into(),
        ])
    })
}
