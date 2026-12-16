//! Pre-death snapshots: the last [`MAX_SNAPSHOTS`] deaths of each player, kept newest-first in
//! `deaths/<uuid>.json`, written atomically per player so region threads never race.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::store;

/// Maximum number of death snapshots kept per player.
pub const MAX_SNAPSHOTS: usize = 10;

/// Unique suffix for temporary files so concurrent writes across threads never collide.
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// One pre-death snapshot of a player's inventory, XP and position.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeathSnapshot {
    /// UTC epoch milliseconds when the player died.
    pub at: i64,
    /// Player UUID in canonical 8-4-4-4-12 lowercase hex.
    pub uuid: String,
    /// Player name at the time of death.
    pub name: String,
    /// Dimension key (e.g. `minecraft:overworld`, `minecraft:the_nether`).
    pub dimension: String,
    /// `[x, y, z]` coordinates at death.
    pub pos: [f64; 3],
    /// Death message translation key or cause when available (e.g. `death.attack.lava`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// Experience level before death.
    pub xp_level: i32,
    /// Progress toward the next level (`0.0..1.0`) before death.
    pub xp_progress: f32,
    /// Total experience points before death.
    #[serde(default)]
    pub xp_total: i32,
    /// Non-empty slots `(slot, network NBT hex)` for `0..36` main, `36..40` armour, `40` off hand.
    #[serde(default)]
    pub slots: Vec<(u32, String)>,
}

impl DeathSnapshot {
    /// Number of non-empty item stacks saved in this snapshot.
    pub fn item_count(&self) -> usize {
        self.slots.len()
    }
}

/// Per-player death snapshot store under `<data_dir>/deaths/<uuid>.json`.
///
/// Cloning shares the internal mutex so all region threads serialize read-modify-write updates
/// without holding the global mod state lock during disk I/O.
#[derive(Clone)]
pub struct Deaths {
    dir: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl Deaths {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.join("deaths"),
            lock: Arc::new(Mutex::new(())),
        }
    }

    fn path(&self, uuid: u128) -> PathBuf {
        self.dir.join(format!("{}.json", store::uuid_string(uuid)))
    }

    /// Reads the player's saved snapshots (newest first). Empty when none are stored.
    pub fn list(&self, uuid: u128) -> Result<Vec<DeathSnapshot>, String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        store::read_json(&self.path(uuid))
    }

    /// Returns the 1-based `#index` snapshot (`1` = newest), or `None` when out of range.
    pub fn get(&self, uuid: u128, index: usize) -> Result<Option<DeathSnapshot>, String> {
        if index == 0 {
            return Ok(None);
        }
        let snapshots = self.list(uuid)?;
        Ok(snapshots.into_iter().nth(index - 1))
    }

    /// Prepends `snapshot` as `#1` (newest), prunes beyond [`MAX_SNAPSHOTS`], and writes
    /// atomically to `deaths/<uuid>.json`.
    pub fn record(&self, uuid: u128, snapshot: DeathSnapshot) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.path(uuid);
        let mut snapshots: Vec<DeathSnapshot> = store::read_json_or_salvage(&path, |_| Vec::new())?;
        snapshots.insert(0, snapshot);
        snapshots.truncate(MAX_SNAPSHOTS);
        write_json_unique(&path, &snapshots)
    }

    /// Removes all saved death snapshots for `uuid` (for `/staff purge`), returning how many
    /// snapshots were deleted.
    pub fn purge(&self, uuid: u128) -> Result<usize, String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.path(uuid);
        if !path.exists() {
            return Ok(0);
        }
        let count = store::read_json::<Vec<DeathSnapshot>>(&path)
            .map(|v| v.len())
            .unwrap_or(1);
        fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(count)
    }
}

/// Converts normalized `xp_progress` (`0.0..1.0`) and `xp_needed_for_next_level` into integer
/// points for `PlayerRef::set_experience_points`, kept strictly below a full bar.
pub fn progress_points(progress: f32, needed: i32) -> i32 {
    if needed <= 0 || !progress.is_finite() {
        return 0;
    }
    let clamped = progress.clamp(0.0, 1.0);
    let raw = (clamped * needed as f32).floor() as i32;
    raw.clamp(0, needed.saturating_sub(1))
}

/// Writes JSON atomically using a per-call unique temporary file so concurrent writers never
/// collide on `.tmp`.
fn write_json_unique<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    write_atomic_unique(path, &bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn write_atomic_unique(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = dir.join(format!(".{name}.{}.{seq}.tmp", std::process::id()));
    {
        let mut file = File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&temp, path)?;
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(at: i64, level: i32, cause: Option<&str>) -> DeathSnapshot {
        DeathSnapshot {
            at,
            uuid: store::uuid_string(42),
            name: "Alex".into(),
            dimension: "minecraft:the_nether".into(),
            pos: [12.5, 64.0, -30.25],
            cause: cause.map(str::to_owned),
            xp_level: level,
            xp_progress: 0.45,
            xp_total: 1200,
            slots: vec![
                (0, "0a0000".into()),
                (39, "0a0100".into()),
                (40, "0a0200".into()),
            ],
        }
    }

    #[test]
    fn ring_buffer_caps_at_ten_and_orders_newest_first() {
        let dir = store::scratch("deaths-ring");
        let deaths = Deaths::new(&dir);

        for i in 1..=13i64 {
            deaths
                .record(42, sample(i * 1000, i as i32, Some("death.attack.lava")))
                .unwrap();
        }

        let list = deaths.list(42).unwrap();
        assert_eq!(list.len(), MAX_SNAPSHOTS);
        // #1 is newest (13), #10 is oldest kept (4); 1..=3 were pruned.
        assert_eq!(list[0].at, 13_000);
        assert_eq!(list[0].xp_level, 13);
        assert_eq!(list[9].at, 4_000);
        assert_eq!(list[9].xp_level, 4);

        assert_eq!(deaths.get(42, 0).unwrap(), None);
        assert_eq!(deaths.get(42, 1).unwrap().unwrap().at, 13_000);
        assert_eq!(deaths.get(42, 10).unwrap().unwrap().at, 4_000);
        assert_eq!(deaths.get(42, 11).unwrap(), None);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn snapshot_serialization_round_trips_all_fields() {
        let dir = store::scratch("deaths-roundtrip");
        let deaths = Deaths::new(&dir);
        let original = DeathSnapshot {
            at: 1_765_850_000_123,
            uuid: store::uuid_string(99),
            name: "Steve".into(),
            dimension: "minecraft:the_end".into(),
            pos: [-123.75, -64.5, 456.125],
            cause: Some("death.attack.outOfWorld".into()),
            xp_level: 37,
            xp_progress: 0.75,
            xp_total: 2450,
            slots: vec![
                (
                    0,
                    "0a080002696400186d696e6563726166743a6469616d6f6e645f73776f726400".into(),
                ),
                (36, "0a00".into()),
                (37, "0a00".into()),
                (38, "0a00".into()),
                (39, "0a00".into()),
                (40, "0a00".into()),
            ],
        };
        deaths.record(99, original.clone()).unwrap();

        // Reload via a fresh Deaths handle to verify disk persistence.
        let reloaded = Deaths::new(&dir).get(99, 1).unwrap().unwrap();
        assert_eq!(reloaded, original);
        assert_eq!(reloaded.item_count(), 6);

        let removed = deaths.purge(99).unwrap();
        assert_eq!(removed, 1);
        assert!(deaths.list(99).unwrap().is_empty());
        assert_eq!(deaths.purge(99).unwrap(), 0);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn concurrent_region_writes_do_not_corrupt_or_lose_files() {
        let dir = store::scratch("deaths-concurrent");
        let deaths = Deaths::new(&dir);
        let mut handles = Vec::new();
        for t in 0..4u128 {
            let store = deaths.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..6i64 {
                    // Half write to a shared player UUID, half to per-thread UUIDs.
                    store
                        .record(1, sample(t as i64 * 100 + i, i as i32, None))
                        .unwrap();
                    store
                        .record(100 + t, sample(i, i as i32, Some("death.attack.fall")))
                        .unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(deaths.list(1).unwrap().len(), MAX_SNAPSHOTS);
        for t in 0..4u128 {
            assert_eq!(deaths.list(100 + t).unwrap().len(), 6);
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn progress_points_clamps_to_valid_range() {
        assert_eq!(progress_points(0.0, 17), 0);
        assert_eq!(progress_points(0.5, 10), 5);
        assert_eq!(progress_points(0.999, 10), 9);
        assert_eq!(progress_points(1.0, 10), 9);
        assert_eq!(progress_points(-0.5, 10), 0);
        assert_eq!(progress_points(f32::NAN, 10), 0);
        assert_eq!(progress_points(0.5, 0), 0);
        assert_eq!(progress_points(0.5, 1), 0);
    }
}
