#include "stream.h"

#include <utility>

namespace ts_overlay::protocol {

FrameDecoder::FrameDecoder(std::size_t maxFrameBytes) : maxFrameBytes_(maxFrameBytes) {}

void FrameDecoder::fail() {
    failed_ = true;
    buffer_.clear();
}

bool FrameDecoder::feed(const std::uint8_t* data, std::size_t size,
                        std::vector<Message>& messages, ProtocolError& error) {
    return feedWith(data, size, messages, error, decodeMessage);
}

bool FrameDecoder::feedReceived(const std::uint8_t* data, std::size_t size,
                                std::optional<Version> expected, std::vector<ReceivedFrame>& frames,
                                ProtocolError& error) {
    return feedWith(data, size, frames, error,
                    [expected](const std::string& line, ReceivedFrame& frame, ProtocolError& failure) {
                        return decodeReceived(line, expected, frame, failure);
                    });
}

template <typename Frame, typename Decode>
bool FrameDecoder::feedWith(const std::uint8_t* data, std::size_t size,
                            std::vector<Frame>& messages, ProtocolError& error, Decode decode) {
    if (failed_) {
        error = ProtocolError::DecoderFailed;
        return false;
    }
    const std::size_t initialSize = messages.size();
    std::size_t start = 0;
    for (std::size_t i = 0; i < size; ++i) {
        if (data[i] != static_cast<std::uint8_t>('\n')) {
            continue;
        }
        const std::size_t segmentSize = i - start;
        if (buffer_.size() + segmentSize > maxFrameBytes_) {
            fail();
            messages.resize(initialSize);
            error = ProtocolError::FrameTooLarge;
            return false;
        }
        buffer_.insert(buffer_.end(), data + start, data + i);
        const std::string line(buffer_.begin(), buffer_.end());
        buffer_.clear();
        Frame message;
        if (!decode(line, message, error)) {
            fail();
            messages.resize(initialSize);
            return false;
        }
        messages.push_back(std::move(message));
        start = i + 1U;
    }
    const std::size_t tailSize = size - start;
    if (buffer_.size() + tailSize > maxFrameBytes_) {
        fail();
        messages.resize(initialSize);
        error = ProtocolError::FrameTooLarge;
        return false;
    }
    if (tailSize > 0U) {
        buffer_.insert(buffer_.end(), data + start, data + size);
    }
    return true;
}

bool FrameDecoder::feed(const std::vector<std::uint8_t>& chunk, std::vector<Message>& messages,
                        ProtocolError& error) {
    return feed(chunk.data(), chunk.size(), messages, error);
}

bool FrameDecoder::finish(ProtocolError& error) {
    if (failed_) {
        error = ProtocolError::DecoderFailed;
        return false;
    }
    if (!buffer_.empty()) {
        fail();
        error = ProtocolError::IncompleteFrame;
        return false;
    }
    return true;
}

std::size_t FrameDecoder::pendingBytes() const {
    return buffer_.size();
}

void SnapshotReassembler::reset() {
    state_.reset();
}

bool SnapshotReassembler::isPending() const {
    return state_.has_value();
}

bool SnapshotReassembler::complete(std::optional<ReassembledSnapshot>& completed,
                                   ProtocolError& error, ParseSnapshot parse) {
    InProgress state = std::move(*state_);
    state_.reset();
    SnapshotPayload payload;
    if (!parse(state.data, payload)) {
        error = ProtocolError::InvalidSnapshot;
        return false;
    }
    ReassembledSnapshot result;
    result.bridgeSessionId = std::move(state.bridgeSessionId);
    result.voiceSessionId = state.voiceSessionId;
    result.payload = std::move(payload);
    completed = std::move(result);
    return true;
}

bool SnapshotReassembler::push(const SnapshotChunk& chunk,
                               std::optional<ReassembledSnapshot>& completed,
                               ProtocolError& error) {
    return pushWith(chunk, completed, error, parseSnapshotPayloadText);
}

bool SnapshotReassembler::pushWith(const SnapshotChunk& chunk,
                                   std::optional<ReassembledSnapshot>& completed,
                                   ProtocolError& error, ParseSnapshot parse) {
    completed.reset();
    if (!state_) {
        if (chunk.chunkIndex != 0U) {
            error = ProtocolError::MissingChunk;
            return false;
        }
        if (chunk.data.size() > kMaxSnapshotBytes) {
            error = ProtocolError::SnapshotTooLarge;
            return false;
        }
        InProgress state;
        state.bridgeSessionId = chunk.header.bridgeSessionId;
        state.voiceSessionId = chunk.header.voiceSessionId;
        state.totalChunks = chunk.totalChunks;
        state.nextIndex = 1U;
        state.data = chunk.data;
        state_ = std::move(state);
        if (chunk.totalChunks == 1U) {
            return complete(completed, error, parse);
        }
        return true;
    }

    const InProgress& state = *state_;
    const bool metadataMatches =
        state.bridgeSessionId == chunk.header.bridgeSessionId &&
        state.voiceSessionId == chunk.header.voiceSessionId &&
        state.totalChunks == chunk.totalChunks;
    if (!metadataMatches) {
        state_.reset();
        error = ProtocolError::ChunkMetadataMismatch;
        return false;
    }
    if (chunk.chunkIndex < state.nextIndex) {
        state_.reset();
        error = ProtocolError::ChunkOutOfOrder;
        return false;
    }
    if (chunk.chunkIndex > state.nextIndex) {
        state_.reset();
        error = ProtocolError::MissingChunk;
        return false;
    }
    if (state.data.size() + chunk.data.size() > kMaxSnapshotBytes) {
        state_.reset();
        error = ProtocolError::SnapshotTooLarge;
        return false;
    }

    InProgress& mutableState = *state_;
    mutableState.data += chunk.data;
    ++mutableState.nextIndex;
    if (mutableState.nextIndex == mutableState.totalChunks) {
        return complete(completed, error, parse);
    }
    return true;
}

bool SnapshotReassembler::finish(ProtocolError& error) {
    if (state_) {
        state_.reset();
        error = ProtocolError::IncompleteSnapshot;
        return false;
    }
    return true;
}

bool ChunkAssembler::push(const ConnectionFrame& frame, std::optional<SnapshotPayload>& completed,
                          ProtocolError& error) {
    completed.reset();
    const auto* chunk = std::get_if<ChunkData>(&frame.data);
    if (!chunk) {
        error = ProtocolError::UnknownType;
        return false;
    }
    const auto& header = frame.header;
    if (chunk->totalChunks == 0U || chunk->totalChunks > kMaxSnapshotChunks ||
        chunk->chunkIndex >= chunk->totalChunks) {
        first_.reset();
        inner_.reset();
        error = ProtocolError::InvalidField;
        return false;
    }
    if (first_ && (first_->connectionId != header.connectionId ||
                   first_->revision != header.revision || first_->batchId != header.batchId)) {
        first_.reset();
        inner_.reset();
        error = ProtocolError::ChunkMetadataMismatch;
        return false;
    }
    if (!first_) {
        first_ = header;
    }
    const SnapshotChunk legacy{
        {header.bridgeSessionId, header.voiceSessionId, header.seq},
        chunk->chunkIndex, chunk->totalChunks, chunk->data,
    };
    std::optional<ReassembledSnapshot> snapshot;
    if (!inner_.pushWith(legacy, snapshot, error, parseV2SnapshotPayloadText)) {
        first_.reset();
        return false;
    }
    if (snapshot) {
        first_.reset();
        auto& payload = snapshot->payload;
        if (payload.connectionId != header.connectionId || payload.revision != header.revision ||
            payload.syncState != SyncState::Ready) {
            error = ProtocolError::InvalidSnapshot;
            return false;
        }
        completed = std::move(payload);
    }
    return true;
}

void ChunkAssembler::discardConnection(const std::string& bridgeSessionId,
                                       std::uint64_t connectionId) {
    if (first_ && first_->bridgeSessionId == bridgeSessionId && first_->connectionId == connectionId) {
        first_.reset();
        inner_.reset();
    }
}

bool ChunkAssembler::finish(ProtocolError& error) {
    first_.reset();
    return inner_.finish(error);
}

}  // namespace ts_overlay::protocol
