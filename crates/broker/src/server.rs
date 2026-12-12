use personalos_common::{Error, Operation, Request, Response, Risk};

use crate::backend::SystemBackend;
use crate::policy::{Decision, PeerContext, Policy};

/// The broker: pure request handling, no I/O beyond the backend.
pub struct Broker {
    backend: SystemBackend,
    policy: Policy,
}

impl Broker {
    pub fn new(backend: SystemBackend, policy: Policy) -> Broker {
        Broker { backend, policy }
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    pub fn backend(&self) -> &SystemBackend {
        &self.backend
    }

    pub fn handle(&self, request: &Request, peer: &PeerContext) -> Response {
        let risk = request.op.risk();

        match self.policy.decide(&request.op, peer) {
            Decision::Deny(message) => {
                Response::err("denied", message, risk)
            }
            Decision::NeedsConfirmation => {
                if !request.confirmed() {
                    return Response::confirm_required(&request.op);
                }
                self.execute(&request.op, risk)
            }
            Decision::Allow => self.execute(&request.op, risk),
        }
    }

    fn execute(&self, op: &Operation, risk: Risk) -> Response {
        match self.backend.execute(op, &self.policy) {
            Ok(value) => Response::ok(value, risk),
            Err(error) => {
                let (code, message) = classify(&error);
                Response::err(code, message, risk)
            }
        }
    }
}

fn classify(error: &Error) -> (&'static str, String) {
    match error {
        Error::Invalid(m) => ("invalid", m.clone()),
        Error::NotFound(m) => ("not_found", m.clone()),
        Error::Denied(m) => ("denied", m.clone()),
        Error::Conflict(m) => ("conflict", m.clone()),
        Error::Unsupported(m) => ("unsupported", m.clone()),
        Error::Signature(m) => ("signature_invalid", m.clone()),
        Error::Io(e) => ("internal", e.to_string()),
        Error::Json(e) => ("internal", e.to_string()),
    }
}

/// Transport: Unix domain socket with length-prefixed JSON frames.
#[cfg(unix)]
pub mod unix {
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::io::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::sync::Arc;

    use personalos_common::{Error, Request, Response, Result};

    use super::Broker;
    use crate::policy::PeerContext;

    const MAX_FRAME: usize = 1024 * 1024;

    pub fn serve(broker: Arc<Broker>, socket_path: &Path) -> Result<()> {
        if socket_path.exists() {
            let _ = std::fs::remove_file(socket_path);
        }
        if let Some(parent) = socket_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let listener = UnixListener::bind(socket_path)?;
        // Only root and the owning group may talk to the broker.
        std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o660))?;

        for connection in listener.incoming() {
            match connection {
                Ok(stream) => {
                    let broker = Arc::clone(&broker);
                    std::thread::spawn(move || {
                        if let Err(e) = handle_connection(&broker, stream) {
                            eprintln!("[broker] connection error: {e}");
                        }
                    });
                }
                Err(e) => eprintln!("[broker] accept failed: {e}"),
            }
        }
        Ok(())
    }

    fn handle_connection(broker: &Broker, mut stream: UnixStream) -> Result<()> {
        let peer = peer_context(&stream).ok_or_else(|| {
            Error::Denied("could not determine peer credentials".into())
        })?;

        loop {
            let mut len_buf = [0u8; 4];
            if stream.read_exact(&mut len_buf).is_err() {
                return Ok(()); // client went away
            }
            let len = u32::from_le_bytes(len_buf) as usize;
            if len == 0 || len > MAX_FRAME {
                return Err(Error::Invalid("invalid frame length".into()));
            }
            let mut body = vec![0u8; len];
            stream.read_exact(&mut body)?;

            let request: Request = match serde_json::from_slice(&body) {
                Ok(r) => r,
                Err(e) => {
                    let response = Response::err(
                        "bad_request",
                        format!("request is not valid JSON: {e}"),
                        personalos_common::Risk::ReadOnly,
                    );
                    write_frame(&mut stream, &response)?;
                    continue;
                }
            };

            let response = broker.handle(&request, &peer);
            write_frame(&mut stream, &response)?;
        }
    }

    fn write_frame(stream: &mut UnixStream, response: &Response) -> Result<()> {
        let body = serde_json::to_vec(response)?;
        stream.write_all(&(body.len() as u32).to_le_bytes())?;
        stream.write_all(&body)?;
        stream.flush()?;
        Ok(())
    }

    /// Ask the kernel who is on the other end. The request body is never trusted
    /// for identity.
    fn peer_context(stream: &UnixStream) -> Option<PeerContext> {
        let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let rc = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                &mut cred as *mut _ as *mut libc::c_void,
                &mut len,
            )
        };
        if rc != 0 {
            return None;
        }
        Some(PeerContext {
            uid: cred.uid,
            pid: cred.pid as u32,
            is_admin: cred.uid == 0,
        })
    }
}

#[cfg(not(unix))]
pub mod unix {
    use std::path::Path;
    use std::sync::Arc;

    use personalos_common::{Error, Result};

    use super::Broker;

    pub fn serve(_broker: Arc<Broker>, _socket_path: &Path) -> Result<()> {
        Err(Error::Unsupported(
            "the broker socket transport is only available on Linux".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::SystemBackend;

    fn broker() -> Broker {
        let root = std::env::temp_dir().join(format!(
            "pos-broker-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::create_dir_all(&root);
        Broker::new(
            SystemBackend::new(&root, root.join(".state")),
            Policy::default(),
        )
    }

    #[test]
    fn read_only_operation_is_allowed_for_a_desktop_user() {
        let response = broker().handle(
            &Request::new(Operation::InspectHardware),
            &PeerContext::desktop_user(1000),
        );
        assert!(response.ok, "{:?}", response.error);
        assert_eq!(response.risk, Risk::ReadOnly);
    }

    #[test]
    fn mutation_is_denied_for_a_desktop_user() {
        let response = broker().handle(
            &Request::new(Operation::ChangeTheme {
                theme: "silver".into(),
            }),
            &PeerContext::desktop_user(1000),
        );
        assert!(!response.ok);
        assert_eq!(response.error.as_ref().unwrap().code, "denied");
    }

    #[test]
    fn restore_requires_a_matching_confirmation_token() {
        let op = Operation::RestoreSnapshot { id: "snap-1".into() };
        let without = broker().handle(&Request::new(op.clone()), &PeerContext::root());
        assert!(!without.ok);
        assert!(without.requires_confirmation);
        assert_eq!(
            without.confirm_token.as_deref(),
            Some(op.confirm_token().as_str())
        );

        let with_wrong_token = broker().handle(
            &Request {
                id: "1".into(),
                op: op.clone(),
                confirm: Some("confirm:0000000000000000".into()),
            },
            &PeerContext::root(),
        );
        assert!(!with_wrong_token.ok);

        let with_token = broker().handle(
            &Request {
                id: "2".into(),
                op,
                confirm: Some(Operation::RestoreSnapshot { id: "snap-1".into() }.confirm_token()),
            },
            &PeerContext::root(),
        );
        // The snapshot does not exist, so the operation fails, but authorisation
        // passed: the error is no longer "confirmation_required".
        assert!(with_token.error.unwrap().code != "confirmation_required");
    }

    #[test]
    fn secret_paths_are_refused_even_for_root() {
        let response = broker().handle(
            &Request::new(Operation::ReadFileText {
                path: "var/lib/personalos/secrets/ai.key".into(),
            }),
            &PeerContext::root(),
        );
        assert!(!response.ok);
        assert_eq!(response.error.as_ref().unwrap().code, "denied");
    }

    #[test]
    fn traversal_is_refused() {
        let response = broker().handle(
            &Request::new(Operation::ReadFileText {
                path: "etc/personalos/../../etc/shadow".into(),
            }),
            &PeerContext::root(),
        );
        assert!(!response.ok);
    }
}
