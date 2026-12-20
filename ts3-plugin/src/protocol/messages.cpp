#include "messages.h"

#include "sha256.h"

#include <algorithm>
#include <charconv>
#include <array>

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

std::optional<std::string> readAvatarHint(const JsonValue* value) {
    if (value && value->type == JsonType::String && (value->text.size() == 96 || value->text.size() == 56)) {
        return value->text;
    }
    return {};
}

bool decodeSnapshotMember(const JsonValue& value, SnapshotMember& out, ProtocolError& error,
                          bool withAvatar) {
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
    if (withAvatar) {
        out.avatarCacheHint = readAvatarHint(value.find("avatarCacheHint"));
    }
    return true;
}

bool decodeSnapshotPayloadObject(const JsonValue& object, SnapshotPayload& out,
                                 ProtocolError& error, bool withAvatar = false) {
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
        if (!decodeSnapshotMember(memberValue, member, error, withAvatar)) {
            return false;
        }
        out.members.push_back(std::move(member));
    }
    return true;
}

bool decodeMemberPatch(const JsonValue& object, MemberPatch& out, ProtocolError& error,
                       bool withAvatar) {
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
    if (const auto* hint = withAvatar ? object.find("avatarCacheHint") : nullptr) {
        out.avatarCacheHint = readAvatarHint(hint);
    }
    return true;
}

bool decodeDeltaPayload(const JsonValue& value, DeltaPayload& out, ProtocolError& error,
                        bool withAvatar = false) {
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
        if (!decodeMemberPatch(*properties, patch, error, withAvatar)) {
            return false;
        }
        out.properties = std::move(patch);
    }
    if (const JsonValue* member = value.find("member")) {
        SnapshotMember parsed;
        if (!decodeSnapshotMember(*member, parsed, error, withAvatar)) {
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

// Delta admission measures the same encoding without building a wire buffer.
class DeltaCounter {
public:
    explicit DeltaCounter(DeltaTextSizes sizes) : text(sizes) {}

    void operator+=(std::string_view value) { bytes += value.size(); }
    void operator+=(char) { ++bytes; }

    std::size_t bytes = 0;
    const DeltaTextSizes text;
};

using TextSize = std::size_t DeltaTextSizes::*;

void appendSizedString(std::string& out, const std::string& value, TextSize) {
    appendJsonString(out, value);
}

void appendSizedString(DeltaCounter& out, const std::string&, TextSize size) {
    out.bytes += out.text.*size;
}

template <typename Output>
void appendU64(Output& out, std::uint64_t value) {
    char digits[20];
    const auto written = std::to_chars(digits, digits + sizeof(digits), value);
    out += std::string_view(digits, static_cast<std::size_t>(written.ptr - digits));
}

template <typename Output>
void appendNullableU64(Output& out, const std::optional<std::uint64_t>& value) {
    if (value) {
        appendU64(out, *value);
    } else {
        out += "null";
    }
}

template <typename Output>
void appendSnapshotMember(Output& out, const SnapshotMember& member, bool withAvatar) {
    out += "{\"clientId\":\"";
    appendU64(out, member.clientId);
    out += "\",\"nickname\":";
    appendSizedString(out, member.nickname, &DeltaTextSizes::memberNickname);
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
    if (withAvatar && member.avatarCacheHint) {
        out += ",\"avatarCacheHint\":";
        appendSizedString(out, *member.avatarCacheHint, &DeltaTextSizes::memberAvatar);
    }
    out += "}";
}

template <typename Output>
void appendMemberPatch(Output& out, const MemberPatch& patch, bool withAvatar) {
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
        appendSizedString(out, *patch.nickname, &DeltaTextSizes::patchNickname);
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
    if (withAvatar && patch.avatarCacheHint) {
        separator();
        out += "\"avatarCacheHint\":";
        if (*patch.avatarCacheHint) {
            appendSizedString(out, **patch.avatarCacheHint, &DeltaTextSizes::patchAvatar);
        } else {
            out += "null";
        }
    }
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

template <typename Output>
void encodeDeltaPayloadInto(Output& out, const DeltaPayload& payload, bool withAvatar = false) {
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
        appendMemberPatch(out, *payload.properties, withAvatar);
    }
    if (payload.member) {
        out += ",\"member\":";
        appendSnapshotMember(out, *payload.member, withAvatar);
    }
    if (payload.reason) {
        out += ",\"reason\":";
        appendSizedString(out, *payload.reason, &DeltaTextSizes::reason);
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
        case ProtocolError::UnsupportedCapabilities:
            return "unsupported_capabilities";
        case ProtocolError::InvalidHandshake:
            return "invalid_handshake";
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

std::string encodeSnapshotPayload(const SnapshotPayload& payload,
                                  std::optional<std::uint64_t> revision, bool withAvatar) {
    std::string out;
    out += "{\"connectionId\":\"";
    appendU64(out, payload.connectionId);
    out += "\",\"selfClientId\":\"";
    appendU64(out, payload.selfClientId);
    out += "\",\"syncState\":\"";
    out += syncStateText(payload.syncState);
    out += "\",\"revision\":";
    appendU64(out, revision.value_or(payload.revision));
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
        appendSnapshotMember(out, payload.members[i], withAvatar);
    }
    out += "]}";
    return out;
}

static std::string encodeMessageVersion(const Message& message, std::uint64_t version) {
    std::string out;
    std::visit(
        [&out, version](const auto& msg) {
            using T = std::decay_t<decltype(msg)>;
            if constexpr (std::is_same_v<T, Hello>) {
                out += "{\"v\":";
                appendU64(out, version);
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
                appendU64(out, version);
                out += ",\"type\":\"challenge\",\"serverNonce\":";
                appendJsonString(out, msg.serverNonce);
                out += ",\"serverProof\":";
                appendJsonString(out, msg.serverProof);
                out += "}";
            } else if constexpr (std::is_same_v<T, Auth>) {
                out += "{\"v\":";
                appendU64(out, version);
                out += ",\"type\":\"auth\",\"clientProof\":";
                appendJsonString(out, msg.clientProof);
                out += "}";
            } else if constexpr (std::is_same_v<T, AuthOk>) {
                out += "{\"v\":";
                appendU64(out, version);
                out += ",\"type\":\"auth_ok\",\"bridgeSessionId\":";
                appendJsonString(out, msg.bridgeSessionId);
                out += "}";
            } else if constexpr (std::is_same_v<T, AuthErr>) {
                out += "{\"v\":";
                appendU64(out, version);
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
                appendU64(out, version);
                out += ",\"type\":\"ping\",\"tsMs\":";
                appendU64(out, msg.tsMs);
                out += "}";
            } else if constexpr (std::is_same_v<T, Pong>) {
                out += "{\"v\":";
                appendU64(out, version);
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
                appendU64(out, version);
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

std::string encodeMessage(const Message& message) {
    return encodeMessageVersion(message, kProtocolVersion);
}

static bool decodeObject(const std::string& line, JsonValue& root, ProtocolError& error) {
    if (line.size() > kMaxFrameBytes) {
        error = ProtocolError::FrameTooLarge;
        return false;
    }
    error = ProtocolError::InvalidField;
    if (!isValidUtf8(line)) {
        error = ProtocolError::InvalidUtf8;
        return false;
    }
    if (!parseJson(line, root)) {
        error = ProtocolError::MalformedJson;
        return false;
    }
    if (root.type != JsonType::Object) {
        error = ProtocolError::NotObject;
        return false;
    }

    return true;
}

static bool decodeChunkFields(const JsonValue& root, std::uint32_t& index,
                              std::uint32_t& count, std::string& data, ProtocolError& error) {
    if (!readU32(root, "chunkIndex", index, error) ||
        !readU32(root, "totalChunks", count, error)) {
        return false;
    }
    if (count == 0U || count > kMaxSnapshotChunks || index >= count) {
        error = ProtocolError::InvalidField;
        return false;
    }
    return readString(root, "data", data, error);
}

static bool decodeMessageObject(const JsonValue& root, const std::string& kind,
                                Message& out, ProtocolError& error) {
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
            !decodeChunkFields(root, chunk.chunkIndex, chunk.totalChunks, chunk.data, error)) {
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

bool decodeMessage(const std::string& line, Message& out, ProtocolError& error) {
    JsonValue root;
    std::uint64_t version = 0;
    if (!decodeObject(line, root, error) || !readU64(root, "v", version, error)) {
        return false;
    }
    if (version != kProtocolVersion) {
        error = ProtocolError::UnsupportedVersion;
        return false;
    }
    std::string kind;
    return readString(root, "type", kind, error) && decodeMessageObject(root, kind, out, error);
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


namespace {

constexpr std::array kCapabilities{"connection_batch", "multi_connection", "scoped_resync"};
constexpr char kCapabilitiesField[] =
    R"json(,"capabilities":["connection_batch","multi_connection","scoped_resync"])json";

constexpr std::array kConnectionKinds{
    std::pair{ConnectionKind::Snapshot, "snapshot"},
    std::pair{ConnectionKind::SnapshotChunk, "snapshot_chunk"},
    std::pair{ConnectionKind::Delta, "delta"},
    std::pair{ConnectionKind::Removed, "connection_removed"},
    std::pair{ConnectionKind::Invalidated, "connection_invalidated"},
    std::pair{ConnectionKind::Mic, "connection_mic"},
    std::pair{ConnectionKind::Focus, "connection_focus"},
};
constexpr std::array kInvalidationReasons{
    std::pair{InvalidationReason::Syncing, "syncing"},
    std::pair{InvalidationReason::CaptureFailed, "capture_failed"},
    std::pair{InvalidationReason::ResourceLimit, "resource_limit"},
};
constexpr std::array kMicEvidence{
    std::pair{MicEvidence::High, "high"},
    std::pair{MicEvidence::Medium, "medium"},
    std::pair{MicEvidence::None, "none"},
};
constexpr std::array kScopedReasons{
    std::pair{ScopedReason::ServerRequest, "server_request"},
    std::pair{ScopedReason::InvalidSnapshot, "invalid_snapshot"},
    std::pair{ScopedReason::ChunkTimeout, "chunk_timeout"},
    std::pair{ScopedReason::BaseMismatch, "base_mismatch"},
};

template <typename Enum, std::size_t N>
bool readEnum(const JsonValue& object, const char* field,
              const std::array<std::pair<Enum, const char*>, N>& names, Enum& out,
              ProtocolError& error) {
    std::string text;
    if (!readString(object, field, text, error)) {
        return false;
    }
    for (const auto& [value, name] : names) {
        if (text == name) {
            out = value;
            return true;
        }
    }
    error = ProtocolError::InvalidField;
    return false;
}

template <typename Enum, std::size_t N>
const char* enumText(Enum value, const std::array<std::pair<Enum, const char*>, N>& names) {
    for (const auto& [entry, name] : names) {
        if (value == entry) {
            return name;
        }
    }
    return "";
}

bool canonicalId(const JsonValue& value, std::uint64_t& id) {
    return value.type == JsonType::String && !value.text.empty() && value.text.front() != '0' &&
           decimalId(value.text, id) && id != 0U;
}

bool readId(const JsonValue& object, const char* name, std::uint64_t& id, ProtocolError& error) {
    const JsonValue* value = object.find(name);
    if (!value) {
        error = ProtocolError::MissingField;
        return false;
    }
    if (!canonicalId(*value, id)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    return true;
}

bool readSession(const JsonValue& root, std::string& session, ProtocolError& error) {
    if (!readString(root, "bridgeSessionId", session, error)) {
        return false;
    }
    if (!validateBridgeSessionId(session)) {
        error = ProtocolError::InvalidField;
        return false;
    }
    return true;
}

bool readSeq(const JsonValue& root, std::uint64_t& seq, ProtocolError& error) {
    if (!readU64(root, "seq", seq, error)) {
        return false;
    }
    if (seq == 0U) {
        error = ProtocolError::InvalidField;
        return false;
    }
    return true;
}

bool decodeBatchHeader(const JsonValue& root, BatchHeader& out, ProtocolError& error) {
    return readSession(root, out.bridgeSessionId, error) && readSeq(root, out.seq, error) &&
           readId(root, "batchId", out.batchId, error);
}

bool decodeConnectionHeader(const JsonValue& root, const std::string& kind, ConnectionHeader& out,
                            ProtocolError& error) {
    if (!readSession(root, out.bridgeSessionId, error) ||
        !readId(root, "connectionId", out.connectionId, error) ||
        !readId(root, "voiceSessionId", out.voiceSessionId, error) ||
        !readU64(root, "revision", out.revision, error) || !readSeq(root, out.seq, error)) {
        return false;
    }
    if (out.revision == 0U && kind != "connection_removed") {
        error = ProtocolError::InvalidField;
        return false;
    }
    const auto* batchId = root.find("batchId");
    if (!batchId) {
        error = ProtocolError::MissingField;
        return false;
    }
    if (batchId->type != JsonType::Null) {
        std::uint64_t id = 0;
        if (!canonicalId(*batchId, id) || kind == "delta") {
            error = ProtocolError::InvalidField;
            return false;
        }
        out.batchId = id;
    }
    return true;
}

bool decodeConnectionData(const JsonValue& root, const std::string& kind,
                          ConnectionFrame& frame, ProtocolError& error) {
    if (kind == "snapshot") {
        const JsonValue* object = nullptr;
        SnapshotPayload payload;
        std::uint64_t connectionId = 0;
        if (!readObject(root, "payload", object, error) ||
            !readId(*object, "connectionId", connectionId, error) ||
            !decodeSnapshotPayloadObject(*object, payload, error, true)) {
            return false;
        }
        if (connectionId != frame.header.connectionId || payload.revision != frame.header.revision ||
            payload.syncState != SyncState::Ready) {
            error = ProtocolError::InvalidSnapshot;
            return false;
        }
        frame.data = std::move(payload);
    } else if (kind == "snapshot_chunk") {
        ChunkData chunk;
        if (!decodeChunkFields(root, chunk.chunkIndex, chunk.totalChunks, chunk.data, error)) {
            return false;
        }
        frame.data = std::move(chunk);
    } else if (kind == "delta") {
        const JsonValue* object = nullptr;
        DeltaPayload payload;
        if (!readObject(root, "payload", object, error) || !decodeDeltaPayload(*object, payload, error, true)) {
            return false;
        }
        frame.data = std::move(payload);
    } else if (kind == "connection_removed") {
        frame.data = ConnectionRemoved{};
    } else if (kind == "connection_invalidated") {
        ConnectionInvalidated event{};
        if (!readEnum(root, "reason", kInvalidationReasons, event.reason, error)) {
            return false;
        }
        frame.data = event;
    } else if (kind == "connection_mic") {
        ConnectionMic event{};
        if (!readEnum(root, "evidence", kMicEvidence, event.evidence, error)) {
            return false;
        }
        frame.data = event;
    } else if (kind == "connection_focus") {
        ConnectionFocus event{};
        if (!readBool(root, "current", event.current, error)) {
            return false;
        }
        frame.data = event;
    } else {
        error = ProtocolError::UnknownType;
        return false;
    }
    return true;
}

bool readCapabilities(const JsonValue& root) {
    const auto* list = root.find("capabilities");
    return list && list->type == JsonType::Array && list->array.size() == kCapabilities.size() &&
           std::equal(list->array.begin(), list->array.end(), kCapabilities.begin(),
                      [](const JsonValue& value, const char* expected) {
                          return value.type == JsonType::String && value.text == expected;
                      });
}

bool decodeSyncBegin(const JsonValue& root, SyncBegin& batch, ProtocolError& error) {
    if (!decodeBatchHeader(root, batch.header, error)) {
        return false;
    }
    const auto* ids = root.find("connectionIds");
    if (!ids) {
        error = ProtocolError::MissingField;
        return false;
    }
    if (ids->type != JsonType::Array) {
        error = ProtocolError::InvalidField;
        return false;
    }
    std::uint64_t previous = 0;
    for (const auto& value : ids->array) {
        std::uint64_t id = 0;
        if (!canonicalId(value, id) || id <= previous) {
            error = ProtocolError::InvalidField;
            return false;
        }
        batch.connectionIds.push_back(id);
        previous = id;
    }
    return true;
}

bool decodeScopedResync(const JsonValue& root, ScopedResync& resync, ProtocolError& error) {
    std::string scope;
    ScopedReason reason{};
    if (!readSession(root, resync.bridgeSessionId, error) ||
        !readEnum(root, "reason", kScopedReasons, reason, error) ||
        !readString(root, "scope", scope, error)) {
        return false;
    }
    if (scope == "connection") {
        ResyncConnection connection;
        connection.reason = reason;
        if (!readId(root, "connectionId", connection.connectionId, error)) {
            return false;
        }
        resync.scope = connection;
    } else if (scope != "all" || root.find("connectionId") || reason != ScopedReason::ServerRequest) {
        error = ProtocolError::InvalidField;
        return false;
    }
    return true;
}

bool decodeV2(const JsonValue& root, const std::string& kind, ReceivedFrame& out, ProtocolError& error) {
    V2Message message;
    const auto connectionKind = std::find_if(kConnectionKinds.begin(), kConnectionKinds.end(),
                                            [&](const auto& entry) { return kind == entry.second; });
    if (kind == "hello" || kind == "challenge" || kind == "auth" || kind == "auth_ok") {
        if (!readCapabilities(root)) {
            error = ProtocolError::UnsupportedCapabilities;
            return false;
        }
        Message control;
        if (!decodeMessageObject(root, kind, control, error)) {
            return false;
        }
        message = std::move(control);
    } else if (kind == "auth_err" || kind == "ping" || kind == "pong") {
        Message control;
        const auto* code = root.find("code");
        if (kind == "auth_err" && code && code->type == JsonType::String &&
            code->text == "unsupported_capabilities") {
            UnsupportedCapabilities rejected;
            if (const auto* text = root.find("message")) {
                if (text->type != JsonType::String || !validateTextLength(text->text)) {
                    error = ProtocolError::InvalidField;
                    return false;
                }
                rejected.message = text->text;
            }
            message = std::move(rejected);
        } else {
            if (!decodeMessageObject(root, kind, control, error)) {
                return false;
            }
            message = std::move(control);
        }
    } else if (kind == "sync_begin") {
        SyncBegin batch;
        if (!decodeSyncBegin(root, batch, error)) {
            return false;
        }
        message = std::move(batch);
    } else if (kind == "sync_end") {
        SyncEnd batch;
        if (!decodeBatchHeader(root, batch.header, error)) {
            return false;
        }
        message = std::move(batch);
    } else if (kind == "resync_req") {
        ScopedResync resync;
        if (!decodeScopedResync(root, resync, error)) {
            return false;
        }
        message = std::move(resync);
    } else if (connectionKind != kConnectionKinds.end()) {
        ConnectionFrame frame;
        if (!decodeConnectionHeader(root, kind, frame.header, error)) {
            return false;
        }
        if (!decodeConnectionData(root, kind, frame, error)) {
            out = InvalidConnectionData{std::move(frame.header), connectionKind->first, error};
            return true;
        }
        message = std::move(frame);
    } else {
        error = ProtocolError::UnknownType;
        return false;
    }
    out = BridgeFrame{std::move(message)};
    return true;
}

void appendSessionId(std::string& out, const std::string& session) {
    appendJsonString(out, session);
}

void appendSessionId(DeltaCounter& out, const std::string&) {
    out.bytes += 2;
}

template <typename Output>
void appendV2Prefix(Output& out, const char* kind, const std::string& session) {
    out += R"({"v":2,"type":")";
    out += kind;
    out += R"(","bridgeSessionId":)";
    appendSessionId(out, session);
}

template <typename Output>
void appendId(Output& out, std::uint64_t id) {
    out += '"';
    appendU64(out, id);
    out += '"';
}

void appendBatch(std::string& out, const char* kind, const BatchHeader& header) {
    appendV2Prefix(out, kind, header.bridgeSessionId);
    out += R"(,"seq":)";
    appendU64(out, header.seq);
    out += R"(,"batchId":)";
    appendId(out, header.batchId);
}

template <typename Output>
void appendConnection(Output& out, const char* kind, const ConnectionHeader& header) {
    appendV2Prefix(out, kind, header.bridgeSessionId);
    out += R"(,"connectionId":)";
    appendId(out, header.connectionId);
    out += R"(,"voiceSessionId":)";
    appendId(out, header.voiceSessionId);
    out += R"(,"revision":)";
    appendU64(out, header.revision);
    out += R"(,"seq":)";
    appendU64(out, header.seq);
    out += R"(,"batchId":)";
    if (header.batchId) {
        appendId(out, *header.batchId);
    } else {
        out += "null";
    }
}

void encodeConnection(std::string& out, const ConnectionFrame& frame) {
    std::visit(
        [&](const auto& data) {
            using T = std::decay_t<decltype(data)>;
            if constexpr (std::is_same_v<T, SnapshotPayload>) {
                appendConnection(out, "snapshot", frame.header);
                out += R"(,"payload":)";
                out += encodeSnapshotPayload(data, {}, true);
            } else if constexpr (std::is_same_v<T, ChunkData>) {
                appendConnection(out, "snapshot_chunk", frame.header);
                out += R"(,"chunkIndex":)";
                appendU64(out, data.chunkIndex);
                out += R"(,"totalChunks":)";
                appendU64(out, data.totalChunks);
                out += R"(,"data":)";
                appendJsonString(out, data.data);
            } else if constexpr (std::is_same_v<T, DeltaPayload>) {
                appendConnection(out, "delta", frame.header);
                out += R"(,"payload":)";
                encodeDeltaPayloadInto(out, data, true);
            } else if constexpr (std::is_same_v<T, ConnectionRemoved>) {
                appendConnection(out, "connection_removed", frame.header);
            } else if constexpr (std::is_same_v<T, ConnectionInvalidated>) {
                appendConnection(out, "connection_invalidated", frame.header);
                out += R"(,"reason":)";
                appendJsonString(out, enumText(data.reason, kInvalidationReasons));
            } else if constexpr (std::is_same_v<T, ConnectionMic>) {
                appendConnection(out, "connection_mic", frame.header);
                out += R"(,"evidence":)";
                appendJsonString(out, enumText(data.evidence, kMicEvidence));
            } else if constexpr (std::is_same_v<T, ConnectionFocus>) {
                appendConnection(out, "connection_focus", frame.header);
                out += R"(,"current":)";
                out += data.current ? "true" : "false";
            }
        },
        frame.data);
}

std::string encodeV2(const V2Message& message) {
    return std::visit(
        [](const auto& msg) -> std::string {
            using T = std::decay_t<decltype(msg)>;
            std::string out;
            if constexpr (std::is_same_v<T, Message>) {
                if (std::holds_alternative<Ping>(msg) || std::holds_alternative<Pong>(msg) ||
                    std::holds_alternative<AuthErr>(msg)) {
                    return encodeMessageVersion(msg, kProtocolVersionV2);
                }
                if (std::holds_alternative<Hello>(msg) || std::holds_alternative<Challenge>(msg) ||
                    std::holds_alternative<Auth>(msg) || std::holds_alternative<AuthOk>(msg)) {
                    out = encodeMessageVersion(msg, kProtocolVersionV2);
                    out.pop_back();
                    out += kCapabilitiesField;
                } else {
                    return {};
                }
            } else if constexpr (std::is_same_v<T, UnsupportedCapabilities>) {
                out = R"({"v":2,"type":"auth_err","code":"unsupported_capabilities")";
                if (msg.message) {
                    out += R"(,"message":)";
                    appendJsonString(out, *msg.message);
                }
            } else if constexpr (std::is_same_v<T, SyncBegin>) {
                appendBatch(out, "sync_begin", msg.header);
                out += R"(,"connectionIds":[)";
                bool first = true;
                for (auto id : msg.connectionIds) {
                    if (!first) {
                        out += ',';
                    }
                    first = false;
                    appendId(out, id);
                }
                out += ']';
            } else if constexpr (std::is_same_v<T, SyncEnd>) {
                appendBatch(out, "sync_end", msg.header);
            } else if constexpr (std::is_same_v<T, ConnectionFrame>) {
                encodeConnection(out, msg);
            } else if constexpr (std::is_same_v<T, ScopedResync>) {
                appendV2Prefix(out, "resync_req", msg.bridgeSessionId);
                if (const auto* connection = std::get_if<ResyncConnection>(&msg.scope)) {
                    out += R"(,"scope":"connection","connectionId":)";
                    appendId(out, connection->connectionId);
                    out += R"(,"reason":)";
                    appendJsonString(out, enumText(connection->reason, kScopedReasons));
                } else {
                    out += R"(,"scope":"all","reason":"server_request")";
                }
            }
            out += '}';
            return out;
        }, message);
}

bool proofMatches(const std::string& expected, const std::string& actual) {
    if (expected.size() != actual.size()) {
        return false;
    }
    volatile unsigned int difference = 0U;
    for (std::size_t index = 0; index < expected.size(); ++index) {
        difference = difference | static_cast<unsigned int>(expected[index] ^ actual[index]);
    }
    return difference == 0U;
}

}  // namespace

Version protocolVersion(const BridgeFrame& frame) {
    return std::holds_alternative<Message>(frame) ? Version::V1 : Version::V2;
}

bool decodeReceived(const std::string& line, std::optional<Version> expected,
                    ReceivedFrame& out, ProtocolError& error) {
    JsonValue root;
    std::uint64_t rawVersion = 0;
    if (!decodeObject(line, root, error) || !readU64(root, "v", rawVersion, error)) {
        return false;
    }
    if ((rawVersion != kProtocolVersion && rawVersion != kProtocolVersionV2) ||
        (expected && rawVersion != static_cast<std::uint64_t>(*expected))) {
        error = ProtocolError::UnsupportedVersion;
        return false;
    }
    std::string kind;
    if (!readString(root, "type", kind, error)) {
        return false;
    }
    if (rawVersion == kProtocolVersionV2) {
        return decodeV2(root, kind, out, error);
    }
    Message message;
    if (!decodeMessageObject(root, kind, message, error)) {
        return false;
    }
    out = BridgeFrame{std::move(message)};
    return true;
}

bool decodeBridgeFrame(const std::string& line, std::optional<Version> expected,
                       BridgeFrame& out, ProtocolError& error) {
    ReceivedFrame received;
    if (!decodeReceived(line, expected, received, error)) {
        return false;
    }
    if (const auto* invalid = std::get_if<InvalidConnectionData>(&received)) {
        error = invalid->error;
        return false;
    }
    out = std::move(std::get<BridgeFrame>(received));
    return true;
}

DeltaTextSizes measureDeltaText(const DeltaPayload& payload) {
    const auto size = [](std::string_view text) {
        std::size_t bytes = 2;  // Quotes
        for (const unsigned char value : text) {
            switch (value) {
                case '"': case '\\': case '\b': case '\f': case '\n': case '\r': case '\t':
                    bytes += 2;
                    break;
                default:
                    bytes += value < 0x20U ? 6 : 1;
                    break;
            }
        }
        return bytes;
    };
    return {
        payload.properties && payload.properties->nickname ? size(*payload.properties->nickname) : 0,
        payload.member ? size(payload.member->nickname) : 0,
        payload.reason ? size(*payload.reason) : 0,
        payload.member && payload.member->avatarCacheHint ? size(*payload.member->avatarCacheHint) : 0,
        payload.properties && payload.properties->avatarCacheHint && *payload.properties->avatarCacheHint
            ? size(**payload.properties->avatarCacheHint) : 0,
    };
}

std::size_t deltaJsonBytes(std::size_t sessionLength, std::uint64_t connectionId,
                           std::uint64_t voiceSessionId, std::uint64_t revision,
                           const DeltaPayload& payload, std::optional<DeltaTextSizes> textSizes) {
    DeltaCounter out(textSizes ? *textSizes : measureDeltaText(payload));
    appendConnection(out, "delta", {{}, connectionId, voiceSessionId, revision,
                                     (std::numeric_limits<std::uint64_t>::max)(), {}});
    out.bytes += sessionLength;
    out += R"(,"payload":)";
    encodeDeltaPayloadInto(out, payload, true);
    return out.bytes + 1;
}

bool encodeBridgeFrame(const BridgeFrame& frame, std::string& line, ProtocolError& error) {
    std::string encoded = std::holds_alternative<Message>(frame)
                              ? encodeMessage(std::get<Message>(frame))
                              : encodeV2(std::get<V2Message>(frame));
    if (encoded.empty()) {
        error = ProtocolError::UnknownType;
        return false;
    }
    BridgeFrame validated;
    if (!decodeBridgeFrame(encoded, protocolVersion(frame), validated, error)) {
        return false;
    }
    line = std::move(encoded);
    return true;
}

bool encodeBridgeLine(const BridgeFrame& frame, std::string& line, ProtocolError& error) {
    if (!encodeBridgeFrame(frame, line, error)) {
        return false;
    }
    line += '\n';
    return true;
}

bool encodeV2SnapshotLine(const ConnectionHeader& header, const std::string& payload,
                          std::string& line, ProtocolError& error) {
    std::string encoded;
    appendConnection(encoded, "snapshot", header);
    encoded += R"(,"payload":)";
    if (encoded.size() + payload.size() + 1 > kMaxFrameBytes) {
        error = ProtocolError::FrameTooLarge;
        return false;
    }
    encoded += payload;
    encoded += '}';
    BridgeFrame validated;
    if (!decodeBridgeFrame(encoded, Version::V2, validated, error)) {
        return false;
    }
    encoded += '\n';
    line = std::move(encoded);
    return true;
}

bool parseV2SnapshotPayloadText(const std::string& text, SnapshotPayload& out) {
    if (text.size() > kMaxSnapshotBytes || !isValidUtf8(text)) {
        return false;
    }
    JsonValue root;
    std::uint64_t connectionId = 0;
    ProtocolError error{};
    return parseJson(text, root) && readId(root, "connectionId", connectionId, error) &&
           decodeSnapshotPayloadObject(root, out, error, true);
}

Negotiation::Negotiation(std::optional<Version> version) : version_(version) {}

Negotiation Negotiation::server() {
    return Negotiation(std::nullopt);
}

Negotiation Negotiation::v2Plugin() {
    return Negotiation(Version::V2);
}

std::optional<Version> Negotiation::version() const {
    return version_;
}

bool Negotiation::observeLine(const std::string& line, const std::vector<std::uint8_t>& token,
                              std::optional<Negotiated>& result, ProtocolError& error) {
    BridgeFrame frame;
    if (!decodeBridgeFrame(line, version_, frame, error)) {
        result.reset();
        step_ = Step::Failed;
        return false;
    }
    return observe(frame, token, result, error);
}

bool Negotiation::observe(const BridgeFrame& frame, const std::vector<std::uint8_t>& token,
                          std::optional<Negotiated>& result, ProtocolError& error) {
    result.reset();
    const Step previous = std::exchange(step_, Step::Failed);
    const Version version = protocolVersion(frame);
    if (version_ && version_ != version) {
        error = ProtocolError::UnsupportedVersion;
        return false;
    }
    const auto* control = std::get_if<Message>(&frame);
    if (!control) {
        control = std::get_if<Message>(&std::get<V2Message>(frame));
    }
    error = ProtocolError::InvalidHandshake;
    if (!control || token.size() != 32U) {
        return false;
    }
    switch (previous) {
    case Step::Hello:
        if (const auto* hello = std::get_if<Hello>(control)) {
            hello_ = *hello;
            version_ = version;
            step_ = Step::Challenge;
        }
        break;
    case Step::Challenge:
        if (const auto* challenge = std::get_if<Challenge>(control)) {
            const auto proof = serverProof(token, hello_.clientNonce, challenge->serverNonce);
            if (proofMatches(proof, challenge->serverProof)) {
                serverNonce_ = challenge->serverNonce;
                step_ = Step::Auth;
            }
        }
        break;
    case Step::Auth:
        if (const auto* auth = std::get_if<Auth>(control)) {
            const auto proof = clientProof(token, hello_.clientNonce, serverNonce_);
            if (proofMatches(proof, auth->clientProof)) {
                step_ = Step::AuthOk;
            }
        }
        break;
    case Step::AuthOk:
        if (const auto* ok = std::get_if<AuthOk>(control)) {
            result = Negotiated{version, std::move(hello_.pluginVersion), ok->bridgeSessionId};
            step_ = Step::Established;
        }
        break;
    case Step::Established:
    case Step::Failed:
        break;
    }
    return step_ != Step::Failed;
}

}  // namespace ts_overlay::protocol
