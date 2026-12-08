//! What a hit leads to on the server. When the `punishments` mod is installed its commands carry
//! the mute and the ban out, so they are in its history, ban list and ban screen; without it the
//! server's own temporary ban stands (the engine has no mutes of its own any more).
use mod_api::ServerHost;

/// The command that tells the punishments mod is there: vanilla has no `tempmute`.
const PROBE: &str = "tempmute";

/// Whether a mod answers `/tempmute`.
pub fn punishments_installed(host: &mut dyn ServerHost) -> bool {
    host.commands()
        .command_info(PROBE)
        .is_some_and(|info| !info.vanilla)
}

/// Whether `name` is one word `tempmute` and `tempban` take as the player: account names are
/// letters, digits and underscores; anything else is never typed into a command line.
pub fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
}

/// The seconds from `now` to `until` (epoch milliseconds), rounded up and never 0.
fn seconds(now: i64, until: i64) -> i64 {
    ((until - now).max(1) + 999) / 1000
}

/// `tempmute <player> <time> -s <reason>`. `-s` keeps the punishment from being announced to
/// everyone: staff with `punishments.notify` still read it, and the player is told.
pub fn mute_line(name: &str, now: i64, until: i64, reason: &str) -> String {
    format!("tempmute {name} {}s -s {reason}", seconds(now, until))
}

/// `tempban <player> <time> -s <reason>`.
pub fn ban_line(name: &str, now: i64, until: i64, reason: &str) -> String {
    format!("tempban {name} {}s -s {reason}", seconds(now, until))
}

/// Whether the ban list holds a ban of the player lasting at least to `until` (epoch
/// milliseconds; the list keeps whole seconds, rounded up): the punishment took effect, whoever
/// carried it out and whatever their command said.
pub fn ban_holds(entry: Option<&mod_api::BanEntry>, until: i64) -> bool {
    // A second's rounding either way is the same ban.
    entry.is_some_and(|ban| ban.expires.is_none_or(|end| end >= until - 1000))
}

/// What a ban through the punishments mod came to: done when the ban list holds it, whatever the
/// command said (it can ban and then report an error, such as a record it couldn't save);
/// otherwise why not.
pub fn ban_result(command: Result<(), String>, holds: bool) -> Result<(), String> {
    match command {
        _ if holds => Ok(()),
        Ok(()) => Err("its command made no ban".to_owned()),
        Err(error) => Err(error),
    }
}

/// The punishments mod's saved records, beside the server: read only, to see a mute took effect.
/// A stopgap until the SDK lets one mod ask another (or a command answer with a result): the mod
/// saves a mute before it holds, so a mute in its file is one that holds.
pub const PUNISHMENTS_FILE: &str = "horizon-mod-data/punishments/punishments.json";

/// The most this mod reads of that file: past it, a mute isn't taken as made.
const PUNISHMENTS_MAX: u64 = 64 << 20;

/// `PUNISHMENTS_FILE` under the server's folder, when it can be read within `PUNISHMENTS_MAX`.
pub fn read_punishments(directory: &std::path::Path) -> Option<Vec<u8>> {
    let path = directory.join(PUNISHMENTS_FILE);
    let size = std::fs::metadata(&path).ok()?.len();
    (size <= PUNISHMENTS_MAX).then(|| std::fs::read(&path).ok()).flatten()
}

/// Whether the punishments mod's saved records (`punishments.json`, as `json`) hold a mute of
/// `player` running at `now` and lasting at least to `until`. Anything in doubt is no mute.
pub fn mute_recorded(json: &[u8], player: u128, until: i64, now: i64) -> bool {
    let Ok(file) = serde_json::from_slice::<serde_json::Value>(json) else {
        return false;
    };
    let Some(records) = file.get("records").and_then(serde_json::Value::as_array) else {
        return false;
    };
    let id = |text: &str| u128::from_str_radix(&text.replace('-', ""), 16).ok();
    records.iter().any(|r| {
        r.get("kind").and_then(serde_json::Value::as_str) == Some("mute")
            && r.get("uuid").and_then(serde_json::Value::as_str).and_then(id) == Some(player)
            && r.get("lifted").is_none_or(serde_json::Value::is_null)
            && match r.get("until") {
                None | Some(serde_json::Value::Null) => true,
                Some(end) => end.as_i64().is_some_and(|end| end > now && end >= until - 1000),
            }
    })
}

/// Runs `line` as the console does. The error is what the command said.
pub fn run(host: &mut dyn ServerHost, line: &str) -> Result<(), String> {
    let result = host.commands().run_command_with_output(line);
    if result.success {
        Ok(())
    } else if result.feedback.is_empty() {
        Err("the command failed".to_owned())
    } else {
        Err(result.feedback.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::testing::FakeHost;

    const NOW: i64 = 1_793_469_939_000;

    #[test]
    fn the_lines_name_the_time_left_in_whole_seconds() {
        assert_eq!(
            mute_line("Alice", NOW, NOW + 600_000, "spamming (Chat Guard)"),
            "tempmute Alice 600s -s spamming (Chat Guard)"
        );
        assert_eq!(
            ban_line(
                "Dave",
                NOW,
                NOW + 86_400_000,
                "Hate speech in chat (Chat Guard)"
            ),
            "tempban Dave 86400s -s Hate speech in chat (Chat Guard)"
        );
        // A part of a second counts as the next whole one; the time is never 0.
        assert_eq!(mute_line("A", NOW, NOW + 1_001, "x"), "tempmute A 2s -s x");
        assert_eq!(mute_line("A", NOW, NOW, "x"), "tempmute A 1s -s x");
    }

    #[test]
    fn a_ban_the_list_holds_counts_whatever_the_command_said() {
        // Punishments bans first and can then fail to save its record: still a ban.
        assert_eq!(ban_result(Err("unrecorded".into()), true), Ok(()));
        assert_eq!(ban_result(Ok(()), true), Ok(()));
        assert!(ban_result(Ok(()), false).is_err());
        assert_eq!(ban_result(Err("refused".into()), false), Err("refused".into()));
    }

    #[test]
    fn a_ban_counts_only_when_the_ban_list_holds_it() {
        let entry = |expires| {
            mod_api::BanEntry::new(7, "Dave".into(), 0, "punishments".into(), expires, None)
        };
        let until = NOW + 86_400_000;
        assert!(!ban_holds(None, until), "a command that said yes but banned nothing");
        assert!(ban_holds(Some(&entry(Some(until))), until));
        // Rounded up to the second, and a permanent one, hold.
        assert!(ban_holds(Some(&entry(Some(until + 999))), until));
        assert!(ban_holds(Some(&entry(None)), until));
        // An older, shorter ban is not this one.
        assert!(!ban_holds(Some(&entry(Some(NOW + 60_000))), until));
    }

    #[test]
    fn a_mute_counts_only_when_the_punishments_mod_saved_it() {
        let until = NOW + 600_000;
        let file = |records: &str| format!(r#"{{"next_id":9,"records":[{records}]}}"#);
        let mute = |uuid: &str, end: &str, extra: &str| {
            format!(r#"{{"id":1,"kind":"mute","uuid":"{uuid}","name":"A","by":"Server","created":0,"until":{end}{extra}}}"#)
        };
        let alice = "00000000-0000-0000-0000-000000000007";
        let ok = file(&mute(alice, &until.to_string(), ""));
        assert!(mute_recorded(ok.as_bytes(), 7, until, NOW));
        assert!(mute_recorded(file(&mute(alice, "null", "")).as_bytes(), 7, until, NOW));
        // Someone else's, a lifted one, an older shorter one, an ended one: not this mute.
        assert!(!mute_recorded(ok.as_bytes(), 8, until, NOW));
        let lifted = mute(alice, "null", r#","lifted":{"by":"Op","at":1}"#);
        assert!(!mute_recorded(file(&lifted).as_bytes(), 7, until, NOW));
        let short = file(&mute(alice, &(NOW + 1_000).to_string(), ""));
        assert!(!mute_recorded(short.as_bytes(), 7, until, NOW));
        let warn = ok.replace("\"mute\"", "\"warn\"");
        assert!(!mute_recorded(warn.as_bytes(), 7, until, NOW));
        // Anything it can't read is no mute.
        assert!(!mute_recorded(b"{ not json", 7, until, NOW));
        assert!(!mute_recorded(b"{}", 7, until, NOW));
    }

    #[test]
    fn only_account_names_go_into_a_command_line() {
        for name in ["Alice", "bob_2", "A.b", "x"] {
            assert!(plain_name(name), "{name}");
        }
        for name in ["", "a b", "-s", "a;b", "@a", "Zoë"] {
            assert!(!plain_name(name), "{name:?}");
        }
    }

    #[test]
    fn a_failed_command_hands_back_what_it_said() {
        let mut host = FakeHost::new();
        host.commands.known("tempmute Alice 60s -s x");
        assert_eq!(run(&mut host, "tempmute Alice 60s -s x"), Ok(()));
        assert_eq!(
            run(&mut host, "tempmute Bob 60s -s x"),
            Err("the command failed".to_owned())
        );
        assert_eq!(
            host.commands.ran,
            ["tempmute Alice 60s -s x", "tempmute Bob 60s -s x"]
        );
    }
}
