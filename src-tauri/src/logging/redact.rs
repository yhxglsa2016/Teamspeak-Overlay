//! 日志脱敏 helper 与写入磁盘前的逐行文本脱敏。

use serde_json::Value;

const REDACTED: &str = "[REDACTED]";

#[cfg(test)]
const SECRET_KEYS: [&str; 21] = [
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
    "cookie",
    "cookies",
    "X-API-Key",
    "Set-Cookie",
    "tsmb_session",
    "lyricsCredential",
];

const SECRET_NORMALIZED_KEYS: [&str; 21] = [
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
    "cookie",
    "cookies",
    "setcookie",
    "xapikey",
    "tsmbsession",
    "lyricscredential",
];

/// 结构未知的原始载荷字段：无法确认安全性时整体遮蔽。
const OPAQUE_NORMALIZED_KEYS: [&str; 10] = [
    "payload",
    "rawpayload",
    "raw",
    "body",
    "rawbody",
    "frame",
    "rawframe",
    "headers",
    "rawdata",
    "rawmessage",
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
    if is_secret_key(key) || is_personal_key(key) || is_opaque_key(key) {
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

pub(crate) fn is_personal_key(key: &str) -> bool {
    let normalized = normalize_key(key);
    PERSONAL_NORMALIZED_KEYS.contains(&normalized.as_str())
}

pub(crate) fn is_opaque_key(key: &str) -> bool {
    let normalized = normalize_key(key);
    OPAQUE_NORMALIZED_KEYS.contains(&normalized.as_str())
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
                if is_secret_key(key) || is_personal_key(key) || is_opaque_key(key) {
                    *value = Value::String(REDACTED.into());
                } else if matches!(value, Value::Object(_) | Value::Array(_)) {
                    redact_json(value);
                } else if let Value::String(text) = value {
                    let sanitized = redact_text(text);
                    if sanitized != *text {
                        *text = sanitized;
                    }
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::Object(_) | Value::Array(_) => redact_json(item),
                    _ => *item = Value::String(REDACTED.into()),
                }
            }
        }
        _ => *value = Value::String(REDACTED.into()),
    }
}

/// 面向任意文本（日志行、错误信息）的凭据与个人标识脱敏。
/// 支持 JSON 双引号键值、`key=value`、`key: value`、
/// `Authorization: Bearer <token>` 以及被多次转义的嵌套 JSON 文本；
/// 未加引号的多词值与跨行值会保守遮蔽到下一个键值对或行尾/文本尾；
/// 对已脱敏文本保持幂等。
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuoteDelimiter {
    Raw(u8),
    Escaped { quote: u8, slashes: usize },
}

fn delimiter_at(input: &str, start: usize) -> Option<(QuoteDelimiter, usize)> {
    let bytes = input.as_bytes();
    let first = *bytes.get(start)?;
    if matches!(first, b'"' | b'\'') {
        let preceded_by_backslash = start > 0 && bytes[start - 1] == b'\\';
        if !preceded_by_backslash {
            return Some((QuoteDelimiter::Raw(first), start + 1));
        }
        return None;
    }
    if first != b'\\' {
        return None;
    }
    let mut quote_pos = start;
    while bytes.get(quote_pos) == Some(&b'\\') {
        quote_pos += 1;
    }
    let slashes = quote_pos - start;
    let quote = *bytes.get(quote_pos)?;
    if !matches!(quote, b'"' | b'\'') || slashes.is_multiple_of(2) {
        return None;
    }
    Some((QuoteDelimiter::Escaped { quote, slashes }, quote_pos + 1))
}

fn closing_delimiter_end(input: &str, start: usize, delimiter: QuoteDelimiter) -> Option<usize> {
    let bytes = input.as_bytes();
    match delimiter {
        QuoteDelimiter::Raw(quote) if bytes.get(start) == Some(&quote) => Some(start + 1),
        QuoteDelimiter::Raw(_) => None,
        QuoteDelimiter::Escaped { quote, slashes } => {
            let mut cursor = start;
            while bytes.get(cursor) == Some(&b'\\') {
                cursor += 1;
            }
            if cursor - start == slashes && bytes.get(cursor) == Some(&quote) {
                Some(cursor + 1)
            } else {
                None
            }
        }
    }
}

fn parse_key_at(input: &str, start: usize) -> Option<(&str, usize)> {
    let bytes = input.as_bytes();
    let first = *bytes.get(start)?;
    if start > 0 && is_key_char(bytes[start - 1]) {
        return None;
    }
    if let Some((delimiter, token_end)) = delimiter_at(input, start) {
        if token_end > bytes.len() {
            return None;
        }
        let key_start = token_end;
        let mut end = key_start;
        while end < bytes.len() && is_key_char(bytes[end]) {
            end += 1;
        }
        if end == key_start {
            return None;
        }
        let closing = closing_delimiter_end(input, end, delimiter)?;
        let key = &input[key_start..end];
        return Some((key, closing));
    }
    if !is_key_char(first) {
        return None;
    }
    let mut end = start;
    while end < bytes.len() && is_key_char(bytes[end]) {
        end += 1;
    }
    Some((&input[start..end], end))
}

fn starts_key_value_pair(input: &str, start: usize) -> bool {
    let Some((_, key_end)) = parse_key_at(input, start) else {
        return false;
    };
    let bytes = input.as_bytes();
    let mut pos = key_end;
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    matches!(bytes.get(pos), Some(b'=') | Some(b':'))
}

fn push_delimiter(output: &mut String, delimiter: QuoteDelimiter) {
    match delimiter {
        QuoteDelimiter::Raw(quote) => output.push(char::from(quote)),
        QuoteDelimiter::Escaped { quote, slashes } => {
            for _ in 0..slashes {
                output.push('\\');
            }
            output.push(char::from(quote));
        }
    }
}

fn escaped_quote_end(input: &str, start: usize, delimiter: QuoteDelimiter) -> usize {
    let bytes = input.as_bytes();
    let QuoteDelimiter::Escaped { quote, slashes } = delimiter else {
        return start;
    };
    let mut cursor = start;
    while cursor < bytes.len() {
        if bytes[cursor] == b'\\' {
            let run_start = cursor;
            while cursor < bytes.len() && bytes[cursor] == b'\\' {
                cursor += 1;
            }
            let run = cursor - run_start;
            if run == slashes && bytes.get(cursor) == Some(&quote) {
                return cursor + 1;
            }
            if bytes.get(cursor) == Some(&quote) {
                cursor += 1;
            }
            continue;
        }
        if bytes[cursor] == quote {
            cursor += 1;
            continue;
        }
        let Some(ch) = input[cursor..].chars().next() else {
            break;
        };
        cursor += ch.len_utf8();
    }
    bytes.len()
}

fn raw_quote_end(input: &str, start: usize, quote: u8) -> usize {
    let bytes = input.as_bytes();
    let mut cursor = start;
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        if byte == b'\\' {
            cursor += 1;
            if cursor < bytes.len() {
                let Some(ch) = input[cursor..].chars().next() else {
                    break;
                };
                cursor += ch.len_utf8();
            }
            continue;
        }
        if byte == quote {
            return cursor + 1;
        }
        let Some(ch) = input[cursor..].chars().next() else {
            break;
        };
        cursor += ch.len_utf8();
    }
    bytes.len()
}

fn is_hard_value_delimiter(byte: u8) -> bool {
    matches!(byte, b',' | b';' | b'}' | b']' | b')')
}

fn quoted_value_end(input: &str, start: usize, delimiter: QuoteDelimiter) -> usize {
    match delimiter {
        QuoteDelimiter::Raw(quote) => raw_quote_end(input, start, quote),
        QuoteDelimiter::Escaped { .. } => escaped_quote_end(input, start, delimiter),
    }
}

fn container_value_end(input: &str, start: usize) -> usize {
    let bytes = input.as_bytes();
    let mut closers = Vec::new();
    let mut cursor = start;
    while cursor < bytes.len() {
        if let Some((delimiter, quote_end)) = delimiter_at(input, cursor) {
            cursor = quoted_value_end(input, quote_end, delimiter);
            continue;
        }
        match bytes[cursor] {
            b'{' => closers.push(b'}'),
            b'[' => closers.push(b']'),
            closing @ (b'}' | b']') if closers.pop() != Some(closing) => return bytes.len(),
            _ => {}
        }
        cursor += 1;
        if closers.is_empty() {
            return cursor;
        }
    }
    bytes.len()
}

fn line_end(input: &str, start: usize) -> usize {
    input[start..]
        .find(['\r', '\n'])
        .map_or(input.len(), |end| start + end)
}

fn unquoted_value_end(input: &str, start: usize) -> usize {
    let bytes = input.as_bytes();
    let token_end = |from: usize| {
        let mut end = from;
        while end < bytes.len()
            && !is_hard_value_delimiter(bytes[end])
            && !bytes[end].is_ascii_whitespace()
        {
            end += 1;
        }
        end
    };
    let first_end = token_end(start);
    let first_token = &input[start..first_end];
    let authorization =
        first_token.eq_ignore_ascii_case("bearer") || first_token.eq_ignore_ascii_case("basic");
    let mut end = first_end;
    loop {
        if end >= bytes.len() || is_hard_value_delimiter(bytes[end]) {
            return end;
        }
        let mut next = end;
        while next < bytes.len() && bytes[next].is_ascii_whitespace() {
            next += 1;
        }
        if next >= bytes.len() || is_hard_value_delimiter(bytes[next]) {
            return end;
        }
        if authorization
            && input[end..next]
                .rsplit_once(['\r', '\n'])
                .is_some_and(|(_, indent)| !indent.is_empty())
        {
            end = line_end(input, next);
            continue;
        }
        let next_end = token_end(next);
        if next_end <= next {
            return end;
        }
        // An authorization scheme is followed by a credential, which can contain
        // padding that looks like a field separator, including on continuation lines.
        let credential_segment = authorization
            && (end == first_end
                || input[next..next_end]
                    .split_once('=')
                    .is_some_and(|(_, padding)| padding.bytes().all(|byte| byte == b'=')));
        if !credential_segment && starts_key_value_pair(input, next) {
            return end;
        }
        end = next_end;
    }
}

fn parse_separator_and_value(
    input: &str,
    key: &str,
    key_end: usize,
) -> Option<(usize, usize, Option<QuoteDelimiter>)> {
    let bytes = input.as_bytes();
    let mut pos = key_end;
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    if !matches!(bytes.get(pos), Some(b'=') | Some(b':')) {
        return None;
    }
    pos += 1;
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    let value_start = pos;
    if pos >= bytes.len() {
        return Some((value_start, value_start, None));
    }
    let key_kind = normalize_key(key);
    if matches!(key_kind.as_str(), "xapikey" | "tsmbsession")
        && !matches!(bytes[key_end - 1], b'"' | b'\'')
    {
        return Some((value_start, line_end(input, pos), None));
    }
    let cookie = matches!(key_kind.as_str(), "cookie" | "setcookie");
    let remainder = &input[pos..];
    let delimited = if !remainder.starts_with(REDACTED) && matches!(bytes[pos], b'{' | b'[') {
        Some((container_value_end(input, pos), None))
    } else {
        delimiter_at(input, pos).map(|(delimiter, token_end)| {
            (
                quoted_value_end(input, token_end, delimiter),
                Some(delimiter),
            )
        })
    };
    if let Some((value_end, delimiter)) = delimited {
        if !cookie
            || !input[value_end..]
                .trim_start_matches([' ', '\t'])
                .starts_with(';')
        {
            return Some((value_start, value_end, delimiter));
        }
    }
    if cookie {
        return Some((value_start, line_end(input, pos), None));
    }
    if remainder.starts_with(REDACTED) {
        return Some((value_start, value_start + REDACTED.len(), None));
    }
    let value_end = unquoted_value_end(input, pos);
    Some((value_start, value_end, None))
}

fn sanitize_key_values(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len());
    let mut index = 0;
    while index < bytes.len() {
        if let Some((key, key_end)) = parse_key_at(input, index) {
            if is_secret_key(key) || is_personal_key(key) || is_opaque_key(key) {
                if let Some((value_start, value_end, delimiter)) =
                    parse_separator_and_value(input, key, key_end)
                {
                    output.push_str(&input[index..value_start]);
                    if let Some(delimiter) = delimiter {
                        push_delimiter(&mut output, delimiter);
                        output.push_str(REDACTED);
                        push_delimiter(&mut output, delimiter);
                    } else {
                        output.push_str(REDACTED);
                    }
                    index = value_end.max(value_start);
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
        for alias in ["cookie", "Set-Cookie", "raw_payload", "payload", "body"] {
            assert_eq!(redact_field(alias, "opaque"), REDACTED);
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
    fn bridge_target_delimiter_keeps_loopback_lifecycle_readable() {
        for event in ["TS3 Bridge 已开始监听", "TS3 Bridge 已停止监听"] {
            let line = format!(
                "INFO teamspeak_overlay::sources::ts3::server | {event} loopback=127.0.0.1:23579"
            );
            assert_eq!(sanitize_log_line(&line), line);
            let with_sensitive_fields =
                format!("{line} server: remote.example.org:9987 token=private-value");
            assert_eq!(
                sanitize_log_line(&with_sensitive_fields),
                format!("{line} server: [REDACTED] token=[REDACTED]")
            );
        }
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

    #[test]
    fn multi_word_unquoted_and_cross_line_values_are_fully_masked() {
        let multi = redact_text("INFO apiKey=top secret value trailing-field=keep status=ok");
        assert!(!multi.contains("top"));
        assert!(!multi.contains("secret"));
        assert!(!multi.contains("value"));
        assert!(multi.contains("apiKey=[REDACTED]"));
        assert!(multi.contains("trailing-field=keep"));
        assert!(multi.contains("status=ok"));

        let cross_line = redact_text("ERROR apiKey=\"first line\nsecond line\" after=keep");
        assert_eq!(cross_line, "ERROR apiKey=\"[REDACTED]\" after=keep");
        assert_eq!(redact_text(&cross_line), cross_line);

        let cross_line_unquoted = redact_text("token=first line\nsecond line tail-field=keep");
        assert!(!cross_line_unquoted.contains("first"));
        assert!(!cross_line_unquoted.contains("second"));
        assert!(cross_line_unquoted.contains("tail-field=keep"));
    }

    #[test]
    fn escaped_nested_json_is_masked_at_each_escape_layer() {
        let once = r#"payload {\"apiKey\":\"nested secret value\"} tail=keep"#;
        let sanitized_once = redact_text(once);
        assert!(!sanitized_once.contains("nested"));
        assert!(!sanitized_once.contains("secret"));
        assert!(sanitized_once.contains(r#"\"[REDACTED]\""#));
        assert!(sanitized_once.contains("tail=keep"));
        assert_eq!(redact_text(&sanitized_once), sanitized_once);

        let twice = r#"log {\\\"token\\\":\\\"double escaped secret\\\"} done-field=keep"#;
        let sanitized_twice = redact_text(twice);
        assert!(!sanitized_twice.contains("double"));
        assert!(!sanitized_twice.contains("escaped"));
        assert!(sanitized_twice.contains("done-field=keep"));

        let opaque = redact_text(r#"payload="{\"apiKey\":\"opaque secret\"}" flag=keep"#);
        assert_eq!(opaque, r#"payload="[REDACTED]" flag=keep"#);
    }

    #[test]
    fn sensitive_containers_and_header_values_are_masked_in_full() {
        for (raw, expected) in [
            (
                r#"INFO apiKey={"a":"bracket ] } \" inside", "b":[{"detail":"hidden"}]} tail=keep"#,
                "INFO apiKey=[REDACTED] tail=keep",
            ),
            (
                "secret=[first,\n {nested: [two, three]}, last]; tail=keep",
                "secret=[REDACTED]; tail=keep",
            ),
            ("token={partial: [first, second", "token=[REDACTED]"),
            ("token=[first, {broken: ], last", "token=[REDACTED]"),
            (
                "Cookie: a=1; session=xyz\r\nstatus=ready",
                "Cookie: [REDACTED]\r\nstatus=ready",
            ),
            (
                "Set-Cookie: [REDACTED]; session=xyz; Path=/",
                "Set-Cookie: [REDACTED]",
            ),
            ("Cookie: \"first\"; session=xyz", "Cookie: [REDACTED]"),
            (
                "Authorization: Bearer first second\r\n\tthird=fourth rest\r\ntail=keep",
                "Authorization: [REDACTED]\r\ntail=keep",
            ),
            (
                "Authorization: Basic\nZmlyc3Q=\nc2Vjb25k==\nstatus=ready",
                "Authorization: [REDACTED]\nstatus=ready",
            ),
        ] {
            let sanitized = redact_text(raw);
            assert_eq!(sanitized, expected);
            assert_eq!(redact_text(&sanitized), sanitized);
        }
    }
}
