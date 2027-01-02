//! A single-elimination bracket. Players who have no opponent in the first round get a bye.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Match {
    pub players: [Option<u128>; 2],
    pub winner: Option<u128>,
    /// Decided. A decided match without a winner had nobody turn up.
    pub done: bool,
}

#[derive(Clone, Debug)]
pub struct Bracket {
    pub rounds: Vec<Vec<Match>>,
}

/// Where each seed starts, so that the byes (the missing last seeds) never meet each other.
fn seed_order(size: usize) -> Vec<usize> {
    let mut order = vec![0];
    while order.len() < size {
        let n = order.len() * 2;
        order = order.into_iter().flat_map(|s| [s, n - 1 - s]).collect();
    }
    order
}

impl Bracket {
    /// `players` in seeding order, at least two.
    pub fn new(players: &[u128]) -> Self {
        let size = players.len().max(2).next_power_of_two();
        let order = seed_order(size);
        let first = order
            .chunks(2)
            .map(|pair| Match {
                players: [players.get(pair[0]).copied(), players.get(pair[1]).copied()],
                ..Match::default()
            })
            .collect();
        let mut rounds: Vec<Vec<Match>> = vec![first];
        while rounds[rounds.len() - 1].len() > 1 {
            rounds.push(vec![Match::default(); rounds[rounds.len() - 1].len() / 2]);
        }
        let mut bracket = Self { rounds };
        bracket.advance();
        bracket
    }

    /// Settles the matches that need no fight and moves winners on.
    fn advance(&mut self) {
        for round in 0..self.rounds.len() {
            for index in 0..self.rounds[round].len() {
                if round > 0 {
                    let from = [0, 1].map(|n| self.rounds[round - 1][index * 2 + n].clone());
                    self.rounds[round][index].players = from.each_ref().map(|m| m.winner);
                    if !from.iter().all(|m| m.done) {
                        continue;
                    }
                }
                let m = &mut self.rounds[round][index];
                if !m.done && m.players.iter().flatten().count() < 2 {
                    m.winner = m.players.iter().flatten().next().copied();
                    m.done = true;
                }
            }
        }
    }

    /// The next match to fight: its round, its place in the round and its players.
    pub fn next(&self) -> Option<(usize, usize, [u128; 2])> {
        self.rounds.iter().enumerate().find_map(|(r, round)| {
            round
                .iter()
                .enumerate()
                .find_map(|(i, m)| match (m.done, m.players) {
                    (false, [Some(a), Some(b)]) => Some((r, i, [a, b])),
                    _ => None,
                })
        })
    }

    pub fn settle(&mut self, round: usize, index: usize, winner: Option<u128>) {
        let m = &mut self.rounds[round][index];
        m.winner = winner;
        m.done = true;
        self.advance();
    }

    pub fn is_final(&self, round: usize) -> bool {
        round + 1 == self.rounds.len()
    }

    pub fn champion(&self) -> Option<u128> {
        self.rounds.last()?.first()?.winner
    }

    pub fn round_name(&self, round: usize) -> String {
        match self.rounds.len() - round {
            1 => "Final".into(),
            2 => "Semi-final".into(),
            3 => "Quarter-final".into(),
            _ => format!("Round {}", round + 1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_size_ends_with_one_champion_after_n_minus_one_fights() {
        for n in 2..=32u128 {
            let players: Vec<u128> = (1..=n).collect();
            let mut bracket = Bracket::new(&players);
            let mut lost = std::collections::HashSet::new();
            let mut fights = 0;
            while let Some((round, index, [a, b])) = bracket.next() {
                assert!(!lost.contains(&a) && !lost.contains(&b), "{n} players");
                assert_ne!(a, b);
                lost.insert(a);
                bracket.settle(round, index, Some(b));
                fights += 1;
            }
            assert_eq!(fights, n - 1, "{n} players");
            let champion = bracket.champion().expect("a champion");
            assert!(!lost.contains(&champion));
            assert_eq!(lost.len() as u128, n - 1);
        }
    }

    #[test]
    fn five_players_have_three_byes_in_the_first_round() {
        let bracket = Bracket::new(&[1, 2, 3, 4, 5]);
        let fought: Vec<_> = bracket.rounds[0].iter().filter(|m| !m.done).collect();
        assert_eq!(fought.len(), 1);
        assert_eq!(fought[0].players, [Some(4), Some(5)]);
    }

    #[test]
    fn nobody_turning_up_gives_the_next_opponent_a_free_win() {
        let mut bracket = Bracket::new(&[1, 2, 3, 4]);
        let (r, i, _) = bracket.next().unwrap();
        bracket.settle(r, i, None);
        let (r, i, [a, _]) = bracket.next().unwrap();
        bracket.settle(r, i, Some(a));
        assert_eq!(bracket.next(), None);
        assert_eq!(bracket.champion(), Some(a));
    }
}
