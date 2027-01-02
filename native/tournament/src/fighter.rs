//! What the mod does to a player: the kit and their own things, and where they stand.

use mod_api::{
    ActiveEffect, Compound, GameMode, HostTransaction, ItemStack, PlayerRef, ServerHost, Tag,
};

use crate::game::Role;
use crate::state::{Inside, Job, STAND, distance, with};
use crate::vault::{Effect, Place, SLOTS, Saved, SavedSlots};
use crate::{messages, nbt_codec};

/// The part of a player's persistent data that a death respawn keeps.
const PERSISTED: &str = "PlayerPersisted";
const MARKER: &str = "tournament_kit";
/// Ticks a teleport into another level may take.
const TRAVEL: u64 = 40;
/// Ticks a refused trip home is tried again for.
const HOMEWARD: u64 = 200;

type Slots = Vec<Option<ItemStack>>;

/// Whether this part of the world runs the player, so that they can be changed here.
fn is_local(host: &dyn ServerHost, player: PlayerRef) -> bool {
    player.inventory_slots(host).is_some() || player.abilities(host).is_some()
}

fn is_alive(host: &dyn ServerHost, player: PlayerRef) -> bool {
    host.living(player.entity())
        .and_then(|l| l.health(host))
        .is_some_and(|h| h > 0.0)
}

fn read_slots(host: &dyn ServerHost, player: PlayerRef) -> Result<Slots, String> {
    let held = player
        .inventory_slots(host)
        .ok_or("the inventory can't be read")?;
    let mut slots = vec![None; SLOTS];
    for (slot, stack) in held {
        if let Some(cell) = slots.get_mut(slot as usize) {
            *cell = Some(stack);
        }
    }
    Ok(slots)
}

/// Sets every slot, or none.
fn write_slots(host: &mut dyn ServerHost, player: PlayerRef, slots: &Slots) -> Result<(), String> {
    let before = read_slots(host, player)?;
    host.transaction(|host, _| {
        for (slot, (old, new)) in before.iter().zip(slots).enumerate() {
            if old != new {
                player
                    .set_inventory_slot(host, slot as u32, new.clone())
                    .map_err(|e| format!("slot {slot}: {e:?}"))?;
            }
        }
        Ok(())
    })
}

fn to_hex(tag: Compound) -> Option<String> {
    let bytes = nbt_codec::write_network(&Tag::Compound(tag))?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn from_hex(text: &str) -> Option<Compound> {
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    let bytes = (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    match nbt_codec::read_network(&bytes)? {
        Tag::Compound(tag) => Some(tag),
        _ => None,
    }
}

/// A player's own stack. With the `ledger` feature it keeps its identity, so the anti-dupe ledger
/// sees the same items go and come back.
fn encode_own(host: &dyn ServerHost, stack: &ItemStack) -> Option<String> {
    #[cfg(feature = "ledger")]
    let tag = stack.to_saved_nbt(host)?;
    #[cfg(not(feature = "ledger"))]
    let tag = stack.to_nbt(host)?;
    to_hex(tag)
}

fn decode_own(host: &dyn ServerHost, text: &str) -> Option<ItemStack> {
    let tag = from_hex(text)?;
    #[cfg(feature = "ledger")]
    return ItemStack::from_saved_nbt(host, &tag);
    #[cfg(not(feature = "ledger"))]
    ItemStack::from_nbt(host, &tag)
}

/// The filled slots as text, each one only if it reads back as the same stack.
fn save_slots(
    host: &dyn ServerHost,
    slots: Slots,
    encode: impl Fn(&dyn ServerHost, &ItemStack) -> Option<String>,
    decode: impl Fn(&dyn ServerHost, &str) -> Option<ItemStack>,
) -> Result<SavedSlots, String> {
    let mut saved = SavedSlots::new();
    for (slot, stack) in slots.into_iter().enumerate() {
        let Some(stack) = stack else { continue };
        let text = encode(host, &stack)
            .filter(|t| decode(host, t).as_ref() == Some(&stack))
            .ok_or_else(|| format!("the stack in slot {slot} can't be saved"))?;
        saved.push((slot as u32, text));
    }
    Ok(saved)
}

fn decode_kit(host: &dyn ServerHost, text: &str) -> Option<ItemStack> {
    ItemStack::from_nbt(host, &from_hex(text)?)
}

/// `/tournament setkit`: a copy of the player's inventory. How many stacks it has.
fn set_kit(host: &dyn ServerHost, player: PlayerRef) -> Result<usize, String> {
    let slots = read_slots(host, player)?;
    let kit = save_slots(host, slots, |h, s| to_hex(s.to_nbt(h)?), decode_kit)?;
    if kit.is_empty() {
        return Err("your inventory is empty".into());
    }
    let count = kit.len();
    with(|s| s.change_setup(|setup| setup.kit = kit)).ok_or("the server is stopping")??;
    Ok(count)
}

pub fn place(host: &dyn ServerHost, uuid: u128) -> Result<Place, String> {
    let find = || {
        let player = host.player(uuid)?;
        Some(Place {
            dimension: player.dimension(host)?.to_string(),
            pos: player.entity().position(host)?,
            rotation: player.entity().rotation(host)?,
        })
    };
    find().ok_or_else(|| "Your position can't be read.".into())
}

pub fn is_marked(host: &dyn ServerHost, player: PlayerRef) -> Result<bool, String> {
    let data = player
        .persistent_data(host)
        .ok_or("the player's data can't be read")?;
    Ok(match data.get(&PERSISTED.into()) {
        Some(Tag::Compound(kept)) => kept.get(&MARKER.into()).is_some(),
        _ => false,
    })
}

fn mark(host: &mut dyn ServerHost, player: PlayerRef, on: bool) -> Result<(), String> {
    let mut data = player
        .persistent_data(host)
        .ok_or("the player's data can't be read")?;
    let mut kept = match data.get(&PERSISTED.into()) {
        Some(Tag::Compound(kept)) => kept.clone(),
        _ => Compound::new(),
    };
    if on {
        kept.insert(MARKER.into(), Tag::Byte(1));
    } else {
        kept.remove(&MARKER.into());
    }
    data.insert(PERSISTED.into(), Tag::Compound(kept));
    player
        .set_persistent_data(host, data)
        .map_err(|e| format!("the player's data can't be written: {e:?}"))
}

fn go(host: &mut dyn ServerHost, player: PlayerRef, to: &Place) -> bool {
    let uuid = player.uuid();
    with(|s| {
        let settled_at = s.game.now() + TRAVEL;
        if let Some(inside) = s.inside.get_mut(&uuid) {
            inside.settled_at = settled_at;
        }
    });
    player
        .entity()
        .teleport_to_level(host, &to.dimension, to.pos, Some(to.rotation))
}

/// Off any mount and out of any menu.
fn let_go(host: &mut dyn ServerHost, player: PlayerRef) {
    host.close_menu(player.uuid());
    if let Some(menu) = player.container_menu(host) {
        menu.close_container(host);
    }
    if player.entity().vehicle(host).is_some() {
        player.entity().stop_riding(host);
    }
}

/// Full health, no effects, no fire, no experience.
fn refresh(host: &mut dyn ServerHost, player: PlayerRef) {
    if let Some(living) = host.living(player.entity()) {
        living.remove_all_effects(host);
        living.set_absorption(host, 0.0);
        let max = living.max_health(host).unwrap_or(20.0);
        living.set_health(host, max);
    }
    player.entity().clear_fire(host);
    player.set_food_level(host, 20);
    player.set_saturation(host, 5.0);
    player.set_exhaustion(host, 0.0);
    player.set_experience_levels(host, 0);
    player.set_experience_points(host, 0);
    player.set_game_mode(host, GameMode::Adventure);
    if let Some(mut abilities) = player.abilities(host)
        && abilities.may_fly
    {
        abilities.may_fly = false;
        abilities.flying = false;
        player.set_abilities(host, abilities);
    }
}

fn mode_id(mode: GameMode) -> u8 {
    match mode {
        GameMode::Creative => 1,
        GameMode::Adventure => 2,
        GameMode::Spectator => 3,
        _ => 0,
    }
}

fn mode_of(id: u8) -> GameMode {
    match id {
        1 => GameMode::Creative,
        2 => GameMode::Adventure,
        3 => GameMode::Spectator,
        _ => GameMode::Survival,
    }
}

/// Everything of the player's that the tournament changes.
fn capture(host: &dyn ServerHost, player: PlayerRef) -> Result<Saved, String> {
    let slots = save_slots(host, read_slots(host, player)?, encode_own, decode_own)?;
    let place = place(host, player.uuid())?;
    let read = || {
        let living = host.living(player.entity())?;
        let (food, xp) = (player.food(host)?, player.experience(host)?);
        Some(Saved {
            name: player.name(host)?,
            returned: false,
            slots,
            place,
            health: living.health(host)?,
            food: food.level,
            saturation: food.saturation,
            exhaustion: food.exhaustion,
            xp_level: xp.level,
            xp_progress: xp.progress,
            effects: living
                .effects(host)?
                .into_iter()
                .map(|e| Effect {
                    id: e.id.id(host),
                    duration: e.duration,
                    amplifier: e.amplifier,
                    ambient: e.ambient,
                    visible: e.visible,
                    show_icon: e.show_icon,
                })
                .collect(),
            game_mode: mode_id(player.game_mode(host)?),
        })
    };
    read().ok_or_else(|| "the player can't be read".into())
}

/// What came of a job.
enum Ran {
    Done,
    /// Try again in a moment, with what to tell the player meanwhile.
    Later(Option<&'static str>),
    /// The disk refused: try again in a second.
    Refused(Option<&'static str>),
}

/// Does the jobs of the players run here, and keeps everyone inside where they belong.
pub fn tick(host: &mut dyn ServerHost) {
    let Some((mut waiting, inside)) = with(|s| {
        let now = s.game.now();
        s.retry_at.retain(|_, at| now < *at);
        let ready = s.jobs.iter().filter(|j| !s.retry_at.contains_key(&j.0));
        let waiting: Vec<u128> = ready.map(|j| j.0).collect();
        (waiting, s.inside.keys().copied().collect::<Vec<_>>())
    }) else {
        return;
    };
    waiting.sort_unstable();
    waiting.dedup();
    for uuid in waiting {
        let Some(player) = host.player(uuid).filter(|p| is_local(host, *p)) else {
            continue;
        };
        // In the order they came.
        while let Some(Some(job)) = with(|s| {
            let at = s.jobs.iter().position(|j| j.0 == uuid)?;
            Some(s.jobs.remove(at).1)
        }) {
            let (refused, tell) = match run(host, player, &job) {
                Ran::Done => continue,
                Ran::Later(tell) => (false, tell),
                Ran::Refused(tell) => (true, tell),
            };
            let second = with(|s| {
                s.jobs.insert(0, (uuid, job));
                let now = s.game.now();
                if refused {
                    s.retry_at.insert(uuid, now + 20);
                }
                refused || now.is_multiple_of(20)
            });
            if let (Some(true), Some(line)) = (second, tell) {
                let _ = player.action_bar(host, messages::text(line));
            }
            break;
        }
    }
    for uuid in inside {
        if let Some(player) = host.player(uuid).filter(|p| is_local(host, *p)) {
            keep_in_place(host, player);
        }
    }
}

const LOOSE: &str = "&eClose your inventory (an item is on your cursor or in its crafting grid)";

/// Whether an item is on the player's cursor or in the inventory's crafting grid, which no
/// inventory slot shows. It would change sides with the kit. Any other menu is closed first.
fn has_loose_items(host: &mut dyn ServerHost, player: PlayerRef) -> bool {
    let_go(host, player);
    let Some(menu) = player.container_menu(host) else {
        return true;
    };
    menu.container_id(host) != Some(0)
        || menu.carried(host) != Some(None)
        // 0 is what the grid makes.
        || (1..=4).any(|cell| menu.slot(host, cell) != Some(None))
}

/// About every 10 seconds, for what is tried again each second.
fn is_time_to_log() -> bool {
    with(|s| s.game.now() % 200 < 20) == Some(true)
}

fn run(host: &mut dyn ServerHost, player: PlayerRef, job: &Job) -> Ran {
    let uuid = player.uuid();
    if let Job::Give(stack) = job {
        // A full inventory drops the stack again: then it is gone.
        with(|s| s.giving.insert(uuid));
        let _ = player.give_stack(host, stack.clone());
        with(|s| s.giving.remove(&uuid));
        return Ran::Done;
    }
    if !is_alive(host, player) {
        return Ran::Later(None);
    }
    let inside = with(|s| s.is_inside(uuid)) == Some(true);
    match job {
        Job::Give(_) => {}
        Job::Home(place, until) => {
            if !go(host, player, place) {
                if with(|s| s.game.now() < *until) == Some(true) {
                    return Ran::Later(None);
                }
                report(host, player, "couldn't take you home", &place.dimension);
            }
        }
        Job::Record(saved) => {
            let Some(vault) = with(|s| s.vault.clone()) else {
                return Ran::Done;
            };
            if let Err(e) = vault.returned(uuid, saved.clone()) {
                if is_time_to_log() {
                    eprintln!("[tournament] {uuid:032x}: return not noted yet: {e}");
                }
                return Ran::Refused(None);
            }
        }
        Job::SetKit => {
            let line = match set_kit(host, player) {
                Ok(count) => format!("&aYour inventory is the kit now ({count} stacks)."),
                Err(e) => format!("&cThe kit wasn't set: {e}."),
            };
            let _ = player.tell(host, messages::text(&line));
        }
        Job::Go(to) => {
            if !inside {
                let_go(host, player);
                go(host, player, to);
            }
        }
        Job::Enter => {
            // Called off while they were on their way.
            let Some(Some((side, setup))) = with(|s| {
                let side = s.game.side(uuid)?;
                (s.game.role(uuid) == Some(Role::Frozen)).then(|| (side, s.setup.clone()))
            }) else {
                return Ran::Done;
            };
            if !inside && has_loose_items(host, player) {
                return Ran::Later(Some(LOOSE));
            }
            let entered = enter(host, player, inside, &setup.kit).and_then(|()| {
                let spawn = setup.spawns[side].as_ref().ok_or("there is no spawn")?;
                match go(host, player, spawn) {
                    true => Ok(()),
                    false => Err("the arena can't be reached".into()),
                }
            });
            if let Err(e) = &entered {
                report(host, player, "couldn't enter the arena", e);
            }
            with(|s| {
                let out = s.game.entered(uuid, entered.is_ok());
                s.outbox.extend(out);
            });
        }
        Job::Bench => {
            if !inside {
                with(|s| s.game.free(uuid));
                return Ran::Done;
            }
            let_go(host, player);
            if let Err(e) = write_slots(host, player, &vec![None; SLOTS]) {
                report(host, player, "the kit wasn't taken", &e);
            }
            refresh(host, player);
            if let Some(stand) = with(|s| s.setup.spectator.clone()).flatten() {
                go(host, player, &stand);
            }
        }
        Job::Release | Job::Joined => {
            let joined = matches!(job, Job::Joined);
            if has_loose_items(host, player) {
                return Ran::Later(Some(LOOSE));
            }
            let Some(vault) = with(|s| s.vault.clone()) else {
                return Ran::Done;
            };
            let saved = if !inside {
                Ok(None)
            } else if joined {
                is_marked(host, player).and_then(|marked| vault.joined(uuid, marked))
            } else {
                vault.load(uuid)
            };
            let result = saved.and_then(|saved| match saved {
                Some(saved) => restore(host, player, &vault, saved),
                None => Ok(()),
            });
            if let Err(e) = result {
                if is_time_to_log() {
                    eprintln!("[tournament] {uuid:032x}: own items not returned yet: {e}");
                }
                return Ran::Refused(Some("&cYour items can't be returned yet: tell the staff"));
            }
            with(|s| {
                s.inside.remove(&uuid);
                s.game.release(uuid);
            });
        }
    }
    Ran::Done
}

fn report(host: &mut dyn ServerHost, player: PlayerRef, what: &str, error: &str) {
    eprintln!("[tournament] {:032x}: {what}: {error}", player.uuid());
    let line = messages::text(&format!("&cTournament: {what} ({error})."));
    let _ = player.tell(host, line);
}

/// Saves the player's own things (unless they are saved already) and gives them the kit.
fn enter(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    inside: bool,
    kit: &SavedSlots,
) -> Result<(), String> {
    let uuid = player.uuid();
    let mut slots = vec![None; SLOTS];
    for (slot, text) in kit {
        let stack = decode_kit(host, text).ok_or("an item of the kit no longer exists")?;
        *slots.get_mut(*slot as usize).ok_or("the kit is damaged")? = Some(stack);
    }
    let_go(host, player);
    if !inside {
        let saved = capture(host, player)?;
        let vault = with(|s| s.vault.clone()).ok_or("the server is stopping")?;
        vault.may_save(uuid)?;
        let entered = vault.save(uuid, &saved);
        if let Err(e) = entered.and_then(|()| mark(host, player, true)) {
            // They keep their things. If the file got there all the same, that has to be noted.
            if vault.may_save(uuid).is_err() {
                with(|s| s.jobs.insert(0, (uuid, Job::Record(saved))));
            }
            return Err(e);
        }
        let entity = player.entity().id();
        with(|s| {
            let settled_at = s.game.now() + TRAVEL;
            s.inside.insert(uuid, Inside { entity, settled_at });
        });
    }
    write_slots(host, player, &slots)?;
    refresh(host, player);
    Ok(())
}

/// Gives the player their own things back and sends them home. On an error nothing has changed.
fn restore(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    vault: &crate::vault::Vault,
    saved: Saved,
) -> Result<(), String> {
    let uuid = player.uuid();
    let mut slots = vec![None; SLOTS];
    let mut unreadable = SavedSlots::new();
    for (slot, text) in &saved.slots {
        match (slots.get_mut(*slot as usize), decode_own(host, text)) {
            (Some(cell), Some(stack)) => *cell = Some(stack),
            _ => unreadable.push((*slot, text.clone())),
        }
    }
    if !unreadable.is_empty() {
        vault.set_aside(uuid, &unreadable)?;
        eprintln!(
            "[tournament] {} stack(s) of {} no longer read: kept beside {}",
            unreadable.len(),
            saved.name,
            vault.path(uuid).display()
        );
    }
    write_slots(host, player, &slots)?;
    mark(host, player, false)?;
    refresh(host, player);
    player.set_game_mode(host, mode_of(saved.game_mode));
    if let Some(living) = host.living(player.entity()) {
        for e in &saved.effects {
            if let Some(key) = host.effect_key(&e.id) {
                let effect = ActiveEffect::new(
                    key,
                    e.duration,
                    e.amplifier,
                    e.ambient,
                    e.visible,
                    e.show_icon,
                );
                living.add_effect(host, &effect);
            }
        }
        let max = living.max_health(host).unwrap_or(20.0);
        living.set_health(host, saved.health.min(max));
    }
    player.set_food_level(host, saved.food);
    player.set_saturation(host, saved.saturation);
    player.set_exhaustion(host, saved.exhaustion);
    player.set_experience_levels(host, saved.xp_level);
    if let Some(needed) = player.xp_needed_for_next_level(host) {
        // Rounded: the points are whole, the progress a fraction of them.
        let points = (saved.xp_progress * needed as f32).round() as i32;
        player.set_experience_points(host, points.clamp(0, (needed - 1).max(0)));
    }
    let home = saved.place.clone();
    // Both are tried again on their own: the things are back, so this must not run twice. They go
    // before what is queued: a match called meanwhile saves anew, and must find this one noted.
    let noted = vault.returned(uuid, saved.clone());
    if !go(host, player, &home) {
        with(|s| {
            let until = s.game.now() + HOMEWARD;
            s.jobs.insert(0, (uuid, Job::Home(home, until)));
        });
    }
    if let Err(e) = noted {
        eprintln!("[tournament] {uuid:032x}: return not noted yet: {e}");
        with(|s| s.jobs.insert(0, (uuid, Job::Record(saved))));
    }
    Ok(())
}

/// Puts a player inside back when they have got out (a pearl, the void, a portal).
fn keep_in_place(host: &mut dyn ServerHost, player: PlayerRef) {
    let uuid = player.uuid();
    let Ok(here) = place(host, uuid) else {
        return;
    };
    let fell = with(|s| {
        let fell = s.role(uuid) == Some(Role::Fighting) && s.setup.is_too_low(here.pos);
        if fell {
            let out = s.game.defeated(uuid);
            s.outbox.extend(out);
        }
        fell
    });
    if fell == Some(true) {
        revive(host, uuid);
        return;
    }
    let back = with(|s| {
        if s.game.now() < s.inside.get(&uuid)?.settled_at {
            return None;
        }
        let role = s.role(uuid)?;
        let home = match (role, s.game.side(uuid)) {
            (Role::Done, _) | (_, None) => s.setup.spectator.as_ref()?,
            (_, Some(side)) => s.setup.spawns[side].as_ref()?,
        };
        let fine = here.dimension == home.dimension
            && match role {
                Role::Frozen => distance(here.pos, home.pos) < 1.0,
                Role::Fighting => s.setup.in_arena(here.pos, 4.0),
                Role::Done => distance(here.pos, home.pos) < STAND,
            };
        (!fine).then(|| home.clone())
    });
    if let Some(Some(place)) = back
        && is_alive(host, player)
    {
        go(host, player, &place);
    }
}

/// A player inside doesn't die: full health again.
pub fn revive(host: &mut dyn ServerHost, uuid: u128) {
    if let Some(player) = host.player(uuid)
        && let Some(living) = host.living(player.entity())
    {
        let max = living.max_health(host).unwrap_or(20.0);
        living.set_health(host, max);
        player.entity().clear_fire(host);
    }
}
