pub mod auth;
pub mod protocol;
pub(crate) mod runtime;
pub mod server;
pub mod session;
mod v2_session;

pub use protocol::{
    decode_frame, decode_frame_str, encode_message, encode_snapshot_payload, FrameDecoder, Message,
    ProtocolError, ReassembledSnapshot, SnapshotReassembler,
};
pub use server::{
    BridgeServer, BridgeServerConfig, BridgeServerError, DEFAULT_BRIDGE_PORT,
    DEFAULT_HANDSHAKE_TIMEOUT, DEFAULT_HEARTBEAT_INTERVAL, DEFAULT_IDLE_TIMEOUT,
};
pub use session::BridgeEvent;

#[cfg(test)]
mod v2_tests;
