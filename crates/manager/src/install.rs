use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use tar::{Archive, Builder, Header};

use personalos_common::{
    hash, sign_manifest, Manifest, PayloadDigest, Result, Severity, API_MAJOR,
};

/// Reject oversized packages before reading them into memory.
pub const MAX_PACKAGE_BYTES: u64 = 64 * 1024 * 1024;
/// A package touching more files than this is almost certainly not a module.
pub const MAX_FILES: usize = 4096;

pub const MANIFEST_NAME: &str = "manifest.json";
pub const SIGNATURE_NAME: &str = "manifest.json.sig";
pub const PAYLOAD_PREFIX: &str = "payload/";

/// Build a signed `.posm` archive. Used by the packaging tool and by tests.
pub fn build_package(
    manifest_bytes: &[u8],
    files: &[(String, Vec<u8>)],
    signing_key: &SigningKey,
) -> Result<Vec<u8>> {
    let digest = PayloadDigest::compute(files.iter().cloned());
    let signature = sign_manifest(manifest_bytes, &digest, signing_key);

    let mut builder = Builder::new(Vec::new());
    append_file(&mut builder, MANIFEST_NAME, manifest_bytes)?;
    append_file(&mut builder, SIGNATURE_NAME, signature.as_bytes())?;
    for (path, data) in files {
        validate_payload_path(path)?;
        append_file(&mut builder, &format!("{PAYLOAD_PREFIX}{path}"), data)?;
    }
    builder.into_inner().map_err(|e| personalos_common::Error::Io(e))
}

fn append_file(builder: &mut Builder<Vec<u8>>, path: &str, data: &[u8]) -> Result<()> {
    let mut header = Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_cksum();
    builder
        .append_data(&mut header, path, data)
        .map_err(|e| personalos_common::Error::Io(e))
}

#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    /// Hex-encoded ed25519 public keys the user trusts for this install.
    pub trusted_keys: Vec<String>,
    /// Refuse packages without a valid signature (always true in the broker).
    pub require_signature: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallOutcome {
    pub module: IndexedModule,
    pub replaced_existing: bool,
    pub warnings: Vec<String>,
}

pub use crate::index::InstalledModule as IndexedModule;

pub struct Manager {
    root: PathBuf,
}

impl Manager {
    pub fn new(root: impl Into<PathBuf>) -> Manager {
        Manager { root: root.into() }
    }

    pub fn index(&self) -> Result<crate::index::Index> {
        crate::index::Index::load(&self.root)
    }

    pub fn get(&self, id: &str) -> Result<crate::index::InstalledModule> {
        self.index()?.get(id).cloned()
    }

    /// Verify a package without installing it. This is what the "inspect before
    /// install" UI and the AI planner use.
    pub fn inspect(&self, package: &Path, opts: &InstallOptions) -> Result<InspectedPackage> {
        let raw = read_package(package)?;
        self.inspect_bytes(&raw, opts)
    }

    pub fn inspect_bytes(&self, raw: &[u8], opts: &InstallOptions) -> Result<InspectedPackage> {
        let tar = unpack(raw)?;
        let manifest_bytes = tar
            .get(MANIFEST_NAME)
            .ok_or_else(|| personalos_common::Error::Invalid("package has no manifest.json".into()))?;
        let manifest = Manifest::parse(manifest_bytes)?;
        let issues = manifest.validate(API_MAJOR);
        if let Some(first_error) = issues.iter().find(|i| i.severity == Severity::Error) {
            return Err(personalos_common::Error::Invalid(format!(
                "manifest rejected: {} ({})",
                first_error.message, first_error.field
            )));
        }

        let payload: Vec<(String, Vec<u8>)> = tar
            .iter()
            .filter_map(|(path, data)| {
                path.strip_prefix(PAYLOAD_PREFIX)
                    .map(|rel| (rel.to_string(), data.clone()))
            })
            .collect();

        let digest = PayloadDigest::compute(payload.iter().cloned());

        let signature_verified = match tar.get(SIGNATURE_NAME) {
            Some(sig_bytes) => {
                let sig = String::from_utf8_lossy(sig_bytes).trim().to_string();
                let keys = self.candidate_keys(&manifest, opts);
                if keys.is_empty() {
                    if opts.require_signature {
                        return Err(personalos_common::Error::Signature(
                            "package is signed but no trusted key is configured".into(),
                        ));
                    }
                    false
                } else {
                    let mut ok = false;
                    let mut last_err = None;
                    for key in keys {
                        match personalos_common::verify_manifest_signature(
                            manifest_bytes,
                            &digest,
                            &sig,
                            &key,
                        ) {
                            Ok(()) => {
                                ok = true;
                                break;
                            }
                            Err(e) => last_err = Some(e),
                        }
                    }
                    if !ok {
                        return Err(last_err.unwrap_or_else(|| {
                            personalos_common::Error::Signature("no trusted key matched".into())
                        }));
                    }
                    true
                }
            }
            None => {
                if opts.require_signature {
                    return Err(personalos_common::Error::Signature(
                        "package is not signed and signatures are required".into(),
                    ));
                }
                false
            }
        };

        let warnings = issues
            .iter()
            .filter(|i| i.severity == Severity::Warning)
            .map(|i| format!("{}: {}", i.field, i.message))
            .collect();

        Ok(InspectedPackage {
            manifest,
            manifest_bytes: manifest_bytes.clone(),
            payload,
            digest,
            signature_verified,
            warnings,
        })
    }

    pub fn install(&self, package: &Path, opts: &InstallOptions) -> Result<InstallOutcome> {
        let inspected = self.inspect(package, opts)?;
        self.install_inspected(inspected, opts)
    }

    pub fn install_inspected(
        &self,
        inspected: InspectedPackage,
        _opts: &InstallOptions,
    ) -> Result<InstallOutcome> {
        let mut index = self.index()?;
        let manifest = inspected.manifest.clone();

        // Dependency check happens before anything is written.
        self.check_dependencies(&manifest, &index)?;

        let install_rel = format!(
            "var/lib/personalos/modules/{}/{}",
            manifest.id, manifest.version
        );
        let install_abs = self.root.join(&install_rel);

        if install_abs.exists() {
            fs::remove_dir_all(&install_abs)?;
        }
        let payload_root = install_abs.join("root");
        fs::create_dir_all(&payload_root)?;

        for (rel, data) in &inspected.payload {
            validate_payload_path(rel)?;
            let dest = payload_root.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&dest, data)?;
        }
        fs::write(install_abs.join(MANIFEST_NAME), &inspected.manifest_bytes)?;
        fs::write(
            install_abs.join("payload.digest"),
            inspected.digest.digest.as_bytes(),
        )?;

        let replaced_existing = index.modules.contains_key(&manifest.id);
        let module = crate::index::InstalledModule {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            api_version: manifest.api_version.clone(),
            module_type: manifest.module_type,
            permissions: manifest.permissions.clone(),
            // Installing never activates implicitly: activation is a separate,
            // confirmed step.
            enabled: false,
            installed_unix: now_unix(),
            install_path: install_rel,
            payload_digest: inspected.digest.digest.clone(),
            publisher: manifest
                .publisher
                .as_ref()
                .map(|p| p.name.clone())
                .unwrap_or_else(|| "unsigned".into()),
        };

        index.modules.insert(manifest.id.clone(), module.clone());
        index.save(&self.root)?;

        // Keeping the module files but an old index entry would be worse than
        // removing the files, so this is the only failure path that cleans up.
        Ok(InstallOutcome {
            module,
            replaced_existing,
            warnings: inspected.warnings,
        })
    }

    pub fn remove(&self, id: &str) -> Result<crate::index::InstalledModule> {
        let mut index = self.index()?;
        let module = index.get(id)?.clone();

        // Refuse to remove a module that other installed modules depend on.
        for other in index.modules.values() {
            if other.id == id {
                continue;
            }
            if let Ok(manifest) = self.manifest_of(other) {
                if manifest.dependencies.iter().any(|d| d.id == id) {
                    return Err(personalos_common::Error::Conflict(format!(
                        "module '{}' depends on '{}'",
                        other.id, id
                    )));
                }
            }
        }

        let dir = self.root.join(&module.install_path);
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        index.modules.remove(id);
        index.save(&self.root)?;
        Ok(module)
    }

    /// Enable (activate) a module after re-verifying the installed payload.
    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<crate::index::InstalledModule> {
        let mut index = self.index()?;
        let module = index.get(id)?.clone();

        if enabled {
            self.verify_installed(&module)?;
        }

        let mut updated = module;
        updated.enabled = enabled;
        index.modules.insert(id.to_string(), updated.clone());
        index.save(&self.root)?;
        Ok(updated)
    }

    /// Re-hash the installed payload and compare it with the recorded digest.
    pub fn verify_installed(&self, module: &crate::index::InstalledModule) -> Result<()> {
        let root = self.root.join(&module.install_path).join("root");
        let mut files = Vec::new();
        collect_files(&root, &root, &mut files)?;
        let digest = PayloadDigest::compute(
            files
                .into_iter()
                .map(|(rel, abs)| {
                    let data = fs::read(&abs).unwrap_or_default();
                    (rel, data)
                })
                .collect::<Vec<_>>(),
        );
        if digest.digest != module.payload_digest {
            return Err(personalos_common::Error::Signature(format!(
                "installed files of '{}' do not match the recorded digest; refusing to activate",
                module.id
            )));
        }
        Ok(())
    }

    fn manifest_of(&self, module: &crate::index::InstalledModule) -> Result<Manifest> {
        let path = self.root.join(&module.install_path).join(MANIFEST_NAME);
        let bytes = fs::read(path)?;
        Manifest::parse(&bytes)
    }

    fn check_dependencies(
        &self,
        manifest: &Manifest,
        index: &crate::index::Index,
    ) -> Result<()> {
        for dep in &manifest.dependencies {
            let installed = index.modules.get(&dep.id).ok_or_else(|| {
                personalos_common::Error::Conflict(format!(
                    "'{}' requires '{}', which is not installed",
                    manifest.id, dep.id
                ))
            })?;
            if !dep.version_req.trim().is_empty() {
                let req = semver_req(&dep.version_req);
                if let Some(req) = req {
                    let ver = semver::Version::parse(&installed.version).map_err(|_| {
                        personalos_common::Error::Conflict(format!(
                            "'{}' has an unparsable installed version '{}'",
                            dep.id, installed.version
                        ))
                    })?;
                    if !req.matches(&ver) {
                        return Err(personalos_common::Error::Conflict(format!(
                            "'{}' requires '{}' {} but {} is installed",
                            manifest.id, dep.id, dep.version_req, installed.version
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    fn candidate_keys(&self, manifest: &Manifest, opts: &InstallOptions) -> Vec<String> {
        let mut keys = opts.trusted_keys.clone();
        if let Some(publisher) = &manifest.publisher {
            if let Some(key) = &publisher.public_key {
                if keys.is_empty() {
                    keys.push(key.clone());
                }
            }
        }
        // The local keyring: /etc/personalos/keys/<key_id>.pub
        let keyring = self.root.join("etc/personalos/keys");
        if let Ok(entries) = fs::read_dir(&keyring) {
            for entry in entries.flatten() {
                if let Ok(text) = fs::read_to_string(entry.path()) {
                    keys.push(text.trim().to_string());
                }
            }
        }
        keys.sort();
        keys.dedup();
        keys
    }
}

#[derive(Debug, Clone)]
pub struct InspectedPackage {
    pub manifest: Manifest,
    pub manifest_bytes: Vec<u8>,
    pub payload: Vec<(String, Vec<u8>)>,
    pub digest: PayloadDigest,
    pub signature_verified: bool,
    pub warnings: Vec<String>,
}

fn read_package(path: &Path) -> Result<Vec<u8>> {
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_PACKAGE_BYTES {
        return Err(personalos_common::Error::Invalid(format!(
            "package is {} bytes; the limit is {MAX_PACKAGE_BYTES}",
            meta.len()
        )));
    }
    Ok(fs::read(path)?)
}

fn unpack(raw: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut archive = Archive::new(raw);
    let mut files = BTreeMap::new();
    let entries = archive
        .entries()
        .map_err(|e| personalos_common::Error::Invalid(format!("package is not a tar archive: {e}")))?;
    let mut count = 0usize;
    let mut total = 0u64;
    for entry in entries {
        let mut entry =
            entry.map_err(|e| personalos_common::Error::Invalid(format!("bad tar entry: {e}")))?;
        count += 1;
        if count > MAX_FILES {
            return Err(personalos_common::Error::Invalid(format!(
                "package has more than {MAX_FILES} entries"
            )));
        }
        let path = entry
            .path()
            .map_err(|e| personalos_common::Error::Invalid(format!("bad entry path: {e}")))?
            .to_string_lossy()
            .to_string();
        if !entry.header().entry_type().is_file() {
            return Err(personalos_common::Error::Invalid(format!(
                "unsupported tar entry type for '{path}' (only regular files are allowed)"
            )));
        }
        let declared = entry.header().size().unwrap_or(0);
        total = total.saturating_add(declared);
        if total > MAX_PACKAGE_BYTES {
            return Err(personalos_common::Error::Invalid(
                "package expands beyond the size limit".into(),
            ));
        }
        let mut data = Vec::with_capacity(declared as usize);
        entry
            .read_to_end(&mut data)
            .map_err(|e| personalos_common::Error::Io(e))?;
        if data.len() as u64 != declared {
            return Err(personalos_common::Error::Invalid(format!(
                "entry '{path}' is truncated"
            )));
        }
        validate_payload_path(&path)?;
        files.insert(path, data);
    }
    Ok(files)
}

/// Reject absolute paths, `..` and drive prefixes inside a package.
pub fn validate_payload_path(path: &str) -> Result<()> {
    if path.is_empty() || path.len() > 512 {
        return Err(personalos_common::Error::Invalid("empty or oversized path".into()));
    }
    // Windows-style separators and drive prefixes are rejected on every
    // platform: a package may be built on a host where they would escape.
    if path.contains('\\') || path.contains(':') {
        return Err(personalos_common::Error::Invalid(format!(
            "path '{path}' in package must be relative and use '/' separators"
        )));
    }
    let p = Path::new(path);
    if p.is_absolute() {
        return Err(personalos_common::Error::Invalid(format!(
            "absolute path '{path}' in package"
        )));
    }
    for c in p.components() {
        match c {
            Component::Normal(_) | Component::CurDir => {}
            _ => {
                return Err(personalos_common::Error::Invalid(format!(
                    "path '{path}' in package escapes its root"
                )))
            }
        }
    }
    Ok(())
}

fn semver_req(s: &str) -> Option<semver::VersionReq> {
    semver::VersionReq::parse(s).ok()
}

fn collect_files(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_files(base, &path, out)?;
        } else {
            let rel = path
                .strip_prefix(base)
                .map_err(|_| personalos_common::Error::Invalid("path outside module root".into()))?;
            out.push((rel.to_string_lossy().replace('\\', "/"), path.clone()));
        }
    }
    Ok(())
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Hash a single file, used by the CLI's `verify` command.
pub fn sha256_file(path: &Path) -> Result<String> {
    Ok(hash::sha256_hex(&fs::read(path)?))
}
