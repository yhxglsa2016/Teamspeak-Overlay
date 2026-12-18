#include "messages.h"

#include "json.h"

#include <limits>
#include <type_traits>

namespace ts_overlay::protocol {

namespace {

const char* talkStatusText(TalkStatus value) {
    switch (value) {
        case TalkStatus::Silent:
            return "silent";
        case TalkStatus::Talking:
            return "talking";
        case TalkStatus::Whispering:
            return "whispering";
    }
    return "silent";
}

bool parseTalkStatus(const std::string& text, TalkStatus& out) {
    if (text == "silent") {
        out = TalkStatus::Silent;
        return true;
    }
    if (text == "talking") {
        out = TalkStatus::Talking;
        return true;
    }
    if (text == "whispering") {
        out = TalkStatus::Whispering;
        return true;
    }
    return false;
}

const char* syncStateText(SyncState value) {
    switch (value) {
        case SyncState::Syncing:
            return "syncing";
        case SyncState::Ready:
            return "ready";
        case SyncState::Invalidated:
            return "invalidated";
    }
    return "invalidated";
}

bool parseSyncState(const std::string& text, SyncState& out) {
    if (text == "syncing") {
        out = SyncState::Syncing;
        return true;
    }
    if (text == "ready") {
        out = SyncState::Ready;
        return true;
    }
    if (text == "invalidated") {
        out = SyncState::Invalidated;
        return true;
    }
    return false;
}

const char* authErrorCodeText(AuthErrorCode value) {
    switch (value) {
        case AuthErrorCode::UnsupportedVersion:
            return "unsupported_version";
        case AuthErrorCode::BadHello:
            return "bad_hello";
        case AuthErrorCode::ProofMismatch:
            return "proof_mismatch";
        case AuthErrorCode::Unauthenticated:
            return "unauthenticated";
        case AuthErrorCode::Timeout:
            return "timeout";
        case AuthErrorCode::Busy:
            return "busy";
    }
    return "bad_hello";
}

bool parseAuthErrorCode(const std::string& text, AuthErrorCode& out) {
    if (text == "unsupported_version") {
        out = AuthErrorCode::UnsupportedVersion;
        return true;
    }
    if (text == "bad_hello") {
        out = AuthErrorCode::BadHello;
        return true;
    }
    if (text == "proof_mismatch") {
        out = AuthErrorCode::ProofMismatch;
        return true;
    }
    if (text == "unauthenticated") {
        out = AuthErrorCode::Unauthenticated;
        return true;
    }
    if (text == "timeout") {
        out = AuthErrorCode::Timeout;
        return true;
    }
    if (text == "busy") {
        out = AuthErrorCode::Busy;
        return true;
    }
    return false;
}

const char* resyncReasonText(ResyncReason value) {
    switch (value) {
        case ResyncReason::SeqGap:
            return "seq_gap";
        case ResyncReason::ServerRequest:
            return "server_request";
    }
    return "seq_gap";
}

bool parseResyncReason(const std::string& text, ResyncReason& out) {
    if (text == "seq_gap") {
        out = ResyncReason::SeqGap;
        return true;
    }
    if (text == "server_request") {
        out = ResyncReason::ServerRequest;
        return true;
    }
    return false;
}

const char* deltaKindText(DeltaKind value) {
    switch (value) {
        case DeltaKind::Talk:
            return "talk";
        case DeltaKind::MemberUpdate:
            return "member_update";
        case DeltaKind::MemberJoined:
            return "member_joined";
        case DeltaKind::MemberLeft:
            return "member_left";
    }
    return "talk";
}

bool parseDeltaKind(const std::string& text, DeltaKind& out) {
    if (text == "talk") {
        out = DeltaKind::Talk;
        return true;
    }
    if (text == "member_update") {
        out = DeltaKind::MemberUpdate;
        return true;
    }
    if (text == "member_joined") {
        out = DeltaKind::MemberJoined;
        return true;
    }
    if (text == "member_left") {
        out = DeltaKind::MemberLeft;
        return true;
    }
    return false;
}

bool readString(const JsonValue& object, const char* name, std::string& out,
                ProtocolError& error) {
    const JsonValue* value = object.find(name);
    if (value == nullptr) {
        error = ProtocolError::MissingField;
        return false;
    }
    if (value->type != JsonType::String) {
        error = ProtocolError::InvalidField;
        return false;
    }
    out = value->text;
    return true;
}

bool readU64(const JsonValue& object, const char* name, std::uint64_t& out,
             ProtocolError& error) {
    const JsonValue* value = object.find(name);
    if (value == nullptr) {
        error = ProtocolError::MissingField;
        return false;
    }
    if (value->type != JsonType::Number || !parseU64Number(value->text, out)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    return true;
}

bool readU32(const JsonValue& object, const char* name, std::uint32_t& out,
             ProtocolError& error) {
    std::uint64_t wide = 0;
    if (!readU64(object, name, wide, error)) {
        return false;
    }
    if (wide > std::numeric_limits<std::uint32_t>::max()) {
        error = ProtocolError::InvalidField;
        return false;
    }
    out = static_cast<std::uint32_t>(wide);
    return true;
}

bool readBool(const JsonValue& object, const char* name, bool& out, ProtocolError& error) {
    const JsonValue* value = object.find(name);
    if (value == nullptr) {
        error = ProtocolError::MissingField;
        return false;
    }
    if (value->type != JsonType::Bool) {
        error = ProtocolError::InvalidField;
        return false;
    }
    out = value->boolean;
    return true;
}

bool readRequiredNullableU64(const JsonValue& object, const char* name,
                             std::optional<std::uint64_t>& out, ProtocolError& error) {
    const JsonValue* value = object.find(name);
    if (value == nullptr) {
        error = ProtocolError::MissingField;
        return false;
    }
    if (value->type == JsonType::Null) {
        out.reset();
        return true;
    }
    if (value->type != JsonType::Number) {
        error = ProtocolError::InvalidField;
        return false;
    }
    std::uint64_t parsed = 0;
    if (!parseU64Number(value->text, parsed)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    out = parsed;
    return true;
}

bool readRequiredNullableString(const JsonValue& object, const char* name,
                                std::optional<std::string>& out, ProtocolError& error) {
    const JsonValue* value = object.find(name);
    if (value == nullptr) {
        error = ProtocolError::MissingField;
        return false;
    }
    if (value->type == JsonType::Null) {
        out.reset();
        return true;
    }
    if (value->type != JsonType::String) {
        error = ProtocolError::InvalidField;
        return false;
    }
    out = value->text;
    return true;
}

bool readOptionalString(const JsonValue& object, const char* name,
                        std::optional<std::string>& out, ProtocolError& error) {
    const JsonValue* value = object.find(name);
    if (value == nullptr) {
        out.reset();
        return true;
    }
    if (value->type != JsonType::String) {
        error = ProtocolError::InvalidField;
        return false;
    }
    out = value->text;
    return true;
}

bool readObject(const JsonValue& object, const char* name, const JsonValue*& out,
                ProtocolError& error) {
    out = object.find(name);
    if (out == nullptr) {
        error = ProtocolError::MissingField;
        return false;
    }
    if (out->type != JsonType::Object) {
        error = ProtocolError::InvalidField;
        return false;
    }
    return true;
}

bool decimalId(const std::string& text, std::uint64_t& out) {
    return parseU64Number(text, out);
}

bool validateLowerHex(const std::string& value, std::size_t expectedLength) {
    if (value.size() != expectedLength) {
        return false;
    }
    for (char ch : value) {
        if (!((ch >= '0' && ch <= '9') || (ch >= 'a' && ch <= 'f'))) {
            return false;
        }
    }
    return true;
}

bool validateBridgeSessionId(const std::string& value) {
    if (value.empty() || value.size() > 64U) {
        return false;
    }
    for (char ch : value) {
        const bool valid = (ch >= '0' && ch <= '9') || (ch >= 'A' && ch <= 'Z') ||
                           (ch >= 'a' && ch <= 'z') || ch == '-' || ch == '_';
        if (!valid) {
            return false;
        }
    }
    return true;
}

bool validatePluginVersion(const std::string& value) {
    if (value.empty() || value.size() > 64U) {
        return false;
    }
    for (char ch : value) {
        const unsigned char byte = static_cast<unsigned char>(ch);
        if (byte < 0x21U || byte > 0x7EU) {
            return false;
        }
    }
    return true;
}

bool validateTextLength(const std::string& value) {
    return utf8CodepointCount(value) <= 128U;
}

bool decodeHeader(const JsonValue& object, DataFrameHeader& out, ProtocolError& error) {
    if (!readString(object, "bridgeSessionId", out.bridgeSessionId, error)) {
        return false;
    }
    if (!validateBridgeSessionId(out.bridgeSessionId)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    std::string voiceSession;
    if (!readString(object, "voiceSessionId", voiceSession, error)) {
        return false;
    }
    if (!decimalId(voiceSession, out.voiceSessionId)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    if (!readU64(object, "seq", out.seq, error)) {
        return false;
    }
    if (out.seq == 0U) {
        error = ProtocolError::InvalidField;
        return false;
    }
    return true;
}

bool decodeSnapshotMember(const JsonValue& value, SnapshotMember& out, ProtocolError& error) {
    if (value.type != JsonType::Object) {
        error = ProtocolError::InvalidField;
        return false;
    }
    std::string clientIdText;
    std::string talkStatusRaw;
    if (!readString(value, "talkStatus", talkStatusRaw, error)) {
        return false;
    }
    if (!parseTalkStatus(talkStatusRaw, out.talkStatus)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    if (!readString(value, "clientId", clientIdText, error)) {
        return false;
    }
    if (!decimalId(clientIdText, out.clientId)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    if (!readString(value, "nickname", out.nickname, error) ||
        !readBool(value, "isSelf", out.isSelf, error) ||
        !readBool(value, "inputMuted", out.inputMuted, error) ||
        !readBool(value, "outputMuted", out.outputMuted, error) ||
        !readBool(value, "inputHardwareDisabled", out.inputHardwareDisabled, error) ||
        !readBool(value, "away", out.away, error) ||
        !readBool(value, "isRecording", out.isRecording, error) ||
        !readBool(value, "prioritySpeaker", out.prioritySpeaker, error) ||
        !readRequiredNullableU64(value, "talkStartedAtMs", out.talkStartedAtMs, error) ||
        !readRequiredNullableU64(value, "lastTalkEndedAtMs", out.lastTalkEndedAtMs, error)) {
        return false;
    }
    return true;
}

bool decodeSnapshotPayloadObject(const JsonValue& object, SnapshotPayload& out,
                                 ProtocolError& error) {
    if (object.type != JsonType::Object) {
        error = ProtocolError::InvalidField;
        return false;
    }
    std::string connectionIdText;
    if (!readString(object, "connectionId", connectionIdText, error)) {
        return false;
    }
    if (!decimalId(connectionIdText, out.connectionId)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    std::string selfClientIdText;
    if (!readString(object, "selfClientId", selfClientIdText, error)) {
        return false;
    }
    if (!decimalId(selfClientIdText, out.selfClientId)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    std::string syncStateRaw;
    if (!readString(object, "syncState", syncStateRaw, error)) {
        return false;
    }
    if (!parseSyncState(syncStateRaw, out.syncState)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    if (!readU64(object, "revision", out.revision, error) ||
        !readRequiredNullableString(object, "serverName", out.serverName, error)) {
        return false;
    }
    std::string channelIdText;
    if (!readString(object, "channelId", channelIdText, error)) {
        return false;
    }
    if (!decimalId(channelIdText, out.channelId)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    if (!readRequiredNullableString(object, "channelName", out.channelName, error) ||
        !readU64(object, "updatedAtMs", out.updatedAtMs, error)) {
        return false;
    }
    const JsonValue* membersValue = object.find("members");
    if (membersValue == nullptr) {
        error = ProtocolError::MissingField;
        return false;
    }
    if (membersValue->type != JsonType::Array) {
        error = ProtocolError::InvalidField;
        return false;
    }
    out.members.clear();
    out.members.reserve(membersValue->array.size());
    for (const JsonValue& memberValue : membersValue->array) {
        SnapshotMember member;
        if (!decodeSnapshotMember(memberValue, member, error)) {
            return false;
        }
        out.members.push_back(std::move(member));
    }
    return true;
}

bool decodeMemberPatch(const JsonValue& object, MemberPatch& out, ProtocolError& error) {
    if (object.type != JsonType::Object) {
        error = ProtocolError::InvalidField;
        return false;
    }
    auto readOptionalBool = [&object, &error](const char* name,
                                              std::optional<bool>& slot) -> bool {
        const JsonValue* value = object.find(name);
        if (value == nullptr) {
            return true;
        }
        if (value->type != JsonType::Bool) {
            error = ProtocolError::InvalidField;
            return false;
        }
        slot = value->boolean;
        return true;
    };
    auto readOptionalTimestamp = [&object, &error](
                                     const char* name,
                                     std::optional<std::optional<std::uint64_t>>& slot)
        -> bool {
        const JsonValue* value = object.find(name);
        if (value == nullptr) {
            return true;
        }
        if (value->type == JsonType::Null) {
            slot = std::optional<std::uint64_t>();
            return true;
        }
        if (value->type != JsonType::Number) {
            error = ProtocolError::InvalidField;
            return false;
        }
        std::uint64_t parsed = 0;
        if (!parseU64Number(value->text, parsed)) {
            error = ProtocolError::InvalidField;
            return false;
        }
        slot = parsed;
        return true;
    };

    const JsonValue* nickname = object.find("nickname");
    if (nickname != nullptr) {
        if (nickname->type != JsonType::String) {
            error = ProtocolError::InvalidField;
            return false;
        }
        out.nickname = nickname->text;
    }
    const JsonValue* talkStatus = object.find("talkStatus");
    if (talkStatus != nullptr) {
        if (talkStatus->type != JsonType::String) {
            error = ProtocolError::InvalidField;
            return false;
        }
        TalkStatus parsed = TalkStatus::Silent;
        if (!parseTalkStatus(talkStatus->text, parsed)) {
            error = ProtocolError::InvalidField;
            return false;
        }
        out.talkStatus = parsed;
    }
    if (!readOptionalBool("inputMuted", out.inputMuted) ||
        !readOptionalBool("outputMuted", out.outputMuted) ||
        !readOptionalBool("inputHardwareDisabled", out.inputHardwareDisabled) ||
        !readOptionalBool("away", out.away) || !readOptionalBool("isRecording", out.isRecording) ||
        !readOptionalBool("prioritySpeaker", out.prioritySpeaker) ||
        !readOptionalTimestamp("talkStartedAtMs", out.talkStartedAtMs) ||
        !readOptionalTimestamp("lastTalkEndedAtMs", out.lastTalkEndedAtMs)) {
        return false;
    }
    return true;
}

bool decodeDeltaPayload(const JsonValue& value, DeltaPayload& out, ProtocolError& error) {
    if (value.type != JsonType::Object) {
        error = ProtocolError::InvalidField;
        return false;
    }
    std::string kindRaw;
    if (!readString(value, "kind", kindRaw, error)) {
        return false;
    }
    if (!parseDeltaKind(kindRaw, out.kind)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    std::string clientIdText;
    if (!readString(value, "clientId", clientIdText, error)) {
        return false;
    }
    if (!decimalId(clientIdText, out.clientId)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    if (!readU64(value, "timestampMs", out.timestampMs, error)) {
        return false;
    }

    if (const JsonValue* talk = value.find("talkStatus")) {
        if (talk->type != JsonType::String) {
            error = ProtocolError::InvalidField;
            return false;
        }
        TalkStatus parsed = TalkStatus::Silent;
        if (!parseTalkStatus(talk->text, parsed)) {
            error = ProtocolError::InvalidField;
            return false;
        }
        out.talkStatus = parsed;
    }
    if (const JsonValue* properties = value.find("properties")) {
        if (properties->type != JsonType::Object) {
            error = ProtocolError::InvalidField;
            return false;
        }
        MemberPatch patch;
        if (!decodeMemberPatch(*properties, patch, error)) {
            return false;
        }
        out.properties = std::move(patch);
    }
    if (const JsonValue* member = value.find("member")) {
        SnapshotMember parsed;
        if (!decodeSnapshotMember(*member, parsed, error)) {
            return false;
        }
        out.member = std::move(parsed);
    }
    if (!readOptionalString(value, "reason", out.reason, error)) {
        return false;
    }
    if (out.reason && !validateTextLength(*out.reason)) {
        error = ProtocolError::InvalidField;
        return false;
    }

    if (out.kind == DeltaKind::Talk && !out.talkStatus) {
        error = ProtocolError::MissingField;
        return false;
    }
    if (out.kind == DeltaKind::MemberUpdate && !out.properties) {
        error = ProtocolError::MissingField;
        return false;
    }
    if (out.kind == DeltaKind::MemberJoined && !out.member) {
        error = ProtocolError::MissingField;
        return false;
    }
    return true;
}

void appendU64(std::string& out, std::uint64_t value) {
    out += std::to_string(value);
}

void appendNullableU64(std::string& out, const std::optional<std::uint64_t>& value) {
    if (value) {
        appendU64(out, *value);
    } else {
        out += "null";
    }
}

void appendSnapshotMember(std::string& out, const SnapshotMember& member) {
    out += "{\"clientId\":\"";
    appendU64(out, member.clientId);
    out += "\",\"nickname\":";
    appendJsonString(out, member.nickname);
    out += ",\"isSelf\":";
    out += member.isSelf ? "true" : "false";
    out += ",\"talkStatus\":\"";
    out += talkStatusText(member.talkStatus);
    out += "\",\"inputMuted\":";
    out += member.inputMuted ? "true" : "false";
    out += ",\"outputMuted\":";
    out += member.outputMuted ? "true" : "false";
    out += ",\"inputHardwareDisabled\":";
    out += member.inputHardwareDisabled ? "true" : "false";
    out += ",\"away\":";
    out += member.away ? "true" : "false";
    out += ",\"isRecording\":";
    out += member.isRecording ? "true" : "false";
    out += ",\"prioritySpeaker\":";
    out += member.prioritySpeaker ? "true" : "false";
    out += ",\"talkStartedAtMs\":";
    appendNullableU64(out, member.talkStartedAtMs);
    out += ",\"lastTalkEndedAtMs\":";
    appendNullableU64(out, member.lastTalkEndedAtMs);
    out += "}";
}

void appendMemberPatch(std::string& out, const MemberPatch& patch) {
    out += "{";
    bool needsComma = false;
    auto separator = [&out, &needsComma]() {
        if (needsComma) {
            out += ",";
        }
        needsComma = true;
    };
    if (patch.nickname) {
        separator();
        out += "\"nickname\":";
        appendJsonString(out, *patch.nickname);
    }
    if (patch.talkStatus) {
        separator();
        out += "\"talkStatus\":\"";
        out += talkStatusText(*patch.talkStatus);
        out += "\"";
    }
    auto appendBool = [&separator, &out](const char* name, const std::optional<bool>& value) {
        if (value) {
            separator();
            out += "\"";
            out += name;
            out += "\":";
            out += *value ? "true" : "false";
        }
    };
    appendBool("inputMuted", patch.inputMuted);
    appendBool("outputMuted", patch.outputMuted);
    appendBool("inputHardwareDisabled", patch.inputHardwareDisabled);
    appendBool("away", patch.away);
    appendBool("isRecording", patch.isRecording);
    appendBool("prioritySpeaker", patch.prioritySpeaker);
    auto appendTimestamp =
        [&separator, &out](const char* name,
                           const std::optional<std::optional<std::uint64_t>>& value) {
            if (value) {
                separator();
                out += "\"";
                out += name;
                out += "\":";
                appendNullableU64(out, *value);
            }
        };
    appendTimestamp("talkStartedAtMs", patch.talkStartedAtMs);
    appendTimestamp("lastTalkEndedAtMs", patch.lastTalkEndedAtMs);
    out += "}";
}

void appendHeader(std::string& out, const char* kind, const DataFrameHeader& header) {
    out += "{\"v\":";
    appendU64(out, kProtocolVersion);
    out += ",\"type\":\"";
    out += kind;
    out += "\",\"bridgeSessionId\":";
    appendJsonString(out, header.bridgeSessionId);
    out += ",\"voiceSessionId\":\"";
    appendU64(out, header.voiceSessionId);
    out += "\",\"seq\":";
    appendU64(out, header.seq);
}

void encodeDeltaPayloadInto(std::string& out, const DeltaPayload& payload) {
    out += "{\"kind\":\"";
    out += deltaKindText(payload.kind);
    out += "\",\"clientId\":\"";
    appendU64(out, payload.clientId);
    out += "\",\"timestampMs\":";
    appendU64(out, payload.timestampMs);
    if (payload.talkStatus) {
        out += ",\"talkStatus\":\"";
        out += talkStatusText(*payload.talkStatus);
        out += "\"";
    }
    if (payload.properties) {
        out += ",\"properties\":";
        appendMemberPatch(out, *payload.properties);
    }
    if (payload.member) {
        out += ",\"member\":";
        appendSnapshotMember(out, *payload.member);
    }
    if (payload.reason) {
        out += ",\"reason\":";
        appendJsonString(out, *payload.reason);
    }
    out += "}";
}

}  // namespace

const char* errorCode(ProtocolError error) {
    switch (error) {
        case ProtocolError::InvalidUtf8:
            return "invalid_utf8";
        case ProtocolError::FrameTooLarge:
            return "frame_too_large";
        case ProtocolError::IncompleteFrame:
            return "incomplete_frame";
        case ProtocolError::DecoderFailed:
            return "decoder_failed";
        case ProtocolError::MalformedJson:
            return "malformed_json";
        case ProtocolError::NotObject:
            return "not_object";
        case ProtocolError::MissingField:
            return "missing_field";
        case ProtocolError::InvalidField:
            return "invalid_field";
        case ProtocolError::UnsupportedVersion:
            return "unsupported_version";
        case ProtocolError::UnknownType:
            return "unknown_type";
        case ProtocolError::ChunkMetadataMismatch:
            return "chunk_metadata_mismatch";
        case ProtocolError::ChunkOutOfOrder:
            return "chunk_out_of_order";
        case ProtocolError::MissingChunk:
            return "missing_chunk";
        case ProtocolError::IncompleteSnapshot:
            return "incomplete_snapshot";
        case ProtocolError::InvalidSnapshot:
            return "invalid_snapshot";
        case ProtocolError::SnapshotTooLarge:
            return "snapshot_too_large";
    }
    return "unknown";
}

std::string encodeSnapshotPayload(const SnapshotPayload& payload) {
    std::string out;
    out += "{\"connectionId\":\"";
    appendU64(out, payload.connectionId);
    out += "\",\"selfClientId\":\"";
    appendU64(out, payload.selfClientId);
    out += "\",\"syncState\":\"";
    out += syncStateText(payload.syncState);
    out += "\",\"revision\":";
    appendU64(out, payload.revision);
    out += ",\"serverName\":";
    if (payload.serverName) {
        appendJsonString(out, *payload.serverName);
    } else {
        out += "null";
    }
    out += ",\"channelId\":\"";
    appendU64(out, payload.channelId);
    out += "\",\"channelName\":";
    if (payload.channelName) {
        appendJsonString(out, *payload.channelName);
    } else {
        out += "null";
    }
    out += ",\"updatedAtMs\":";
    appendU64(out, payload.updatedAtMs);
    out += ",\"members\":[";
    for (std::size_t i = 0; i < payload.members.size(); ++i) {
        if (i > 0U) {
            out += ",";
        }
        appendSnapshotMember(out, payload.members[i]);
    }
    out += "]}";
    return out;
}

std::string encodeMessage(const Message& message) {
    std::string out;
    std::visit(
        [&out](const auto& msg) {
            using T = std::decay_t<decltype(msg)>;
            if constexpr (std::is_same_v<T, Hello>) {
                out += "{\"v\":";
                appendU64(out, kProtocolVersion);
                out += ",\"type\":\"hello\",\"pluginVersion\":";
                appendJsonString(out, msg.pluginVersion);
                out += ",\"ts3ApiVersion\":";
                appendU64(out, msg.ts3ApiVersion);
                out += ",\"clientNonce\":";
                appendJsonString(out, msg.clientNonce);
                out += ",\"tsMs\":";
                appendU64(out, msg.tsMs);
                out += "}";
            } else if constexpr (std::is_same_v<T, Challenge>) {
                out += "{\"v\":";
                appendU64(out, kProtocolVersion);
                out += ",\"type\":\"challenge\",\"serverNonce\":";
                appendJsonString(out, msg.serverNonce);
                out += ",\"serverProof\":";
                appendJsonString(out, msg.serverProof);
                out += "}";
            } else if constexpr (std::is_same_v<T, Auth>) {
                out += "{\"v\":";
                appendU64(out, kProtocolVersion);
                out += ",\"type\":\"auth\",\"clientProof\":";
                appendJsonString(out, msg.clientProof);
                out += "}";
            } else if constexpr (std::is_same_v<T, AuthOk>) {
                out += "{\"v\":";
                appendU64(out, kProtocolVersion);
                out += ",\"type\":\"auth_ok\",\"bridgeSessionId\":";
                appendJsonString(out, msg.bridgeSessionId);
                out += "}";
            } else if constexpr (std::is_same_v<T, AuthErr>) {
                out += "{\"v\":";
                appendU64(out, kProtocolVersion);
                out += ",\"type\":\"auth_err\",\"code\":\"";
                out += authErrorCodeText(msg.code);
                out += "\"";
                if (msg.message) {
                    out += ",\"message\":";
                    appendJsonString(out, *msg.message);
                }
                out += "}";
            } else if constexpr (std::is_same_v<T, Ping>) {
                out += "{\"v\":";
                appendU64(out, kProtocolVersion);
                out += ",\"type\":\"ping\",\"tsMs\":";
                appendU64(out, msg.tsMs);
                out += "}";
            } else if constexpr (std::is_same_v<T, Pong>) {
                out += "{\"v\":";
                appendU64(out, kProtocolVersion);
                out += ",\"type\":\"pong\",\"tsMs\":";
                appendU64(out, msg.tsMs);
                out += "}";
            } else if constexpr (std::is_same_v<T, SnapshotFrame>) {
                appendHeader(out, "snapshot", msg.header);
                out += ",\"payload\":";
                out += encodeSnapshotPayload(msg.payload);
                out += "}";
            } else if constexpr (std::is_same_v<T, SnapshotChunk>) {
                appendHeader(out, "snapshot_chunk", msg.header);
                out += ",\"chunkIndex\":";
                appendU64(out, msg.chunkIndex);
                out += ",\"totalChunks\":";
                appendU64(out, msg.totalChunks);
                out += ",\"data\":";
                appendJsonString(out, msg.data);
                out += "}";
            } else if constexpr (std::is_same_v<T, DeltaFrame>) {
                appendHeader(out, "delta", msg.header);
                out += ",\"payload\":";
                encodeDeltaPayloadInto(out, msg.payload);
                out += "}";
            } else if constexpr (std::is_same_v<T, ResyncReq>) {
                out += "{\"v\":";
                appendU64(out, kProtocolVersion);
                out += ",\"type\":\"resync_req\",\"bridgeSessionId\":";
                appendJsonString(out, msg.bridgeSessionId);
                out += ",\"reason\":\"";
                out += resyncReasonText(msg.reason);
                out += "\"}";
            }
        },
        message);
    return out;
}

bool decodeMessage(const std::string& line, Message& out, ProtocolError& error) {
    error = ProtocolError::InvalidField;
    if (!isValidUtf8(line)) {
        error = ProtocolError::InvalidUtf8;
        return false;
    }
    JsonValue root;
    if (!parseJson(line, root)) {
        error = ProtocolError::MalformedJson;
        return false;
    }
    if (root.type != JsonType::Object) {
        error = ProtocolError::NotObject;
        return false;
    }

    std::uint64_t version = 0;
    if (!readU64(root, "v", version, error)) {
        return false;
    }
    if (version != kProtocolVersion) {
        error = ProtocolError::UnsupportedVersion;
        return false;
    }
    std::string kind;
    if (!readString(root, "type", kind, error)) {
        return false;
    }

    if (kind == "hello") {
        Hello hello;
        if (!readString(root, "pluginVersion", hello.pluginVersion, error)) {
            return false;
        }
        if (!validatePluginVersion(hello.pluginVersion)) {
            error = ProtocolError::InvalidField;
            return false;
        }
        if (!readU32(root, "ts3ApiVersion", hello.ts3ApiVersion, error) ||
            !readString(root, "clientNonce", hello.clientNonce, error)) {
            return false;
        }
        if (!validateLowerHex(hello.clientNonce, 32U)) {
            error = ProtocolError::InvalidField;
            return false;
        }
        if (!readU64(root, "tsMs", hello.tsMs, error)) {
            return false;
        }
        out = std::move(hello);
        return true;
    }
    if (kind == "challenge") {
        Challenge challenge;
        if (!readString(root, "serverNonce", challenge.serverNonce, error) ||
            !readString(root, "serverProof", challenge.serverProof, error)) {
            return false;
        }
        if (!validateLowerHex(challenge.serverNonce, 32U) ||
            !validateLowerHex(challenge.serverProof, 64U)) {
            error = ProtocolError::InvalidField;
            return false;
        }
        out = std::move(challenge);
        return true;
    }
    if (kind == "auth") {
        Auth auth;
        if (!readString(root, "clientProof", auth.clientProof, error)) {
            return false;
        }
        if (!validateLowerHex(auth.clientProof, 64U)) {
            error = ProtocolError::InvalidField;
            return false;
        }
        out = std::move(auth);
        return true;
    }
    if (kind == "auth_ok") {
        AuthOk authOk;
        if (!readString(root, "bridgeSessionId", authOk.bridgeSessionId, error)) {
            return false;
        }
        if (!validateBridgeSessionId(authOk.bridgeSessionId)) {
            error = ProtocolError::InvalidField;
            return false;
        }
        out = std::move(authOk);
        return true;
    }
    if (kind == "auth_err") {
        AuthErr authErr;
        std::string code;
        if (!readString(root, "code", code, error)) {
            return false;
        }
        if (!parseAuthErrorCode(code, authErr.code)) {
            error = ProtocolError::InvalidField;
            return false;
        }
        if (const JsonValue* message = root.find("message")) {
            if (message->type != JsonType::String || !validateTextLength(message->text)) {
                error = ProtocolError::InvalidField;
                return false;
            }
            authErr.message = message->text;
        }
        out = std::move(authErr);
        return true;
    }
    if (kind == "ping" || kind == "pong") {
        std::uint64_t tsMs = 0;
        if (!readU64(root, "tsMs", tsMs, error)) {
            return false;
        }
        if (kind == "ping") {
            out = Ping{tsMs};
        } else {
            out = Pong{tsMs};
        }
        return true;
    }
    if (kind == "snapshot") {
        SnapshotFrame frame;
        if (!decodeHeader(root, frame.header, error)) {
            return false;
        }
        const JsonValue* payload = nullptr;
        if (!readObject(root, "payload", payload, error)) {
            return false;
        }
        if (!decodeSnapshotPayloadObject(*payload, frame.payload, error)) {
            return false;
        }
        out = std::move(frame);
        return true;
    }
    if (kind == "snapshot_chunk") {
        SnapshotChunk chunk;
        if (!decodeHeader(root, chunk.header, error) ||
            !readU32(root, "chunkIndex", chunk.chunkIndex, error) ||
            !readU32(root, "totalChunks", chunk.totalChunks, error)) {
            return false;
        }
        if (chunk.totalChunks == 0U || chunk.totalChunks > kMaxSnapshotChunks ||
            chunk.chunkIndex >= chunk.totalChunks) {
            error = ProtocolError::InvalidField;
            return false;
        }
        if (!readString(root, "data", chunk.data, error)) {
            return false;
        }
        out = std::move(chunk);
        return true;
    }
    if (kind == "delta") {
        DeltaFrame frame;
        if (!decodeHeader(root, frame.header, error)) {
            return false;
        }
        const JsonValue* payload = nullptr;
        if (!readObject(root, "payload", payload, error)) {
            return false;
        }
        if (!decodeDeltaPayload(*payload, frame.payload, error)) {
            return false;
        }
        out = std::move(frame);
        return true;
    }
    if (kind == "resync_req") {
        ResyncReq resync;
        if (!readString(root, "bridgeSessionId", resync.bridgeSessionId, error)) {
            return false;
        }
        if (!validateBridgeSessionId(resync.bridgeSessionId)) {
            error = ProtocolError::InvalidField;
            return false;
        }
        std::string reason;
        if (!readString(root, "reason", reason, error)) {
            return false;
        }
        if (!parseResyncReason(reason, resync.reason)) {
            error = ProtocolError::InvalidField;
            return false;
        }
        out = std::move(resync);
        return true;
    }
    error = ProtocolError::UnknownType;
    return false;
}

bool parseSnapshotPayloadText(const std::string& text, SnapshotPayload& out) {
    if (!isValidUtf8(text)) {
        return false;
    }
    JsonValue value;
    if (!parseJson(text, value) || value.type != JsonType::Object) {
        return false;
    }
    ProtocolError error = ProtocolError::InvalidField;
    SnapshotPayload parsed;
    if (!decodeSnapshotPayloadObject(value, parsed, error)) {
        return false;
    }
    out = std::move(parsed);
    return true;
}

}  // namespace ts_overlay::protocol
