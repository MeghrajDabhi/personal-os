//! Module lifecycle tests: a package is built, signed, installed, verified,
//! tampered with and removed. These are the guarantees the broker relies on.

use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;
use personalos_common::{hash, Manifest, ModuleType, Permission, Publisher, API_MAJOR};
use personalos_manager::{build_package, InstallOptions, Manager};

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "personalos-mod-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn manifest(id: &str, version: &str) -> Manifest {
    Manifest {
        id: id.into(),
        name: "Test Module".into(),
        version: version.into(),
        api_version: "1".into(),
        module_type: ModuleType::Application,
        description: "a module used by tests".into(),
        permissions: vec![Permission::Network],
        dependencies: vec![],
        rollback_supported: true,
        publisher: Some(Publisher {
            name: "CI".into(),
            key_id: "ci-key".into(),
            public_key: None,
        }),
        hooks: Default::default(),
        compatibility: Default::default(),
    }
}

fn package_for(manifest: &Manifest, key: &SigningKey, extra: &[(&str, &str)]) -> Vec<u8> {
    assert!(manifest.is_valid(API_MAJOR));
    let manifest_bytes = manifest.to_bytes().unwrap();
    let mut files: Vec<(String, Vec<u8>)> = vec![(
        "usr/share/personalos/example.txt".into(),
        b"hello from a module".to_vec(),
    )];
    for (path, content) in extra {
        files.push(((*path).to_string(), content.as_bytes().to_vec()));
    }
    build_package(&manifest_bytes, &files, key).unwrap()
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn signed_module_installs_and_activates() {
    let root = temp_root("install");
    let key = SigningKey::from_bytes(&[9u8; 32]);
    let pubkey = hash::hex_encode(key.verifying_key().as_bytes());
    let m = manifest("os.personal.example", "1.0.0");
    let pkg = package_for(&m, &key, &[]);
    let path = root.join("example.posm");
    write(&path, &pkg);

    let manager = Manager::new(&root);
    let opts = InstallOptions {
        trusted_keys: vec![pubkey],
        require_signature: true,
    };
    let outcome = manager.install(&path, &opts).unwrap();
    assert_eq!(outcome.module.id, "os.personal.example");
    assert!(!outcome.module.enabled, "installing must not auto-activate");

    let enabled = manager.set_enabled("os.personal.example", true).unwrap();
    assert!(enabled.enabled);

    // Payload is present at the recorded location.
    let installed = root
        .join(&enabled.install_path)
        .join("root/usr/share/personalos/example.txt");
    assert_eq!(
        std::fs::read_to_string(installed).unwrap(),
        "hello from a module"
    );
}

#[test]
fn unsigned_module_is_rejected_when_signatures_are_required() {
    let root = temp_root("unsigned");
    let key = SigningKey::from_bytes(&[3u8; 32]);
    let m = manifest("os.personal.unsigned", "1.0.0");
    // Build a package without the signature member: a tar with manifest+payload only.
    let manifest_bytes = m.to_bytes().unwrap();
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(manifest_bytes.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, "manifest.json", manifest_bytes.as_slice())
        .unwrap();
    let data = b"x".to_vec();
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, "payload/usr/bin/x", data.as_slice())
        .unwrap();
    let raw = builder.into_inner().unwrap();
    let path = root.join("unsigned.posm");
    std::fs::write(&path, raw).unwrap();

    let manager = Manager::new(&root);
    let err = manager
        .install(
            &path,
            &InstallOptions {
                trusted_keys: vec![],
                require_signature: true,
            },
        )
        .unwrap_err();
    assert!(format!("{err}").contains("not signed"), "{err}");
    let _ = key;
}

#[test]
fn tampered_manifest_is_rejected() {
    let root = temp_root("tamper");
    let key = SigningKey::from_bytes(&[11u8; 32]);
    let pubkey = hash::hex_encode(key.verifying_key().as_bytes());
    let m = manifest("os.personal.tamper", "1.0.0");
    let pkg = package_for(&m, &key, &[]);

    // Flip one byte inside manifest.json inside the tar.
    let needle = b"\"1.0.0\"";
    let pos = pkg
        .windows(needle.len())
        .position(|w| w == needle)
        .expect("version string present");
    let mut tampered = pkg.clone();
    tampered[pos + 2] = b'9'; // 1.0.0 -> 9.0.0

    let path = root.join("tampered.posm");
    write(&path, &tampered);

    let manager = Manager::new(&root);
    let err = manager
        .install(
            &path,
            &InstallOptions {
                trusted_keys: vec![pubkey],
                require_signature: true,
            },
        )
        .unwrap_err();
    let text = format!("{err}");
    assert!(
        text.contains("signature") || text.contains("digest") || text.contains("rejected"),
        "unexpected error: {text}"
    );
}

#[test]
fn modifying_installed_files_blocks_activation() {
    let root = temp_root("verify");
    let key = SigningKey::from_bytes(&[5u8; 32]);
    let pubkey = hash::hex_encode(key.verifying_key().as_bytes());
    let m = manifest("os.personal.verify", "1.0.0");
    let pkg = package_for(&m, &key, &[]);
    let path = root.join("verify.posm");
    write(&path, &pkg);

    let manager = Manager::new(&root);
    manager
        .install(
            &path,
            &InstallOptions {
                trusted_keys: vec![pubkey],
                require_signature: true,
            },
        )
        .unwrap();

    let module = manager.get("os.personal.verify").unwrap();
    let file = root
        .join(&module.install_path)
        .join("root/usr/share/personalos/example.txt");
    std::fs::write(&file, "tampered").unwrap();

    let err = manager.set_enabled("os.personal.verify", true).unwrap_err();
    assert!(format!("{err}").contains("digest"), "{err}");
}

#[test]
fn missing_dependency_blocks_install() {
    let root = temp_root("deps");
    let key = SigningKey::from_bytes(&[13u8; 32]);
    let pubkey = hash::hex_encode(key.verifying_key().as_bytes());
    let mut m = manifest("os.personal.dependent", "1.0.0");
    m.dependencies = vec![personalos_common::Dependency {
        id: "os.personal.required".into(),
        version_req: "^1.0".into(),
    }];
    let pkg = package_for(&m, &key, &[]);
    let path = root.join("dependent.posm");
    write(&path, &pkg);

    let manager = Manager::new(&root);
    let err = manager
        .install(
            &path,
            &InstallOptions {
                trusted_keys: vec![pubkey],
                require_signature: true,
            },
        )
        .unwrap_err();
    assert!(format!("{err}").contains("requires"), "{err}");
}

#[test]
fn packaging_rejects_an_escaping_payload_path() {
    let key = SigningKey::from_bytes(&[17u8; 32]);
    let m = manifest("os.personal.escape", "1.0.0");
    let manifest_bytes = m.to_bytes().unwrap();
    let err = build_package(
        &manifest_bytes,
        &[("../../etc/passwd".to_string(), b"pwned".to_vec())],
        &key,
    )
    .unwrap_err();
    assert!(format!("{err}").contains("escapes"), "{err}");
}

#[test]
fn install_rejects_a_hand_built_tar_with_an_escaping_path() {
    let root = temp_root("escape-install");
    let key = SigningKey::from_bytes(&[17u8; 32]);
    let pubkey = hash::hex_encode(key.verifying_key().as_bytes());
    let m = manifest("os.personal.escape", "1.0.0");
    let manifest_bytes = m.to_bytes().unwrap();

    // Build the archive by hand so the packaging-side check is bypassed and the
    // install-side check is the one under test.
    let payload = b"pwned".to_vec();
    let digest = personalos_common::PayloadDigest::compute(vec![(
        "../../etc/passwd".to_string(),
        payload.clone(),
    )]);
    let signature = personalos_common::sign_manifest(&manifest_bytes, &digest, &key);
    let mut builder = tar::Builder::new(Vec::new());
    for (name, data) in [
        ("manifest.json", manifest_bytes.as_slice()),
        ("manifest.json.sig", signature.as_bytes()),
        ("payload/../../etc/passwd", payload.as_slice()),
    ] {
        // The name is written into the header directly: tar::Builder::append_data
        // refuses to write a `..` path itself, which is exactly the protection
        // this test wants to bypass in order to exercise the install side.
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        {
            let gnu = header.as_gnu_mut().unwrap();
            gnu.name[..name.len()].copy_from_slice(name.as_bytes());
        }
        header.set_cksum();
        builder.append(&header, data).unwrap();
    }
    let raw = builder.into_inner().unwrap();
    let path = root.join("escape.posm");
    write(&path, &raw);

    let manager = Manager::new(&root);
    let err = manager
        .install(
            &path,
            &InstallOptions {
                trusted_keys: vec![pubkey],
                require_signature: true,
            },
        )
        .unwrap_err();
    assert!(format!("{err}").contains("escapes"), "{err}");
    assert!(!root.join("etc/passwd").exists());
}

#[test]
fn remove_refuses_to_break_dependents() {
    let root = temp_root("remove");
    let key = SigningKey::from_bytes(&[19u8; 32]);
    let pubkey = hash::hex_encode(key.verifying_key().as_bytes());
    let manager = Manager::new(&root);
    let opts = InstallOptions {
        trusted_keys: vec![pubkey],
        require_signature: true,
    };

    let base = manifest("os.personal.base", "1.0.0");
    let base_path = root.join("base.posm");
    write(&base_path, &package_for(&base, &key, &[]));
    manager.install(&base_path, &opts).unwrap();

    let mut dependent = manifest("os.personal.dependent", "1.0.0");
    dependent.dependencies = vec![personalos_common::Dependency {
        id: "os.personal.base".into(),
        version_req: ">=1.0.0".into(),
    }];
    let dep_path = root.join("dependent.posm");
    write(&dep_path, &package_for(&dependent, &key, &[]));
    manager.install(&dep_path, &opts).unwrap();

    let err = manager.remove("os.personal.base").unwrap_err();
    assert!(format!("{err}").contains("depends"), "{err}");

    // Removing the dependent first succeeds, then the base.
    manager.remove("os.personal.dependent").unwrap();
    manager.remove("os.personal.base").unwrap();
    assert!(manager.index().unwrap().modules.is_empty());
}

#[test]
fn package_archive_is_plain_tar_and_inspectable() {
    let root = temp_root("inspect");
    let key = SigningKey::from_bytes(&[23u8; 32]);
    let m = manifest("os.personal.inspect", "2.1.0");
    let raw = package_for(&m, &key, &[]);
    // A plain tar: no compression magic, and readable by the tar crate.
    assert_ne!(&raw[..2], &[0x1f, 0x8b]);
    let mut archive = tar::Archive::new(raw.as_slice());
    let names: Vec<String> = archive
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().to_string_lossy().to_string())
        .collect();
    assert!(names.contains(&"manifest.json".to_string()));
    assert!(names.contains(&"manifest.json.sig".to_string()));
    assert!(names.iter().any(|n| n.starts_with("payload/")));
    let _ = root;
}
