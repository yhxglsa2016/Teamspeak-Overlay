#include "protocol/protocol.h"

#include <cstdio>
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

}  // namespace

int main() {
    try {
        testMessagesFixture();
        testStreamFixture();
        testSnapshotFixture();
        testAuthFixture();
        std::printf("All bridge protocol fixture tests passed.\n");
        return 0;
    } catch (const std::exception& error) {
        std::fprintf(stderr, "Bridge protocol test failed: %s\n", error.what());
        return 1;
    }
}
