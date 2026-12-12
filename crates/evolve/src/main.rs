//! Non-interactive front end to the Evolution Engine, used by the broker and by
//! integration tests. It never runs arbitrary commands: it only applies validated
//! change plans.

use std::process::ExitCode;

use personalos_common::{Error, Result};
use personalos_evolve::{plan_from_json, RulePlanner, Store};

fn usage() -> ! {
    eprintln!(
        "personalos-evolve {version}\n\
         \n\
         USAGE:\n\
         \x20 personalos-evolve plan --root DIR --state DIR \"<request>\"\n\
         \x20 personalos-evolve apply --root DIR --state DIR --plan FILE\n\
         \x20 personalos-evolve snapshots --state DIR\n\
         \x20 personalos-evolve restore --state DIR --id ID\n",
        version = env!("CARGO_PKG_VERSION")
    );
    std::process::exit(2)
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first() else { usage() };
    match run(command, &args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: &str, args: &[String]) -> Result<()> {
    match command {
        "plan" => {
            let root = arg(args, "--root").unwrap_or_else(|| "/".into());
            let state = arg(args, "--state").unwrap_or_else(|| "/var/lib/personalos".into());
            let request = arg(args, "--request")
                .or_else(|| args.get(3).cloned())
                .ok_or_else(|| Error::Invalid("missing request text".into()))?;
            let store = Store::new(root, state);
            let plan = RulePlanner
                .plan(&store, &request)
                .ok_or_else(|| Error::Unsupported("this request needs a configured AI provider".into()))?;
            println!("{}", serde_json::to_string_pretty(&plan)?);
            Ok(())
        }
        "apply" => {
            let root = arg(args, "--root").unwrap_or_else(|| "/".into());
            let state = arg(args, "--state").unwrap_or_else(|| "/var/lib/personalos".into());
            let plan_path = arg(args, "--plan")
                .ok_or_else(|| Error::Invalid("missing --plan FILE".into()))?;
            let json = std::fs::read_to_string(&plan_path)?;
            let plan = plan_from_json(&json)?;
            let store = Store::new(root, state);
            let outcome = store.apply(&plan.summary, &plan.changes, |_root| Ok(()))?;
            println!("{}", serde_json::to_string_pretty(&outcome)?);
            if outcome.is_live() {
                Ok(())
            } else {
                Err(Error::Conflict(outcome.detail))
            }
        }
        "snapshots" => {
            let state = arg(args, "--state").unwrap_or_else(|| "/var/lib/personalos".into());
            let store = Store::new("/", state);
            println!("{}", serde_json::to_string_pretty(&store.list_snapshots()?)?);
            Ok(())
        }
        "restore" => {
            let root = arg(args, "--root").unwrap_or_else(|| "/".into());
            let state = arg(args, "--state").unwrap_or_else(|| "/var/lib/personalos".into());
            let id = arg(args, "--id").ok_or_else(|| Error::Invalid("missing --id".into()))?;
            let store = Store::new(root, state);
            let restored = store.restore(&id)?;
            println!("restored {} file(s)", restored.len());
            Ok(())
        }
        _ => usage(),
    }
}
