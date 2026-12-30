// `/reply <message>` (`/r`): answers the last player you exchanged a private message with, so a conversation
// needs no `/msg <name>` before every line. Someone else's message doesn't take over within `HOLD_MS` of your
// last line, so what you are typing goes to who you meant. Kept for this run only.
//
// The line is addressed before any mod hears it: the packet's `reply hi` becomes `reply Steve hi`, the shape of
// `/msg Steve hi`. A mute, the chat filter, `/ignore`, vanish and social spy then read who it is for and what it
// says as they do for `/msg`, and the message goes to the player they were asked about even when someone else
// writes in between. No game types. Added to the game as `game::smp_reply`; also a module of this crate, for
// its tests.

use std::collections::HashMap;

pub const COMMANDS: [&str; 2] = ["reply", "r"];
/// The longest message, in characters (the chat box's own limit).
const MAX: usize = 256;
/// How long after your last line to someone, in milliseconds, your `/reply` stays with them.
pub const HOLD_MS: i64 = 120_000;

/// Who a player's `/reply` goes to.
#[derive(Debug)]
struct Partner {
    uuid: u128,
    /// For when they are gone.
    name: String,
    /// When the player last wrote to them (ms); None when they only heard from them.
    wrote: Option<i64>,
}

/// Each player's partner, by the player's UUID.
#[derive(Debug, Default)]
pub struct Partners(HashMap<u128, Partner>);

impl Partners {
    /// `from` wrote to `to` at `now`: `from`'s replies go to `to`, and `to`'s to `from` unless `to` wrote to
    /// someone else who is still `online` in the last `HOLD_MS`.
    pub fn talked(
        &mut self,
        from: (u128, &str),
        to: (u128, &str),
        now: i64,
        online: impl Fn(u128) -> bool,
    ) {
        if from.0 == to.0 {
            return;
        }
        let partner = |(uuid, name): (u128, &str), wrote| Partner {
            uuid,
            name: name.to_owned(),
            wrote,
        };
        self.0.insert(from.0, partner(to, Some(now)));
        let held = self.0.get(&to.0).is_some_and(|p| {
            // Their own partner writing keeps the time of their last line.
            p.wrote.is_some_and(|at| now - at < HOLD_MS) && online(p.uuid)
        });
        if !held {
            self.0.insert(to.0, partner(from, None));
        }
    }

    pub fn of(&self, uuid: u128) -> Option<(u128, &str)> {
        self.0.get(&uuid).map(|p| (p.uuid, p.name.as_str()))
    }
}

/// The name and the message of an addressed line; None for `/reply` alone.
pub fn parse(line: &str) -> Option<(&str, String)> {
    let (_, rest) = line.split_once(' ')?;
    let (name, message) = rest.split_once(' ')?;
    Some((name, message.chars().take(MAX).collect()))
}

/// Whether `line` is a `/reply` with a message.
pub fn has_message(line: &str) -> bool {
    line.split_once(' ')
        .is_some_and(|(root, rest)| COMMANDS.contains(&root) && !rest.trim().is_empty())
}

/// `line` (one that `has_message`) addressed to `name`; with nobody to answer, `/reply` alone, which says so.
pub fn addressed(line: &str, name: Option<&str>) -> String {
    let (root, message) = line.split_once(' ').unwrap_or((line, ""));
    match name {
        Some(name) => format!("{root} {name} {}", message.trim()),
        None => root.to_owned(),
    }
}

/// The command at the start of a command packet's body (`chat_command` is only that; `chat_command_signed` has
/// its signatures after it), and what follows it.
pub fn command_in(body: &[u8]) -> Option<(&str, &[u8])> {
    let mut len = 0usize;
    for (i, &byte) in body.iter().take(3).enumerate() {
        len |= usize::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            let (command, after) = body[i + 1..].split_at_checked(len)?;
            return Some((std::str::from_utf8(command).ok()?, after));
        }
    }
    None
}

/// A command packet's body with `command` in it, then `after`.
pub fn body_with(command: &str, after: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(command.len() + after.len() + 3);
    let mut len = command.len();
    while len >= 0x80 {
        body.push((len & 0x7f) as u8 | 0x80);
        len >>= 7;
    }
    body.push(len as u8);
    body.extend_from_slice(command.as_bytes());
    body.extend_from_slice(after);
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_goes_to_the_last_player_written_to_or_heard_from() {
        let (alex, steve, zoe) = ((1, "Alex"), (2, "Steve"), (3, "Zoe"));
        let on = |_| true;
        let mut p = Partners::default();
        assert_eq!(p.of(1), None);
        p.talked(alex, steve, 0, on);
        assert_eq!((p.of(1), p.of(2)), (Some(steve), Some(alex)));
        // Steve only heard from Alex: Zoe takes over at once.
        p.talked(zoe, steve, 1, on);
        assert_eq!((p.of(2), p.of(1)), (Some(zoe), Some(steve)));
        // Writing to oneself is no conversation.
        p.talked(steve, steve, 2, on);
        assert_eq!(p.of(2), Some(zoe));
    }

    #[test]
    fn someone_elses_message_does_not_take_over_what_you_are_typing() {
        let (alex, steve, zoe) = ((1, "Alex"), (2, "Steve"), (3, "Zoe"));
        let mut p = Partners::default();
        p.talked(alex, steve, 0, |_| true);
        p.talked(steve, alex, 60_000, |_| true);
        p.talked(zoe, alex, 119_999, |_| true);
        assert_eq!(p.of(1), Some(steve), "within two minutes of Alex's line");
        assert_eq!(p.of(3), Some(alex));
        p.talked(zoe, alex, 120_000, |_| true);
        assert_eq!(p.of(1), Some(zoe), "two minutes later");
        // Steve left: nobody to hold for.
        p.talked(alex, steve, 200_000, |_| true);
        p.talked(zoe, alex, 200_001, |u| u != 2);
        assert_eq!(p.of(1), Some(zoe));
    }

    #[test]
    fn an_addressed_line_reads_as_a_msg_to_the_player() {
        assert!(has_message("reply hi there") && has_message("r hi"));
        for other in ["reply", "r", "r  ", "rtp near", "msg Steve hi", "replyx hi"] {
            assert!(!has_message(other), "{other:?}");
        }
        let line = addressed("r  hi there ", Some("Steve"));
        assert_eq!(line, "r Steve hi there");
        assert_eq!(parse(&line), Some(("Steve", "hi there".into())));
        // A message that starts with a name is still all message.
        let line = addressed("reply Zoe is here", Some("Steve"));
        assert_eq!(parse(&line), Some(("Steve", "Zoe is here".into())));
        assert_eq!(addressed("reply hi", None), "reply");
        assert_eq!(parse("reply"), None);
        let long = format!("r Steve {}", "é".repeat(300));
        assert_eq!(parse(&long), Some(("Steve", "é".repeat(256))));
    }

    #[test]
    fn only_the_command_of_a_packet_changes() {
        let signed = [b"\x05reply".as_slice(), &[0, 0, 7]].concat();
        assert_eq!(command_in(&signed), Some(("reply", &[0u8, 0, 7][..])));
        assert_eq!(body_with("r Al x", &[0, 0, 7]), b"\x06r Al x\0\0\x07");
        // 200 bytes: a length of two bytes, 0xC8 0x01.
        let long = "a".repeat(200);
        let body = body_with(&long, &[9]);
        assert_eq!(body[..2], [0xC8, 0x01]);
        assert_eq!(command_in(&body), Some((long.as_str(), &[9u8][..])));
        for broken in [&b""[..], b"\x05re", b"\x80\x80\x80\x01", b"\x02\xff\xff"] {
            assert_eq!(command_in(broken), None, "{broken:?}");
        }
    }
}
