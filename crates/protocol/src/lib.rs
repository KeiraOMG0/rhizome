//! ADB Ultimate wire protocol: generated protobuf types plus length-prefixed framing.

pub mod framing;

/// Generated messages for protocol v1.
pub mod v1 {
    include!(concat!(env!("OUT_DIR"), "/adb_ultimate.v1.rs"));
}

/// Protocol version spoken by this build. Bump on breaking wire changes.
pub const PROTOCOL_VERSION: u32 = 1;

/// Upper bound on a single frame, to stop a peer from forcing huge allocations.
pub const MAX_FRAME_LEN: u32 = 16 * 1024 * 1024;

pub use framing::{read_frame, write_frame, FrameError};
