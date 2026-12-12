//! Kernel command line parsing for the initramfs.
//!
//! Example:
//! `nova.mode=persistent nova.persist=auto nova.safe=0 console=ttyS0,115200`

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootMode {
    Normal,
    Persistent,
    Fresh,
}

impl BootMode {
    pub fn as_str(self) -> &'static str {
        match self {
            BootMode::Normal => "normal",
            BootMode::Persistent => "persistent",
            BootMode::Fresh => "fresh",
        }
    }

    pub fn parse(value: &str) -> Option<BootMode> {
        match value.trim().to_ascii_lowercase().as_str() {
            "normal" | "ram" | "temporary" => Some(BootMode::Normal),
            "persistent" | "persist" => Some(BootMode::Persistent),
            "fresh" | "clean" => Some(BootMode::Fresh),
            _ => None,
        }
    }
}

impl Default for BootMode {
    fn default() -> Self {
        BootMode::Normal
    }
}

#[derive(Debug, Clone, Default)]
pub struct Cmdline {
    entries: BTreeMap<String, Option<String>>,
}

impl Cmdline {
    pub fn parse(raw: &str) -> Cmdline {
        let mut entries = BTreeMap::new();
        for token in raw.split_whitespace() {
            if let Some((k, v)) = token.split_once('=') {
                entries.insert(k.to_string(), Some(v.to_string()));
            } else {
                entries.insert(token.to_string(), None);
            }
        }
        Cmdline { entries }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).and_then(|v| v.as_deref())
    }

    pub fn flag(&self, key: &str) -> bool {
        matches!(self.entries.get(key), Some(None))
            || matches!(self.entries.get(key), Some(Some(v)) if truthy(v))
    }

    pub fn boot_mode(&self) -> BootMode {
        self.get("nova.mode")
            .and_then(BootMode::parse)
            .unwrap_or_default()
    }

    /// Where the persistence data lives. `auto` (or absent) means: search for a
    /// partition carrying the /PERSONALOS-PERSIST marker.
    pub fn persistence_spec(&self) -> Option<&str> {
        self.get("nova.persist").filter(|v| *v != "auto")
    }
}

fn truthy(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "yes" | "true" | "on")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modes() {
        let c = Cmdline::parse("nova.mode=persistent nova.persist=auto console=ttyS0 ro");
        assert_eq!(c.boot_mode(), BootMode::Persistent);
        assert_eq!(c.persistence_spec(), None);
        assert!(c.flag("ro"));
        assert!(!c.flag("rw"));
    }

    #[test]
    fn default_mode_is_normal() {
        assert_eq!(Cmdline::parse("quiet").boot_mode(), BootMode::Normal);
        assert_eq!(Cmdline::parse("nova.mode=nonsense").boot_mode(), BootMode::Normal);
    }

    #[test]
    fn explicit_persistence_device_is_kept() {
        let c = Cmdline::parse("nova.mode=persistent nova.persist=/dev/sda3");
        assert_eq!(c.persistence_spec(), Some("/dev/sda3"));
    }
}
