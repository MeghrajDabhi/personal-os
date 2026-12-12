//! The Personal OS privileged broker.
//!
//! The broker is the only component that mutates the system on behalf of the AI
//! or the CLI. It is deliberately small and synchronous:
//!
//! * every request is a typed `Operation`, never a shell command;
//! * every operation is classified (risk + permission) before execution;
//! * Level 4 / Dangerous operations need a confirmation token derived from the
//!   exact operation;
//! * file reads are restricted to an allowlist that excludes credentials;
//! * the caller's identity comes from the kernel (SO_PEERCRED), never from the
//!   request body.

pub mod backend;
pub mod policy;
pub mod server;

pub use backend::SystemBackend;
pub use policy::{PeerContext, Policy};
pub use server::Broker;
