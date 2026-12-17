//! Pure Buried-Vein Wald CUSUM detector.
//!
//! The detector is deliberately independent of the server host. Region hooks can feed it
//! observations and queue the returned alerts through staff-tools' outbox without holding a
//! ServerHost borrow.

use std::collections::{HashMap, HashSet};
use serde::{Deserialize, Serialize};

const MAX_VEIN_BLOCKS: usize = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum Dimension { Overworld, Nether }

impl Dimension {
    pub fn parameters(self) -> (f64, f64) {
        match self {
            Self::Overworld => (0.0025, 0.05),
            Self::Nether => (0.0018, 0.045),
        }
    }

    pub fn scores(self) -> (f64, f64) {
        let (p0, p1) = self.parameters();
        ((1.0 - p1).ln() - (1.0 - p0).ln(), (p1 / p0).ln())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastVein {
    pub dimension: Dimension,
    pub position: [i32; 3],
    pub at: i64,
}

impl Default for Dimension {
    fn default() -> Self { Self::Overworld }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayerScore {
    pub cusum: f64,
    pub max_cusum: f64,
    pub rock_broken: u64,
    pub buried_veins: u64,
    pub exposed_veins: u64,
    pub last_vein: Option<LastVein>,
    pub alert_watermark: f64,
    pub placed_targets: HashSet<[i32; 3]>,
    pub counted_targets: HashSet<[i32; 3]>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct XrayState {
    pub players: HashMap<u128, PlayerScore>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    pub player: u128,
    pub dimension: Dimension,
    pub cusum: f64,
    pub buried_veins: u64,
    pub rock_broken: u64,
    pub position: [i32; 3],
}

impl XrayState {
    pub fn player(&mut self, player: u128) -> &mut PlayerScore {
        self.players.entry(player).or_default()
    }

    pub fn reset(&mut self, player: u128) {
        self.players.remove(&player);
    }

    pub fn mark_target_placed(&mut self, player: u128, position: [i32; 3]) {
        self.player(player).placed_targets.insert(position);
    }

    /// Apply one underground solid break. Returns an alert only when a repeat watermark is crossed.
    pub fn rock_break(
        &mut self,
        player: u128,
        dimension: Dimension,
        position: [i32; 3],
        now: i64,
        target_vein: Option<&[[i32; 3]]>,
        exposed: bool,
        alert_threshold: f64,
        repeat_step: f64,
    ) -> Option<Alert> {
        let state = self.player(player);
        let (d_rock, d_vein) = dimension.scores();
        state.cusum = (state.cusum + d_rock).max(0.0);
        state.rock_broken += 1;
        let mut discovered = false;
        if let Some(vein) = target_vein {
            let fresh: Vec<[i32; 3]> = vein.iter().copied()
                .filter(|p| !state.counted_targets.contains(p) && !state.placed_targets.contains(p))
                .take(MAX_VEIN_BLOCKS)
                .collect();
            if !fresh.is_empty() {
                discovered = true;
                for p in fresh { state.counted_targets.insert(p); }
                if exposed {
                    state.exposed_veins += 1;
                } else {
                    state.buried_veins += 1;
                    state.cusum = (state.cusum + d_vein).max(0.0);
                    state.max_cusum = state.max_cusum.max(state.cusum);
                    state.last_vein = Some(LastVein { dimension, position, at: now });
                }
            }
        }
        if !discovered || exposed { return None; }
        let step = repeat_step.max(f64::EPSILON);
        if state.cusum >= alert_threshold
            && state.cusum >= alert_threshold + state.alert_watermark * step
        {
            state.alert_watermark = ((state.cusum - alert_threshold) / step).floor() + 1.0;
            return Some(Alert { player, dimension, cusum: state.cusum,
                buried_veins: state.buried_veins, rock_broken: state.rock_broken, position });
        }
        None
    }

    pub fn direct_target_break(&mut self, player: u128, vein: &[[i32; 3]]) {
        let state = self.player(player);
        for p in vein.iter().copied().take(MAX_VEIN_BLOCKS) {
            if !state.placed_targets.contains(&p) { state.counted_targets.insert(p); }
        }
    }

    pub fn alert_watermark(&self, player: u128) -> f64 {
        self.players.get(&player).map_or(0.0, |s| s.alert_watermark)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buried(s: &mut XrayState, n: u128, i: i32) -> Option<Alert> {
        s.rock_break(n, Dimension::Overworld, [i, 0, 0], i.into(), &[[i, 1, 0], [i, 1, 1], [i, 1, 2], [i, 1, 3]], false, 15.0, 15.0)
    }

    #[test]
    fn exposed_cave_veins_score_zero() {
        let mut s = XrayState::default();
        assert!(buried(&mut s, 1, 1).is_none());
        s.rock_break(1, Dimension::Overworld, [2,0,0], 2, &[[2,1,0]], true, 15.0, 15.0);
        let p = &s.players[&1];
        assert_eq!(p.cusum, 0.0);
        assert_eq!(p.exposed_veins, 1);
    }

    #[test]
    fn buried_vein_counted_once_and_triggers_alert_at_threshold() {
        let mut s = XrayState::default();
        let mut alerts = 0;
        for i in 0..6 { if buried(&mut s, 1, i).is_some() { alerts += 1; } }
        assert_eq!(s.players[&1].buried_veins, 6);
        assert_eq!(alerts, 1);
    }

    #[test]
    fn silk_touch_placed_ore_is_ignored() {
        let mut s = XrayState::default();
        s.mark_target_placed(1, [1,1,0]);
        s.rock_break(1, Dimension::Overworld, [1,0,0], 0, &[[1,1,0]], false, 15.0, 15.0);
        assert_eq!(s.players[&1].buried_veins, 0);
        assert_eq!(s.players[&1].cusum, 0.0);
    }

    #[test]
    fn legit_strip_mining_stays_far_below_threshold() {
        let mut s = XrayState::default();
        for i in 0..5000 { s.rock_break(1, Dimension::Overworld, [i,0,0], i.into(), None, false, 15.0, 15.0); }
        assert!(s.players[&1].max_cusum < 10.0);
    }

    #[test]
    fn nether_ancient_debris_tracks_independently() {
        let mut s = XrayState::default();
        s.rock_break(1, Dimension::Nether, [0,0,0], 0, &[[0,1,0]], false, 15.0, 15.0);
        assert_eq!(s.players[&1].buried_veins, 1);
        assert!(s.players[&1].cusum > 3.0);
    }

    #[test]
    fn persistence_round_trip() {
        let mut s = XrayState::default();
        buried(&mut s, 7, 42);
        let bytes = serde_json::to_vec(&s).unwrap();
        let restored: XrayState = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(s, restored);
    }
}
