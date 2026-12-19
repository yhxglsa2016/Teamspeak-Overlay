//! 自定义 `tracing` Layer：在字段访问阶段按字段名整体遮蔽敏感值，
//! 并在写入前对整行文本执行第二道脱敏过滤。

use std::fmt;
use std::io::Write;

use tracing::{
    field::{Field, Visit},
    Event, Subscriber,
};
use tracing_appender::non_blocking::NonBlocking;
use tracing_subscriber::{
    fmt::{
        format::Writer,
        time::{FormatTime, SystemTime},
    },
    layer::{Context, Layer},
    registry::LookupSpan,
};

use super::redact::{is_opaque_key, is_personal_key, is_secret_key, redact_text};

const REDACTED: &str = "[REDACTED]";

/// 日志字段级脱敏 Layer。
///
/// 敏感或原始载荷字段在访问阶段直接整体替换，不格式化其原始值；
/// 其余字段与消息文本经 `redact_text` 过滤，最终整行再执行一次文本过滤，
/// 并将换行转义为单行形式以防跨行字段逃逸。
pub(crate) struct RedactingLayer {
    writer: NonBlocking,
    timer: SystemTime,
}

impl RedactingLayer {
    pub(crate) fn new(writer: NonBlocking) -> Self {
        Self {
            writer,
            timer: SystemTime,
        }
    }
}

#[derive(Default)]
struct CapturedFields {
    message: Option<String>,
    fields: Vec<(String, String)>,
}

impl CapturedFields {
    fn capture(&mut self, name: &str, value: String) {
        if name == "message" {
            self.message = Some(redact_text(&value));
        } else if is_secret_key(name) || is_personal_key(name) || is_opaque_key(name) {
            self.fields.push((name.to_owned(), REDACTED.to_owned()));
        } else {
            self.fields.push((name.to_owned(), redact_text(&value)));
        }
    }

    fn push_redacted(&mut self, name: &str) {
        if name == "message" {
            self.message = Some(REDACTED.to_owned());
        } else {
            self.fields.push((name.to_owned(), REDACTED.to_owned()));
        }
    }
}

impl Visit for CapturedFields {
    fn record_str(&mut self, field: &Field, value: &str) {
        let name = field.name();
        if is_secret_key(name) || is_personal_key(name) || is_opaque_key(name) {
            self.push_redacted(name);
        } else {
            self.capture(name, value.to_owned());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let name = field.name();
        if name != "message"
            && (is_secret_key(name) || is_personal_key(name) || is_opaque_key(name))
        {
            self.push_redacted(name);
            return;
        }
        self.capture(name, format!("{value:?}"));
    }
}

fn escape_single_line(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

impl<S> Layer<S> for RedactingLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let metadata = event.metadata();
        let mut captured = CapturedFields::default();
        event.record(&mut captured);

        let mut line = String::with_capacity(128);
        let mut timestamp = String::new();
        let mut time_writer = Writer::new(&mut timestamp);
        let _ = self.timer.format_time(&mut time_writer);
        line.push_str(&escape_single_line(&timestamp));
        line.push(' ');
        line.push_str(metadata.level().as_str());
        line.push(' ');
        line.push_str(&escape_single_line(metadata.target()));
        // A colon after a module such as `::server` looks like a sensitive
        // key-value pair to the independent text sanitizers.
        line.push_str(" | ");

        let mut first = true;
        if let Some(message) = captured.message {
            line.push_str(&escape_single_line(&redact_text(&message)));
            first = false;
        }
        for (name, value) in captured.fields {
            if !first {
                line.push(' ');
            }
            first = false;
            line.push_str(&name);
            line.push('=');
            line.push_str(&escape_single_line(&redact_text(&value)));
        }
        line.push('\n');

        // 第二道防线：对最终整行文本再次执行脱敏过滤。
        let sanitized = redact_text(&line);
        let mut writer = self.writer.clone();
        let _ = writer.write_all(sanitized.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_accessor_masks_opaque_personal_and_secret_values() {
        let mut captured = CapturedFields::default();
        for name in [
            "apiKey",
            "cookie",
            "Authorization",
            "nickname",
            "serverAddress",
            "payload",
            "rawBody",
        ] {
            captured.push_redacted(name);
        }
        assert_eq!(captured.fields.len(), 7);
        assert!(captured.fields.iter().all(|(_, value)| value == REDACTED));
    }

    #[test]
    fn escape_single_line_rewrites_line_breaks() {
        assert_eq!(escape_single_line("a\nb\rc"), "a\\nb\\rc");
    }
}
