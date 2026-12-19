//! 结构化分级轮转日志、全级别脱敏与诊断信息。

mod layer;
mod redact;
mod rotation;

pub use redact::{
    nickname_summary, redact_field, redact_payload, redact_secret, redact_text, server_summary,
    uid_summary,
};
pub(crate) use rotation::{LogFileWriter, RotationPolicy};

use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use serde::Serialize;
use tracing::level_filters::LevelFilter;
use tracing_appender::non_blocking::{ErrorCounter, NonBlockingBuilder, WorkerGuard};
use tracing_subscriber::{filter::Targets, layer::SubscriberExt, util::SubscriberInitExt};

use crate::StartupError;
use layer::RedactingLayer;

/// 单个日志文件严格上限：5 MiB。
pub const DEFAULT_MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// 最多保留的日志文件数量（当前文件 + 历史轮转文件）。
pub const DEFAULT_MAX_FILES: usize = 5;
pub const DEFAULT_LOG_LEVEL: LevelFilter = LevelFilter::INFO;
pub const LOG_FILE_NAME: &str = "teamspeak-overlay.log";

#[derive(Clone)]
struct LoggingSettings {
    directory: PathBuf,
    level: LevelFilter,
    policy: RotationPolicy,
}

struct LoggingRuntime {
    settings: LoggingSettings,
    writer: LogFileWriter,
    guard: Mutex<Option<WorkerGuard>>,
    dropped_lines: ErrorCounter,
}

static RUNTIME: OnceLock<LoggingRuntime> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsInfo {
    pub log_directory: String,
    pub log_file_name: String,
    pub log_level: String,
    pub max_file_bytes: u64,
    pub max_files: usize,
    pub redaction_enabled: bool,
}

/// Build the tracing target filter. Even if the default log level is raised to DEBUG or TRACE
/// in the future, `tungstenite` and `tokio_tungstenite` remain capped at `WARN` so raw
/// WebSocket frames (which may contain `apiKey`) can never be logged by transport dependencies.
pub(crate) fn build_log_targets(default_level: LevelFilter) -> Targets {
    Targets::new()
        .with_default(default_level)
        .with_target("tungstenite", LevelFilter::WARN)
        .with_target("tokio_tungstenite", LevelFilter::WARN)
        // HTTP parser warnings can include server-supplied header values.
        .with_target("reqwest", LevelFilter::OFF)
        .with_target("hyper", LevelFilter::OFF)
        .with_target("hyper_util", LevelFilter::OFF)
        .with_target("h2", LevelFilter::OFF)
        .with_target("native_tls", LevelFilter::OFF)
        .with_target("tokio_native_tls", LevelFilter::OFF)
}

/// 返回 `%APPDATA%\TeamSpeakOverlay\logs`（支持通过测试注入临时目录）。
pub fn logs_directory() -> Option<PathBuf> {
    let app_data = env::var_os("APPDATA")
        .filter(|value| Path::new(value).is_absolute())
        .map(PathBuf::from)?;
    Some(logs_directory_in(&app_data))
}

pub fn logs_directory_in(app_data: &Path) -> PathBuf {
    app_data.join("TeamSpeakOverlay").join("logs")
}

pub(crate) fn initialize() -> Result<(), StartupError> {
    let directory = logs_directory().ok_or(StartupError::Logging)?;
    initialize_in(
        &directory,
        DEFAULT_LOG_LEVEL,
        RotationPolicy {
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_files: DEFAULT_MAX_FILES,
        },
    )
}

pub(crate) fn initialize_in(
    directory: &Path,
    level: LevelFilter,
    policy: RotationPolicy,
) -> Result<(), StartupError> {
    let writer =
        LogFileWriter::open(directory, LOG_FILE_NAME, policy).map_err(|_| StartupError::Logging)?;
    // 有界队列采用有损饱和策略：极端积压时丢弃新日志并记录计数，绝不阻塞业务线程。
    let (non_blocking, guard) = NonBlockingBuilder::default()
        .lossy(true)
        .buffered_lines_limit(tracing_appender::non_blocking::DEFAULT_BUFFERED_LINES_LIMIT)
        .thread_name("teamspeak-overlay-log")
        .finish(writer.clone());
    let dropped_lines = non_blocking.error_counter();
    tracing_subscriber::registry()
        .with(build_log_targets(level))
        .with(RedactingLayer::new(non_blocking))
        .try_init()
        .map_err(|_| StartupError::Logging)?;
    RUNTIME
        .set(LoggingRuntime {
            settings: LoggingSettings {
                directory: directory.to_path_buf(),
                level,
                policy,
            },
            writer,
            guard: Mutex::new(Some(guard)),
            dropped_lines,
        })
        .map_err(|_| StartupError::Logging)
}

/// 刷新未完成行缓冲与底层文件，保证退出前最后一条日志不丢失。
pub fn flush() {
    if let Some(runtime) = RUNTIME.get() {
        let _ = runtime.writer.flush_best_effort();
    }
}

/// 停止非阻塞日志工作线程并冲刷剩余日志；由应用退出流程调用。
pub fn shutdown() {
    if let Some(runtime) = RUNTIME.get() {
        if let Ok(mut guard) = runtime.guard.lock() {
            let _ = guard.take();
        }
        let dropped = dropped_log_lines();
        if dropped > 0 {
            let mut writer = runtime.writer.clone();
            let _ = writer.write_all(
                format!("[logging] 非阻塞日志队列饱和，已丢弃 {dropped} 条日志\n").as_bytes(),
            );
        }
        if let Ok(stats) = runtime.writer.stats() {
            if stats.dropped_bytes > 0 || stats.rotation_errors > 0 || stats.write_errors > 0 {
                let mut writer = runtime.writer.clone();
                let _ = writer.write_all(
                    format!(
                        "[logging] 日志写入受控恢复：轮转错误 {} 次，写入错误 {} 次，丢弃 {} 字节\n",
                        stats.rotation_errors, stats.write_errors, stats.dropped_bytes
                    )
                    .as_bytes(),
                );
            }
        }
        let _ = runtime.writer.flush_best_effort();
    }
}

/// 返回因非阻塞日志队列饱和而丢弃的日志条数。
pub fn dropped_log_lines() -> usize {
    RUNTIME
        .get()
        .map_or(0, |runtime| runtime.dropped_lines.dropped_lines())
}

fn diagnostics_from_settings(settings: &LoggingSettings) -> DiagnosticsInfo {
    DiagnosticsInfo {
        log_directory: settings.directory.to_string_lossy().into_owned(),
        log_file_name: LOG_FILE_NAME.to_owned(),
        log_level: settings.level.to_string().to_ascii_uppercase(),
        max_file_bytes: settings.policy.max_file_bytes,
        max_files: settings.policy.max_files,
        redaction_enabled: true,
    }
}

/// 返回当前生效的日志诊断信息（未初始化时使用默认规范值）。
pub(crate) fn diagnostics_info() -> Result<DiagnosticsInfo, String> {
    if let Some(runtime) = RUNTIME.get() {
        return Ok(diagnostics_from_settings(&runtime.settings));
    }
    let directory = logs_directory()
        .ok_or_else(|| "无法定位 AppData 日志目录，请检查 APPDATA 环境变量".to_owned())?;
    Ok(diagnostics_from_settings(&LoggingSettings {
        directory,
        level: DEFAULT_LOG_LEVEL,
        policy: RotationPolicy {
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_files: DEFAULT_MAX_FILES,
        },
    }))
}

pub(crate) fn ensure_logs_directory() -> Result<PathBuf, String> {
    let directory = logs_directory()
        .ok_or_else(|| "无法定位 AppData 日志目录，请检查 APPDATA 环境变量".to_owned())?;
    fs::create_dir_all(&directory)
        .map_err(|_| "创建日志目录失败，请检查目录写入权限".to_owned())?;
    Ok(directory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        sync::atomic::{AtomicU64, Ordering},
    };

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    pub(super) struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        pub(super) fn new() -> Self {
            let path = env::temp_dir().join(format!(
                "teamspeak-overlay-log-test-{}-{}",
                std::process::id(),
                TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        pub(super) fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn log_files(directory: &Path) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = fs::read_dir(directory)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_file())
            .map(|entry| entry.path())
            .collect();
        files.sort();
        files
    }

    fn read_all_logs(directory: &Path) -> String {
        log_files(directory)
            .into_iter()
            .map(|path| String::from_utf8_lossy(&fs::read(path).unwrap()).into_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn default_rotation_policy_is_five_mib_times_five_files() {
        assert_eq!(DEFAULT_MAX_FILE_BYTES, 5_242_880);
        assert_eq!(DEFAULT_MAX_FILES, 5);
        assert_eq!(DEFAULT_LOG_LEVEL, LevelFilter::INFO);
    }

    #[test]
    fn log_directory_uses_unified_appdata_layout() {
        let app_data = Path::new("C:/Users/demo/AppData/Roaming");
        assert_eq!(
            logs_directory_in(app_data),
            app_data.join("TeamSpeakOverlay").join("logs")
        );
    }

    #[test]
    fn rotation_enforces_exact_size_limit_and_deletes_oldest_files() {
        let directory = TestDirectory::new();
        let policy = RotationPolicy {
            max_file_bytes: 1024,
            max_files: 5,
        };
        let mut writer = LogFileWriter::open(directory.path(), LOG_FILE_NAME, policy).unwrap();
        for index in 0..7 {
            let prefix = format!("line-{index}-");
            let mut line = prefix;
            line.push_str(&"x".repeat(1024 - line.len() - 1));
            line.push('\n');
            assert_eq!(line.len(), 1024);
            writer.write_all(line.as_bytes()).unwrap();
        }
        writer.flush().unwrap();
        drop(writer);

        let files = log_files(directory.path());
        assert_eq!(files.len(), 5, "最多保留 5 个文件");
        for file in &files {
            let size = fs::metadata(file).unwrap().len();
            assert!(size <= 1024, "单文件不得超过上限: {size}");
        }
        let active = fs::read_to_string(directory.path().join(LOG_FILE_NAME)).unwrap();
        assert!(active.contains("line-6-"));
        let retained = read_all_logs(directory.path());
        assert!(!retained.contains("line-0-"), "最旧文件必须被淘汰");
        assert!(
            !retained.contains("line-1-"),
            "超出数量上限的旧文件必须被淘汰"
        );
        for marker in ["line-2-", "line-3-", "line-4-", "line-5-", "line-6-"] {
            assert!(retained.contains(marker), "应保留 {marker}");
        }
    }

    #[test]
    fn rotation_splits_oversized_single_write_and_keeps_file_limit() {
        let directory = TestDirectory::new();
        let policy = RotationPolicy {
            max_file_bytes: 64,
            max_files: 3,
        };
        let mut writer = LogFileWriter::open(directory.path(), LOG_FILE_NAME, policy).unwrap();
        writer
            .write_all(format!("{}\n", "a".repeat(160)).as_bytes())
            .unwrap();
        writer.flush().unwrap();
        drop(writer);
        let files = log_files(directory.path());
        assert_eq!(files.len(), 3);
        for file in &files {
            assert!(fs::metadata(file).unwrap().len() <= 64);
        }
    }

    #[test]
    fn utf8_chinese_lines_rotate_whole_and_split_oversized_line_safely() {
        let directory = TestDirectory::new();
        let policy = RotationPolicy {
            max_file_bytes: 32,
            max_files: 8,
        };
        let mut writer = LogFileWriter::open(directory.path(), LOG_FILE_NAME, policy).unwrap();
        let line = "中文日志测试数据\n";
        assert!(line.len() <= 32);
        for _ in 0..4 {
            writer.write_all(line.as_bytes()).unwrap();
        }
        writer.flush().unwrap();
        drop(writer);
        let files = log_files(directory.path());
        assert_eq!(files.len(), 4);
        for file in &files {
            let content = fs::read_to_string(file).expect("普通日志行轮转不得截断 UTF-8 字符");
            assert_eq!(content, line, "普通日志行必须整体写入同一文件");
            assert!(fs::metadata(file).unwrap().len() <= 32);
        }

        let directory = TestDirectory::new();
        let policy = RotationPolicy {
            max_file_bytes: 32,
            max_files: 10,
        };
        let mut writer = LogFileWriter::open(directory.path(), LOG_FILE_NAME, policy).unwrap();
        let oversized = format!("{}{}\n", "中".repeat(15), "文".repeat(5));
        writer.write_all(oversized.as_bytes()).unwrap();
        writer.flush().unwrap();
        drop(writer);
        let files = log_files(directory.path());
        assert!(files.len() >= 2, "超长中文单行必须拆分到多个文件");
        assert!(files.len() <= 10);
        let mut combined = String::new();
        for file in &files {
            let bytes = fs::read(file).unwrap();
            assert!(bytes.len() <= 32);
            let content = String::from_utf8(bytes).expect("拆分后的文件必须保持合法 UTF-8");
            assert!(!content.contains('\u{FFFD}'));
            combined.push_str(&content);
        }
        assert_eq!(combined.chars().filter(|ch| *ch == '中').count(), 15);
        assert_eq!(combined.chars().filter(|ch| *ch == '文').count(), 5);
        assert_eq!(combined.chars().filter(|ch| *ch == '\n').count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn rotation_failure_preserves_history_and_recovers_after_lock_release() {
        use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};

        fn fixed_line(prefix: &str) -> String {
            let mut line = prefix.to_owned();
            while line.len() + 1 < 64 {
                line.push('x');
            }
            line.push('\n');
            assert_eq!(line.len(), 64);
            line
        }

        let directory = TestDirectory::new();
        let policy = RotationPolicy {
            max_file_bytes: 64,
            max_files: 4,
        };
        let mut writer = LogFileWriter::open(directory.path(), LOG_FILE_NAME, policy).unwrap();
        let lines: Vec<String> = (0..5)
            .map(|index| fixed_line(&format!("line-{index}-")))
            .collect();
        for line in &lines[..3] {
            writer.write_all(line.as_bytes()).unwrap();
        }
        writer.flush().unwrap();
        // 三次写入后：active=line-2，`.1`=line-1，`.2`=line-0。
        let active = directory.path().join(LOG_FILE_NAME);
        let lock = OpenOptions::new()
            .read(true)
            .share_mode(0x3)
            .open(&active)
            .unwrap();

        for _ in 0..5 {
            writer.write_all(lines[4].as_bytes()).unwrap();
            assert!(fs::metadata(&active).unwrap().len() <= policy.max_file_bytes);
        }
        writer.flush().unwrap();
        assert!(fs::metadata(&active).unwrap().len() <= policy.max_file_bytes);
        let stats = writer.stats().unwrap();
        assert!(stats.dropped_bytes > 0, "故障期间应丢弃超限日志");
        assert_eq!(stats.write_errors, 0, "轮转失败与写入错误应分别计数");
        assert!(stats.rotation_errors >= 1, "必须记录轮转错误计数");
        assert!(stats.rotation_pending, "故障期间应处于受控恢复态");
        let shifted_two = fs::read_to_string(directory.path().join(format!("{LOG_FILE_NAME}.2")))
            .expect("历史日志 .2 应保留");
        let shifted_three = fs::read_to_string(directory.path().join(format!("{LOG_FILE_NAME}.3")))
            .expect("历史日志 .3 应保留");
        assert!(
            shifted_two.contains("line-1-"),
            "持续故障不得淘汰仍然有效的历史日志: {shifted_two}"
        );
        assert!(
            shifted_three.contains("line-0-"),
            "持续故障不得重复淘汰历史日志: {shifted_three}"
        );

        drop(lock);
        for _ in 0..6 {
            writer.write_all(lines[4].as_bytes()).unwrap();
        }
        writer.flush().unwrap();
        let recovered_stats = writer.stats().unwrap();
        assert!(
            !recovered_stats.rotation_pending,
            "故障解除后应完成挂起轮转"
        );
        assert!(
            recovered_stats.rotation_errors <= stats.rotation_errors + 1,
            "故障解除后不应继续累积轮转错误"
        );
        drop(writer);

        let files = log_files(directory.path());
        assert!(files.len() <= 4, "最多保留 4 个日志文件");
        for file in &files {
            let content = fs::read_to_string(file).expect("每个日志文件都必须保持合法 UTF-8");
            assert!(!content.is_empty());
        }
        let active_content = fs::read_to_string(&active).unwrap();
        assert!(active_content.contains("line-4-"));
    }

    #[test]
    fn all_levels_redact_credentials_and_info_redacts_personal_identifiers() {
        let directory = TestDirectory::new();
        let writer = LogFileWriter::open(
            directory.path(),
            LOG_FILE_NAME,
            RotationPolicy {
                max_file_bytes: 1024 * 1024,
                max_files: 5,
            },
        )
        .unwrap();
        let (non_blocking, guard) = NonBlockingBuilder::default()
            .lossy(true)
            .finish(writer.clone());
        let subscriber = tracing_subscriber::registry()
            .with(build_log_targets(LevelFilter::TRACE))
            .with(RedactingLayer::new(non_blocking));
        {
            let _default = tracing::subscriber::set_default(subscriber);
            tracing::trace!(
                apiKey = "TRACE_API_SECRET",
                token = "TRACE_TOKEN_SECRET",
                clientProof = "TRACE_CLIENT_PROOF",
                serverProof = "TRACE_SERVER_PROOF",
                tokenDpapi = "TRACE_DPAPI_SECRET",
                authorization = "Bearer TRACE_AUTH_SECRET",
                secret = "TRACE_SECRET_VALUE",
                cookie = "TRACE_COOKIE_SECRET",
                "trace 合成事件"
            );
            tracing::debug!(
                "raw apiKey=RAW_MESSAGE_SECRET authorization: Bearer RAW_BEARER_SECRET"
            );
            tracing::info!(
                nickname = "完整昵称张三",
                serverAddress = "example.net:9987",
                uid = "UNIQUE_UID_VALUE",
                apiKey = "INFO_API_SECRET",
                "info 合成事件"
            );
            tracing::info!(
                target: "teamspeak_overlay::sources::ts3::server",
                loopback = "127.0.0.1:23579",
                "TS3 Bridge 已开始监听"
            );
            tracing::warn!(token = "WARN_TOKEN_SECRET", "warn 合成事件");
            tracing::error!(secret = "ERROR_SECRET_VALUE", "error 合成事件");
            tracing::trace!("X-API-Key: LYRICS_KEY;LYRICS_KEY_SUFFIX");
            tracing::debug!("Authorization: Bearer LYRICS_AUTH");
            tracing::info!("Cookie: tsmb_session=LYRICS_SESSION; extra=LYRICS_COOKIE");
            tracing::warn!("Set-Cookie: tsmb_session=LYRICS_SET_COOKIE; Path=/");
            tracing::error!("tsmb_session=LYRICS_STANDALONE]LYRICS_STANDALONE_SUFFIX");
            tracing::warn!("multi word apiKey=top secret words trailing-field=keep");
            tracing::warn!(
                "cross line apiKey=\"cross-line-secret-1\ncross-line-secret-2\" after-field=keep"
            );
            tracing::warn!(
                "{}",
                r#"escaped nested {\"token\":\"ESCAPED_NESTED_SECRET\"} end-field=keep"#
            );
            tracing::warn!(
                payload = r#"{"token":"OPAQUE_PAYLOAD_SECRET"}"#,
                "payload 合成事件"
            );
            tracing::info!(
                "{}",
                r#"json message {"apiKey":"JSON_MESSAGE_SECRET","status":"ready"}"#
            );
        }
        drop(guard);
        writer.flush_best_effort().unwrap();
        drop(writer);

        let logs = read_all_logs(directory.path());
        for level in ["TRACE", "DEBUG", "INFO", "WARN", "ERROR"] {
            assert!(logs.contains(level), "应写入 {level} 级别日志: {logs}");
        }
        for secret in [
            "TRACE_API_SECRET",
            "TRACE_TOKEN_SECRET",
            "TRACE_CLIENT_PROOF",
            "TRACE_SERVER_PROOF",
            "TRACE_DPAPI_SECRET",
            "TRACE_AUTH_SECRET",
            "TRACE_SECRET_VALUE",
            "TRACE_COOKIE_SECRET",
            "RAW_MESSAGE_SECRET",
            "RAW_BEARER_SECRET",
            "INFO_API_SECRET",
            "WARN_TOKEN_SECRET",
            "ERROR_SECRET_VALUE",
            "top secret words",
            "cross-line-secret-1",
            "cross-line-secret-2",
            "ESCAPED_NESTED_SECRET",
            "OPAQUE_PAYLOAD_SECRET",
            "JSON_MESSAGE_SECRET",
            "完整昵称张三",
            "example.net:9987",
            "UNIQUE_UID_VALUE",
            "LYRICS_",
        ] {
            assert!(
                !logs.contains(secret),
                "日志文件泄露敏感值 {secret}: {logs}"
            );
        }
        assert!(logs.contains(
            "teamspeak_overlay::sources::ts3::server | TS3 Bridge 已开始监听 loopback=127.0.0.1:23579"
        ));
        assert!(logs.contains("trailing-field=keep"));
        assert!(logs.contains("after-field=keep"));
        assert!(logs.contains("[REDACTED]"));
    }

    #[test]
    fn diagnostics_info_reports_rotation_and_redaction_policy() {
        let directory = TestDirectory::new();
        let info = diagnostics_from_settings(&LoggingSettings {
            directory: directory.path().to_path_buf(),
            level: LevelFilter::DEBUG,
            policy: RotationPolicy {
                max_file_bytes: DEFAULT_MAX_FILE_BYTES,
                max_files: DEFAULT_MAX_FILES,
            },
        });
        assert_eq!(info.log_directory, directory.path().to_string_lossy());
        assert_eq!(info.log_file_name, LOG_FILE_NAME);
        assert_eq!(info.log_level, "DEBUG");
        assert_eq!(info.max_file_bytes, 5_242_880);
        assert_eq!(info.max_files, 5);
        assert!(info.redaction_enabled);
        let serialized = serde_json::to_string(&info).unwrap();
        assert!(serialized.contains("\"maxFileBytes\":5242880"));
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

    #[test]
    fn http_dependencies_cannot_log_untrusted_header_values_even_at_error_level() {
        let targets = build_log_targets(LevelFilter::TRACE);
        for target in [
            "reqwest",
            "hyper::proto::h1",
            "hyper_util",
            "h2",
            "native_tls",
            "tokio_native_tls",
        ] {
            assert!(!targets.would_enable(target, &tracing::Level::ERROR));
        }
    }
}
