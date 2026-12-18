#pragma once

#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <variant>
#include <vector>

namespace ts_overlay::protocol {

inline constexpr std::uint64_t kProtocolVersion = 1;
inline constexpr std::size_t kMaxFrameBytes = 65536;
inline constexpr std::size_t kMaxSnapshotBytes = 524288;
inline constexpr std::uint32_t kMaxSnapshotChunks = 1024;

enum class ProtocolError {
    InvalidUtf8,
    FrameTooLarge,
    IncompleteFrame,
    DecoderFailed,
    MalformedJson,
    NotObject,
    MissingField,
    InvalidField,
    UnsupportedVersion,
    UnknownType,
    ChunkMetadataMismatch,
    ChunkOutOfOrder,
    MissingChunk,
    IncompleteSnapshot,
    InvalidSnapshot,
    SnapshotTooLarge,
};

const char* errorCode(ProtocolError error);

enum class TalkStatus {
    Silent,
    Talking,
    Whispering,
};

enum class SyncState {
    Syncing,
    Ready,
    Invalidated,
};

enum class AuthErrorCode {
    UnsupportedVersion,
    BadHello,
    ProofMismatch,
    Unauthenticated,
    Timeout,
    Busy,
};

enum class ResyncReason {
    SeqGap,
    ServerRequest,
};

enum class DeltaKind {
    Talk,
    MemberUpdate,
    MemberJoined,
    MemberLeft,
};

struct Hello {
    std::string pluginVersion;
    std::uint32_t ts3ApiVersion = 0;
    std::string clientNonce;
    std::uint64_t tsMs = 0;
};

struct Challenge {
    std::string serverNonce;
    std::string serverProof;
};

struct Auth {
    std::string clientProof;
};

struct AuthOk {
    std::string bridgeSessionId;
};

struct AuthErr {
    AuthErrorCode code = AuthErrorCode::BadHello;
    std::optional<std::string> message;
};

struct Ping {
    std::uint64_t tsMs = 0;
};

struct Pong {
    std::uint64_t tsMs = 0;
};

struct DataFrameHeader {
    std::string bridgeSessionId;
    std::uint64_t voiceSessionId = 0;
    std::uint64_t seq = 0;
};

struct SnapshotMember {
    std::uint64_t clientId = 0;
    std::string nickname;
    bool isSelf = false;
    TalkStatus talkStatus = TalkStatus::Silent;
    bool inputMuted = false;
    bool outputMuted = false;
    bool inputHardwareDisabled = false;
    bool away = false;
    bool isRecording = false;
    bool prioritySpeaker = false;
    std::optional<std::uint64_t> talkStartedAtMs;
    std::optional<std::uint64_t> lastTalkEndedAtMs;
};

struct SnapshotPayload {
    std::uint64_t connectionId = 0;
    std::uint64_t selfClientId = 0;
    SyncState syncState = SyncState::Invalidated;
    std::uint64_t revision = 0;
    std::optional<std::string> serverName;
    std::uint64_t channelId = 0;
    std::optional<std::string> channelName;
    std::uint64_t updatedAtMs = 0;
    std::vector<SnapshotMember> members;
};

struct SnapshotFrame {
    DataFrameHeader header;
    SnapshotPayload payload;
};

struct SnapshotChunk {
    DataFrameHeader header;
    std::uint32_t chunkIndex = 0;
    std::uint32_t totalChunks = 0;
    std::string data;
};

struct MemberPatch {
    std::optional<std::string> nickname;
    std::optional<TalkStatus> talkStatus;
    std::optional<bool> inputMuted;
    std::optional<bool> outputMuted;
    std::optional<bool> inputHardwareDisabled;
    std::optional<bool> away;
    std::optional<bool> isRecording;
    std::optional<bool> prioritySpeaker;
    std::optional<std::optional<std::uint64_t>> talkStartedAtMs;
    std::optional<std::optional<std::uint64_t>> lastTalkEndedAtMs;
};

struct DeltaPayload {
    DeltaKind kind = DeltaKind::Talk;
    std::uint64_t clientId = 0;
    std::uint64_t timestampMs = 0;
    std::optional<TalkStatus> talkStatus;
    std::optional<MemberPatch> properties;
    std::optional<SnapshotMember> member;
    std::optional<std::string> reason;
};

struct DeltaFrame {
    DataFrameHeader header;
    DeltaPayload payload;
};

struct ResyncReq {
    std::string bridgeSessionId;
    ResyncReason reason = ResyncReason::SeqGap;
};

using Message = std::variant<Hello,
                             Challenge,
                             Auth,
                             AuthOk,
                             AuthErr,
                             Ping,
                             Pong,
                             SnapshotFrame,
                             SnapshotChunk,
                             DeltaFrame,
                             ResyncReq>;

bool decodeMessage(const std::string& line, Message& out, ProtocolError& error);
std::string encodeMessage(const Message& message);
std::string encodeSnapshotPayload(const SnapshotPayload& payload);
bool parseSnapshotPayloadText(const std::string& text, SnapshotPayload& out);

}  // namespace ts_overlay::protocol
