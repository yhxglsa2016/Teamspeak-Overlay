//! TS6 Remote Apps nine-state authentication machine and supervisor.
//!
//! Authorization success (`Authenticated`) is kept distinct from channel synchronization
//! (`Synchronizing` -> `Ready`). M2-T2/M2-T4 advance synchronization through
//! `Ts6AuthClient::begin_synchronizing` and `Ts6AuthClient::mark_sync_ready`.

use std::{
    fmt,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use serde_json::Value;
use thiserror::Error;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::{sleep, Instant, Sleep},
};
use Ts6AuthState::{
    Authenticated, Authenticating, AwaitingApproval, Connecting, Disconnected, Incompatible, Ready,
    Rejected, Synchronizing,
};

use crate::{
    domain::Ts6AuthState,
    security::{SecurityError, Ts6ApiKeyStore},
};

use super::transport::{
    TransportClient, TransportConfig, TransportError, TransportEvent, DEFAULT_MAX_MESSAGE_BYTES,
    DEFAULT_TS6_PORT,
};

pub const TS6_APP_IDENTIFIER: &str = "io.github.yhxglsa.teamspeakoverlay";
pub const TS6_CLIENT_AUTHOR: &str = "yhxglsa2016";
pub const TS6_CLIENT_NAME: &str = "TeamSpeak Overlay";
pub const TS6_CLIENT_DESCRIPTION: &str = "TeamSpeak Overlay 语音状态悬浮窗（作者：yhxglsa2016）";
pub const TS6_CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");

pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const DEFAULT_AUTH_TIMEOUT: Duration = Duration::from_secs(180);
pub const AUTH_EVENT_CHANNEL_CAPACITY: usize = 256;
const AUTH_TIMER_IDLE: Duration = Duration::from_secs(24 * 60 * 60);
const TRANSPORT_CLOSE_TIMEOUT: Duration = Duration::from_millis(800);
const AUTH_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(1_200);
const AUTH_ABORT_JOIN_TIMEOUT: Duration = Duration::from_millis(50);

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("当前没有可用的异步运行时")]
    NoRuntime,
    #[error("TS6 认证服务已停止")]
    Unavailable,
    #[error("TS6 端口无效")]
    InvalidPort,
    #[error("TS6 超时配置无效")]
    InvalidTimeout,
    #[error("TS6 退避配置无效")]
    InvalidBackoff,
    #[error("正在等待 TS6 客户端授权确认，请先在 TS6 弹窗中处理当前请求")]
    AwaitingApproval,
    #[error("正在执行重新配对，请勿重复操作")]
    RepairInProgress,
    #[error("清除本地 TS6 授权密钥失败，未发起重新配对")]
    KeyClearFailed,
}

pub fn is_valid_app_identifier(identifier: &str) -> bool {
    !identifier.is_empty()
        && identifier
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'.')
}

/// Exponential backoff policy: `base → 2×base → 4×base → …` capped at `max_ms`,
/// with configurable symmetric jitter (±20% by default).
#[derive(Clone, Debug, PartialEq)]
pub struct BackoffPolicy {
    pub base_ms: u64,
    pub max_ms: u64,
    pub jitter_ratio: f64,
}

impl Default for BackoffPolicy {
    fn default() -> Self {
        Self {
            base_ms: 1_000,
            max_ms: 8_000,
            jitter_ratio: 0.20,
        }
    }
}

impl BackoffPolicy {
    /// Deterministic delay calculation for an attempt index and a jitter sample in `[-1, 1]`.
    pub fn delay_ms(&self, attempt: u32, jitter_sample: f64) -> u64 {
        let shift = attempt.min(16);
        let multiplier = 1u64.checked_shl(shift).unwrap_or(u64::MAX);
        let exponential = self.base_ms.saturating_mul(multiplier).min(self.max_ms);
        let sample = if jitter_sample.is_finite() {
            jitter_sample.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let ratio = if self.jitter_ratio.is_finite() && self.jitter_ratio >= 0.0 {
            self.jitter_ratio
        } else {
            0.0
        };
        let factor = (1.0 + ratio * sample).max(0.0);
        let delay = (exponential as f64 * factor).round();
        if delay.is_finite() && delay > 0.0 {
            delay as u64
        } else {
            0
        }
    }
}

pub trait JitterSource: Send + Sync + fmt::Debug {
    /// Return a sample in `[-1.0, 1.0]`; values outside the range are clamped by the policy.
    fn sample(&self) -> f64;
}

#[derive(Clone, Copy, Debug)]
pub struct FixedJitter(pub f64);

impl JitterSource for FixedJitter {
    fn sample(&self) -> f64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemJitter;

impl JitterSource for SystemJitter {
    fn sample(&self) -> f64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos() as u64);
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut state = nanos ^ counter.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        state ^= state >> 30;
        state = state.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        state ^= state >> 27;
        state = state.wrapping_mul(0x94D0_49BB_1331_11EB);
        state ^= state >> 31;
        let unit = ((state >> 11) as f64) / ((1u64 << 53) as f64);
        unit * 2.0 - 1.0
    }
}

#[derive(Clone, Debug)]
pub struct Ts6AuthConfig {
    pub port: u16,
    pub connect_timeout: Duration,
    pub auth_timeout: Duration,
    pub backoff: BackoffPolicy,
    pub jitter: Arc<dyn JitterSource>,
}

impl Default for Ts6AuthConfig {
    fn default() -> Self {
        Self {
            port: DEFAULT_TS6_PORT,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            auth_timeout: DEFAULT_AUTH_TIMEOUT,
            backoff: BackoffPolicy::default(),
            jitter: Arc::new(SystemJitter),
        }
    }
}

impl Ts6AuthConfig {
    fn validate(&self) -> Result<(), AuthError> {
        if self.port == 0 {
            return Err(AuthError::InvalidPort);
        }
        if self.connect_timeout.is_zero() || self.auth_timeout.is_zero() {
            return Err(AuthError::InvalidTimeout);
        }
        if self.backoff.base_ms == 0
            || self.backoff.max_ms == 0
            || !self.backoff.jitter_ratio.is_finite()
            || self.backoff.jitter_ratio < 0.0
        {
            return Err(AuthError::InvalidBackoff);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuthStatus {
    pub connection_gen: u64,
    pub state: Ts6AuthState,
    pub last_error: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Ts6Frame {
    pub connection_gen: u64,
    pub payload: String,
}

impl fmt::Debug for Ts6Frame {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Ts6Frame")
            .field("connection_gen", &self.connection_gen)
            .field(
                "payload",
                &format_args!("[REDACTED; len={}]", self.payload.len()),
            )
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Ts6AuthEvent {
    Status(AuthStatus),
    Frame(Ts6Frame),
}

impl fmt::Debug for Ts6AuthEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status(status) => formatter.debug_tuple("Status").field(status).finish(),
            Self::Frame(frame) => formatter.debug_tuple("Frame").field(frame).finish(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthFailureKind {
    Rejected,
    Incompatible,
}

#[derive(Clone, PartialEq, Eq)]
pub enum AuthInput {
    StartConnecting,
    SocketOpened {
        has_existing_key: bool,
    },
    AuthRequestSent,
    AuthSucceeded {
        new_api_key: Option<String>,
    },
    AuthFailed {
        kind: AuthFailureKind,
        message: Option<String>,
    },
    AuthMalformed {
        reason: String,
    },
    AuthTimeout,
    TransportFailed {
        reason: String,
    },
    ConnectionClosed {
        code: Option<u16>,
        reason: Option<String>,
    },
    BeginSynchronizing,
    SyncReady,
    ProtocolIncompatible,
    Repair,
    Stop,
}

impl fmt::Debug for AuthInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StartConnecting => formatter.write_str("StartConnecting"),
            Self::SocketOpened { has_existing_key } => formatter
                .debug_struct("SocketOpened")
                .field("has_existing_key", has_existing_key)
                .finish(),
            Self::AuthRequestSent => formatter.write_str("AuthRequestSent"),
            Self::AuthSucceeded { new_api_key } => formatter
                .debug_struct("AuthSucceeded")
                .field("new_api_key", &new_api_key.as_ref().map(|_| "[REDACTED]"))
                .finish(),
            Self::AuthFailed { kind, message } => formatter
                .debug_struct("AuthFailed")
                .field("kind", kind)
                .field("message", &message.as_ref().map(|_| "[REDACTED]"))
                .finish(),
            Self::AuthMalformed { .. } => formatter
                .debug_struct("AuthMalformed")
                .field("reason", &"[REDACTED]")
                .finish(),
            Self::AuthTimeout => formatter.write_str("AuthTimeout"),
            Self::TransportFailed { .. } => formatter
                .debug_struct("TransportFailed")
                .field("reason", &"[REDACTED]")
                .finish(),
            Self::ConnectionClosed { code, reason } => formatter
                .debug_struct("ConnectionClosed")
                .field("code", code)
                .field("reason", &reason.as_ref().map(|_| "[REDACTED]"))
                .finish(),
            Self::BeginSynchronizing => formatter.write_str("BeginSynchronizing"),
            Self::SyncReady => formatter.write_str("SyncReady"),
            Self::ProtocolIncompatible => formatter.write_str("ProtocolIncompatible"),
            Self::Repair => formatter.write_str("Repair"),
            Self::Stop => formatter.write_str("Stop"),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum AuthEffect {
    SaveApiKey(String),
    ClearApiKey,
    Retry { attempt: u32 },
    ConnectNow,
}

impl fmt::Debug for AuthEffect {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SaveApiKey(_) => formatter.write_str("SaveApiKey([REDACTED])"),
            Self::ClearApiKey => formatter.write_str("ClearApiKey"),
            Self::Retry { attempt } => formatter
                .debug_struct("Retry")
                .field("attempt", attempt)
                .finish(),
            Self::ConnectNow => formatter.write_str("ConnectNow"),
        }
    }
}

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
#[error("当前 TS6 认证状态不允许该转换")]
pub struct AuthTransitionError;

#[derive(Clone, Debug)]
pub struct AuthMachine {
    state: Ts6AuthState,
    retry_attempt: u32,
    last_error: Option<String>,
    pairing_flow: bool,
}

impl Default for AuthMachine {
    fn default() -> Self {
        Self {
            state: Disconnected,
            retry_attempt: 0,
            last_error: None,
            pairing_flow: false,
        }
    }
}

impl AuthMachine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_initial_state(state: Ts6AuthState, last_error: Option<String>) -> Self {
        Self {
            state,
            retry_attempt: 0,
            last_error,
            pairing_flow: false,
        }
    }

    fn halt_with_error(&mut self, error: String) {
        self.state = Disconnected;
        self.retry_attempt = 0;
        self.last_error = Some(error);
        self.pairing_flow = false;
    }

    pub fn state(&self) -> Ts6AuthState {
        self.state
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn retry_attempt(&self) -> u32 {
        self.retry_attempt
    }

    pub fn status(&self) -> AuthStatus {
        self.status_with_gen(0)
    }

    pub fn status_with_gen(&self, connection_gen: u64) -> AuthStatus {
        AuthStatus {
            connection_gen,
            state: self.state,
            last_error: self.last_error.clone(),
        }
    }

    fn schedule_retry(&mut self, error: Option<String>) -> AuthEffect {
        let attempt = self.retry_attempt;
        self.retry_attempt = self.retry_attempt.saturating_add(1);
        self.state = Disconnected;
        self.pairing_flow = false;
        if let Some(error) = error {
            self.last_error = Some(error);
        }
        AuthEffect::Retry { attempt }
    }

    pub fn step(&mut self, input: AuthInput) -> Result<Vec<AuthEffect>, AuthTransitionError> {
        let mut effects = Vec::new();
        match input {
            AuthInput::Stop => {
                self.state = Disconnected;
                self.retry_attempt = 0;
                self.pairing_flow = false;
                Ok(effects)
            }
            AuthInput::Repair => {
                self.state = Disconnected;
                self.retry_attempt = 0;
                self.last_error = None;
                self.pairing_flow = false;
                effects.push(AuthEffect::ClearApiKey);
                effects.push(AuthEffect::ConnectNow);
                Ok(effects)
            }
            AuthInput::StartConnecting => {
                if self.state == Disconnected {
                    self.state = Connecting;
                    self.pairing_flow = false;
                    Ok(effects)
                } else {
                    Err(AuthTransitionError)
                }
            }
            AuthInput::SocketOpened { has_existing_key } => {
                if self.state == Connecting {
                    self.state = Authenticating;
                    self.pairing_flow = !has_existing_key;
                    Ok(effects)
                } else {
                    Err(AuthTransitionError)
                }
            }
            AuthInput::AuthRequestSent => {
                if self.state == Authenticating {
                    if self.pairing_flow {
                        self.state = AwaitingApproval;
                    }
                    Ok(effects)
                } else {
                    Err(AuthTransitionError)
                }
            }
            AuthInput::AuthSucceeded { new_api_key } => match self.state {
                Authenticating | AwaitingApproval => {
                    self.state = Authenticated;
                    self.retry_attempt = 0;
                    self.last_error = None;
                    self.pairing_flow = false;
                    if let Some(key) = new_api_key.filter(|key| !key.is_empty()) {
                        effects.push(AuthEffect::SaveApiKey(key));
                    }
                    Ok(effects)
                }
                _ => Err(AuthTransitionError),
            },
            AuthInput::AuthFailed { kind, message: _ } => match self.state {
                Authenticating | AwaitingApproval => {
                    self.state = match kind {
                        AuthFailureKind::Rejected => Rejected,
                        AuthFailureKind::Incompatible => Incompatible,
                    };
                    // 严禁把远端自由文本 message 写入 last_error，仅使用本地固定文案与安全分类码。
                    self.last_error = Some(match kind {
                        AuthFailureKind::Rejected => {
                            "TS6 认证被拒绝或授权已撤销（分类码：AUTH_REJECTED）".into()
                        }
                        AuthFailureKind::Incompatible => {
                            "TS6 协议不兼容（分类码：AUTH_INCOMPATIBLE）".into()
                        }
                    });
                    self.pairing_flow = false;
                    Ok(effects)
                }
                _ => Err(AuthTransitionError),
            },
            AuthInput::AuthMalformed { reason: _ } => match self.state {
                Authenticating | AwaitingApproval => {
                    self.state = Incompatible;
                    self.last_error = Some("TS6 协议响应不兼容（分类码：AUTH_MALFORMED）".into());
                    self.pairing_flow = false;
                    Ok(effects)
                }
                _ => Err(AuthTransitionError),
            },
            AuthInput::AuthTimeout => match self.state {
                Authenticating => {
                    effects.push(self.schedule_retry(Some(
                        "等待 TS6 认证响应超时（分类码：AUTH_TIMEOUT）".into(),
                    )));
                    Ok(effects)
                }
                AwaitingApproval => {
                    self.state = Rejected;
                    self.last_error = Some(
                        "等待用户授权超时，请重新配对或检查 TS6 授权状态（分类码：APPROVAL_TIMEOUT）"
                            .into(),
                    );
                    self.pairing_flow = false;
                    Ok(effects)
                }
                _ => Err(AuthTransitionError),
            },
            AuthInput::TransportFailed { reason } => {
                let (safe_reason, code) = classify_transport_failure(&reason);
                match self.state {
                    Connecting => {
                        effects.push(self.schedule_retry(Some(format!(
                            "连接 TS6 Remote Apps 失败：{safe_reason}（分类码：{code}）"
                        ))));
                        Ok(effects)
                    }
                    Authenticating => {
                        effects.push(self.schedule_retry(Some(format!(
                            "TS6 认证连接中断：{safe_reason}（分类码：{code}）"
                        ))));
                        Ok(effects)
                    }
                    AwaitingApproval => {
                        self.state = Rejected;
                        self.last_error = Some(
                            "等待授权期间连接异常中断，请重新配对（分类码：APPROVAL_INTERRUPTED）"
                                .into(),
                        );
                        self.pairing_flow = false;
                        Ok(effects)
                    }
                    Authenticated | Synchronizing | Ready => {
                        effects.push(self.schedule_retry(Some(format!(
                            "TS6 Remote Apps 连接中断：{safe_reason}（分类码：{code}）"
                        ))));
                        Ok(effects)
                    }
                    _ => Err(AuthTransitionError),
                }
            }
            AuthInput::ConnectionClosed { code, reason: _ } => {
                let description = close_description(code);
                match self.state {
                    Connecting | Authenticating | Authenticated | Synchronizing | Ready => {
                        effects.push(self.schedule_retry(Some(format!(
                            "TS6 Remote Apps 连接已断开（{description}，分类码：CONNECTION_CLOSED）"
                        ))));
                        Ok(effects)
                    }
                    AwaitingApproval => {
                        self.state = Rejected;
                        self.last_error = Some(format!(
                            "授权请求被拒绝或连接异常中断（{description}，分类码：APPROVAL_REJECTED），请重新配对"
                        ));
                        self.pairing_flow = false;
                        Ok(effects)
                    }
                    Disconnected | Rejected | Incompatible => Err(AuthTransitionError),
                }
            }
            AuthInput::BeginSynchronizing => match self.state {
                Authenticated | Synchronizing | Ready => {
                    self.state = Synchronizing;
                    Ok(effects)
                }
                _ => Err(AuthTransitionError),
            },
            AuthInput::SyncReady => {
                if self.state == Synchronizing {
                    self.state = Ready;
                    Ok(effects)
                } else {
                    Err(AuthTransitionError)
                }
            }
            AuthInput::ProtocolIncompatible => match self.state {
                Authenticated | Synchronizing | Ready => {
                    self.state = Incompatible;
                    self.last_error =
                        Some("TS6 协议响应结构不兼容（分类码：PROTOCOL_INCOMPATIBLE）".into());
                    self.pairing_flow = false;
                    Ok(effects)
                }
                _ => Err(AuthTransitionError),
            },
        }
    }
}

fn close_description(code: Option<u16>) -> String {
    match code {
        Some(code) => format!("关闭码 {code}"),
        None => "异常断开，等效关闭码 1006".to_owned(),
    }
}

fn classify_transport_failure(reason: &str) -> (&'static str, &'static str) {
    if reason.contains("队列过载") {
        ("事件队列过载，正在重连同步", "EVENT_BACKPRESSURE")
    } else if reason.contains("超时") {
        ("连接超时", "TRANSPORT_TIMEOUT")
    } else if reason.contains("端口") {
        ("端口配置无效", "INVALID_PORT")
    } else if reason.contains("运行时") {
        ("异步运行时不可用", "NO_RUNTIME")
    } else {
        ("本地连接不可达或中断", "TRANSPORT_FAILED")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum AuthResponse {
    Success {
        api_key: Option<String>,
    },
    Failure {
        kind: AuthFailureKind,
        message: Option<String>,
    },
}

impl fmt::Debug for AuthResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Success { api_key } => formatter
                .debug_struct("Success")
                .field("api_key", &api_key.as_ref().map(|_| "[REDACTED]"))
                .finish(),
            Self::Failure { kind, message } => formatter
                .debug_struct("Failure")
                .field("kind", kind)
                .field("message", &message.as_ref().map(|_| "[REDACTED]"))
                .finish(),
        }
    }
}

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum AuthParseError {
    #[error("认证响应不是有效 JSON")]
    InvalidJson,
    #[error("认证响应结构无效")]
    InvalidStructure,
    #[error("认证响应缺少状态码")]
    MissingStatus,
    #[error("认证前收到非 auth 帧")]
    UnexpectedFrame,
}

/// Classify a non-zero auth status code. Version/structure failures map to `Incompatible`,
/// everything else (including revoked/denied authorization) maps to `Rejected`.
pub fn classify_auth_failure(_code: i64, message: Option<&str>) -> AuthFailureKind {
    let text = message.unwrap_or("").to_ascii_lowercase();
    let incompatible = text.contains("version")
        || text.contains("incompatible")
        || text.contains("unsupported")
        || text.contains("protocol")
        || text.contains("不兼容")
        || text.contains("版本");
    if incompatible {
        AuthFailureKind::Incompatible
    } else {
        AuthFailureKind::Rejected
    }
}

/// Parse the JSON frame returned for the initial `auth` request.
/// A successful response without a new non-empty `apiKey` keeps the existing stored key.
pub fn parse_auth_response(text: &str) -> Result<AuthResponse, AuthParseError> {
    let value: Value = serde_json::from_str(text).map_err(|_| AuthParseError::InvalidJson)?;
    let object = value.as_object().ok_or(AuthParseError::InvalidStructure)?;
    let frame_type = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or(AuthParseError::InvalidStructure)?;
    if frame_type != "auth" {
        return Err(AuthParseError::UnexpectedFrame);
    }
    let status = object
        .get("status")
        .and_then(Value::as_object)
        .ok_or(AuthParseError::MissingStatus)?;
    let code = status
        .get("code")
        .and_then(Value::as_i64)
        .ok_or(AuthParseError::MissingStatus)?;
    let message = status
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if code == 0 {
        let api_key = object
            .get("payload")
            .and_then(Value::as_object)
            .and_then(|payload| payload.get("apiKey"))
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty())
            .map(str::to_owned);
        Ok(AuthResponse::Success { api_key })
    } else {
        let kind = classify_auth_failure(code, message.as_deref());
        Ok(AuthResponse::Failure { kind, message })
    }
}

#[derive(Serialize)]
struct AuthRequestPayload<'a> {
    identifier: &'static str,
    version: &'static str,
    name: &'static str,
    description: &'static str,
    content: AuthRequestContent<'a>,
}

#[derive(Serialize)]
struct AuthRequestContent<'a> {
    #[serde(rename = "apiKey")]
    api_key: &'a str,
}

#[derive(Serialize)]
struct AuthRequest<'a> {
    #[serde(rename = "type")]
    frame_type: &'static str,
    payload: AuthRequestPayload<'a>,
}

/// Build the single `auth` request frame. An empty `apiKey` requests first-time pairing.
pub fn build_auth_request(api_key: Option<&str>) -> Result<String, serde_json::Error> {
    let request = AuthRequest {
        frame_type: "auth",
        payload: AuthRequestPayload {
            identifier: TS6_APP_IDENTIFIER,
            version: TS6_CLIENT_VERSION,
            name: TS6_CLIENT_NAME,
            description: TS6_CLIENT_DESCRIPTION,
            content: AuthRequestContent {
                api_key: api_key.unwrap_or(""),
            },
        },
    };
    serde_json::to_string(&request)
}

const SENSITIVE_FRAME_KEYS: [&str; 7] = [
    "apiKey",
    "token",
    "tokenDpapi",
    "clientProof",
    "serverProof",
    "uniqueIdentifier",
    "unique_identifier",
];

fn is_sensitive_frame_key(key: &str) -> bool {
    SENSITIVE_FRAME_KEYS
        .iter()
        .any(|secret| key.trim().eq_ignore_ascii_case(secret))
}

fn strip_sensitive_keys_recursive(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.retain(|key, _| !is_sensitive_frame_key(key));
            for child in fields.values_mut() {
                strip_sensitive_keys_recursive(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_sensitive_keys_recursive(item);
            }
        }
        _ => {}
    }
}

/// Strip sensitive credential keys (including `apiKey`) recursively from every JSON frame
/// forwarded to downstream protocol parsing so secrets never leave this module.
fn sanitize_downstream_frame(text: &str) -> Option<String> {
    let mut value: Value = serde_json::from_str(text).ok()?;
    if !value.is_object() {
        return None;
    }
    strip_sensitive_keys_recursive(&mut value);
    serde_json::to_string(&value).ok()
}

#[derive(Debug)]
enum AuthCommand {
    Repair {
        reply: oneshot::Sender<Result<u64, AuthError>>,
    },
    BeginSynchronizing {
        connection_gen: Option<u64>,
    },
    SyncReady {
        connection_gen: Option<u64>,
    },
    MarkIncompatible {
        connection_gen: Option<u64>,
    },
    Stop,
}

struct RepairFlightGuard<'a>(&'a AtomicBool);

impl Drop for RepairFlightGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct Ts6AuthClient {
    status: watch::Receiver<AuthStatus>,
    events: mpsc::Receiver<Ts6AuthEvent>,
    commands: mpsc::UnboundedSender<AuthCommand>,
    repair_in_flight: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl fmt::Debug for Ts6AuthClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Ts6AuthClient")
            .field("status", &self.status())
            .finish()
    }
}

impl Ts6AuthClient {
    /// Start the authentication supervisor task. Requires an active Tokio runtime.
    pub fn spawn(config: Ts6AuthConfig, store: Ts6ApiKeyStore) -> Result<Self, AuthError> {
        Self::spawn_with_initial_status(config, store, Disconnected, None)
    }

    /// Start the authentication supervisor task with an explicit initial status (e.g., preserving
    /// `Rejected` across port switches so no unsolicited authorization prompt is triggered).
    pub(crate) fn spawn_with_initial_status(
        config: Ts6AuthConfig,
        store: Ts6ApiKeyStore,
        initial_state: Ts6AuthState,
        initial_error: Option<String>,
    ) -> Result<Self, AuthError> {
        config.validate()?;
        let handle = tokio::runtime::Handle::try_current().map_err(|_| AuthError::NoRuntime)?;
        let initial_status = AuthStatus {
            connection_gen: 0,
            state: initial_state,
            last_error: initial_error.clone(),
        };
        let (status_tx, status_rx) = watch::channel(initial_status);
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = mpsc::channel(AUTH_EVENT_CHANNEL_CAPACITY);
        let next_gen = Arc::new(AtomicU64::new(1));
        let join = handle.spawn(run_supervisor(
            config,
            store,
            initial_state,
            initial_error,
            command_rx,
            status_tx,
            event_tx,
            next_gen,
        ));
        Ok(Self {
            status: status_rx,
            events: event_rx,
            commands: command_tx,
            repair_in_flight: Arc::new(AtomicBool::new(false)),
            join: Some(join),
        })
    }

    pub fn status(&self) -> AuthStatus {
        self.status.borrow().clone()
    }

    pub fn subscribe_status(&self) -> watch::Receiver<AuthStatus> {
        self.status.clone()
    }

    /// Unified bounded ordered stream of auth status changes and sanitized post-auth frames,
    /// each tagged with its monotonic `connection_gen`.
    pub fn events(&mut self) -> &mut mpsc::Receiver<Ts6AuthEvent> {
        &mut self.events
    }

    /// Explicit re-pairing: waits for old transport shutdown and DPAPI key deletion, then
    /// reconnects in pairing mode. Rejects concurrent calls and calls during `AwaitingApproval`.
    pub async fn repair(&self) -> Result<(), AuthError> {
        self.repair_with_barrier().await.map(|_| ())
    }

    /// Explicit re-pairing returning a generation barrier strictly below the next connection's
    /// `connection_gen`, allowing callers to discard any queued events from older connections.
    pub(crate) async fn repair_with_barrier(&self) -> Result<u64, AuthError> {
        if self.status().state == AwaitingApproval {
            return Err(AuthError::AwaitingApproval);
        }
        if self
            .repair_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(AuthError::RepairInProgress);
        }
        let _guard = RepairFlightGuard(&self.repair_in_flight);
        let (reply_tx, reply_rx) = oneshot::channel();
        self.send_command(AuthCommand::Repair { reply: reply_tx })?;
        reply_rx.await.map_err(|_| AuthError::Unavailable)?
    }

    /// Advance from `Authenticated` to `Synchronizing` when channel parsing starts.
    pub fn begin_synchronizing(&self) -> Result<(), AuthError> {
        self.send_command(AuthCommand::BeginSynchronizing {
            connection_gen: None,
        })
    }

    pub(crate) fn begin_synchronizing_for(&self, connection_gen: u64) -> Result<(), AuthError> {
        self.send_command(AuthCommand::BeginSynchronizing {
            connection_gen: Some(connection_gen),
        })
    }

    /// Advance from `Synchronizing` to `Ready` once the current channel is fully synchronized.
    pub fn mark_sync_ready(&self) -> Result<(), AuthError> {
        self.send_command(AuthCommand::SyncReady {
            connection_gen: None,
        })
    }

    pub(crate) fn mark_sync_ready_for(&self, connection_gen: u64) -> Result<(), AuthError> {
        self.send_command(AuthCommand::SyncReady {
            connection_gen: Some(connection_gen),
        })
    }

    /// Advance to `Incompatible` and halt automatic retries when post-auth protocol payload
    /// validation detects structural incompatibility.
    pub(crate) fn mark_incompatible_for(&self, connection_gen: u64) -> Result<(), AuthError> {
        self.send_command(AuthCommand::MarkIncompatible {
            connection_gen: Some(connection_gen),
        })
    }

    fn send_command(&self, command: AuthCommand) -> Result<(), AuthError> {
        self.commands
            .send(command)
            .map_err(|_| AuthError::Unavailable)
    }

    /// Gracefully stop the supervisor and transport, waiting up to a bounded timeout until exit.
    pub async fn shutdown(mut self) {
        let _ = self.commands.send(AuthCommand::Stop);
        if let Some(mut join) = self.join.take() {
            if tokio::time::timeout(AUTH_SHUTDOWN_TIMEOUT, &mut join)
                .await
                .is_err()
            {
                tracing::warn!("等待 TS6 认证任务退出超时，强制中止任务");
                join.abort();
                let _ = tokio::time::timeout(AUTH_ABORT_JOIN_TIMEOUT, join).await;
            }
        }
    }
}

impl Drop for Ts6AuthClient {
    fn drop(&mut self) {
        let _ = self.commands.send(AuthCommand::Stop);
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

enum RunMode {
    StartConnect,
    Backoff { attempt: u32 },
    WaitCommands,
}

enum SessionOutcome {
    Retry { attempt: u32 },
    RestartImmediate,
    Halted,
    Stopped,
}

enum WakeUp {
    Command(Option<AuthCommand>),
    Event(Option<TransportEvent>),
    Timer,
}

fn publish_status(
    status_tx: &watch::Sender<AuthStatus>,
    event_tx: &mpsc::Sender<Ts6AuthEvent>,
    machine: &AuthMachine,
    connection_gen: u64,
) {
    let status = machine.status_with_gen(connection_gen);
    status_tx.send_replace(status.clone());
    let _ = event_tx.try_send(Ts6AuthEvent::Status(status));
}

fn log_retry(attempt: u32, delay_ms: u64) {
    const MESSAGE: &str = "TS6 连接将按退避策略重试";
    if attempt < 3 {
        tracing::info!(attempt, delay_ms, "{MESSAGE}");
    } else {
        tracing::debug!(attempt, delay_ms, "{MESSAGE}");
    }
}

fn retry_attempt(effects: &[AuthEffect]) -> Option<u32> {
    effects.iter().find_map(|effect| match effect {
        AuthEffect::Retry { attempt } => Some(*attempt),
        _ => None,
    })
}

fn load_initial_key(store: &Ts6ApiKeyStore) -> Option<String> {
    match store.load() {
        Ok(Some(key)) if !key.is_empty() => Some(key),
        Ok(_) => None,
        Err(error) => {
            tracing::warn!(%error, "读取 TS6 授权密钥失败，将按首次配对处理");
            if matches!(error, SecurityError::CorruptSecret) {
                if let Err(clear_error) = store.clear() {
                    tracing::warn!(%clear_error, "清理损坏的 TS6 授权密钥失败");
                }
            }
            None
        }
    }
}

fn apply_key_effects(
    store: &Ts6ApiKeyStore,
    cached_key: &mut Option<String>,
    effects: &[AuthEffect],
) {
    for effect in effects {
        match effect {
            AuthEffect::SaveApiKey(key) => {
                if let Err(error) = store.save(key) {
                    tracing::warn!(%error, "保存 TS6 授权密钥失败");
                }
                *cached_key = Some(key.clone());
            }
            AuthEffect::ClearApiKey => {
                *cached_key = None;
            }
            AuthEffect::Retry { .. } | AuthEffect::ConnectNow => {}
        }
    }
}

fn perform_repair(
    store: &Ts6ApiKeyStore,
    cached_key: &mut Option<String>,
    machine: &mut AuthMachine,
    status_tx: &watch::Sender<AuthStatus>,
    event_tx: &mpsc::Sender<Ts6AuthEvent>,
    next_gen: &AtomicU64,
    connection_gen: u64,
) -> Result<u64, AuthError> {
    match store.clear() {
        Ok(true) => tracing::info!("已清除本地 TS6 授权密钥，准备重新配对"),
        Ok(false) => {}
        Err(error) => {
            tracing::warn!(%error, "清除本地 TS6 授权密钥失败，中止重新配对");
            return Err(AuthError::KeyClearFailed);
        }
    }
    let barrier = next_gen.fetch_add(1, Ordering::AcqRel);
    *cached_key = None;
    if let Ok(effects) = machine.step(AuthInput::Repair) {
        apply_key_effects(store, cached_key, &effects);
    }
    publish_status(status_tx, event_tx, machine, connection_gen);
    Ok(barrier)
}

#[allow(clippy::too_many_arguments)]
async fn run_supervisor(
    config: Ts6AuthConfig,
    store: Ts6ApiKeyStore,
    initial_state: Ts6AuthState,
    initial_error: Option<String>,
    mut command_rx: mpsc::UnboundedReceiver<AuthCommand>,
    status_tx: watch::Sender<AuthStatus>,
    event_tx: mpsc::Sender<Ts6AuthEvent>,
    next_gen: Arc<AtomicU64>,
) {
    let mut machine = AuthMachine::with_initial_state(initial_state, initial_error);
    let mut cached_key = load_initial_key(&store);
    let mut current_gen: u64 = 0;
    let mut mode = if matches!(machine.state(), Rejected | Incompatible) {
        publish_status(&status_tx, &event_tx, &machine, current_gen);
        RunMode::WaitCommands
    } else {
        RunMode::StartConnect
    };

    'outer: loop {
        match mode {
            RunMode::StartConnect => {
                if machine.step(AuthInput::StartConnecting).is_err() {
                    mode = RunMode::WaitCommands;
                    continue;
                }
                current_gen = next_gen.fetch_add(1, Ordering::AcqRel);
                publish_status(&status_tx, &event_tx, &machine, current_gen);
                let transport_config = TransportConfig {
                    port: config.port,
                    connect_timeout: config.connect_timeout,
                    max_message_bytes: DEFAULT_MAX_MESSAGE_BYTES,
                };
                match TransportClient::spawn(transport_config) {
                    Ok((transport, events)) => {
                        let session = Session {
                            config: &config,
                            store: &store,
                            machine: &mut machine,
                            cached_key: &mut cached_key,
                            status_tx: &status_tx,
                            event_tx: &event_tx,
                            next_gen: &next_gen,
                            command_rx: &mut command_rx,
                            transport: Some(transport),
                            events: Some(events),
                            auth_timer: Box::pin(sleep(AUTH_TIMER_IDLE)),
                            connection_gen: current_gen,
                        };
                        match session.run().await {
                            SessionOutcome::Retry { attempt } => {
                                mode = RunMode::Backoff { attempt };
                            }
                            SessionOutcome::RestartImmediate => {
                                mode = RunMode::StartConnect;
                            }
                            SessionOutcome::Halted => {
                                mode = RunMode::WaitCommands;
                            }
                            SessionOutcome::Stopped => break 'outer,
                        }
                    }
                    Err(error) => {
                        let reason = match error {
                            TransportError::NoRuntime => "缺少异步运行时".to_owned(),
                            other => other.to_string(),
                        };
                        if let Ok(effects) = machine.step(AuthInput::TransportFailed { reason }) {
                            publish_status(&status_tx, &event_tx, &machine, current_gen);
                            mode = match retry_attempt(&effects) {
                                Some(attempt) => RunMode::Backoff { attempt },
                                None => RunMode::WaitCommands,
                            };
                        } else {
                            mode = RunMode::WaitCommands;
                        }
                    }
                }
            }
            RunMode::Backoff { attempt } => {
                let delay_ms = config.backoff.delay_ms(attempt, config.jitter.sample());
                log_retry(attempt, delay_ms);
                let timer = sleep(Duration::from_millis(delay_ms));
                tokio::pin!(timer);
                loop {
                    tokio::select! {
                        biased;
                        command = command_rx.recv() => {
                            match command {
                                None | Some(AuthCommand::Stop) => {
                                    let _ = machine.step(AuthInput::Stop);
                                    publish_status(&status_tx, &event_tx, &machine, current_gen);
                                    break 'outer;
                                }
                                Some(AuthCommand::Repair { reply }) => {
                                    match perform_repair(
                                        &store,
                                        &mut cached_key,
                                        &mut machine,
                                        &status_tx,
                                        &event_tx,
                                        &next_gen,
                                        current_gen,
                                    ) {
                                        Ok(barrier) => {
                                            let _ = reply.send(Ok(barrier));
                                            mode = RunMode::StartConnect;
                                            break;
                                        }
                                        Err(error) => {
                                            machine.halt_with_error(
                                                "清除本地 TS6 授权密钥失败，未发起重新配对（分类码：KEY_CLEAR_FAILED）".into(),
                                            );
                                            publish_status(&status_tx, &event_tx, &machine, current_gen);
                                            let _ = reply.send(Err(error));
                                            mode = RunMode::WaitCommands;
                                            break;
                                        }
                                    }
                                }
                                Some(AuthCommand::BeginSynchronizing { connection_gen }) => {
                                    if connection_gen.is_none_or(|gen| gen == current_gen)
                                        && machine.step(AuthInput::BeginSynchronizing).is_ok()
                                    {
                                        publish_status(&status_tx, &event_tx, &machine, current_gen);
                                    }
                                }
                                Some(AuthCommand::SyncReady { connection_gen }) => {
                                    if connection_gen.is_none_or(|gen| gen == current_gen)
                                        && machine.step(AuthInput::SyncReady).is_ok()
                                    {
                                        publish_status(&status_tx, &event_tx, &machine, current_gen);
                                    }
                                }
                                Some(AuthCommand::MarkIncompatible { connection_gen }) => {
                                    if connection_gen.is_none_or(|gen| gen == current_gen)
                                        && machine.step(AuthInput::ProtocolIncompatible).is_ok()
                                    {
                                        publish_status(&status_tx, &event_tx, &machine, current_gen);
                                        mode = RunMode::WaitCommands;
                                        break;
                                    }
                                }
                            }
                        }
                        _ = &mut timer => {
                            mode = RunMode::StartConnect;
                            break;
                        }
                    }
                }
            }
            RunMode::WaitCommands => loop {
                match command_rx.recv().await {
                    None | Some(AuthCommand::Stop) => {
                        let _ = machine.step(AuthInput::Stop);
                        publish_status(&status_tx, &event_tx, &machine, current_gen);
                        break 'outer;
                    }
                    Some(AuthCommand::Repair { reply }) => {
                        match perform_repair(
                            &store,
                            &mut cached_key,
                            &mut machine,
                            &status_tx,
                            &event_tx,
                            &next_gen,
                            current_gen,
                        ) {
                            Ok(barrier) => {
                                let _ = reply.send(Ok(barrier));
                                mode = RunMode::StartConnect;
                                break;
                            }
                            Err(error) => {
                                let _ = reply.send(Err(error));
                            }
                        }
                    }
                    Some(AuthCommand::BeginSynchronizing { connection_gen }) => {
                        if connection_gen.is_none_or(|gen| gen == current_gen)
                            && machine.step(AuthInput::BeginSynchronizing).is_ok()
                        {
                            publish_status(&status_tx, &event_tx, &machine, current_gen);
                        }
                    }
                    Some(AuthCommand::SyncReady { connection_gen }) => {
                        if connection_gen.is_none_or(|gen| gen == current_gen)
                            && machine.step(AuthInput::SyncReady).is_ok()
                        {
                            publish_status(&status_tx, &event_tx, &machine, current_gen);
                        }
                    }
                    Some(AuthCommand::MarkIncompatible { connection_gen }) => {
                        if connection_gen.is_none_or(|gen| gen == current_gen)
                            && machine.step(AuthInput::ProtocolIncompatible).is_ok()
                        {
                            publish_status(&status_tx, &event_tx, &machine, current_gen);
                        }
                    }
                }
            },
        }
    }
    tracing::info!("TS6 认证服务已停止");
}

struct Session<'a> {
    config: &'a Ts6AuthConfig,
    store: &'a Ts6ApiKeyStore,
    machine: &'a mut AuthMachine,
    cached_key: &'a mut Option<String>,
    status_tx: &'a watch::Sender<AuthStatus>,
    event_tx: &'a mpsc::Sender<Ts6AuthEvent>,
    next_gen: &'a AtomicU64,
    command_rx: &'a mut mpsc::UnboundedReceiver<AuthCommand>,
    transport: Option<TransportClient>,
    events: Option<mpsc::Receiver<TransportEvent>>,
    auth_timer: Pin<Box<Sleep>>,
    connection_gen: u64,
}

impl<'a> Session<'a> {
    fn publish(&self) {
        publish_status(
            self.status_tx,
            self.event_tx,
            self.machine,
            self.connection_gen,
        );
    }

    fn arm_auth_timer(&mut self) {
        self.auth_timer
            .as_mut()
            .reset(Instant::now() + self.config.auth_timeout);
    }

    fn disarm_auth_timer(&mut self) {
        self.auth_timer
            .as_mut()
            .reset(Instant::now() + AUTH_TIMER_IDLE);
    }

    async fn close_transport(&mut self) {
        // 先关闭并丢弃事件接收端，立即解除传输任务可能阻塞在 event_tx.send 上的背压死锁。
        if let Some(mut events) = self.events.take() {
            events.close();
            drop(events);
        }
        if let Some(transport) = self.transport.take() {
            let _ = tokio::time::timeout(TRANSPORT_CLOSE_TIMEOUT, transport.close()).await;
        }
    }

    async fn send_text(&self, text: String) -> Result<(), TransportError> {
        match self.transport.as_ref() {
            Some(transport) => transport.send_text(text).await,
            None => Err(TransportError::Closed),
        }
    }

    async fn forward_frame(&mut self, text: &str) -> Option<SessionOutcome> {
        let sanitized = sanitize_downstream_frame(text)?;
        let frame = Ts6Frame {
            connection_gen: self.connection_gen,
            payload: sanitized,
        };
        match self.event_tx.try_send(Ts6AuthEvent::Frame(frame)) {
            Ok(()) => None,
            Err(mpsc::error::TrySendError::Full(_)) => {
                tracing::warn!(
                    connection_gen = self.connection_gen,
                    "TS6 下游帧通道饱和，触发断连重连重建快照"
                );
                self.handle_transport_failed("TS6 事件队列过载".into())
                    .await
            }
            Err(mpsc::error::TrySendError::Closed(_)) => None,
        }
    }

    async fn handle_command(&mut self, command: Option<AuthCommand>) -> Option<SessionOutcome> {
        match command {
            None | Some(AuthCommand::Stop) => {
                let _ = self.machine.step(AuthInput::Stop);
                self.publish();
                self.close_transport().await;
                Some(SessionOutcome::Stopped)
            }
            Some(AuthCommand::Repair { reply }) => {
                if self.machine.state() == AwaitingApproval {
                    let _ = reply.send(Err(AuthError::AwaitingApproval));
                    return None;
                }
                self.close_transport().await;
                match perform_repair(
                    self.store,
                    self.cached_key,
                    self.machine,
                    self.status_tx,
                    self.event_tx,
                    self.next_gen,
                    self.connection_gen,
                ) {
                    Ok(barrier) => {
                        let _ = reply.send(Ok(barrier));
                        Some(SessionOutcome::RestartImmediate)
                    }
                    Err(error) => {
                        self.machine.halt_with_error(
                            "清除本地 TS6 授权密钥失败，未发起重新配对（分类码：KEY_CLEAR_FAILED）"
                                .into(),
                        );
                        self.publish();
                        let _ = reply.send(Err(error));
                        Some(SessionOutcome::Halted)
                    }
                }
            }
            Some(AuthCommand::BeginSynchronizing { connection_gen }) => {
                if connection_gen.is_none_or(|gen| gen == self.connection_gen)
                    && self.machine.step(AuthInput::BeginSynchronizing).is_ok()
                {
                    self.publish();
                }
                None
            }
            Some(AuthCommand::SyncReady { connection_gen }) => {
                if connection_gen.is_none_or(|gen| gen == self.connection_gen)
                    && self.machine.step(AuthInput::SyncReady).is_ok()
                {
                    self.publish();
                }
                None
            }
            Some(AuthCommand::MarkIncompatible { connection_gen }) => {
                if connection_gen.is_none_or(|gen| gen == self.connection_gen)
                    && self.machine.step(AuthInput::ProtocolIncompatible).is_ok()
                {
                    self.publish();
                    self.close_transport().await;
                    tracing::warn!(
                        connection_gen = self.connection_gen,
                        "TS6 协议负载不兼容，已停止自动重试"
                    );
                    return Some(SessionOutcome::Halted);
                }
                None
            }
        }
    }

    async fn handle_event(&mut self, event: Option<TransportEvent>) -> Option<SessionOutcome> {
        match event {
            Some(TransportEvent::Opened) => self.handle_opened().await,
            Some(TransportEvent::Message(text)) => self.handle_message(text).await,
            Some(TransportEvent::Closed { code, reason }) => self.handle_closed(code, reason).await,
            Some(TransportEvent::Failed { message }) => self.handle_transport_failed(message).await,
            None => {
                self.handle_closed(None, Some("传输任务已结束".into()))
                    .await
            }
        }
    }

    async fn handle_opened(&mut self) -> Option<SessionOutcome> {
        let has_existing_key = self
            .cached_key
            .as_deref()
            .is_some_and(|key| !key.is_empty());
        if self
            .machine
            .step(AuthInput::SocketOpened { has_existing_key })
            .is_err()
        {
            return None;
        }
        self.publish();
        let api_key = self.cached_key.as_deref().filter(|key| !key.is_empty());
        let request = match build_auth_request(api_key) {
            Ok(request) => request,
            Err(_) => {
                let _ = self.machine.step(AuthInput::AuthMalformed {
                    reason: "无法构造认证请求".into(),
                });
                self.publish();
                self.close_transport().await;
                return Some(SessionOutcome::Halted);
            }
        };
        if let Err(error) = self.send_text(request).await {
            return self.handle_transport_failed(error.to_string()).await;
        }
        if let Ok(effects) = self.machine.step(AuthInput::AuthRequestSent) {
            apply_key_effects(self.store, self.cached_key, &effects);
            self.publish();
        }
        self.arm_auth_timer();
        tracing::info!(
            pairing = !has_existing_key,
            connection_gen = self.connection_gen,
            "已向 TS6 Remote Apps 发送认证请求"
        );
        None
    }

    async fn handle_message(&mut self, text: String) -> Option<SessionOutcome> {
        match self.machine.state() {
            Authenticating | AwaitingApproval => match parse_auth_response(&text) {
                Ok(AuthResponse::Success { api_key }) => {
                    if let Ok(effects) = self.machine.step(AuthInput::AuthSucceeded {
                        new_api_key: api_key,
                    }) {
                        let issued_new_key = effects
                            .iter()
                            .any(|effect| matches!(effect, AuthEffect::SaveApiKey(_)));
                        apply_key_effects(self.store, self.cached_key, &effects);
                        self.publish();
                        self.disarm_auth_timer();
                        tracing::info!(
                            new_key_issued = issued_new_key,
                            connection_gen = self.connection_gen,
                            "TS6 Remote Apps 认证成功"
                        );
                        return self.forward_frame(&text).await;
                    }
                    None
                }
                Ok(AuthResponse::Failure { kind, message }) => {
                    let _ = self.machine.step(AuthInput::AuthFailed { kind, message });
                    self.publish();
                    self.close_transport().await;
                    tracing::warn!(
                        state = ?self.machine.state(),
                        connection_gen = self.connection_gen,
                        "TS6 Remote Apps 认证未通过，已停止自动重试"
                    );
                    Some(SessionOutcome::Halted)
                }
                Err(error) => {
                    let _ = self.machine.step(AuthInput::AuthMalformed {
                        reason: error.to_string(),
                    });
                    self.publish();
                    self.close_transport().await;
                    tracing::warn!(
                        connection_gen = self.connection_gen,
                        "TS6 认证响应结构不兼容，已停止自动重试"
                    );
                    Some(SessionOutcome::Halted)
                }
            },
            Authenticated | Synchronizing | Ready => self.forward_frame(&text).await,
            _ => None,
        }
    }

    async fn handle_closed(
        &mut self,
        code: Option<u16>,
        reason: Option<String>,
    ) -> Option<SessionOutcome> {
        self.disarm_auth_timer();
        match self
            .machine
            .step(AuthInput::ConnectionClosed { code, reason })
        {
            Ok(effects) => {
                self.publish();
                self.close_transport().await;
                match retry_attempt(&effects) {
                    Some(attempt) => Some(SessionOutcome::Retry { attempt }),
                    None => Some(SessionOutcome::Halted),
                }
            }
            Err(_) => {
                self.close_transport().await;
                Some(SessionOutcome::Halted)
            }
        }
    }

    async fn handle_transport_failed(&mut self, reason: String) -> Option<SessionOutcome> {
        self.disarm_auth_timer();
        match self.machine.step(AuthInput::TransportFailed { reason }) {
            Ok(effects) => {
                self.publish();
                self.close_transport().await;
                match retry_attempt(&effects) {
                    Some(attempt) => Some(SessionOutcome::Retry { attempt }),
                    None => Some(SessionOutcome::Halted),
                }
            }
            Err(_) => {
                self.close_transport().await;
                Some(SessionOutcome::Halted)
            }
        }
    }

    async fn handle_timeout(&mut self) -> Option<SessionOutcome> {
        self.disarm_auth_timer();
        match self.machine.step(AuthInput::AuthTimeout) {
            Ok(effects) => {
                self.publish();
                self.close_transport().await;
                match retry_attempt(&effects) {
                    Some(attempt) => Some(SessionOutcome::Retry { attempt }),
                    None => Some(SessionOutcome::Halted),
                }
            }
            Err(_) => None,
        }
    }

    async fn run(mut self) -> SessionOutcome {
        loop {
            let wake = tokio::select! {
                biased;
                command = self.command_rx.recv() => WakeUp::Command(command),
                event = async {
                    match self.events.as_mut() {
                        Some(events) => events.recv().await,
                        None => std::future::pending::<Option<TransportEvent>>().await,
                    }
                } => WakeUp::Event(event),
                _ = self.auth_timer.as_mut() => WakeUp::Timer,
            };
            let outcome = match wake {
                WakeUp::Command(command) => self.handle_command(command).await,
                WakeUp::Event(event) => self.handle_event(event).await,
                WakeUp::Timer => self.handle_timeout().await,
            };
            if let Some(outcome) = outcome {
                return outcome;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn retry_logging_limits_info_to_the_first_three_attempts() {
        use std::sync::Mutex;
        use tracing::{Event, Level, Subscriber};
        use tracing_subscriber::{layer::Context, prelude::*, Layer};

        struct RecordLevels(Arc<Mutex<Vec<Level>>>);
        impl<S: Subscriber> Layer<S> for RecordLevels {
            fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
                self.0.lock().unwrap().push(*event.metadata().level());
            }
        }

        let levels = Arc::new(Mutex::new(Vec::new()));
        let subscriber = tracing_subscriber::registry().with(RecordLevels(Arc::clone(&levels)));
        tracing::subscriber::with_default(subscriber, || {
            for attempt in [0, 1, 2, 3, u32::MAX, 0] {
                super::log_retry(attempt, 8000);
            }
        });
        assert_eq!(
            *levels.lock().unwrap(),
            [
                Level::INFO,
                Level::INFO,
                Level::INFO,
                Level::DEBUG,
                Level::DEBUG,
                Level::INFO
            ]
        );
    }

    use std::{
        env, fs,
        future::Future,
        io,
        path::{Path, PathBuf},
        pin::Pin,
        sync::{
            atomic::{AtomicU64, AtomicUsize, Ordering},
            Arc,
        },
        time::Instant as StdInstant,
    };

    use futures_util::{SinkExt, StreamExt};
    use tokio::{
        net::{TcpListener, TcpStream},
        sync::{mpsc as test_mpsc, Notify},
        task::JoinHandle,
        time::Duration,
    };
    use tokio_tungstenite::{
        accept_async,
        tungstenite::protocol::{frame::coding::CloseCode, CloseFrame},
        tungstenite::Message,
        WebSocketStream,
    };

    use super::*;

    #[test]
    fn identifier_and_client_metadata_follow_ts6_constraints(
    ) -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(TS6_APP_IDENTIFIER, "io.github.yhxglsa.teamspeakoverlay");
        assert!(is_valid_app_identifier(TS6_APP_IDENTIFIER));
        assert!(!is_valid_app_identifier("io.github.Bad-Id1"));
        assert!(!is_valid_app_identifier(""));
        assert_eq!(TS6_CLIENT_AUTHOR, "yhxglsa2016");
        assert!(TS6_CLIENT_DESCRIPTION.contains("悬浮窗"));
        assert!(TS6_CLIENT_DESCRIPTION.contains(TS6_CLIENT_AUTHOR));

        let request: Value = serde_json::from_str(&build_auth_request(None)?)?;
        assert_eq!(request["type"], "auth");
        let payload = request["payload"].as_object().ok_or("payload missing")?;
        assert_eq!(payload["identifier"], TS6_APP_IDENTIFIER);
        assert_eq!(payload["version"], TS6_CLIENT_VERSION);
        assert_eq!(payload["name"], TS6_CLIENT_NAME);
        assert_eq!(payload["description"], TS6_CLIENT_DESCRIPTION);
        assert_eq!(payload["content"]["apiKey"], "");

        let existing: Value = serde_json::from_str(&build_auth_request(Some("key-123"))?)?;
        assert_eq!(existing["payload"]["content"]["apiKey"], "key-123");
        Ok(())
    }

    #[test]
    fn nine_state_lifecycle_and_authentication_is_separate_from_sync(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut machine = AuthMachine::new();
        assert_eq!(machine.state(), Disconnected);

        assert!(machine.step(AuthInput::StartConnecting)?.is_empty());
        assert_eq!(machine.state(), Connecting);
        machine.step(AuthInput::SocketOpened {
            has_existing_key: false,
        })?;
        assert_eq!(machine.state(), Authenticating);
        machine.step(AuthInput::AuthRequestSent)?;
        assert_eq!(machine.state(), AwaitingApproval);

        let effects = machine.step(AuthInput::AuthSucceeded {
            new_api_key: Some("new-key".into()),
        })?;
        assert_eq!(machine.state(), Authenticated);
        assert_eq!(effects, vec![AuthEffect::SaveApiKey("new-key".into())]);
        assert!(matches!(
            machine.step(AuthInput::SyncReady),
            Err(AuthTransitionError)
        ));
        assert_eq!(machine.state(), Authenticated);

        machine.step(AuthInput::BeginSynchronizing)?;
        assert_eq!(machine.state(), Synchronizing);
        machine.step(AuthInput::SyncReady)?;
        assert_eq!(machine.state(), Ready);
        assert!(machine.status().last_error.is_none());

        // Existing key takes the silent path: Authenticating stays until success.
        let mut existing = AuthMachine::new();
        existing.step(AuthInput::StartConnecting)?;
        existing.step(AuthInput::SocketOpened {
            has_existing_key: true,
        })?;
        existing.step(AuthInput::AuthRequestSent)?;
        assert_eq!(existing.state(), Authenticating);
        let effects = existing.step(AuthInput::AuthSucceeded { new_api_key: None })?;
        assert_eq!(existing.state(), Authenticated);
        assert!(
            effects.is_empty(),
            "missing new key must not overwrite old key"
        );
        Ok(())
    }

    #[test]
    fn awaiting_approval_close_and_timeout_enter_rejected_without_retry(
    ) -> Result<(), Box<dyn std::error::Error>> {
        for input in [
            AuthInput::ConnectionClosed {
                code: Some(1006),
                reason: None,
            },
            AuthInput::ConnectionClosed {
                code: None,
                reason: Some("连接被对端异常中断".into()),
            },
            AuthInput::TransportFailed {
                reason: "连接断开".into(),
            },
            AuthInput::AuthTimeout,
        ] {
            let mut machine = AuthMachine::new();
            machine.step(AuthInput::StartConnecting)?;
            machine.step(AuthInput::SocketOpened {
                has_existing_key: false,
            })?;
            machine.step(AuthInput::AuthRequestSent)?;
            assert_eq!(machine.state(), AwaitingApproval);
            let effects = machine.step(input)?;
            assert_eq!(machine.state(), Rejected);
            assert!(retry_attempt(&effects).is_none());
            assert!(machine.status().last_error.is_some());
            assert!(machine.step(AuthInput::StartConnecting).is_err());
            assert_eq!(machine.state(), Rejected);
            let repair = machine.step(AuthInput::Repair)?;
            assert_eq!(machine.state(), Disconnected);
            assert!(repair.contains(&AuthEffect::ClearApiKey));
            assert!(repair.contains(&AuthEffect::ConnectNow));
            machine.step(AuthInput::StartConnecting)?;
            assert_eq!(machine.state(), Connecting);
        }
        Ok(())
    }

    #[test]
    fn rejection_incompatible_and_repair_effects_are_explicit(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let reach_authenticating =
            |has_existing_key: bool| -> Result<AuthMachine, AuthTransitionError> {
                let mut machine = AuthMachine::new();
                machine.step(AuthInput::StartConnecting)?;
                machine.step(AuthInput::SocketOpened { has_existing_key })?;
                machine.step(AuthInput::AuthRequestSent)?;
                Ok(machine)
            };

        let mut rejected = reach_authenticating(true)?;
        let effects = rejected.step(AuthInput::AuthFailed {
            kind: AuthFailureKind::Rejected,
            message: Some("key revoked".into()),
        })?;
        assert!(effects.is_empty());
        assert_eq!(rejected.state(), Rejected);
        let rejected_error = rejected.status().last_error.unwrap_or_default();
        assert!(!rejected_error.contains("key revoked"));
        assert!(rejected_error.contains("AUTH_REJECTED"));
        assert!(rejected.step(AuthInput::StartConnecting).is_err());

        let mut incompatible = reach_authenticating(true)?;
        incompatible.step(AuthInput::AuthMalformed {
            reason: "unexpected frame".into(),
        })?;
        assert_eq!(incompatible.state(), Incompatible);
        assert!(incompatible.step(AuthInput::StartConnecting).is_err());
        incompatible.step(AuthInput::Repair)?;
        assert_eq!(incompatible.state(), Disconnected);

        let mut incompatible_status = AuthMachine::new();
        incompatible_status.step(AuthInput::StartConnecting)?;
        incompatible_status.step(AuthInput::SocketOpened {
            has_existing_key: true,
        })?;
        incompatible_status.step(AuthInput::AuthRequestSent)?;
        incompatible_status.step(AuthInput::AuthFailed {
            kind: AuthFailureKind::Incompatible,
            message: Some("unsupported protocol version".into()),
        })?;
        assert_eq!(incompatible_status.state(), Incompatible);
        Ok(())
    }

    #[test]
    fn timeout_and_reconnect_attempt_sequence_and_success_reset(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut machine = AuthMachine::new();
        machine.step(AuthInput::StartConnecting)?;
        machine.step(AuthInput::SocketOpened {
            has_existing_key: true,
        })?;
        machine.step(AuthInput::AuthRequestSent)?;
        for expected_attempt in 0..5 {
            if expected_attempt > 0 {
                machine.step(AuthInput::StartConnecting)?;
                machine.step(AuthInput::SocketOpened {
                    has_existing_key: true,
                })?;
                machine.step(AuthInput::AuthRequestSent)?;
            }
            let effects = machine.step(AuthInput::AuthTimeout)?;
            assert_eq!(machine.state(), Disconnected);
            assert_eq!(retry_attempt(&effects), Some(expected_attempt));
        }
        // A successful auth resets the attempt counter; a later close starts at 1s again.
        machine.step(AuthInput::StartConnecting)?;
        machine.step(AuthInput::SocketOpened {
            has_existing_key: true,
        })?;
        machine.step(AuthInput::AuthRequestSent)?;
        machine.step(AuthInput::AuthSucceeded { new_api_key: None })?;
        assert_eq!(machine.state(), Authenticated);
        assert_eq!(machine.retry_attempt(), 0);
        let effects = machine.step(AuthInput::ConnectionClosed {
            code: Some(1000),
            reason: None,
        })?;
        assert_eq!(machine.state(), Disconnected);
        assert_eq!(retry_attempt(&effects), Some(0));
        Ok(())
    }

    #[test]
    fn backoff_schedule_jitter_and_injection_are_deterministic() {
        let policy = BackoffPolicy::default();
        assert_eq!(policy.delay_ms(0, 0.0), 1_000);
        assert_eq!(policy.delay_ms(1, 0.0), 2_000);
        assert_eq!(policy.delay_ms(2, 0.0), 4_000);
        assert_eq!(policy.delay_ms(3, 0.0), 8_000);
        assert_eq!(policy.delay_ms(4, 0.0), 8_000);
        assert_eq!(policy.delay_ms(30, 0.0), 8_000);

        assert_eq!(policy.delay_ms(0, 1.0), 1_200);
        assert_eq!(policy.delay_ms(0, -1.0), 800);
        assert_eq!(policy.delay_ms(1, 1.0), 2_400);
        assert_eq!(policy.delay_ms(1, -1.0), 1_600);
        assert_eq!(policy.delay_ms(3, 1.0), 9_600);
        assert_eq!(policy.delay_ms(3, -1.0), 6_400);
        assert_eq!(policy.delay_ms(0, 8.0), 1_200);
        assert_eq!(policy.delay_ms(0, f64::NAN), 1_000);

        let jitter = FixedJitter(-0.5);
        assert_eq!(jitter.sample(), -0.5);
        let system = SystemJitter;
        for _ in 0..64 {
            let sample = system.sample();
            assert!((-1.0..=1.0).contains(&sample));
        }
    }

    #[test]
    fn parse_auth_response_keeps_or_updates_key_and_classifies_failures(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let with_key = parse_auth_response(
            r#"{"type":"auth","status":{"code":0},"payload":{"apiKey":"fresh-key","connections":[]}}"#,
        )?;
        assert_eq!(
            with_key,
            AuthResponse::Success {
                api_key: Some("fresh-key".into())
            }
        );
        let without_key = parse_auth_response(
            r#"{"type":"auth","status":{"code":0,"message":"ok"},"payload":{"connections":[],"currentConnectionId":0}}"#,
        )?;
        assert_eq!(without_key, AuthResponse::Success { api_key: None });
        let empty_key =
            parse_auth_response(r#"{"type":"auth","status":{"code":0},"payload":{"apiKey":""}}"#)?;
        assert_eq!(empty_key, AuthResponse::Success { api_key: None });
        let no_payload = parse_auth_response(r#"{"type":"auth","status":{"code":0}}"#)?;
        assert_eq!(no_payload, AuthResponse::Success { api_key: None });
        let sanitized = sanitize_downstream_frame(
            r#"{"type":"auth","status":{"code":0},"payload":{"apiKey":"secret","connections":[{"id":"1"}]}}"#,
        )
        .ok_or("sanitize failed")?;
        assert!(!sanitized.contains("secret"));
        assert!(sanitized.contains("\"connections\""));

        let rejected = parse_auth_response(
            r#"{"type":"auth","status":{"code":7,"message":"authorization revoked"}}"#,
        )?;
        assert_eq!(
            rejected,
            AuthResponse::Failure {
                kind: AuthFailureKind::Rejected,
                message: Some("authorization revoked".into())
            }
        );
        let incompatible = parse_auth_response(
            r#"{"type":"auth","status":{"code":9,"message":"unsupported protocol version"}}"#,
        )?;
        assert_eq!(
            incompatible,
            AuthResponse::Failure {
                kind: AuthFailureKind::Incompatible,
                message: Some("unsupported protocol version".into())
            }
        );
        assert!(matches!(
            parse_auth_response("not json"),
            Err(AuthParseError::InvalidJson)
        ));
        assert!(matches!(
            parse_auth_response(r#"{"type":"talkStatusChanged","payload":{}}"#),
            Err(AuthParseError::UnexpectedFrame)
        ));
        assert!(matches!(
            parse_auth_response(r#"{"type":"auth","payload":{}}"#),
            Err(AuthParseError::MissingStatus)
        ));
        Ok(())
    }

    #[test]
    fn server_uid_is_stripped_recursively_before_ts6_frames_reach_session() {
        let sanitized = sanitize_downstream_frame(
            r#"{"payload":{"connections":[{"properties":{"name":"Visible name","uniqueIdentifier":"uid-marker"}}],"unique_identifier":"uid-marker"}}"#,
        ).unwrap();
        assert!(sanitized.contains("Visible name"));
        assert!(!sanitized.contains("uid-marker"));
        assert!(!sanitized.contains("uniqueIdentifier"));
        assert!(!sanitized.contains("unique_identifier"));
    }

    #[test]
    fn config_validation_rejects_invalid_values() {
        assert!(matches!(
            Ts6AuthConfig {
                port: 0,
                ..Default::default()
            }
            .validate(),
            Err(AuthError::InvalidPort)
        ));
        assert!(matches!(
            Ts6AuthConfig {
                connect_timeout: Duration::ZERO,
                ..Default::default()
            }
            .validate(),
            Err(AuthError::InvalidTimeout)
        ));
        assert!(matches!(
            Ts6AuthConfig {
                backoff: BackoffPolicy {
                    base_ms: 0,
                    ..BackoffPolicy::default()
                },
                ..Default::default()
            }
            .validate(),
            Err(AuthError::InvalidBackoff)
        ));
    }

    static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> io::Result<Self> {
            loop {
                let sequence = TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
                let path = env::temp_dir().join(format!(
                    "teamspeak-overlay-auth-test-{}-{sequence}",
                    std::process::id()
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Ok(Self(path)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(error),
                }
            }
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    type ServerFuture = Pin<Box<dyn Future<Output = ()> + Send>>;
    type ServerHandler =
        Arc<dyn Fn(WebSocketStream<TcpStream>, usize) -> ServerFuture + Send + Sync>;

    struct ServerGuard {
        port: u16,
        accepts: Arc<AtomicUsize>,
        task: JoinHandle<()>,
    }

    impl Drop for ServerGuard {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn spawn_server(handler: ServerHandler) -> io::Result<ServerGuard> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let accepts = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&accepts);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let index = counter.fetch_add(1, Ordering::SeqCst);
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    if let Ok(socket) = accept_async(stream).await {
                        handler(socket, index).await;
                    }
                });
            }
        });
        Ok(ServerGuard {
            port,
            accepts,
            task,
        })
    }

    fn test_config(port: u16) -> Ts6AuthConfig {
        Ts6AuthConfig {
            port,
            connect_timeout: Duration::from_secs(2),
            auth_timeout: Duration::from_secs(2),
            backoff: BackoffPolicy {
                base_ms: 80,
                max_ms: 320,
                jitter_ratio: 0.20,
            },
            jitter: Arc::new(FixedJitter(0.0)),
        }
    }

    async fn read_json(socket: &mut WebSocketStream<TcpStream>) -> Option<Value> {
        for _ in 0..5 {
            match socket.next().await {
                Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).ok(),
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return None,
                Some(Ok(_)) => continue,
            }
        }
        None
    }

    async fn drain_until_close(socket: &mut WebSocketStream<TcpStream>) {
        while let Some(frame) = socket.next().await {
            match frame {
                Ok(Message::Close(_)) | Err(_) => break,
                Ok(_) => {}
            }
        }
    }

    async fn wait_for_state(
        receiver: &mut watch::Receiver<AuthStatus>,
        target: Ts6AuthState,
        timeout: Duration,
    ) -> AuthStatus {
        let deadline = StdInstant::now() + timeout;
        loop {
            let current = receiver.borrow_and_update().clone();
            if current.state == target {
                return current;
            }
            let remaining = deadline.saturating_duration_since(StdInstant::now());
            if remaining.is_zero() {
                panic!(
                    "等待状态 {target:?} 超时，当前状态 {:?}，错误 {:?}",
                    current.state, current.last_error
                );
            }
            match tokio::time::timeout(remaining, receiver.changed()).await {
                Ok(Ok(())) => {}
                _ => panic!(
                    "等待状态 {target:?} 超时，当前状态 {:?}，错误 {:?}",
                    current.state, current.last_error
                ),
            }
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn auth_success_preserves_old_key_and_sync_states_are_separate(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let store = Ts6ApiKeyStore::in_directory(directory.path());
        store.save("old-key")?;
        let (request_tx, mut request_rx) = test_mpsc::unbounded_channel::<Value>();

        let handler: ServerHandler = {
            let request_tx = request_tx.clone();
            Arc::new(move |mut socket, _index| {
                let request_tx = request_tx.clone();
                Box::pin(async move {
                    if let Some(request) = read_json(&mut socket).await {
                        let _ = request_tx.send(request);
                    }
                    let response = r#"{"type":"auth","status":{"code":0,"message":"ok"},"payload":{"connections":[],"currentConnectionId":0}}"#;
                    let _ = socket.send(Message::Text(response.into())).await;
                    drain_until_close(&mut socket).await;
                })
            })
        };
        let server = spawn_server(handler).await?;

        let mut client = Ts6AuthClient::spawn(test_config(server.port), store.clone())?;
        let mut status_rx = client.subscribe_status();

        let request = tokio::time::timeout(Duration::from_secs(2), request_rx.recv())
            .await
            .map_err(|_| "request timeout")?
            .ok_or("request channel closed")?;
        assert_eq!(request["type"], "auth");
        assert_eq!(request["payload"]["identifier"], TS6_APP_IDENTIFIER);
        assert_eq!(request["payload"]["content"]["apiKey"], "old-key");

        wait_for_state(&mut status_rx, Authenticated, Duration::from_secs(2)).await;
        assert!(client.status().last_error.is_none());
        assert_eq!(store.load()?, Some("old-key".into()));

        let forwarded = loop {
            let event = tokio::time::timeout(Duration::from_secs(2), client.events().recv())
                .await
                .map_err(|_| "frame timeout")?
                .ok_or("event channel closed")?;
            if let Ts6AuthEvent::Frame(frame) = event {
                assert_eq!(frame.connection_gen, 1);
                break frame.payload;
            }
        };
        assert!(forwarded.contains("\"connections\""));
        assert!(request_rx.try_recv().is_err());

        client.begin_synchronizing()?;
        wait_for_state(&mut status_rx, Synchronizing, Duration::from_secs(2)).await;
        client.mark_sync_ready()?;
        wait_for_state(&mut status_rx, Ready, Duration::from_secs(2)).await;

        tokio::time::timeout(Duration::from_secs(2), client.shutdown())
            .await
            .map_err(|_| "shutdown timeout")?;
        assert_eq!(status_rx.borrow().state, Disconnected);
        assert_eq!(server.accepts.load(Ordering::SeqCst), 1);
        Ok(())
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn awaiting_approval_abnormal_close_rejects_without_retry_and_repair_pairs_again(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let store = Ts6ApiKeyStore::in_directory(directory.path());
        let (request_tx, mut request_rx) = test_mpsc::unbounded_channel::<Value>();
        let drop_notify = Arc::new(Notify::new());

        let handler: ServerHandler = {
            let request_tx = request_tx.clone();
            let drop_notify = Arc::clone(&drop_notify);
            Arc::new(move |mut socket, index| {
                let request_tx = request_tx.clone();
                let drop_notify = Arc::clone(&drop_notify);
                Box::pin(async move {
                    if let Some(request) = read_json(&mut socket).await {
                        let _ = request_tx.send(request);
                    }
                    if index == 0 {
                        drop_notify.notified().await;
                        // Drop without a WebSocket close frame: client observes abnormal close.
                        drop(socket);
                    } else {
                        let response = r#"{"type":"auth","status":{"code":0},"payload":{"apiKey":"paired-key","connections":[],"currentConnectionId":0}}"#;
                        let _ = socket.send(Message::Text(response.into())).await;
                        drain_until_close(&mut socket).await;
                    }
                })
            })
        };
        let server = spawn_server(handler).await?;

        let client = Ts6AuthClient::spawn(test_config(server.port), store.clone())?;
        let mut status_rx = client.subscribe_status();

        let first_request = tokio::time::timeout(Duration::from_secs(2), request_rx.recv())
            .await
            .map_err(|_| "first request timeout")?
            .ok_or("request channel closed")?;
        assert_eq!(first_request["payload"]["content"]["apiKey"], "");
        wait_for_state(&mut status_rx, AwaitingApproval, Duration::from_secs(2)).await;

        drop_notify.notify_one();
        wait_for_state(&mut status_rx, Rejected, Duration::from_secs(2)).await;
        assert!(status_rx.borrow().last_error.is_some());

        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(server.accepts.load(Ordering::SeqCst), 1);
        assert!(request_rx.try_recv().is_err(), "must not re-request auth");

        client.repair().await?;
        let second_request = tokio::time::timeout(Duration::from_secs(2), request_rx.recv())
            .await
            .map_err(|_| "second request timeout")?
            .ok_or("request channel closed")?;
        assert_eq!(second_request["payload"]["content"]["apiKey"], "");
        wait_for_state(&mut status_rx, Authenticated, Duration::from_secs(2)).await;
        assert_eq!(store.load()?, Some("paired-key".into()));
        assert_eq!(server.accepts.load(Ordering::SeqCst), 2);

        tokio::time::timeout(Duration::from_secs(2), client.shutdown())
            .await
            .map_err(|_| "shutdown timeout")?;
        Ok(())
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn clean_close_reconnects_with_backoff_and_keeps_saved_key_then_shutdown_joins(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let store = Ts6ApiKeyStore::in_directory(directory.path());
        let (request_tx, mut request_rx) = test_mpsc::unbounded_channel::<Value>();
        let close_notify = Arc::new(Notify::new());

        let handler: ServerHandler = {
            let request_tx = request_tx.clone();
            let close_notify = Arc::clone(&close_notify);
            Arc::new(move |mut socket, index| {
                let request_tx = request_tx.clone();
                let close_notify = Arc::clone(&close_notify);
                Box::pin(async move {
                    if let Some(request) = read_json(&mut socket).await {
                        let _ = request_tx.send(request);
                    }
                    if index == 0 {
                        let response = r#"{"type":"auth","status":{"code":0},"payload":{"apiKey":"session-key","connections":[],"currentConnectionId":0}}"#;
                        let _ = socket.send(Message::Text(response.into())).await;
                        close_notify.notified().await;
                        let _ = socket
                            .send(Message::Close(Some(CloseFrame {
                                code: CloseCode::Normal,
                                reason: "".into(),
                            })))
                            .await;
                        drain_until_close(&mut socket).await;
                    } else {
                        let response = r#"{"type":"auth","status":{"code":0},"payload":{"connections":[],"currentConnectionId":0}}"#;
                        let _ = socket.send(Message::Text(response.into())).await;
                        drain_until_close(&mut socket).await;
                    }
                })
            })
        };
        let server = spawn_server(handler).await?;

        let client = Ts6AuthClient::spawn(test_config(server.port), store.clone())?;
        let mut status_rx = client.subscribe_status();

        let first_request = tokio::time::timeout(Duration::from_secs(2), request_rx.recv())
            .await
            .map_err(|_| "first request timeout")?
            .ok_or("request channel closed")?;
        assert_eq!(first_request["payload"]["content"]["apiKey"], "");
        wait_for_state(&mut status_rx, Authenticated, Duration::from_secs(2)).await;
        assert_eq!(store.load()?, Some("session-key".into()));

        let close_started = StdInstant::now();
        close_notify.notify_one();
        let second_request = tokio::time::timeout(Duration::from_secs(2), request_rx.recv())
            .await
            .map_err(|_| "second request timeout")?
            .ok_or("request channel closed")?;
        let reconnect_delay = close_started.elapsed();
        assert!(
            reconnect_delay >= Duration::from_millis(50),
            "reconnect should wait for backoff, elapsed {reconnect_delay:?}"
        );
        assert_eq!(
            second_request["payload"]["content"]["apiKey"],
            "session-key"
        );
        wait_for_state(&mut status_rx, Authenticated, Duration::from_secs(2)).await;
        assert_eq!(store.load()?, Some("session-key".into()));
        assert_eq!(server.accepts.load(Ordering::SeqCst), 2);

        let shutdown_started = StdInstant::now();
        tokio::time::timeout(Duration::from_secs(1), client.shutdown())
            .await
            .map_err(|_| "shutdown timeout")?;
        assert!(shutdown_started.elapsed() < Duration::from_secs(1));
        assert_eq!(status_rx.borrow().state, Disconnected);
        Ok(())
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn explicit_rejection_stops_retries_without_reopening_requests(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let store = Ts6ApiKeyStore::in_directory(directory.path());
        let (request_tx, mut request_rx) = test_mpsc::unbounded_channel::<Value>();

        let handler: ServerHandler = {
            let request_tx = request_tx.clone();
            Arc::new(move |mut socket, _index| {
                let request_tx = request_tx.clone();
                Box::pin(async move {
                    if let Some(request) = read_json(&mut socket).await {
                        let _ = request_tx.send(request);
                    }
                    let response =
                        r#"{"type":"auth","status":{"code":7,"message":"authorization revoked"}}"#;
                    let _ = socket.send(Message::Text(response.into())).await;
                    drain_until_close(&mut socket).await;
                })
            })
        };
        let server = spawn_server(handler).await?;

        let client = Ts6AuthClient::spawn(test_config(server.port), store.clone())?;
        let mut status_rx = client.subscribe_status();
        let _request = tokio::time::timeout(Duration::from_secs(2), request_rx.recv())
            .await
            .map_err(|_| "request timeout")?
            .ok_or("request channel closed")?;
        wait_for_state(&mut status_rx, Rejected, Duration::from_secs(2)).await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(server.accepts.load(Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(2), client.shutdown())
            .await
            .map_err(|_| "shutdown timeout")?;
        Ok(())
    }

    #[test]
    fn secret_marker_is_redacted_in_debug_last_error_and_all_downstream_frames(
    ) -> Result<(), Box<dyn std::error::Error>> {
        const SECRET: &str = "SUPER_SECRET_KEY_12345";

        let debug_samples = [
            format!(
                "{:?}",
                AuthInput::AuthSucceeded {
                    new_api_key: Some(SECRET.into())
                }
            ),
            format!(
                "{:?}",
                AuthInput::AuthFailed {
                    kind: AuthFailureKind::Rejected,
                    message: Some(format!("rejected {SECRET}")),
                }
            ),
            format!(
                "{:?}",
                AuthInput::AuthMalformed {
                    reason: format!("bad frame {SECRET}"),
                }
            ),
            format!(
                "{:?}",
                AuthInput::TransportFailed {
                    reason: format!("io err {SECRET}"),
                }
            ),
            format!(
                "{:?}",
                AuthInput::ConnectionClosed {
                    code: Some(1008),
                    reason: Some(format!("closed {SECRET}")),
                }
            ),
            format!(
                "{:?}",
                AuthResponse::Success {
                    api_key: Some(SECRET.into()),
                }
            ),
            format!(
                "{:?}",
                AuthResponse::Failure {
                    kind: AuthFailureKind::Incompatible,
                    message: Some(format!("proto {SECRET}")),
                }
            ),
            format!("{:?}", AuthEffect::SaveApiKey(SECRET.into())),
            format!(
                "{:?}",
                Ts6AuthEvent::Frame(Ts6Frame {
                    connection_gen: 1,
                    payload: format!(r#"{{"apiKey":"{SECRET}"}}"#),
                })
            ),
        ];
        for rendered in &debug_samples {
            assert!(
                !rendered.contains(SECRET),
                "Debug output leaked secret: {rendered}"
            );
        }

        // AuthMachine::step 绝不把远端/外部自由文本拼入 last_error。
        let auth_inputs = [
            AuthInput::AuthFailed {
                kind: AuthFailureKind::Rejected,
                message: Some(format!("revoked {SECRET}")),
            },
            AuthInput::AuthFailed {
                kind: AuthFailureKind::Incompatible,
                message: Some(format!("version {SECRET}")),
            },
            AuthInput::AuthMalformed {
                reason: format!("malformed {SECRET}"),
            },
            AuthInput::TransportFailed {
                reason: format!("transport {SECRET}"),
            },
            AuthInput::ConnectionClosed {
                code: Some(1008),
                reason: Some(format!("peer close {SECRET}")),
            },
        ];
        for input in auth_inputs {
            let mut machine = AuthMachine::new();
            machine.step(AuthInput::StartConnecting)?;
            machine.step(AuthInput::SocketOpened {
                has_existing_key: true,
            })?;
            machine.step(AuthInput::AuthRequestSent)?;
            let _ = machine.step(input)?;
            let last_error = machine.status().last_error.unwrap_or_default();
            assert!(!last_error.is_empty());
            assert!(
                !last_error.contains(SECRET),
                "last_error leaked remote text: {last_error}"
            );
        }

        // 所有转发到下游的帧（含嵌套、大小写变体与 Unicode 转义）均须剔除敏感键。
        let frames = [
            format!(
                r#"{{"type":"auth","status":{{"code":0}},"payload":{{"apiKey":"{SECRET}","connections":[]}}}}"#
            ),
            format!(
                r#"{{"type":"talkStatusChanged","apiKey":"{SECRET}","payload":{{"nested":{{"\u0061piKey":"{SECRET}","TOKEN":"{SECRET}"}},"clientId":1}}}}"#
            ),
            format!(
                r#"{{"type":"auth","payload":{{"content":{{"apiKey":"{SECRET}","tokenDpapi":"{SECRET}"}}}}}}"#
            ),
        ];
        for raw in &frames {
            let sanitized = sanitize_downstream_frame(raw).ok_or("sanitize failed")?;
            assert!(
                !sanitized.contains(SECRET),
                "sanitized frame leaked secret: {sanitized}"
            );
            assert!(!sanitized.to_ascii_lowercase().contains("apikey"));
        }
        Ok(())
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn end_to_end_remote_errors_close_reason_and_post_auth_apikey_never_leak(
    ) -> Result<(), Box<dyn std::error::Error>> {
        const SECRET: &str = "SUPER_SECRET_KEY_12345";
        let directory = TestDirectory::new()?;
        let store = Ts6ApiKeyStore::in_directory(directory.path());

        let handler: ServerHandler = Arc::new(move |mut socket, index| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                if index == 0 {
                    let response = format!(
                        r#"{{"type":"auth","status":{{"code":7,"message":"denied {SECRET}"}}}}"#
                    );
                    let _ = socket.send(Message::Text(response.into())).await;
                    drain_until_close(&mut socket).await;
                } else {
                    let auth_ok = format!(
                        r#"{{"type":"auth","status":{{"code":0}},"payload":{{"apiKey":"{SECRET}","connections":[],"currentConnectionId":0}}}}"#
                    );
                    let _ = socket.send(Message::Text(auth_ok.into())).await;
                    let post_auth = format!(
                        r#"{{"type":"talkStatusChanged","payload":{{"connectionId":1,"clientId":2,"status":1,"apiKey":"{SECRET}"}}}}"#
                    );
                    let _ = socket.send(Message::Text(post_auth.into())).await;
                    let _ = socket
                        .send(Message::Close(Some(CloseFrame {
                            code: CloseCode::Policy,
                            reason: format!("closed {SECRET}").into(),
                        })))
                        .await;
                    drain_until_close(&mut socket).await;
                }
            })
        });
        let server = spawn_server(handler).await?;
        let mut client = Ts6AuthClient::spawn(test_config(server.port), store.clone())?;
        let mut status_rx = client.subscribe_status();

        let rejected = wait_for_state(&mut status_rx, Rejected, Duration::from_secs(2)).await;
        let err = rejected.last_error.unwrap_or_default();
        assert!(!err.contains(SECRET));
        assert!(err.contains("AUTH_REJECTED"));

        client.repair().await?;

        // 从统一有序事件流中依次读取 Authenticated、2 条脱敏帧与 Disconnected，避免 watch 合并跳过中间态。
        let mut received_frames = Vec::new();
        let mut saw_authenticated = false;
        let mut disconnected_error = None;
        let deadline = StdInstant::now() + Duration::from_secs(3);
        while (received_frames.len() < 2 || disconnected_error.is_none())
            && StdInstant::now() < deadline
        {
            match tokio::time::timeout(Duration::from_millis(500), client.events().recv()).await {
                Ok(Some(Ts6AuthEvent::Status(status)))
                    if status.connection_gen > rejected.connection_gen =>
                {
                    if status.state == Authenticated {
                        saw_authenticated = true;
                    } else if status.state == Disconnected {
                        disconnected_error = status.last_error;
                    }
                }
                Ok(Some(Ts6AuthEvent::Frame(frame)))
                    if frame.connection_gen > rejected.connection_gen =>
                {
                    assert!(
                        !frame.payload.contains(SECRET),
                        "downstream frame leaked secret: {}",
                        frame.payload
                    );
                    received_frames.push(frame);
                }
                Ok(Some(_)) => {}
                _ => break,
            }
        }
        assert!(saw_authenticated, "should observe Authenticated on gen > 1");
        assert_eq!(received_frames.len(), 2);
        let err = disconnected_error.ok_or("missing Disconnected status after peer close")?;
        assert!(
            !err.contains(SECRET),
            "close reason leaked into last_error: {err}"
        );
        assert!(err.contains("1008"));
        client.shutdown().await;
        Ok(())
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn saturated_transport_queue_shutdown_and_repair_complete_within_one_second(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let store = Ts6ApiKeyStore::in_directory(directory.path());
        let flooded = Arc::new(Notify::new());
        let flooded_server = Arc::clone(&flooded);

        let handler: ServerHandler = Arc::new(move |mut socket, _index| {
            let flooded_server = Arc::clone(&flooded_server);
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                let auth_ok = r#"{"type":"auth","status":{"code":0},"payload":{"apiKey":"flood-key","connections":[],"currentConnectionId":0}}"#;
                if socket.send(Message::Text(auth_ok.into())).await.is_err() {
                    return;
                }
                for seq in 0..96u32 {
                    let frame = format!(
                        r#"{{"type":"talkStatusChanged","payload":{{"connectionId":1,"clientId":1,"status":{},"seq":{seq}}}}}"#,
                        seq % 2
                    );
                    if socket.send(Message::Text(frame.into())).await.is_err() {
                        break;
                    }
                    if seq == 80 {
                        flooded_server.notify_one();
                    }
                }
                flooded_server.notify_one();
                drain_until_close(&mut socket).await;
            })
        });
        let server = spawn_server(handler).await?;
        let mut client = Ts6AuthClient::spawn(test_config(server.port), store)?;
        let mut status_rx = client.subscribe_status();

        wait_for_state(&mut status_rx, Authenticated, Duration::from_secs(2)).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), flooded.notified()).await;

        let repair_started = StdInstant::now();
        let barrier = client.repair_with_barrier().await?;
        // 清理旧代号积压事件后，新代号应迅速完成重连并进入 Authenticated。
        while client.events().try_recv().is_ok() {}
        let deadline = StdInstant::now() + Duration::from_secs(1);
        loop {
            let current = status_rx.borrow_and_update().clone();
            if current.state == Authenticated && current.connection_gen > barrier {
                break;
            }
            let remaining = deadline.saturating_duration_since(StdInstant::now());
            if remaining.is_zero() {
                panic!("repair under saturated queue timed out: {current:?}");
            }
            let _ = tokio::time::timeout(remaining, status_rx.changed()).await;
        }
        assert!(repair_started.elapsed() < Duration::from_secs(1));

        // 再次让队列积压且完全不消费，直接 shutdown 必须在 1s 内无死锁退出。
        let _ = tokio::time::timeout(Duration::from_secs(2), flooded.notified()).await;
        let shutdown_started = StdInstant::now();
        tokio::time::timeout(Duration::from_secs(1), client.shutdown())
            .await
            .map_err(|_| "shutdown under saturated queue deadlocked")?;
        assert!(shutdown_started.elapsed() < Duration::from_secs(1));
        Ok(())
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn bounded_event_channel_backpressure_triggers_recoverable_reconnect(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let directory = TestDirectory::new()?;
        let store = Ts6ApiKeyStore::in_directory(directory.path());

        let handler: ServerHandler = Arc::new(move |mut socket, index| {
            Box::pin(async move {
                let _ = read_json(&mut socket).await;
                let auth_ok = r#"{"type":"auth","status":{"code":0},"payload":{"apiKey":"bp-key","connections":[],"currentConnectionId":0}}"#;
                if socket.send(Message::Text(auth_ok.into())).await.is_err() {
                    return;
                }
                if index == 0 {
                    // 超过有界事件队列容量 256，触发背压断连重连。
                    for seq in 0..(AUTH_EVENT_CHANNEL_CAPACITY + 64) {
                        let frame = format!(
                            r#"{{"type":"talkStatusChanged","payload":{{"connectionId":1,"clientId":1,"status":1,"seq":{seq}}}}}"#
                        );
                        if socket.send(Message::Text(frame.into())).await.is_err() {
                            break;
                        }
                    }
                }
                drain_until_close(&mut socket).await;
            })
        });
        let server = spawn_server(handler).await?;
        let mut client = Ts6AuthClient::spawn(test_config(server.port), store)?;
        let mut status_rx = client.subscribe_status();

        // 等待第 1 代触发背压断连（EVENT_BACKPRESSURE）。
        let deadline = StdInstant::now() + Duration::from_secs(2);
        let overflow_gen = loop {
            let current = status_rx.borrow_and_update().clone();
            if current.state == Disconnected
                && current
                    .last_error
                    .as_deref()
                    .is_some_and(|err| err.contains("EVENT_BACKPRESSURE"))
            {
                break current.connection_gen;
            }
            let remaining = deadline.saturating_duration_since(StdInstant::now());
            if remaining.is_zero() {
                panic!("未观测到 EVENT_BACKPRESSURE 断连，当前状态: {current:?}");
            }
            let _ = tokio::time::timeout(remaining, status_rx.changed()).await;
        };

        // 模拟下游在收到断连后释放旧代号积压事件，随后新代号应自动重连并恢复 Authenticated。
        while client.events().try_recv().is_ok() {}
        let recover_deadline = StdInstant::now() + Duration::from_secs(2);
        loop {
            while client.events().try_recv().is_ok() {}
            let current = status_rx.borrow_and_update().clone();
            if current.state == Authenticated && current.connection_gen > overflow_gen {
                break;
            }
            let remaining = recover_deadline.saturating_duration_since(StdInstant::now());
            if remaining.is_zero() {
                panic!("背压重连未在超时前恢复，当前状态: {current:?}");
            }
            let _ = tokio::time::timeout(remaining, status_rx.changed()).await;
        }
        assert!(server.accepts.load(Ordering::SeqCst) >= 2);
        tokio::time::timeout(Duration::from_secs(1), client.shutdown())
            .await
            .map_err(|_| "shutdown timeout")?;
        Ok(())
    }
}
