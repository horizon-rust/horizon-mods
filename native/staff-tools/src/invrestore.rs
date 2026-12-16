//! Pre-death snapshot capture and `/invrestore` in the game: reads/writes player inventories and
//! XP through `ServerHost`, with safe non-empty checks, clickable death coordinates, audit logging,
//! and multi-region routing via `level_tick_post`.

use mod_api::text::TextClick;
use mod_api::{GameRuleValue, HostTransaction, ItemStack, PlayerRef, ServerHost, Tag, Text};

use crate::deaths::{DeathSnapshot, MAX_SNAPSHOTS, progress_points};
use crate::staffmode::SLOTS;
use crate::state::{self, Actor, Queued, message, notify, plain, record, tell};
use crate::{lastpos, modes, nbt_codec, perm, store};

/// Maximum ticks (~3 seconds) to wait for a target player's owning region to apply a queued
/// cross-region restore before timing out.
const PENDING_TIMEOUT_TICKS: u64 = 60;

/// A restore queued for a player currently owned by another region thread.
#[derive(Clone, Debug)]
pub struct PendingRestore {
    pub actor: Actor,
    pub target: u128,
    pub name: String,
    pub index: usize,
    pub snapshot: DeathSnapshot,
    pub force: bool,
    pub expires_at: u64,
}

/// Encodes an [`ItemStack`] to lowercase network NBT hex for death snapshots.
///
/// Intentionally uses `to_nbt` (without anti-dupe provenance IDs) rather than `to_saved_nbt`:
/// on restore, `PlayerRef::set_inventory_slot` triggers `ProvenanceModWrite` to mint fresh
/// provenance IDs, avoiding false anti-dupe collisions if any dropped stack from the death still
/// exists in the world.
pub fn encode_stack(host: &dyn ServerHost, stack: &ItemStack) -> Option<String> {
    let tag = Tag::Compound(stack.to_nbt(host)?);
    let bytes = nbt_codec::write_network(&tag)?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Decodes a lowercase network NBT hex string back into an [`ItemStack`].
pub fn decode_stack(host: &dyn ServerHost, saved: &str) -> Option<ItemStack> {
    if !saved.is_ascii() || !saved.len().is_multiple_of(2) {
        return None;
    }
    let bytes = (0..saved.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&saved[i..i + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    match nbt_codec::read_network(&bytes)? {
        Tag::Compound(tag) => ItemStack::from_nbt(host, &tag),
        _ => None,
    }
}

/// Captures a pre-death snapshot inside `Hooks::player_died` (before loot drops and inventory
/// clearing). Skips players in staff mode (or with a pending staff-mode kit restore), spectators,
/// and deaths under `keep_inventory = true` so kit items or retained inventories are never
/// snapshotted.
pub fn capture_death(host: &mut dyn ServerHost, uuid: u128, cause: Option<&str>) {
    let Some((in_mode, modes, deaths)) =
        state::with(|s| (s.in_mode.contains(&uuid), s.modes.clone(), s.deaths.clone()))
    else {
        return;
    };
    if in_mode || modes.holds(uuid) {
        return;
    }
    if matches!(
        host.game_rule("minecraft:keep_inventory"),
        Ok(GameRuleValue::Bool(true))
    ) {
        return;
    }
    let Some(player) = host.player(uuid) else {
        return;
    };
    if player.is_spectator(host).unwrap_or(false) {
        return;
    }
    let name = player
        .name(host)
        .unwrap_or_else(|| state::name_of(host, uuid));
    let dimension = player
        .dimension(host)
        .map(|d| d.to_string())
        .unwrap_or_else(|| "minecraft:overworld".to_owned());
    let pos = player.entity().position(host).unwrap_or([0.0, 0.0, 0.0]);
    let xp = player.experience(host);
    let mut slots = Vec::new();
    if let Some(held) = player.inventory_slots(host) {
        for (slot, stack) in held {
            if (slot as usize) >= SLOTS || modes::tool_of(&stack).is_some() {
                continue;
            }
            if let Some(hex) = encode_stack(host, &stack) {
                slots.push((slot, hex));
            }
        }
    }
    let snapshot = DeathSnapshot {
        at: store::now_ms(),
        uuid: store::uuid_string(uuid),
        name,
        dimension,
        pos,
        cause: cause.filter(|c| !c.is_empty()).map(str::to_owned),
        xp_level: xp.as_ref().map_or(0, |x| x.level),
        xp_progress: xp.as_ref().map_or(0.0, |x| x.progress),
        xp_total: xp.as_ref().map_or(0, |x| x.total),
        slots,
    };
    if let Err(e) = deaths.record(uuid, snapshot) {
        eprintln!("[staff-tools] death snapshot for {uuid:032x}: {e}");
    }
}

fn clickable(key: &str, args: &[(&str, &str)], command: String) -> Text {
    let mut line = message(key, args);
    line.style.click = Some(TextClick::RunCommand(command));
    line
}

/// `/invrestore <player> list`: lists the player's saved death snapshots newest-first.
pub fn list(host: &mut dyn ServerHost, actor: &Actor, target: u128, name: &str) {
    if actor.uuid != Some(target) && !actor.may_act_on(host, target) {
        return actor.answer(host, "rank", &[("player", name)]);
    }
    let Some(deaths) = state::with(|s| s.deaths.clone()) else {
        return;
    };
    let snapshots = match deaths.list(target) {
        Ok(list) => list,
        Err(e) => {
            eprintln!("[staff-tools] invrestore list: {e}");
            return actor.answer(host, "invrestore-failed", &[("error", &e)]);
        }
    };
    if snapshots.is_empty() {
        return actor.answer(host, "invrestore-none", &[("player", name)]);
    }
    let count = snapshots.len().to_string();
    actor.answer(
        host,
        "invrestore-list-header",
        &[("player", name), ("count", &count)],
    );
    let now = store::now_ms();
    for (i, snap) in snapshots.iter().enumerate() {
        let index = (i + 1).to_string();
        let time = store::utc_minute(snap.at);
        let ago = lastpos::ago(now.saturating_sub(snap.at));
        let where_str = lastpos::where_text(&snap.dimension, snap.pos[0], snap.pos[1], snap.pos[2]);
        let items = snap.item_count().to_string();
        let xp = snap.xp_level.to_string();
        let cause = snap
            .cause
            .as_deref()
            .map(|c| format!(" ({c})"))
            .unwrap_or_default();
        let line = clickable(
            "invrestore-list-row",
            &[
                ("index", &index),
                ("time", &time),
                ("ago", &ago),
                ("where", &where_str),
                ("items", &items),
                ("xp", &xp),
                ("cause", &cause),
            ],
            lastpos::teleport_command(&snap.dimension, snap.pos[0], snap.pos[1], snap.pos[2]),
        );
        actor.say(host, line);
    }
}

/// `/invrestore <player> [index] [force]`: restores inventory, armor, offhand, and XP from death
/// snapshot `#index` (`1` = newest).
pub fn restore(
    host: &mut dyn ServerHost,
    actor: &Actor,
    target: u128,
    name: &str,
    index: usize,
    force: bool,
) {
    if actor.uuid != Some(target) && !actor.may_act_on(host, target) {
        return actor.answer(host, "rank", &[("player", name)]);
    }
    if !(1..=MAX_SNAPSHOTS).contains(&index) {
        return actor.answer(
            host,
            "invrestore-not-found",
            &[("player", name), ("index", &index.to_string())],
        );
    }
    let Some((in_staff_mode, deaths, ticks)) =
        state::with(|s| (s.modes.holds(target), s.deaths.clone(), s.ticks))
    else {
        return;
    };
    if in_staff_mode {
        return actor.answer(host, "invrestore-staff-mode", &[("player", name)]);
    }
    let snapshot = match deaths.get(target, index) {
        Ok(Some(snap)) => snap,
        Ok(None) => {
            return actor.answer(
                host,
                "invrestore-not-found",
                &[("player", name), ("index", &index.to_string())],
            );
        }
        Err(e) => {
            eprintln!("[staff-tools] invrestore read: {e}");
            return actor.answer(host, "invrestore-failed", &[("error", &e)]);
        }
    };
    let online = host
        .players()
        .server_players()
        .iter()
        .any(|p| p.uuid() == target);
    if !online {
        return actor.answer(host, "invrestore-offline", &[("player", name)]);
    }
    // Fast path: target is owned by this region (or single-region server).
    if host
        .player(target)
        .and_then(|p| p.inventory_slots(host))
        .is_some()
    {
        apply_restore(host, actor, target, name, index, &snapshot, force, false);
        return;
    }
    // Cross-region path: route to the target's owning region via `level_tick_post`.
    state::with(|s| {
        s.invrestore_pending.retain(|p| p.target != target);
        s.invrestore_pending.push(PendingRestore {
            actor: actor.clone(),
            target,
            name: name.to_owned(),
            index,
            snapshot,
            force,
            expires_at: ticks.saturating_add(PENDING_TIMEOUT_TICKS),
        });
    });
    actor.answer(
        host,
        "invrestore-queued",
        &[("player", name), ("index", &index.to_string())],
    );
}

/// Runs inside `Hooks::level_tick_post`: executes any queued restores whose target is owned by
/// the calling region, never holding `STATE` across host calls.
pub fn tick_region(host: &mut dyn ServerHost) {
    let candidates: Vec<u128> =
        state::with(|s| s.invrestore_pending.iter().map(|p| p.target).collect())
            .unwrap_or_default();
    if candidates.is_empty() {
        return;
    }
    let local: Vec<u128> = candidates
        .into_iter()
        .filter(|&uuid| {
            host.player(uuid)
                .and_then(|p| p.inventory_slots(host))
                .is_some()
        })
        .collect();
    if local.is_empty() {
        return;
    }
    let ready: Vec<PendingRestore> = state::with(|s| {
        let mut taken = Vec::new();
        let mut i = 0;
        while i < s.invrestore_pending.len() {
            if local.contains(&s.invrestore_pending[i].target) {
                taken.push(s.invrestore_pending.remove(i));
            } else {
                i += 1;
            }
        }
        taken
    })
    .unwrap_or_default();
    for req in ready {
        apply_restore(
            host,
            &req.actor,
            req.target,
            &req.name,
            req.index,
            &req.snapshot,
            req.force,
            true,
        );
    }
}

/// Expires queued cross-region restores whose target disconnected or could not be reached.
pub fn expire_pending(host: &mut dyn ServerHost) {
    let expired: Vec<PendingRestore> = state::with(|s| {
        let now = s.ticks;
        let mut out = Vec::new();
        let mut i = 0;
        while i < s.invrestore_pending.len() {
            if now >= s.invrestore_pending[i].expires_at {
                out.push(s.invrestore_pending.remove(i));
            } else {
                i += 1;
            }
        }
        out
    })
    .unwrap_or_default();
    for req in expired {
        let line = message("invrestore-timeout", &[("player", &req.name)]);
        reply_async(
            host,
            &req.actor,
            line,
            "invrestore-timeout",
            &[("player", &req.name)],
        );
    }
}

fn reply(
    host: &mut dyn ServerHost,
    actor: &Actor,
    cross_region: bool,
    line: Text,
    key: &str,
    args: &[(&str, &str)],
) {
    if cross_region {
        reply_async(host, actor, line, key, args);
    } else {
        actor.say(host, line);
    }
}

fn reply_async(
    host: &mut dyn ServerHost,
    actor: &Actor,
    line: Text,
    key: &str,
    args: &[(&str, &str)],
) {
    match actor.uuid {
        Some(uuid) => {
            if host.player(uuid).is_some() {
                tell(host, uuid, line);
            } else {
                state::with(|s| {
                    s.outbox.push(Queued {
                        to: uuid,
                        node: None,
                        skip: None,
                        line,
                    });
                });
            }
        }
        None => println!("[staff-tools] {}", plain(key, args)),
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_restore(
    host: &mut dyn ServerHost,
    actor: &Actor,
    target: u128,
    name: &str,
    index: usize,
    snapshot: &DeathSnapshot,
    force: bool,
    cross_region: bool,
) {
    let in_staff_mode = state::with(|s| (s.in_mode.contains(&target), s.modes.clone()))
        .is_some_and(|(active, modes)| active || modes.holds(target));
    if in_staff_mode {
        let line = message("invrestore-staff-mode", &[("player", name)]);
        return reply(
            host,
            actor,
            cross_region,
            line,
            "invrestore-staff-mode",
            &[("player", name)],
        );
    }
    let Some(player) = host.player(target) else {
        let line = message("invrestore-offline", &[("player", name)]);
        return reply(
            host,
            actor,
            cross_region,
            line,
            "invrestore-offline",
            &[("player", name)],
        );
    };
    let alive = host
        .living(player.entity())
        .and_then(|l| l.health(host))
        .is_none_or(|health| health > 0.0);
    if !alive {
        let line = message("invrestore-dead", &[("player", name)]);
        return reply(
            host,
            actor,
            cross_region,
            line,
            "invrestore-dead",
            &[("player", name)],
        );
    }
    let Some(held) = player.inventory_slots(host) else {
        let line = message("invrestore-offline", &[("player", name)]);
        return reply(
            host,
            actor,
            cross_region,
            line,
            "invrestore-offline",
            &[("player", name)],
        );
    };
    let mut current = vec![None; SLOTS];
    let mut existing_count = 0usize;
    for (slot, stack) in held {
        if let Some(cell) = current.get_mut(slot as usize) {
            *cell = Some(stack);
            existing_count += 1;
        }
    }
    if !force && existing_count > 0 {
        let count_s = existing_count.to_string();
        let index_s = index.to_string();
        let args = [
            ("player", name),
            ("count", count_s.as_str()),
            ("index", index_s.as_str()),
        ];
        let line = message("invrestore-not-empty", &args);
        return reply(
            host,
            actor,
            cross_region,
            line,
            "invrestore-not-empty",
            &args,
        );
    }

    let mut desired: Vec<Option<ItemStack>> = vec![None; SLOTS];
    let mut restored_count = 0usize;
    let mut skipped_count = 0usize;
    for (slot, hex) in &snapshot.slots {
        let Some(cell) = desired.get_mut(*slot as usize) else {
            skipped_count += 1;
            continue;
        };
        match decode_stack(host, hex) {
            Some(stack) => {
                *cell = Some(stack);
                restored_count += 1;
            }
            None => skipped_count += 1,
        }
    }

    if let Err(error) = write_slots(host, player, &current, &desired) {
        let args = [("error", error.as_str())];
        let line = message("invrestore-failed", &args);
        return reply(host, actor, cross_region, line, "invrestore-failed", &args);
    }

    let level = snapshot.xp_level.max(0);
    let _ = player.set_experience_levels(host, level);
    let needed = player.xp_needed_for_next_level(host).unwrap_or(0);
    let points = progress_points(snapshot.xp_progress, needed);
    let _ = player.set_experience_points(host, points);

    let where_str = lastpos::where_text(
        &snapshot.dimension,
        snapshot.pos[0],
        snapshot.pos[1],
        snapshot.pos[2],
    );
    let index_s = index.to_string();
    let items_s = restored_count.to_string();
    let xp_s = level.to_string();
    let done_args = [
        ("player", name),
        ("index", index_s.as_str()),
        ("items", items_s.as_str()),
        ("xp", xp_s.as_str()),
        ("where", where_str.as_str()),
    ];
    let done_line = clickable(
        "invrestore-done",
        &done_args,
        lastpos::teleport_command(
            &snapshot.dimension,
            snapshot.pos[0],
            snapshot.pos[1],
            snapshot.pos[2],
        ),
    );
    reply(
        host,
        actor,
        cross_region,
        done_line,
        "invrestore-done",
        &done_args,
    );

    if skipped_count > 0 {
        let skipped_s = skipped_count.to_string();
        let skip_args = [("count", skipped_s.as_str())];
        let skip_line = message("invrestore-skipped", &skip_args);
        reply(
            host,
            actor,
            cross_region,
            skip_line,
            "invrestore-skipped",
            &skip_args,
        );
    }

    if actor.uuid != Some(target) {
        tell(
            host,
            target,
            message("invrestore-player", &[("staff", &actor.name)]),
        );
    }

    let detail = format!(
        "#{index} ({items_s} stacks, lvl {xp_s}, {where_str}{})",
        if force { ", force" } else { "" }
    );
    notify(
        host,
        perm::INVRESTORE,
        actor.uuid,
        "invrestore-staff",
        &[
            ("staff", &actor.name),
            ("player", name),
            ("index", &index_s),
            ("items", &items_s),
            ("xp", &xp_s),
        ],
    );
    let _ = record(actor, "invrestore", Some((target, name)), &detail);
}

fn write_slots(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    before: &[Option<ItemStack>],
    desired: &[Option<ItemStack>],
) -> Result<(), String> {
    host.transaction(|host, _| {
        for (slot, (old, new)) in before.iter().zip(desired).enumerate() {
            if old != new {
                player
                    .set_inventory_slot(host, slot as u32, new.clone())
                    .map_err(|e| format!("slot {slot}: {e:?}"))?;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::State;
    use mod_api::testing::FakeHost;
    use mod_api::text::TextContent;
    use mod_api::{CommandInvocation, CommandSource, Compound, DimensionKey, PermissionLevel};

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        state::test_serial()
    }

    fn start(dir: &std::path::Path) {
        state::set(Some(State::open(
            dir,
            None,
            Default::default(),
            Default::default(),
        )));
    }

    fn text_plain(text: &Text) -> String {
        let mut out = String::new();
        if let TextContent::Literal(s) = &text.content {
            out.push_str(s);
        }
        for child in &text.children {
            out.push_str(&text_plain(child));
        }
        out
    }

    #[test]
    fn nbt_hex_round_trip_preserves_components_enchantments_and_shulker_contents() {
        let mut enchants = Compound::new();
        enchants.insert("minecraft:sharpness".into(), Tag::Int(5));
        enchants.insert("minecraft:mending".into(), Tag::Int(1));

        let mut inner_item = Compound::new();
        inner_item.insert("id".into(), Tag::String("minecraft:diamond".into()));
        inner_item.insert("count".into(), Tag::Int(64));

        let mut container_entry = Compound::new();
        container_entry.insert("slot".into(), Tag::Int(0));
        container_entry.insert("item".into(), Tag::Compound(inner_item));

        let mut components = Compound::new();
        components.insert("minecraft:enchantments".into(), Tag::Compound(enchants));
        components.insert(
            "minecraft:custom_name".into(),
            Tag::String("\"Excalibur\"".into()),
        );
        components.insert(
            "minecraft:container".into(),
            Tag::List(vec![Tag::Compound(container_entry)]),
        );

        let mut root = Compound::new();
        root.insert("id".into(), Tag::String("minecraft:shulker_box".into()));
        root.insert("count".into(), Tag::Int(1));
        root.insert("components".into(), Tag::Compound(components));

        let bytes = nbt_codec::write_network(&Tag::Compound(root.clone())).unwrap();
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();

        let decoded_bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect::<Vec<u8>>();
        let decoded = nbt_codec::read_network(&decoded_bytes).unwrap();
        assert_eq!(decoded, Tag::Compound(root));
    }

    #[test]
    fn invrestore_command_registers_with_permission_node() {
        let mut commands = Vec::new();
        crate::command::usages(&mut commands);
        let invrestore_cmds: Vec<_> = commands
            .iter()
            .filter(|c| c.command.usage.starts_with("invrestore "))
            .collect();
        assert_eq!(invrestore_cmds.len(), 5);
        for cmd in invrestore_cmds {
            assert_eq!(cmd.node.name.as_str(), perm::INVRESTORE);
            assert_eq!(cmd.command.level, 3);
        }
    }

    #[test]
    fn restore_validates_rank_offline_and_index_bounds() {
        let _serial = serial();
        let dir = store::scratch("invrestore-validate");
        let mut host = FakeHost::new();
        start(&dir);

        let target = 7u128;
        let snap = DeathSnapshot {
            at: 1_765_850_000_000,
            uuid: store::uuid_string(target),
            name: "Alex".into(),
            dimension: "minecraft:overworld".into(),
            pos: [10.0, 64.0, -5.0],
            cause: Some("death.attack.lava".into()),
            xp_level: 25,
            xp_progress: 0.5,
            xp_total: 900,
            slots: vec![(0, "0a00".into())],
        };
        state::with(|s| s.deaths.record(target, snap).unwrap());

        let console_source = CommandSource::Console {
            permission: PermissionLevel::from_level(4),
        };
        let console = Actor::of(&host, &console_source);

        // Out-of-range index (#0 and #2 when only 1 snapshot exists) is refused cleanly.
        restore(&mut host, &console, target, "Alex", 0, false);
        assert_eq!(host.commands.feedback.len(), 1);
        assert!(text_plain(&host.commands.feedback[0]).contains("#0"));

        restore(&mut host, &console, target, "Alex", 2, false);
        assert_eq!(host.commands.feedback.len(), 2);
        assert!(text_plain(&host.commands.feedback[1]).contains("#2"));

        // Valid index (#1) for an offline player reports clearly that they must be online.
        restore(&mut host, &console, target, "Alex", 1, false);
        assert_eq!(host.commands.feedback.len(), 3);
        assert!(text_plain(&host.commands.feedback[2]).contains("must be online"));

        // Listing snapshots succeeds and shows #1 with coords and XP level.
        list(&mut host, &console, target, "Alex");
        assert_eq!(host.commands.feedback.len(), 5); // header + 1 row
        let row = text_plain(&host.commands.feedback[4]);
        assert!(row.contains("#1"));
        assert!(row.contains("overworld 10 64 -5"));
        assert!(row.contains("lvl 25"));

        // Staff-mode target is refused so a saved staff-mode inventory is never clobbered.
        let mode_file = dir
            .join("staffmode")
            .join(format!("{}.json", store::uuid_string(target)));
        store::write_json(&mode_file, &crate::staffmode::Saved::default()).unwrap();
        restore(&mut host, &console, target, "Alex", 1, false);
        assert!(text_plain(host.commands.feedback.last().unwrap()).contains("staff mode"));

        // Command dispatcher ignores unrelated commands cleanly.
        let other = CommandInvocation::new(
            vec!["unrelated".into()],
            Vec::new(),
            DimensionKey::OVERWORLD,
            [0.0, 64.0, 0.0],
        );
        assert!(!crate::command::run(&mut host, &console_source, &other));

        // Permission node is declared with default op level 3.
        assert!(
            perm::NODES
                .iter()
                .any(|&(name, lvl)| name == perm::INVRESTORE && lvl == 3)
        );

        state::set(None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
