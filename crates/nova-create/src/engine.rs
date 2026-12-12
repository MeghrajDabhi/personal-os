//! NOVA Creation Engine.
//!
//! Takes a request plus a generated extension source tree and performs the full
//! lifecycle: inspect the existing interfaces, plan, build, test, run the
//! extension in the headless host, stage an immutable generation, ask for
//! approval, activate it (symlink flip + live reload) and keep the previous
//! generation for rollback.
//!
//! It never runs as root on its own and never touches paths outside the system
//! root it is given; tests point it at a temporary directory.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use nova_ext_proto::{Permissions, PROTO_VERSION};
use personalos_common::hash::sha256_hex;
use serde::{Deserialize, Serialize};

use crate::store::{valid_id, Store};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub abi: u32,
    pub entry: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub permissions: Permissions,
}

#[derive(Debug, Clone)]
pub struct ApplyOptions {
    pub repo: PathBuf,
    pub root: PathBuf,
    pub id: String,
    pub source: PathBuf,
    pub request: String,
    pub shell: PathBuf,
    pub assume_yes: bool,
    pub skip_tests: bool,
}

#[derive(Debug, Serialize)]
pub struct ApplyReport {
    pub id: String,
    pub request: String,
    pub generation: String,
    pub previous: Option<String>,
    pub activated: bool,
    pub binary_sha256: String,
    pub source_sha256: String,
    pub tests_passed: bool,
    pub smoke_passed: bool,
    pub log: String,
}

struct Log {
    path: PathBuf,
    file: std::fs::File,
}

impl Log {
    fn create(dir: &Path, id: &str) -> Result<Log, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        let path = dir.join(format!("{}-{id}.log", unix_millis()));
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("create {}: {e}", path.display()))?;
        Ok(Log { path, file })
    }

    fn line(&mut self, message: &str) {
        let _ = writeln!(self.file, "{message}");
    }

    fn block(&mut self, label: &str, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let _ = writeln!(self.file, "--- {label} ---");
        let _ = self.file.write_all(bytes);
        if !bytes.ends_with(b"\n") {
            let _ = writeln!(self.file);
        }
    }
}

pub fn apply(options: ApplyOptions) -> Result<ApplyReport, String> {
    let manifest_path = options.source.join("extension.json");
    let manifest_bytes = std::fs::read(&manifest_path)
        .map_err(|e| format!("read {}: {e}", manifest_path.display()))?;
    let manifest: ExtensionManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| format!("parse {}: {e}", manifest_path.display()))?;
    validate_manifest(&manifest, &options.id)?;

    let store = Store::new(&options.root);
    let mut log = Log::create(&options.root.join("var/log/nova/create"), &options.id)?;
    log.line(&format!(
        "NOVA creation engine: id={} version={} abi={}",
        manifest.id, manifest.version, manifest.abi
    ));
    log.line(&format!("request: {}", options.request));
    log.line(&format!("source: {}", options.source.display()));

    // 1. Inspect existing sources and interfaces.
    log.line("\n[stage 1/8] inspect");
    let abi_source = options.repo.join("crates/nova-proto/src/lib.rs");
    let abi_digest = std::fs::read(&abi_source)
        .map(|bytes| sha256_hex(&bytes))
        .map_err(|e| format!("read {}: {e}", abi_source.display()))?;
    log.line(&format!(
        "ABI {PROTO_VERSION} from {} ({abi_digest})",
        abi_source.display()
    ));
    let source_digest = source_digest(&options.source)?;
    log.line(&format!("source digest: {source_digest}"));

    // 2. Plan.
    log.line("\n[stage 2/8] plan");
    for step in plan_steps(&manifest) {
        log.line(&format!("  - {step}"));
    }

    // 3. Build.
    log.line("\n[stage 3/8] build");
    let build_dir = options.root.join("var/lib/nova/build");
    let cargo_manifest = options.source.join("Cargo.toml");
    run(
        &mut log,
        "cargo",
        &[
            "build".into(),
            "--manifest-path".into(),
            path_arg(&cargo_manifest),
            "--target-dir".into(),
            path_arg(&build_dir),
            "--bin".into(),
            manifest.entry.clone(),
        ],
        &options.repo,
    )?;
    let binary = build_dir.join("debug").join(&manifest.entry);
    if !binary.is_file() {
        return Err(format!("build did not produce {}", binary.display()));
    }
    let binary_digest = sha256_hex(&std::fs::read(&binary).map_err(|e| e.to_string())?);
    log.line(&format!("binary: {} ({binary_digest})", binary.display()));

    // 4. Tests.
    let mut tests_passed = false;
    if options.skip_tests {
        log.line("\n[stage 4/8] tests skipped by request");
    } else {
        log.line("\n[stage 4/8] tests");
        run(
            &mut log,
            "cargo",
            &[
                "test".into(),
                "--manifest-path".into(),
                path_arg(&cargo_manifest),
                "--target-dir".into(),
                path_arg(&build_dir),
            ],
            &options.repo,
        )?;
        tests_passed = true;
    }

    // 5. Run the new component in the headless host.
    log.line("\n[stage 5/8] headless smoke test");
    let permissions_path = options
        .root
        .join("var/log/nova/create")
        .join(format!("{}-permissions.json", options.id));
    std::fs::write(
        &permissions_path,
        serde_json::to_vec_pretty(&manifest.permissions).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("write permissions: {e}"))?;
    let smoke_events = options.repo.join("tests/nova/smoke.json");
    let smoke_log = options.root.join("var/log/nova/create").join(format!(
        "{}-smoke.ppm",
        options.id
    ));
    let smoke_summary = options
        .root
        .join("var/log/nova/create")
        .join(format!("{}-smoke.json", options.id));
    let mut smoke_args = vec![
        "headless".to_string(),
        "--extension".to_string(),
        path_arg(&binary),
        "--frames".to_string(),
        "240".to_string(),
        "--permissions".to_string(),
        path_arg(&permissions_path),
        "--out".to_string(),
        path_arg(&smoke_log),
        "--summary".to_string(),
        path_arg(&smoke_summary),
    ];
    let have_events = smoke_events.is_file();
    if have_events {
        smoke_args.push("--events".into());
        smoke_args.push(path_arg(&smoke_events));
    }
    run(&mut log, &path_arg(&options.shell), &smoke_args, &options.repo)?;
    verify_smoke(&smoke_summary, have_events)?;
    let smoke_passed = true;

    // 6. Stage an immutable generation (still not active).
    log.line("\n[stage 6/8] stage generation");
    let (generation, state) = store.stage(
        &options.id,
        &options.source,
        &binary,
        &manifest.entry,
        &String::from_utf8_lossy(&manifest_bytes),
        &manifest.permissions,
        &source_digest,
        tests_passed,
        &options.request,
        &log.path,
    )?;
    log.line(&format!("staged {generation} (previous active: {:?})", state.active));

    // 7. Approval.
    log.line("\n[stage 7/8] approval");
    if !options.assume_yes {
        println!(
            "\nExtension: {} {} (ABI {})\nPermissions: {:?}\nTests: {}\nSmoke: {}\nGeneration: {}\n",
            manifest.id, manifest.version, manifest.abi, manifest.permissions, tests_passed, smoke_passed, generation
        );
        print!("Activate this generation? [y/N] ");
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|e| format!("read approval: {e}"))?;
        let approved = matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes");
        if !approved {
            log.line("approval declined; the generation stays staged and inactive");
            return Err("not approved; nothing was activated".into());
        }
    } else {
        log.line("approval granted with --yes");
    }

    // 8. Activate and, if a host is running, reload it.
    log.line("\n[stage 8/8] activate");
    let active = store.activate(&options.id, &generation)?;
    let reloaded = reload(&options.root);
    log.line(&format!("active generation: {generation}"));
    log.line(&format!("live reload: {}", if reloaded { "sent" } else { "no running shell" }));

    let report = ApplyReport {
        id: options.id.clone(),
        request: options.request.clone(),
        generation: generation.clone(),
        previous: active.previous.clone(),
        activated: true,
        binary_sha256: binary_digest,
        source_sha256: source_digest,
        tests_passed,
        smoke_passed,
        log: log.path.display().to_string(),
    };
    let report_path = options
        .root
        .join("var/log/nova/create")
        .join(format!("{}-apply.json", options.id));
    std::fs::write(
        &report_path,
        serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("write report: {e}"))?;
    log.line(&format!("report: {}", report_path.display()));
    Ok(report)
}

pub fn inspect(repo: &Path) -> Result<serde_json::Value, String> {
    let abi_source = repo.join("crates/nova-proto/src/lib.rs");
    let abi_digest = std::fs::read(&abi_source)
        .map(|bytes| sha256_hex(&bytes))
        .map_err(|e| format!("read {}: {e}", abi_source.display()))?;

    let mut extensions = Vec::new();
    let extensions_dir = repo.join("extensions");
    if let Ok(entries) = std::fs::read_dir(&extensions_dir) {
        for entry in entries.flatten() {
            let manifest = entry.path().join("extension.json");
            let Ok(bytes) = std::fs::read(&manifest) else {
                continue;
            };
            let Ok(parsed) = serde_json::from_slice::<ExtensionManifest>(&bytes) else {
                continue;
            };
            extensions.push(serde_json::json!({
                "source": entry.path().display().to_string(),
                "manifest": parsed,
                "source_sha256": source_digest(&entry.path()).unwrap_or_default(),
            }));
        }
    }

    Ok(serde_json::json!({
        "abi": PROTO_VERSION,
        "protocol": {
            "crate": "crates/nova-proto",
            "sha256": abi_digest,
        },
        "hosts": {
            "headless": "nova-shell headless (implemented, used by the engine's tests)",
            "wayland_layer_shell": "not implemented yet (next milestone)",
        },
        "extensions": extensions,
        "notes": [
            "extensions are separate processes; they receive pixels/input over a socket and can only return named actions",
            "the host filters status by the manifest permissions and validates every action",
        ],
    }))
}

pub fn plan(repo: &Path, id: &str, request: &str) -> Result<serde_json::Value, String> {
    let source = repo.join("extensions").join(id);
    let manifest_path = source.join("extension.json");
    let manifest: ExtensionManifest = serde_json::from_slice(
        &std::fs::read(&manifest_path).map_err(|e| format!("read {}: {e}", manifest_path.display()))?,
    )
    .map_err(|e| format!("parse manifest: {e}"))?;
    validate_manifest(&manifest, id)?;
    Ok(serde_json::json!({
        "request": request,
        "id": manifest.id,
        "name": manifest.name,
        "version": manifest.version,
        "abi": manifest.abi,
        "entry": manifest.entry,
        "permissions": manifest.permissions,
        "source": source.display().to_string(),
        "steps": plan_steps(&manifest),
        "safety": [
            "the extension runs as the invoking user, never as root",
            "the extension has no compositor, filesystem or exec access",
            "status data is filtered by the declared permissions",
            "launch actions must name a command from the declared launcher set",
            "activation is a symlink flip; the previous generation is kept",
        ],
    }))
}

pub fn plan_steps(manifest: &ExtensionManifest) -> Vec<String> {
    vec![
        "inspect the extension ABI and the existing source tree".into(),
        format!("build {} with cargo", manifest.entry),
        "run the extension's automated tests".into(),
        "run the built binary in the headless host and verify frames/actions".into(),
        "stage an immutable generation with source and logs".into(),
        "request approval".into(),
        "activate by flipping the current symlink".into(),
        "reload a running host if one is listening".into(),
    ]
}

pub fn reload(root: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::io::Write as _;
        let socket = root.join("run/nova/control.sock");
        if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&socket) {
            if stream.write_all(b"reload\n").is_ok() {
                return true;
            }
        }
    }
    false
}

fn validate_manifest(manifest: &ExtensionManifest, id: &str) -> Result<(), String> {
    if manifest.id != id {
        return Err(format!(
            "manifest id '{}' does not match requested id '{id}'",
            manifest.id
        ));
    }
    if !valid_id(&manifest.id) {
        return Err(format!("invalid extension id '{}'", manifest.id));
    }
    if manifest.abi != PROTO_VERSION {
        return Err(format!(
            "extension targets ABI {}, this host implements {PROTO_VERSION}",
            manifest.abi
        ));
    }
    if manifest.version.trim().is_empty() {
        return Err("manifest version is empty".into());
    }
    if manifest.entry.is_empty()
        || manifest.entry.contains('/')
        || manifest.entry.contains('\\')
        || manifest.entry.contains("..")
    {
        return Err(format!("invalid entry point '{}'", manifest.entry));
    }
    Ok(())
}

fn verify_smoke(summary: &Path, require_launch: bool) -> Result<(), String> {
    let bytes = std::fs::read(summary)
        .map_err(|e| format!("smoke summary is missing ({}): {e}", summary.display()))?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("parse smoke summary: {e}"))?;
    let energies = value["energy"]
        .as_array()
        .ok_or_else(|| "smoke summary has no energy trace".to_string())?;
    let visible = energies.iter().filter(|e| e.as_u64().unwrap_or(0) > 0).count();
    if visible == 0 {
        return Err("the extension never drew anything in the headless host".into());
    }
    if require_launch {
        let actions = value["actions"].as_array().cloned().unwrap_or_default();
        let launched = actions.iter().any(|action| {
            action["accepted"].as_bool().unwrap_or(false)
                && action["action"].get("Launch").is_some()
        });
        if !launched {
            return Err("the smoke test's click did not produce an accepted Launch action".into());
        }
    }
    Ok(())
}

fn run(log: &mut Log, program: &str, args: &[String], cwd: &Path) -> Result<(), String> {
    log.line(&format!("$ {program} {}", args.join(" ")));
    let output = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| format!("run {program}: {e}"))?;
    log.block("stdout", &output.stdout);
    log.block("stderr", &output.stderr);
    if !output.status.success() {
        return Err(format!(
            "{program} {} failed with {} (see {})",
            args.first().map(String::as_str).unwrap_or(""),
            output.status,
            log.path.display()
        ));
    }
    Ok(())
}

fn path_arg(path: &Path) -> String {
    path.display().to_string()
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// SHA-256 over sorted (relative path, contents) pairs.
pub fn source_digest(dir: &Path) -> Result<String, String> {
    let mut files = Vec::new();
    collect(dir, dir, &mut files)?;
    files.sort();
    let mut data = Vec::new();
    for (relative, path) in files {
        data.extend_from_slice(relative.as_bytes());
        data.push(0);
        data.extend_from_slice(
            &std::fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?,
        );
        data.push(0);
    }
    Ok(sha256_hex(&data))
}

fn collect(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("read {}: {error}", dir.display())),
    };
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        if name == "target" {
            continue;
        }
        let path = entry.path();
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        if file_type.is_dir() {
            collect(base, &path, out)?;
        } else if file_type.is_file() {
            let relative = path
                .strip_prefix(base)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            out.push((relative, path));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> ExtensionManifest {
        ExtensionManifest {
            id: "demo".into(),
            name: "Demo".into(),
            version: "0.1.0".into(),
            abi: PROTO_VERSION,
            entry: "demo".into(),
            description: String::new(),
            permissions: Permissions::default(),
        }
    }

    #[test]
    fn manifest_validation_rejects_mismatched_ids_and_abis() {
        assert!(validate_manifest(&manifest(), "demo").is_ok());
        assert!(validate_manifest(&manifest(), "other").is_err());

        let mut bad_abi = manifest();
        bad_abi.abi = PROTO_VERSION + 1;
        assert!(validate_manifest(&bad_abi, "demo").is_err());

        let mut bad_entry = manifest();
        bad_entry.entry = "../escape".into();
        assert!(validate_manifest(&bad_entry, "demo").is_err());
    }

    #[test]
    fn source_digest_changes_when_a_file_changes() {
        let dir = std::env::temp_dir().join(format!("nova-digest-{}", unix_millis()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), b"fn main() {}").unwrap();
        let first = source_digest(&dir).unwrap();
        std::fs::write(dir.join("src/main.rs"), b"fn main() { }").unwrap();
        let second = source_digest(&dir).unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn plan_steps_cover_the_whole_lifecycle() {
        let steps = plan_steps(&manifest());
        assert!(steps.len() >= 8);
        assert!(steps.iter().any(|s| s.contains("build")));
        assert!(steps.iter().any(|s| s.contains("approval")));
        assert!(steps.iter().any(|s| s.contains("activate")));
    }
}