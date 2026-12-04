//! The mod's state and its file, `horizon-mod-data/punishments/punishments.json`.
//!
//! JSON rather than SQLite: a server's punishments are thousands of small records at most, read
//! whole at start and kept in memory; a JSON file is readable and fixable by hand, and keeps the
//! mod free of a bundled C library. Each change rewrites the file through a temporary file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::config::Config;
use crate::messages::Messages;
use crate::model::Data;

pub const FILE: &str = "punishments.json";

/// An open `/punish` menu: its window and whom it punishes.
#[derive(Clone, Debug)]
pub struct MenuView {
    pub window: i32,
    pub target: u128,
    pub name: String,
}

pub struct State {
    pub dir: PathBuf,
    pub data: Data,
    pub config: Config,
    pub messages: Messages,
    pub dedicated: bool,
    /// A file that didn't load: nothing is written over it.
    pub broken: Option<String>,
    pub menus: HashMap<u128, MenuView>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Runs `f` on the state, once it is loaded. Never call the host inside: a host call may run
/// another of this mod's hooks, which takes the state too.
pub fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_mut().map(f)
}

pub fn set(state: Option<State>) {
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = state;
}

impl State {
    /// Reads the data file in `dir`; a missing one is an empty history.
    pub fn open(dir: &Path, config: Config, messages: Messages) -> Self {
        let (data, broken) = match std::fs::read_to_string(dir.join(FILE)) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(data) => (data, None),
                Err(e) => (Data::default(), Some(e.to_string())),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Data::default(), None),
            Err(e) => (Data::default(), Some(e.to_string())),
        };
        if let Some(e) = &broken {
            eprintln!(
                "[punishments] {}: {e}; it is left as it is and nothing is saved until it loads",
                dir.join(FILE).display()
            );
        }
        Self {
            dir: dir.to_owned(),
            data,
            config,
            messages,
            dedicated: false,
            broken,
            menus: HashMap::new(),
        }
    }

    /// Writes the data file.
    pub fn save(&self) -> Result<(), String> {
        if let Some(e) = &self.broken {
            return Err(format!("{FILE} didn't load ({e})"));
        }
        let text = serde_json::to_string_pretty(&self.data).map_err(|e| e.to_string())?;
        write_atomic(&self.dir.join(FILE), text.as_bytes())
    }

    pub fn say(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.messages.get(key, args)
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// A fresh folder for a test.
#[cfg(test)]
pub fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-scratch")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
