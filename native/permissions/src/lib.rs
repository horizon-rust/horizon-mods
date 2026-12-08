//! Permissions, a native server mod: a LuckPerms-style permission handler for the engine's
//! permission nodes. Server owners select it with `permission-handler=permissions`; it then
//! answers every node query (`permission_handler_query`), online or offline, from roles with
//! weights and inheritance, tracks, wildcards, negations, temporary grants and values.
//!
//! A Boolean node is granted when a role or the player's own nodes grant it OR the player's
//! operator level meets the node's default level: roles never take away what operators have.
//! `resolve.rs` holds those rules, `edit.rs` the changes and rank protection, `store.rs` the
//! files, `command.rs` `/perm`, `menu.rs` the chest menus and `affix.rs` prefixes and suffixes.

mod affix;
mod command;
mod edit;
mod menu;
mod messages;
mod model;
mod resolve;
mod store;
mod text;

use mod_api::{
    Flow, Hooks, LoopContext, PermissionError, PermissionNode, PermissionValue,
    PermissionValueType, ServerHost, ServerTickPhase,
};

#[derive(Default)]
struct Mod;

/// How often temporary grants are checked, in ticks.
const EXPIRY_TICKS: u64 = 20;

#[mod_api::horizon_mod]
impl Hooks for Mod {
    fn permission_gather_nodes(&self, event: &mut mod_api::PermissionGatherNodesEvent<'_>) {
        command::gather(event.nodes);
    }

    /// Before the server starts: read the files, and offer the handler.
    fn permission_gather_handler(
        &self,
        host: &mut dyn ServerHost,
        event: &mut mod_api::PermissionGatherHandlerEvent<'_>,
    ) {
        // The SDK's data files are `horizon-mod-data/permissions/` of the game folder, where this
        // mod has always kept its files.
        store::load_from_host(host.data_files(), command::read_messages(host));
        event.handlers.push(command::HANDLER.to_owned());
    }

    fn permission_handler_query(
        &self,
        host: &mut dyn ServerHost,
        event: &mut mod_api::PermissionHandlerQueryEvent<'_>,
    ) -> Option<Result<PermissionValue, PermissionError>> {
        if event.handler != command::HANDLER {
            return None;
        }
        let op_level = host.operator_level(event.uuid).unwrap_or(0);
        let now = resolve::now();
        let answer = store::with(|s| {
            s.asked = true;
            s.seen
                .entry((event.node.name.clone(), event.node.value_type))
                .or_insert_with(|| event.default.clone());
            let (config, user) = s.view(event.uuid);
            resolve::answer(
                &config.roles,
                Some(user),
                event.node,
                event.default,
                op_level,
                now,
            )
        });
        Some(answer.unwrap_or(Err(PermissionError::NotInitialized)))
    }

    fn register_node_commands(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::RegisterNodeCommandsEvent<'_>,
    ) {
        command::usages(event.commands);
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

    /// The mod runs on dedicated servers only: there it writes the default roles the first time,
    /// and says when it isn't the selected handler.
    fn server_started(&self, host: &mut dyn ServerHost, event: &mut mod_api::ServerStartedEvent) {
        store::with(|s| s.dedicated = event.dedicated);
        if !event.dedicated {
            return;
        }
        store::with(|s| s.write_defaults_if_missing());
        // Asking a node of ours reaches this mod's handler only when it is the selected one.
        let weight = PermissionNode::new(resolve::WEIGHT, PermissionValueType::Integer);
        let _ = host.permission_query(&weight, 0, &[]);
        if store::with(|s| s.asked) != Some(true) {
            eprintln!(
                "[permissions] not the selected permission handler: set permission-handler={} in server.properties for roles to apply",
                command::HANDLER
            );
        }
    }

    /// Temporary roles and nodes end on time; the players they touch are told at once.
    fn server_tick(&self, host: &mut dyn ServerHost, event: &mut mod_api::ServerTickEvent<'_>) {
        if !matches!(event.phase, ServerTickPhase::ServerTickEnd { .. }) {
            return;
        }
        let due = store::with(|s| {
            s.ticks += 1;
            (s.dedicated && s.ticks % EXPIRY_TICKS == 0).then(|| s.expire(resolve::now()))
        })
        .flatten();
        match due {
            Some((_, true)) => command::refresh(host, None),
            Some((users, false)) => {
                for uuid in users {
                    command::refresh(host, Some(uuid));
                }
            }
            None => {}
        }
    }

    fn player_logged_in(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::PlayerLoggedInEvent<'_>,
    ) {
        let (uuid, name) = (event.player, event.name);
        // Keep the name a file was saved under up to date, for `/perm user <name>` offline.
        store::with(|s| {
            let user = s.user(uuid);
            if !user.is_empty() && user.name != name {
                user.name = name.to_owned();
                let _ = s.save_user(uuid);
            }
        });
        affix::update(uuid, name);
    }

    fn player_logged_out(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::PlayerLoggedOutEvent<'_>,
    ) {
        store::with(|s| s.menus.remove(&event.player));
    }

    fn player_name_format(
        &self,
        _context: &dyn LoopContext,
        event: &mut mod_api::PlayerNameFormatEvent<'_>,
    ) {
        let mod_api::text::TextContent::Literal(name) = &event.username.content else {
            return;
        };
        if let Some(uuid) = affix::uuid_of(name)
            && let Some(dressed) = affix::dress(uuid, event.displayname)
        {
            *event.displayname = dressed;
        }
    }

    fn player_tab_list_name_format(
        &self,
        _context: &dyn LoopContext,
        event: &mut mod_api::PlayerTabListNameFormatEvent<'_>,
    ) {
        affix::ensure(event.player, event.name);
        let base = event
            .display_name
            .clone()
            .unwrap_or_else(|| mod_api::Text::literal(event.name));
        if let Some(dressed) = affix::dress(event.player, &base) {
            *event.display_name = Some(dressed);
        }
    }

    fn menu_clicked(&self, host: &mut dyn ServerHost, event: &mut mod_api::MenuClickedEvent) {
        menu::clicked(host, event.uuid, event.window, event.slot, event.mode);
    }

    fn menu_closed(&self, _host: &mut dyn ServerHost, event: &mut mod_api::MenuClosedEvent) {
        menu::closed(event.uuid, event.window);
    }
}
