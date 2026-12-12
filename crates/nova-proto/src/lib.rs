//! NOVA extension ABI, version 1.
//!
//! The host (`nova-shell`) owns the display connection and the system data.
//! Extensions are separate processes: they never get a Wayland socket, a file
//! descriptor to the compositor, or privileges. They receive frames, input and
//! status over a Unix socket and answer with pixels and a small set of actions.
//!
//! The split is deliberate:
//! * the host can render any extension into an offscreen buffer, so extensions
//!   are testable without a compositor and without a desktop session;
//! * an extension crash cannot take the shell down;
//! * generated code only ever produces pixels and named actions, never syscalls.

use std::io::{self, BufRead, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Increment whenever the wire format below changes incompatibly.
pub const PROTO_VERSION: u32 = 1;

/// Largest accepted control message. Frames are bounded separately.
pub const MAX_MSG_BYTES: usize = 1024 * 1024;

/// Largest accepted frame payload (8 MiB: enough for 1920x1080 RGBA).
pub const MAX_FRAME_BYTES: u32 = 8 * 1024 * 1024;

// X11 keysyms, as delivered by the host's keyboard handling.
pub const KEY_TAB: u32 = 0xff09;
pub const KEY_ENTER: u32 = 0xff0d;
pub const KEY_ESCAPE: u32 = 0xff1b;
pub const KEY_LEFT: u32 = 0xff51;
pub const KEY_UP: u32 = 0xff52;
pub const KEY_RIGHT: u32 = 0xff53;
pub const KEY_DOWN: u32 = 0xff54;

/// What an extension declares in `extension.json` and what the host enforces
/// when deciding which data to send and which actions to accept.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    #[serde(default)]
    pub status_battery: bool,
    #[serde(default)]
    pub status_wifi: bool,
    #[serde(default)]
    pub status_volume: bool,
    #[serde(default)]
    pub status_running: bool,
    #[serde(default)]
    pub launch: bool,
    #[serde(default)]
    pub input_pointer: bool,
    #[serde(default)]
    pub input_keyboard: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launcher {
    pub id: String,
    pub label: String,
    pub command: String,
}

/// System data, filtered by the extension's permissions before it is sent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemStatus {
    #[serde(default)]
    pub battery_percent: Option<u8>,
    #[serde(default)]
    pub charging: bool,
    #[serde(default)]
    pub wifi_connected: bool,
    #[serde(default)]
    pub wifi_signal: Option<u8>,
    #[serde(default)]
    pub volume_percent: Option<u8>,
    #[serde(default)]
    pub clock: String,
    #[serde(default)]
    pub running: Vec<String>,
    #[serde(default)]
    pub launchers: Vec<Launcher>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum InputEvent {
    PointerEnter { x: i32, y: i32 },
    PointerMotion { x: i32, y: i32 },
    PointerLeave,
    Button {
        button: u8,
        pressed: bool,
        x: i32,
        y: i32,
    },
    Key {
        keysym: u32,
        pressed: bool,
    },
}

/// Host -> extension.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HostMsg {
    Hello {
        proto: u32,
        surface_width: u32,
        surface_height: u32,
        screen_width: u32,
        screen_height: u32,
        permissions: Permissions,
    },
    Frame {
        seq: u64,
        time_ms: u64,
        dt_ms: u32,
    },
    Status(SystemStatus),
    Input(InputEvent),
    Shutdown,
}

/// Requests an extension may make. Every one is checked against the manifest by
/// the host; nothing here can execute arbitrary code or touch the filesystem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Launch { command: String },
    SetVolume { percent: u8 },
    HideBar,
    Quit,
}

/// Extension -> host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ExtMsg {
    Ready { id: String, abi: u32 },
    Frame {
        seq: u64,
        width: u32,
        height: u32,
        pixels_len: u32,
        actions: Vec<Action>,
    },
    Error { message: String },
}

pub fn write_msg<W: Write, T: Serialize>(writer: &mut W, msg: &T) -> io::Result<()> {
    let bytes =
        serde_json::to_vec(msg).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if bytes.len() > MAX_MSG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "control message is too large",
        ));
    }
    writer.write_all(&(bytes.len() as u32).to_le_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

pub fn read_msg<R: BufRead, T: DeserializeOwned>(reader: &mut R) -> io::Result<T> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_MSG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid control message length",
        ));
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Write a frame header followed by its raw RGBA payload.
pub fn write_frame<W: Write>(
    writer: &mut W,
    seq: u64,
    width: u32,
    height: u32,
    pixels: &[u8],
    actions: Vec<Action>,
) -> io::Result<()> {
    let pixels_len = u32::try_from(pixels.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "frame is too large"))?;
    if pixels_len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame is too large",
        ));
    }
    write_msg(
        writer,
        &ExtMsg::Frame {
            seq,
            width,
            height,
            pixels_len,
            actions,
        },
    )?;
    writer.write_all(pixels)?;
    writer.flush()
}

pub fn read_frame_pixels<R: Read>(reader: &mut R, header: &ExtMsg) -> io::Result<Vec<u8>> {
    let ExtMsg::Frame { pixels_len, .. } = header else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a frame header",
        ));
    };
    if *pixels_len == 0 || *pixels_len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid frame payload length",
        ));
    }
    let mut pixels = vec![0u8; *pixels_len as usize];
    reader.read_exact(&mut pixels)?;
    Ok(pixels)
}

/// Data the host is willing to share with this particular extension.
pub fn filter_status(status: &SystemStatus, perms: &Permissions) -> SystemStatus {
    SystemStatus {
        battery_percent: if perms.status_battery {
            status.battery_percent
        } else {
            None
        },
        charging: perms.status_battery && status.charging,
        wifi_connected: perms.status_wifi && status.wifi_connected,
        wifi_signal: if perms.status_wifi {
            status.wifi_signal
        } else {
            None
        },
        volume_percent: if perms.status_volume {
            status.volume_percent
        } else {
            None
        },
        clock: status.clock.clone(),
        running: if perms.status_running {
            status.running.clone()
        } else {
            Vec::new()
        },
        launchers: if perms.launch {
            status.launchers.clone()
        } else {
            Vec::new()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn control_messages_round_trip() {
        let mut buf = Vec::new();
        write_msg(&mut buf, &HostMsg::Frame { seq: 7, time_ms: 112, dt_ms: 16 }).unwrap();
        let mut reader = Cursor::new(buf);
        match read_msg::<_, HostMsg>(&mut reader).unwrap() {
            HostMsg::Frame { seq, time_ms, dt_ms } => {
                assert_eq!((seq, time_ms, dt_ms), (7, 112, 16));
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[test]
    fn oversized_length_is_rejected() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&(MAX_MSG_BYTES as u32 + 1).to_le_bytes());
        let mut reader = Cursor::new(buf);
        assert!(read_msg::<_, HostMsg>(&mut reader).is_err());
    }

    #[test]
    fn frames_round_trip_with_pixels() {
        let meta = SystemStatus::default();
        assert_eq!(meta.clock, "");

        let pixels = vec![1u8, 2, 3, 4, 5, 6, 7, 8];
        let mut buf = Vec::new();
        write_frame(&mut buf, 3, 1, 2, &pixels, vec![Action::HideBar]).unwrap();

        let mut reader = Cursor::new(buf);
        let header = read_msg::<_, ExtMsg>(&mut reader).unwrap();
        let got = read_frame_pixels(&mut reader, &header).unwrap();
        assert_eq!(got, pixels);
        match header {
            ExtMsg::Frame { actions, width, height, .. } => {
                assert_eq!((width, height), (1, 2));
                assert_eq!(actions, vec![Action::HideBar]);
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[test]
    fn permissions_filter_status() {
        let status = SystemStatus {
            battery_percent: Some(80),
            charging: true,
            wifi_connected: true,
            wifi_signal: Some(70),
            volume_percent: Some(50),
            clock: "09:41".into(),
            running: vec!["foot".into()],
            launchers: vec![Launcher {
                id: "work".into(),
                label: "Work".into(),
                command: "foot".into(),
            }],
        };
        let perms = Permissions {
            status_battery: true,
            status_wifi: false,
            status_volume: false,
            status_running: false,
            launch: false,
            input_pointer: true,
            input_keyboard: true,
        };
        let filtered = filter_status(&status, &perms);
        assert_eq!(filtered.battery_percent, Some(80));
        assert_eq!(filtered.wifi_signal, None);
        assert_eq!(filtered.volume_percent, None);
        assert!(filtered.running.is_empty());
        assert!(filtered.launchers.is_empty());
        assert_eq!(filtered.clock, "09:41");
    }
}