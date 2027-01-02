//! Tournament, a native server mod: single-elimination 1v1 PvP in an arena staff build, everyone
//! with the same kit, and every fighter's own things back afterwards.
//!
//! `bracket.rs` and `game.rs` are the rules, with no game in them. `vault.rs` keeps the fighters'
//! own things safe on disk, `fighter.rs` changes players, `command.rs` and `perm.rs` are the
//! commands, `state.rs` holds it all and the hooks here connect it to the server.
//!
//! A server may run parts of a world on their own threads, and only a player's own part can change
//! them. So nothing is done to a player at once: `server_tick` turns what the rules ask for into
//! jobs, and `level_tick_post`, which runs in each part, does those of its own players.

mod bracket;
mod command;
mod fighter;
mod game;
mod messages;
mod nbt_codec;
mod perm;
mod state;
mod store;
mod vault;

use game::{Out, Role};
use mod_api::text::{TextClick, TextStyle};
use mod_api::{
    Flow, Hooks, HostSide, InteractionResult, LevelSide, ServerHost, ServerTickPhase, SoundSource,
    Text, TriState,
};
use state::{Inside, Job, State, with};

#[derive(Default)]
struct Mod;

const PLAYER: &str = "minecraft:player";

fn cancel(canceled: bool) -> Flow {
    if canceled {
        Flow::Cancel
    } else {
        Flow::Continue
    }
}

/// The entity behind a hit, 0 for none. Some hits (`/damage … by`) name only the direct one.
fn attacker(source: &mod_api::HurtSource<'_>) -> Option<u32> {
    let direct_only = source.causing == 0 && source.damage_type == "minecraft:player_attack";
    u32::try_from(if direct_only {
        source.direct
    } else {
        source.causing
    })
    .ok()
}

fn role(uuid: u128) -> Option<Role> {
    with(|s| s.role(uuid)).flatten()
}

/// Whether the player whose turn it is has to keep their hands off.
fn acting_inside(host: &dyn ServerHost) -> bool {
    host.players()
        .acting_player()
        .is_some_and(|p| role(p.uuid()).is_some())
}

fn invitation() -> Text {
    let mut style = TextStyle::default();
    style.color = Some("green".into());
    style.bold = Some(true);
    style.click = Some(TextClick::RunCommand("/tournament join".into()));
    messages::text("&6A PvP tournament is open! ")
        .append(Text::literal("[Click to join]").with_style(style))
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

    fn run_mod_command(
        &self,
        host: &mut dyn ServerHost,
        event: &mut mod_api::RunModCommandEvent<'_>,
    ) -> Flow {
        cancel(command::run(host, event.source, event.command))
    }

    fn server_started(&self, host: &mut dyn ServerHost, event: &mut mod_api::ServerStartedEvent) {
        if !event.dedicated {
            return state::set(None);
        }
        let dir = host
            .instance_dir()
            .join("horizon-mod-data")
            .join("tournament");
        state::set(Some(State::load(dir)));
    }

    fn world_lifecycle(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::WorldLifecycleEvent<'_>,
    ) {
        if matches!(
            event.phase,
            mod_api::WorldPhase::WorldCloseFinal | mod_api::WorldPhase::WorldCloseFailed
        ) {
            state::set(None);
        }
    }

    fn server_tick(&self, host: &mut dyn ServerHost, event: &mut mod_api::ServerTickEvent<'_>) {
        if !matches!(event.phase, ServerTickPhase::ServerTickEnd { .. }) {
            return;
        }
        let online: Vec<u128> = host
            .players()
            .server_players()
            .iter()
            .map(|p| p.uuid())
            .collect();
        let Some(out) = with(|s| {
            let ticked = s.game.tick(|uuid| online.contains(&uuid));
            s.outbox.extend(ticked);
            let now = s.game.now();
            if now.is_multiple_of(200) {
                s.last_hit.retain(|_, at| now < *at + game::COOLDOWN);
            }
            let out = std::mem::take(&mut s.outbox);
            for o in &out {
                match o {
                    Out::Enter(p) => s.jobs.push((*p, Job::Enter)),
                    Out::Bench(p) => s.jobs.push((*p, Job::Bench)),
                    Out::Release(p) => s.jobs.push((*p, Job::Release)),
                    Out::All(_) | Out::Open | Out::Bar(..) => {}
                }
            }
            out
        }) else {
            return;
        };
        for o in out {
            match o {
                Out::All(line) => {
                    let _ = host.messages().broadcast(messages::text(&line));
                }
                Out::Open => {
                    let _ = host.messages().broadcast(invitation());
                }
                Out::Bar(uuid, line) => {
                    if let Some(player) = host.player(uuid) {
                        let _ = player.action_bar(host, messages::text(&line));
                        let pling = "minecraft:block.note_block.pling";
                        player.play_sound(host, pling, SoundSource::Players, 1.0, 1.0);
                    }
                }
                Out::Enter(_) | Out::Bench(_) | Out::Release(_) => {}
            }
        }
    }

    fn level_tick_post(&self, host: HostSide<'_>, _event: &mut mod_api::LevelTickPostEvent) {
        if let HostSide::Server(host) = host {
            fighter::tick(host);
        }
    }

    /// Whoever has things saved is held until a look at them: at once, so nothing gets out first.
    fn player_logged_in(
        &self,
        host: &mut dyn ServerHost,
        event: &mut mod_api::PlayerLoggedInEvent<'_>,
    ) {
        let uuid = event.player;
        let player = host.player(uuid);
        let entity = player.map_or(0, |p| p.entity().id());
        // Not readable yet: the job looks again.
        let marked = player.is_none_or(|p| fighter::is_marked(host, p).unwrap_or(true));
        with(|s| {
            s.away.remove(&uuid);
            if marked || s.vault.has(uuid) {
                s.game.hold(uuid);
                let inside = Inside {
                    entity,
                    // Never pulled to the stand: they are about to go home.
                    settled_at: u64::MAX,
                };
                s.inside.insert(uuid, inside);
                s.jobs.push((uuid, Job::Joined));
            }
        });
    }

    /// Before a combat log looks at them.
    #[listener(priority = 1000)]
    fn player_leaving(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::PlayerLeavingEvent<'_>,
    ) {
        let uuid = event.player;
        with(|s| {
            let out = s.game.left(uuid);
            s.outbox.extend(out);
            s.jobs.retain(|j| j.0 != uuid);
            s.watching.remove(&uuid);
            if s.inside.remove(&uuid).is_some() {
                s.away.insert(uuid);
            }
        });
    }

    fn player_respawned(
        &self,
        host: &mut dyn ServerHost,
        event: &mut mod_api::PlayerRespawnedEvent<'_>,
    ) {
        if let Some(player) = host.player(event.player) {
            let entity = player.entity().id();
            with(|s| {
                if let Some(inside) = s.inside.get_mut(&event.player) {
                    inside.entity = entity;
                }
            });
        }
    }

    /// Nobody inside dies. Running out of health loses the game.
    #[listener(priority = 1000)]
    fn living_death(
        &self,
        host: &mut dyn ServerHost,
        event: &mut mod_api::LivingDeathEvent<'_>,
    ) -> Flow {
        if event.kind != PLAYER {
            return Flow::Continue;
        }
        let Some(Some(uuid)) = with(|s| {
            let uuid = s.by_entity(event.entity)?;
            let out = s.game.defeated(uuid);
            s.outbox.extend(out);
            Some(uuid)
        }) else {
            return Flow::Continue;
        };
        fighter::revive(host, uuid);
        Flow::Cancel
    }

    /// The kit never lands in the world, not even when a combat log kills a fighter who left.
    fn living_drops(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::LivingDropsEvent<'_>,
    ) -> Flow {
        cancel(event.player.is_some_and(|uuid| {
            with(|s| s.is_inside(uuid) || s.away.contains(&uuid)) == Some(true)
        }))
    }

    fn entity_invulnerability_check(
        &self,
        _level: LevelSide,
        event: &mut mod_api::EntityInvulnerabilityCheckEvent<'_>,
    ) {
        // `/kill` and the void go through, to end as a loss.
        if matches!(
            event.source.damage_type,
            "minecraft:generic_kill" | "minecraft:out_of_world"
        ) {
            return;
        }
        let (Ok(victim), Some(attacker)) = (u32::try_from(event.entity), attacker(event.source))
        else {
            return;
        };
        if with(|s| s.harmless(victim, attacker)) == Some(true) {
            event.invulnerable = true;
        }
    }

    fn living_damage_post(
        &self,
        _level: &mut dyn mod_api::LevelRandomHost,
        event: &mut mod_api::LivingDamagePostEvent<'_>,
    ) {
        let (Ok(victim), Some(attacker)) = (u32::try_from(event.entity), attacker(event.source))
        else {
            return;
        };
        if event.kind == PLAYER && attacker != 0 {
            with(|s| {
                let now = s.game.now();
                s.last_hit.insert(victim, now);
                s.last_hit.insert(attacker, now);
            });
        }
    }

    fn player_move(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::PlayerMoveEvent,
    ) -> Flow {
        let (from, to) = (event.from, event.to);
        let blocked = with(|s| match s.role(event.player) {
            Some(Role::Frozen) => from[0] != to[0] || from[2] != to[2] || to[1] > from[1],
            // Out of the arena is refused, back towards it isn't.
            Some(Role::Fighting) => {
                !s.setup.in_arena(to, 0.0)
                    && s.setup.distance_to_middle(to) > s.setup.distance_to_middle(from)
            }
            Some(Role::Done) | None => false,
        });
        cancel(blocked == Some(true))
    }

    #[listener(priority = 1000)]
    fn player_command(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::PlayerCommandEvent<'_>,
    ) -> Flow {
        let ours = event.command.split_whitespace().next() == Some("tournament");
        if ours || role(event.player).is_none() {
            return Flow::Continue;
        }
        let line = "&cOnly &e/tournament &cworks until you have your items back.";
        event.replies.push(messages::text(line));
        Flow::Cancel
    }

    fn break_block(
        &self,
        host: &mut dyn ServerHost,
        _event: &mut mod_api::BreakBlockEvent<'_>,
    ) -> Flow {
        cancel(acting_inside(host))
    }

    /// No chests, doors or blocks placed. Food, bows and potions are used through
    /// `right_click_item`.
    fn right_click_block(
        &self,
        host: HostSide,
        event: &mut mod_api::RightClickBlockEvent<'_>,
    ) -> Flow {
        if !matches!(host, HostSide::Server(_)) || role(event.click.player).is_none() {
            return Flow::Continue;
        }
        *event.cancellation_result = InteractionResult::Fail;
        Flow::Cancel
    }

    fn right_click_item(
        &self,
        host: HostSide,
        event: &mut mod_api::RightClickItemEvent<'_>,
    ) -> Flow {
        let waiting = matches!(role(event.click.player), Some(Role::Frozen | Role::Done));
        if !matches!(host, HostSide::Server(_)) || !waiting {
            return Flow::Continue;
        }
        *event.cancellation_result = InteractionResult::Fail;
        Flow::Cancel
    }

    /// No kit item goes into a frame, onto an armor stand or into a mount.
    fn entity_interact(
        &self,
        host: HostSide,
        _event: &mut mod_api::EntityInteractEvent<'_>,
    ) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        acting_inside(host).then_some(InteractionResult::Fail)
    }

    fn entity_interact_specific(
        &self,
        host: &mut dyn ServerHost,
        event: &mut mod_api::EntityInteractSpecificEvent<'_>,
    ) -> Flow {
        cancel(event.kind != PLAYER && acting_inside(host))
    }

    fn bucket_empty(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::BucketEmptyEvent<'_>,
    ) -> Flow {
        cancel(role(event.player).is_some())
    }

    /// A fighter may move the kit about; whoever is done has nothing to move.
    fn container_click(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::ContainerClickEvent<'_>,
    ) -> Flow {
        cancel(role(event.player) == Some(Role::Done))
    }

    /// A tossed kit item goes back to the fighter: a refused toss destroys the stack.
    fn item_toss(&self, host: &mut dyn ServerHost, event: &mut mod_api::ItemTossEvent) -> Flow {
        let uuid = event.player;
        let Some((role, away)) = with(|s| (s.role(uuid), s.away.contains(&uuid))) else {
            return Flow::Continue;
        };
        if matches!(role, Some(Role::Frozen | Role::Fighting))
            && let Some(stack) = event.item.stack(host)
        {
            with(|s| {
                if !s.giving.contains(&uuid) {
                    s.jobs.push((uuid, Job::Give(stack)));
                }
            });
        }
        cancel(role.is_some() || away)
    }

    fn item_picked_up(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::ItemPickedUpEvent<'_>,
    ) {
        if role(event.player).is_some() {
            *event.can_pickup = TriState::False;
        }
    }

    fn pickup_xp(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut mod_api::PickupXpEvent<'_>,
    ) -> Flow {
        cancel(role(event.player).is_some())
    }
}
