//! `nova-shell` — host runtime for NOVA extensions.
//!
//! The host owns screen geometry, system status and the frame clock. Extensions
//! are separate processes that receive frames over a Unix socket and answer
//! with pixels and a small action list. This binary implements the headless
//! backend used by the creation engine's tests; the Wayland backend is built in
//! a later milestone and shares the same supervisor.

mod headless;
mod status;

use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        usage();
        std::process::exit(if args.is_empty() { 2 } else { 0 });
    }

    let result = match args[0].as_str() {
        "headless" => parse_headless(&args[1..]).and_then(headless::run),
        other => Err(format!("unknown subcommand '{other}'")),
    };

    if let Err(error) = result {
        eprintln!("nova-shell: {error}");
        std::process::exit(1);
    }
}

fn usage() {
    println!(
        "nova-shell {}\n\n\
         USAGE:\n\
         \x20 nova-shell headless --extension PATH [options]\n\n\
         OPTIONS:\n\
         \x20 --frames N            number of frames to request (default 240)\n\
         \x20 --events FILE         JSON script of timed input events and status\n\
         \x20 --out DIR             write PPM snapshots here\n\
         \x20 --summary FILE        write a JSON summary of the run\n\
         \x20 --snapshot-every N    snapshot cadence in frames (default 30)\n\
         \x20 --permissions FILE    extension permissions JSON\n\
         \x20 --screen WxH          headless screen size (default 1920x1080)\n",
        env!("CARGO_PKG_VERSION")
    );
}

fn take(args: &[String], index: usize, flag: &str) -> Result<String, String> {
    args.get(index + 1)
        .cloned()
        .ok_or_else(|| format!("{flag} needs a value"))
}

fn parse_headless(args: &[String]) -> Result<headless::Options, String> {
    let mut options = headless::Options {
        extension: PathBuf::new(),
        frames: 240,
        events: None,
        out: None,
        summary: None,
        snapshot_every: 30,
        permissions: None,
        screen: (1920, 1080),
    };

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        match flag {
            "--extension" => {
                options.extension = PathBuf::from(take(args, i, flag)?);
                i += 1;
            }
            "--frames" => {
                options.frames = take(args, i, flag)?
                    .parse()
                    .map_err(|_| "--frames must be a number".to_string())?;
                i += 1;
            }
            "--events" => {
                options.events = Some(PathBuf::from(take(args, i, flag)?));
                i += 1;
            }
            "--out" => {
                options.out = Some(PathBuf::from(take(args, i, flag)?));
                i += 1;
            }
            "--summary" => {
                options.summary = Some(PathBuf::from(take(args, i, flag)?));
                i += 1;
            }
            "--snapshot-every" => {
                options.snapshot_every = take(args, i, flag)?
                    .parse()
                    .map_err(|_| "--snapshot-every must be a number".to_string())?;
                i += 1;
            }
            "--permissions" => {
                options.permissions = Some(PathBuf::from(take(args, i, flag)?));
                i += 1;
            }
            "--screen" => {
                let raw = take(args, i, flag)?;
                let (w, h) = raw
                    .split_once('x')
                    .ok_or_else(|| "--screen must look like 1920x1080".to_string())?;
                options.screen = (
                    w.parse().map_err(|_| "--screen width is not a number".to_string())?,
                    h.parse().map_err(|_| "--screen height is not a number".to_string())?,
                );
                i += 1;
            }
            other => return Err(format!("unknown option '{other}'")),
        }
        i += 1;
    }

    if options.extension.as_os_str().is_empty() {
        return Err("--extension is required".into());
    }
    if options.snapshot_every == 0 {
        return Err("--snapshot-every must be at least 1".into());
    }
    Ok(options)
}