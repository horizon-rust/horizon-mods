//! Work for a player another region holds (the SMP's `far.rs`, over the raw host).
//!
//! With `[regions] enabled = true` a server ticks several games at once, one per region, and a mod's hook runs in
//! the game that holds the player it is about. What reads of a far player (name, place) and sends to them (chat)
//! work from every game; their inventory and their menus are their region's. [`at`] runs a piece of work there:
//! now when this game holds the player, else at the start of the next tick of the game that does, through a
//! `schedule_entity_task`. With regions off one game holds everyone, and the work runs now.
//!
//! The work is a closure kept here under a token; `Hooks::scheduled_task` (lib.rs) hands the token back and the
//! closure runs with the host of the region. A job carrying a stack out of an inventory ([`at_guarded`]) also
//! carries what to do when it never runs: its `expire` then runs instead of the stack vanishing with the closure
//! (queued for the tick's sweep when the job could not even be scheduled, never inline: a caller scheduling it
//! may still hold the state the expiry needs) - it gives the stack back where it can and writes the rest down
//! (`invsee-lost` in `staff.log`). Expired jobs
//! are flushed by [`sweep_expired`], which the tick calls: not here, where a caller may still hold the mod's
//! state its expiry needs.

use mod_api::ServerHost;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// This mod's `[mod] id`: the `owner` of the tasks it schedules.
pub const OWNER: &str = "staff_tools";

/// A piece of work for the host of one region.
pub type Work = Box<dyn FnOnce(&mut dyn ServerHost) + Send>;

/// What runs, with the host that flushed it, when a guarded job never runs.
pub type Expire = Box<dyn FnOnce(&mut dyn ServerHost) + Send>;

/// How long a task may wait for its player before it is given up: the engine drops an entity task 100 ticks past
/// due when no game holds the entity (5 s), and this is the longer time after which a leftover closure is freed.
const GIVE_UP_MS: i64 = 30_000;

struct Job {
    made: i64,
    work: Work,
    expire: Option<Expire>,
}

static JOBS: Mutex<Option<HashMap<u64, Job>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);

fn jobs() -> std::sync::MutexGuard<'static, Option<HashMap<u64, Job>>> {
    let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    jobs.get_or_insert_with(HashMap::new);
    jobs
}

/// Whether a job made at `made` is given up by `now`.
fn expired(made: i64, now: i64) -> bool {
    now - made >= GIVE_UP_MS
}

/// Queues an expiry that could not be scheduled with its job: already given up, so the next sweep runs it.
fn queue_expired(expire: Expire, now: i64) {
    let token = NEXT.fetch_add(1, Relaxed);
    jobs().as_mut().expect("made").insert(
        token,
        Job {
            made: now - GIVE_UP_MS,
            work: Box::new(|_| {}),
            expire: Some(expire),
        },
    );
}

/// A job whose scheduling was refused is given up now: its work is dropped unrun and its expiry (if it has one)
/// is left for the next sweep.
fn give_up(map: &mut HashMap<u64, Job>, token: u64, now: i64) {
    if let Some(job) = map.get_mut(&token) {
        job.made = now - GIVE_UP_MS;
        job.work = Box::new(|_| {});
    }
}

/// Takes the jobs given up by `now` out of the table.
fn take_expired(now: i64) -> Vec<Job> {
    let mut jobs = jobs();
    let map = jobs.as_mut().expect("made");
    let late: Vec<u64> = map
        .iter()
        .filter(|(_, job)| expired(job.made, now))
        .map(|(token, _)| *token)
        .collect();
    late.into_iter().filter_map(|token| map.remove(&token)).collect()
}

/// Whether `host`'s game holds the online player: their connection, inventory and menus are here. True for every
/// online player with regions off.
pub fn holds(host: &dyn ServerHost, uuid: u128) -> bool {
    host.player(uuid).is_some_and(|p| p.selected_slot(host).is_some())
}

/// Whether the player is on the server, in this game or another region's.
pub fn is_online(host: &dyn ServerHost, uuid: u128) -> bool {
    host.player(uuid).is_some()
}

/// Flushes the jobs given up by now: their work is dropped unrun and their `expire`, if they have one, runs with
/// this host.
pub fn sweep_expired(host: &mut dyn ServerHost) {
    for mut job in take_expired(crate::store::now_ms()) {
        if let Some(expire) = job.expire.take() {
            expire(host);
        }
    }
}

fn later_boxed(
    host: &mut dyn ServerHost,
    uuid: u128,
    delay: u32,
    expire: Option<Expire>,
    work: Work,
) -> bool {
    let now = crate::store::now_ms();
    let Some(player) = host.player(uuid) else {
        // Never scheduled: queue the expiry for the tick's sweep rather than running it inline.
        if let Some(expire) = expire {
            queue_expired(expire, now);
        }
        return false;
    };
    let token = NEXT.fetch_add(1, Relaxed);
    jobs()
        .as_mut()
        .expect("made")
        .insert(token, Job { made: now, work, expire });
    match host.schedule_entity_task(player.entity(), delay.max(1), token) {
        Ok(Some(_)) => true,
        _ => {
            // Refused: the work will never run, so queue its expiry for the tick's sweep. One lock for the
            // whole change: `JOBS` is not reentrant, so taking it again while it is held would hang the tick.
            give_up(jobs().as_mut().expect("made"), token, now);
            false
        }
    }
}

/// Runs `work` in the game that holds the player `uuid` after `delay` ticks (at least one). False when the
/// player is not on, or the scheduler refused: `work` is dropped unrun.
pub fn later(
    host: &mut dyn ServerHost,
    uuid: u128,
    delay: u32,
    work: impl FnOnce(&mut dyn ServerHost) + Send + 'static,
) -> bool {
    later_boxed(host, uuid, delay, None, Box::new(work))
}

/// [`later`] for work carrying a stack out of an inventory: when the job never runs, `expire` runs instead, with
/// this host or the flushing one — queued for the next tick's sweep when it could not be scheduled — and false
/// is returned. The caller must not also fall back: `expire` is it.
pub fn later_guarded(
    host: &mut dyn ServerHost,
    uuid: u128,
    delay: u32,
    expire: impl FnOnce(&mut dyn ServerHost) + Send + 'static,
    work: impl FnOnce(&mut dyn ServerHost) + Send + 'static,
) -> bool {
    later_boxed(host, uuid, delay, Some(Box::new(expire)), Box::new(work))
}

/// Runs `work` where the player is: now when this game holds them, else at the start of the next tick of the game
/// that does. False (and `work` never runs) when the player is not on.
pub fn at(
    host: &mut dyn ServerHost,
    uuid: u128,
    work: impl FnOnce(&mut dyn ServerHost) + Send + 'static,
) -> bool {
    if holds(host, uuid) {
        work(host);
        return true;
    }
    later(host, uuid, 1, work)
}

/// [`at`] carrying a stack, as [`later_guarded`]: false means `expire` already ran.
pub fn at_guarded(
    host: &mut dyn ServerHost,
    uuid: u128,
    expire: impl FnOnce(&mut dyn ServerHost) + Send + 'static,
    work: impl FnOnce(&mut dyn ServerHost) + Send + 'static,
) -> bool {
    if holds(host, uuid) {
        work(host);
        return true;
    }
    later_guarded(host, uuid, 1, expire, work)
}

/// A scheduled task of this mod is due, in the game that holds its player: runs its work (its expiry, if it had
/// one, is let go).
pub fn due(host: &mut dyn ServerHost, token: u64) {
    let job = jobs().as_mut().expect("made").remove(&token);
    if let Some(job) = job {
        (job.work)(host);
    }
}

/// The world closes: nothing waiting runs in the next world, but a guarded job's expiry still runs here, so a
/// stack in flight is written down instead of vanishing with the world.
pub fn clear(host: &mut dyn ServerHost) {
    let taken: Vec<Job> = jobs()
        .as_mut()
        .expect("made")
        .drain()
        .map(|(_, job)| job)
        .collect();
    for mut job in taken {
        if let Some(expire) = job.expire.take() {
            expire(host);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_is_at_the_give_up_time() {
        assert!(!expired(1_000, 1_000 + GIVE_UP_MS - 1));
        assert!(expired(1_000, 1_000 + GIVE_UP_MS));
    }

    #[test]
    fn only_the_expired_jobs_are_taken() {
        let now = GIVE_UP_MS + 1_000;
        {
            let mut jobs = jobs();
            let map = jobs.as_mut().expect("made");
            map.insert(
                900_101,
                Job {
                    made: 1_000,
                    work: Box::new(|_| {}),
                    expire: Some(Box::new(|_| {})),
                },
            );
            map.insert(
                900_102,
                Job {
                    made: now,
                    work: Box::new(|_| {}),
                    expire: None,
                },
            );
        }
        let taken = take_expired(now);
        assert_eq!(taken.len(), 1, "the old job, not the new one");
        assert!(taken[0].expire.is_some(), "with its expiry to flush");
        let mut jobs = jobs();
        let map = jobs.as_mut().expect("made");
        assert!(!map.contains_key(&900_101), "gone from the table");
        assert!(map.remove(&900_102).is_some(), "the new job is still waiting");
    }

    #[test]
    fn a_refused_job_is_given_up_with_its_expiry_kept_and_its_work_dropped() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        let (worked, expired_ran) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (w, e) = (worked.clone(), expired_ran.clone());
        let now = 5 * GIVE_UP_MS;
        let mut map = HashMap::new();
        map.insert(
            1,
            Job {
                made: now,
                work: Box::new(move |_| w.store(true, SeqCst)),
                expire: Some(Box::new(move |_| e.store(true, SeqCst))),
            },
        );
        assert!(!expired(map[&1].made, now), "waiting while the scheduler is asked");
        give_up(&mut map, 1, now);
        // Done under the one lock the caller holds: nothing here takes `JOBS`, so a refusal cannot hang the tick.
        assert!(expired(map[&1].made, now), "the next sweep takes it");
        let mut job = map.remove(&1).expect("still there");
        assert!(job.expire.take().is_some(), "its expiry survived");
        assert!(!worked.load(SeqCst) && !expired_ran.load(SeqCst));
        // Its work was dropped: whatever it carried is the expiry's to give back.
        drop(job);
        assert!(!worked.load(SeqCst), "the work never ran");
    }
}
