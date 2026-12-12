//! Headless backend: runs an extension without a compositor.
//!
//! The host creates a socket, starts the extension as a child process, sends a
//! deterministic 60 Hz timeline, and records every frame. This is the execution
//! environment used by the creation engine's automated tests: real process, real
//! ABI, real pixels, no desktop session and no privileges.

use std::collections::VecDeque;
use std::io::{BufReader, BufWriter, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use nova_ext_proto::{
    filter_status, read_frame_pixels, read_msg, write_msg, Action, ExtMsg, HostMsg, InputEvent,
    Permissions, SystemStatus, PROTO_VERSION,
};
use serde::{Deserialize, Serialize};

use crate::status;

pub const SURFACE_WIDTH: u32 = 720;
pub const SURFACE_HEIGHT: u32 = 64;
const TICK_MS: u64 = 16;

#[derive(Debug, Clone)]
pub struct Options {
    pub extension: PathBuf,
    pub frames: u64,
    pub events: Option<PathBuf>,
    pub out: Option<PathBuf>,
    pub summary: Option<PathBuf>,
    pub snapshot_every: u64,
    pub permissions: Option<PathBuf>,
    pub screen: (u32, u32),
}

#[derive(Debug, Deserialize)]
struct Script {
    #[serde(default)]
    screen: Option<Screen>,
    #[serde(default)]
    status: Option<SystemStatus>,
    #[serde(default)]
    events: Vec<TimedEvent>,
}

#[derive(Debug, Deserialize)]
struct Screen {
    width: u32,
    height: u32,
}

#[derive(Debug, Deserialize)]
struct TimedEvent {
    at_ms: u64,
    event: InputEvent,
}

#[derive(Debug, Serialize)]
struct ActionRecord {
    seq: u64,
    action: Action,
    accepted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

#[derive(Debug, Serialize)]
struct Summary {
    frames: u64,
    width: u32,
    height: u32,
    screen_width: u32,
    screen_height: u32,
    energy: Vec<u64>,
    top_row: Vec<i32>,
    pixel_hash: Vec<String>,
    actions: Vec<ActionRecord>,
    snapshots: Vec<String>,
    child_status: String,
}

struct ChildGuard {
    child: Option<Child>,
}

impl ChildGuard {
    fn new(child: Child) -> ChildGuard {
        ChildGuard { child: Some(child) }
    }

    fn try_wait(&mut self) -> Option<String> {
        let child = self.child.as_mut()?;
        match child.try_wait() {
            Ok(Some(status)) => Some(format!("{status}")),
            Ok(None) => None,
            Err(error) => Some(format!("error: {error}")),
        }
    }

    fn shutdown(&mut self) -> String {
        let Some(child) = self.child.as_mut() else {
            return "already reaped".into();
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    self.child = None;
                    return format!("{status}");
                }
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = child.kill();
                    let status = child.wait().map(|s| format!("{s}")).unwrap_or_else(|e| format!("{e}"));
                    self.child = None;
                    return format!("killed: {status}");
                }
            }
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub fn run(options: Options) -> Result<(), String> {
    let script = load_script(options.events.as_deref())?;
    let screen = script
        .screen
        .as_ref()
        .map(|s| (s.width, s.height))
        .unwrap_or(options.screen);
    let permissions = load_permissions(options.permissions.as_deref())?;
    let raw_status = script.status.clone().unwrap_or_else(status::read);

    if let Some(out) = &options.out {
        std::fs::create_dir_all(out).map_err(|e| format!("create {}: {e}", out.display()))?;
    }

    let work = std::env::temp_dir().join(format!("nova-shell-{}", std::process::id()));
    std::fs::create_dir_all(&work).map_err(|e| format!("create {}: {e}", work.display()))?;
    let socket_path = work.join("extension.sock");
    let _ = std::fs::remove_file(&socket_path);
    let listener = UnixListener::bind(&socket_path).map_err(|e| format!("bind socket: {e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("socket: {e}"))?;

    if !options.extension.is_file() {
        return Err(format!(
            "extension binary does not exist: {}",
            options.extension.display()
        ));
    }

    let child = Command::new(&options.extension)
        .env("NOVA_SOCKET", &socket_path)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("start {}: {e}", options.extension.display()))?;
    let mut child = ChildGuard::new(child);

    let stream = accept_with_timeout(&listener, Duration::from_secs(15))
        .map_err(|e| format!("extension did not connect: {e}"))?;
    stream
        .set_nonblocking(false)
        .map_err(|e| format!("socket: {e}"))?;
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut writer = BufWriter::new(stream);

    write_msg(
        &mut writer,
        &HostMsg::Hello {
            proto: PROTO_VERSION,
            surface_width: SURFACE_WIDTH,
            surface_height: SURFACE_HEIGHT,
            screen_width: screen.0,
            screen_height: screen.1,
            permissions,
        },
    )
    .map_err(|e| format!("handshake: {e}"))?;

    match read_msg::<_, ExtMsg>(&mut reader).map_err(|e| format!("handshake: {e}"))? {
        ExtMsg::Ready { id, abi } => {
            if abi != PROTO_VERSION {
                return Err(format!("{id} speaks ABI {abi}, host speaks {PROTO_VERSION}"));
            }
            println!("[nova-shell] extension ready: {id} (ABI {abi})");
        }
        ExtMsg::Error { message } => return Err(format!("extension refused: {message}")),
        other => return Err(format!("unexpected handshake message: {other:?}")),
    }

    let visible_status = filter_status(&raw_status, &permissions);
    let mut events: VecDeque<TimedEvent> = script.events.into_iter().collect();
    events.make_contiguous().sort_by_key(|e| e.at_ms);

    let mut summary = Summary {
        frames: options.frames,
        width: SURFACE_WIDTH,
        height: SURFACE_HEIGHT,
        screen_width: screen.0,
        screen_height: screen.1,
        energy: Vec::with_capacity(options.frames as usize),
        top_row: Vec::with_capacity(options.frames as usize),
        pixel_hash: Vec::with_capacity(options.frames as usize),
        actions: Vec::new(),
        snapshots: Vec::new(),
        child_status: String::new(),
    };

    let expected_len = (SURFACE_WIDTH * SURFACE_HEIGHT * 4) as usize;

    for seq in 0..options.frames {
        let now = seq * TICK_MS;

        if seq % 30 == 0 {
            write_msg(&mut writer, &HostMsg::Status(visible_status.clone()))
                .map_err(|e| format!("send status: {e}"))?;
        }

        while events.front().is_some_and(|e| e.at_ms <= now) {
            let event = events.pop_front().expect("checked above");
            write_msg(&mut writer, &HostMsg::Input(event.event))
                .map_err(|e| format!("send input: {e}"))?;
        }

        write_msg(
            &mut writer,
            &HostMsg::Frame {
                seq,
                time_ms: now,
                dt_ms: TICK_MS as u32,
            },
        )
        .map_err(|e| format!("send frame: {e}"))?;

        let header = read_msg::<_, ExtMsg>(&mut reader).map_err(|e| format!("read frame: {e}"))?;
        let pixels = read_frame_pixels(&mut reader, &header).map_err(|e| format!("read pixels: {e}"))?;
        if pixels.len() != expected_len {
            return Err(format!(
                "extension sent {} bytes, expected {expected_len}",
                pixels.len()
            ));
        }

        let (actions, width, height) = match header {
            ExtMsg::Frame {
                actions,
                width,
                height,
                ..
            } => (actions, width, height),
            ExtMsg::Error { message } => return Err(format!("extension error: {message}")),
            other => return Err(format!("unexpected message: {other:?}")),
        };
        if (width, height) != (SURFACE_WIDTH, SURFACE_HEIGHT) {
            return Err(format!("extension changed the surface to {width}x{height}"));
        }

        for action in actions {
            summary.actions.push(validate_action(seq, action, &permissions, &visible_status));
        }

        summary.energy.push(floating_taskbar_energy(&pixels));
        summary.top_row.push(floating_taskbar_top_row(&pixels));

        let hash = fnv1a(&pixels);
        summary.pixel_hash.push(format!("{hash:016x}"));

        if let Some(out) = &options.out {
            if seq % options.snapshot_every == 0 {
                let name = format!("frame_{seq:05}.ppm");
                write_ppm(&out.join(&name), &pixels)?;
                summary.snapshots.push(name);
            }
        }
    }

    let _ = write_msg(&mut writer, &HostMsg::Shutdown);
    drop(writer);
    summary.child_status = child.shutdown();
    let _ = std::fs::remove_file(&socket_path);

    if let Some(path) = &options.summary {
        let json = serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| format!("write {}: {e}", path.display()))?;
    }

    let visible_frames = summary.energy.iter().filter(|e| **e > 0).count();
    println!(
        "[nova-shell] {} frames, {} visible, {} action(s), {} snapshot(s)",
        summary.frames,
        visible_frames,
        summary.actions.len(),
        summary.snapshots.len()
    );
    for record in &summary.actions {
        println!(
            "[nova-shell] action at frame {}: {:?}{}",
            record.seq,
            record.action,
            if record.accepted { "" } else { " (rejected)" }
        );
    }

    Ok(())
}

fn load_script(path: Option<&Path>) -> Result<Script, String> {
    let Some(path) = path else {
        return Ok(Script {
            screen: None,
            status: None,
            events: Vec::new(),
        });
    };
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("parse {}: {e}", path.display()))
}

fn load_permissions(path: Option<&Path>) -> Result<Permissions, String> {
    let Some(path) = path else {
        return Ok(Permissions::default());
    };
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("parse {}: {e}", path.display()))
}

fn validate_action(
    seq: u64,
    action: Action,
    permissions: &Permissions,
    status: &SystemStatus,
) -> ActionRecord {
    let rejection = match &action {
        Action::Launch { command } => {
            if !permissions.launch {
                Some("the extension has no launch permission".to_string())
            } else if !status.launchers.iter().any(|l| &l.command == command) {
                Some(format!("'{command}' is not in the declared launcher set"))
            } else {
                None
            }
        }
        Action::SetVolume { percent } => {
            if !permissions.status_volume {
                Some("the extension has no volume permission".to_string())
            } else if *percent > 100 {
                Some("volume percent is out of range".to_string())
            } else {
                None
            }
        }
        Action::HideBar | Action::Quit => None,
    };
    ActionRecord {
        seq,
        accepted: rejection.is_none(),
        reason: rejection,
        action,
    }
}

fn accept_with_timeout(listener: &UnixListener, timeout: Duration) -> Result<UnixStream, String> {
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((stream, _)) => return Ok(stream),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err("timed out waiting for the extension to connect".into());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

fn write_ppm(path: &Path, pixels: &[u8]) -> Result<(), String> {
    let mut out = Vec::with_capacity(pixels.len() + 32);
    out.extend_from_slice(
        format!("P6\n{} {}\n255\n", SURFACE_WIDTH, SURFACE_HEIGHT).as_bytes(),
    );
    for chunk in pixels.chunks_exact(4) {
        let alpha = chunk[3] as u32;
        if alpha == 0 {
            out.extend_from_slice(&[12, 12, 16]);
        } else {
            for channel in &chunk[..3] {
                out.push(((*channel as u32 * 255 / alpha).min(255)) as u8);
            }
        }
    }
    std::fs::write(path, out).map_err(|e| format!("write {}: {e}", path.display()))
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Alpha energy of a frame, duplicated here so the host does not depend on the
/// extension crate.
fn floating_taskbar_energy(pixels: &[u8]) -> u64 {
    pixels.chunks_exact(4).map(|p| p[3] as u64).sum()
}

fn floating_taskbar_top_row(pixels: &[u8]) -> i32 {
    for y in 0..SURFACE_HEIGHT {
        for x in 0..SURFACE_WIDTH {
            let idx = ((y * SURFACE_WIDTH + x) * 4 + 3) as usize;
            if pixels[idx] > 0 {
                return y as i32;
            }
        }
    }
    -1
}