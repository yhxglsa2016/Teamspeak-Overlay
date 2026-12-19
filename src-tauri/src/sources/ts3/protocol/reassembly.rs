use super::codec::parse_snapshot_payload;
use super::types::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReassembledSnapshot {
    pub bridge_session_id: String,
    pub voice_session_id: u64,
    pub payload: SnapshotPayload,
}

struct InProgress {
    bridge_session_id: String,
    voice_session_id: u64,
    total_chunks: u32,
    next_index: u32,
    data: String,
}

#[derive(Default)]
pub struct SnapshotReassembler {
    state: Option<InProgress>,
}

impl SnapshotReassembler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_pending(&self) -> bool {
        self.state.is_some()
    }

    pub(crate) fn pending_voice_session_id(&self) -> Option<u64> {
        self.state.as_ref().map(|state| state.voice_session_id)
    }

    pub fn reset(&mut self) {
        self.state = None;
    }

    pub fn push(
        &mut self,
        chunk: &SnapshotChunk,
    ) -> Result<Option<ReassembledSnapshot>, ProtocolError> {
        self.push_with(chunk, parse_snapshot_payload)
    }

    pub(super) fn push_with(
        &mut self,
        chunk: &SnapshotChunk,
        parse: impl FnOnce(&str) -> Result<SnapshotPayload, ProtocolError>,
    ) -> Result<Option<ReassembledSnapshot>, ProtocolError> {
        let header = &chunk.header;
        if self.state.is_none() {
            if chunk.chunk_index != 0 {
                return Err(ProtocolError::MissingChunk);
            }
            if chunk.data.len() > MAX_SNAPSHOT_BYTES {
                return Err(ProtocolError::SnapshotTooLarge);
            }
            self.state = Some(InProgress {
                bridge_session_id: header.bridge_session_id.clone(),
                voice_session_id: header.voice_session_id,
                total_chunks: chunk.total_chunks,
                next_index: 1,
                data: chunk.data.clone(),
            });
            if chunk.total_chunks == 1 {
                return self.complete(parse);
            }
            return Ok(None);
        }

        let state = self.state.as_ref().expect("state checked above");
        let metadata_matches = state.bridge_session_id == header.bridge_session_id
            && state.voice_session_id == header.voice_session_id
            && state.total_chunks == chunk.total_chunks;
        if !metadata_matches {
            self.state = None;
            return Err(ProtocolError::ChunkMetadataMismatch);
        }
        if chunk.chunk_index < state.next_index {
            self.state = None;
            return Err(ProtocolError::ChunkOutOfOrder);
        }
        if chunk.chunk_index > state.next_index {
            self.state = None;
            return Err(ProtocolError::MissingChunk);
        }
        let next_len = state.data.len() + chunk.data.len();
        if next_len > MAX_SNAPSHOT_BYTES {
            self.state = None;
            return Err(ProtocolError::SnapshotTooLarge);
        }

        let state = self.state.as_mut().expect("state checked above");
        state.data.push_str(&chunk.data);
        state.next_index += 1;
        if state.next_index == state.total_chunks {
            self.complete(parse)
        } else {
            Ok(None)
        }
    }

    pub fn finish(&mut self) -> Result<(), ProtocolError> {
        if self.state.take().is_some() {
            Err(ProtocolError::IncompleteSnapshot)
        } else {
            Ok(())
        }
    }

    fn complete(
        &mut self,
        parse: impl FnOnce(&str) -> Result<SnapshotPayload, ProtocolError>,
    ) -> Result<Option<ReassembledSnapshot>, ProtocolError> {
        let state = self.state.take().expect("in-progress state exists");
        match parse(&state.data) {
            Ok(payload) => Ok(Some(ReassembledSnapshot {
                bridge_session_id: state.bridge_session_id,
                voice_session_id: state.voice_session_id,
                payload,
            })),
            Err(_) => Err(ProtocolError::InvalidSnapshot),
        }
    }
}
