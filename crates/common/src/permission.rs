use serde::{Deserialize, Serialize};

/// A capability a module can request. The broker compares this list against the
/// module's actual behaviour only as far as it can observe it; permissions are
/// therefore an *informed consent* mechanism, not a sandbox by themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Microphone,
    Audio,
    Network,
    Display,
    Input,
    Camera,
    Bluetooth,
    Usb,
    FilesystemRead,
    FilesystemWrite,
    SystemService,
    KernelModule,
    CredentialAccess,
}

impl Permission {
    pub fn as_str(self) -> &'static str {
        match self {
            Permission::Microphone => "microphone",
            Permission::Audio => "audio",
            Permission::Network => "network",
            Permission::Display => "display",
            Permission::Input => "input",
            Permission::Camera => "camera",
            Permission::Bluetooth => "bluetooth",
            Permission::Usb => "usb",
            Permission::FilesystemRead => "filesystem_read",
            Permission::FilesystemWrite => "filesystem_write",
            Permission::SystemService => "system_service",
            Permission::KernelModule => "kernel_module",
            Permission::CredentialAccess => "credential_access",
        }
    }

    /// Permissions that need an explicit, per-install user confirmation because
    /// they reach outside the module's own data directory.
    pub fn is_privileged(self) -> bool {
        matches!(
            self,
            Permission::FilesystemWrite
                | Permission::SystemService
                | Permission::KernelModule
                | Permission::CredentialAccess
        )
    }
}

/// How disruptive applying a change is. This drives the confirmation policy in
/// the broker and the "no reboot by default" rule of the Evolution Engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    /// Reads configuration or hardware state; no mutation.
    ReadOnly,
    /// Level 1: applied instantly (theme, keymap, user preference).
    Level1Instant,
    /// Level 2: a component or service is reloaded.
    Level2Reload,
    /// Level 3: a module is installed, activated, deactivated or removed.
    Level3Extension,
    /// Level 4: requires a controlled restart of a component.
    Level4Restart,
    /// Irreversible if the snapshot is lost, or touches security boundaries.
    Dangerous,
}

impl Risk {
    pub fn as_str(self) -> &'static str {
        match self {
            Risk::ReadOnly => "read_only",
            Risk::Level1Instant => "level1_instant",
            Risk::Level2Reload => "level2_reload",
            Risk::Level3Extension => "level3_extension",
            Risk::Level4Restart => "level4_restart",
            Risk::Dangerous => "dangerous",
        }
    }

    /// Level 4 and Dangerous operations require the caller to echo back a
    /// deterministic confirmation token derived from the exact operation.
    pub fn requires_confirmation(self) -> bool {
        matches!(self, Risk::Level4Restart | Risk::Dangerous)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privileged_permissions_are_exactly_the_cross_boundary_ones() {
        assert!(Permission::SystemService.is_privileged());
        assert!(Permission::CredentialAccess.is_privileged());
        assert!(!Permission::Network.is_privileged());
    }

    #[test]
    fn confirmation_is_required_from_level4_upwards() {
        assert!(!Risk::Level3Extension.requires_confirmation());
        assert!(Risk::Level4Restart.requires_confirmation());
        assert!(Risk::Dangerous.requires_confirmation());
    }
}
