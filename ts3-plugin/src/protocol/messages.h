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
    UnsupportedCapabilities,
    InvalidHandshake,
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
    std::optional<std::string> avatarCacheHint;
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
    std::optional<std::optional<std::string>> avatarCacheHint;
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
std::string encodeSnapshotPayload(const SnapshotPayload& payload,
                                  std::optional<std::uint64_t> revision = {}, bool withAvatar = false);
bool parseSnapshotPayloadText(const std::string& text, SnapshotPayload& out);


inline constexpr std::uint64_t kProtocolVersionV2 = 2;
inline constexpr std::size_t kMaxWireBytes = kMaxFrameBytes + 1U;

enum class Version : std::uint64_t { V1 = kProtocolVersion, V2 = kProtocolVersionV2 };
enum class InvalidationReason { Syncing, CaptureFailed, ResourceLimit };
enum class MicEvidence { High, Medium, None };
enum class ScopedReason { ServerRequest, InvalidSnapshot, ChunkTimeout, BaseMismatch };

struct BatchHeader {
    std::string bridgeSessionId;
    std::uint64_t seq = 0;
    std::uint64_t batchId = 0;
};

struct SyncBegin {
    BatchHeader header;
    std::vector<std::uint64_t> connectionIds;
};

struct SyncEnd {
    BatchHeader header;
};

struct ConnectionHeader {
    std::string bridgeSessionId;
    std::uint64_t connectionId = 0;
    std::uint64_t voiceSessionId = 0;
    std::uint64_t revision = 0;
    std::uint64_t seq = 0;
    std::optional<std::uint64_t> batchId;
};

struct ChunkData {
    std::uint32_t chunkIndex = 0;
    std::uint32_t totalChunks = 0;
    std::string data;
};

struct ConnectionRemoved {};
struct ConnectionInvalidated { InvalidationReason reason; };
struct ConnectionMic { MicEvidence evidence; };
struct ConnectionFocus { bool current; };

using ConnectionData = std::variant<SnapshotPayload, ChunkData, DeltaPayload, ConnectionRemoved,
                                    ConnectionInvalidated, ConnectionMic, ConnectionFocus>;

struct ConnectionFrame {
    ConnectionHeader header;
    ConnectionData data;
};

struct ResyncAll {};
struct ResyncConnection {
    std::uint64_t connectionId = 0;
    ScopedReason reason = ScopedReason::ServerRequest;
};

struct ScopedResync {
    std::string bridgeSessionId;
    std::variant<ResyncAll, ResyncConnection> scope;
};

struct UnsupportedCapabilities {
    std::optional<std::string> message;
};

// The common Message alternative accepts only Hello, Challenge, Auth, AuthOk,
// AuthErr, Ping and Pong. The mandatory capability list is implicit.
using V2Message = std::variant<Message, UnsupportedCapabilities, SyncBegin, SyncEnd,
                               ConnectionFrame, ScopedResync>;
using BridgeFrame = std::variant<Message, V2Message>;

enum class ConnectionKind { Snapshot, SnapshotChunk, Delta, Removed, Invalidated, Mic, Focus };

struct InvalidConnectionData {
    ConnectionHeader header;
    ConnectionKind kind;
    ProtocolError error;
};

using ReceivedFrame = std::variant<BridgeFrame, InvalidConnectionData>;

Version protocolVersion(const BridgeFrame& frame);
bool decodeReceived(const std::string& line, std::optional<Version> expected,
                    ReceivedFrame& out, ProtocolError& error);
bool decodeBridgeFrame(const std::string& line, std::optional<Version> expected,
                       BridgeFrame& out, ProtocolError& error);
bool encodeBridgeFrame(const BridgeFrame& frame, std::string& line, ProtocolError& error);
bool encodeBridgeLine(const BridgeFrame& frame, std::string& line, ProtocolError& error);
struct DeltaTextSizes {
    std::size_t patchNickname = 0;
    std::size_t memberNickname = 0;
    std::size_t reason = 0;
    std::size_t memberAvatar = 0;
    std::size_t patchAvatar = 0;
};
DeltaTextSizes measureDeltaText(const DeltaPayload& payload);
std::size_t deltaJsonBytes(std::size_t sessionLength, std::uint64_t connectionId,
                           std::uint64_t voiceSessionId, std::uint64_t revision,
                           const DeltaPayload& payload,
                           std::optional<DeltaTextSizes> textSizes = {});
bool encodeV2SnapshotLine(const ConnectionHeader& header, const std::string& payload,
                          std::string& line, ProtocolError& error);
bool parseV2SnapshotPayloadText(const std::string& text, SnapshotPayload& out);

struct Negotiated {
    Version protocolVersion = Version::V1;
    std::string pluginVersion;
    std::string bridgeSessionId;
};

// Observe sent and received handshake frames in wire order. The token is
// borrowed for proof checks and is never retained. Any error is terminal.
class Negotiation {
public:
    static Negotiation server();
    static Negotiation v2Plugin();

    std::optional<Version> version() const;
    bool observeLine(const std::string& line, const std::vector<std::uint8_t>& token,
                     std::optional<Negotiated>& result, ProtocolError& error);
    // The frame must have been successfully decoded or encoded.
    bool observe(const BridgeFrame& frame, const std::vector<std::uint8_t>& token,
                 std::optional<Negotiated>& result, ProtocolError& error);

private:
    enum class Step { Hello, Challenge, Auth, AuthOk, Established, Failed };

    explicit Negotiation(std::optional<Version> version);

    std::optional<Version> version_;
    Step step_ = Step::Hello;
    Hello hello_;
    std::string serverNonce_;
};

}  // namespace ts_overlay::protocol
