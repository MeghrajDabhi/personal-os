//! Extension-side SDK for NOVA extensions.
//!
//! An extension is a normal Linux process. The host passes a Unix socket path
//! in `NOVA_SOCKET`, sends it frames and events, and receives RGBA pixels plus
//! a small list of actions. This module implements that loop so an extension
//! only has to implement [`Extension::render`].

use std::io::{BufReader, BufWriter, Write};
use std::os::unix::net::UnixStream;

use nova_ext_proto::{
    read_msg, write_frame, write_msg, ExtMsg, HostMsg, InputEvent, Permissions, SystemStatus,
    PROTO_VERSION,
};

/// Immutable facts about the surface the host gave us.
#[derive(Debug, Clone, Copy)]
pub struct HelloInfo {
    pub surface_width: u32,
    pub surface_height: u32,
    pub screen_width: u32,
    pub screen_height: u32,
    pub permissions: Permissions,
}

/// Per-frame timing and monotonic clock.
#[derive(Debug, Clone, Copy)]
pub struct FrameCtx {
    pub seq: u64,
    pub time_ms: u64,
    pub dt_ms: u32,
    pub width: u32,
    pub height: u32,
}

pub trait Extension {
    fn on_hello(&mut self, info: &HelloInfo) {
        let _ = info;
    }

    fn on_status(&mut self, status: &SystemStatus) {
        let _ = status;
    }

    fn on_input(&mut self, event: &InputEvent) {
        let _ = event;
    }

    /// Fill `pixels` (RGBA8, `width * height * 4` bytes) and return at most a few
    /// actions for the host to execute.
    fn render(&mut self, ctx: &FrameCtx, pixels: &mut [u8]) -> Vec<nova_ext_proto::Action>;
}

/// Connect to the host and serve frames until the host shuts down.
pub fn run(mut extension: Box<dyn Extension>) -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::var("NOVA_SOCKET")
        .map_err(|_| "NOVA_SOCKET is not set; extensions are started by nova-shell")?;
    let stream = UnixStream::connect(socket)?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = BufWriter::new(stream);

    let hello = match read_msg::<_, HostMsg>(&mut reader)? {
        HostMsg::Hello {
            proto,
            surface_width,
            surface_height,
            screen_width,
            screen_height,
            permissions,
        } => {
            if proto != PROTO_VERSION {
                write_msg(
                    &mut writer,
                    &ExtMsg::Error {
                        message: format!("host speaks ABI {proto}, extension needs {PROTO_VERSION}"),
                    },
                )?;
                return Err(format!("incompatible ABI: host {proto}, extension {PROTO_VERSION}").into());
            }
            HelloInfo {
                surface_width,
                surface_height,
                screen_width,
                screen_height,
                permissions,
            }
        }
        other => return Err(format!("expected Hello, got {other:?}").into()),
    };

    extension.on_hello(&hello);
    write_msg(
        &mut writer,
        &ExtMsg::Ready {
            id: env!("CARGO_PKG_NAME").to_string(),
            abi: PROTO_VERSION,
        },
    )?;

    let mut pixels = vec![0u8; (hello.surface_width as usize) * (hello.surface_height as usize) * 4];

    loop {
        match read_msg::<_, HostMsg>(&mut reader)? {
            HostMsg::Frame { seq, time_ms, dt_ms } => {
                let ctx = FrameCtx {
                    seq,
                    time_ms,
                    dt_ms,
                    width: hello.surface_width,
                    height: hello.surface_height,
                };
                for byte in pixels.iter_mut() {
                    *byte = 0;
                }
                let actions = extension.render(&ctx, &mut pixels);
                write_frame(
                    &mut writer,
                    seq,
                    hello.surface_width,
                    hello.surface_height,
                    &pixels,
                    actions,
                )?;
            }
            HostMsg::Status(status) => extension.on_status(&status),
            HostMsg::Input(event) => extension.on_input(&event),
            HostMsg::Shutdown => {
                let _ = writer.flush();
                return Ok(());
            }
            HostMsg::Hello { .. } => {}
        }
    }
}