//! personalos-broker: the privileged control service.
//!
//! Runs as root under systemd, listens on a Unix socket, and only speaks the
//! typed System Control API.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use personalos_broker::{Broker, Policy, SystemBackend};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("[broker] fatal: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut root = PathBuf::from("/");
    let mut state = PathBuf::from("/var/lib/personalos");
    let mut socket = PathBuf::from("/run/personalos/control.sock");
    let mut trusted_keys = Vec::new();
    let mut allow_install = true;
    let mut require_signature = true;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--root" => {
                root = args.get(i + 1).ok_or("--root needs a value")?.into();
                i += 1;
            }
            "--state" => {
                state = args.get(i + 1).ok_or("--state needs a value")?.into();
                i += 1;
            }
            "--socket" => {
                socket = args.get(i + 1).ok_or("--socket needs a value")?.into();
                i += 1;
            }
            "--trust" => {
                let key = args.get(i + 1).ok_or("--trust needs a key")?.clone();
                if key.len() != 64 || !key.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err("--trust expects a 64-character hex ed25519 public key".into());
                }
                trusted_keys.push(key);
                i += 1;
            }
            "--no-install" => allow_install = false,
            "--allow-unsigned" => {
                eprintln!("[broker] WARNING: unsigned modules are allowed; this is a development setting");
                require_signature = false;
            }
            "--help" | "-h" => {
                println!(
                    "personalos-broker {}\n\n\
                     --root DIR            system root (default /)\n\
                     --state DIR           state directory (default /var/lib/personalos)\n\
                     --socket PATH         control socket (default /run/personalos/control.sock)\n\
                     --trust KEY           trust an ed25519 public key (hex, repeatable)\n\
                     --no-install          disable module installation\n\
                     --allow-unsigned      accept unsigned modules (development only)",
                    env!("CARGO_PKG_VERSION")
                );
                return Ok(());
            }
            other => return Err(format!("unknown argument: {other}").into()),
        }
        i += 1;
    }

    let backend = SystemBackend::new(&root, &state);
    let policy = Policy {
        allow_install,
        trusted_keys,
        require_signature,
        ..Policy::default()
    };

    eprintln!(
        "[broker] starting: root={} socket={} install={} signatures={}",
        root.display(),
        socket.display(),
        allow_install,
        if require_signature { "required" } else { "optional" }
    );

    let broker = Arc::new(Broker::new(backend, policy));
    personalos_broker::server::unix::serve(broker, &socket)?;
    Ok(())
}
