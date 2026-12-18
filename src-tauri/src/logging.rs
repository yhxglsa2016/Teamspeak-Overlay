//! Construct safe fields before passing adapter data to tracing at any level.

use serde_json::Value;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::{filter::Targets, layer::SubscriberExt, util::SubscriberInitExt};

use crate::StartupError;

const REDACTED: &str = "[REDACTED]";
const SECRET_KEYS: [&str; 5] = [
    "apiKey",
    "token",
    "tokenDpapi",
    "clientProof",
    "serverProof",
];

/// Build the tracing target filter. Even if the default log level is raised to DEBUG or TRACE
/// in the future, `tungstenite` and `tokio_tungstenite` remain capped at `WARN` so raw
/// WebSocket frames (which may contain `apiKey`) can never be logged by transport dependencies.
pub(crate) fn build_log_targets(default_level: LevelFilter) -> Targets {
    Targets::new()
        .with_default(default_level)
        .with_target("tungstenite", LevelFilter::WARN)
        .with_target("tokio_tungstenite", LevelFilter::WARN)
}

pub(crate) fn initialize() -> Result<(), StartupError> {
    tracing_subscriber::registry()
        .with(build_log_targets(LevelFilter::INFO))
        .with(tracing_subscriber::fmt::layer())
        .try_init()
        .map_err(|_| StartupError::Logging)
}

/// Use for a raw credential or opaque message whose structure is unknown.
pub fn redact_secret(_value: &str) -> &'static str {
    REDACTED
}

/// Redact a parsed key/value pair before adding the value to a log field.
/// Unparsed key/value text must go through `redact_payload`.
pub fn redact_field<'a>(key: &str, value: &'a str) -> &'a str {
    if is_secret_key(key) {
        redact_secret(value)
    } else {
        value
    }
}

fn is_secret_key(key: &str) -> bool {
    SECRET_KEYS
        .iter()
        .any(|secret| key.trim().eq_ignore_ascii_case(secret))
}

/// Redact structured JSON. Opaque input, including unparsed key/value text,
/// malformed JSON and bare values, is masked in full.
pub fn redact_payload(input: &str) -> String {
    match serde_json::from_str::<Value>(input) {
        Ok(mut payload @ (Value::Object(_) | Value::Array(_))) => {
            redact_json(&mut payload);
            payload.to_string()
        }
        _ => redact_secret(input).into(),
    }
}

fn redact_json(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if is_secret_key(key) {
                    *value = Value::String(REDACTED.into());
                } else if matches!(value, Value::Object(_) | Value::Array(_)) {
                    redact_json(value);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_json(item);
            }
        }
        _ => *value = Value::String(REDACTED.into()),
    }
}

pub fn nickname_summary(nickname: &str) -> String {
    format!("昵称长度={}", nickname.chars().count())
}

pub fn server_summary(address: &str) -> String {
    format!("服务器地址长度={}", address.chars().count())
}

pub fn uid_summary(uid: &str) -> String {
    format!("UID 长度={}", uid.chars().count())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn masks_every_credential_key_in_structured_fields_and_nested_json() {
        for key in SECRET_KEYS {
            let credential = "private: value with spaces = and \"quotes\"";
            assert_eq!(redact_field(key, credential), REDACTED);
            assert_eq!(redact_field(&key.to_uppercase(), credential), REDACTED);

            let case_variant = key.to_uppercase();
            let raw = json!({"items": [{"status": "ready", (case_variant.as_str()): credential}]});
            let safe = redact_payload(&raw.to_string());
            assert!(!safe.contains("private"));
            let decoded: Value = serde_json::from_str(&safe).unwrap();
            assert_eq!(decoded["items"][0][case_variant], REDACTED);
            assert_eq!(decoded["items"][0]["status"], "ready");
        }
    }

    #[test]
    fn opaque_pairs_direct_values_and_invalid_json_are_masked_in_full() {
        for key in SECRET_KEYS {
            for payload in [
                format!("{key} = \"raw credential\""),
                format!("{key}:raw credential"),
                format!(r#"{{"{key}":"raw credential""#),
                "raw credential".into(),
                r#""raw credential""#.into(),
            ] {
                assert_eq!(redact_payload(&payload), REDACTED);
            }
        }
        assert_eq!(redact_secret("raw credential"), REDACTED);
        assert_eq!(redact_payload(r#"["raw credential"]"#), r#"["[REDACTED]"]"#);
    }

    #[test]
    fn personal_identifiers_expose_only_character_counts() {
        assert_eq!(nickname_summary("张三🐱"), "昵称长度=3");
        assert_eq!(server_summary("example.net:9987"), "服务器地址长度=16");
        assert_eq!(server_summary("127.0.0.1"), "服务器地址长度=9");
        assert_eq!(uid_summary("ZGVtbw=="), "UID 长度=8");
    }

    #[test]
    fn websocket_dependencies_are_capped_at_warn_even_under_trace_default() {
        let targets = build_log_targets(LevelFilter::TRACE);
        assert!(targets.would_enable("teamspeak_overlay::sources::ts6", &tracing::Level::TRACE));
        assert!(targets.would_enable("teamspeak_overlay::sources::ts6", &tracing::Level::DEBUG));
        for dep_target in [
            "tungstenite",
            "tungstenite::protocol",
            "tokio_tungstenite",
            "tokio_tungstenite::compat",
        ] {
            assert!(
                !targets.would_enable(dep_target, &tracing::Level::TRACE),
                "{dep_target} TRACE must be suppressed"
            );
            assert!(
                !targets.would_enable(dep_target, &tracing::Level::DEBUG),
                "{dep_target} DEBUG must be suppressed"
            );
            assert!(
                !targets.would_enable(dep_target, &tracing::Level::INFO),
                "{dep_target} INFO must be suppressed"
            );
            assert!(
                targets.would_enable(dep_target, &tracing::Level::WARN),
                "{dep_target} WARN should remain enabled"
            );
            assert!(
                targets.would_enable(dep_target, &tracing::Level::ERROR),
                "{dep_target} ERROR should remain enabled"
            );
        }
    }
}
