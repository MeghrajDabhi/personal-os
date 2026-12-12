use personalos_common::{Operation, Risk};

/// Who is asking. On a live system this is filled from SO_PEERCRED; in tests it
/// is constructed directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerContext {
    pub uid: u32,
    pub pid: u32,
    /// True when the caller is root. Personal OS 0.1 is a live system whose
    /// session user *is* root; adding a group-based admin check is part of the
    /// graphics module, where a desktop user exists.
    pub is_admin: bool,
}

impl PeerContext {
    pub fn root() -> Self {
        PeerContext {
            uid: 0,
            pid: 0,
            is_admin: true,
        }
    }

    pub fn desktop_user(uid: u32) -> Self {
        PeerContext {
            uid,
            pid: 0,
            is_admin: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Policy {
    /// Installing modules is a mutation of the base system; allow it only for
    /// administrators.
    pub allow_install: bool,
    /// Hex ed25519 keys trusted for module signatures.
    pub trusted_keys: Vec<String>,
    /// Refuse unsigned modules. The default is true and the broker refuses to
    /// start with `false` unless explicitly asked on the command line.
    pub require_signature: bool,
    /// Maximum bytes returned by ReadFileText.
    pub max_read_bytes: usize,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            allow_install: true,
            trusted_keys: Vec::new(),
            require_signature: true,
            max_read_bytes: 256 * 1024,
        }
    }
}

/// The decision for one (operation, peer) pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Allowed, but the request must carry the confirmation token.
    NeedsConfirmation,
    Deny(String),
}

impl Policy {
    pub fn decide(&self, op: &Operation, peer: &PeerContext) -> Decision {
        let risk = op.risk();

        // Mutation always needs an administrator. Reads are available to the
        // session user (the AI runs as that user, not as root).
        if risk != Risk::ReadOnly && !peer.is_admin {
            return Decision::Deny(format!(
                "{} changes the system and requires an administrator session",
                op.name()
            ));
        }

        if matches!(op, Operation::InstallModule { .. }) && !self.allow_install {
            return Decision::Deny("module installation is disabled by policy".into());
        }

        if risk.requires_confirmation() {
            return Decision::NeedsConfirmation;
        }
        Decision::Allow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_user_cannot_mutate_but_can_read() {
        let policy = Policy::default();
        let user = PeerContext::desktop_user(1000);
        assert_eq!(policy.decide(&Operation::InspectHardware, &user), Decision::Allow);
        assert!(matches!(
            policy.decide(&Operation::ChangeTheme { theme: "x".into() }, &user),
            Decision::Deny(_)
        ));
    }

    #[test]
    fn restore_snapshot_needs_confirmation_even_for_root() {
        let policy = Policy::default();
        let decision = policy.decide(
            &Operation::RestoreSnapshot { id: "s".into() },
            &PeerContext::root(),
        );
        assert_eq!(decision, Decision::NeedsConfirmation);
    }

    #[test]
    fn install_can_be_disabled_by_policy() {
        let policy = Policy {
            allow_install: false,
            ..Policy::default()
        };
        assert!(matches!(
            policy.decide(
                &Operation::InstallModule { path: "/x".into() },
                &PeerContext::root()
            ),
            Decision::Deny(_)
        ));
    }
}
