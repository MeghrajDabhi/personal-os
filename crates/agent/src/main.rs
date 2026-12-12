//! `personal ai ...` — provider configuration, credential handling and planning.

use std::io::BufRead;
use std::path::PathBuf;
use std::process::ExitCode;

use personalos_agent::{
    propose_plan, test_connection, AiConfig, CredentialStore, ProviderConfig, ProviderKind,
};
use personalos_common::{Error, Result};

fn usage() -> ! {
    eprintln!(
        "personalos-agent {}\n\
         \n\
         USAGE (all commands accept --root DIR):\n\
         \x20 provider add --id ID --name NAME --kind openai_compatible|anthropic --endpoint URL --model MODEL\n\
         \x20 provider list\n\
         \x20 provider use ID\n\
         \x20 provider remove ID\n\
         \x20 key set ID          (reads the key from stdin, never from the command line)\n\
         \x20 key delete ID\n\
         \x20 test [ID]\n\
         \x20 plan \"<request>\"   (prints a validated-plan candidate as JSON)\n",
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

fn value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn positional(args: &[String], n: usize) -> Option<String> {
    let value_flags = ["--root", "--id", "--name", "--kind", "--endpoint", "--model"];
    let mut positionals = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if value_flags.contains(&arg.as_str()) {
            i += 2;
            continue;
        }
        if arg.starts_with("--") {
            i += 1;
            continue;
        }
        positionals.push(arg.clone());
        i += 1;
    }
    positionals.get(n).cloned()
}

fn run(raw_args: &[String]) -> Result<()> {
    // `--root` is a global flag and may appear anywhere. Remove it before the
    // command is parsed so `personal ai <cmd> --root DIR` behaves like
    // `personalos-agent <cmd> --root DIR`.
    let mut root = PathBuf::from("/");
    let mut args = Vec::with_capacity(raw_args.len());
    let mut i = 0;
    while i < raw_args.len() {
        if raw_args[i] == "--root" {
            let value = raw_args
                .get(i + 1)
                .ok_or_else(|| Error::Invalid("--root needs a value".into()))?;
            root = PathBuf::from(value);
            i += 2;
            continue;
        }
        args.push(raw_args[i].clone());
        i += 1;
    }

    let mut config = AiConfig::load(&root)?;
    let credentials = CredentialStore::new(&root);

    let command = args.first().map(String::as_str).unwrap_or_else(|| usage());
    match command {
        "provider" => {
            let sub = args.get(1).map(String::as_str).unwrap_or_else(|| usage());
            match sub {
                "add" => {
                    let kind = match value(&args, "--kind").as_deref() {
                        Some("anthropic") => ProviderKind::Anthropic,
                        Some("openai_compatible") | Some("openai") | None => {
                            ProviderKind::OpenAiCompatible
                        }
                        Some(other) => {
                            return Err(Error::Invalid(format!(
                                "unknown --kind '{other}' (openai_compatible or anthropic)"
                            )))
                        }
                    };
                    let provider = ProviderConfig {
                        id: value(&args, "--id").ok_or_else(|| Error::Invalid("--id is required".into()))?,
                        name: value(&args, "--name").unwrap_or_else(|| "Provider".into()),
                        kind,
                        endpoint: value(&args, "--endpoint")
                            .ok_or_else(|| Error::Invalid("--endpoint is required".into()))?,
                        model: value(&args, "--model")
                            .ok_or_else(|| Error::Invalid("--model is required".into()))?,
                    };
                    let id = provider.id.clone();
                    config.add(provider)?;
                    config.save(&root)?;
                    println!("provider '{id}' saved (no API key is stored in this file)");
                    println!("next: personal ai key set {id}");
                }
                "list" => {
                    if config.providers.is_empty() {
                        println!("no providers configured");
                    }
                    for provider in &config.providers {
                        let active = config.active.as_deref() == Some(provider.id.as_str());
                        println!(
                            "{} {} [{}] model={} endpoint={} key={}",
                            if active { "*" } else { " " },
                            provider.id,
                            provider.kind.as_str(),
                            provider.model,
                            provider.endpoint,
                            if credentials.contains(&provider.id) {
                                "stored"
                            } else {
                                "missing"
                            }
                        );
                    }
                }
                "use" => {
                    let id = positional(&args, 2).ok_or_else(|| Error::Invalid("missing provider id".into()))?;
                    config.get(&id)?;
                    config.active = Some(id.clone());
                    config.save(&root)?;
                    println!("active provider: {id}");
                }
                "remove" => {
                    let id = positional(&args, 2).ok_or_else(|| Error::Invalid("missing provider id".into()))?;
                    config.remove(&id)?;
                    config.save(&root)?;
                    let deleted = credentials.delete(&id)?;
                    println!("removed provider '{id}' (credential deleted: {deleted})");
                }
                _ => usage(),
            }
        }
        "key" => {
            let sub = args.get(1).map(String::as_str).unwrap_or_else(|| usage());
            match sub {
                "set" => {
                    let id = positional(&args, 2).ok_or_else(|| Error::Invalid("missing provider id".into()))?;
                    config.get(&id)?;
                    eprintln!("Paste the API key and press Enter (it is not echoed into the terminal history):");
                    let mut key = String::new();
                    std::io::stdin().lock().read_line(&mut key)?;
                    credentials.set(&id, &key)?;
                    println!("credential stored for '{id}' in the root-only credential store");
                }
                "delete" => {
                    let id = positional(&args, 2).ok_or_else(|| Error::Invalid("missing provider id".into()))?;
                    let deleted = credentials.delete(&id)?;
                    println!("credential deleted: {deleted}");
                }
                _ => usage(),
            }
        }
        "test" => {
            let provider = match positional(&args, 1) {
                Some(id) => config.get(&id)?.clone(),
                None => config.active_provider()?.clone(),
            };
            let key = credentials.get(&provider.id)?;
            let reply = test_connection(&provider, &key)?;
            println!(
                "provider '{}' responded: {}",
                provider.id,
                reply.lines().next().unwrap_or("").trim()
            );
        }
        "plan" => {
            let request = positional(&args, 1)
                .ok_or_else(|| Error::Invalid("missing request text".into()))?;
            let provider = config.active_provider()?.clone();
            let key = credentials.get(&provider.id)?;
            eprintln!(
                "note: this sends your request, the Personal OS API description and the current \
                 model configuration to {} ({})",
                provider.endpoint, provider.model
            );
            let json = propose_plan(&provider, &key, &request)?;
            println!("{json}");
        }
        _ => usage(),
    }
    Ok(())
}
