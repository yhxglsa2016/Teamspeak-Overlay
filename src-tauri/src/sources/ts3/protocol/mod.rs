pub mod auth;

pub mod codec;
pub mod reassembly;
pub mod types;
pub mod v2;

#[cfg(test)]
mod tests;

pub use auth::{client_proof, hmac_sha256, server_proof, sha256, to_hex_lower};
pub use codec::{
    decode_frame, decode_frame_str, encode_message, encode_snapshot_payload, FrameDecoder,
};
pub use reassembly::{ReassembledSnapshot, SnapshotReassembler};
pub use types::{
    Auth, AuthErr, AuthErrorCode, AuthOk, Challenge, DataFrameHeader, DeltaFrame, DeltaKind,
    DeltaPayload, Hello, MemberPatch, Message, Ping, Pong, ProtocolError, ResyncReason, ResyncReq,
    SnapshotChunk, SnapshotFrame, SnapshotMember, SnapshotPayload, SyncState, TalkStatus,
    MAX_FRAME_BYTES, MAX_SNAPSHOT_BYTES, MAX_SNAPSHOT_CHUNKS, PROTOCOL_VERSION,
};
