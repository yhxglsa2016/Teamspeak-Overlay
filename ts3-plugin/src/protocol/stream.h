#pragma once

#include "messages.h"

#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <vector>

namespace ts_overlay::protocol {

class FrameDecoder {
public:
    explicit FrameDecoder(std::size_t maxFrameBytes = kMaxFrameBytes);

    bool feed(const std::uint8_t* data, std::size_t size, std::vector<Message>& messages,
              ProtocolError& error);
    bool feed(const std::vector<std::uint8_t>& chunk, std::vector<Message>& messages,
              ProtocolError& error);
    bool feedReceived(const std::uint8_t* data, std::size_t size,
                      std::optional<Version> expected, std::vector<ReceivedFrame>& frames,
                      ProtocolError& error);
    bool finish(ProtocolError& error);
    std::size_t pendingBytes() const;

private:
    template <typename Frame, typename Decode>
    bool feedWith(const std::uint8_t* data, std::size_t size, std::vector<Frame>& frames,
                  ProtocolError& error, Decode decode);
    void fail();

    std::vector<std::uint8_t> buffer_;
    std::size_t maxFrameBytes_ = kMaxFrameBytes;
    bool failed_ = false;
};

struct ReassembledSnapshot {
    std::string bridgeSessionId;
    std::uint64_t voiceSessionId = 0;
    SnapshotPayload payload;
};

class SnapshotReassembler {
public:
    bool push(const SnapshotChunk& chunk, std::optional<ReassembledSnapshot>& completed,
              ProtocolError& error);
    bool finish(ProtocolError& error);
    void reset();
    bool isPending() const;

private:
    friend class ChunkAssembler;
    using ParseSnapshot = bool (*)(const std::string&, SnapshotPayload&);
    bool pushWith(const SnapshotChunk& chunk, std::optional<ReassembledSnapshot>& completed,
                  ProtocolError& error, ParseSnapshot parse);

    struct InProgress {
        std::string bridgeSessionId;
        std::uint64_t voiceSessionId = 0;
        std::uint32_t totalChunks = 0;
        std::uint32_t nextIndex = 0;
        std::string data;
    };

    bool complete(std::optional<ReassembledSnapshot>& completed, ProtocolError& error,
                  ParseSnapshot parse);

    std::optional<InProgress> state_;
};

// One snapshot per TCP. The caller checks global seq and connection
// lifecycle (including tombstones) before passing a chunk.
class ChunkAssembler {
public:
    bool push(const ConnectionFrame& frame, std::optional<SnapshotPayload>& completed,
              ProtocolError& error);
    void discardConnection(const std::string& bridgeSessionId, std::uint64_t connectionId);
    bool finish(ProtocolError& error);

private:
    std::optional<ConnectionHeader> first_;
    SnapshotReassembler inner_;
};

}  // namespace ts_overlay::protocol
