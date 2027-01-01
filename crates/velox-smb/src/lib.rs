//! SMB2/3 backend built on `smb2`.
//!
//! The public surface exposes only this crate's own types and the
//! [`velox_protocol`] filesystem interface, so the underlying client can be
//! replaced without touching callers.

mod config;
mod error;
mod filesystem;
mod lanes;
mod path;
mod pool;
mod source;

pub use config::{
    SmbAuth, SmbConfig, DEFAULT_IDLE_TIMEOUT, DEFAULT_MAX_CONNECTIONS, DEFAULT_TIMEOUT,
};
pub use filesystem::{
    check_shares_with_gate, list_shares, list_shares_with_gate, SmbFileSystem, SmbShare,
};
pub use pool::SmbAuthGate;

// Re-exported so downstream crates do not need to name the protocol crate for
// the trait when passing a `SmbFileSystem` around.
pub use velox_protocol::{EntryKind, FileSystem, ProtocolError};
