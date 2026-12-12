//! The Personal OS System Control API.
//!
//! The AI never receives a shell and never runs as root. It can only emit
//! `Operation` values, which the broker classifies (risk + required permission)
//! and either executes, asks the user to confirm, or refuses.

use serde::{Deserialize, Serialize};

use crate::hash::sha256_hex;
use crate::permission::{Permission, Risk};

pub const API_VERSION: &str = "1.0.0";
/// Major version of the control API. Modules declare the API they target.
pub const API_MAJOR: u64 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    /// Read the effective system configuration, optionally a single key.
    ReadSystemConfiguration {
        #[serde(default)]
        key: Option<String>,
    },
    InspectHardware,
    ListInstalledModules,
    GetModule {
        id: String,
    },

    // --- Level 1: instant ---
    ChangeTheme {
        theme: String,
    },
    ChangeKeyboardMapping {
        shortcut: String,
        action: String,
    },
    CreateSnapshot {
        label: String,
    },
    ListSnapshots,

    // --- Level 2: component reload ---
    ReloadService {
        unit: String,
    },
    ChangeResourcePolicy {
        unit: String,
        #[serde(default)]
        cpu_weight: Option<u32>,
        #[serde(default)]
        memory_max_bytes: Option<u64>,
    },

    // --- Level 3: module lifecycle ---
    InstallModule {
        path: String,
    },
    ActivateModule {
        id: String,
    },
    DeactivateModule {
        id: String,
    },
    RemoveModule {
        id: String,
    },

    // --- Level 4: controlled restart ---
    RestoreSnapshot {
        id: String,
    },

    // --- Read-only inspection used to plan changes ---
    ReadFileText {
        path: String,
    },
    ListDirectory {
        path: String,
    },
}

impl Operation {
    pub fn name(&self) -> &'static str {
        match self {
            Operation::ReadSystemConfiguration { .. } => "ReadSystemConfiguration",
            Operation::InspectHardware => "InspectHardware",
            Operation::ListInstalledModules => "ListInstalledModules",
            Operation::GetModule { .. } => "GetModule",
            Operation::ChangeTheme { .. } => "ChangeTheme",
            Operation::ChangeKeyboardMapping { .. } => "ChangeKeyboardMapping",
            Operation::CreateSnapshot { .. } => "CreateSnapshot",
            Operation::ListSnapshots => "ListSnapshots",
            Operation::ReloadService { .. } => "ReloadService",
            Operation::ChangeResourcePolicy { .. } => "ChangeResourcePolicy",
            Operation::InstallModule { .. } => "InstallModule",
            Operation::ActivateModule { .. } => "ActivateModule",
            Operation::DeactivateModule { .. } => "DeactivateModule",
            Operation::RemoveModule { .. } => "RemoveModule",
            Operation::RestoreSnapshot { .. } => "RestoreSnapshot",
            Operation::ReadFileText { .. } => "ReadFileText",
            Operation::ListDirectory { .. } => "ListDirectory",
        }
    }

    pub fn risk(&self) -> Risk {
        match self {
            Operation::ReadSystemConfiguration { .. }
            | Operation::InspectHardware
            | Operation::ListInstalledModules
            | Operation::GetModule { .. }
            | Operation::ListSnapshots
            | Operation::ReadFileText { .. }
            | Operation::ListDirectory { .. } => Risk::ReadOnly,

            Operation::ChangeTheme { .. }
            | Operation::ChangeKeyboardMapping { .. }
            | Operation::CreateSnapshot { .. } => Risk::Level1Instant,

            Operation::ReloadService { .. } | Operation::ChangeResourcePolicy { .. } => {
                Risk::Level2Reload
            }

            Operation::InstallModule { .. }
            | Operation::ActivateModule { .. }
            | Operation::DeactivateModule { .. }
            | Operation::RemoveModule { .. } => Risk::Level3Extension,

            Operation::RestoreSnapshot { .. } => Risk::Dangerous,
        }
    }

    /// The capability a caller must hold to execute this operation.
    pub fn permission(&self) -> Option<Permission> {
        match self {
            Operation::ChangeTheme { .. } | Operation::ChangeKeyboardMapping { .. } => {
                Some(Permission::Display)
            }
            Operation::ReloadService { .. } | Operation::ChangeResourcePolicy { .. } => {
                Some(Permission::SystemService)
            }
            Operation::InstallModule { .. }
            | Operation::ActivateModule { .. }
            | Operation::DeactivateModule { .. }
            | Operation::RemoveModule { .. } => Some(Permission::FilesystemWrite),
            Operation::RestoreSnapshot { .. } => Some(Permission::SystemService),
            _ => None,
        }
    }

    /// Deterministic token the caller must echo back for Level 4 / Dangerous
    /// operations. Derived from the exact operation, so approving one operation
    /// cannot authorise a different one.
    pub fn confirm_token(&self) -> String {
        let canonical = serde_json::to_string(self).unwrap_or_else(|_| self.name().to_string());
        format!("confirm:{}", &sha256_hex(canonical.as_bytes())[..16])
    }

    /// Human-readable description used in approval prompts and logs.
    pub fn summary(&self) -> String {
        match self {
            Operation::ReadSystemConfiguration { key } => match key {
                Some(k) => format!("read configuration '{k}'"),
                None => "read all system configuration".into(),
            },
            Operation::InspectHardware => "inspect hardware".into(),
            Operation::ListInstalledModules => "list installed modules".into(),
            Operation::GetModule { id } => format!("inspect module '{id}'"),
            Operation::ChangeTheme { theme } => format!("change theme to '{theme}'"),
            Operation::ChangeKeyboardMapping { shortcut, action } => {
                format!("bind {shortcut} to {action}")
            }
            Operation::CreateSnapshot { label } => format!("create snapshot '{label}'"),
            Operation::ListSnapshots => "list snapshots".into(),
            Operation::ReloadService { unit } => format!("reload service '{unit}'"),
            Operation::ChangeResourcePolicy { unit, .. } => {
                format!("change resource policy of '{unit}'")
            }
            Operation::InstallModule { path } => format!("install module from '{path}'"),
            Operation::ActivateModule { id } => format!("activate module '{id}'"),
            Operation::DeactivateModule { id } => format!("deactivate module '{id}'"),
            Operation::RemoveModule { id } => format!("remove module '{id}'"),
            Operation::RestoreSnapshot { id } => format!("restore snapshot '{id}'"),
            Operation::ReadFileText { path } => format!("read text file '{path}'"),
            Operation::ListDirectory { path } => format!("list directory '{path}'"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub id: String,
    pub op: Operation,
    /// Must equal `op.confirm_token()` for operations that need confirmation.
    #[serde(default)]
    pub confirm: Option<String>,
}

impl Request {
    pub fn new(op: Operation) -> Self {
        Request {
            id: String::new(),
            op,
            confirm: None,
        }
    }

    pub fn confirmed(&self) -> bool {
        match &self.confirm {
            Some(token) => token == &self.op.confirm_token(),
            None => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: String,
    pub message: String,
}

impl ApiError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        ApiError {
            code: code.to_string(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
    pub risk: Risk,
    /// True when the broker needs `Request::confirm` before it will execute.
    #[serde(default)]
    pub requires_confirmation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_token: Option<String>,
}

impl Response {
    pub fn ok(data: serde_json::Value, risk: Risk) -> Self {
        Response {
            ok: true,
            data: Some(data),
            error: None,
            risk,
            requires_confirmation: false,
            confirm_token: None,
        }
    }

    pub fn empty(risk: Risk) -> Self {
        Response {
            ok: true,
            data: None,
            error: None,
            risk,
            requires_confirmation: false,
            confirm_token: None,
        }
    }

    pub fn err(code: &str, message: impl Into<String>, risk: Risk) -> Self {
        Response {
            ok: false,
            data: None,
            error: Some(ApiError::new(code, message)),
            risk,
            requires_confirmation: false,
            confirm_token: None,
        }
    }

    pub fn confirm_required(op: &Operation) -> Self {
        Response {
            ok: false,
            data: None,
            error: Some(ApiError::new(
                "confirmation_required",
                format!(
                    "'{}' is a {} operation and needs explicit confirmation",
                    op.summary(),
                    op.risk().as_str()
                ),
            )),
            risk: op.risk(),
            requires_confirmation: true,
            confirm_token: Some(op.confirm_token()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_token_is_stable_and_operation_specific() {
        let a = Operation::RestoreSnapshot { id: "snap-1".into() };
        let b = Operation::RestoreSnapshot { id: "snap-2".into() };
        assert_eq!(a.confirm_token(), a.clone().confirm_token());
        assert_ne!(a.confirm_token(), b.confirm_token());
        assert!(a.confirm_token().starts_with("confirm:"));
    }

    #[test]
    fn approval_of_one_operation_does_not_approve_another() {
        let approved = Request {
            id: "1".into(),
            op: Operation::RestoreSnapshot { id: "snap-1".into() },
            confirm: Some(Operation::RestoreSnapshot { id: "snap-1".into() }.confirm_token()),
        };
        assert!(approved.confirmed());

        let swapped = Request {
            confirm: approved.confirm.clone(),
            ..Request::new(Operation::RestoreSnapshot {
                id: "snap-evil".into(),
            })
        };
        assert!(!swapped.confirmed());
    }

    #[test]
    fn risk_levels_match_the_architecture_document() {
        assert_eq!(Operation::ChangeTheme { theme: "x".into() }.risk(), Risk::Level1Instant);
        assert_eq!(Operation::ReloadService { unit: "u".into() }.risk(), Risk::Level2Reload);
        assert_eq!(
            Operation::InstallModule { path: "p".into() }.risk(),
            Risk::Level3Extension
        );
        assert_eq!(
            Operation::RestoreSnapshot { id: "s".into() }.risk(),
            Risk::Dangerous
        );
        assert!(Operation::RestoreSnapshot { id: "s".into() }.risk().requires_confirmation());
    }

    #[test]
    fn operations_round_trip_through_json() {
        let ops = vec![
            Operation::ReadSystemConfiguration { key: None },
            Operation::InspectHardware,
            Operation::CreateSnapshot { label: "before".into() },
            Operation::ChangeResourcePolicy {
                unit: "personalos-broker.service".into(),
                cpu_weight: Some(200),
                memory_max_bytes: Some(512 * 1024 * 1024),
            },
        ];
        for op in ops {
            let json = serde_json::to_string(&op).unwrap();
            let back: Operation = serde_json::from_str(&json).unwrap();
            assert_eq!(op, back);
        }
    }
}
