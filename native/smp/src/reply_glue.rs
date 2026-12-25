//! `/reply` in the game (rules in smp_reply.rs): the line is addressed in the packet that carries it, before any
//! mod hears the command, and the message is shown as vanilla shows a `/msg`.

use super::{STATE, Smp};
use crate::{
    host::{Game, NativeServerPlayer},
    ping_glue,
    smp_economy::{Out, Player},
    smp_reply, smp_style,
    smp_switch::Part,
    text::{self, Text, TextExt},
};

/// The nickname of `uuid`, as chat shows it.
fn nick(smp: &Smp, uuid: u128) -> Option<String> {
    let nick = smp.nicks.as_ref().ok()?.nick_of(uuid)?;
    Some(format!("~{nick}"))
}

/// A command packet of `uuid`: a `/reply` with a message gets the name of who it goes to, when they are on and
/// not hidden from `uuid`.
pub(crate) fn address(game: &Game<'_>, uuid: u128, body: &mut Vec<u8>) {
    let Some((line, after)) = smp_reply::command_in(body) else {
        return;
    };
    if !smp_reply::has_message(line) {
        return;
    }
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    // Off, the word may be another mod's command.
    let Some(smp) = state.as_ref().filter(|s| s.switches.on(Part::Chat)) else {
        return;
    };
    let partner = smp.partners.of(uuid).and_then(|(partner, _)| {
        let players = game.native_server_players();
        let on = players.into_iter().find(|p| p.uuid == partner)?;
        (!game.native_unseen(uuid, partner)).then_some(on.name)
    });
    let line = smp_reply::addressed(line, partner.as_deref());
    *body = smp_reply::body_with(&line, after);
}

/// The whispers of a tick (sender, the name they typed): who answers whom from now on.
pub(crate) fn talked(
    game: &Game<'_>,
    players: &[NativeServerPlayer],
    whispers: &[(u128, String)],
    now: i64,
) {
    if whispers.is_empty() {
        return;
    }
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(smp) = state.as_mut() else {
        return;
    };
    for (sender, name) in whispers {
        // As `/msg` finds its target: a player's name, then a nickname.
        let to = players
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .or_else(|| {
                let owner = smp.nicks.as_ref().ok()?.owner(name)?;
                players.iter().find(|p| p.uuid == owner)
            });
        let from = players.iter().find(|p| p.uuid == *sender);
        if let (Some(from), Some(to)) = (from, to)
            && !game.native_unseen(from.uuid, to.uuid)
        {
            let online =
                |uuid| players.iter().any(|p| p.uuid == uuid) && !game.native_unseen(to.uuid, uuid);
            let (sender, target) = ((from.uuid, &*from.name), (to.uuid, &*to.name));
            smp.partners.talked(sender, target, now, online);
        }
    }
}

/// `/reply`: sends the message, or says who one would go to. A hidden player is answered as one who left.
pub(super) fn command(
    game: &mut Game<'_>,
    smp: &Smp,
    me: &Player,
    players: &[NativeServerPlayer],
    hidden: &[u128],
    line: &str,
) -> Vec<Out> {
    let seen: Vec<&NativeServerPlayer> = players
        .iter()
        .filter(|p| !hidden.contains(&p.uuid))
        .collect();
    let offline = |name: &str| vec![Out::Error(format!("{name} isn't online."))];
    let Some((name, message)) = smp_reply::parse(line) else {
        let Some((uuid, name)) = smp.partners.of(me.uuid) else {
            return vec![Out::Error(
                "Nobody to reply to yet. Write to someone with /msg <player> <message>.".into(),
            )];
        };
        return match seen.iter().find(|p| p.uuid == uuid) {
            Some(p) => {
                let to = nick(smp, uuid).unwrap_or_else(|| p.name.clone());
                vec![smp_style::info(format!("/reply <message> goes to {to}."))]
            }
            None => offline(name),
        };
    };
    let Some(to) = seen.iter().find(|p| p.name.eq_ignore_ascii_case(name)) else {
        return offline(name);
    };
    // `MsgCommand.sendMessage`'s two lines, in each reader's own language. A server line names no sender, but
    // the game hides one with the `<Name>` of a player its reader blocked.
    let from = nick(smp, me.uuid).map_or_else(String::new, |n| format!("{n} "));
    let from = format!("{from}<{}>", me.name);
    let to_shown = nick(smp, to.uuid).unwrap_or_else(|| to.name.clone());
    for (reader, key, name) in [
        (to.uuid, "commands.message.display.incoming", from),
        (me.uuid, "commands.message.display.outgoing", to_shown),
    ] {
        let words = vec![Text::literal(name), Text::literal(message.clone())];
        let mut line = Text::translate(key, words).with_color(text::GRAY);
        line.style.italic = Some(true);
        game.native_tell(reader, line);
    }
    ping_glue::whispered(me.uuid, &to.name);
    Vec::new()
}
