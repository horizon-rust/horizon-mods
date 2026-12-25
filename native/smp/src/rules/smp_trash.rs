// `/trash`: a chest menu to throw items away for good. A click on a stack of the inventory picks it, a click on a
// picked stack in the menu puts it back, and only the lava bucket destroys what is picked. The menu moves nothing,
// as a trade's: picked stacks stay in their owner's inventory and the menu shows copies, so closing it, leaving,
// dying or a server stop loses nothing. No game types (a stack is a type parameter). Also a module of this crate,
// for its tests.

use super::host::native_menu_inventory_slot;
use std::collections::HashMap;

pub const COMMANDS: [&str; 1] = ["trash"];

/// Rows of the menu: four of picked stacks and one with the bucket.
pub const ROWS: u8 = 5;
pub const SIZE: usize = ROWS as usize * 9;
/// The cells for picked stacks. Cell `n` only ever shows inventory slot `n`, so no pick moves when another is put
/// back, and a quick second click can't land on the wrong stack.
pub const CELLS: usize = 36;
/// Destroys the picked stacks.
pub const BUCKET: usize = CELLS + 4;

/// A player's open menu: its window, and the stack picked from each inventory slot, as it was then.
struct Open<S> {
    window: i32,
    picked: Vec<Option<S>>,
}

/// What a click asks of the glue.
#[derive(Clone, Debug, PartialEq)]
pub enum Act<S> {
    Nothing,
    /// Draw the menu again.
    Show,
    /// The bucket: empty these inventory slots and close the menu. `changed` picks are kept: they are no longer the
    /// stack the player picked (used, dropped, grown by a pickup).
    Destroy {
        stacks: Vec<(usize, S)>,
        changed: usize,
    },
}

/// The `/trash` menus open.
pub struct Trash<S> {
    open: HashMap<u128, Open<S>>,
}

impl<S> Default for Trash<S> {
    fn default() -> Self {
        Self {
            open: HashMap::new(),
        }
    }
}

impl<S: Clone + PartialEq> Trash<S> {
    /// `uuid`'s menu opened empty as `window`, in place of one still open.
    pub fn opened(&mut self, uuid: u128, window: i32) {
        let picked = vec![None; CELLS];
        self.open.insert(uuid, Open { window, picked });
    }

    /// Whether `window` is `uuid`'s open menu.
    pub fn owns(&self, uuid: u128, window: i32) -> bool {
        self.open.get(&uuid).is_some_and(|o| o.window == window)
    }

    /// `uuid`'s menu is gone, and its picks with it.
    pub fn forget(&mut self, uuid: u128) {
        self.open.remove(&uuid);
    }

    /// The stacks `uuid` picked, cell by cell.
    pub fn picked(&self, uuid: u128) -> &[Option<S>] {
        self.open.get(&uuid).map_or(&[], |o| &o.picked)
    }

    /// A click on `slot` of `uuid`'s menu or of their inventory below it, which holds `stacks` now.
    pub fn click(&mut self, uuid: u128, slot: i32, stacks: &[Option<S>]) -> Act<S> {
        let Some(open) = self.open.get_mut(&uuid) else {
            return Act::Nothing;
        };
        let now = |i: usize| stacks.get(i).cloned().flatten();
        if let Some(i) = native_menu_inventory_slot(SIZE, slot) {
            open.picked[i] = now(i);
            return Act::Show;
        }
        match usize::try_from(slot) {
            Ok(cell) if cell < CELLS => {
                open.picked[cell] = None;
                Act::Show
            }
            Ok(BUCKET) if open.picked.iter().any(Option::is_some) => {
                let picks = std::mem::take(&mut open.picked).into_iter().enumerate();
                self.forget(uuid);
                let (stacks, changed): (Vec<_>, Vec<_>) = picks
                    .filter_map(|(i, s)| Some((i, s?)))
                    .partition(|(i, s)| now(*i).as_ref() == Some(s));
                Act::Destroy {
                    stacks,
                    changed: changed.len(),
                }
            }
            _ => Act::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u128 = 1;
    const B: u128 = 2;
    type S = (&'static str, u32);

    const DIRT: S = ("dirt", 64);
    const STONE: S = ("stone", 12);
    const SWORD: S = ("sword", 1);
    /// Where a click on hotbar slot 0, and on the first two slots of the rows above it, lands.
    const HOTBAR_0: i32 = SIZE as i32 + 27;
    const MAIN_9: i32 = SIZE as i32;
    const MAIN_10: i32 = SIZE as i32 + 1;
    const EMPTY: i32 = BUCKET as i32;

    /// An inventory with dirt in slot 0, stone in 9 and a sword in 10, boots worn, and A's menu open as window 7
    /// with the three picked.
    fn three_picked() -> (Trash<S>, Vec<Option<S>>) {
        let mut inv = vec![None; 41];
        (inv[0], inv[9], inv[10]) = (Some(DIRT), Some(STONE), Some(SWORD));
        inv[36] = Some(("boots", 1));
        let mut t = Trash::default();
        t.opened(A, 7);
        for slot in [HOTBAR_0, MAIN_9, MAIN_10] {
            assert_eq!(t.click(A, slot, &inv), Act::Show);
        }
        (t, inv)
    }

    fn destroy(stacks: Vec<(usize, S)>, changed: usize) -> Act<S> {
        Act::Destroy { stacks, changed }
    }

    #[test]
    fn the_bucket_destroys_what_is_picked_once() {
        let (mut t, inv) = three_picked();
        let all = vec![(0, DIRT), (9, STONE), (10, SWORD)];
        assert_eq!(t.click(A, EMPTY, &inv), destroy(all, 0));
        assert!(!t.owns(A, 7));
        assert_eq!(t.click(A, EMPTY, &inv), Act::Nothing);
    }

    #[test]
    fn no_other_click_destroys() {
        for slot in (-999..200).filter(|&s| s != EMPTY) {
            let (mut t, inv) = three_picked();
            let act = t.click(A, slot, &inv);
            assert!(matches!(act, Act::Nothing | Act::Show), "slot {slot}");
        }
    }

    #[test]
    fn quick_clicks_put_back_the_stacks_they_were_aimed_at() {
        let (mut t, inv) = three_picked();
        // Dirt then stone, the second click sent before the menu was drawn again.
        t.click(A, 0, &inv);
        t.click(A, 9, &inv);
        assert_eq!(t.click(A, EMPTY, &inv), destroy(vec![(10, SWORD)], 0));
    }

    #[test]
    fn a_stack_that_changed_is_kept_and_moves_no_other_pick() {
        let (mut t, mut inv) = three_picked();
        // The dirt grew by a pickup, something else took the sword's slot, then the stone is put back.
        inv[0] = Some(("dirt", 65));
        inv[10] = Some(("diamond", 1));
        t.click(A, 9, &inv);
        assert_eq!(t.click(A, EMPTY, &inv), destroy(vec![], 2));
    }

    #[test]
    fn a_changed_stack_can_be_picked_again_as_it_is_now() {
        let (mut t, mut inv) = three_picked();
        inv[0] = Some(("dirt", 65));
        t.click(A, HOTBAR_0, &inv);
        assert_eq!(t.picked(A)[0], inv[0]);
    }

    #[test]
    fn nothing_picked_leaves_the_bucket_idle() {
        let (mut t, inv) = three_picked();
        t.opened(A, 8);
        // An empty slot of the inventory picks nothing.
        assert_eq!(t.click(A, MAIN_10 + 1, &inv), Act::Show);
        assert_eq!(t.click(A, EMPTY, &inv), Act::Nothing);
        assert!(t.owns(A, 8));
    }

    #[test]
    fn closing_keeps_everything_and_menus_are_each_players_own() {
        let (mut t, inv) = three_picked();
        assert!(t.owns(A, 7) && !t.owns(A, 8) && !t.owns(B, 7));
        assert_eq!(t.click(B, EMPTY, &inv), Act::Nothing);
        t.forget(A);
        assert!(!t.owns(A, 7) && t.picked(A).is_empty());
        assert_eq!(t.click(A, EMPTY, &inv), Act::Nothing);
    }
}
