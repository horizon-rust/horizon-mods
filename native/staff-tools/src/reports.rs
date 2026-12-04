//! `/report <player> <reason>` and `/reports`: reports appended to `reports.log` (one JSON object
//! a line, as the SMP wrote it), a reason required, one report every `cooldown_seconds`.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{config, store};

/// Reports kept in memory for `/reports` (the file keeps them all).
const KEEP: usize = 100;
pub const PAGE: usize = 8;
const DAY_MS: i64 = 86_400_000;

/// One report, as `reports.log` keeps it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub time: i64,
    /// Who reported (UUID, name).
    pub by: String,
    pub by_name: String,
    /// Who was reported (UUID, name).
    pub player: String,
    pub player_name: String,
    pub reason: String,
    /// Where the reporter stood, and the reported player if on.
    pub by_at: String,
    pub player_at: String,
}

impl Entry {
    /// Where to look: the reported player's place, else the reporter's.
    pub fn at(&self) -> &str {
        if self.player_at.is_empty() {
            &self.by_at
        } else {
            &self.player_at
        }
    }
}

/// Why a report isn't taken: a message key, and the wait for `report-wait`.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    pub key: &'static str,
    pub wait: String,
}

fn refused(key: &'static str) -> Refused {
    Refused {
        key,
        wait: String::new(),
    }
}

pub struct Reports {
    path: PathBuf,
    recent: VecDeque<Entry>,
    /// The last report of each player (this run).
    last: HashMap<u128, i64>,
}

impl Reports {
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("reports.log");
        let mut recent: VecDeque<Entry> = store::read_lines(&path).into();
        let extra = recent.len().saturating_sub(KEEP);
        recent.drain(..extra);
        Self {
            path,
            recent,
            last: HashMap::new(),
        }
    }

    /// Takes a report: `entry` without its reason, which `words` are.
    pub fn add(
        &mut self,
        config: &config::Reports,
        reporter: u128,
        reported: u128,
        mut entry: Entry,
        words: &str,
    ) -> Result<Entry, Refused> {
        if !config.enabled {
            return Err(refused("report-off"));
        }
        entry.reason = words
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(config.max_reason.max(1))
            .collect();
        if entry.reason.is_empty() {
            return Err(refused("report-reason"));
        }
        if reporter == reported {
            return Err(refused("report-self"));
        }
        if let Some(&last) = self.last.get(&reporter) {
            let wait = last + config.cooldown_seconds * 1000 - entry.time;
            if wait > 0 {
                return Err(Refused {
                    key: "report-wait",
                    wait: wait_text(wait),
                });
            }
        }
        store::append_line(&self.path, &entry).map_err(|e| {
            eprintln!("[staff-tools] a report couldn't be written: {e}");
            refused("report-failed")
        })?;
        self.last.insert(reporter, entry.time);
        self.recent.push_back(entry.clone());
        if self.recent.len() > KEEP {
            self.recent.pop_front();
        }
        Ok(entry)
    }

    pub fn newest(&self) -> impl Iterator<Item = &Entry> {
        self.recent.iter().rev()
    }

    /// Page `page` (from 1) of `size` rows, newest first: the page, how many, its rows.
    pub fn page(&self, page: usize, size: usize) -> (usize, usize, Vec<Entry>) {
        let pages = self.recent.len().div_ceil(size);
        let page = page.clamp(1, pages.max(1));
        let rows = self
            .newest()
            .skip((page - 1) * size)
            .take(size)
            .cloned()
            .collect();
        (page, pages, rows)
    }

    pub fn last_day(&self, now: i64) -> usize {
        self.recent.iter().filter(|e| e.time > now - DAY_MS).count()
    }

    /// Removes every report by or about `uuid`.
    pub fn purge(&mut self, uuid: u128) -> Result<usize, String> {
        let uuid = store::uuid_string(uuid);
        let about = |e: &Entry| e.by == uuid || e.player == uuid;
        let dropped = store::purge_lines(&self.path, about)?;
        self.recent.retain(|e| !about(e));
        Ok(dropped)
    }
}

/// `1 min 40 s`, `40 s`.
fn wait_text(ms: i64) -> String {
    let s = (ms + 999) / 1000;
    match (s / 60, s % 60) {
        (0, s) => format!("{s} s"),
        (m, 0) => format!("{m} min"),
        (m, s) => format!("{m} min {s} s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_and_two_minutes_between_reports_are_needed() {
        let dir = store::scratch("reports");
        let config = config::Reports::default();
        let mut reports = Reports::open(&dir);
        let at = |time| Entry {
            time,
            by_name: "Alex".into(),
            ..Entry::default()
        };
        let key = |r: Result<Entry, Refused>| r.unwrap_err().key;
        assert_eq!(
            key(reports.add(&config, 1, 2, at(0), "  ")),
            "report-reason"
        );
        assert_eq!(
            key(reports.add(&config, 1, 1, at(0), "spam")),
            "report-self"
        );
        let taken = reports.add(&config, 1, 2, at(0), "griefing my  house");
        assert_eq!(taken.unwrap().reason, "griefing my house");
        assert_eq!(
            reports
                .add(&config, 1, 2, at(20_000), "x")
                .unwrap_err()
                .wait,
            "1 min 40 s"
        );
        assert!(reports.add(&config, 1, 2, at(120_000), "again").is_ok());
        let again = Reports::open(&dir);
        let (page, pages, rows) = again.page(1, PAGE);
        assert_eq!((page, pages, rows.len()), (1, 1, 2));
        assert_eq!(rows[0].reason, "again", "newest first");
    }
}
