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
        const std::string line(reinterpret_cast<const char*>(buffer_.data()), buffer_.size());
        buffer_.clear();
        Message message;
        if (!decodeMessage(line, message, error)) {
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
                                   ProtocolError& error) {
    InProgress state = std::move(*state_);
    state_.reset();
    SnapshotPayload payload;
    if (!parseSnapshotPayloadText(state.data, payload)) {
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
            return complete(completed, error);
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
        return complete(completed, error);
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

}  // namespace ts_overlay::protocol
