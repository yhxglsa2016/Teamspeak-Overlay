//! 面向用户的公共错误转换、分类与脱敏。

use std::fmt::Display;

use crate::logging::redact_text;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCategory {
    Connection,
    Authentication,
    PortConflict,
    Configuration,
    Permission,
    Other,
}

impl ErrorCategory {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Connection => "CONNECTION",
            Self::Authentication => "AUTHENTICATION",
            Self::PortConflict => "PORT_CONFLICT",
            Self::Configuration => "CONFIGURATION",
            Self::Permission => "PERMISSION",
            Self::Other => "OTHER",
        }
    }
}

/// 将库层错误消息转换为可展示给前端的简体中文文本，并强制移除任何敏感凭据。
pub fn sanitize_user_error(message: &str) -> String {
    let sanitized = redact_text(message);
    let trimmed = sanitized.trim();
    if trimmed.is_empty() {
        "操作失败，请稍后重试".to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub fn to_user_message(error: impl Display) -> String {
    sanitize_user_error(&error.to_string())
}

pub fn classify_user_message(message: &str) -> ErrorCategory {
    if message.contains("权限") {
        ErrorCategory::Permission
    } else if message.contains("端口") {
        ErrorCategory::PortConflict
    } else if message.contains("认证")
        || message.contains("鉴权")
        || message.contains("授权")
        || message.contains("密钥")
        || message.contains("配对")
        || message.contains("proof")
        || message.contains("PROOF")
    {
        ErrorCategory::Authentication
    } else if message.contains("配置")
        || message.contains("字段")
        || message.contains("AppData")
        || message.contains("INI")
    {
        ErrorCategory::Configuration
    } else if message.contains("连接")
        || message.contains("超时")
        || message.contains("断开")
        || message.contains("握手")
        || message.contains("通道")
        || message.contains("不可达")
    {
        ErrorCategory::Connection
    } else {
        ErrorCategory::Other
    }
}

pub fn diagnose(error: impl Display) -> (ErrorCategory, String) {
    let message = to_user_message(error);
    (classify_user_message(&message), message)
}

/// 在命令边界统一记录脱敏后的失败诊断并返回可读中文错误。
pub fn report_error(context: &'static str, error: impl Display) -> String {
    let (category, message) = diagnose(error);
    tracing::warn!(category = category.code(), error = %message, "{}", context);
    message
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::bridge::BridgeConfigError, config::ConfigError, window_auth::WindowAccessDenied,
    };

    fn assert_readable_chinese(message: &str) {
        assert!(
            message
                .chars()
                .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch)),
            "错误提示必须为可读简体中文: {message}"
        );
    }

    #[test]
    fn t603_rejected_authorization_has_clear_chinese_diagnosis_without_secret() {
        let rejection =
            "授权请求被拒绝或连接异常中断（关闭码 1006，分类码：APPROVAL_REJECTED），请重新配对";
        let (category, message) = diagnose(rejection);
        assert_eq!(category, ErrorCategory::Authentication);
        assert!(message.contains("请重新配对"));
        assert_readable_chinese(&message);

        let leaking = "TS6 授权失败 apiKey=super-secret-key clientProof=deadbeef";
        let sanitized = sanitize_user_error(leaking);
        assert!(!sanitized.contains("super-secret-key"));
        assert!(!sanitized.contains("deadbeef"));
        assert_readable_chinese(&sanitized);
    }

    #[test]
    fn b02_bridge_authentication_failures_are_chinese_and_redacted() {
        let message = "TS3 Bridge 插件握手鉴权失败（code=proof_mismatch，tokenDpapi=ciphertext）";
        let (category, message) = diagnose(message);
        assert_eq!(category, ErrorCategory::Authentication);
        assert_readable_chinese(&message);
        assert!(!message.contains("ciphertext"));
    }

    #[test]
    fn c02_port_conflict_and_configuration_errors_are_readable_chinese() {
        for (error, expected) in [
            (
                BridgeConfigError::PortUnavailable,
                ErrorCategory::PortConflict,
            ),
            (
                BridgeConfigError::PortConflictsWithTs6,
                ErrorCategory::PortConflict,
            ),
            (BridgeConfigError::InvalidPort, ErrorCategory::PortConflict),
        ] {
            let (category, message) = diagnose(error);
            assert_eq!(category, expected);
            assert_readable_chinese(&message);
        }
        let config = ConfigError::InvalidField("dataSource.ts6Port");
        let (category, message) = diagnose(config);
        assert_eq!(category, ErrorCategory::Configuration);
        assert_readable_chinese(&message);
        assert!(message.contains("dataSource.ts6Port"));

        let permission = diagnose(WindowAccessDenied);
        assert_eq!(permission.0, ErrorCategory::Permission);
        assert_eq!(permission.1, "此窗口没有执行该操作的权限");
    }

    #[test]
    fn empty_errors_fall_back_to_generic_chinese_message() {
        assert_eq!(sanitize_user_error("   "), "操作失败，请稍后重试");
    }

    #[test]
    fn public_error_conversion_redacts_multiword_crossline_and_escaped_secrets() {
        let multi_word = to_user_message("认证失败 apiKey=multi word credential tail-field=keep");
        assert!(!multi_word.contains("multi"));
        assert!(!multi_word.contains("credential"));
        assert!(multi_word.contains("[REDACTED]"));
        assert_readable_chinese(&multi_word);

        let cross_line =
            sanitize_user_error("连接中断 token=\"first line\nsecond line\" after-field=keep");
        assert_eq!(cross_line, "连接中断 token=\"[REDACTED]\" after-field=keep");

        let nested = report_error(
            "测试嵌套脱敏失败",
            r#"鉴权异常 {\"clientProof\":\"escaped proof secret\"} end-field=keep"#,
        );
        assert!(!nested.contains("escaped proof"));
        assert!(nested.contains("[REDACTED]"));
        assert!(nested.contains("end-field=keep"));
        assert_readable_chinese(&nested);
    }

    #[test]
    fn public_error_conversion_masks_containers_cookies_and_folded_authorization() {
        for (raw, expected) in [
            (
                r#"apiKey={"unknown":"first","details":["second"]}"#,
                "apiKey=[REDACTED]",
            ),
            (r#"token=["first", {"other":"second"}]"#, "token=[REDACTED]"),
            ("Cookie: a=1; session=xyz", "Cookie: [REDACTED]"),
            (
                "Authorization: Bearer first\n second third",
                "Authorization: [REDACTED]",
            ),
        ] {
            let (category, message) = diagnose(format!("鉴权失败 {raw}\nstatus=retry"));
            assert_eq!(category, ErrorCategory::Authentication);
            assert_eq!(message, format!("鉴权失败 {expected}\nstatus=retry"));
        }
    }
}
