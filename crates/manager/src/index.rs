use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use personalos_common::{Error, ModuleType, Permission, Result};

/// One installed module version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledModule {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: String,
    #[serde(rename = "type")]
    pub module_type: ModuleType,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default)]
    pub enabled: bool,
    pub installed_unix: u64,
    /// Directory containing the module's `root/` tree, relative to the system root.
    pub install_path: String,
    /// Digest of the installed payload, re-checked before activation.
    pub payload_digest: String,
    #[serde(default)]
    pub publisher: String,
}

/// The persistent module database (`/var/lib/personalos/modules/index.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Index {
    #[serde(default)]
    pub modules: BTreeMap<String, InstalledModule>,
}

impl Index {
    pub fn load(root: &Path) -> Result<Index> {
        let path = root.join("var/lib/personalos/modules/index.json");
        match std::fs::read(&path) {
            Ok(bytes) => {
                let index: Index = serde_json::from_slice(&bytes)?;
                Ok(index)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Index::default()),
            Err(e) => Err(Error::Io(e)),
        }
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let path = root.join("var/lib/personalos/modules/index.json");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn enabled(&self) -> impl Iterator<Item = &InstalledModule> {
        self.modules.values().filter(|m| m.enabled)
    }

    pub fn get(&self, id: &str) -> Result<&InstalledModule> {
        self.modules
            .get(id)
            .ok_or_else(|| Error::NotFound(format!("module '{id}' is not installed")))
    }
}
