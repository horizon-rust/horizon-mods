//! The SMP's staff files, copied at the mod's first start: `vanish.json`, `reports.log` and
//! `last_positions.json` from `<world>/horizon-smp/`. The formats are the same; the SMP's files
//! stay where they are.

use std::path::Path;

use crate::store;

/// The folder of the SMP's files in the world's folder.
pub const SMP_DIR: &str = "horizon-smp";
const FILES: [&str; 3] = ["vanish.json", "reports.log", "last_positions.json"];
/// Written once the import has run, so it never runs again.
const MARKER: &str = "smp-imported";

/// Copies what the SMP has into `dir`, once. Never replaces a file of this mod's. Returns what
/// it copied; on a failure the marker isn't written, so the next start tries again.
pub fn from_smp(smp: &Path, dir: &Path) -> Result<Vec<&'static str>, String> {
    if dir.join(MARKER).exists() {
        return Ok(Vec::new());
    }
    let mut copied = Vec::new();
    for name in FILES {
        let to = dir.join(name);
        let from = smp.join(name);
        if to.exists() {
            continue;
        }
        match std::fs::read(&from) {
            Ok(bytes) => {
                store::write_atomic(&to, &bytes).map_err(|e| format!("{}: {e}", to.display()))?;
                copied.push(name);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", from.display())),
        }
    }
    store::write_atomic(&dir.join(MARKER), b"").map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lastpos::LastPositions, reports::Reports, vanish::Vanish};

    // The bytes SMP 0.36 writes, so a change here to what is read shows.
    const VANISH: &str = r#"{
  "vanished": {
    "00000000-0000-0000-0000-000000000001": "Alex"
  }
}
"#;
    const REPORT: &str = r#"{"time":1000,"by":"00000000-0000-0000-0000-000000000001","by_name":"Alex","player":"00000000-0000-0000-0000-000000000002","player_name":"Steve","reason":"griefing","by_at":"","player_at":"minecraft:overworld 1 2 3"}
"#;
    const LAST: &str = r#"{
  "00000000-0000-0000-0000-000000000002": {
    "name": "Steve",
    "dimension": "minecraft:the_nether",
    "x": 1.5,
    "y": 70.0,
    "z": -2.5,
    "at": 5000
  }
}
"#;

    #[test]
    fn smp_files_are_read_after_the_first_start_and_left_in_place() {
        let world = store::scratch("migrate");
        let smp = world.join(SMP_DIR);
        let dir = world.join("staff-tools");
        for (name, text) in [
            ("vanish.json", VANISH),
            ("reports.log", REPORT),
            ("last_positions.json", LAST),
        ] {
            store::write_atomic(&smp.join(name), text.as_bytes()).unwrap();
        }
        assert_eq!(from_smp(&smp, &dir).unwrap(), FILES);
        assert!(Vanish::open(&dir).unwrap().is(1));
        let reports = Reports::open(&dir);
        let newest = reports.newest().next().expect("the SMP's report");
        assert_eq!(
            (newest.by_name.as_str(), newest.reason.as_str()),
            ("Alex", "griefing")
        );
        let last = LastPositions::open(&dir).unwrap();
        let steve = last.get(2).expect("Steve's logoff");
        assert_eq!(
            (steve.dimension.as_str(), steve.x, steve.at),
            ("minecraft:the_nether", 1.5, 5000)
        );
        assert_eq!(
            std::fs::read_to_string(smp.join("vanish.json")).unwrap(),
            VANISH,
            "the SMP's file stays"
        );
        // Later starts import nothing, even what the SMP writes since.
        std::fs::remove_file(dir.join("vanish.json")).unwrap();
        assert!(from_smp(&smp, &dir).unwrap().is_empty());
        assert!(!dir.join("vanish.json").exists());
    }
}
