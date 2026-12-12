//! The Personal OS module manifest (`.posm` packages) and its signatures.
//!
//! Design rules that are enforced here:
//!
//! * A manifest is signed over its **exact bytes**, not over a re-serialised
//!   form. Signature verification never depends on JSON key ordering.
//! * The signature also covers the *content digest* of the payload, so a valid
//!   signature cannot be transplanted onto different files.
//! * `api_version` is the Personal OS extension API the module was written for.
//!   A module whose major version differs is rejected instead of silently
//!   breaking the base system.
//! * Module ids are lower-case, dot-separated and validated before any file is
//!   written, so an id can safely be used as a directory name.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::hash::{hex_decode, sha256_hex};
use crate::permission::Permission;

/// The extension API major version implemented by this build.
pub const SUPPORTED_API_MAJOR: u64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleType {
    /// A user-facing application.
    Application,
    /// Extends the operating system itself (drivers, system daemons, /usr).
    System,
    /// Only changes configuration.
    Configuration,
    /// Adds a background service.
    Service,
    /// Extends or replaces the graphical shell.
    Interface,
    /// Extends the Evolution Engine itself (planner providers, validators).
    Evolution,
}

impl ModuleType {
    pub fn as_str(self) -> &'static str {
        match self {
            ModuleType::Application => "application",
            ModuleType::System => "system",
            ModuleType::Configuration => "configuration",
            ModuleType::Service => "service",
            ModuleType::Interface => "interface",
            ModuleType::Evolution => "evolution",
        }
    }

    /// Types whose failure can degrade the base system, so a rollback path is
    /// mandatory.
    pub fn needs_rollback(self) -> bool {
        matches!(
            self,
            ModuleType::System | ModuleType::Service | ModuleType::Evolution
        )
    }
}

impl FromStr for ModuleType {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "application" => ModuleType::Application,
            "system" => ModuleType::System,
            "configuration" => ModuleType::Configuration,
            "service" => ModuleType::Service,
            "interface" => ModuleType::Interface,
            "evolution" => ModuleType::Evolution,
            other => {
                return Err(Error::Invalid(format!(
                    "unknown module type '{other}' (expected application, system, configuration, service, interface or evolution)"
                )))
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dependency {
    pub id: String,
    /// semver requirement, e.g. "^1.2". Empty means "any version".
    #[serde(default)]
    pub version_req: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Publisher {
    pub name: String,
    /// Identifier of the signing key, so a user can tell two releases by the
    /// same publisher apart.
    #[serde(default)]
    pub key_id: String,
    /// Hex-encoded ed25519 public key. Optional in the manifest because the
    /// trusted key normally comes from the local keyring or the registry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hooks {
    /// Informational: what the module does when installed. Hooks are never run
    /// by the AI; they require an explicit user-confirmed install.
    #[serde(default)]
    pub install: Vec<String>,
    #[serde(default)]
    pub remove: Vec<String>,
    /// Commands the module author uses to test the module (documentation only).
    #[serde(default)]
    pub test: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compatibility {
    /// Free-form hardware requirement, e.g. "x86_64" or "x86_64,nvidia".
    #[serde(default)]
    pub platform: String,
    /// Minimum amount of RAM in MiB, if the module cares.
    #[serde(default)]
    pub min_ram_mib: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: String,
    #[serde(rename = "type")]
    pub module_type: ModuleType,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    #[serde(default)]
    pub rollback_supported: bool,
    #[serde(default)]
    pub publisher: Option<Publisher>,
    #[serde(default)]
    pub hooks: Hooks,
    #[serde(default)]
    pub compatibility: Compatibility,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Warning,
    Error,
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Severity::Warning => write!(f, "warning"),
            Severity::Error => write!(f, "error"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    pub field: String,
    pub message: String,
}

impl Issue {
    fn error(field: &str, message: impl Into<String>) -> Self {
        Issue {
            severity: Severity::Error,
            field: field.to_string(),
            message: message.into(),
        }
    }

    fn warning(field: &str, message: impl Into<String>) -> Self {
        Issue {
            severity: Severity::Warning,
            field: field.to_string(),
            message: message.into(),
        }
    }
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Manifest> {
        serde_json::from_slice(bytes).map_err(Error::from)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        serde_json::to_vec_pretty(self).map_err(Error::from)
    }

    /// Full validation against a supported API major version.
    pub fn validate(&self, api_major: u64) -> Vec<Issue> {
        let mut issues = Vec::new();

        if !valid_id(&self.id) {
            issues.push(Issue::error(
                "id",
                "id must be 3-64 characters of lower-case letters, digits, dots, dashes or underscores, and must not start or end with a separator",
            ));
        }
        if self.name.trim().is_empty() {
            issues.push(Issue::error("name", "name must not be empty"));
        }
        if Version::parse(&self.version).is_err() {
            issues.push(Issue::error(
                "version",
                format!("'{}' is not a semantic version", self.version),
            ));
        }
        match api_major_of(&self.api_version) {
            Some(major) if major == api_major => {}
            Some(major) => issues.push(Issue::error(
                "api_version",
                format!(
                    "module targets extension API {major}.x but this system provides {api_major}.x"
                ),
            )),
            None => issues.push(Issue::error(
                "api_version",
                format!("'{}' is not a valid API version", self.api_version),
            )),
        }

        let mut seen = std::collections::BTreeSet::new();
        for p in &self.permissions {
            if !seen.insert(p.as_str()) {
                issues.push(Issue::warning(
                    "permissions",
                    format!("permission '{}' is listed twice", p.as_str()),
                ));
            }
        }

        if self.module_type.needs_rollback() && !self.rollback_supported {
            issues.push(Issue::error(
                "rollback_supported",
                format!(
                    "{} modules must declare rollback_supported: true",
                    self.module_type.as_str()
                ),
            ));
        }

        if self.hooks.install.iter().any(|h| h.contains("rm -rf /")) {
            issues.push(Issue::error(
                "hooks.install",
                "hook contains a destructive pattern; packages may not ship 'rm -rf /' hooks",
            ));
        }

        for dep in &self.dependencies {
            if !valid_id(&dep.id) {
                issues.push(Issue::error(
                    "dependencies",
                    format!("dependency id '{}' is not valid", dep.id),
                ));
            }
            if dep.id == self.id {
                issues.push(Issue::error(
                    "dependencies",
                    "a module may not depend on itself",
                ));
            }
            if !dep.version_req.trim().is_empty() && VersionReq::parse(&dep.version_req).is_err() {
                issues.push(Issue::error(
                    "dependencies",
                    format!(
                        "dependency '{}' has an invalid version requirement '{}'",
                        dep.id, dep.version_req
                    ),
                ));
            }
        }

        issues
    }

    pub fn is_valid(&self, api_major: u64) -> bool {
        !self
            .validate(api_major)
            .iter()
            .any(|i| i.severity == Severity::Error)
    }

    /// Permissions that will require an explicit confirmation during install.
    pub fn privileged_permissions(&self) -> Vec<Permission> {
        let mut out: Vec<Permission> = self
            .permissions
            .iter()
            .copied()
            .filter(|p| p.is_privileged())
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

fn valid_id(id: &str) -> bool {
    if id.len() < 3 || id.len() > 64 {
        return false;
    }
    let bytes = id.as_bytes();
    let is_sep = |c: u8| matches!(c, b'.' | b'-' | b'_');
    let first = bytes[0];
    let last = bytes[bytes.len() - 1];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) || is_sep(last) {
        return false;
    }
    if !bytes.iter().all(|c| {
        c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-' | b'_')
    }) {
        return false;
    }
    // Reject empty components: "a..b", "a--b" and "a__b" are not ids, even
    // though every character is individually allowed.
    id.split(['.', '-', '_']).all(|part| !part.is_empty())
}

/// Parse "1", "1.0" or "1.2.3" and return the major version.
pub fn api_major_of(api_version: &str) -> Option<u64> {
    let trimmed = api_version.trim();
    if trimmed.is_empty() {
        return None;
    }
    let major_part = trimmed.split('.').next()?;
    major_part.parse::<u64>().ok()
}

/// Deterministic digest over the payload's file contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadDigest {
    /// path -> sha256(content)
    pub files: BTreeMap<String, String>,
    /// sha256 over the sorted "path\0hash\n" list.
    pub digest: String,
}

impl PayloadDigest {
    pub fn compute<I>(entries: I) -> PayloadDigest
    where
        I: IntoIterator<Item = (String, Vec<u8>)>,
    {
        let mut files = BTreeMap::new();
        for (path, data) in entries {
            files.insert(path, sha256_hex(&data));
        }
        let mut canonical = String::new();
        for (path, hash) in &files {
            canonical.push_str(path);
            canonical.push('\0');
            canonical.push_str(hash);
            canonical.push('\n');
        }
        PayloadDigest {
            files,
            digest: sha256_hex(canonical.as_bytes()),
        }
    }

    /// Verify that a set of files matches this digest.
    pub fn verify<I>(&self, entries: I) -> Result<()>
    where
        I: IntoIterator<Item = (String, Vec<u8>)>,
    {
        let actual = PayloadDigest::compute(entries);
        if actual.digest != self.digest || actual.files != self.files {
            return Err(Error::Signature(format!(
                "payload digest mismatch (expected {}, got {})",
                self.digest, actual.digest
            )));
        }
        Ok(())
    }
}

fn signing_message(manifest_bytes: &[u8], payload: &PayloadDigest) -> Vec<u8> {
    let mut msg = Vec::with_capacity(manifest_bytes.len() + payload.digest.len() + 16);
    msg.extend_from_slice(b"personalos-module-v1\n");
    msg.extend_from_slice(manifest_bytes);
    msg.push(b'\n');
    msg.extend_from_slice(payload.digest.as_bytes());
    msg
}

fn public_key_from_hex(hex: &str) -> Result<VerifyingKey> {
    let raw = hex_decode(hex.trim())?;
    let arr: [u8; 32] = raw
        .as_slice()
        .try_into()
        .map_err(|_| Error::Signature("public key must be 32 bytes".into()))?;
    VerifyingKey::from_bytes(&arr).map_err(|e| Error::Signature(e.to_string()))
}

/// Verify a manifest signature over the raw manifest bytes plus payload digest.
pub fn verify_manifest_signature(
    manifest_bytes: &[u8],
    payload: &PayloadDigest,
    signature_hex: &str,
    public_key_hex: &str,
) -> Result<()> {
    let key = public_key_from_hex(public_key_hex)?;
    let raw = hex_decode(signature_hex.trim())?;
    let arr: [u8; 64] = raw
        .as_slice()
        .try_into()
        .map_err(|_| Error::Signature("signature must be 64 bytes".into()))?;
    let signature = Signature::from_bytes(&arr);
    key.verify_strict(&signing_message(manifest_bytes, payload), &signature)
        .map_err(|e| Error::Signature(e.to_string()))
}

/// Sign a manifest (used by the packaging tool and by tests).
pub fn sign_manifest(
    manifest_bytes: &[u8],
    payload: &PayloadDigest,
    signing_key: &SigningKey,
) -> String {
    let signature = signing_key.sign(&signing_message(manifest_bytes, payload));
    crate::hash::hex_encode(&signature.to_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Manifest {
        Manifest {
            id: "os.personal.example".into(),
            name: "Example".into(),
            version: "1.0.0".into(),
            api_version: "1".into(),
            module_type: ModuleType::Application,
            description: "test".into(),
            permissions: vec![Permission::Network],
            dependencies: vec![],
            rollback_supported: true,
            publisher: Some(Publisher {
                name: "Tester".into(),
                key_id: "test-key".into(),
                public_key: None,
            }),
            hooks: Hooks::default(),
            compatibility: Compatibility::default(),
        }
    }

    #[test]
    fn valid_manifest_passes() {
        let issues = sample().validate(SUPPORTED_API_MAJOR);
        assert!(issues.is_empty(), "{issues:?}");
    }

    #[test]
    fn rejects_path_traversal_ids() {
        for bad in ["../../etc", "A.B", "a", "a..b", "-start", "end-", "id/with/slash"] {
            let mut m = sample();
            m.id = bad.into();
            assert!(
                !m.is_valid(SUPPORTED_API_MAJOR),
                "id {bad:?} must be rejected"
            );
        }
    }

    #[test]
    fn rejects_incompatible_api_major() {
        let mut m = sample();
        m.api_version = "2.0".into();
        assert!(!m.is_valid(SUPPORTED_API_MAJOR));
        m.api_version = "1.4.2".into();
        assert!(m.is_valid(SUPPORTED_API_MAJOR));
    }

    #[test]
    fn system_modules_require_rollback() {
        let mut m = sample();
        m.module_type = ModuleType::System;
        m.rollback_supported = false;
        assert!(!m.is_valid(SUPPORTED_API_MAJOR));
        m.rollback_supported = true;
        assert!(m.is_valid(SUPPORTED_API_MAJOR));
    }

    #[test]
    fn signature_covers_manifest_and_payload() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let manifest = sample();
        let bytes = manifest.to_bytes().unwrap();
        let payload = PayloadDigest::compute(vec![("root/usr/bin/example".into(), b"hello".to_vec())]);
        let sig = sign_manifest(&bytes, &payload, &key);
        let pk_hex = crate::hash::hex_encode(key.verifying_key().as_bytes());

        verify_manifest_signature(&bytes, &payload, &sig, &pk_hex).expect("valid signature");

        // Tampered manifest.
        let mut tampered = bytes.clone();
        tampered.push(b' ');
        assert!(verify_manifest_signature(&tampered, &payload, &sig, &pk_hex).is_err());

        // Tampered payload.
        let other = PayloadDigest::compute(vec![("root/usr/bin/example".into(), b"evil".to_vec())]);
        assert!(verify_manifest_signature(&bytes, &other, &sig, &pk_hex).is_err());
    }

    #[test]
    fn digest_is_order_independent() {
        let a = PayloadDigest::compute(vec![
            ("b".into(), b"2".to_vec()),
            ("a".into(), b"1".to_vec()),
        ]);
        let b = PayloadDigest::compute(vec![
            ("a".into(), b"1".to_vec()),
            ("b".into(), b"2".to_vec()),
        ]);
        assert_eq!(a.digest, b.digest);
        a.verify(vec![("a".into(), b"1".to_vec()), ("b".into(), b"2".to_vec())])
            .unwrap();
    }
}
