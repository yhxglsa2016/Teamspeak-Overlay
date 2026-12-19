#include "protocol/protocol.h"

#include <algorithm>
#include <cstdio>
#include <map>
#include <utility>
#include <fstream>
#include <sstream>
#include <stdexcept>
#include <string>
#include <vector>

using namespace ts_overlay::protocol;

namespace {

class TestFailure : public std::runtime_error {
public:
    explicit TestFailure(const std::string& message) : std::runtime_error(message) {}
};

void check(bool condition, const std::string& message) {
    if (!condition) {
        throw TestFailure(message);
    }
}

std::string readFixture(const std::string& name) {
    const std::string path = std::string(TS_OVERLAY_BRIDGE_FIXTURE_DIR) + "/" + name;
    std::ifstream stream(path, std::ios::binary);
    if (!stream) {
        throw TestFailure("无法打开夹具文件: " + path);
    }
    std::ostringstream buffer;
    buffer << stream.rdbuf();
    return buffer.str();
}

JsonValue loadFixture(const std::string& name) {
    JsonValue root;
    if (!parseJson(readFixture(name), root) || root.type != JsonType::Object) {
        throw TestFailure("夹具不是合法 JSON 对象: " + name);
    }
    return root;
}

const JsonValue& arrayField(const JsonValue& object, const char* name) {
    const JsonValue* value = object.find(name);
    if (value == nullptr || value->type != JsonType::Array) {
        throw TestFailure(std::string("夹具缺少数组字段: ") + name);
    }
    return *value;
}

std::string stringField(const JsonValue& object, const char* name) {
    const JsonValue* value = object.find(name);
    if (value == nullptr || value->type != JsonType::String) {
        throw TestFailure(std::string("夹具缺少字符串字段: ") + name);
    }
    return value->text;
}

std::optional<std::string> optionalStringField(const JsonValue& object, const char* name) {
    const JsonValue* value = object.find(name);
    if (value == nullptr) {
        return std::nullopt;
    }
    if (value->type != JsonType::String) {
        throw TestFailure(std::string("夹具字符串字段类型非法: ") + name);
    }
    return value->text;
}

std::optional<std::uint64_t> optionalU64Field(const JsonValue& object, const char* name) {
    const JsonValue* value = object.find(name);
    if (value == nullptr) {
        return std::nullopt;
    }
    if (value->type != JsonType::Number) {
        throw TestFailure(std::string("夹具数字字段类型非法: ") + name);
    }
    std::uint64_t parsed = 0;
    if (!parseU64Number(value->text, parsed)) {
        throw TestFailure(std::string("夹具数字字段非法: ") + name);
    }
    return parsed;
}

bool optionalBoolField(const JsonValue& object, const char* name, bool fallback) {
    const JsonValue* value = object.find(name);
    if (value == nullptr) {
        return fallback;
    }
    if (value->type != JsonType::Bool) {
        throw TestFailure(std::string("夹具布尔字段类型非法: ") + name);
    }
    return value->boolean;
}

void testMessagesFixture() {
    const JsonValue root = loadFixture("messages.json");
    const JsonValue& valid = arrayField(root, "messages");
    check(!valid.array.empty(), "messages 夹具为空");
    for (const JsonValue& entry : valid.array) {
        const std::string name = stringField(entry, "name");
        const std::string line = stringField(entry, "line");
        Message message;
        ProtocolError error = ProtocolError::InvalidField;
        check(decodeMessage(line, message, error),
              "用例 " + name + " 解析失败: " + errorCode(error));
        check(encodeMessage(message) == line, "用例 " + name + " 规范化编码不一致");
    }

    const JsonValue& invalid = arrayField(root, "invalid");
    check(!invalid.array.empty(), "invalid 夹具为空");
    for (const JsonValue& entry : invalid.array) {
        const std::string name = stringField(entry, "name");
        const std::string line = stringField(entry, "line");
        const std::string expected = stringField(entry, "expectedError");
        Message message;
        ProtocolError error = ProtocolError::InvalidField;
        check(!decodeMessage(line, message, error), "用例 " + name + " 本应被拒绝");
        check(expected == errorCode(error),
              "用例 " + name + " 错误码不一致: " + errorCode(error));
    }
}

void testStreamFixture() {
    const JsonValue root = loadFixture("b01_stream.json");
    check(optionalU64Field(root, "maxFrameBytes").value_or(0) ==
              static_cast<std::uint64_t>(kMaxFrameBytes),
          "maxFrameBytes 与协议常量不一致");
    const JsonValue& cases = arrayField(root, "cases");
    check(!cases.array.empty(), "stream 夹具为空");

    for (const JsonValue& entry : cases.array) {
        const std::string name = stringField(entry, "name");
        const JsonValue& chunks = arrayField(entry, "chunks");
        const JsonValue& expectedFrames = arrayField(entry, "expectedFrames");
        const std::optional<std::string> expectedError =
            optionalStringField(entry, "expectedError");
        const std::optional<std::uint64_t> errorAfter =
            optionalU64Field(entry, "errorAfterChunkIndex");
        const std::optional<std::string> finishError = optionalStringField(entry, "finishError");

        FrameDecoder decoder;
        std::vector<std::string> frames;
        bool hitError = false;
        for (std::size_t index = 0; index < chunks.array.size(); ++index) {
            const JsonValue& chunkValue = chunks.array[index];
            check(chunkValue.type == JsonType::String, "用例 " + name + " chunk 必须是字符串");
            std::vector<std::uint8_t> bytes;
            check(decodeHexLower(chunkValue.text, bytes),
                  "用例 " + name + " chunk 十六进制非法");
            std::vector<Message> decoded;
            ProtocolError error = ProtocolError::InvalidField;
            if (decoder.feed(bytes, decoded, error)) {
                check(!hitError, "用例 " + name + " 出错后仍产出帧");
                for (const Message& message : decoded) {
                    frames.push_back(encodeMessage(message));
                }
            } else {
                check(errorAfter.has_value() && *errorAfter == static_cast<std::uint64_t>(index),
                      "用例 " + name + " 错误位置不一致");
                check(expectedError.has_value() && *expectedError == errorCode(error),
                      "用例 " + name + " 错误码不一致: " + errorCode(error));
                hitError = true;
                break;
            }
        }

        if (expectedError) {
            check(hitError, "用例 " + name + " 应返回错误");
        } else {
            check(!hitError, "用例 " + name + " 不应返回错误");
        }
        check(frames.size() == expectedFrames.array.size(), "用例 " + name + " 帧数量不一致");
        for (std::size_t i = 0; i < frames.size(); ++i) {
            check(expectedFrames.array[i].type == JsonType::String, "expectedFrames 元素类型非法");
            check(frames[i] == expectedFrames.array[i].text,
                  "用例 " + name + " 第 " + std::to_string(i) + " 帧不一致");
        }

        if (finishError) {
            ProtocolError error = ProtocolError::InvalidField;
            check(!decoder.finish(error), "用例 " + name + " finish 应失败");
            check(*finishError == errorCode(error), "用例 " + name + " finish 错误码不一致");
        } else if (!expectedError) {
            ProtocolError error = ProtocolError::InvalidField;
            check(decoder.finish(error), "用例 " + name + " finish 不应失败");
        }
    }
}

void testSnapshotFixture() {
    const JsonValue root = loadFixture("b01_snapshot.json");
    check(optionalU64Field(root, "maxSnapshotBytes").value_or(0) ==
              static_cast<std::uint64_t>(kMaxSnapshotBytes),
          "maxSnapshotBytes 与协议常量不一致");
    check(optionalU64Field(root, "maxSnapshotChunks").value_or(0) ==
              static_cast<std::uint64_t>(kMaxSnapshotChunks),
          "maxSnapshotChunks 与协议常量不一致");
    const std::string expectedBridge = stringField(root, "expectedBridgeSessionId");
    const std::string expectedVoiceText = stringField(root, "expectedVoiceSessionId");
    std::uint64_t expectedVoice = 0;
    check(parseU64Number(expectedVoiceText, expectedVoice), "expectedVoiceSessionId 非法");
    const std::string expectedPayload = stringField(root, "snapshotPayloadJson");
    const JsonValue& cases = arrayField(root, "cases");
    check(!cases.array.empty(), "snapshot 夹具为空");

    for (const JsonValue& entry : cases.array) {
        const std::string name = stringField(entry, "name");
        const JsonValue& frameLines = arrayField(entry, "frames");
        const bool expectComplete = optionalBoolField(entry, "expectComplete", false);
        const std::optional<std::string> expectError = optionalStringField(entry, "expectError");
        const std::optional<std::string> expectFinishError =
            optionalStringField(entry, "expectFinishError");
        const std::optional<std::uint64_t> errorFrameIndex =
            optionalU64Field(entry, "errorFrameIndex");

        SnapshotReassembler reassembler;
        std::vector<ReassembledSnapshot> completedSnapshots;
        bool hitError = false;
        for (std::size_t index = 0; index < frameLines.array.size(); ++index) {
            check(frameLines.array[index].type == JsonType::String,
                  "用例 " + name + " frames 元素必须是字符串");
            Message message;
            ProtocolError error = ProtocolError::InvalidField;
            check(decodeMessage(frameLines.array[index].text, message, error),
                  "用例 " + name + " 分片帧解析失败");
            const SnapshotChunk* chunk = std::get_if<SnapshotChunk>(&message);
            check(chunk != nullptr, "用例 " + name + " 帧不是 snapshot_chunk");
            std::optional<ReassembledSnapshot> completed;
            if (reassembler.push(*chunk, completed, error)) {
                if (completed) {
                    completedSnapshots.push_back(std::move(*completed));
                }
            } else {
                check(errorFrameIndex.has_value() &&
                          *errorFrameIndex == static_cast<std::uint64_t>(index),
                      "用例 " + name + " 错误帧序号不一致");
                check(expectError.has_value() && *expectError == errorCode(error),
                      "用例 " + name + " 错误码不一致: " + errorCode(error));
                hitError = true;
                break;
            }
        }

        if (expectComplete) {
            check(!hitError, "用例 " + name + " 不应失败");
            check(completedSnapshots.size() == 1U, "用例 " + name + " 应完成一次重组");
            const ReassembledSnapshot& snapshot = completedSnapshots[0];
            check(snapshot.bridgeSessionId == expectedBridge,
                  "用例 " + name + " bridgeSessionId 不一致");
            check(snapshot.voiceSessionId == expectedVoice,
                  "用例 " + name + " voiceSessionId 不一致");
            check(encodeSnapshotPayload(snapshot.payload) == expectedPayload,
                  "用例 " + name + " 重组负载不一致");
            ProtocolError error = ProtocolError::InvalidField;
            check(reassembler.finish(error), "用例 " + name + " 完成后不应残留分片");
        } else if (expectError) {
            check(hitError, "用例 " + name + " 应返回错误");
            check(completedSnapshots.empty(), "用例 " + name + " 不应完成重组");
            ProtocolError error = ProtocolError::InvalidField;
            check(reassembler.finish(error), "用例 " + name + " 失败后应重置分片状态");
        }
        if (expectFinishError) {
            ProtocolError error = ProtocolError::InvalidField;
            check(!reassembler.finish(error), "用例 " + name + " finish 应失败");
            check(*expectFinishError == errorCode(error), "用例 " + name + " finish 错误码不一致");
        }
    }
}

void testAuthFixture() {
    const JsonValue root = loadFixture("b02_auth_vectors.json");

    for (const JsonValue& vector : arrayField(root, "sha256").array) {
        const std::string name = stringField(vector, "name");
        std::vector<std::uint8_t> input;
        check(decodeHexLower(stringField(vector, "inputHex"), input),
              "SHA-256 用例 " + name + " 输入非法");
        const std::string expected = stringField(vector, "digest");
        check(toHexLower(sha256(input)) == expected, "SHA-256 用例 " + name + " 不一致");
    }

    for (const JsonValue& vector : arrayField(root, "hmacSha256").array) {
        const std::string name = stringField(vector, "name");
        std::vector<std::uint8_t> key;
        std::vector<std::uint8_t> message;
        check(decodeHexLower(stringField(vector, "keyHex"), key),
              "HMAC 用例 " + name + " key 非法");
        check(decodeHexLower(stringField(vector, "messageHex"), message),
              "HMAC 用例 " + name + " message 非法");
        const std::string expected = stringField(vector, "mac");
        check(toHexLower(hmacSha256(key, message)) == expected,
              "HMAC-SHA256 用例 " + name + " 不一致");
    }

    const JsonValue& vectors = arrayField(root, "handshakeVectors");
    check(!vectors.array.empty(), "handshakeVectors 为空");
    for (const JsonValue& vector : vectors.array) {
        const std::string name = stringField(vector, "name");
        std::vector<std::uint8_t> token;
        check(decodeHexLower(stringField(vector, "tokenHex"), token),
              "鉴权用例 " + name + " token 非法");
        const std::string clientNonce = stringField(vector, "clientNonce");
        const std::string serverNonce = stringField(vector, "serverNonce");
        const std::string serverCanonical = stringField(vector, "serverCanonical");
        const std::string clientCanonical = stringField(vector, "clientCanonical");
        const std::string expectedServer = stringField(vector, "serverProof");
        const std::string expectedClient = stringField(vector, "clientProof");

        check(serverCanonical == clientNonce + ":" + serverNonce,
              "用例 " + name + " 服务端原文拼接不一致");
        check(clientCanonical == serverNonce + ":" + clientNonce,
              "用例 " + name + " 客户端原文拼接不一致");
        check(serverProof(token, clientNonce, serverNonce) == expectedServer,
              "用例 " + name + " serverProof 不一致");
        check(clientProof(token, clientNonce, serverNonce) == expectedClient,
              "用例 " + name + " clientProof 不一致");
        check(toHexLower(hmacSha256(token, serverCanonical)) == expectedServer,
              "用例 " + name + " 服务端 HMAC 原文不一致");
        check(toHexLower(hmacSha256(token, clientCanonical)) == expectedClient,
              "用例 " + name + " 客户端 HMAC 原文不一致");
        check(serverProof(token, serverNonce, clientNonce) != expectedServer,
              "用例 " + name + " 错误原文不应通过");
        check(clientProof(token, clientNonce, serverNonce) != expectedServer,
              "用例 " + name + " 证明方向不应混用");
    }
}


using FixtureFrames = std::map<std::string, std::string>;

FixtureFrames v2Frames(const JsonValue& fixture) {
    FixtureFrames frames;
    for (const auto& entry : arrayField(fixture, "frames").array) {
        check(frames.emplace(stringField(entry, "name"), stringField(entry, "line")).second,
              "duplicate fixture frame name");
    }
    return frames;
}

ConnectionFrame v2Connection(const std::string& line) {
    BridgeFrame frame;
    ProtocolError error{};
    check(decodeBridgeFrame(line, Version::V2, frame, error), "expected valid connection frame");
    const auto* message = std::get_if<V2Message>(&frame);
    check(message && std::holds_alternative<ConnectionFrame>(*message), "expected connection type");
    return std::move(std::get<ConnectionFrame>(*message));
}

void testV2FramesAndNegotiation() {
    const auto fixture = loadFixture("v2_protocol.json");
    const auto frames = v2Frames(fixture);
    for (const auto& [name, line] : frames) {
        BridgeFrame frame;
        ProtocolError error{};
        std::string encoded;
        check(decodeBridgeFrame(line, std::nullopt, frame, error), name + ": invalid frame");
        check(encodeBridgeFrame(frame, encoded, error) && encoded == line, name + ": encoding");
        check(encodeBridgeLine(frame, encoded, error) && encoded == line + '\n', name + ": LF");
    }
    for (const auto& entry : arrayField(fixture, "invalid").array) {
        const auto line = stringField(entry, "line");
        const auto name = stringField(entry, "name");
        const auto expected = stringField(entry, "error");
        ProtocolError error{};
        BridgeFrame frame;
        check(!decodeBridgeFrame(line, std::nullopt, frame, error), name + ": must reject");
        check(errorCode(error) == expected, name + ": got " + errorCode(error) + ", expected " + expected);
        ReceivedFrame received;
        const bool local = decodeReceived(line, std::nullopt, received, error) &&
                           std::holds_alternative<InvalidConnectionData>(received);
        check(local == optionalBoolField(entry, "local", false), name + ": invalid local classification");
    }

    const auto auth = loadFixture("b02_auth_vectors.json");
    const auto& vector = arrayField(auth, "handshakeVectors").array.front();
    std::vector<std::uint8_t> token;
    check(decodeHexLower(stringField(vector, "tokenHex"), token), "bad fixture token");
    for (const auto& entry : arrayField(fixture, "handshake").array) {
        const auto name = stringField(entry, "name");
        auto negotiation = stringField(entry, "role") == "server" ? Negotiation::server()
                                                                : Negotiation::v2Plugin();
        std::optional<Negotiated> negotiated;
        ProtocolError error{};
        bool ok = false;
        for (const auto& frameName : arrayField(entry, "frames").array) {
            ok = negotiation.observeLine(frames.at(frameName.text), token, negotiated, error);
            if (!ok) {
                break;
            }
        }
        if (const auto invalidLast = optionalStringField(entry, "invalidLast")) {
            check(ok, name + ": premature failure");
            const auto& invalid = arrayField(fixture, "invalid").array;
            const auto target = std::find_if(invalid.begin(), invalid.end(), [&](const auto& item) {
                return stringField(item, "name") == *invalidLast;
            });
            check(target != invalid.end(), name + ": missing invalid fixture");
            ok = negotiation.observeLine(stringField(*target, "line"), token, negotiated, error);
        }
        if (const auto expected = optionalStringField(entry, "error")) {
            check(!ok && errorCode(error) == *expected, name + ": expected handshake rejection");
            for (const auto* retry : {"hello_v1", "hello_v2"}) {
                check(!negotiation.observeLine(frames.at(retry), token, negotiated, error),
                      name + ": failed handshake accepted a retry");
            }
        } else {
            check(ok && negotiated, name + ": expected negotiated session");
            check(static_cast<std::uint64_t>(negotiated->protocolVersion) ==
                      optionalU64Field(entry, "version").value(),
                  name + ": wrong protocol version");
            check(negotiated->pluginVersion == stringField(entry, "pluginVersion") &&
                      negotiated->bridgeSessionId == "synthetic",
                  name + ": wrong negotiated metadata");
        }
    }
    BridgeFrame frame;
    ProtocolError error{};
    check(!decodeBridgeFrame(frames.at("hello_v1"), Version::V2, frame, error) &&
              error == ProtocolError::UnsupportedVersion,
          "wrong fixed version was accepted");
}

void testV2ReassemblyAndConnectionIdentity() {
    const auto fixture = loadFixture("v2_protocol.json");
    const auto frames = v2Frames(fixture);
    for (const auto& entry : arrayField(fixture, "reassembly").array) {
        const auto name = stringField(entry, "name");
        ChunkAssembler assembler;
        std::vector<std::string> completed;
        ProtocolError error{};
        bool ok = true;
        for (const auto& frameName : arrayField(entry, "frames").array) {
            const auto frame = v2Connection(frames.at(frameName.text));
            if (std::holds_alternative<ConnectionRemoved>(frame.data)) {
                assembler.discardConnection(frame.header.bridgeSessionId, frame.header.connectionId);
                continue;
            }
            std::optional<SnapshotPayload> snapshot;
            ok = assembler.push(frame, snapshot, error);
            if (!ok) {
                break;
            }
            if (snapshot) {
                check(snapshot->members.size() == 1U && snapshot->members.front().clientId == 7U,
                      name + ": missing synthetic client");
                completed.push_back(std::to_string(snapshot->connectionId));
            }
        }
        if (ok) {
            ok = assembler.finish(error);
        }
        const auto& expected = arrayField(entry, "complete").array;
        check(completed.size() == expected.size(), name + ": wrong completed count");
        for (std::size_t index = 0; index < expected.size(); ++index) {
            check(completed[index] == expected[index].text, name + ": wrong snapshot connection");
        }
        if (const auto expectedError = optionalStringField(entry, "error")) {
            check(!ok && errorCode(error) == *expectedError, name + ": wrong reassembly error");
        } else {
            check(ok, name + ": failed to assemble");
        }
    }

    const auto& names = arrayField(fixture, "sameClientDeltas").array;
    const auto a = v2Connection(frames.at(names.at(0).text));
    const auto b = v2Connection(frames.at(names.at(1).text));
    check(std::get<DeltaPayload>(a.data).clientId == std::get<DeltaPayload>(b.data).clientId &&
              a.header.connectionId != b.header.connectionId, "client identity must be connection scoped");
}

void testV2WireBudget(const JsonValue& fixture) {
    const auto frames = v2Frames(fixture);
    const auto& stream = *fixture.find("stream");
    const auto lineTemplate = stringField(stream, "template");
    const auto escaped = stringField(stream, "escapedUnit");
    const auto prefix = stringField(stream, "utf8Prefix");
    const auto filler = stringField(stream, "filler");
    for (const auto& value : arrayField(stream, "jsonBytes").array) {
        std::uint64_t size = 0;
        check(parseU64Number(value.text, size), "invalid frame size fixture");
        const auto room = static_cast<std::size_t>(size) - lineTemplate.size() - prefix.size();
        const auto start = lineTemplate.size() - 2U;
        auto line = lineTemplate.substr(0, start) + prefix;
        for (std::size_t index = 0; index < room / escaped.size(); ++index) {
            line += escaped;
        }
        check(filler.size() == 1U, "invalid filler");
        line += std::string(room % escaped.size(), filler.front());
        line += lineTemplate.substr(start);
        check(line.size() == size, "incorrect boundary fixture size");
        const auto split = start + 1U;
        FrameDecoder decoder;
        std::vector<ReceivedFrame> decoded;
        ProtocolError error{};
        const auto* bytes = reinterpret_cast<const std::uint8_t*>(line.data());
        check(decoder.feedReceived(bytes, split, Version::V2, decoded, error) && decoded.empty(),
              "split UTF-8 accepted prematurely");
        if (size == kMaxFrameBytes) {
            const auto rest = line.substr(split) + '\n' + frames.at(stringField(stream, "sticky")) + '\n';
            check(decoder.feedReceived(reinterpret_cast<const std::uint8_t*>(rest.data()),
                                       rest.size(), Version::V2, decoded, error),
                  "exact boundary or sticky frame rejected");
            check(decoded.size() == 2U && decoder.pendingBytes() == 0U, "expected two complete frames");
            auto frame = std::get<BridgeFrame>(std::move(decoded.front()));
            std::string encoded;
            check(encodeBridgeLine(frame, encoded, error) && encoded.size() == kMaxWireBytes,
                  "expected exact 65,537-byte wire line");
            auto& chunk = std::get<ChunkData>(std::get<ConnectionFrame>(std::get<V2Message>(frame)).data);
            chunk.data += stringField(stream, "dataUnit");
            check(!encodeBridgeFrame(frame, encoded, error) && error == ProtocolError::FrameTooLarge,
                  "encoding oversized escaped chunk succeeded");
            check(decoder.finish(error), "complete stream did not finish cleanly");
        } else {
            check(!decoder.feedReceived(bytes + split, line.size() - split, Version::V2, decoded, error) &&
                      error == ProtocolError::FrameTooLarge, "oversized line accepted without LF");
            check(!decoder.finish(error) && error == ProtocolError::DecoderFailed,
                  "decoder accepted data after failing");
        }
    }
}

void testV2SnapshotBudget(const JsonValue& fixture) {
    const auto& budget = *fixture.find("snapshotBudget");
    const auto payloadTemplate = stringField(budget, "payload");
    const auto insertion = payloadTemplate.find(stringField(budget, "insertBefore"));
    const auto count = static_cast<std::uint32_t>(optionalU64Field(budget, "chunkCount").value());
    for (const auto& value : arrayField(budget, "bytes").array) {
        std::uint64_t size = 0;
        check(parseU64Number(value.text, size), "invalid snapshot size fixture");
        auto payload = payloadTemplate;
        payload.insert(insertion, static_cast<std::size_t>(size) - payload.size(), 'z');
        ChunkAssembler assembler;
        std::size_t start = 0;
        ProtocolError error{};
        for (std::uint32_t index = 0; index < count; ++index) {
            auto end = static_cast<std::size_t>((index + 1U) * size / count);
            while (end < payload.size() && (static_cast<unsigned char>(payload[end]) & 0xC0U) == 0x80U) {
                ++end;
            }
            const BridgeFrame frame = V2Message{ConnectionFrame{
                {"synthetic", 2, 1, 1, index + 1U, std::nullopt},
                ChunkData{index, count, payload.substr(start, end - start)},
            }};
            start = end;
            std::string line;
            check(encodeBridgeFrame(frame, line, error), "failed to encode budget test chunk");
            std::optional<SnapshotPayload> snapshot;
            const bool ok = assembler.push(v2Connection(line), snapshot, error);
            if (index + 1U < count) {
                check(ok && !snapshot, "snapshot rejected or completed early");
            } else if (size == kMaxSnapshotBytes) {
                check(ok && snapshot && encodeSnapshotPayload(*snapshot) == payload,
                      "exact snapshot boundary was not reconstructed");
            } else {
                check(!ok && error == ProtocolError::SnapshotTooLarge,
                      "oversized snapshot was not rejected");
            }
        }
        check(assembler.finish(error), "reassembly must clear completed or failed snapshot");
    }
}

}  // namespace

int main() {
    try {
        testMessagesFixture();
        testStreamFixture();
        testSnapshotFixture();
        testAuthFixture();
        testV2FramesAndNegotiation();
        testV2ReassemblyAndConnectionIdentity();
        const auto v2Fixture = loadFixture("v2_protocol.json");
        testV2WireBudget(v2Fixture);
        testV2SnapshotBudget(v2Fixture);
        std::printf("All bridge protocol fixture tests passed.\n");
        return 0;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Bridge protocol test failed: %s\n", error.what());
        return 1;
    }
}
