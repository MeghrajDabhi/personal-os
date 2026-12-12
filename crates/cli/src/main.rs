//! `personal` — the Personal OS command line.
//!
//! Read operations and system changes are executed through the broker. The
//! Evolution Engine (`personal evolve`) plans against the same types the AI uses,
//! validates the plan locally, and applies it as a transaction with automatic
//! snapshot and rollback.

mod client;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use personalos_agent::{propose_plan, AiConfig, CredentialStore};
use personalos_common::{Error, Operation, Request, Response, Result, Risk};
use personalos_evolve::{plan_from_json, Change, RulePlanner, Store};

use client::{call, DEFAULT_SOCKET};

fn usage() -> ! {
    eprintln!(
        "personal {}\n\
         \n\
         Personal OS command line.\n\
         \n\
         SYSTEM\n\
         \x20 personal status                     boot mode, version, broker state\n\
         \x20 personal hardware                   inspect the machine\n\
         \x20 personal config [KEY]               read effective configuration\n\
         \n\
         CHANGES (Level 1)\n\
         \x20 personal theme <name>\n\
         \x20 personal bind <shortcut> <action>\n\
         \n\
         MODULES\n\
         \x20 personal modules\n\
         \x20 personal module install <file.posm> [--yes]\n\
         \x20 personal module enable|disable|remove <id>\n\
         \n\
         SNAPSHOTS\n\
         \x20 personal snapshot create [label]\n\
         \x20 personal snapshot list\n\
         \x20 personal snapshot restore <id> [--yes]\n\
         \n\
         EVOLUTION\n\
         \x20 personal evolve \"<request>\" [--yes] [--dry-run]\n\
         \n\
         AI\n\
         \x20 personal ai provider add|list|use|remove ...\n\
         \x20 personal ai key set|delete <id>\n\
         \x20 personal ai test [id]\n\
         \x20 personal ai plan \"<request>\"\n\
         \n\
         GLOBAL FLAGS\n\
         \x20 --socket PATH   broker socket (default {DEFAULT_SOCKET})\n\
         \x20 --root DIR      system root for local planning (default /)\n\
         \x20 --state DIR     state directory (default /var/lib/personalos)\n",
        env!("CARGO_PKG_VERSION")
    );
    std::process::exit(2)
}

struct Options {
    socket: PathBuf,
    root: PathBuf,
    state: PathBuf,
    yes: bool,
    dry_run: bool,
    args: Vec<String>,
}

fn parse_options() -> Options {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut options = Options {
        socket: PathBuf::from(DEFAULT_SOCKET),
        root: PathBuf::from("/"),
        state: PathBuf::from("/var/lib/personalos"),
        yes: false,
        dry_run: false,
        args: Vec::new(),
    };
    let mut i = 0;
    while i < raw.len() {
        match raw[i].as_str() {
            "--socket" => {
                if let Some(v) = raw.get(i + 1) {
                    options.socket = PathBuf::from(v);
                    i += 1;
                }
            }
            "--root" => {
                if let Some(v) = raw.get(i + 1) {
                    options.root = PathBuf::from(v);
                    i += 1;
                }
            }
            "--state" => {
                if let Some(v) = raw.get(i + 1) {
                    options.state = PathBuf::from(v);
                    i += 1;
                }
            }
            "--yes" | "-y" => options.yes = true,
            "--dry-run" => options.dry_run = true,
            other => options.args.push(other.to_string()),
        }
        i += 1;
    }
    options
}

fn main() -> ExitCode {
    let options = parse_options();
    match run(&options) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: &Options) -> Result<ExitCode> {
    let command = options.args.first().map(String::as_str).unwrap_or_else(|| usage());

    match command {
        "status" => status(options),
        "hardware" => show(options, Operation::InspectHardware),
        "config" => {
            let key = options.args.get(1).cloned();
            show(options, Operation::ReadSystemConfiguration { key })
        }
        "theme" => {
            let theme = options
                .args
                .get(1)
                .ok_or_else(|| Error::Invalid("usage: personal theme <name>".into()))?;
            change(
                options,
                Operation::ChangeTheme {
                    theme: theme.clone(),
                },
            )
        }
        "bind" => {
            let shortcut = options
                .args
                .get(1)
                .ok_or_else(|| Error::Invalid("usage: personal bind <shortcut> <action>".into()))?;
            let action = options
                .args
                .get(2)
                .ok_or_else(|| Error::Invalid("usage: personal bind <shortcut> <action>".into()))?;
            change(
                options,
                Operation::ChangeKeyboardMapping {
                    shortcut: shortcut.clone(),
                    action: action.clone(),
                },
            )
        }
        "module" | "modules" => modules(options),
        "snapshot" => snapshots(options),
        "evolve" => evolve(options),
        "ai" => {
            // The provider/credential commands live in the agent binary, which
            // also runs as root. Delegating keeps one implementation of the
            // credential store.
            let status = std::process::Command::new("personalos-agent")
                .arg("--root")
                .arg(&options.root)
                .args(&options.args[1..])
                .status()
                .map_err(|e| {
                    Error::NotFound(format!(
                        "personalos-agent is not installed or not in PATH: {e}"
                    ))
                })?;
            Ok(if status.success() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        "help" | "--help" | "-h" => {
            usage();
        }
        other => {
            eprintln!("unknown command: {other}");
            usage()
        }
    }
}

fn status(options: &Options) -> Result<ExitCode> {
    let boot = std::fs::read_to_string(options.root.join("run/personalos/boot.json")).ok();
    let build = std::fs::read_to_string(options.root.join("etc/personalos/build-info")).ok();

    println!("Personal OS {}", env!("CARGO_PKG_VERSION"));
    if let Some(build) = build {
        for line in build.lines() {
            println!("  {line}");
        }
    }
    match boot {
        Some(boot) => {
            let value: serde_json::Value =
                serde_json::from_str(&boot).unwrap_or(serde_json::Value::Null);
            println!(
                "  boot mode: {}",
                value.get("mode").and_then(|m| m.as_str()).unwrap_or("unknown")
            );
            println!(
                "  persistence: {}",
                if value
                    .get("persistence")
                    .and_then(|p| p.as_bool())
                    .unwrap_or(false)
                {
                    "enabled"
                } else {
                    "RAM only (changes are discarded on shutdown)"
                }
            );
        }
        None => println!("  boot mode: unknown (not running from the live image?)"),
    }

    match call(&options.socket, &Request::new(Operation::InspectHardware)) {
        Ok(response) if response.ok => println!("  broker: running"),
        Ok(response) => println!(
            "  broker: refused ({})",
            response.error.map(|e| e.code).unwrap_or_default()
        ),
        Err(_) => println!("  broker: not reachable at {}", options.socket.display()),
    }
    Ok(ExitCode::SUCCESS)
}

fn show(options: &Options, operation: Operation) -> Result<ExitCode> {
    let response = call(&options.socket, &Request::new(operation))?;
    print_response(&response);
    Ok(exit_code(&response))
}

fn change(options: &Options, operation: Operation) -> Result<ExitCode> {
    let response = confirmed_call(options, operation)?;
    print_response(&response);
    Ok(exit_code(&response))
}

fn modules(options: &Options) -> Result<ExitCode> {
    let sub = options.args.get(1).map(String::as_str).unwrap_or("list");
    let operation = match sub {
        "list" => Operation::ListInstalledModules,
        "install" => {
            let path = options
                .args
                .get(2)
                .ok_or_else(|| Error::Invalid("usage: personal module install <file.posm>".into()))?;
            Operation::InstallModule { path: path.clone() }
        }
        "enable" | "disable" | "remove" => {
            let id = options
                .args
                .get(2)
                .ok_or_else(|| Error::Invalid(format!("usage: personal module {sub} <id>")))?;
            match sub {
                "enable" => Operation::ActivateModule { id: id.clone() },
                "disable" => Operation::DeactivateModule { id: id.clone() },
                _ => Operation::RemoveModule { id: id.clone() },
            }
        }
        _ => {
            return Err(Error::Invalid(format!("unknown module subcommand '{sub}'")));
        }
    };
    let response = confirmed_call(options, operation)?;
    print_response(&response);
    Ok(exit_code(&response))
}

fn snapshots(options: &Options) -> Result<ExitCode> {
    let sub = options.args.get(1).map(String::as_str).unwrap_or("list");
    let operation = match sub {
        "list" => Operation::ListSnapshots,
        "create" => Operation::CreateSnapshot {
            label: options
                .args
                .get(2)
                .cloned()
                .unwrap_or_else(|| "manual".into()),
        },
        "restore" => {
            let id = options
                .args
                .get(2)
                .ok_or_else(|| Error::Invalid("usage: personal snapshot restore <id>".into()))?;
            Operation::RestoreSnapshot { id: id.clone() }
        }
        _ => return Err(Error::Invalid(format!("unknown snapshot subcommand '{sub}'"))),
    };
    let response = confirmed_call(options, operation)?;
    print_response(&response);
    Ok(exit_code(&response))
}

/// Send a request; if the broker asks for confirmation, show the warning and
/// resend with the exact token (only with --yes).
fn confirmed_call(options: &Options, operation: Operation) -> Result<Response> {
    let first = call(&options.socket, &Request::new(operation.clone()))?;
    if !first.requires_confirmation {
        return Ok(first);
    }
    let token = first
        .confirm_token
        .clone()
        .ok_or_else(|| Error::Invalid("broker requested confirmation without a token".into()))?;
    eprintln!(
        "This is a {} operation: {}",
        operation.risk().as_str(),
        operation.summary()
    );
    if operation.risk() == Risk::Dangerous {
        eprintln!("It cannot be undone automatically. A snapshot restore changes the running system.");
    }
    if !options.yes {
        eprint!("Type 'yes' to confirm: ");
        std::io::stderr().flush().ok();
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).ok();
        if answer.trim() != "yes" {
            return Err(Error::Denied("not confirmed".into()));
        }
    }
    call(
        &options.socket,
        &Request {
            id: String::new(),
            op: operation,
            confirm: Some(token),
        },
    )
}

fn evolve(options: &Options) -> Result<ExitCode> {
    let request = options
        .args
        .get(1)
        .cloned()
        .ok_or_else(|| Error::Invalid("usage: personal evolve \"<request>\"".into()))?;

    let store = Store::new(&options.root, &options.state);

    // 1. Deterministic planner first: no network, no API key needed.
    let plan = match RulePlanner.plan(&store, &request) {
        Some(plan) => plan,
        None => {
            // 2. Otherwise ask the configured provider, then validate its output.
            let config = AiConfig::load(&options.root)?;
            let provider = config.active_provider().map_err(|_| {
                Error::Invalid(format!(
                    "no deterministic plan for that request and no AI provider is configured.\n\
                     Configure one with: personal ai provider add --id ... --endpoint ... --model ...\n\
                     then: personal ai key set <id>"
                ))
            })?;
            let key = CredentialStore::new(&options.root).get(&provider.id)?;
            eprintln!(
                "note: sending this request and the Personal OS API description to {} ({})",
                provider.endpoint, provider.model
            );
            let json = propose_plan(provider, &key, &request)?;
            plan_from_json(&json)?
        }
    };

    println!("Plan: {}", plan.summary);
    println!("Risk: {}", plan.risk.as_str());
    for change in &plan.changes {
        println!("  - {}", change.describe());
    }
    for note in &plan.notes {
        println!("  note: {note}");
    }

    if options.dry_run {
        return Ok(ExitCode::SUCCESS);
    }

    if !options.yes {
        eprint!("Apply this change? [y/N] ");
        std::io::stderr().flush().ok();
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).ok();
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            return Err(Error::Denied("cancelled".into()));
        }
    }

    let outcome = store.apply(&plan.summary, &plan.changes, |root| health_check(root, &plan.changes))?;
    if outcome.is_live() {
        println!("Applied. Snapshot: {}", outcome.snapshot_id);
        println!("Undo with: personal snapshot restore {}", outcome.snapshot_id);
        Ok(ExitCode::SUCCESS)
    } else {
        eprintln!("Change failed and was rolled back: {}", outcome.detail);
        Ok(ExitCode::FAILURE)
    }
}

/// A change is only accepted if every JSON file it wrote still parses.
fn health_check(root: &std::path::Path, changes: &[Change]) -> Result<()> {
    for change in changes {
        if let Change::WriteFile { path, .. } = change {
            if path.ends_with(".json") {
                let text = std::fs::read_to_string(root.join(path))
                    .map_err(|e| Error::Invalid(format!("{path} unreadable: {e}")))?;
                serde_json::from_str::<serde_json::Value>(&text)
                    .map_err(|e| Error::Invalid(format!("{path} is not valid JSON: {e}")))?;
            }
        }
    }
    Ok(())
}

fn print_response(response: &Response) {
    if response.ok {
        if let Some(data) = &response.data {
            println!("{}", serde_json::to_string_pretty(data).unwrap_or_default());
        } else {
            println!("ok");
        }
    } else if let Some(error) = &response.error {
        eprintln!("{}: {}", error.code, error.message);
    }
}

fn exit_code(response: &Response) -> ExitCode {
    if response.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
