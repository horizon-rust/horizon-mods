//! Punishments, a native server mod: LiteBans- and AdvancedBan-style bans, temporary bans,
//! address bans, mutes, warnings and kicks for dedicated servers, each with a sequential ID, a
//! history, templates with escalating ladders (`/punish`), time caps and rank protection.
//!
//! It takes over vanilla's `kick`, `ban`, `ban-ip`, `pardon`, `pardon-ip` and `banlist`
//! (`replace_vanilla_commands`) and writes bans to vanilla's `banned-players.json` and
//! `banned-ips.json`, so the server's own login check enforces them; the mod adds the ban
//! screen (`player_login_refused`). Mutes are the mod's own. It replaces the engine's former
//! `/tempban` and mutes, and imports their data at its first start.
//!
//! `model.rs` holds the records and rules, `command.rs` the commands, `menu.rs` `/punish`'s
//! menu, `perm.rs` the nodes, caps and rank protection, `store.rs` the file, `config.rs`
//! `punishments.toml` and `messages.rs` every line.

mod command;
mod config;
mod duration;
mod menu;
mod messages;
mod model;
mod perm;
mod store;
mod text;

use mod_api::{Flow, Hooks, ServerHost, Text};

#[derive(Default)]
struct Mod;

const CONFIG: &str = "punishments/punishments.toml";
const MESSAGES: &str = "punishments/messages.toml";
/// The engine's former mutes file, beside `server.properties`.
const OLD_MUTES: &str = "chat-filter-mutes.json";

fn read_config(host: &dyn ServerHost) -> config::Config {
    let Ok(path) = mod_api::ConfigPath::new(CONFIG) else {
        return config::Config::default();
    };
    match host.config_files().read(&path) {
        Ok(bytes) => match String::from_utf8(bytes)
            .map_err(|e| e.to_string())
            .and_then(|s| config::Config::parse(&s))
        {
            Ok(c) => c,
            Err(e) => {
                log::error!("[punishments] config/{CONFIG}: {e}; using the defaults");
                config::Config::default()
            }
        },
        Err(mod_api::ConfigFileError::NotFound) => {
            // The first start: write the defaults for the owner to edit.
            if let Err(e) = host.config_files().write(&path, config::DEFAULT.as_bytes()) {
                log::error!("[punishments] couldn't write config/{CONFIG}: {e:?}");
            }
            config::Config::default()
        }
        // Any other failure may be passing: the file is there, so it is never written over.
        Err(e) => {
            log::error!("[punishments] couldn't read config/{CONFIG}: {e}; using the defaults");
            config::Config::default()
        }
    }
}

fn read_messages(host: &dyn ServerHost) -> messages::Messages {
    let Ok(path) = mod_api::ConfigPath::new(MESSAGES) else {
        return messages::Messages::default();
    };
    match host.config_files().read(&path) {
        Ok(bytes) => match String::from_utf8(bytes)
            .map_err(|e| e.to_string())
            .and_then(|s| messages::Messages::parse(&s))
        {
            Ok(m) => m,
            Err(e) => {
                log::error!("[punishments] config/{MESSAGES}: {e}; using the default lines");
                messages::Messages::default()
            }
        },
        Err(_) => messages::Messages::default(),
    }
}

/// The first start's import: the engine's old mutes and the temporary bans still running (the
/// old `/tempban`'s; vanilla's own commands make none). Once, then remembered in the data file.
fn import(host: &mut dyn ServerHost) {
    if store::with(|s| s.data.imported || s.broken.is_some()) != Some(false) {
        return;
    }
    let now = duration::now();
    let file = host.instance_dir().join(OLD_MUTES);
    let mutes = match std::fs::read_to_string(&file) {
        Ok(json) => model::import_mutes(&json, now).unwrap_or_else(|e| {
            log::error!("[punishments] {}: {e}; no mutes imported", file.display());
            Vec::new()
        }),
        Err(_) => Vec::new(),
    };
    let bans = model::import_bans(&host.bans(), now);
    let (m, b) = (mutes.len(), bans.len());
    let line = store::with(|s| {
        for record in mutes.into_iter().chain(bans) {
            s.data.add(record);
        }
        s.data.imported = true;
        if let Err(e) = s.save() {
            log::error!("[punishments] couldn't save the import: {e}");
        }
        s.say(
            "imported",
            &[("mutes", &m.to_string()), ("bans", &b.to_string())],
        )
    });
    if m + b > 0
        && let Some(line) = line
    {
        log::info!("[punishments] {line}");
    }
}

/// The mute in force for `player`, as the line telling them so.
fn muted_line(player: u128) -> Option<Text> {
    let now = duration::now();
    store::with(|s| {
        let mute = s.data.mute(player, now)?;
        let left = match mute.until {
            Some(end) => duration::format(end - now),
            None => s.say("permanent", &[]),
        };
        let reason = mute
            .reason
            .as_deref()
            .map_or_else(|| s.say("default-reason", &[]), text::escape);
        Some(text::line(&s.say(
            "chat-muted",
            &[
                ("left", &left),
                ("reason", &reason),
                ("id", &mute.id.to_string()),
            ],
        )))
    })
    .flatten()
}

#[mod_api::horizon_mod]
impl Hooks for Mod {
    fn permission_gather_nodes(&self, event: &mut mod_api::PermissionGatherNodesEvent<'_>) {
        perm::declare(event.nodes);
    }

    fn register_node_commands(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::RegisterNodeCommandsEvent<'_>,
    ) {
        command::usages(event.commands);
    }

    fn replace_vanilla_commands(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::ReplaceVanillaCommandsEvent<'_>,
    ) {
        event
            .roots
            .extend(command::VANILLA_ROOTS.map(str::to_owned));
    }

    fn run_mod_command(
        &self,
        host: &mut dyn ServerHost,
        event: &mut mod_api::RunModCommandEvent<'_>,
    ) -> Flow {
        if command::run(host, event.source, event.command) {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    /// Reads the files and, on a dedicated server, imports the old data the first time.
    fn server_started(&self, host: &mut dyn ServerHost, event: &mut mod_api::ServerStartedEvent) {
        let dir = host
            .instance_dir()
            .join("horizon-mod-data")
            .join("punishments");
        let mut state = store::State::open(&dir, read_config(host), read_messages(host));
        state.dedicated = event.dedicated;
        store::set(Some(state));
        if event.dedicated {
            import(host);
        }
    }

    fn server_stopping(
        &self,
        _host: &mut dyn ServerHost,
        _event: &mut mod_api::ServerStoppingEvent,
    ) {
        store::set(None);
    }

    fn player_logged_in(
        &self,
        host: &mut dyn ServerHost,
        event: &mut mod_api::PlayerLoggedInEvent<'_>,
    ) {
        let address = host.player(event.player).and_then(|p| p.address(host));
        let seen = model::Seen {
            name: event.name.to_owned(),
            address,
            last_login: duration::now(),
        };
        // A file that didn't load is left alone: nothing is recorded or saved over it. Staff are
        // told when they join.
        if let Some(error) = store::with(|s| s.broken.clone()).flatten() {
            if perm::has(host, event.player, perm::NOTIFY)
                && let Some(player) = host.player(event.player)
            {
                let line = command::message("broken-notice", &[("error", &error)]);
                let _ = player.tell(host, text::line(&line));
            }
            return;
        }
        store::with(|s| s.data.players.insert(model::uuid_key(event.player), seen));
        if let Some(Err(e)) = store::with(|s| s.save()) {
            log::error!("[punishments] couldn't save: {e}");
        }
    }

    fn player_logged_out(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::PlayerLoggedOutEvent<'_>,
    ) {
        store::with(|s| s.menus.remove(&event.player));
    }

    /// The ban screen: the ban's ID, reason, time left and the appeal text.
    fn player_login_refused(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::PlayerLoginRefusedEvent<'_>,
    ) -> Option<Text> {
        store::with(|_| ())?;
        Some(command::login_screen(event.ban))
    }

    fn server_chat(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::ServerChatEvent<'_>,
    ) -> Flow {
        match muted_line(event.player) {
            Some(line) => {
                event.replies.push(line);
                Flow::Cancel
            }
            None => Flow::Continue,
        }
    }

    /// A muted player can't use the configured chat commands (`/msg`, `/me`...).
    fn player_command(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::PlayerCommandEvent<'_>,
    ) -> Flow {
        if store::with(|s| s.config.blocks(event.command)) != Some(true) {
            return Flow::Continue;
        }
        match muted_line(event.player) {
            Some(line) => {
                event.replies.push(line);
                Flow::Cancel
            }
            None => Flow::Continue,
        }
    }

    fn menu_clicked(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuClickedEvent) {
        menu::clicked(host, event.uuid, event.window, event.slot);
    }

    fn menu_closed(&self, _host: &mut dyn ServerHost, event: &mut mod_api::MenuClosedEvent) {
        menu::closed(event.uuid, event.window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::testing::FakeHost;
    use mod_api::{
        CommandArgument, CommandArgumentValue, CommandInvocation, CommandSource, DimensionKey,
        PermissionLevel,
    };

    fn word(name: &str, value: &str) -> CommandArgument {
        CommandArgument::new(name.into(), CommandArgumentValue::String(value.into()))
    }

    /// Whether the mod lets the player chat and run `command`.
    fn lets(host: &mut FakeHost, player: u128, command: &str) -> [bool; 2] {
        let mut message = Text::literal("hi");
        let mut replies = Vec::new();
        let mut chat = mod_api::ServerChatEvent {
            player_id: 1,
            player,
            username: "Steve",
            raw_text: "hi",
            message: &mut message,
            replies: &mut replies,
            cancelled: false,
        };
        let chatted = Mod.server_chat(host, &mut chat) == Flow::Continue;
        let mut replies = Vec::new();
        let mut ran = mod_api::PlayerCommandEvent {
            player,
            name: "Steve",
            command,
            replies: &mut replies,
            cancelled: false,
        };
        [
            chatted,
            Mod.player_command(host, &mut ran) == Flow::Continue,
        ]
    }

    #[test]
    fn the_consoles_tempmute_blocks_chat_and_private_messages_after_a_restart() {
        let dir = store::scratch("tempmute");
        let mut state = store::State::open(&dir, Default::default(), Default::default());
        state.dedicated = true;
        store::set(Some(state));
        let mut host = FakeHost::new();
        // Steve played here before and is offline now (a fake host can't tell players anything).
        let mut login = mod_api::PlayerLoggedInEvent {
            player: 7,
            name: "Steve",
        };
        Mod.player_logged_in(&mut host, &mut login);
        let console = CommandSource::Console {
            permission: PermissionLevel::Owners,
        };
        let inv = CommandInvocation::new(
            vec!["tempmute".into()],
            vec![
                word("player", "steve"),
                word("duration", "10m"),
                word("reason", "spam -s"),
            ],
            DimensionKey::OVERWORLD,
            [0.0; 3],
        );
        assert_eq!(lets(&mut host, 7, "msg Alex hi"), [true, true]);
        assert!(command::run(&mut host, &console, &inv));
        assert_eq!(lets(&mut host, 7, "msg Alex hi"), [false, false]);
        assert_eq!(
            lets(&mut host, 7, "home"),
            [false, true],
            "other commands run"
        );
        assert_eq!(
            lets(&mut host, 8, "msg Alex hi"),
            [true, true],
            "nobody else"
        );
        let mute = store::with(|s| s.data.mute(7, duration::now()).cloned())
            .flatten()
            .expect("muted");
        assert_eq!(
            (mute.name.as_str(), mute.reason.as_deref(), mute.silent),
            ("Steve", Some("spam"), true)
        );
        let left = mute.until.unwrap() - mute.created;
        assert_eq!(left, 600_000);
        // It was saved, and holds after a restart.
        store::set(Some(store::State::open(
            &dir,
            Default::default(),
            Default::default(),
        )));
        assert_eq!(lets(&mut host, 7, "tell Alex hi"), [false, false]);
        store::set(None);
    }
}
