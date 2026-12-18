use std::path::PathBuf;

use serde_json::Value;

use super::auth::decode_hex_lower;
use super::*;

fn fixture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../docs/fixtures/bridge")
        .join(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("读取桥接夹具 {} 失败: {error}", path.display()));
    serde_json::from_str(&text).expect("桥接夹具必须是合法 JSON")
}

fn hex_bytes(value: &str) -> Vec<u8> {
    decode_hex_lower(value).expect("夹具十六进制数据非法")
}

fn string_array(value: &Value, name: &str) -> Vec<String> {
    value[name]
        .as_array()
        .unwrap_or_else(|| panic!("夹具缺少数组字段 {name}"))
        .iter()
        .map(|item| item.as_str().expect("数组元素必须是字符串").to_owned())
        .collect()
}

#[test]
fn message_fixture_round_trips_canonically_and_rejects_invalid_frames() {
    let root = fixture("messages.json");
    let valid = root["messages"].as_array().expect("messages 必须是数组");
    assert!(!valid.is_empty());
    for case in valid {
        let name = case["name"].as_str().expect("缺少用例名");
        let line = case["line"].as_str().expect("缺少 line");
        assert!(line.len() <= MAX_FRAME_BYTES, "用例 {name} 超出单帧上限");
        let message =
            decode_frame_str(line).unwrap_or_else(|error| panic!("用例 {name} 解析失败: {error}"));
        assert_eq!(
            encode_message(&message),
            line,
            "用例 {name} 规范化编码不一致"
        );
        assert_eq!(
            decode_frame(line.as_bytes()).expect("字节解码应当成功"),
            message,
            "用例 {name} 字节与字符串解码结果不一致"
        );
    }

    let invalid = root["invalid"].as_array().expect("invalid 必须是数组");
    assert!(!invalid.is_empty());
    for case in invalid {
        let name = case["name"].as_str().expect("缺少用例名");
        let line = case["line"].as_str().expect("缺少 line");
        let expected = case["expectedError"].as_str().expect("缺少 expectedError");
        let error = decode_frame_str(line).expect_err(&format!("用例 {name} 本应被拒绝"));
        assert_eq!(error.code(), expected, "用例 {name} 错误码不一致");
    }
}

#[test]
fn stream_fixture_handles_split_sticky_invalid_and_oversized_frames() {
    let root = fixture("b01_stream.json");
    assert_eq!(root["maxFrameBytes"].as_u64(), Some(MAX_FRAME_BYTES as u64));
    let cases = root["cases"].as_array().expect("cases 必须是数组");
    assert!(!cases.is_empty());

    for case in cases {
        let name = case["name"].as_str().expect("缺少用例名");
        let chunks = string_array(case, "chunks");
        let expected_frames = string_array(case, "expectedFrames");
        let expected_error = case.get("expectedError").and_then(Value::as_str);
        let error_after = case.get("errorAfterChunkIndex").and_then(Value::as_u64);

        let mut decoder = FrameDecoder::default();
        let mut frames = Vec::new();
        let mut hit_error = false;
        for (index, chunk_hex) in chunks.iter().enumerate() {
            let chunk = hex_bytes(chunk_hex);
            match decoder.feed(&chunk) {
                Ok(messages) => {
                    assert!(!hit_error, "用例 {name} 出错后不应继续产出帧");
                    for message in messages {
                        frames.push(encode_message(&message));
                    }
                }
                Err(error) => {
                    assert_eq!(
                        error_after,
                        Some(index as u64),
                        "用例 {name} 错误发生在第 {index} 块"
                    );
                    assert_eq!(
                        Some(error.code()),
                        expected_error,
                        "用例 {name} 错误码不一致"
                    );
                    hit_error = true;
                }
            }
        }
        if expected_error.is_some() {
            assert!(hit_error, "用例 {name} 应返回错误");
        } else {
            assert!(!hit_error, "用例 {name} 不应返回错误");
        }
        assert_eq!(frames, expected_frames, "用例 {name} 帧序列不一致");

        if let Some(finish_error) = case.get("finishError").and_then(Value::as_str) {
            let error = decoder.finish().expect_err("应当报告未完成帧");
            assert_eq!(
                error.code(),
                finish_error,
                "用例 {name} finish 错误码不一致"
            );
        } else if expected_error.is_none() {
            assert!(decoder.finish().expect("finish 不应失败").is_empty());
        }
    }
}

#[test]
fn snapshot_fixture_reassembles_and_rejects_invalid_chunk_sequences() {
    let root = fixture("b01_snapshot.json");
    assert_eq!(
        root["maxSnapshotBytes"].as_u64(),
        Some(MAX_SNAPSHOT_BYTES as u64)
    );
    assert_eq!(
        root["maxSnapshotChunks"].as_u64(),
        Some(MAX_SNAPSHOT_CHUNKS as u64)
    );
    let expected_bridge = root["expectedBridgeSessionId"]
        .as_str()
        .expect("缺少会话 ID");
    let expected_voice: u64 = root["expectedVoiceSessionId"]
        .as_str()
        .expect("缺少语音会话 ID")
        .parse()
        .expect("语音会话 ID 非法");
    let expected_payload = root["snapshotPayloadJson"]
        .as_str()
        .expect("缺少 snapshotPayloadJson");
    let cases = root["cases"].as_array().expect("cases 必须是数组");
    assert!(!cases.is_empty());

    for case in cases {
        let name = case["name"].as_str().expect("缺少用例名");
        let frame_lines = string_array(case, "frames");
        let expect_complete = case["expectComplete"].as_bool().unwrap_or(false);
        let expect_error = case.get("expectError").and_then(Value::as_str);
        let expect_finish_error = case.get("expectFinishError").and_then(Value::as_str);
        let error_frame_index = case.get("errorFrameIndex").and_then(Value::as_u64);

        let mut reassembler = SnapshotReassembler::new();
        let mut completed = Vec::new();
        let mut hit_error = false;
        for (index, line) in frame_lines.iter().enumerate() {
            let Message::SnapshotChunk(chunk) =
                decode_frame_str(line).unwrap_or_else(|_| panic!("用例 {name} 分片帧非法"))
            else {
                panic!("用例 {name} 第 {index} 帧不是 snapshot_chunk");
            };
            match reassembler.push(&chunk) {
                Ok(Some(snapshot)) => completed.push(snapshot),
                Ok(None) => {}
                Err(error) => {
                    assert_eq!(
                        error_frame_index,
                        Some(index as u64),
                        "用例 {name} 错误帧序号不一致"
                    );
                    assert_eq!(Some(error.code()), expect_error, "用例 {name} 错误码不一致");
                    hit_error = true;
                    break;
                }
            }
        }

        if expect_complete {
            assert!(!hit_error, "用例 {name} 不应失败");
            assert_eq!(completed.len(), 1, "用例 {name} 应完成一次重组");
            let snapshot = &completed[0];
            assert_eq!(snapshot.bridge_session_id, expected_bridge);
            assert_eq!(snapshot.voice_session_id, expected_voice);
            assert_eq!(
                encode_snapshot_payload(&snapshot.payload),
                expected_payload,
                "用例 {name} 重组负载不一致"
            );
            reassembler.finish().expect("完成后不应残留分片");
        } else if expect_error.is_some() {
            assert!(hit_error, "用例 {name} 应返回错误");
            assert!(completed.is_empty(), "用例 {name} 不应完成重组");
            reassembler.finish().expect("失败后应重置分片状态");
        }
        if let Some(finish_error) = expect_finish_error {
            let error = reassembler.finish().expect_err("缺少分片时 finish 应失败");
            assert_eq!(
                error.code(),
                finish_error,
                "用例 {name} finish 错误码不一致"
            );
        }
    }
}

#[test]
fn auth_fixture_matches_sha256_hmac_and_bidirectional_proofs() {
    let root = fixture("b02_auth_vectors.json");

    for vector in root["sha256"].as_array().expect("sha256 必须是数组") {
        let name = vector["name"].as_str().expect("缺少用例名");
        let input = hex_bytes(vector["inputHex"].as_str().expect("缺少 inputHex"));
        let digest = vector["digest"].as_str().expect("缺少 digest");
        assert_eq!(
            to_hex_lower(&sha256(&input)),
            digest,
            "SHA-256 用例 {name} 不一致"
        );
    }

    for vector in root["hmacSha256"]
        .as_array()
        .expect("hmacSha256 必须是数组")
    {
        let name = vector["name"].as_str().expect("缺少用例名");
        let key = hex_bytes(vector["keyHex"].as_str().expect("缺少 keyHex"));
        let message = hex_bytes(vector["messageHex"].as_str().expect("缺少 messageHex"));
        let mac = vector["mac"].as_str().expect("缺少 mac");
        assert_eq!(
            to_hex_lower(&hmac_sha256(&key, &message)),
            mac,
            "HMAC-SHA256 用例 {name} 不一致"
        );
    }

    let vectors = root["handshakeVectors"]
        .as_array()
        .expect("handshakeVectors 必须是数组");
    assert!(!vectors.is_empty());
    for vector in vectors {
        let name = vector["name"].as_str().expect("缺少用例名");
        let token = hex_bytes(vector["tokenHex"].as_str().expect("缺少 tokenHex"));
        let client_nonce = vector["clientNonce"].as_str().expect("缺少 clientNonce");
        let server_nonce = vector["serverNonce"].as_str().expect("缺少 serverNonce");
        let server_canonical = vector["serverCanonical"]
            .as_str()
            .expect("缺少 serverCanonical");
        let client_canonical = vector["clientCanonical"]
            .as_str()
            .expect("缺少 clientCanonical");
        let server_expected = vector["serverProof"].as_str().expect("缺少 serverProof");
        let client_expected = vector["clientProof"].as_str().expect("缺少 clientProof");

        assert_eq!(
            server_canonical,
            format!("{client_nonce}:{server_nonce}"),
            "用例 {name} 服务端原文拼接不一致"
        );
        assert_eq!(
            client_canonical,
            format!("{server_nonce}:{client_nonce}"),
            "用例 {name} 客户端原文拼接不一致"
        );
        assert_eq!(
            server_proof(&token, client_nonce, server_nonce),
            server_expected
        );
        assert_eq!(
            client_proof(&token, client_nonce, server_nonce),
            client_expected
        );
        assert_eq!(
            to_hex_lower(&hmac_sha256(&token, server_canonical.as_bytes())),
            server_expected
        );
        assert_eq!(
            to_hex_lower(&hmac_sha256(&token, client_canonical.as_bytes())),
            client_expected
        );
        assert_ne!(
            server_proof(&token, server_nonce, client_nonce),
            server_expected,
            "用例 {name} 错误原文不应通过"
        );
        assert_ne!(
            client_proof(&token, client_nonce, server_nonce),
            server_expected,
            "用例 {name} 方向不应混用"
        );
    }
}
