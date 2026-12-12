//! `nova-ai` — the NOVA console app service.
//!
//! Serves the console UI on loopback and exposes the small API the UI uses:
//! provider setup, chat, plan proposal, apply/rollback through the evolution
//! engine. It is the only component that ever sees the API key.

mod api;
mod http;

use std::io::{BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use api::{Config, Server};

fn main() {
    let options = match Options::parse(std::env::args().skip(1).collect()) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("nova-ai: {error}");
            std::process::exit(2);
        }
    };

    if let Err(error) = run(options) {
        eprintln!("nova-ai: {error}");
        std::process::exit(1);
    }
}

fn run(options: Options) -> Result<(), String> {
    let token = match options.token {
        Some(token) => token,
        None => random_token()?,
    };

    let token_dir = options.root.join("run/nova");
    std::fs::create_dir_all(&token_dir)
        .map_err(|e| format!("create {}: {e}", token_dir.display()))?;
    let token_path = token_dir.join("ai-token");
    std::fs::write(&token_path, format!("{token}\n"))
        .map_err(|e| format!("write {}: {e}", token_path.display()))?;
    restrict(&token_path)?;

    let listener = TcpListener::bind(("127.0.0.1", options.port))
        .map_err(|e| format!("bind 127.0.0.1:{}: {e}", options.port))?;
    let port = listener
        .local_addr()
        .map_err(|e| e.to_string())?
        .port();

    let server = Arc::new(Server::new(Config {
        root: options.root.clone(),
        state: options.state.clone(),
        ui: options.ui.clone(),
        evolve: options.evolve.clone(),
        token: token.clone(),
    }));

    println!("nova-ai listening on http://127.0.0.1:{port}/");
    println!("open http://127.0.0.1:{port}/?token={token}");
    println!("token file: {}", token_path.display());
    println!("console UI: {}", options.ui.display());
    println!("evolution engine: {}", options.evolve.display());

    for connection in listener.incoming() {
        let stream = match connection {
            Ok(stream) => stream,
            Err(error) => {
                eprintln!("nova-ai: accept failed: {error}");
                continue;
            }
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
        let server = Arc::clone(&server);
        std::thread::spawn(move || {
            if let Err(error) = serve_connection(server, stream) {
                eprintln!("nova-ai: connection error: {error}");
            }
        });
    }
    Ok(())
}

fn serve_connection(server: Arc<Server>, stream: std::net::TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let request = match http::read_request(&mut reader) {
        Ok(Some(request)) => request,
        Ok(None) => return Ok(()),
        Err(error) => {
            let mut writer = stream;
            return http::write_response(
                &mut writer,
                400,
                "application/json",
                br#"{"ok":false,"error":"malformed request"}"#,
            );
        }
    };
    let reply = server.handle(&request);
    eprintln!(
        "nova-ai: {} {} -> {}",
        request.method,
        request.path(),
        reply.code
    );
    let mut writer = stream;
    http::write_response(&mut writer, reply.code, &reply.content_type, &reply.body)
}

fn random_token() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    match std::fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes)) {
        Ok(()) => {}
        Err(_) => {
            // Fallback: time + pid. Weaker, but still not guessable from the UI.
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let mixed = nanos ^ ((std::process::id() as u128) << 64);
            bytes.copy_from_slice(&mixed.to_le_bytes());
        }
    }
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(unix)]
fn restrict(path: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("chmod {}: {e}", path.display()))
}

#[cfg(not(unix))]
fn restrict(_path: &std::path::Path) -> Result<(), String> {
    Ok(())
}

fn usage() {
    println!(
        "nova-ai {}\n\n\
         USAGE:\n\
         \x20 nova-ai [--root DIR] [--state DIR] [--ui DIR] [--evolve PATH] [--port N] [--token HEX]\n\n\
         The console is served on 127.0.0.1 and every /api call needs the token\n\
         printed at startup (also written to <root>/run/nova/ai-token).\n",
        env!("CARGO_PKG_VERSION")
    );
}

struct Options {
    root: PathBuf,
    state: PathBuf,
    ui: PathBuf,
    evolve: PathBuf,
    port: u16,
    token: Option<String>,
}

impl Options {
    fn parse(args: Vec<String>) -> Result<Options, String> {
        let mut options = Options {
            root: PathBuf::from("/"),
            state: PathBuf::from("/var/lib/nova/ai-state"),
            ui: PathBuf::from("/usr/share/nova/console"),
            evolve: PathBuf::from("/usr/bin/personalos-evolve"),
            port: 8787,
            token: None,
        };
        let mut i = 0;
        while i < args.len() {
            let flag = args[i].as_str();
            let take = |i: usize| -> Result<String, String> {
                args.get(i + 1)
                    .cloned()
                    .ok_or_else(|| format!("{flag} needs a value"))
            };
            match flag {
                "--root" => {
                    options.root = PathBuf::from(take(i)?);
                    i += 1;
                }
                "--state" => {
                    options.state = PathBuf::from(take(i)?);
                    i += 1;
                }
                "--ui" => {
                    options.ui = PathBuf::from(take(i)?);
                    i += 1;
                }
                "--evolve" => {
                    options.evolve = PathBuf::from(take(i)?);
                    i += 1;
                }
                "--port" => {
                    options.port = take(i)?
                        .parse()
                        .map_err(|_| "--port must be a number".to_string())?;
                    i += 1;
                }
                "--token" => {
                    options.token = Some(take(i)?);
                    i += 1;
                }
                "--help" | "-h" => {
                    usage();
                    std::process::exit(0);
                }
                other => return Err(format!("unknown option '{other}'")),
            }
            i += 1;
        }
        Ok(options)
    }
}