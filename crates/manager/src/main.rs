//! Command line front end for module management.
//!
//! Every command takes `--root`, so the exact same code runs against `/` on a
//! live system and against a scratch directory in CI.

use std::path::PathBuf;
use std::process::ExitCode;

use personalos_common::{Error, Result};
use personalos_manager::{InstallOptions, Manager};

fn usage() -> ! {
    eprintln!(
        "personalos-manager {}\n\
         \n\
         USAGE:\n\
         \x20 personalos-manager list    --root DIR\n\
         \x20 personalos-manager inspect --root DIR FILE.posm\n\
         \x20 personalos-manager install --root DIR FILE.posm [--trust KEY_HEX] [--require-signature]\n\
         \x20 personalos-manager enable  --root DIR ID\n\
         \x20 personalos-manager disable --root DIR ID\n\
         \x20 personalos-manager remove  --root DIR ID\n",
        env!("CARGO_PKG_VERSION")
    );
    std::process::exit(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn positional(args: &[String], index: usize) -> Option<String> {
    let value_flags = ["--root", "--trust"];
    let mut positionals = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if value_flags.contains(&args[i].as_str()) {
            i += 2;
            continue;
        }
        if args[i].starts_with("--") {
            i += 1;
            continue;
        }
        positionals.push(args[i].clone());
        i += 1;
    }
    positionals.get(index).cloned()
}

fn run(args: &[String]) -> Result<()> {
    let command = args.first().map(String::as_str).unwrap_or_else(|| usage());
    let root: PathBuf = value(args, "--root")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    let manager = Manager::new(root);

    match command {
        "list" => {
            let index = manager.index()?;
            if index.modules.is_empty() {
                println!("no modules installed");
            }
            for module in index.modules.values() {
                println!(
                    "{} {} [{}] {} — permissions: {}",
                    module.id,
                    module.version,
                    module.module_type.as_str(),
                    if module.enabled { "enabled" } else { "disabled" },
                    module
                        .permissions
                        .iter()
                        .map(|p| p.as_str())
                        .collect::<Vec<_>>()
                        .join(",")
                );
            }
            Ok(())
        }
        "inspect" => {
            let file = positional(args, 1).ok_or_else(|| Error::Invalid("missing FILE.posm".into()))?;
            let opts = install_options(args);
            let inspected = manager.inspect(&PathBuf::from(file), &opts)?;
            println!(
                "{} {} by {}",
                inspected.manifest.id,
                inspected.manifest.version,
                inspected
                    .manifest
                    .publisher
                    .as_ref()
                    .map(|p| p.name.as_str())
                    .unwrap_or("unknown publisher")
            );
            println!("signature: {}", if inspected.signature_verified { "verified" } else { "NOT verified" });
            println!("permissions: {}", inspected
                .manifest
                .permissions
                .iter()
                .map(|p| p.as_str())
                .collect::<Vec<_>>()
                .join(", "));
            println!("files:");
            for (path, data) in &inspected.payload {
                println!("  {path} ({} bytes)", data.len());
            }
            for warning in &inspected.warnings {
                println!("warning: {warning}");
            }
            Ok(())
        }
        "install" => {
            let file = positional(args, 1).ok_or_else(|| Error::Invalid("missing FILE.posm".into()))?;
            let opts = install_options(args);
            let outcome = manager.install(&PathBuf::from(file), &opts)?;
            println!(
                "installed {} {} (activation is a separate step)",
                outcome.module.id, outcome.module.version
            );
            for warning in outcome.warnings {
                println!("warning: {warning}");
            }
            Ok(())
        }
        "enable" | "disable" => {
            let id = positional(args, 1).ok_or_else(|| Error::Invalid("missing module id".into()))?;
            let module = manager.set_enabled(&id, command == "enable")?;
            println!(
                "{} is now {}",
                module.id,
                if module.enabled { "enabled" } else { "disabled" }
            );
            Ok(())
        }
        "remove" => {
            let id = positional(args, 1).ok_or_else(|| Error::Invalid("missing module id".into()))?;
            let module = manager.remove(&id)?;
            println!("removed {} {}", module.id, module.version);
            Ok(())
        }
        _ => usage(),
    }
}

fn install_options(args: &[String]) -> InstallOptions {
    let mut trusted = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--trust" {
            if let Some(key) = args.get(i + 1) {
                trusted.push(key.clone());
                i += 1;
            }
        }
        i += 1;
    }
    InstallOptions {
        trusted_keys: trusted,
        require_signature: flag(args, "--require-signature"),
    }
}
