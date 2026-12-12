//! `nova-create` — creation engine CLI.

mod engine;
mod store;

use std::path::PathBuf;

use engine::ApplyOptions;
use store::Store;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        usage();
        std::process::exit(if args.is_empty() { 2 } else { 0 });
    }

    let command = args[0].clone();
    let options = match Options::parse(&args[1..]) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("nova-create: {error}");
            std::process::exit(2);
        }
    };

    let result = match command.as_str() {
        "inspect" => engine::inspect(&options.repo).map(|value| print_json(&value)),
        "plan" => {
            let Some(id) = options.id.clone() else {
                return fail("plan needs --id");
            };
            engine::plan(&options.repo, &id, &options.request).map(|value| print_json(&value))
        }
        "apply" => apply(&options),
        "list" | "status" => list(&options),
        "activate" => activate(&options),
        "rollback" => rollback(&options),
        other => return fail(&format!("unknown command '{other}'")),
    };

    match result {
        Ok(()) => {}
        Err(error) => {
            eprintln!("nova-create: {error}");
            std::process::exit(1);
        }
    }
}

fn apply(options: &Options) -> Result<(), String> {
    let id = options
        .id
        .clone()
        .ok_or_else(|| "apply needs --id".to_string())?;
    let source = options
        .source
        .clone()
        .unwrap_or_else(|| options.repo.join("extensions").join(&id));
    let request = if options.request.is_empty() {
        format!("create or update the '{id}' extension")
    } else {
        options.request.clone()
    };
    let report = engine::apply(ApplyOptions {
        repo: options.repo.clone(),
        root: options.root.clone(),
        id,
        source,
        request,
        shell: options.shell.clone(),
        assume_yes: options.yes,
        skip_tests: options.skip_tests,
    })?;
    print_json(&serde_json::to_value(&report).map_err(|e| e.to_string())?);
    Ok(())
}

fn list(options: &Options) -> Result<(), String> {
    let store = Store::new(&options.root);
    let extensions = options.root.join("var/lib/nova/extensions");
    if !extensions.is_dir() {
        println!("no extensions installed under {}", extensions.display());
        return Ok(());
    }
    let mut found = false;
    for entry in std::fs::read_dir(&extensions).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            continue;
        }
        found = true;
        let id = entry.file_name().to_string_lossy().to_string();
        let state = store.load_state(&id)?;
        println!(
            "{id}: active={:?} previous={:?} current={:?} generations={}",
            state.active,
            state.previous,
            store.current_target(&id),
            state.history.len()
        );
        for generation in &state.history {
            println!(
                "  {}  tests={}  binary={}  request={}",
                generation.generation,
                generation.test_passed,
                &generation.binary_sha256[..16.min(generation.binary_sha256.len())],
                generation.request
            );
        }
    }
    if !found {
        println!("no extensions installed under {}", extensions.display());
    }
    Ok(())
}

fn activate(options: &Options) -> Result<(), String> {
    let id = options
        .id
        .clone()
        .ok_or_else(|| "activate needs --id".to_string())?;
    let generation = options
        .generation
        .clone()
        .ok_or_else(|| "activate needs --generation".to_string())?;
    let store = Store::new(&options.root);
    let state = store.activate(&id, &generation)?;
    let reloaded = engine::reload(&options.root);
    println!(
        "activated {generation} for {id} (active={:?}, live reload={})",
        state.active, reloaded
    );
    Ok(())
}

fn rollback(options: &Options) -> Result<(), String> {
    let id = options
        .id
        .clone()
        .ok_or_else(|| "rollback needs --id".to_string())?;
    let store = Store::new(&options.root);
    let (generation, state) = store.rollback(&id)?;
    let reloaded = engine::reload(&options.root);
    println!(
        "rolled back {id} to {generation} (previous={:?}, live reload={})",
        state.previous, reloaded
    );
    Ok(())
}

fn print_json(value: &serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
    );
}

fn fail(message: &str) -> ! {
    eprintln!("nova-create: {message}");
    std::process::exit(2);
}

struct Options {
    repo: PathBuf,
    root: PathBuf,
    id: Option<String>,
    source: Option<PathBuf>,
    request: String,
    shell: PathBuf,
    generation: Option<String>,
    yes: bool,
    skip_tests: bool,
}

impl Options {
    fn parse(args: &[String]) -> Result<Options, String> {
        let repo = std::env::current_dir().map_err(|e| format!("current directory: {e}"))?;
        let mut options = Options {
            root: PathBuf::from("/"),
            shell: repo.join("target/debug/nova-shell"),
            repo,
            id: None,
            source: None,
            request: String::new(),
            generation: None,
            yes: false,
            skip_tests: false,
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
                "--repo" => {
                    options.repo = PathBuf::from(take(i)?);
                    options.shell = options.repo.join("target/debug/nova-shell");
                    i += 1;
                }
                "--root" => {
                    options.root = PathBuf::from(take(i)?);
                    i += 1;
                }
                "--id" => {
                    options.id = Some(take(i)?);
                    i += 1;
                }
                "--source" => {
                    options.source = Some(PathBuf::from(take(i)?));
                    i += 1;
                }
                "--request" => {
                    options.request = take(i)?;
                    i += 1;
                }
                "--shell" => {
                    options.shell = PathBuf::from(take(i)?);
                    i += 1;
                }
                "--generation" => {
                    options.generation = Some(take(i)?);
                    i += 1;
                }
                "--yes" => options.yes = true,
                "--skip-tests" => options.skip_tests = true,
                other => return Err(format!("unknown option '{other}'")),
            }
            i += 1;
        }

        if options.repo.as_os_str().is_empty() {
            return Err("--repo must not be empty".into());
        }
        Ok(options)
    }
}

fn usage() {
    println!(
        "nova-create {}\n\n\
         USAGE:\n\
         \x20 nova-create inspect [--repo DIR]\n\
         \x20 nova-create plan --id ID [--request TEXT] [--repo DIR]\n\
         \x20 nova-create apply --id ID [--root DIR] [--source DIR] [--request TEXT] [--yes]\n\
         \x20 nova-create list --root DIR\n\
         \x20 nova-create activate --id ID --generation GEN --root DIR\n\
         \x20 nova-create rollback --id ID --root DIR\n\n\
         apply runs: inspect -> plan -> build -> test -> headless smoke -> stage ->\n\
         approve -> activate -> reload. Nothing outside --root is touched.\n",
        env!("CARGO_PKG_VERSION")
    );
}