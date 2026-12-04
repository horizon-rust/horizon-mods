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
