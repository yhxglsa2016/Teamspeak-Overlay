#include "bridge/bridge_session.h"

#include "protocol/json.h"
#include "protocol/sha256.h"

#include <windows.h>
#include <bcrypt.h>

#include <array>
#include <limits>
#include <utility>

namespace ts_overlay::bridge {
namespace {

class HmacSha256 {
public:
    HmacSha256() {
        BCryptOpenAlgorithmProvider(&algorithm_, BCRYPT_SHA256_ALGORITHM, nullptr,
                                    BCRYPT_ALG_HANDLE_HMAC_FLAG);
    }

    ~HmacSha256() {
        if (algorithm_) {
            BCryptCloseAlgorithmProvider(algorithm_, 0);
        }
    }

    HmacSha256(const HmacSha256&) = delete;
    HmacSha256& operator=(const HmacSha256&) = delete;

    std::optional<std::string> proof(const BridgeConfig& config, const std::string& first,
                                     const std::string& second) const {
        if (!algorithm_) {
            return std::nullopt;
        }
        auto message = first + ':' + second;
        Hash hash;
        const auto& key = config.key();
        if (BCryptCreateHash(algorithm_, &hash.handle, nullptr, 0, const_cast<PUCHAR>(key.data()),
                             static_cast<ULONG>(key.size()), 0) < 0 ||
            BCryptHashData(hash.handle, reinterpret_cast<PUCHAR>(message.data()),
                           static_cast<ULONG>(message.size()), 0) < 0) {
            return std::nullopt;
        }
        protocol::Digest32 digest{};
        if (BCryptFinishHash(hash.handle, digest.data(), static_cast<ULONG>(digest.size()), 0) < 0) {
            return std::nullopt;
        }
        return protocol::toHexLower(digest);
    }

private:
    struct Hash {
        ~Hash() {
            if (handle) {
                BCryptDestroyHash(handle);
            }
        }
        BCRYPT_HASH_HANDLE handle = nullptr;
    };
    BCRYPT_ALG_HANDLE algorithm_ = nullptr;
};

bool proofMatches(const std::string& expected, const std::string& actual) {
    // Protocol decoding already enforces a 64-character lowercase hex proof.
    if (expected.size() != actual.size()) {
        return false;
    }
    volatile unsigned int difference = 0;
    for (std::size_t i = 0; i < expected.size(); ++i) {
        difference = difference | static_cast<unsigned int>(expected[i] ^ actual[i]);
    }
    return difference == 0;
}

// The payload encoder escapes every ASCII control byte. Only quotes and backslashes
// grow during the second layer of JSON escaping. A split can occur before a UTF-8
// leading byte, including between bytes of an ASCII escape sequence.
std::vector<std::string_view> splitPayload(std::string_view payload, std::size_t budget) {
    std::vector<std::string_view> parts;
    std::size_t start = 0;
    while (start < payload.size()) {
        std::size_t end = start;
        std::size_t escaped = 0;
        while (end < payload.size()) {
            const auto byte = static_cast<unsigned char>(payload[end]);
            std::size_t next = end + 1;
            while (next < payload.size() &&
                   (static_cast<unsigned char>(payload[next]) & 0xC0) == 0x80) {
                ++next;
            }
            const auto cost = next - end + (byte == '"' || byte == '\\' ? 1U : 0U);
            if (escaped + cost > budget) {
                break;
            }
            escaped += cost;
            end = next;
        }
        if (end == start) {
            return {};
        }
        parts.emplace_back(payload.substr(start, end - start));
        start = end;
    }
    return parts;
}

}  // namespace

std::uint64_t unixTimeMs() {
    return static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
        std::chrono::system_clock::now().time_since_epoch()).count());
}

bool BridgeSession::receiveOnce(std::vector<protocol::V2Message>& messages) {
    std::array<std::uint8_t, 8192> buffer;
    const auto count = socket_.tryRead(buffer.data(), static_cast<int>(buffer.size()));
    protocol::ProtocolError error{};
    std::vector<protocol::ReceivedFrame> decoded;
    if (count < 0 || (count != 0 &&
        !decoder_.feedReceived(buffer.data(), static_cast<std::size_t>(count),
                               protocol::Version::V2, decoded, error))) {
        return false;
    }
    for (auto& frame : decoded) {
        auto* valid = std::get_if<protocol::BridgeFrame>(&frame);
        if (!valid) {
            return false;
        }
        messages.push_back(std::move(std::get<protocol::V2Message>(*valid)));
    }
    return true;
}

std::optional<protocol::V2Message> BridgeSession::receive(Tick deadline) {
    while (std::chrono::steady_clock::now() < deadline) {
        if (pending_.empty() && !receiveOnce(pending_)) {
            return std::nullopt;
        }
        if (!pending_.empty()) {
            auto message = std::move(pending_.front());
            pending_.erase(pending_.begin());
            return message;
        }
        if (!socket_.waitReadable(deadline)) {
            break;
        }
    }
    return std::nullopt;
}

bool BridgeSession::poll(std::vector<protocol::V2Message>& messages) {
    if (!pending_.empty()) {
        messages.swap(pending_);
        return true;
    }
    return receiveOnce(messages);
}

template <typename T>
const T* handshakeMessage(const std::optional<protocol::V2Message>& frame) {
    const auto* common = frame ? std::get_if<protocol::Message>(&*frame) : nullptr;
    return common ? std::get_if<T>(common) : nullptr;
}

bool BridgeSession::authenticate(const BridgeConfig& config, std::string_view version,
                                 std::uint32_t apiVersion, Tick deadline) {
    std::array<std::uint8_t, 16> random{};
    if (BCryptGenRandom(nullptr, random.data(), static_cast<ULONG>(random.size()),
                        BCRYPT_USE_SYSTEM_PREFERRED_RNG) < 0) {
        return false;
    }
    const auto nonce = protocol::toHexLower(random.data(), random.size());
    if (!send(protocol::Hello{std::string(version), apiVersion, nonce, unixTimeMs()}, deadline)) {
        return false;
    }

    // The v2 decoder requires the exact capability list on each handshake leg.
    const auto response = receive(deadline);
    const auto* challenge = handshakeMessage<protocol::Challenge>(response);
    if (!challenge) {
        return false;
    }
    const HmacSha256 hmac;
    const auto expected = hmac.proof(config, nonce, challenge->serverNonce);
    if (!expected || !proofMatches(*expected, challenge->serverProof)) {
        return false;
    }
    const auto proof = hmac.proof(config, challenge->serverNonce, nonce);
    if (!proof || !pending_.empty() || decoder_.pendingBytes() != 0 ||
        !send(protocol::Auth{*proof}, deadline)) {
        return false;
    }
    const auto result = receive(deadline);
    const auto* ok = handshakeMessage<protocol::AuthOk>(result);
    if (!ok) {
        return false;
    }
    sessionId_ = ok->bridgeSessionId;
    return true;
}

bool BridgeSession::sendFrame(const protocol::V2Message& message, Tick deadline) {
    std::string line;
    protocol::ProtocolError error{};
    return protocol::encodeBridgeLine(message, line, error) && socket_.sendAll(line, deadline);
}

bool BridgeSession::send(const protocol::Message& message, Tick deadline) {
    return sendFrame(message, deadline);
}

SendResult BridgeSession::sendData(protocol::BridgeFrame message, Tick deadline) {
    if (nextSeq_ == 0) {
        return SendResult::Failed;
    }
    std::string line;
    protocol::ProtocolError error{};
    if (!protocol::encodeBridgeLine(message, line, error)) {
        return error == protocol::ProtocolError::FrameTooLarge ? SendResult::Oversized
                                                               : SendResult::InvalidData;
    }
    message = protocol::Message{protocol::Ping{}};
    return writeDataLine(line, deadline);
}

SendResult BridgeSession::writeDataLine(std::string_view line, Tick deadline) {
    if (nextSeq_ == 0 || !socket_.sendAll(line, deadline)) {
        return SendResult::Failed;
    }
    nextSeq_ = nextSeq_ == (std::numeric_limits<std::uint64_t>::max)() ? 0 : nextSeq_ + 1;
    return SendResult::Sent;
}

bool BridgeSession::beginBatch(std::uint64_t batch, const std::vector<std::uint64_t>& ids,
                               Tick deadline) {
    return sendData(protocol::V2Message{protocol::SyncBegin{{sessionId_, nextSeq_, batch}, ids}}, deadline) == SendResult::Sent;
}

bool BridgeSession::endBatch(std::uint64_t batch, Tick deadline) {
    return sendData(protocol::V2Message{protocol::SyncEnd{{sessionId_, nextSeq_, batch}}}, deadline) == SendResult::Sent;
}

SendResult BridgeSession::sendEvent(state::StateEvent event, std::optional<std::uint64_t> batch,
                                    Tick deadline, const BetweenChunks& betweenChunks) {
    using Kind = state::StateEvent::Kind;
    protocol::ConnectionHeader header{sessionId_, event.connectionId, event.voiceSessionId,
                                      event.revision, nextSeq_, batch};
    if (event.kind == Kind::Removed) {
        return sendData(protocol::V2Message{protocol::ConnectionFrame{header, protocol::ConnectionRemoved{}}}, deadline);
    }
    if (event.kind == Kind::Delta && event.delta) {
        return sendData(protocol::V2Message{protocol::ConnectionFrame{header, std::move(*event.delta)}}, deadline);
    }
    if (event.kind == Kind::Hints) {
        return sendHints(header, event, deadline) ? SendResult::Sent : SendResult::Failed;
    }
    return sendSnapshot(header, event, deadline, betweenChunks);
}

bool BridgeSession::sendHints(protocol::ConnectionHeader& header, const state::StateEvent& event,
                              Tick deadline) {
    header.seq = nextSeq_;
    if (sendData(protocol::V2Message{protocol::ConnectionFrame{header, protocol::ConnectionMic{event.mic}}},
                 deadline) != SendResult::Sent) {
        return false;
    }
    header.seq = nextSeq_;
    return sendData(protocol::V2Message{protocol::ConnectionFrame{header, protocol::ConnectionFocus{event.current}}},
                    deadline) == SendResult::Sent;
}

SendResult BridgeSession::sendSnapshot(protocol::ConnectionHeader& header, const state::StateEvent& event,
                                 Tick deadline, const BetweenChunks& betweenChunks) {
    const auto invalidate = [&](protocol::InvalidationReason reason) {
        return sendData(protocol::V2Message{protocol::ConnectionFrame{header, protocol::ConnectionInvalidated{reason}}},
                        deadline) == SendResult::Sent ? SendResult::Invalidated : SendResult::Failed;
    };
    if (!event.snapshot || event.snapshot->syncState != protocol::SyncState::Ready) {
        return invalidate(event.reason);
    }
    const auto payload = protocol::encodeSnapshotPayload(*event.snapshot, header.revision, true);
    if (payload.size() > protocol::kMaxSnapshotBytes) {
        return invalidate(protocol::InvalidationReason::ResourceLimit);
    }
    std::string line;
    protocol::ProtocolError error{};
    if (protocol::encodeV2SnapshotLine(header, payload, line, error)) {
        if (writeDataLine(line, deadline) != SendResult::Sent) {
            return SendResult::Failed;
        }
        return sendHints(header, event, deadline) ? SendResult::Sent : SendResult::Failed;
    }
    if (error != protocol::ProtocolError::FrameTooLarge || !protocol::isValidUtf8(payload)) {
        return invalidate(protocol::InvalidationReason::CaptureFailed);
    }

    auto fragments = protocol::ConnectionFrame{header, protocol::ChunkData{}};
    auto& chunk = std::get<protocol::ChunkData>(fragments.data);
    fragments.header.seq = (std::numeric_limits<std::uint64_t>::max)();
    chunk.totalChunks = protocol::kMaxSnapshotChunks;
    chunk.chunkIndex = chunk.totalChunks - 1;
    chunk.data = "x";
    std::string reserved;
    if (!protocol::encodeBridgeFrame(protocol::V2Message{fragments}, reserved, error)) {
        return SendResult::Failed;
    }
    const auto parts = splitPayload(payload, protocol::kMaxFrameBytes - reserved.size() + 1);
    if (parts.empty() || parts.size() > protocol::kMaxSnapshotChunks) {
        return invalidate(protocol::InvalidationReason::ResourceLimit);
    }

    const auto fragmentDeadline = (std::min)(deadline, std::chrono::steady_clock::now() + std::chrono::seconds(5));
    chunk.totalChunks = static_cast<std::uint32_t>(parts.size());
    chunk.chunkIndex = 0;
    for (const auto part : parts) {
        if (!betweenChunks(fragmentDeadline) || std::chrono::steady_clock::now() >= fragmentDeadline) {
            return SendResult::Failed;
        }
        fragments.header.seq = nextSeq_;
        chunk.data.assign(part);
        if (sendData(protocol::V2Message{fragments}, fragmentDeadline) != SendResult::Sent) {
            return SendResult::Failed;
        }
        ++chunk.chunkIndex;
    }
    return sendHints(header, event, deadline) ? SendResult::Sent : SendResult::Failed;
}

}  // namespace ts_overlay::bridge
