//! 日志脱敏 helper 与写入磁盘前的逐行文本脱敏。

use serde_json::Value;

const REDACTED: &str = "[REDACTED]";

#[cfg(test)]
const SECRET_KEYS: [&str; 15] = [
    "apiKey",
    "token",
    "tokenDpapi",
    "clientProof",
    "serverProof",
    "authorization",
    "secret",
    "password",
    "passwd",
    "privateKey",
    "accessKey",
    "accessToken",
    "refreshToken",
    "credential",
    "credentials",
];

const SECRET_NORMALIZED_KEYS: [&str; 15] = [
    "apikey",
    "token",
    "tokendpapi",
    "clientproof",
    "serverproof",
    "authorization",
    "secret",
    "password",
    "passwd",
    "privatekey",
    "accesskey",
    "accesstoken",
    "refreshtoken",
    "credential",
    "credentials",
];

const PERSONAL_NORMALIZED_KEYS: [&str; 17] = [
    "nickname",
    "nick",
    "clientnickname",
    "server",
    "serveraddress",
    "serveraddr",
    "servername",
    "serverhost",
    "host",
    "hostname",
    "address",
    "ip",
    "ipaddress",
    "uid",
    "uniqueid",
    "uniqueidentifier",
    "clientuid",
];

/// Use for a raw credential or opaque message whose structure is unknown.
pub fn redact_secret(_value: &str) -> &'static str {
    REDACTED
}

/// Redact a parsed key/value pair before adding the value to a log field.
/// Unparsed key/value text must go through `redact_payload` or `redact_text`.
pub fn redact_field<'a>(key: &str, value: &'a str) -> &'a str {
    if is_secret_key(key) {
        redact_secret(value)
    } else {
        value
    }
}

fn normalize_key(key: &str) -> String {
    key.trim()
        .chars()
        .filter(|ch| *ch != '_' && *ch != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

pub(crate) fn is_secret_key(key: &str) -> bool {
    let normalized = normalize_key(key);
    SECRET_NORMALIZED_KEYS.contains(&normalized.as_str())
}

fn is_personal_key(key: &str) -> bool {
    let normalized = normalize_key(key);
    PERSONAL_NORMALIZED_KEYS.contains(&normalized.as_str())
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

/// 面向任意文本（日志行、错误信息）的凭据与个人标识脱敏。
/// 支持 JSON 双引号键值、`key=value`、`key: value` 以及
/// `Authorization: Bearer <token>` 等形式；对已脱敏文本保持幂等。
pub fn redact_text(input: &str) -> String {
    sanitize_key_values(input)
}

/// 写入磁盘前对完整日志行执行的强制脱敏（全级别生效，含 DEBUG / TRACE）。
pub(crate) fn sanitize_log_line(line: &str) -> String {
    redact_text(line)
}

fn is_key_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

fn parse_key_at(input: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = input.as_bytes();
    let first = *bytes.get(start)?;
    if start > 0 && is_key_char(bytes[start - 1]) {
        return None;
    }
    if first == b'"' || first == b'\'' {
        let quote = first;
        let key_start = start + 1;
        let mut end = key_start;
        while end < bytes.len() {
            let byte = bytes[end];
            if byte == quote {
                let key = &input[key_start..end];
                return (!key.is_empty() && key.bytes().all(is_key_char)).then_some((key, end + 1));
            }
            if !is_key_char(byte) {
                return None;
            }
            end += 1;
        }
        None
    } else if is_key_char(first) {
        let mut end = start;
        while end < bytes.len() && is_key_char(bytes[end]) {
            end += 1;
        }
        (end > start).then_some((&input[start..end], end))
    } else {
        None
    }
}

fn parse_separator_and_value(input: &str, key_end: usize) -> Option<(usize, usize, Option<char>)> {
    let bytes = input.as_bytes();
    let mut pos = key_end;
    while pos < bytes.len() && (bytes[pos] == b' ' || bytes[pos] == b'\t') {
        pos += 1;
    }
    if pos >= bytes.len() || (bytes[pos] != b'=' && bytes[pos] != b':') {
        return None;
    }
    pos += 1;
    while pos < bytes.len() && (bytes[pos] == b' ' || bytes[pos] == b'\t') {
        pos += 1;
    }
    let value_start = pos;
    if pos >= bytes.len() {
        return Some((value_start, value_start, None));
    }
    let remainder = &input[pos..];
    if remainder.starts_with(REDACTED) {
        return Some((value_start, value_start + REDACTED.len(), None));
    }
    let first = bytes[pos];
    if first == b'"' || first == b'\'' {
        let quote = first;
        let mut end = pos + 1;
        let mut escaped = false;
        while end < bytes.len() {
            let byte = bytes[end];
            if escaped {
                escaped = false;
                end += 1;
                continue;
            }
            if byte == b'\\' && quote == b'"' {
                escaped = true;
                end += 1;
                continue;
            }
            if byte == quote {
                return Some((value_start, end + 1, Some(char::from(quote))));
            }
            if byte == b'\n' || byte == b'\r' {
                break;
            }
            end += 1;
        }
        let mut line_end = value_start + 1;
        while line_end < bytes.len() && bytes[line_end] != b'\n' && bytes[line_end] != b'\r' {
            line_end += 1;
        }
        return Some((value_start, line_end, Some(char::from(quote))));
    }
    let mut end = pos;
    while end < bytes.len() && !is_value_delimiter(bytes[end]) {
        end += 1;
    }
    let first_token = &input[pos..end];
    if (first_token.eq_ignore_ascii_case("bearer") || first_token.eq_ignore_ascii_case("basic"))
        && end < bytes.len()
        && (bytes[end] == b' ' || bytes[end] == b'\t')
    {
        let mut next = end;
        while next < bytes.len() && (bytes[next] == b' ' || bytes[next] == b'\t') {
            next += 1;
        }
        while next < bytes.len() && !is_value_delimiter(bytes[next]) {
            next += 1;
        }
        end = next;
    }
    Some((value_start, end, None))
}

fn is_value_delimiter(byte: u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b',' | b';' | b'}' | b']' | b')')
}

fn sanitize_key_values(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len());
    let mut index = 0;
    while index < bytes.len() {
        if let Some((key, key_end)) = parse_key_at(input, index) {
            if is_secret_key(key) || is_personal_key(key) {
                if let Some((value_start, value_end, quote)) =
                    parse_separator_and_value(input, key_end)
                {
                    output.push_str(&input[index..value_start]);
                    match quote {
                        Some(quote) => {
                            output.push(quote);
                            output.push_str(REDACTED);
                            output.push(quote);
                        }
                        None => output.push_str(REDACTED),
                    }
                    index = value_end;
                    continue;
                }
            }
        }
        let Some(ch) = input[index..].chars().next() else {
            break;
        };
        output.push(ch);
        index += ch.len_utf8();
    }
    output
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
pub(crate) mod tests {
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
        for alias in ["api_key", "client_proof", "server_proof", "token_dpapi"] {
            assert_eq!(redact_field(alias, "secret"), REDACTED);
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
    fn line_redaction_masks_credentials_and_personal_fields_across_formats() {
        let line = concat!(
            r#"DEBUG TS6 apiKey="top secret" token=raw-token tokenDpapi=dpapi-cipher "#,
            r#"clientProof="deadbeef" serverProof=beefdead authorization="Bearer header-secret" "#,
            r#"secret='hidden secret' "nickname":"完整昵称" serverAddress=example.net:9987 uid=UNIQUE-UID "#,
            r#"authorization: Bearer unquoted-bearer-secret trailing-field=keep"#,
        );
        let sanitized = redact_text(line);
        for secret in [
            "top secret",
            "raw-token",
            "dpapi-cipher",
            "deadbeef",
            "beefdead",
            "header-secret",
            "hidden secret",
            "完整昵称",
            "example.net:9987",
            "UNIQUE-UID",
            "unquoted-bearer-secret",
        ] {
            assert!(!sanitized.contains(secret), "泄露: {secret} => {sanitized}");
        }
        assert!(sanitized.contains("trailing-field=keep"));
        assert!(sanitized.contains(REDACTED));
        assert_eq!(redact_text(&sanitized), sanitized, "脱敏必须幂等");
    }

    #[test]
    fn json_line_redaction_keeps_structure_and_masks_values() {
        let line = r#"{"apiKey":"json-secret","nickname":"张三","status":"ready"}"#;
        let sanitized = redact_text(line);
        assert!(!sanitized.contains("json-secret"));
        assert!(!sanitized.contains("张三"));
        assert_eq!(
            sanitized,
            r#"{"apiKey":"[REDACTED]","nickname":"[REDACTED]","status":"ready"}"#
        );
    }
}
