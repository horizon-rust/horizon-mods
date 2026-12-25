//! `/trash` in the game: draws the menu of `smp_trash` and empties the slots its lava bucket was clicked for.

use super::{Provenance, Smp, tell};
use crate::{
    host::Game,
    smp_claims::count,
    smp_economy::{Out, Player},
    smp_store::uuid_string,
    smp_style::icons,
    smp_trash::{self, Act},
};
use mod_api::{ItemStack, Text};
use std::collections::BTreeMap;

/// The menu's items: copies of the picked stacks, then the bucket.
fn render(game: &Game<'_>, picked: &[Option<ItemStack>]) -> Vec<Option<ItemStack>> {
    let mut view = picked.to_vec();
    view.resize(smp_trash::CELLS, None);
    view.resize_with(smp_trash::SIZE, || {
        Some(game.button(icons::FILLER, " ", "gray"))
    });
    let stacks = picked.iter().flatten().count();
    let (icon, name, color, line) = if stacks == 0 {
        (
            "minecraft:bucket",
            "Nothing picked".into(),
            "gray",
            "Click stacks in your inventory to pick them.".into(),
        )
    } else {
        let items = picked.iter().flatten().map(|s| s.count() as usize).sum();
        (
            "minecraft:lava_bucket",
            format!("Destroy {}", count(stacks, "stack")),
            "red",
            format!("{}, gone for good.", count(items, "item")),
        )
    };
    view[smp_trash::BUCKET] = Some(game.with_lore(
        game.button(icon, &name, color),
        &[
            (line, "gray"),
            ("Close the menu to keep everything.".into(), "gray"),
        ],
    ));
    view
}

/// `/trash`: opens the empty menu.
pub(super) fn open(game: &mut Game<'_>, smp: &mut Smp, me: &Player) -> Vec<Out> {
    let items = render(game, &[]);
    match game.native_open_menu(me.uuid, smp_trash::ROWS, Text::literal("Trash"), items) {
        Some(window) => {
            smp.trash.opened(me.uuid, window);
            Vec::new()
        }
        None => vec![Out::Error("The menu couldn't open.".into())],
    }
}

/// A click in `uuid`'s `/trash` menu, or on their inventory below it.
pub(super) fn clicked(game: &mut Game<'_>, smp: &mut Smp, uuid: u128, slot: i32) {
    // None for a player held by another region: nothing can be read or destroyed there.
    let Some(mut stacks) = game.native_player_stacks(uuid) else {
        return;
    };
    // A stack the anti-dupe ledger holds is evidence: it can't be picked, nor destroyed if it was picked before.
    for stack in &mut stacks {
        stack.take_if(|s| s.held_in_quarantine());
    }
    match smp.trash.click(uuid, slot, &stacks) {
        Act::Nothing => {}
        Act::Show => {
            let items = render(game, smp.trash.picked(uuid));
            game.native_set_menu_items(uuid, items);
        }
        Act::Destroy { stacks, changed } => {
            let out = destroy(game, uuid, stacks, changed);
            game.native_close_menu(uuid);
            tell(game, uuid, out);
        }
    }
}

/// Empties the slots of `picked` and notes it in the server's log (for players who ask staff where their items went).
fn destroy(
    game: &mut Game<'_>,
    uuid: u128,
    picked: Vec<(usize, ItemStack)>,
    changed: usize,
) -> Vec<Out> {
    let (mut stacks, mut items) = (0, 0);
    let mut by_id: BTreeMap<String, u32> = BTreeMap::new();
    for (slot, stack) in picked {
        match game.set_slot(uuid, slot, None) {
            Ok(()) => {
                stacks += 1;
                items += stack.count() as usize;
                *by_id.entry(game.item_id(&stack)).or_default() += stack.count();
            }
            Err(e) => log::warn!("[smp] /trash {}: slot {slot}: {e}", uuid_string(uuid)),
        }
    }
    let mut out = Vec::new();
    if stacks > 0 {
        let what: Vec<String> = by_id.iter().map(|(id, n)| format!("{n} {id}")).collect();
        log::info!(
            "[smp] /trash {} ({}): {}",
            game.player_info(uuid).map_or_else(String::new, |p| p.name),
            uuid_string(uuid),
            what.join(", ")
        );
        out.push(Out::Reply(format!(
            "Destroyed {} ({}).",
            count(stacks, "stack"),
            count(items, "item")
        )));
    }
    if changed > 0 {
        out.push(Out::Error(format!(
            "Kept {} that changed after you picked.",
            count(changed, "stack")
        )));
    }
    out
}
