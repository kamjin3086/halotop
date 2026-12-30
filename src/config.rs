//! Persisted UI state (section collapse flags). Stored as JSON under
//! `$XDG_CONFIG_HOME/halotop/state.json`, or `~/.config/halotop/state.json` when
//! `XDG_CONFIG_HOME` is unset or invalid.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Distinguishes concurrent savers' temporary files within one process;
/// the process id separates them across processes.
static SAVE_SERIAL: AtomicUsize = AtomicUsize::new(0);
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct CollapseState {
    pub cpu: bool,
    pub gpu: bool,
    pub npu: bool,
    /// Explicitly expanded, including when idle. Both flags false means automatic.
    #[serde(default)]
    pub npu_expanded: bool,
    pub processes: bool,
    /// Persisted theme name (empty => use default). #[serde(default)] keeps old
    /// state files loadable.
    #[serde(default)]
    pub theme: String,
    /// Persisted presentation strategy; empty/missing keeps classic mode.
    #[serde(default)]
    pub skin: String,
    /// Persisted gauge block-style index.
    #[serde(default)]
    pub block_style: usize,
    /// PROCESSES sort column id (`total`, `mem`, `swap`, …); empty = unsorted.
    #[serde(default)]
    pub proc_sort: String,
    /// true = list every process, false = GPU clients only.
    #[serde(default = "default_true")]
    pub proc_all: bool,
}

fn default_true() -> bool {
    true
}

impl Default for CollapseState {
    fn default() -> Self {
        Self {
            cpu: false,
            gpu: false,
            npu: false,
            npu_expanded: false,
            processes: false,
            theme: String::new(),
            skin: String::new(),
            block_style: 0,
            proc_sort: "total".into(),
            proc_all: true,
        }
    }
}

fn state_path() -> Option<PathBuf> {
    let xdg_config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    state_path_from(xdg_config.as_deref(), home.as_deref())
}

fn state_path_from(
    xdg_config: Option<&std::path::Path>,
    home: Option<&std::path::Path>,
) -> Option<PathBuf> {
    let path = if let Some(xdg_config) = xdg_config.filter(|path| path.is_absolute()) {
        xdg_config.join("halotop/state.json")
    } else {
        home?.join(".config/halotop/state.json")
    };
    migrate_legacy_state(&path);
    Some(path)
}

/// One-time copy of the pre-rename `amdtop` state file so an upgrade keeps
/// the saved skin, theme and collapse flags. Only fires while no halotop
/// state exists yet; a saved halotop state always wins over the legacy file.
fn migrate_legacy_state(path: &Path) {
    let Some(config_home) = path.parent().and_then(Path::parent) else {
        return;
    };
    let legacy = config_home.join("amdtop/state.json");
    if !legacy.exists() || path.exists() {
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::copy(&legacy, path);
}

impl CollapseState {
    pub fn load() -> Self {
        state_path()
            .and_then(|path| Self::load_from(&path).ok())
            .unwrap_or_default()
    }

    fn load_from(path: &std::path::Path) -> io::Result<Self> {
        let json = fs::read(path)?;
        serde_json::from_slice(&json).map_err(io::Error::other)
    }

    pub fn save(&self) -> io::Result<()> {
        match state_path() {
            Some(path) => self.save_to(&path),
            None => Ok(()),
        }
    }

    fn save_to(&self, path: &std::path::Path) -> io::Result<()> {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }

        let json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        // A fixed temporary name would race: the first renamer removes the
        // file the second one still tries to move.
        let temporary_path = path.with_extension(format!(
            "json.{}.{}.tmp",
            std::process::id(),
            SAVE_SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&temporary_path, json)?;
        if let Err(error) = fs::rename(&temporary_path, path) {
            let _ = fs::remove_file(temporary_path);
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::state_path_from;

    #[test]
    fn legacy_state_migration_never_clobbers_an_existing_halotop_state() {
        let dir = std::env::temp_dir().join(format!(
            "halotop-legacy-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(dir.join("halotop")).expect("halotop dir");
        std::fs::create_dir_all(dir.join("amdtop")).expect("legacy dir");
        let halotop =
            r#"{"cpu":false,"gpu":false,"npu":false,"processes":false,"theme":"horizon"}"#;
        let legacy =
            r#"{"cpu":false,"gpu":false,"npu":false,"processes":false,"theme":"tokyo-night"}"#;
        std::fs::write(dir.join("halotop/state.json"), halotop).expect("write state");
        std::fs::write(dir.join("amdtop/state.json"), legacy).expect("write legacy");

        let path = super::state_path_from(Some(dir.as_path()), None).expect("state path");
        let state = super::CollapseState::load_from(&path).expect("load state");
        assert_eq!(
            state.theme, "horizon",
            "an existing halotop state must win over the legacy copy"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("amdtop/state.json")).expect("read legacy"),
            legacy,
            "the legacy file must stay untouched"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn state_path_prefers_absolute_xdg_config_home() {
        let path = state_path_from(Some(Path::new("/tmp/xdg")), Some(Path::new("/home/test")));
        assert_eq!(path, Some("/tmp/xdg/halotop/state.json".into()));
    }

    #[test]
    fn state_path_falls_back_to_home_for_relative_xdg_path() {
        let path = state_path_from(Some(Path::new("relative")), Some(Path::new("/home/test")));
        assert_eq!(path, Some("/home/test/.config/halotop/state.json".into()));
    }

    #[test]
    fn state_path_requires_xdg_or_home() {
        assert_eq!(state_path_from(None, None), None);
    }

    #[test]
    fn missing_newer_fields_use_defaults() {
        let state: super::CollapseState =
            serde_json::from_str(r#"{"cpu":true,"gpu":false,"npu":true,"processes":false}"#)
                .expect("valid legacy state JSON");

        assert!(state.cpu);
        assert_eq!(state.theme, "");
        assert_eq!(state.block_style, 0);
        assert_eq!(state.proc_sort, "");
        assert!(state.proc_all);
    }

    #[test]
    fn new_profiles_rank_memory_but_an_explicitly_cleared_sort_stays_clear() {
        let mut state = super::CollapseState::default();
        assert_eq!(state.proc_sort, "total");
        state.proc_sort.clear();
        state.npu_expanded = true;
        let restored: super::CollapseState =
            serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert!(restored.npu_expanded);
        assert!(restored.proc_sort.is_empty());
    }

    #[test]
    fn skin_preference_round_trips_and_old_files_default_to_empty() {
        let old: super::CollapseState =
            serde_json::from_str(r#"{"cpu":false,"gpu":false,"npu":false,"processes":false}"#)
                .unwrap();
        assert!(old.skin.is_empty());
        let chosen = super::CollapseState {
            skin: "cards".into(),
            ..Default::default()
        };
        let restored: super::CollapseState =
            serde_json::from_str(&serde_json::to_string(&chosen).unwrap()).unwrap();
        assert_eq!(restored.skin, "cards");
    }

    #[test]
    fn process_sort_preferences_round_trip() {
        let state = super::CollapseState {
            proc_sort: "swap".into(),
            proc_all: false,
            ..super::CollapseState::default()
        };

        let json = serde_json::to_string(&state).expect("serialize state");
        let restored: super::CollapseState =
            serde_json::from_str(&json).expect("deserialize state");

        assert_eq!(restored.proc_sort, "swap");
        assert!(!restored.proc_all);
    }

    #[test]
    fn state_json_round_trips() {
        let state = super::CollapseState {
            cpu: true,
            gpu: false,
            npu: true,
            processes: false,
            theme: "onedark".into(),
            block_style: 2,
            ..super::CollapseState::default()
        };

        let json = serde_json::to_string(&state).expect("serialize state");
        let restored = serde_json::from_str(&json).expect("deserialize state");
        assert_eq!(state, restored);
    }

    #[test]
    fn state_file_is_saved_and_loaded_without_a_leftover_temporary_file() {
        let directory =
            std::env::temp_dir().join(format!("halotop-config-test-{}", std::process::id()));
        let path = directory.join("state.json");
        let state = super::CollapseState {
            cpu: true,
            theme: "onedark".into(),
            ..super::CollapseState::default()
        };

        state.save_to(&path).expect("save state file");
        assert_eq!(
            super::CollapseState::load_from(&path).expect("load state file"),
            state
        );
        let leftovers: Vec<_> = std::fs::read_dir(&directory)
            .expect("read test directory")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files left behind: {leftovers:?}"
        );

        std::fs::remove_dir_all(directory).expect("remove test directory");
    }

    #[test]
    fn concurrent_saves_never_collide_on_the_temporary_path() {
        let directory =
            std::env::temp_dir().join(format!("halotop-save-race-{}", std::process::id()));
        let path = directory.join("state.json");
        // Absent on the first run of a fresh temp dir; NotFound is fine here.
        let _ = std::fs::remove_dir_all(&directory);
        let state = super::CollapseState::default();
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let path = path.clone();
                let state = state.clone();
                std::thread::spawn(move || state.save_to(&path))
            })
            .collect();
        for handle in handles {
            assert!(handle.join().expect("join save thread").is_ok());
        }
        assert_eq!(
            super::CollapseState::load_from(&path).expect("load after race"),
            state
        );
        std::fs::remove_dir_all(&directory).expect("remove race directory");
    }
}
