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

#[test]
fn v2_shared_frames_and_negotiation() {
    use super::v2::*;

    let vectors = fixture("v2_protocol.json");
    let frames = v2_fixture_frames(&vectors);
    for (name, line) in &frames {
        let frame = decode(line.as_bytes(), None).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(encode(&frame).unwrap(), *line, "{name}");
        assert_eq!(encode_line(&frame).unwrap(), format!("{line}\n"), "{name}");
    }
    for case in vectors["invalid"].as_array().unwrap() {
        let line = case["line"].as_str().unwrap().as_bytes();
        let error = decode(line, None).unwrap_err();
        assert_eq!(error.code(), case["error"], "{}", case["name"]);
        assert_eq!(
            matches!(
                decode_received(line, None),
                Ok(ReceivedFrame::InvalidConnectionData { .. })
            ),
            case["local"].as_bool().unwrap(),
            "{}",
            case["name"],
        );
    }

    let auth = fixture("b02_auth_vectors.json");
    let token: [u8; 32] = hex_bytes(auth["handshakeVectors"][0]["tokenHex"].as_str().unwrap())
        .try_into()
        .unwrap();
    for case in vectors["handshake"].as_array().unwrap() {
        let mut state = if case["role"] == "server" {
            Negotiation::server()
        } else {
            Negotiation::v2_plugin()
        };
        let mut result = Ok(None);
        for name in string_array(case, "frames") {
            result = state.observe_line(frames[name.as_str()].as_bytes(), &token);
            if result.is_err() {
                break;
            }
        }
        if let Some(name) = case["invalidLast"].as_str() {
            assert!(result.is_ok());
            let invalid = vectors["invalid"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["name"] == name)
                .unwrap();
            result = state.observe_line(invalid["line"].as_str().unwrap().as_bytes(), &token);
        }
        if let Some(expected) = case["error"].as_str() {
            assert_eq!(result.unwrap_err().code(), expected, "{}", case["name"]);
            for name in ["hello_v1", "hello_v2"] {
                assert!(
                    state.observe_line(frames[name].as_bytes(), &token).is_err(),
                    "failed handshake accepted a retry"
                );
            }
        } else {
            let negotiated = result.unwrap().unwrap();
            assert_eq!(
                negotiated.protocol_version as u64,
                case["version"].as_u64().unwrap()
            );
            assert_eq!(negotiated.plugin_version, case["pluginVersion"]);
            assert_eq!(negotiated.bridge_session_id, "synthetic");
        }
    }
    assert_eq!(
        decode(frames["hello_v1"].as_bytes(), Some(Version::V2)),
        Err(ProtocolError::UnsupportedVersion)
    );
}

fn v2_fixture_frames(vectors: &Value) -> std::collections::BTreeMap<&str, &str> {
    vectors["frames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["name"].as_str().unwrap(),
                entry["line"].as_str().unwrap(),
            )
        })
        .collect()
}

#[test]
fn v2_shared_reassembly_and_connection_identity() {
    use super::v2::*;

    let vectors = fixture("v2_protocol.json");
    let frames = v2_fixture_frames(&vectors);
    let connection = |name: &str| {
        let BridgeFrame::V2(V2Message::Connection(frame)) =
            decode(frames[name].as_bytes(), Some(Version::V2)).unwrap()
        else {
            panic!("{name}: expected connection frame")
        };
        frame
    };
    for case in vectors["reassembly"].as_array().unwrap() {
        let mut assembler = ChunkAssembler::default();
        let mut completed = Vec::new();
        let mut run = || {
            for name in string_array(case, "frames") {
                let frame = connection(&name);
                if frame.data == ConnectionData::Removed {
                    assembler.discard_connection(
                        &frame.header.bridge_session_id,
                        frame.header.connection_id,
                    );
                } else if let Some(payload) = assembler.push(&frame)? {
                    assert_eq!(payload.members[0].client_id, 7);
                    completed.push(payload.connection_id.to_string());
                }
            }
            assembler.finish()
        };
        assert_eq!(
            run().err().as_ref().map(ProtocolError::code),
            case["error"].as_str(),
            "{}",
            case["name"],
        );
        assert_eq!(completed, string_array(case, "complete"));
    }

    let names = string_array(&vectors, "sameClientDeltas");
    let [a, b] = [connection(&names[0]), connection(&names[1])];
    let (ConnectionData::Delta(left), ConnectionData::Delta(right)) = (a.data, b.data) else {
        panic!("expected deltas")
    };
    assert_eq!(left.client_id, right.client_id);
    assert_ne!(a.header.connection_id, b.header.connection_id);
}

#[test]
fn v2_shared_wire_and_snapshot_budgets() {
    use super::v2::*;

    let vectors = fixture("v2_protocol.json");
    let frames = v2_fixture_frames(&vectors);
    let stream = &vectors["stream"];
    let template = stream["template"].as_str().unwrap();
    let escaped = stream["escapedUnit"].as_str().unwrap();
    let prefix = stream["utf8Prefix"].as_str().unwrap();
    let filler = stream["filler"].as_str().unwrap();
    for size in stream["jsonBytes"].as_array().unwrap() {
        let size = usize::try_from(size.as_u64().unwrap()).unwrap();
        let room = size - template.len() - prefix.len();
        let (start, end) = template.split_at(template.len() - 2);
        let json = format!(
            "{start}{prefix}{}{filler_tail}{end}",
            escaped.repeat(room / escaped.len()),
            filler_tail = filler.repeat(room % escaped.len())
        );
        assert_eq!(json.len(), size);
        let utf8_split = start.len() + 1;
        let mut decoder = BridgeFrameDecoder::default();
        assert!(decoder
            .feed(&json.as_bytes()[..utf8_split], Some(Version::V2))
            .unwrap()
            .is_empty());
        if size == MAX_FRAME_BYTES {
            let sticky = frames[stream["sticky"].as_str().unwrap()];
            // Preserve the continuation bytes at the TCP split.
            let mut rest_bytes = json.as_bytes()[utf8_split..].to_vec();
            rest_bytes.extend_from_slice(format!("\n{sticky}\n").as_bytes());
            let decoded = decoder.feed(&rest_bytes, Some(Version::V2)).unwrap();
            assert_eq!(decoded.len(), 2);
            assert_eq!(decoder.pending_bytes(), 0);
            let ReceivedFrame::Frame(mut frame) = decoded[0].clone() else {
                panic!("expected frame")
            };
            assert_eq!(encode_line(&frame).unwrap().len(), MAX_WIRE_BYTES);
            let BridgeFrame::V2(V2Message::Connection(ConnectionFrame {
                data: ConnectionData::SnapshotChunk { data, .. },
                ..
            })) = &mut frame
            else {
                panic!("expected chunk")
            };
            data.push_str(stream["dataUnit"].as_str().unwrap());
            assert_eq!(encode(&frame), Err(ProtocolError::FrameTooLarge));
            decoder.finish().unwrap();
        } else {
            assert_eq!(
                decoder.feed(&json.as_bytes()[utf8_split..], Some(Version::V2)),
                Err(ProtocolError::FrameTooLarge)
            );
            assert_eq!(decoder.finish(), Err(ProtocolError::DecoderFailed));
        }
    }

    let budget = &vectors["snapshotBudget"];
    let template = budget["payload"].as_str().unwrap();
    let insertion = template
        .find(budget["insertBefore"].as_str().unwrap())
        .unwrap();
    let count = u32::try_from(budget["chunkCount"].as_u64().unwrap()).unwrap();
    for size in budget["bytes"].as_array().unwrap() {
        let size = usize::try_from(size.as_u64().unwrap()).unwrap();
        let mut payload = template.to_owned();
        payload.insert_str(insertion, &"z".repeat(size - template.len()));
        let mut assembler = ChunkAssembler::default();
        let mut start = 0;
        for index in 0..count {
            let mut end = (index as usize + 1) * size / count as usize;
            while !payload.is_char_boundary(end) {
                end += 1;
            }
            let frame = ConnectionFrame {
                header: ConnectionHeader {
                    bridge_session_id: "synthetic".into(),
                    connection_id: 2,
                    voice_session_id: 1,
                    revision: 1,
                    seq: u64::from(index) + 1,
                    batch_id: None,
                },
                data: ConnectionData::SnapshotChunk {
                    chunk_index: index,
                    total_chunks: count,
                    data: payload[start..end].to_owned(),
                },
            };
            start = end;
            let line = encode(&BridgeFrame::V2(V2Message::Connection(frame))).unwrap();
            let BridgeFrame::V2(V2Message::Connection(frame)) =
                decode(line.as_bytes(), Some(Version::V2)).unwrap()
            else {
                panic!("expected chunk")
            };
            let result = assembler.push(&frame);
            if index + 1 < count {
                assert_eq!(result, Ok(None));
            } else if size == MAX_SNAPSHOT_BYTES {
                assert_eq!(encode_snapshot_payload(&result.unwrap().unwrap()), payload);
            } else {
                assert_eq!(result, Err(ProtocolError::SnapshotTooLarge));
            }
        }
        assembler.finish().unwrap();
    }
}
