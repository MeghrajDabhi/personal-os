use std::fmt;

use zeroize::Zeroize;

use personalos_common::{Error, Result};

/// A secret that never appears in `Debug` output or error messages.
#[derive(Clone)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> SecretString {
        SecretString(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Replace occurrences of the secret in a message (e.g. a provider error
    /// body) so a key cannot leak through an error path.
    pub fn redact(&self, text: &str) -> String {
        if self.0.is_empty() {
            return text.to_string();
        }
        text.replace(&self.0, "<redacted>")
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretString(<redacted>)")
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// Root-only credential store.
///
/// Layout: `var/lib/personalos/secrets/ai/<provider-id>.key`, directory 0700,
/// file 0600. Keys are never written to the configuration tree, and the broker's
/// read allowlist excludes this directory entirely.
pub struct CredentialStore {
    dir: std::path::PathBuf,
}

impl CredentialStore {
    pub fn new(system_root: impl Into<std::path::PathBuf>) -> CredentialStore {
        CredentialStore {
            dir: system_root
                .into()
                .join("var/lib/personalos/secrets/ai"),
        }
    }

    pub fn set(&self, provider_id: &str, key: &str) -> Result<()> {
        validate_id(provider_id)?;
        if key.trim().is_empty() {
            return Err(Error::Invalid("API key must not be empty".into()));
        }
        std::fs::create_dir_all(&self.dir)?;
        restrict_permissions(&self.dir, 0o700)?;
        let path = self.path_for(provider_id);
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, key.trim().as_bytes())?;
        restrict_permissions(&tmp, 0o600)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn get(&self, provider_id: &str) -> Result<SecretString> {
        validate_id(provider_id)?;
        let path = self.path_for(provider_id);
        let value = std::fs::read_to_string(&path).map_err(|_| {
            Error::NotFound(format!(
                "no API key stored for provider '{provider_id}'; run 'personal ai key set {provider_id}'"
            ))
        })?;
        Ok(SecretString::new(value.trim().to_string()))
    }

    pub fn delete(&self, provider_id: &str) -> Result<bool> {
        validate_id(provider_id)?;
        let path = self.path_for(provider_id);
        if path.exists() {
            std::fs::remove_file(&path)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn contains(&self, provider_id: &str) -> bool {
        validate_id(provider_id)
            .map(|_| self.path_for(provider_id).exists())
            .unwrap_or(false)
    }

    fn path_for(&self, provider_id: &str) -> std::path::PathBuf {
        self.dir.join(format!("{provider_id}.key"))
    }
}

fn validate_id(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > 64 {
        return Err(Error::Invalid("provider id must be 1..=64 characters".into()));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Err(Error::Invalid(
            "provider id may only contain lower-case letters, digits, '-' and '_'".into(),
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn restrict_permissions(path: &std::path::Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    Ok(())
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &std::path::Path, _mode: u32) -> Result<()> {
    // On the build host there is no POSIX mode to set; the real system is Linux.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (CredentialStore, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "pos-creds-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        (CredentialStore::new(&root), root)
    }

    #[test]
    fn key_round_trips_and_is_deleted() {
        let (store, _root) = store();
        store.set("openai", "sk-test-123456").unwrap();
        let key = store.get("openai").unwrap();
        assert_eq!(key.expose(), "sk-test-123456");
        assert!(store.contains("openai"));
        assert!(store.delete("openai").unwrap());
        assert!(!store.contains("openai"));
    }

    #[test]
    fn debug_output_never_contains_the_secret() {
        let secret = SecretString::new("sk-super-secret-value");
        let debug = format!("{secret:?}");
        assert!(!debug.contains("sk-super-secret-value"));
        assert!(debug.contains("redacted"));
        assert_eq!(
            secret.redact("failed with sk-super-secret-value"),
            "failed with <redacted>"
        );
    }

    #[test]
    fn rejects_path_traversal_ids() {
        let (store, _root) = store();
        assert!(store.set("../../etc/shadow", "x").is_err());
        assert!(store.set("OpenAI", "x").is_err());
        assert!(store.set("ok-id_1", "x").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn key_file_is_not_world_readable() {
        use std::os::unix::fs::PermissionsExt;
        let (store, root) = store();
        store.set("anthropic", "sk-ant").unwrap();
        let path = root.join("var/lib/personalos/secrets/ai/anthropic.key");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = std::fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
    }
}
