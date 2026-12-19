//! TS3 Bridge Server 双向 HMAC-SHA256 握手鉴权状态机。
//!
//! 证明原文严格遵循 PRD §3.4.3 冻结协议：
//! - `serverProof = HMAC-SHA256(token, clientNonce + ":" + serverNonce)`
//! - `clientProof = HMAC-SHA256(token, serverNonce + ":" + clientNonce)`
//!
//! 所有共享密钥、Nonce 与证明值仅参与计算，不进入任何日志输出。

use std::sync::Arc;

use crate::security::BridgeSecret;

use super::protocol::{
    client_proof, server_proof, to_hex_lower, AuthErr, AuthErrorCode, Challenge, Message,
};

/// Bridge 协议支持的 TS3 Plugin SDK API 版本。
pub const TS3_API_VERSION: u32 = 26;

const NONCE_BYTES: usize = 16;
const BRIDGE_SESSION_ID_BYTES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HandshakeStep {
    Challenge(Challenge),
    Authenticated {
        auth_ok: super::protocol::AuthOk,
        plugin_version: String,
    },
    Reject(AuthErr),
}

enum HandshakeState {
    AwaitHello,
    AwaitAuth {
        client_nonce: String,
        server_nonce: String,
        plugin_version: String,
    },
    Authenticated,
    Failed,
}

/// 单个连接的服务端握手状态机，未认证前仅接受 `hello` 与 `auth`。
pub(crate) struct ServerHandshake {
    token: Arc<BridgeSecret>,
    state: HandshakeState,
}

impl ServerHandshake {
    pub(crate) fn new(token: Arc<BridgeSecret>) -> Self {
        Self {
            token,
            state: HandshakeState::AwaitHello,
        }
    }

    // BridgeFrame decoding has already validated the selected version and its
    // capabilities. Both versions deliberately use the same proof transcript.
    pub(crate) fn process_frame(
        &mut self,
        frame: super::protocol::v2::BridgeFrame,
    ) -> HandshakeStep {
        use super::protocol::v2::{BridgeFrame, V2Message};
        match frame {
            BridgeFrame::V1(message) | BridgeFrame::V2(V2Message::Control(message)) => {
                self.process(message)
            }
            _ => {
                self.state = HandshakeState::Failed;
                HandshakeStep::Reject(auth_error(
                    AuthErrorCode::Unauthenticated,
                    "未认证连接禁止发送数据帧",
                ))
            }
        }
    }

    fn process(&mut self, message: Message) -> HandshakeStep {
        let state = std::mem::replace(&mut self.state, HandshakeState::Failed);
        match state {
            HandshakeState::AwaitHello => self.process_hello(message),
            HandshakeState::AwaitAuth {
                client_nonce,
                server_nonce,
                plugin_version,
            } => self.process_auth(message, client_nonce, server_nonce, plugin_version),
            HandshakeState::Authenticated | HandshakeState::Failed => HandshakeStep::Reject(
                auth_error(AuthErrorCode::BadHello, "握手阶段不允许重复发送握手消息"),
            ),
        }
    }

    fn process_hello(&mut self, message: Message) -> HandshakeStep {
        let Message::Hello(hello) = message else {
            if is_unauthenticated_message(&message) {
                return HandshakeStep::Reject(auth_error(
                    AuthErrorCode::Unauthenticated,
                    "未认证连接禁止发送数据帧或心跳",
                ));
            }
            return HandshakeStep::Reject(auth_error(
                AuthErrorCode::BadHello,
                "握手首帧必须为 hello",
            ));
        };
        if hello.ts3_api_version != TS3_API_VERSION {
            return HandshakeStep::Reject(auth_error(
                AuthErrorCode::BadHello,
                "不支持的 TS3 API 版本",
            ));
        }
        let Some(server_nonce) = random_hex(NONCE_BYTES) else {
            return HandshakeStep::Reject(auth_error(
                AuthErrorCode::BadHello,
                "无法生成服务端随机数",
            ));
        };
        let proof = server_proof(self.token.expose(), &hello.client_nonce, &server_nonce);
        self.state = HandshakeState::AwaitAuth {
            client_nonce: hello.client_nonce,
            server_nonce: server_nonce.clone(),
            plugin_version: hello.plugin_version,
        };
        HandshakeStep::Challenge(Challenge {
            server_nonce,
            server_proof: proof,
        })
    }

    fn process_auth(
        &mut self,
        message: Message,
        client_nonce: String,
        server_nonce: String,
        plugin_version: String,
    ) -> HandshakeStep {
        let Message::Auth(auth) = message else {
            if is_unauthenticated_message(&message) {
                return HandshakeStep::Reject(auth_error(
                    AuthErrorCode::Unauthenticated,
                    "未认证连接禁止发送数据帧或心跳",
                ));
            }
            return HandshakeStep::Reject(auth_error(
                AuthErrorCode::BadHello,
                "握手阶段必须发送 auth 消息",
            ));
        };
        if !verify_client_proof(
            self.token.expose(),
            &client_nonce,
            &server_nonce,
            &auth.client_proof,
        ) {
            return HandshakeStep::Reject(auth_error(
                AuthErrorCode::ProofMismatch,
                "客户端认证证明校验失败",
            ));
        }
        let Some(bridge_session_id) = random_hex(BRIDGE_SESSION_ID_BYTES) else {
            return HandshakeStep::Reject(auth_error(AuthErrorCode::BadHello, "无法生成会话标识"));
        };
        self.state = HandshakeState::Authenticated;
        HandshakeStep::Authenticated {
            auth_ok: super::protocol::AuthOk { bridge_session_id },
            plugin_version,
        }
    }
}

fn is_unauthenticated_message(message: &Message) -> bool {
    matches!(
        message,
        Message::Ping(_)
            | Message::Pong(_)
            | Message::Snapshot(_)
            | Message::SnapshotChunk(_)
            | Message::Delta(_)
            | Message::ResyncReq(_)
    )
}

pub(crate) fn auth_error(code: AuthErrorCode, message: &'static str) -> AuthErr {
    AuthErr {
        code,
        message: Some(message.to_owned()),
    }
}

pub(crate) fn auth_err(code: AuthErrorCode, message: &'static str) -> Message {
    Message::AuthErr(auth_error(code, message))
}

/// 常量时间字节比较，避免认证证明在校验阶段泄露匹配前缀长度。
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (left_byte, right_byte) in left.iter().zip(right.iter()) {
        difference |= left_byte ^ right_byte;
    }
    std::hint::black_box(difference) == 0
}

#[cfg(test)]
pub(crate) fn verify_server_proof(
    token: &[u8],
    client_nonce: &str,
    server_nonce: &str,
    server_proof_value: &str,
) -> bool {
    let expected = server_proof(token, client_nonce, server_nonce);
    constant_time_eq(expected.as_bytes(), server_proof_value.as_bytes())
}

pub(crate) fn verify_client_proof(
    token: &[u8],
    client_nonce: &str,
    server_nonce: &str,
    client_proof_value: &str,
) -> bool {
    let expected = client_proof(token, client_nonce, server_nonce);
    constant_time_eq(expected.as_bytes(), client_proof_value.as_bytes())
}

fn random_hex(byte_count: usize) -> Option<String> {
    let mut bytes = vec![0u8; byte_count];
    fill_random(&mut bytes)?;
    Some(to_hex_lower(&bytes))
}

fn fill_random(bytes: &mut [u8]) -> Option<()> {
    if bytes.is_empty() {
        return Some(());
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Cryptography::{
            BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        };
        let length = u32::try_from(bytes.len()).ok()?;
        // SAFETY: `bytes` is a valid mutable slice and `BCryptGenRandom` writes at most
        // `length` bytes into it. Passing a null algorithm handle with the system preferred
        // RNG flag is the documented Windows usage.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                bytes.as_mut_ptr(),
                length,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status == 0 {
            Some(())
        } else {
            None
        }
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        let mut file = std::fs::File::open("/dev/urandom").ok()?;
        file.read_exact(bytes).ok()?;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::ts3::protocol::{decode_frame_str, Auth, Hello, Message, Ping};
    use serde_json::Value;
    use std::path::PathBuf;

    fn decode_hex(value: &str) -> Vec<u8> {
        assert!(value.len().is_multiple_of(2));
        let mut out = Vec::with_capacity(value.len() / 2);
        let (pairs, _) = value.as_bytes().as_chunks::<2>();
        for [high_byte, low_byte] in pairs {
            let high = (*high_byte as char).to_digit(16).expect("非法十六进制");
            let low = (*low_byte as char).to_digit(16).expect("非法十六进制");
            out.push(((high << 4) | low) as u8);
        }
        out
    }

    fn fixture(name: &str) -> Value {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../docs/fixtures/bridge")
            .join(name);
        let text = std::fs::read_to_string(&path).expect("读取鉴权夹具失败");
        serde_json::from_str(&text).expect("鉴权夹具不是合法 JSON")
    }

    #[test]
    fn shared_auth_vectors_match_and_reject_tampered_proofs() {
        let root = fixture("b02_auth_vectors.json");
        let vectors = root["handshakeVectors"]
            .as_array()
            .expect("handshakeVectors 必须是数组");
        for vector in vectors {
            let token = decode_hex(vector["tokenHex"].as_str().expect("缺少 tokenHex"));
            let client_nonce = vector["clientNonce"].as_str().expect("缺少 clientNonce");
            let server_nonce = vector["serverNonce"].as_str().expect("缺少 serverNonce");
            let server_expected = vector["serverProof"].as_str().expect("缺少 serverProof");
            let client_expected = vector["clientProof"].as_str().expect("缺少 clientProof");

            assert!(verify_server_proof(
                &token,
                client_nonce,
                server_nonce,
                server_expected
            ));
            assert!(verify_client_proof(
                &token,
                client_nonce,
                server_nonce,
                client_expected
            ));
            let tampered_server = format!("{}0", &server_expected[..63]);
            assert!(!verify_server_proof(
                &token,
                client_nonce,
                server_nonce,
                &tampered_server
            ));
            let tampered_client = format!("{}0", &client_expected[..63]);
            assert!(!verify_client_proof(
                &token,
                client_nonce,
                server_nonce,
                &tampered_client
            ));
            let wrong_token = vec![0x5au8; 32];
            assert!(!verify_server_proof(
                &wrong_token,
                client_nonce,
                server_nonce,
                server_expected
            ));
        }
    }

    #[test]
    fn authentication_proofs_are_redacted_in_nested_debug_output() {
        let server_proof = "ab".repeat(32);
        let client_proof = "cd".repeat(32);
        let challenge = Challenge {
            server_nonce: "0".repeat(32),
            server_proof: server_proof.clone(),
        };
        let auth = Auth {
            client_proof: client_proof.clone(),
        };
        for debug in [
            format!("{challenge:?}"),
            format!("{auth:?}"),
            format!("{:?}", Message::Challenge(challenge.clone())),
            format!("{:#?}", Message::Auth(auth)),
            format!("{:?}", HandshakeStep::Challenge(challenge)),
        ] {
            assert!(debug.contains("[REDACTED]"));
            assert!(!debug.contains(&server_proof));
            assert!(!debug.contains(&client_proof));
        }
    }

    #[test]
    fn handshake_state_machine_rejects_unexpected_messages_and_bad_proofs() {
        let token = Arc::new(BridgeSecret::from_bytes([0x3c; 32]));
        let client_nonce = "00112233445566778899aabbccddeeff";

        let mut handshake = ServerHandshake::new(Arc::clone(&token));
        let step = handshake.process(Message::Ping(Ping { ts_ms: 1 }));
        match step {
            HandshakeStep::Reject(error) => {
                assert_eq!(error.code, AuthErrorCode::Unauthenticated);
            }
            other => panic!("未认证心跳不应被接受: {other:?}"),
        }

        let mut handshake = ServerHandshake::new(Arc::clone(&token));
        let invalid_auth = Message::Auth(Auth {
            client_proof: "0".repeat(64),
        });
        match handshake.process(invalid_auth) {
            HandshakeStep::Reject(error) => assert_eq!(error.code, AuthErrorCode::BadHello),
            other => panic!("hello 前收到 auth 应拒绝: {other:?}"),
        }

        let hello = Message::Hello(Hello {
            plugin_version: "1.0.0".into(),
            ts3_api_version: TS3_API_VERSION,
            client_nonce: client_nonce.into(),
            ts_ms: 1,
        });
        let mut handshake = ServerHandshake::new(Arc::clone(&token));
        let challenge = match handshake.process(hello.clone()) {
            HandshakeStep::Challenge(challenge) => challenge,
            other => panic!("合法 hello 应返回 challenge: {other:?}"),
        };
        assert!(verify_server_proof(
            token.expose(),
            client_nonce,
            &challenge.server_nonce,
            &challenge.server_proof
        ));
        let mut tampered_proof = challenge.server_proof.clone();
        let replacement = if tampered_proof.ends_with('0') {
            '1'
        } else {
            '0'
        };
        tampered_proof.pop();
        tampered_proof.push(replacement);
        assert!(!verify_server_proof(
            token.expose(),
            client_nonce,
            &challenge.server_nonce,
            &tampered_proof
        ));

        let wrong_proof = client_proof(&[0x11u8; 32], client_nonce, &challenge.server_nonce);
        let mut handshake = ServerHandshake::new(Arc::clone(&token));
        let _ = handshake.process(hello.clone());
        match handshake.process(Message::Auth(Auth {
            client_proof: wrong_proof,
        })) {
            HandshakeStep::Reject(error) => assert_eq!(error.code, AuthErrorCode::ProofMismatch),
            other => panic!("错误 clientProof 应拒绝: {other:?}"),
        }

        let mut handshake = ServerHandshake::new(Arc::clone(&token));
        let challenge = match handshake.process(hello) {
            HandshakeStep::Challenge(challenge) => challenge,
            other => panic!("合法 hello 应返回 challenge: {other:?}"),
        };
        let proof = client_proof(token.expose(), client_nonce, &challenge.server_nonce);
        let encoded_auth = encode_auth_line(&proof);
        let decoded = decode_frame_str(&encoded_auth).expect("auth 消息应可解码");
        match handshake.process(decoded) {
            HandshakeStep::Authenticated {
                auth_ok,
                plugin_version,
            } => {
                assert_eq!(plugin_version, "1.0.0");
                assert!(!auth_ok.bridge_session_id.is_empty());
                assert!(
                    auth_ok.bridge_session_id.len() <= 64
                        && auth_ok
                            .bridge_session_id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                );
            }
            other => panic!("合法 clientProof 应通过认证: {other:?}"),
        }
    }

    fn encode_auth_line(proof: &str) -> String {
        format!("{{\"v\":1,\"type\":\"auth\",\"clientProof\":\"{proof}\"}}")
    }

    #[test]
    fn constant_time_compare_handles_equal_different_and_length_mismatch() {
        assert!(constant_time_eq(b"abcdef", b"abcdef"));
        assert!(!constant_time_eq(b"abcdef", b"abcdeg"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
    }
}
