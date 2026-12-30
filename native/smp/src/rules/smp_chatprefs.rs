// Chat settings: each player picks which kinds of chat lines they are sent, with `/chat`. Public chat,
// team chat, nearby chat (`/pc`), direct messages, join and leave messages, death messages and
// advancement messages each turn off for oneself and back on, kept in `chatprefs.json`. All are on until
// a player turns one off. A player's own lines and a line to them alone are never hidden from the
// sender. No game types. Added to the game as `game::smp_chatprefs`; also a module of this crate, for its
// tests.

use super::smp_economy::Out;
use super::smp_store;
use super::smp_style;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// A kind of chat line a player can turn off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Public,
    Team,
    Nearby,
    Direct,
    JoinLeave,
    Death,
    Advancement,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Public,
        Kind::Team,
        Kind::Nearby,
        Kind::Direct,
        Kind::JoinLeave,
        Kind::Death,
        Kind::Advancement,
    ];

    /// The word `/chat` takes, and the key in `chatprefs.json`.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Public => "public",
            Kind::Team => "team",
            Kind::Nearby => "nearby",
            Kind::Direct => "dm",
            Kind::JoinLeave => "joinleave",
            Kind::Death => "death",
            Kind::Advancement => "advancement",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Kind::Public => "Public chat",
            Kind::Team => "Team chat",
            Kind::Nearby => "Nearby chat",
            Kind::Direct => "Direct messages",
            Kind::JoinLeave => "Join and leave messages",
            Kind::Death => "Death messages",
            Kind::Advancement => "Advancement messages",
        }
    }

    fn from_word(word: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.word() == word)
    }

    /// The server's own lines (`player_hide_messages`) this kind turns off.
    fn server_lines(self) -> &'static [&'static str] {
        match self {
            Kind::JoinLeave => &["join", "leave"],
            Kind::Direct => &["whisper"],
            Kind::Death => &["death"],
            Kind::Advancement => &["advancement"],
            Kind::Public | Kind::Team | Kind::Nearby => &[],
        }
    }
}

/// `chatprefs.json`.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    /// The kinds each player turned off, by UUID.
    off: BTreeMap<String, BTreeSet<String>>,
}

pub struct ChatPrefs {
    path: PathBuf,
    data: Data,
    /// `data.off`, parsed (a word that is no kind is dropped).
    off: HashMap<u128, BTreeSet<Kind>>,
}

impl ChatPrefs {
    /// `chatprefs.json` in `dir`; an error when it exists but can't be read.
    pub fn open(dir: &Path) -> Result<Self, String> {
        let path = dir.join("chatprefs.json");
        let data: Data = smp_store::read_json(&path)?;
        let off = data
            .off
            .iter()
            .filter_map(|(u, words)| {
                let kinds: BTreeSet<Kind> =
                    words.iter().filter_map(|w| Kind::from_word(w)).collect();
                Some((smp_store::parse_uuid(u)?, kinds)).filter(|(_, k)| !k.is_empty())
            })
            .collect();
        Ok(Self { path, data, off })
    }

    /// Whether `uuid` turned `kind` off.
    pub fn hides(&self, uuid: u128, kind: Kind) -> bool {
        self.off.get(&uuid).is_some_and(|k| k.contains(&kind))
    }

    /// The server's own lines (`player_hide_messages`) `uuid` is not sent.
    pub fn server_lines(&self, uuid: u128) -> Vec<&'static str> {
        self.off
            .get(&uuid)
            .into_iter()
            .flatten()
            .flat_map(|k| k.server_lines().iter().copied())
            .collect()
    }

    /// `/chat`, `/chat help`, `/chat <kind> on|off`; None for another command. The kind changed, when one was.
    pub fn command(&mut self, uuid: u128, line: &str) -> Option<(Vec<Out>, Option<Kind>)> {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.first() != Some(&"chat") {
            return None;
        }
        let key = smp_store::uuid_string(uuid);
        Some(match words.get(1..) {
            Some([]) => (self.status(uuid), None),
            Some([word, state @ ("on" | "off")]) => {
                let Some(kind) = Kind::from_word(word) else {
                    return Some((self.help(), None));
                };
                let on = *state == "on";
                let kinds = self.off.entry(uuid).or_default();
                let changed = if on {
                    kinds.remove(&kind)
                } else {
                    kinds.insert(kind)
                };
                if kinds.is_empty() {
                    self.off.remove(&uuid);
                }
                let words: BTreeSet<String> = self
                    .off
                    .get(&uuid)
                    .into_iter()
                    .flatten()
                    .map(|k| k.word().to_owned())
                    .collect();
                // A hand-edited file can spell the same player another way.
                self.data
                    .off
                    .retain(|k, _| smp_store::parse_uuid(k) != Some(uuid));
                if !words.is_empty() {
                    self.data.off.insert(key, words);
                }
                if let Err(e) = smp_store::save_json(&self.path, &self.data) {
                    return Some((vec![Out::Error(e)], Some(kind)));
                }
                let line = if on {
                    smp_style::ok(format!("{} shown.", kind.label()))
                } else {
                    smp_style::warn(format!(
                        "{} hidden. /chat {} on shows them again.",
                        kind.label(),
                        kind.word()
                    ))
                };
                (vec![line], changed.then_some(kind))
            }
            _ => (self.help(), None),
        })
    }

    fn status(&self, uuid: u128) -> Vec<Out> {
        let mut out = vec![smp_style::header("Chat")];
        for kind in Kind::ALL {
            out.push(if self.hides(uuid, kind) {
                smp_style::info(format!(
                    "{}: hidden · /chat {} on",
                    kind.label(),
                    kind.word()
                ))
            } else {
                smp_style::ok(format!(
                    "{}: shown · /chat {} off",
                    kind.label(),
                    kind.word()
                ))
            });
        }
        out
    }

    fn help(&self) -> Vec<Out> {
        let words: Vec<&str> = Kind::ALL.iter().map(|k| k.word()).collect();
        let usage = format!("/chat <{}> on|off", words.join("|"));
        smp_style::help(
            "Chat",
            &[
                ("/chat", "See what you are sent."),
                (usage.as_str(), "Hide or show one kind of chat line."),
            ],
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u128 = 1;
    const B: u128 = 2;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("smp-chatprefs-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_kind_turned_off_is_hidden_for_that_player_only_and_kept_across_a_restart() {
        let dir = dir("keep");
        let mut p = ChatPrefs::open(&dir).unwrap();
        assert!(Kind::ALL.iter().all(|&k| !p.hides(A, k)));
        let (_, changed) = p.command(A, "chat death off").unwrap();
        assert_eq!(changed, Some(Kind::Death));
        p.command(A, "chat joinleave off").unwrap();
        assert!(p.hides(A, Kind::Death) && p.hides(A, Kind::JoinLeave));
        assert!(!p.hides(A, Kind::Public) && !p.hides(B, Kind::Death));
        let again = ChatPrefs::open(&dir).unwrap();
        assert!(again.hides(A, Kind::Death) && again.hides(A, Kind::JoinLeave));
        assert!(!again.hides(B, Kind::Death));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn turning_a_kind_back_on_shows_it_and_a_repeat_changes_nothing() {
        let dir = dir("on");
        let mut p = ChatPrefs::open(&dir).unwrap();
        p.command(A, "chat nearby off").unwrap();
        assert_eq!(p.command(A, "chat nearby off").unwrap().1, None);
        assert_eq!(
            p.command(A, "chat nearby on").unwrap().1,
            Some(Kind::Nearby)
        );
        assert!(!p.hides(A, Kind::Nearby));
        assert!(ChatPrefs::open(&dir).unwrap().off.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_hand_edited_uuid_does_not_come_back_after_the_kind_is_turned_on() {
        let dir = dir("spelling");
        std::fs::write(
            dir.join("chatprefs.json"),
            r#"{"off":{"00000000000000000000000000000001":["death"]}}"#,
        )
        .unwrap();
        ChatPrefs::open(&dir)
            .unwrap()
            .command(A, "chat death on")
            .unwrap();
        assert!(!ChatPrefs::open(&dir).unwrap().hides(A, Kind::Death));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_servers_own_lines_follow_the_kinds_turned_off() {
        let dir = dir("lines");
        let mut p = ChatPrefs::open(&dir).unwrap();
        for kind in ["joinleave", "dm", "advancement", "public"] {
            p.command(A, &format!("chat {kind} off")).unwrap();
        }
        let mut lines = p.server_lines(A);
        lines.sort_unstable();
        assert_eq!(lines, ["advancement", "join", "leave", "whisper"]);
        assert!(p.server_lines(B).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_bad_kind_or_state_shows_the_help_and_another_command_is_not_ours() {
        let dir = dir("bad");
        let mut p = ChatPrefs::open(&dir).unwrap();
        for line in ["chat shouting off", "chat death maybe", "chat help"] {
            let (out, changed) = p.command(A, line).unwrap();
            assert_eq!(changed, None);
            assert!(out.iter().any(|o| o.plain().contains("/chat <public|")));
        }
        assert!(p.command(A, "chatguard").is_none());
        assert!(p.off.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
