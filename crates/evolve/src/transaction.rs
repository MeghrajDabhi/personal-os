use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use personalos_common::hash::sha256_hex;
use personalos_common::{Error, Result};

/// A single file-level mutation. Paths are always relative to the store root and
/// are validated before use, so a generated plan cannot escape the root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Change {
    WriteFile { path: String, content: String },
    RemoveFile { path: String },
    CreateDirectory { path: String },
}

impl Change {
    pub fn path(&self) -> &str {
        match self {
            Change::WriteFile { path, .. }
            | Change::RemoveFile { path }
            | Change::CreateDirectory { path } => path,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Change::WriteFile { path, .. } => format!("write {path}"),
            Change::RemoveFile { path } => format!("remove {path}"),
            Change::CreateDirectory { path } => format!("mkdir {path}"),
        }
    }
}

pub type SnapshotId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthStatus {
    /// The health check passed; the change is live.
    Healthy,
    /// The health check failed; the change was rolled back automatically.
    RolledBack,
    /// The change was applied but the health check was explicitly skipped.
    Unverified,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyOutcome {
    pub snapshot_id: SnapshotId,
    pub label: String,
    pub changes: Vec<String>,
    pub health: HealthStatus,
    pub detail: String,
}

impl ApplyOutcome {
    pub fn is_live(&self) -> bool {
        matches!(self.health, HealthStatus::Healthy | HealthStatus::Unverified)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotInfo {
    pub id: SnapshotId,
    pub label: String,
    pub created_unix: u64,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SnapshotMeta {
    id: String,
    label: String,
    created_unix: u64,
    /// path -> previous content (None: the file did not exist before)
    entries: Vec<SnapshotEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SnapshotEntry {
    path: String,
    existed: bool,
    backup: Option<String>,
}

/// A versioned store of system files plus its snapshot/journal area.
pub struct Store {
    root: PathBuf,
    state_dir: PathBuf,
}

impl Store {
    /// `root` is the filesystem the changes apply to (on a live system: `/`;
    /// in tests: a temporary directory). `state_dir` holds snapshots and the
    /// journal and lives in the writable layer.
    pub fn new(root: impl Into<PathBuf>, state_dir: impl Into<PathBuf>) -> Store {
        Store {
            root: root.into(),
            state_dir: state_dir.into(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn snapshots_dir(&self) -> PathBuf {
        self.state_dir.join("snapshots")
    }

    pub fn journal_path(&self) -> PathBuf {
        self.state_dir.join("journal").join("transactions.jsonl")
    }

    pub fn read(&self, relative: &str) -> Result<String> {
        let path = self.resolve(relative)?;
        fs::read_to_string(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Error::NotFound(relative.to_string())
            } else {
                Error::Io(e)
            }
        })
    }

    pub fn exists(&self, relative: &str) -> bool {
        self.resolve(relative).map(|p| p.exists()).unwrap_or(false)
    }

    /// Apply `changes` atomically from the caller's point of view: snapshot,
    /// mutate, verify, and roll back on failure.
    ///
    /// `health` is invoked with the store root after all changes are applied.
    pub fn apply<F>(&self, label: &str, changes: &[Change], health: F) -> Result<ApplyOutcome>
    where
        F: FnOnce(&Path) -> Result<()>,
    {
        if changes.is_empty() {
            return Err(Error::Invalid("change set is empty".into()));
        }

        // Validate every path and every change before touching anything.
        for change in changes {
            self.resolve(change.path())?;
            if let Change::WriteFile { path, .. } = change {
                let existing = self.resolve(path)?;
                if existing.is_dir() {
                    return Err(Error::Conflict(format!(
                        "{path} is a directory; refusing to overwrite it with a file"
                    )));
                }
            }
        }

        let id = self.new_snapshot_id(label, changes);
        let snapshot_dir = self.snapshots_dir().join(&id);
        fs::create_dir_all(&snapshot_dir)?;

        // 1. Record the previous state.
        let mut entries = Vec::with_capacity(changes.len());
        for change in changes {
            let path = self.resolve(change.path())?;
            if path.exists() {
                let bytes = fs::read(&path)?;
                fs::write(snapshot_dir.join("backup.bin"), &bytes)?;
                fs::rename(snapshot_dir.join("backup.bin"), snapshot_dir.join(blob_name(change.path())))?;
                entries.push(SnapshotEntry {
                    path: change.path().to_string(),
                    existed: true,
                    backup: Some(blob_name(change.path())),
                });
            } else {
                entries.push(SnapshotEntry {
                    path: change.path().to_string(),
                    existed: false,
                    backup: None,
                });
            }
        }
        let meta = SnapshotMeta {
            id: id.clone(),
            label: label.to_string(),
            created_unix: now_unix(),
            entries,
        };
        fs::write(snapshot_dir.join("snapshot.json"), serde_json::to_vec_pretty(&meta)?)?;

        // 2. Apply.
        let mut applied = Vec::with_capacity(changes.len());
        for change in changes {
            let result = self.apply_one(change);
            match result {
                Ok(()) => applied.push(change.describe()),
                Err(e) => {
                    self.rollback_from(&meta)?;
                    self.journal(&id, label, &applied, HealthStatus::RolledBack, &e.to_string())?;
                    return Ok(ApplyOutcome {
                        snapshot_id: id,
                        label: label.to_string(),
                        changes: changes.iter().map(|c| c.describe()).collect(),
                        health: HealthStatus::RolledBack,
                        detail: format!("change failed while applying: {e}"),
                    });
                }
            }
        }

        // 3. Verify.
        match health(&self.root) {
            Ok(()) => {
                self.journal(&id, label, &applied, HealthStatus::Healthy, "health check passed")?;
                Ok(ApplyOutcome {
                    snapshot_id: id,
                    label: label.to_string(),
                    changes: applied,
                    health: HealthStatus::Healthy,
                    detail: "health check passed".into(),
                })
            }
            Err(e) => {
                self.rollback_from(&meta)?;
                self.journal(
                    &id,
                    label,
                    &applied,
                    HealthStatus::RolledBack,
                    &format!("health check failed: {e}"),
                )?;
                Ok(ApplyOutcome {
                    snapshot_id: id,
                    label: label.to_string(),
                    changes: applied,
                    health: HealthStatus::RolledBack,
                    detail: format!("health check failed: {e}"),
                })
            }
        }
    }

    /// Create a snapshot of the given paths without changing anything. Used by
    /// the explicit `CreateSnapshot` control operation and before risky work.
    pub fn snapshot(&self, label: &str, paths: &[String]) -> Result<SnapshotId> {
        if paths.is_empty() {
            return Err(Error::Invalid("snapshot has no paths".into()));
        }
        for path in paths {
            self.resolve(path)?;
        }
        let changes: Vec<Change> = paths
            .iter()
            .map(|p| Change::WriteFile {
                path: p.clone(),
                content: String::new(),
            })
            .collect();
        let id = self.new_snapshot_id(label, &changes);
        let snapshot_dir = self.snapshots_dir().join(&id);
        fs::create_dir_all(&snapshot_dir)?;

        let mut entries = Vec::with_capacity(paths.len());
        for path in paths {
            let abs = self.resolve(path)?;
            if abs.exists() && abs.is_file() {
                let bytes = fs::read(&abs)?;
                let blob = blob_name(path);
                fs::write(snapshot_dir.join(&blob), bytes)?;
                entries.push(SnapshotEntry {
                    path: path.clone(),
                    existed: true,
                    backup: Some(blob),
                });
            } else {
                entries.push(SnapshotEntry {
                    path: path.clone(),
                    existed: false,
                    backup: None,
                });
            }
        }
        let meta = SnapshotMeta {
            id: id.clone(),
            label: label.to_string(),
            created_unix: now_unix(),
            entries,
        };
        fs::write(snapshot_dir.join("snapshot.json"), serde_json::to_vec_pretty(&meta)?)?;
        self.journal(&id, label, paths, HealthStatus::Unverified, "snapshot only")?;
        Ok(id)
    }

    /// Restore every file recorded in a snapshot.
    pub fn restore(&self, snapshot_id: &str) -> Result<Vec<String>> {
        let meta = self.load_meta(snapshot_id)?;
        self.rollback_from(&meta)?;
        self.journal(
            snapshot_id,
            &meta.label,
            &meta.entries.iter().map(|e| e.path.clone()).collect::<Vec<_>>(),
            HealthStatus::RolledBack,
            "restored on request",
        )?;
        Ok(meta.entries.into_iter().map(|e| e.path).collect())
    }

    pub fn list_snapshots(&self) -> Result<Vec<SnapshotInfo>> {
        let dir = self.snapshots_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let meta_path = entry.path().join("snapshot.json");
            if let Ok(bytes) = fs::read(&meta_path) {
                if let Ok(meta) = serde_json::from_slice::<SnapshotMeta>(&bytes) {
                    out.push(SnapshotInfo {
                        id: meta.id,
                        label: meta.label,
                        created_unix: meta.created_unix,
                        files: meta.entries.into_iter().map(|e| e.path).collect(),
                    });
                }
            }
        }
        out.sort_by(|a, b| b.created_unix.cmp(&a.created_unix).then(a.id.cmp(&b.id)));
        Ok(out)
    }

    fn load_meta(&self, snapshot_id: &str) -> Result<SnapshotMeta> {
        let path = self.snapshots_dir().join(snapshot_id).join("snapshot.json");
        let bytes = fs::read(&path).map_err(|_| Error::NotFound(format!("snapshot {snapshot_id}")))?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn rollback_from(&self, meta: &SnapshotMeta) -> Result<()> {
        for entry in &meta.entries {
            let target = self.resolve(&entry.path)?;
            if entry.existed {
                if let Some(blob) = &entry.backup {
                    let backup = self.snapshots_dir().join(&meta.id).join(blob);
                    let bytes = fs::read(&backup)?;
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&target, bytes)?;
                }
            } else if target.exists() {
                if target.is_dir() {
                    fs::remove_dir_all(&target)?;
                } else {
                    fs::remove_file(&target)?;
                }
            }
        }
        Ok(())
    }

    fn apply_one(&self, change: &Change) -> Result<()> {
        let path = self.resolve(change.path())?;
        match change {
            Change::WriteFile { content, .. } => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                // Write to a temporary file and rename, so a crash cannot leave a
                // truncated configuration file behind.
                let tmp = path.with_extension("personalos-tmp");
                {
                    let mut f = fs::File::create(&tmp)?;
                    f.write_all(content.as_bytes())?;
                    f.sync_all()?;
                }
                fs::rename(&tmp, &path)?;
                Ok(())
            }
            Change::RemoveFile { .. } => {
                if path.exists() {
                    fs::remove_file(&path)?;
                }
                Ok(())
            }
            Change::CreateDirectory { .. } => {
                fs::create_dir_all(&path)?;
                Ok(())
            }
        }
    }

    fn resolve(&self, relative: &str) -> Result<PathBuf> {
        safe_relative(relative)?;
        Ok(self.root.join(relative))
    }

    fn new_snapshot_id(&self, label: &str, changes: &[Change]) -> String {
        let stamp = now_unix();
        let mut material = String::from(label);
        for c in changes {
            material.push_str(c.path());
        }
        let digest = sha256_hex(material.as_bytes());
        format!("{stamp}-{}", &digest[..8])
    }

    fn journal(
        &self,
        snapshot_id: &str,
        label: &str,
        changes: &[String],
        health: HealthStatus,
        detail: &str,
    ) -> Result<()> {
        let path = self.journal_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let record = serde_json::json!({
            "time_unix": now_unix(),
            "snapshot": snapshot_id,
            "label": label,
            "changes": changes,
            "health": health,
            "detail": detail,
        });
        let mut file = fs::OpenOptions::new().create(true).append(true).open(&path)?;
        writeln!(file, "{}", serde_json::to_string(&record)?)?;
        Ok(())
    }
}

fn blob_name(relative: &str) -> String {
    format!("{}.bak", sha256_hex(relative.as_bytes()))
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Reject absolute paths, `..`, drive prefixes and empty paths.
pub fn safe_relative(path: &str) -> Result<()> {
    if path.trim().is_empty() {
        return Err(Error::Invalid("path is empty".into()));
    }
    if path.len() > 1024 {
        return Err(Error::Invalid("path is too long".into()));
    }
    // Windows-style separators and drive prefixes are rejected on every
    // platform: a plan may be authored on a host where they would escape.
    if path.contains('\\') || path.contains(':') {
        return Err(Error::Invalid(format!(
            "path '{path}' must be relative and use '/' separators"
        )));
    }
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        return Err(Error::Invalid(format!("path '{path}' must be relative")));
    }
    for component in candidate.components() {
        match component {
            Component::Normal(_) => {}
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(Error::Invalid(format!("path '{path}' may not contain '..'")))
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(Error::Invalid(format!("path '{path}' must be relative")))
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_escaping_paths() {
        for bad in ["", "/etc/passwd", "../etc/passwd", "a/../../b", "C:\\Windows"] {
            assert!(safe_relative(bad).is_err(), "{bad:?} must be rejected");
        }
        for good in ["etc/personalos/theme.json", "a/b", "./a"] {
            assert!(safe_relative(good).is_ok(), "{good:?} must be accepted");
        }
    }
}
