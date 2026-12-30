// Chat settings in the game (rules in smp_chatprefs.rs): `/chat`, public chat kept from a receiver
// (`chat_recipient`), and the server's own lines (joins, leaves, deaths, advancements, whispers) kept by the
// game itself once told (`player_hide_messages`). Team and nearby chat are the SMP's own lines, so
// their senders ask `hides` for each receiver. Added to the game as `game::smp_chatprefs_glue`.

use crate::{
    command_line::Usage,
    host::{Game, NativeServerPlayer},
    smp_chatprefs::{ChatPrefs, Kind},
    smp_economy::Out,
    smp_store,
    text::{self, Text, TextExt},
};
use std::sync::Mutex;

/// `chatprefs.json`, opened at the first use.
static PREFS: Mutex<Option<Result<ChatPrefs, String>>> = Mutex::new(None);

pub(crate) fn commands(commands: &mut Vec<Usage>) {
    commands.push(Usage::new("chat"));
    commands.push(Usage::new("chat help"));
    for kind in Kind::ALL {
        for state in ["on", "off"] {
            commands.push(Usage::new(&format!("chat {} {state}", kind.word())));
        }
    }
}

fn with_prefs<R>(game: &Game<'_>, f: impl FnOnce(&mut ChatPrefs) -> R) -> Option<R> {
    let dir = game.native_world_dir()?.join(smp_store::DIR);
    let mut guard = PREFS.lock().unwrap_or_else(|e| e.into_inner());
    let prefs = guard.get_or_insert_with(|| {
        let opened = ChatPrefs::open(&dir);
        if let Err(e) = &opened {
            log::error!("[smp] chat settings are off: {e}");
        }
        opened
    });
    prefs.as_mut().ok().map(f)
}

/// Whether `uuid` turned `kind` off. False before the settings are opened (a player's login opens them) and
/// when they can't be read.
pub(crate) fn hides(uuid: u128, kind: Kind) -> bool {
    let guard = PREFS.lock().unwrap_or_else(|e| e.into_inner());
    matches!(&*guard, Some(Ok(prefs)) if prefs.hides(uuid, kind))
}

/// Tells the game which of its own lines `uuid` is not sent. False when the game didn't take it.
fn apply(game: &mut Game<'_>, uuid: u128) -> bool {
    let Some(lines) = with_prefs(game, |p| p.server_lines(uuid)) else {
        return false;
    };
    game.player_ref(uuid)
        .is_some_and(|player| player.hide_messages(game.h, &lines))
}

/// A player joined: what they turned off before holds again.
pub(crate) fn joined(game: &mut Game<'_>, uuid: u128) {
    apply(game, uuid);
}

/// `/chat [<kind> on|off]` (`native_perform_command`).
pub(crate) fn perform(
    game: &mut Game<'_>,
    player: &NativeServerPlayer,
    command: &str,
    ran: &mut bool,
) {
    if command.split_whitespace().next() != Some("chat") {
        return;
    }
    *ran = true;
    let result = with_prefs(game, |p| p.command(player.uuid, command)).flatten();
    let out = match result {
        Some((out, changed)) => {
            if changed.is_some() && !apply(game, player.uuid) {
                vec![Out::Error(
                    "Saved, but the server didn't take the change. Rejoin to apply it.".into(),
                )]
            } else {
                out
            }
        }
        None => vec![Out::Error(
            "Chat settings are off: chatprefs.json can't be read (see the server log).".into(),
        )],
    };
    for o in out {
        let line = match o {
            Out::Styled(s, color) => Text::literal(s).with_color(color),
            Out::Rich(spans) => crate::glue::render_rich(spans),
            Out::Reply(s) => Text::literal(s).with_color(text::GREEN),
            Out::Error(s) => Text::literal(s).with_color(text::RED),
            _ => continue,
        };
        game.native_tell(player.uuid, line);
    }
}
