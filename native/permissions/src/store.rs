//! The mod's state and its files, in `horizon-mod-data/permissions/`: `permissions.toml` (roles
//! and tracks), `users/<uuid>.json` (a player's own roles, nodes and values; loaded when first
//! asked, so offline players answer too) and `audit.log` (every change, appended).

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use mod_api::{NodeDefault, PermissionValueType};

use crate::messages::Messages;
use crate::model::{Config, User, parse_uuid, uuid_string};

/// A chest menu a player has open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuView {
    pub window: i32,
    pub subject: Subject,
    pub page: usize,
}

/// Whose nodes a menu shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    User(u128, String),
    Role(String),
}

pub struct State {
    pub dir: PathBuf,
    pub config: Config,
    /// Why `permissions.toml` didn't load: nothing is written until it does.
    pub broken: Option<String>,
    pub messages: Messages,
    users: HashMap<u128, User>,
    /// The nodes the server has asked about, with their defaults.
    pub seen: BTreeMap<(String, PermissionValueType), NodeDefault>,
    /// Whether the server asked this mod's handler anything: it is the selected one.
    pub asked: bool,
    pub dedicated: bool,
    pub menus: HashMap<u128, MenuView>,
    pub ticks: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

thread_local! {
    /// Whether this thread is inside `with`.
    static INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` on the state, once it is loaded. Never call the host inside: a host call may ask this
/// mod's handler, which takes the state too. A call from inside another is refused (None, and a
/// log line) rather than hanging the server's tick.
pub fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    if INSIDE.with(|inside| inside.replace(true)) {
        eprintln!("[permissions] bug: the state was asked for while it was in use; refused");
        return None;
    }
    /// Clears the flag on the way out, a panic included.
    struct Leave;
    impl Drop for Leave {
        fn drop(&mut self) {
            INSIDE.with(|inside| inside.set(false));
        }
    }
    let _leave = Leave;
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_mut().map(f)
}

/// Loads the state from `dir` for a server that is starting: nothing of an earlier start is kept.
pub fn load(dir: PathBuf, messages: Messages) {
    let (config, broken) = match read_config(&dir) {
        Ok(Some(config)) => (config, None),
        Ok(None) => (Config::defaults(), None),
        Err(e) => {
            eprintln!(
                "[permissions] {}: {e}; no roles apply until it loads",
                dir.join(CONFIG).display()
            );
            (Config::default(), Some(e))
        }
    };
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(State {
        dir,
        config,
        broken,
        messages,
        users: HashMap::new(),
        seen: BTreeMap::new(),
        asked: false,
        dedicated: false,
        menus: HashMap::new(),
        ticks: 0,
    });
}

const CONFIG: &str = "permissions.toml";

fn read_config(dir: &Path) -> Result<Option<Config>, String> {
    match std::fs::read_to_string(dir.join(CONFIG)) {
        Ok(source) => Config::parse(&source).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Writes `bytes` to `path` through a temporary file, so a crash never leaves half a file.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

impl State {
    fn user_path(&self, uuid: u128) -> PathBuf {
        self.dir
            .join("users")
            .join(format!("{}.json", uuid_string(uuid)))
    }

    /// The player's own settings, read from their file the first time (expired entries dropped).
    pub fn user(&mut self, uuid: u128) -> &mut User {
        if !self.users.contains_key(&uuid) {
            let path = self.user_path(uuid);
            let mut user = match std::fs::read_to_string(&path) {
                Ok(source) => serde_json::from_str(&source).unwrap_or_else(|e| {
                    eprintln!("[permissions] {}: {e}; read as empty", path.display());
                    User::default()
                }),
                Err(_) => User::default(),
            };
            user.prune(crate::resolve::now());
            self.users.insert(uuid, user);
        }
        self.users.get_mut(&uuid).expect("inserted above")
    }

    /// The roles and the player's settings together, for an answer.
    pub fn view(&mut self, uuid: u128) -> (&Config, &User) {
        self.user(uuid);
        (&self.config, &self.users[&uuid])
    }

    /// Reads `permissions.toml` and `messages.toml` again. A file that doesn't load changes
    /// nothing.
    pub fn reload(&mut self, messages: Messages) -> Result<(), String> {
        let config = read_config(&self.dir)?.unwrap_or_else(Config::defaults);
        self.config = config;
        self.broken = None;
        self.messages = messages;
        self.users.clear();
        Ok(())
    }

    /// Writes the player's file, or removes it once it says nothing.
    pub fn save_user(&mut self, uuid: u128) -> Result<(), String> {
        self.writable()?;
        let path = self.user_path(uuid);
        let user = self.user(uuid).clone();
        if user.is_empty() {
            return match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        let json = serde_json::to_vec_pretty(&user).map_err(|e| e.to_string())?;
        write_atomic(&path, &json)
    }

    pub fn save_config(&self) -> Result<(), String> {
        self.writable()?;
        write_atomic(&self.dir.join(CONFIG), self.config.write().as_bytes())
    }

    /// Writes the default roles the first time a dedicated server starts.
    pub fn write_defaults_if_missing(&self) {
        if self.broken.is_none() && !self.dir.join(CONFIG).exists() {
            match self.save_config() {
                Ok(()) => eprintln!(
                    "[permissions] wrote the default roles to {}",
                    self.dir.join(CONFIG).display()
                ),
                Err(e) => eprintln!("[permissions] couldn't write {CONFIG}: {e}"),
            }
        }
    }

    pub fn writable(&self) -> Result<(), String> {
        match &self.broken {
            Some(e) => Err(format!("{CONFIG} didn't load: {e}")),
            None => Ok(()),
        }
    }

    /// Appends one change to `audit.log`.
    pub fn audit(&self, actor: &str, change: &str) {
        let line = format!("{} {actor}: {change}\n", timestamp(crate::resolve::now()));
        let path = self.dir.join("audit.log");
        let written = std::fs::create_dir_all(&self.dir).and_then(|()| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?
                .write_all(line.as_bytes())
        });
        if let Err(e) = written {
            eprintln!("[permissions] {}: {e}", path.display());
        }
        eprint!("[permissions] {line}");
    }

    /// `audit.log`'s lines, newest first.
    pub fn audit_lines(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.dir.join("audit.log")).unwrap_or_default();
        text.lines().rev().map(str::to_owned).collect()
    }

    /// The players with a file of their own, by UUID.
    pub fn user_files(&self) -> Vec<u128> {
        std::fs::read_dir(self.dir.join("users"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                parse_uuid(name.strip_suffix(".json")?)
            })
            .collect()
    }

    /// A player with a file of their own, by the name last seen (any case).
    pub fn find_by_name(&mut self, name: &str) -> Option<u128> {
        let cached = self
            .users
            .iter()
            .find(|(_, u)| u.name.eq_ignore_ascii_case(name))
            .map(|(id, _)| *id);
        cached.or_else(|| {
            self.user_files()
                .into_iter()
                .find(|id| self.user(*id).name.eq_ignore_ascii_case(name))
        })
    }

    /// The players held in memory (online ones, and those asked about).
    pub fn cached_users(&self) -> impl Iterator<Item = (&u128, &User)> {
        self.users.iter()
    }

    /// Drops whatever expired by `now`, writing the files: the players and whether a role changed.
    pub fn expire(&mut self, now: u64) -> (Vec<u128>, bool) {
        let due: Vec<u128> = self
            .users
            .iter()
            .filter(|(_, u)| u.next_expiry().is_some_and(|t| t <= now))
            .map(|(id, _)| *id)
            .collect();
        for uuid in &due {
            let user = self.user(*uuid);
            let name = user.name.clone();
            user.prune(now);
            if let Err(e) = self.save_user(*uuid) {
                eprintln!("[permissions] couldn't save {name}: {e}");
            }
            self.audit(
                "expiry",
                &format!(
                    "{name} ({}): temporary roles or nodes expired",
                    uuid_string(*uuid)
                ),
            );
        }
        let mut roles_changed = false;
        for (name, role) in &mut self.config.roles {
            let before = role.permissions.len();
            role.permissions.retain(|g| g.live(now));
            if role.permissions.len() != before {
                roles_changed = true;
                eprintln!("[permissions] role {name}: temporary nodes expired");
            }
        }
        if roles_changed {
            if let Err(e) = self.save_config() {
                eprintln!("[permissions] couldn't save {CONFIG}: {e}");
            }
            self.audit("expiry", "temporary role nodes expired");
        }
        (due, roles_changed)
    }
}

/// Unix seconds as `2026-12-04T10:00:00Z`.
pub fn timestamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Grant, Membership};

    /// The tests share the one state.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/test-scratch")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_player_file_round_trips_and_an_empty_one_is_removed() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = scratch("users");
        load(dir.clone(), Messages::default());
        let uuid = 0xabcd_u128;
        with(|s| {
            let user = s.user(uuid);
            user.name = "Alex".into();
            user.roles.push(Membership {
                role: "mod".into(),
                expires: None,
            });
            user.permissions
                .push(Grant::new("smp.eco", false, Some(u64::MAX)));
            s.save_user(uuid).unwrap();
            s.save_config().unwrap();
        });
        // A fresh load reads it back from disk.
        load(dir.clone(), Messages::default());
        with(|s| {
            assert_eq!(s.find_by_name("alex"), Some(uuid));
            let user = s.user(uuid).clone();
            assert_eq!(user.roles[0].role, "mod");
            assert_eq!(
                user.permissions,
                [Grant::new("smp.eco", false, Some(u64::MAX))]
            );
            assert_eq!(s.config, Config::defaults());
            *s.user(uuid) = User::default();
            s.save_user(uuid).unwrap();
            assert!(s.user_files().is_empty());
        });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_config_is_never_overwritten() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = scratch("broken");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(CONFIG), "[roles.x]\nweight = \"heavy\"").unwrap();
        load(dir.clone(), Messages::default());
        with(|s| {
            assert!(s.broken.is_some());
            assert!(s.config.roles.is_empty());
            assert!(s.save_config().is_err());
        });
        assert!(
            std::fs::read_to_string(dir.join(CONFIG))
                .unwrap()
                .contains("heavy")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn timestamps_are_utc() {
        assert_eq!(timestamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(timestamp(1_796_386_200), "2026-12-04T12:10:00Z");
    }
}
