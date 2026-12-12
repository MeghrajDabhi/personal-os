//! Personal OS module manager: install, verify, enable, disable and remove
//! `.posm` packages.
//!
//! A `.posm` file is a plain (uncompressed) tar archive so that any user can
//! inspect a module with `tar tvf` before installing it:
//!
//! ```text
//! manifest.json          the signed manifest, byte-for-byte
//! manifest.json.sig      hex ed25519 signature over manifest.json + payload digest
//! payload/<files...>     the files the module installs
//! ```
//!
//! Decompression is deliberately not supported yet: a plain tar has no
//! decompression bombs and keeps the trust boundary small.

pub mod index;
pub mod install;

pub use index::{Index, InstalledModule};
pub use install::{
    build_package, InstallOptions, InstallOutcome, Manager, MAX_FILES, MAX_PACKAGE_BYTES,
};
