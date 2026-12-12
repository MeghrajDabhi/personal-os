use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};

use personalos_common::{Error, ModuleType, Operation, Result};
use personalos_evolve::{Change, Store};
use personalos_manager::{InstallOptions, InstalledModule, Manager};

use crate::policy::Policy;

/// Readable locations. Everything else is refused, in particular the credential
/// store: the AI must never be able to read API keys, even indirectly.
const READ_ALLOW: &[&str] = &[
    "etc/os-release",
    "etc/personalos/build-info",
    "etc/personalos/config",
    "etc/personalos/theme.json",
    "etc/personalos/keybindings.json",
    "etc/personalos/modules-enabled",
    "proc",
    "sys/class/dmi",
    "sys/class/net",
    "sys/class/block",
    "sys/devices",
    "var/lib/personalos/modules",
    "var/log/personalos",
];

const READ_DENY: &[&str] = &[
    "var/lib/personalos/secrets",
    "etc/personalos/ai",
    "etc/personalos/keys",
    "run/personalos/credentials",
];

pub struct SystemBackend {
    root: PathBuf,
    state: PathBuf,
    store: Store,
    manager: Manager,
}

impl SystemBackend {
    pub fn new(root: impl Into<PathBuf>, state: impl Into<PathBuf>) -> SystemBackend {
        let root = root.into();
        let state = state.into();
        SystemBackend {
            store: Store::new(&root, &state),
            manager: Manager::new(&root),
            root,
            state,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn execute(&self, op: &Operation, policy: &Policy) -> Result<Value> {
        match op {
            Operation::ReadSystemConfiguration { key } => self.read_configuration(key.as_deref()),
            Operation::InspectHardware => Ok(self.inspect_hardware()),
            Operation::ListInstalledModules => {
                let index = self.manager.index()?;
                Ok(json!({
                    "modules": index.modules.values().collect::<Vec<_>>(),
                }))
            }
            Operation::GetModule { id } => {
                let module = self.manager.get(id)?;
                Ok(json!(module))
            }
            Operation::ChangeTheme { theme } => self.change_theme(theme),
            Operation::ChangeKeyboardMapping { shortcut, action } => {
                self.change_keybinding(shortcut, action)
            }
            Operation::CreateSnapshot { label } => self.create_snapshot(label),
            Operation::ListSnapshots => Ok(json!({ "snapshots": self.store.list_snapshots()? })),
            Operation::ReloadService { unit } => self.reload_service(unit),
            Operation::ChangeResourcePolicy {
                unit,
                cpu_weight,
                memory_max_bytes,
            } => self.change_resource_policy(unit, *cpu_weight, *memory_max_bytes),
            Operation::InstallModule { path } => self.install_module(path, policy),
            Operation::ActivateModule { id } => self.set_module_enabled(id, true),
            Operation::DeactivateModule { id } => self.set_module_enabled(id, false),
            Operation::RemoveModule { id } => {
                let removed = self.manager.remove(id)?;
                Ok(json!({ "removed": removed }))
            }
            Operation::RestoreSnapshot { id } => {
                let restored = self.store.restore(id)?;
                Ok(json!({ "snapshot": id, "restored": restored, "restart_required": true }))
            }
            Operation::ReadFileText { path } => self.read_file(path),
            Operation::ListDirectory { path } => self.list_directory(path),
        }
    }

    // ------------------------------------------------------------- reads ---

    fn read_configuration(&self, key: Option<&str>) -> Result<Value> {
        let dir = self.root.join("etc/personalos/config");
        let mut map = serde_json::Map::new();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let name = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                if let Ok(text) = fs::read_to_string(&path) {
                    if let Ok(value) = serde_json::from_str::<Value>(&text) {
                        map.insert(name, value);
                    }
                }
            }
        }
        // Theme and keybindings are separate files; expose them under their names.
        for (file, name) in [
            ("etc/personalos/theme.json", "theme"),
            ("etc/personalos/keybindings.json", "keybindings"),
        ] {
            if let Ok(text) = fs::read_to_string(self.root.join(file)) {
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    map.entry(name.to_string()).or_insert(value);
                }
            }
        }

        if let Some(key) = key {
            return map
                .get(key)
                .cloned()
                .ok_or_else(|| Error::NotFound(format!("configuration key '{key}'")));
        }
        Ok(Value::Object(map))
    }

    fn inspect_hardware(&self) -> Value {
        let cpu = first_prefixed_line(&self.root.join("proc/cpuinfo"), "model name")
            .unwrap_or_else(|| "unknown".into());
        let memory_kib = meminfo_value(&self.root.join("proc/meminfo"), "MemTotal")
            .unwrap_or(0);
        let vendor = read_trim(&self.root.join("sys/class/dmi/id/sys_vendor")).unwrap_or_default();
        let product = read_trim(&self.root.join("sys/class/dmi/id/product_name")).unwrap_or_default();
        let firmware = read_trim(&self.root.join("sys/class/dmi/id/bios_version")).unwrap_or_default();

        json!({
            "cpu": cpu,
            "memory_total_kib": memory_kib,
            "system_vendor": vendor,
            "product_name": product,
            "firmware": firmware,
            "block_devices": list_dir_names(&self.root.join("sys/class/block")),
            "network_interfaces": list_dir_names(&self.root.join("sys/class/net")),
            "root": self.root.display().to_string(),
        })
    }

    fn read_file(&self, path: &str) -> Result<Value> {
        let abs = self.guarded_path(path)?;
        let meta = fs::metadata(&abs)?;
        if !meta.is_file() {
            return Err(Error::Invalid(format!("'{path}' is not a regular file")));
        }
        let len = meta.len();
        if len > 256 * 1024 {
            return Err(Error::Invalid(format!(
                "'{path}' is {len} bytes; the read limit is 262144"
            )));
        }
        let text = fs::read_to_string(&abs)
            .map_err(|_| Error::Invalid(format!("'{path}' is not valid UTF-8 text")))?;
        Ok(json!({ "path": path, "bytes": len, "content": text }))
    }

    fn list_directory(&self, path: &str) -> Result<Value> {
        let abs = self.guarded_path(path)?;
        let meta = fs::metadata(&abs)?;
        if !meta.is_dir() {
            return Err(Error::Invalid(format!("'{path}' is not a directory")));
        }
        let mut entries = Vec::new();
        for entry in fs::read_dir(&abs)?.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let relative = format!("{}/{}", path.trim_end_matches('/'), name);
            if !path_allowed(&relative) {
                continue;
            }
            let meta = entry.metadata().ok();
            entries.push(json!({
                "name": name,
                "kind": if meta.as_ref().map(|m| m.is_dir()).unwrap_or(false) { "directory" } else { "file" },
                "bytes": meta.map(|m| m.len()).unwrap_or(0),
            }));
        }
        entries.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        Ok(json!({ "path": path, "entries": entries }))
    }

    // ------------------------------------------------------------ changes ---

    fn change_theme(&self, theme: &str) -> Result<Value> {
        let theme = theme.trim();
        if theme.is_empty() || theme.len() > 64 {
            return Err(Error::Invalid("theme name must be 1..=64 characters".into()));
        }
        if !theme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        {
            return Err(Error::Invalid(
                "theme name may only contain letters, digits, spaces, '-', '_' and '.'".into(),
            ));
        }

        let content = serde_json::to_string_pretty(&json!({
            "name": theme,
            "changed_by": "control-api",
        }))?;
        let expected = theme.to_string();
        let outcome = self.store.apply(
            "change theme",
            &[Change::WriteFile {
                path: "etc/personalos/theme.json".into(),
                content,
            }],
            move |root| {
                let text = fs::read_to_string(root.join("etc/personalos/theme.json"))
                    .map_err(|e| Error::Invalid(format!("theme file unreadable: {e}")))?;
                let value: Value = serde_json::from_str(&text)
                    .map_err(|e| Error::Invalid(format!("theme file is not valid JSON: {e}")))?;
                if value.get("name").and_then(|v| v.as_str()) != Some(expected.as_str()) {
                    return Err(Error::Invalid("theme did not read back correctly".into()));
                }
                Ok(())
            },
        )?;

        Ok(json!({ "outcome": outcome }))
    }

    fn change_keybinding(&self, shortcut: &str, action: &str) -> Result<Value> {
        if shortcut.trim().is_empty() || shortcut.len() > 64 {
            return Err(Error::Invalid("shortcut must be 1..=64 characters".into()));
        }
        if action.trim().is_empty() || action.len() > 128 {
            return Err(Error::Invalid("action must be 1..=128 characters".into()));
        }
        let combo = normalize_combo(shortcut);

        let mut bindings = self
            .store
            .read("etc/personalos/keybindings.json")
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        bindings.insert(combo.clone(), Value::String(action.to_string()));
        let content = serde_json::to_string_pretty(&bindings)?;

        let expected_combo = combo.clone();
        let outcome = self.store.apply(
            "change keybinding",
            &[Change::WriteFile {
                path: "etc/personalos/keybindings.json".into(),
                content,
            }],
            move |root| {
                let text = fs::read_to_string(root.join("etc/personalos/keybindings.json"))
                    .map_err(|e| Error::Invalid(format!("keybindings unreadable: {e}")))?;
                let value: Value = serde_json::from_str(&text)
                    .map_err(|e| Error::Invalid(format!("keybindings are not JSON: {e}")))?;
                if value.get(&expected_combo).is_none() {
                    return Err(Error::Invalid("keybinding did not read back".into()));
                }
                Ok(())
            },
        )?;

        Ok(json!({ "shortcut": combo, "action": action, "outcome": outcome }))
    }

    fn create_snapshot(&self, label: &str) -> Result<Value> {
        let label = if label.trim().is_empty() { "manual" } else { label.trim() };
        let mut paths = Vec::new();
        collect_relative_files(&self.root, "etc/personalos", &mut paths)?;
        if self.root.join("var/lib/personalos/modules/index.json").exists() {
            paths.push("var/lib/personalos/modules/index.json".into());
        }
        let id = self.store.snapshot(label, &paths)?;
        Ok(json!({ "snapshot": id, "files": paths.len(), "label": label }))
    }

    #[cfg(unix)]
    fn reload_service(&self, unit: &str) -> Result<Value> {
        if !valid_unit_name(unit) {
            return Err(Error::Invalid(format!("'{unit}' is not a valid unit name")));
        }
        let output = std::process::Command::new("systemctl")
            .args(["reload-or-restart", unit])
            .output()?;
        if !output.status.success() {
            return Err(Error::Invalid(format!(
                "systemctl reload-or-restart {unit} failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(json!({ "unit": unit, "reloaded": true }))
    }

    #[cfg(not(unix))]
    fn reload_service(&self, _unit: &str) -> Result<Value> {
        Err(Error::Unsupported(
            "service reload is only available on Linux".into(),
        ))
    }

    fn change_resource_policy(
        &self,
        unit: &str,
        cpu_weight: Option<u32>,
        memory_max_bytes: Option<u64>,
    ) -> Result<Value> {
        if !valid_unit_name(unit) {
            return Err(Error::Invalid(format!("'{unit}' is not a valid unit name")));
        }
        if cpu_weight.is_none() && memory_max_bytes.is_none() {
            return Err(Error::Invalid(
                "at least one of cpu_weight or memory_max_bytes is required".into(),
            ));
        }
        if let Some(weight) = cpu_weight {
            if !(1..=10000).contains(&weight) {
                return Err(Error::Invalid("cpu_weight must be between 1 and 10000".into()));
            }
        }
        let mut body = String::from("[Service]\n");
        if let Some(weight) = cpu_weight {
            body.push_str(&format!("CPUWeight={weight}\n"));
        }
        if let Some(bytes) = memory_max_bytes {
            if bytes < 4 * 1024 * 1024 {
                return Err(Error::Invalid(
                    "memory_max_bytes must be at least 4 MiB".into(),
                ));
            }
            body.push_str(&format!("MemoryMax={bytes}\n"));
        }

        let path = format!("etc/systemd/system/{unit}.d/50-personalos.conf");
        let outcome = self.store.apply(
            "change resource policy",
            &[Change::WriteFile {
                path: path.clone(),
                content: body,
            }],
            |_root| Ok(()),
        )?;

        // A resource policy change is Level 2: reload the unit so it takes effect
        // without a reboot. A failure here is reported, not silently ignored.
        #[cfg(unix)]
        {
            let output = std::process::Command::new("systemctl")
                .args(["daemon-reload"])
                .output()?;
            if !output.status.success() {
                return Err(Error::Invalid(format!(
                    "systemctl daemon-reload failed after writing {path}"
                )));
            }
        }

        Ok(json!({ "unit": unit, "drop_in": path, "outcome": outcome }))
    }

    fn install_module(&self, path: &str, policy: &Policy) -> Result<Value> {
        let package = self.allowed_package_path(path)?;
        let outcome = self.manager.install(
            &package,
            &InstallOptions {
                trusted_keys: policy.trusted_keys.clone(),
                require_signature: policy.require_signature,
            },
        )?;
        Ok(json!({
            "module": outcome.module,
            "replaced_existing": outcome.replaced_existing,
            "warnings": outcome.warnings,
            "activated": false,
        }))
    }

    fn set_module_enabled(&self, id: &str, enabled: bool) -> Result<Value> {
        let module = self.manager.get(id)?;
        if module.module_type == ModuleType::System {
            return Err(Error::Unsupported(
                "system modules require systemd-sysext activation, which is not enabled in Personal OS 0.1"
                    .into(),
            ));
        }
        let updated = self.manager.set_enabled(id, enabled)?;
        self.write_enable_marker(&updated, enabled)?;
        Ok(json!({ "module": updated, "enabled": enabled }))
    }

    fn write_enable_marker(&self, module: &InstalledModule, enabled: bool) -> Result<()> {
        let dir = self.root.join("etc/personalos/modules-enabled");
        let marker = dir.join(&module.id);
        if enabled {
            fs::create_dir_all(&dir)?;
            fs::write(
                &marker,
                serde_json::to_vec_pretty(&json!({
                    "id": module.id,
                    "version": module.version,
                    "install_path": module.install_path,
                }))?,
            )?;
        } else if marker.exists() {
            fs::remove_file(&marker)?;
        }
        Ok(())
    }

    // ------------------------------------------------------------ guards ---

    fn guarded_path(&self, path: &str) -> Result<PathBuf> {
        let relative = path.trim().trim_start_matches('/');
        if relative.is_empty() {
            return Err(Error::Invalid("path is empty".into()));
        }
        for component in Path::new(relative).components() {
            match component {
                Component::Normal(_) | Component::CurDir => {}
                _ => return Err(Error::Denied(format!("path '{path}' escapes the root"))),
            }
        }
        if !path_allowed(relative) {
            return Err(Error::Denied(format!(
                "'{path}' is not in the readable allowlist"
            )));
        }
        let abs = self.root.join(relative);
        if let Ok(meta) = fs::symlink_metadata(&abs) {
            if meta.file_type().is_symlink() {
                return Err(Error::Denied(format!("'{path}' is a symlink")));
            }
        }
        let canonical_root = fs::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone());
        if let Ok(canonical) = fs::canonicalize(&abs) {
            if !canonical.starts_with(&canonical_root) {
                return Err(Error::Denied(format!("'{path}' resolves outside the root")));
            }
        }
        Ok(abs)
    }

    fn allowed_package_path(&self, path: &str) -> Result<PathBuf> {
        let candidate = PathBuf::from(path);
        let abs = if candidate.is_absolute() {
            candidate
        } else {
            self.root.join(candidate)
        };
        let canonical = fs::canonicalize(&abs)
            .map_err(|_| Error::NotFound(format!("module package '{path}'")))?;
        let meta = fs::metadata(&canonical)?;
        if !meta.is_file() {
            return Err(Error::Invalid(format!("'{path}' is not a file")));
        }
        let allowed = [
            self.root.join("tmp"),
            self.root.join("run/personalos"),
            self.root.join("run/media"),
            self.root.join("var/lib/personalos"),
        ];
        if !allowed.iter().any(|base| canonical.starts_with(base)) {
            return Err(Error::Denied(
                "module packages may only be installed from /tmp, /run/personalos, /run/media or /var/lib/personalos".into(),
            ));
        }
        Ok(canonical)
    }

    pub fn state_dir(&self) -> &Path {
        &self.state
    }
}

fn path_allowed(relative: &str) -> bool {
    let relative = relative.trim_start_matches('/');
    if READ_DENY
        .iter()
        .any(|deny| relative == *deny || relative.starts_with(&format!("{deny}/")))
    {
        return false;
    }
    READ_ALLOW.iter().any(|allow| {
        relative == *allow || relative.starts_with(&format!("{allow}/"))
    })
}

pub fn normalize_combo(combo: &str) -> String {
    combo
        .split('+')
        .map(|part| {
            let p = part.trim();
            let mut chars = p.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("+")
}

fn valid_unit_name(unit: &str) -> bool {
    !unit.is_empty()
        && unit.len() <= 128
        && unit
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '@' | '_' | '-'))
        && (unit.ends_with(".service") || unit.ends_with(".target") || unit.ends_with(".socket"))
}

fn read_trim(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn first_prefixed_line(path: &Path, prefix: &str) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(prefix) {
            return Some(rest.trim_start_matches(':').trim().to_string());
        }
    }
    None
}

fn meminfo_value(path: &Path, key: &str) -> Option<u64> {
    let text = fs::read_to_string(path).ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(key) {
            return rest
                .trim()
                .trim_start_matches(':')
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok());
        }
    }
    None
}

fn list_dir_names(path: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(path)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

fn collect_relative_files(base: &Path, relative: &str, out: &mut Vec<String>) -> Result<()> {
    let abs = base.join(relative);
    if !abs.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(&abs)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        let child = format!("{relative}/{name}");
        if entry.file_type()?.is_dir() {
            collect_relative_files(base, &child, out)?;
        } else {
            out.push(child);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_names_are_validated() {
        assert!(valid_unit_name("personalos-broker.service"));
        assert!(valid_unit_name("getty@tty1.service"));
        assert!(!valid_unit_name("../../bin/sh"));
        assert!(!valid_unit_name("evil; rm -rf /"));
        assert!(!valid_unit_name("no-extension"));
    }

    #[test]
    fn secrets_are_not_readable() {
        assert!(!path_allowed("var/lib/personalos/secrets/ai.key"));
        assert!(!path_allowed("etc/personalos/ai/credentials.json"));
        assert!(path_allowed("etc/personalos/config/network.json"));
        assert!(path_allowed("proc/cpuinfo"));
        assert!(!path_allowed("etc/shadow"));
    }

    #[test]
    fn shortcut_normalisation_is_stable() {
        assert_eq!(normalize_combo("alt + e"), "Alt+E");
        assert_eq!(normalize_combo("CTRL+shift+S"), "CTRL+Shift+S");
    }
}
