//! Client for the broker's Unix socket. Frames are a 4-byte little-endian length
//! followed by JSON, matching `personalos_broker::server::unix`.

use std::path::Path;

use personalos_common::{Error, Request, Response, Result};

pub const DEFAULT_SOCKET: &str = "/run/personalos/control.sock";

#[cfg(unix)]
pub fn call(socket: &Path, request: &Request) -> Result<Response> {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(socket).map_err(|e| {
        Error::NotFound(format!(
            "cannot reach the Personal OS broker at {}: {e} (is personalos-broker running?)",
            socket.display()
        ))
    })?;
    let body = serde_json::to_vec(request)?;
    if body.len() > 1024 * 1024 {
        return Err(Error::Invalid("request is too large".into()));
    }
    stream.write_all(&(body.len() as u32).to_le_bytes())?;
    stream.write_all(&body)?;
    stream.flush()?;

    let mut len_buf = [0u8; 4];
    stream.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > 8 * 1024 * 1024 {
        return Err(Error::Invalid("broker sent an invalid frame".into()));
    }
    let mut response = vec![0u8; len];
    stream.read_exact(&mut response)?;
    Ok(serde_json::from_slice(&response)?)
}

#[cfg(not(unix))]
pub fn call(_socket: &Path, _request: &Request) -> Result<Response> {
    Err(Error::Unsupported(
        "the Personal OS broker is only reachable on Linux".into(),
    ))
}
