//! Shared types for Personal OS: the module manifest format, the permission
//! model, and the typed System Control API protocol.
//!
//! This crate is deliberately dependency-light and platform-independent so that
//! the exact same validation logic runs in the privileged broker, in the CLI, in
//! CI tests, and in the installer.

pub mod cmdline;
pub mod error;
pub mod hash;
pub mod manifest;
pub mod permission;
pub mod protocol;

pub use error::{Error, Result};
pub use manifest::{
    sign_manifest, verify_manifest_signature, Dependency, Hooks, Issue, Manifest, ModuleType,
    PayloadDigest, Publisher, Severity,
};
pub use permission::{Permission, Risk};
pub use protocol::{ApiError, Operation, Request, Response, API_MAJOR, API_VERSION};
