//! The steps of a trade between two regions that touch inventories and money, apart from the game, so that what
//! they promise can be tested: nobody ends up with both offers, nobody with neither, and the money moves once.
//!
//! Between regions no one game holds both inventories, so a trade is a series of tasks (`glue.rs`): A's offer comes
//! out where A is, B's goes out and A's goes in where B is, B's offer goes into A where A is. The rules here:
//!
//! * Nothing is paid until both offers are out of their inventories and A's can go into B's: the money moves in
//!   [`take_b`], at the point where every way back is still open. A payment that fails (a player spent it since the
//!   click) refuses the trade with both offers going home.
//! * From the payment on, the trade is made, and what is left is delivery. A stack is delivered with
//!   [`undelivered`] and the mail: into the inventory where its new owner is, else into their mail (`/ah claim`), which is
//!   written to disk, so that a player who left, a full inventory, a region that never runs the task or a world
//!   closing do not make a stack vanish, and nobody keeps what they were not given.
//! * What was refused before the payment goes back to the player it came from, the same way.

/// One player's inventory, in the game that holds them.
pub trait Inventory<S> {
    /// Takes this player's offer out, if all of it is still there and `incoming` will fit once it is out.
    fn take(&mut self, incoming: &[S]) -> Result<(), String>;
    /// Puts `stacks` in, every one whole or none.
    fn put(&mut self, stacks: &[S]) -> Result<(), String>;
}

/// Stacks that are in no inventory and are owed to side `side` (0 is A, who clicked first, 1 is B).
#[derive(Clone, Debug, PartialEq)]
pub struct Owed<S> {
    pub side: usize,
    pub stacks: Vec<S>,
}

/// Why a trade was refused, and who is to be named with it: the side whose inventory said no, if it was one.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    pub side: Option<usize>,
    pub why: String,
}

/// What step 2 (B's game) came to.
#[derive(Clone, Debug, PartialEq)]
pub enum Taken<S> {
    /// Nothing was paid and nothing stays out: `owed` goes home (A's offer, which was already out of A, and B's if
    /// it came out). The trade is refused.
    Refused {
        refusal: Refusal,
        owed: Vec<Owed<S>>,
    },
    /// The money moved and B holds A's offer, or it is owed to B in `owed`. B's offer is in hand for A (step 3).
    Paid { owed: Vec<Owed<S>> },
}

/// Step 2, where B is, with A's offer already out of A. `pay` moves the money and is called exactly once, only
/// when B's offer is out and A's fits, and only here.
pub fn take_b<S: Clone>(
    b: &mut impl Inventory<S>,
    offers: &[Vec<S>; 2],
    pay: impl FnOnce() -> Result<(), String>,
) -> Taken<S> {
    let home = |first: bool| {
        let mut owed = vec![Owed {
            side: 0,
            stacks: offers[0].clone(),
        }];
        if first {
            owed.insert(
                0,
                Owed {
                    side: 1,
                    stacks: offers[1].clone(),
                },
            );
        }
        owed
    };
    if let Err(why) = b.take(&offers[0]) {
        return Taken::Refused {
            refusal: Refusal { side: Some(1), why },
            owed: home(false),
        };
    }
    if let Err(why) = pay() {
        return Taken::Refused {
            refusal: Refusal { side: None, why },
            owed: home(true),
        };
    }
    // Room was checked when B's offer came out, in this same task: a refusal here is a host fault, and the stacks
    // are B's by the trade, so they are delivered like any other.
    let owed = match b.put(&offers[0]) {
        Ok(()) => Vec::new(),
        Err(_) => vec![Owed {
            side: 1,
            stacks: offers[0].clone(),
        }],
    };
    Taken::Paid { owed }
}

/// Delivers `stacks` into the inventory when it takes them whole (every one or none). `Some(stacks)` back means
/// they did not go in (a full inventory, a player who is not on) and are the caller's to put into the mail, which
/// is kept on disk and needs no player and no game.
pub fn undelivered<'s, S>(
    inventory: Option<&mut impl Inventory<S>>,
    stacks: &'s [S],
) -> Option<&'s [S]> {
    match inventory {
        Some(inventory) if inventory.put(stacks).is_ok() => None,
        _ => Some(stacks),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An inventory of whole stacks (each a number), `room` free cells.
    struct Bag {
        cells: Vec<u32>,
        room: usize,
        offer_slots: Vec<u32>,
        /// Refuses every put, as a host that fails.
        broken: bool,
    }

    impl Inventory<u32> for Bag {
        fn take(&mut self, incoming: &[u32]) -> Result<(), String> {
            if !self.offer_slots.iter().all(|s| self.cells.contains(s)) {
                return Err("no longer holds their offer".into());
            }
            let freed = self.offer_slots.len();
            if incoming.len() > self.room + freed {
                return Err("has no room".into());
            }
            self.cells.retain(|c| !self.offer_slots.contains(c));
            self.room += freed;
            Ok(())
        }
        fn put(&mut self, stacks: &[u32]) -> Result<(), String> {
            if self.broken || stacks.len() > self.room {
                return Err("no room".into());
            }
            self.room -= stacks.len();
            self.cells.extend_from_slice(stacks);
            Ok(())
        }
    }

    /// Everything the world holds: both inventories, both mails and the money, to check what is kept.
    struct World {
        bags: [Bag; 2],
        mail: [Vec<u32>; 2],
        coins: [i64; 2],
        paid: u32,
    }

    impl World {
        fn new(a_room: usize, b_room: usize) -> Self {
            // A offers stack 1 and keeps 2; B offers stack 10 and keeps 20.
            World {
                bags: [
                    Bag {
                        cells: vec![1, 2],
                        room: a_room,
                        offer_slots: vec![1],
                        broken: false,
                    },
                    Bag {
                        cells: vec![10, 20],
                        room: b_room,
                        offer_slots: vec![10],
                        broken: false,
                    },
                ],
                mail: [vec![], vec![]],
                coins: [100, 100],
                paid: 0,
            }
        }

        /// Every stack and coin the two players have, wherever it is.
        fn all(&self) -> (Vec<u32>, i64) {
            let mut stacks: Vec<u32> = self
                .bags
                .iter()
                .flat_map(|b| b.cells.clone())
                .chain(self.mail.iter().flatten().copied())
                .collect();
            stacks.sort();
            (stacks, self.coins.iter().sum())
        }

        fn deliver(&mut self, owed: Vec<Owed<u32>>, present: [bool; 2]) {
            for o in owed {
                let World { bags, mail, .. } = self;
                let bag = present[o.side].then_some(&mut bags[o.side]);
                if let Some(rest) = undelivered(bag, &o.stacks) {
                    mail[o.side].extend_from_slice(rest);
                }
            }
        }
    }

    const OFFERS: [[u32; 1]; 2] = [[1], [10]];

    fn offers() -> [Vec<u32>; 2] {
        [OFFERS[0].to_vec(), OFFERS[1].to_vec()]
    }

    /// The three steps, as `glue.rs` runs them, with `present` saying who is on when a stack is delivered and
    /// `b_spent` that B spent their money since the click. Money: A pays B 30.
    fn trade(w: &mut World, present: [bool; 2], b_spent: bool) -> Result<(), Refusal> {
        // Step 1 (A's game): A's offer out, if B's will fit.
        w.bags[0]
            .take(&OFFERS[1])
            .map_err(|why| Refusal { side: Some(0), why })?;
        // Step 2 (B's game).
        let offers = offers();
        let coins = &mut w.coins;
        let paid = &mut w.paid;
        let pay = || {
            if b_spent {
                return Err("one of you no longer has the money offered".into());
            }
            coins[0] -= 30;
            coins[1] += 30;
            *paid += 1;
            Ok(())
        };
        match take_b(&mut w.bags[1], &offers, pay) {
            Taken::Refused { refusal, owed } => {
                w.deliver(owed, present);
                Err(refusal)
            }
            Taken::Paid { owed } => {
                w.deliver(owed, present);
                // Step 3 (A's game): B's offer to A.
                w.deliver(
                    vec![Owed {
                        side: 0,
                        stacks: offers[1].clone(),
                    }],
                    present,
                );
                Ok(())
            }
        }
    }

    fn start() -> (Vec<u32>, i64) {
        World::new(1, 1).all()
    }

    #[test]
    fn a_trade_that_goes_through_swaps_the_offers_and_pays_once() {
        let mut w = World::new(1, 1);
        assert_eq!(trade(&mut w, [true, true], false), Ok(()));
        assert!(w.bags[0].cells.contains(&10) && !w.bags[0].cells.contains(&1));
        assert!(w.bags[1].cells.contains(&1) && !w.bags[1].cells.contains(&10));
        assert_eq!((w.coins, w.paid), ([70, 130], 1));
        assert_eq!(w.all(), start());
    }

    #[test]
    fn a_player_who_has_no_room_refuses_the_trade_with_nothing_moved() {
        // A's first step: B's offer will not fit.
        let mut w = World::new(0, 1);
        w.bags[0].offer_slots = vec![];
        let before = w.all();
        let refusal = trade(&mut w, [true, true], false).unwrap_err();
        assert_eq!(refusal.side, Some(0));
        assert_eq!((w.coins, w.paid), ([100, 100], 0), "no money moved");
        assert_eq!(w.all(), before);
        // B's step: A's offer will not fit B.
        let mut w = World::new(1, 0);
        w.bags[1].offer_slots = vec![];
        let before = w.all();
        let refusal = trade(&mut w, [true, true], false).unwrap_err();
        assert_eq!(refusal.side, Some(1));
        assert_eq!((w.coins, w.paid), ([100, 100], 0));
        assert_eq!(w.all(), before);
        assert!(w.bags[0].cells.contains(&1), "A's offer went back to A");
    }

    #[test]
    fn a_payment_that_fails_sends_both_offers_home_and_moves_no_money() {
        let mut w = World::new(1, 1);
        let refusal = trade(&mut w, [true, true], true).unwrap_err();
        assert_eq!(refusal.side, None);
        assert!(refusal.why.contains("money"));
        assert_eq!((w.coins, w.paid), ([100, 100], 0));
        assert!(w.bags[0].cells.contains(&1) && w.bags[1].cells.contains(&10));
        assert_eq!(w.all(), start());
    }

    #[test]
    fn a_player_who_left_before_delivery_has_their_stacks_in_the_mail_not_the_other_player() {
        // B is gone when A's offer is given back after a failed payment: it is A's, in A's mail.
        let mut w = World::new(1, 1);
        trade(&mut w, [false, true], true).unwrap_err();
        assert_eq!(w.mail[0], [1], "A's offer waits in A's mail");
        assert!(!w.bags[1].cells.contains(&1), "B never holds A's offer");
        assert_eq!(w.all(), start());

        // A is gone when B's offer arrives after the payment: it is A's by the trade, in A's mail; B has A's offer
        // and has paid, and nobody holds both.
        let mut w = World::new(1, 1);
        assert_eq!(trade(&mut w, [false, true], false), Ok(()));
        assert_eq!(w.mail[0], [10], "B's offer waits in A's mail");
        assert!(w.bags[1].cells.contains(&1) && !w.bags[1].cells.contains(&10));
        assert_eq!((w.coins, w.paid), ([70, 130], 1));
        assert_eq!(w.all(), start());
    }

    #[test]
    fn a_refused_delivery_goes_to_the_mail_and_no_stack_is_kept_twice() {
        // A's inventory refuses B's offer in step 3: it waits in A's mail.
        let mut w = World::new(1, 1);
        w.bags[0].broken = true;
        let out = trade(&mut w, [true, true], false);
        assert_eq!(
            out,
            Ok(()),
            "the trade stands: B has paid and holds A's offer"
        );
        assert_eq!(w.mail[0], [10]);
        assert_eq!(w.bags[1].cells.iter().filter(|&&c| c == 10).count(), 0);
        assert_eq!(w.all(), start());

        // B's inventory refuses the put of A's offer after the payment: it is B's, in B's mail.
        let mut w = World::new(1, 1);
        w.bags[1].broken = true;
        assert_eq!(trade(&mut w, [true, true], false), Ok(()));
        assert_eq!(w.mail[1], [1]);
        assert_eq!(w.all(), start());
    }

    #[test]
    fn the_payment_is_asked_only_when_both_offers_are_out() {
        // B no longer holds their offer: the money is never asked for.
        let mut w = World::new(1, 1);
        w.bags[1].cells.retain(|c| *c != 10);
        let mut asked = 0;
        let outcome = take_b(&mut w.bags[1], &offers(), || {
            asked += 1;
            Ok(())
        });
        assert_eq!(asked, 0);
        assert!(matches!(
            outcome,
            Taken::Refused {
                refusal: Refusal { side: Some(1), .. },
                ..
            }
        ));
    }
}
