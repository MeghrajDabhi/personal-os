//! Generation storage for NOVA extensions.
//!
//! Layout under the (possibly temporary) system root:
//!
//! ```text
//! var/lib/nova/extensions/<id>/
//!   gen-<millis>/bin/<entry>    immutable build output
//!   gen-<millis>/extension.json declared manifest
//!   gen-<millis>/permissions.json  permissions handed to the host
//!   gen-<millis>/manifest.json  engine record: hashes, request, tests
//!   gen-<millis>/test.log       build and test output
//!   current -> gen-<millis>     activation pointer
//!   state.json                  active / previous / history
//! ```
//!
//! Activation is a symlink flip, so switching components never touches the rest
//! of the system and rolling back is a second flip.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use nova_ext_proto::Permissions;
use personalos_common::hash::sha256_hex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Generation {
    pub generation: String,
    pub created_unix: u64,
    pub binary_sha256: String,
    pub source_sha256: String,
    pub test_passed: bool,
    pub request: String,
    pub entry: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct State {
    pub id: String,
    pub active: Option<String>,
    pub previous: Option<String>,
    #[serde(default)]
    pub history: Vec<Generation>,
}

pub struct Store {
    root: PathBuf,
}

static GEN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Store {
        Store { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn extension_dir(&self, id: &str) -> PathBuf {
        self.root.join("var/lib/nova/extensions").join(id)
    }

    pub fn current_link(&self, id: &str) -> PathBuf {
        self.extension_dir(id).join("current")
    }

    pub fn state_path(&self, id: &str) -> PathBuf {
        self.extension_dir(id).join("state.json")
    }

    pub fn load_state(&self, id: &str) -> Result<State, String> {
        let path = self.state_path(id);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("parse {}: {e}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(State {
                id: id.to_string(),
                ..State::default()
            }),
            Err(error) => Err(format!("read {}: {error}", path.display())),
        }
    }

    fn save_state(&self, state: &State) -> Result<(), String> {
        let dir = self.extension_dir(&state.id);
        std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        let path = self.state_path(&state.id);
        let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
        std::fs::write(&path, json).map_err(|e| format!("write {}: {e}", path.display()))
    }

    /// Read the generation the `current` link points at.
    pub fn current_target(&self, id: &str) -> Option<String> {
        let target = std::fs::read_link(self.current_link(id)).ok()?;
        target
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
    }

    /// Register a new immutable generation and make it current.
    #[allow(clippy::too_many_arguments)]
    pub fn stage(
        &self,
        id: &str,
        source_dir: &Path,
        binary: &Path,
        entry: &str,
        manifest_json: &str,
        permissions: &Permissions,
        source_sha256: &str,
        test_passed: bool,
        request: &str,
        test_log: &Path,
    ) -> Result<(String, State), String> {
        if !binary.is_file() {
            return Err(format!("built binary is missing: {}", binary.display()));
        }
        let stamp = unix_millis();
        let sequence = GEN_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let generation = format!("gen-{stamp}-{sequence:04}");
        let dir = self.extension_dir(id).join(&generation);
        let bin_dir = dir.join("bin");
        std::fs::create_dir_all(&bin_dir).map_err(|e| format!("create {}: {e}", bin_dir.display()))?;

        let target = bin_dir.join(entry);
        std::fs::copy(binary, &target).map_err(|e| format!("copy binary: {e}"))?;
        make_executable(&target)?;

        let binary_bytes = std::fs::read(&target).map_err(|e| format!("read binary: {e}"))?;
        let record = Generation {
            generation: generation.clone(),
            created_unix: stamp / 1000,
            binary_sha256: sha256_hex(&binary_bytes),
            source_sha256: source_sha256.to_string(),
            test_passed,
            request: request.to_string(),
            entry: entry.to_string(),
        };

        std::fs::write(dir.join("extension.json"), manifest_json)
            .map_err(|e| format!("write manifest: {e}"))?;
        std::fs::write(
            dir.join("permissions.json"),
            serde_json::to_vec_pretty(permissions).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("write permissions: {e}"))?;
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("write generation manifest: {e}"))?;
        if test_log.is_file() {
            std::fs::copy(test_log, dir.join("test.log")).map_err(|e| format!("copy test log: {e}"))?;
        }

        // Keep the source next to the generation so a rollback/audit can see
        // exactly what produced this binary.
        if source_dir.is_dir() {
            let snapshot = dir.join("source");
            copy_tree(source_dir, &snapshot)?;
        }

        // Staging deliberately does not activate anything: the generation is on
        // disk but the `current` link still points at the previous one until the
        // user approves it.
        Ok((generation, self.load_state(id)?))
    }

    pub fn activate(&self, id: &str, generation: &str) -> Result<State, String> {
        let dir = self.extension_dir(id).join(generation);
        let manifest_path = dir.join("manifest.json");
        if !manifest_path.is_file() {
            return Err(format!("unknown generation '{generation}' for '{id}'"));
        }
        let record: Generation = serde_json::from_slice(
            &std::fs::read(&manifest_path).map_err(|e| format!("read manifest: {e}"))?,
        )
        .map_err(|e| format!("parse manifest: {e}"))?;

        let mut state = self.load_state(id)?;
        state.id = id.to_string();
        if state.active.as_deref() == Some(generation) {
            self.point_current(id, generation)?;
            return Ok(state);
        }
        state.previous = state.active.clone();
        state.active = Some(generation.to_string());
        if !state.history.iter().any(|g| g.generation == generation) {
            state.history.push(record);
        }
        self.save_state(&state)?;
        self.point_current(id, generation)?;
        Ok(state)
    }

    /// Flip back to the previous generation. Returns the generation now active.
    pub fn rollback(&self, id: &str) -> Result<(String, State), String> {
        let mut state = self.load_state(id)?;
        let previous = state
            .previous
            .clone()
            .ok_or_else(|| format!("'{id}' has no previous generation to roll back to"))?;
        if !self.extension_dir(id).join(&previous).join("manifest.json").is_file() {
            return Err(format!(
                "previous generation '{previous}' of '{id}' is missing from disk"
            ));
        }
        let active = state.active.clone();
        state.active = Some(previous.clone());
        state.previous = active;
        self.save_state(&state)?;
        self.point_current(id, &previous)?;
        Ok((previous, state))
    }

    fn point_current(&self, id: &str, generation: &str) -> Result<(), String> {
        let link = self.current_link(id);
        if let Some(parent) = link.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        let _ = std::fs::remove_file(&link);
        symlink(Path::new(generation), &link)
            .map_err(|e| format!("create {}: {e}", link.display()))
    }
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink(_target: &Path, _link: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "extension activation uses symlinks and requires a Unix host",
    ))
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("chmod {}: {e}", path.display()))
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<(), String> {
    Ok(())
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("create {}: {e}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|e| format!("read {}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        if name == "target" {
            continue;
        }
        let source = entry.path();
        let destination = to.join(&name);
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        if file_type.is_dir() {
            copy_tree(&source, &destination)?;
        } else if file_type.is_file() {
            std::fs::copy(&source, &destination)
                .map_err(|e| format!("copy {}: {e}", source.display()))?;
        }
    }
    Ok(())
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> (Store, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "nova-store-{tag}-{}-{}",
            std::process::id(),
            unix_millis()
        ));
        std::fs::create_dir_all(&root).unwrap();
        (Store::new(&root), root)
    }

    fn stage_dummy(store: &Store, id: &str, bytes: &[u8], request: &str) -> String {
        let source = std::env::temp_dir().join(format!("nova-src-{id}"));
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("Cargo.toml"), b"[package]").unwrap();
        let binary = std::env::temp_dir().join(format!("nova-bin-{id}-{}", unix_millis()));
        std::fs::write(&binary, bytes).unwrap();
        let log = std::env::temp_dir().join(format!("nova-log-{id}-{}", unix_millis()));
        std::fs::write(&log, b"tests passed").unwrap();
        let (generation, _) = store
            .stage(
                id,
                &source,
                &binary,
                "demo",
                "{\"id\":\"demo\"}",
                &Permissions::default(),
                "source-hash",
                true,
                request,
                &log,
            )
            .unwrap();
        generation
    }

    #[test]
    fn staging_is_inert_until_it_is_activated() {
        let (store, root) = scratch("stage");
        let generation = stage_dummy(&store, "demo", b"binary-one", "first");

        // Nothing points at the generation yet: approval has not happened.
        assert_eq!(store.current_target("demo"), None);
        assert!(store.load_state("demo").unwrap().active.is_none());

        store.activate("demo", &generation).unwrap();
        assert_eq!(
            store.current_target("demo").as_deref(),
            Some(generation.as_str())
        );
        let state = store.load_state("demo").unwrap();
        assert_eq!(state.active.as_deref(), Some(generation.as_str()));
        assert_eq!(state.history.len(), 1);
        assert!(root.join("var/lib/nova/extensions/demo/current").exists());
    }

    #[test]
    fn rollback_restores_the_previous_binary() {
        let (store, _root) = scratch("rollback");
        let first = stage_dummy(&store, "demo", b"binary-one", "first");
        store.activate("demo", &first).unwrap();
        let second = stage_dummy(&store, "demo", b"binary-two", "second");
        store.activate("demo", &second).unwrap();
        assert_ne!(first, second);
        assert_eq!(store.current_target("demo").as_deref(), Some(second.as_str()));

        let (active, state) = store.rollback("demo").unwrap();
        assert_eq!(active, first);
        assert_eq!(store.current_target("demo").as_deref(), Some(first.as_str()));
        assert_eq!(state.previous.as_deref(), Some(second.as_str()));
        assert_eq!(state.history.len(), 2);

        let binary = store
            .extension_dir("demo")
            .join(&first)
            .join("bin")
            .join("demo");
        assert_eq!(std::fs::read(binary).unwrap(), b"binary-one");
    }

    #[test]
    fn rollback_without_history_is_refused() {
        let (store, _root) = scratch("rollback-empty");
        assert!(store.rollback("demo").is_err());
    }

    #[test]
    fn unknown_generation_cannot_be_activated() {
        let (store, _root) = scratch("activate-missing");
        assert!(store.activate("demo", "gen-does-not-exist").is_err());
    }

    #[test]
    fn ids_are_restricted_to_a_safe_alphabet() {
        assert!(valid_id("floating-taskbar"));
        assert!(valid_id("a_b-2"));
        assert!(!valid_id(""));
        assert!(!valid_id("../../etc"));
        assert!(!valid_id("Floating"));
        assert!(!valid_id("a/b"));
    }
}