//! Rhizome core library. The CLI (and later the GUI) are thin front-ends over this.

// ApiError is deliberately rich (spec-mandated fields) and only built on failure paths.
#![allow(clippy::result_large_err)]

pub mod adb;
pub mod advanced;
pub mod backup;
pub mod capability;
pub mod client;
pub mod connect;
pub mod error;
pub mod noroot;
pub mod oplog;
pub mod peer;
pub mod perf;
pub mod registry;
pub mod request_id;
pub mod rescue;
pub mod session;
pub mod stream;
pub mod terminal;

pub use capability::{Capability, CapabilitySet};
pub use error::{ApiError, ErrorCode};

/// Daemon display name, as reported in `HelloResponse.daemon_name`.
pub const DAEMON_NAME: &str = "Rhizome";
/// Version of this build (shared by host and daemon; they are built from one workspace).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Device-side socket the daemon listens on.
/// PROPOSAL (docs/ARCHITECTURE.md §1) — not final until the architecture is approved.
pub const DAEMON_SOCKET: &str = "/dev/rhizome/daemon.sock";
