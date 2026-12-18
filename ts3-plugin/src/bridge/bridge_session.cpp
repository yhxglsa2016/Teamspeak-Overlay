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

bool BridgeSession::receiveOnce(std::vector<protocol::Message>& messages) {
    std::array<std::uint8_t, 8192> buffer;
    const auto count = socket_.tryRead(buffer.data(), static_cast<int>(buffer.size()));
    protocol::ProtocolError error{};
    return count >= 0 && (count == 0 ||
        decoder_.feed(buffer.data(), static_cast<std::size_t>(count), messages, error));
}

std::optional<protocol::Message> BridgeSession::receive(Tick deadline) {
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

bool BridgeSession::poll(std::vector<protocol::Message>& messages) {
    if (!pending_.empty()) {
        messages.swap(pending_);
        return true;
    }
    return receiveOnce(messages);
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

    const auto response = receive(deadline);
    const auto* challenge = response ? std::get_if<protocol::Challenge>(&*response) : nullptr;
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

    auto result = receive(deadline);
    auto* ok = result ? std::get_if<protocol::AuthOk>(&*result) : nullptr;
    if (!ok) {
        return false;
    }
    sessionId_ = std::move(ok->bridgeSessionId);
    return true;
}

bool BridgeSession::sendFrame(std::string frame, Tick deadline) {
    if (frame.size() > protocol::kMaxFrameBytes) {
        return false;
    }
    frame.push_back('\n');
    return socket_.sendAll(frame, deadline);
}

bool BridgeSession::send(const protocol::Message& message, Tick deadline) {
    return sendFrame(protocol::encodeMessage(message), deadline);
}

bool BridgeSession::sendData(std::string frame, Tick deadline) {
    if (nextSeq_ == 0 || !sendFrame(std::move(frame), deadline)) {
        return false;
    }
    ++nextSeq_;
    return true;
}

bool BridgeSession::sendEvent(state::StateEvent event, Tick deadline) {
    protocol::DataFrameHeader header{sessionId_, event.voiceSessionId, nextSeq_};
    if (event.kind == state::StateEvent::Kind::Snapshot && event.snapshot) {
        return sendSnapshot({std::move(header), std::move(*event.snapshot)}, deadline);
    }
    if (event.kind == state::StateEvent::Kind::Delta && event.delta) {
        return sendData(protocol::encodeMessage(
            protocol::DeltaFrame{std::move(header), std::move(*event.delta)}), deadline);
    }
    return false;
}

bool BridgeSession::sendSnapshot(protocol::SnapshotFrame snapshot, Tick deadline) {
    protocol::Message message(std::move(snapshot));
    auto frame = protocol::encodeMessage(message);
    if (frame.size() <= protocol::kMaxFrameBytes) {
        return sendData(std::move(frame), deadline);
    }
    const auto& full = std::get<protocol::SnapshotFrame>(message);
    const auto payload = protocol::encodeSnapshotPayload(full.payload);
    if (payload.size() > protocol::kMaxSnapshotBytes || !protocol::isValidUtf8(payload)) {
        return false;
    }

    // Reserve room for the widest possible numeric fields and for the actual session identifiers.
    protocol::SnapshotChunk chunk{full.header, protocol::kMaxSnapshotChunks - 1,
                                  protocol::kMaxSnapshotChunks, {}};
    chunk.header.seq = (std::numeric_limits<std::uint64_t>::max)();
    const auto overhead = protocol::encodeMessage(chunk).size();
    const auto parts = splitPayload(payload, protocol::kMaxFrameBytes - overhead);
    if (parts.empty() || parts.size() > protocol::kMaxSnapshotChunks) {
        return false;
    }
    chunk.totalChunks = static_cast<std::uint32_t>(parts.size());
    chunk.chunkIndex = 0;
    for (const auto part : parts) {
        chunk.header.seq = nextSeq_;
        chunk.data.assign(part.data(), part.size());
        if (!sendData(protocol::encodeMessage(chunk), deadline)) {
            return false;
        }
        ++chunk.chunkIndex;
    }
    return true;
}

}  // namespace ts_overlay::bridge
