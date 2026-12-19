//! 精确字节上限的本地日志文件轮转 Writer。

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use super::redact::sanitize_log_line;

const RECOVERY_RETRY_MAX_BYTES: u64 = 64 * 1024;
const MIN_PENDING_LIMIT_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RotationPolicy {
    pub max_file_bytes: u64,
    pub max_files: usize,
}

/// 轮转与恢复过程的可观测计数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct WriterStats {
    pub dropped_bytes: u64,
    pub rotation_errors: u64,
    pub write_errors: u64,
    pub rotation_pending: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RotationStep {
    EvictOldest,
    Shift(usize),
    MoveActive,
    CreateActive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RecoveryState {
    bytes_until_retry: u64,
}

struct WriterState {
    file: Option<File>,
    current_size: u64,
    pending: Vec<u8>,
    pending_rotation: Option<RotationStep>,
    recovery: Option<RecoveryState>,
    dropped_bytes: u64,
    rotation_errors: u64,
    write_errors: u64,
}

/// 线程安全、可克隆的轮转日志 Writer。
///
/// 写入内容按行缓冲并在落盘前统一脱敏；任一文件严格不超过 `max_file_bytes`，
/// 目录中最多保留 `max_files` 个文件（当前文件 + 编号 `1..max_files` 的历史文件）。
/// 单行超过上限时按有效 UTF-8 字符边界拆分；轮转失败进入有界退避恢复态，
/// 不重复淘汰历史日志，并在故障解除后继续正常写入与轮转。
#[derive(Clone)]
pub struct LogFileWriter {
    directory: PathBuf,
    file_name: String,
    policy: RotationPolicy,
    state: Arc<Mutex<WriterState>>,
}

impl LogFileWriter {
    pub fn open(
        directory: impl AsRef<Path>,
        file_name: &str,
        policy: RotationPolicy,
    ) -> io::Result<Self> {
        if policy.max_file_bytes == 0 || policy.max_files == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "日志轮转策略必须大于 0",
            ));
        }
        let directory = directory.as_ref().to_path_buf();
        fs::create_dir_all(&directory)?;
        let active_path = directory.join(file_name);
        let existing_size = fs::metadata(&active_path).map_or(0, |meta| meta.len());
        let writer = Self {
            directory,
            file_name: file_name.to_owned(),
            policy,
            state: Arc::new(Mutex::new(WriterState {
                file: Some(open_for_append(&active_path)?),
                current_size: existing_size,
                pending: Vec::new(),
                pending_rotation: None,
                recovery: None,
                dropped_bytes: 0,
                rotation_errors: 0,
                write_errors: 0,
            })),
        };
        if existing_size >= policy.max_file_bytes {
            let mut state = writer.lock()?;
            if writer.rotate_locked(&mut state).is_err() {
                writer.handle_rotation_failure_locked(&mut state);
            }
        }
        Ok(writer)
    }

    fn lock(&self) -> io::Result<MutexGuard<'_, WriterState>> {
        self.state
            .lock()
            .map_err(|_| io::Error::other("日志写入锁已失效"))
    }

    fn active_path(&self) -> PathBuf {
        self.directory.join(&self.file_name)
    }

    fn rotated_path(&self, index: usize) -> PathBuf {
        self.directory.join(format!("{}.{}", self.file_name, index))
    }

    fn recovery_retry_span(&self) -> u64 {
        (self.policy.max_file_bytes / 4).clamp(1, RECOVERY_RETRY_MAX_BYTES)
    }

    fn pending_limit(&self) -> usize {
        usize::try_from(self.policy.max_file_bytes.max(MIN_PENDING_LIMIT_BYTES))
            .unwrap_or(usize::MAX)
    }

    fn initial_rotation_step(&self) -> RotationStep {
        RotationStep::EvictOldest
    }

    fn step_evict_oldest(&self) -> io::Result<Option<RotationStep>> {
        if self.policy.max_files == 1 {
            remove_if_exists(&self.active_path())?;
            return Ok(Some(RotationStep::CreateActive));
        }
        remove_if_exists(&self.rotated_path(self.policy.max_files - 1))?;
        let next = if self.policy.max_files == 2 {
            RotationStep::MoveActive
        } else {
            RotationStep::Shift(self.policy.max_files - 1)
        };
        Ok(Some(next))
    }

    fn step_shift(&self, index: usize) -> io::Result<Option<RotationStep>> {
        let source = self.rotated_path(index - 1);
        if source.exists() {
            let destination = self.rotated_path(index);
            remove_if_exists(&destination)?;
            fs::rename(&source, &destination)?;
        }
        let next = if index <= 2 {
            RotationStep::MoveActive
        } else {
            RotationStep::Shift(index - 1)
        };
        Ok(Some(next))
    }

    fn step_move_active(&self) -> io::Result<Option<RotationStep>> {
        let first = self.rotated_path(1);
        remove_if_exists(&first)?;
        let active = self.active_path();
        if active.exists() {
            fs::rename(&active, &first)?;
        }
        Ok(Some(RotationStep::CreateActive))
    }

    fn rotate_locked(&self, state: &mut WriterState) -> io::Result<()> {
        if let Some(file) = state.file.as_mut() {
            file.flush()?;
        }
        state.file.take();
        let mut step = state
            .pending_rotation
            .unwrap_or_else(|| self.initial_rotation_step());
        loop {
            state.pending_rotation = Some(step);
            let next = match step {
                RotationStep::EvictOldest => self.step_evict_oldest()?,
                RotationStep::Shift(index) => self.step_shift(index)?,
                RotationStep::MoveActive => self.step_move_active()?,
                RotationStep::CreateActive => {
                    let file = open_for_truncate(&self.active_path())?;
                    state.file = Some(file);
                    None
                }
            };
            match next {
                Some(next) => step = next,
                None => {
                    state.pending_rotation = None;
                    state.recovery = None;
                    state.current_size = 0;
                    return Ok(());
                }
            }
        }
    }

    fn handle_rotation_failure_locked(&self, state: &mut WriterState) {
        state.rotation_errors = state.rotation_errors.saturating_add(1);
        let span = self.recovery_retry_span();
        match open_for_append(&self.active_path()) {
            Ok(file) => {
                let size = file
                    .metadata()
                    .map_or(self.policy.max_file_bytes, |meta| meta.len());
                state.file = Some(file);
                state.current_size = size;
                if state.pending_rotation == Some(RotationStep::CreateActive) {
                    // 新当前日志文件已打开并按实际长度校准，等价于完成最后一步。
                    state.pending_rotation = None;
                    state.recovery = None;
                } else {
                    state.recovery = Some(RecoveryState {
                        bytes_until_retry: span,
                    });
                }
            }
            Err(_) => {
                state.file = None;
                state.current_size = 0;
                state.recovery = Some(RecoveryState {
                    bytes_until_retry: span,
                });
            }
        }
    }

    fn reopen_active_locked(&self, state: &mut WriterState) {
        if state.file.is_some() {
            return;
        }
        match open_for_append(&self.active_path()) {
            Ok(file) => {
                let size = file
                    .metadata()
                    .map_or(self.policy.max_file_bytes, |meta| meta.len());
                state.file = Some(file);
                state.current_size = size;
            }
            Err(_) => {
                state.file = None;
            }
        }
    }

    fn write_unit_locked(&self, state: &mut WriterState, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let incoming = bytes.len() as u64;
        let max = self.policy.max_file_bytes;
        if let Some(recovery) = state.recovery.as_mut() {
            let should_retry = if recovery.bytes_until_retry > incoming {
                recovery.bytes_until_retry -= incoming;
                false
            } else {
                recovery.bytes_until_retry = 0;
                true
            };
            if should_retry && self.rotate_locked(state).is_err() {
                self.handle_rotation_failure_locked(state);
            }
        }
        if state.recovery.is_none() {
            self.reopen_active_locked(state);
            let would_overflow =
                state.current_size > 0 && state.current_size.saturating_add(incoming) > max;
            if (would_overflow || state.current_size >= max) && self.rotate_locked(state).is_err() {
                self.handle_rotation_failure_locked(state);
            }
        }
        if state.current_size.saturating_add(incoming) > max {
            state.dropped_bytes = state.dropped_bytes.saturating_add(incoming);
            return Ok(());
        }
        let Some(file) = state.file.as_mut() else {
            state.dropped_bytes = state.dropped_bytes.saturating_add(incoming);
            return Ok(());
        };
        if file.write_all(bytes).is_err() {
            state.file = None;
            state.dropped_bytes = state.dropped_bytes.saturating_add(incoming);
            state.write_errors = state.write_errors.saturating_add(1);
            return Ok(());
        }
        state.current_size = state.current_size.saturating_add(incoming);
        Ok(())
    }

    fn write_sanitized_frame_locked(&self, state: &mut WriterState, text: &str) {
        let bytes = text.as_bytes();
        if bytes.is_empty() {
            return;
        }
        if bytes.len() as u64 <= self.policy.max_file_bytes {
            let _ = self.write_unit_locked(state, bytes);
            return;
        }
        let limit = usize::try_from(self.policy.max_file_bytes).unwrap_or(usize::MAX);
        for chunk in split_utf8_chunks(text, limit) {
            let _ = self.write_unit_locked(state, chunk.as_bytes());
        }
    }

    fn flush_pending_locked(&self, state: &mut WriterState) {
        if state.pending.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut state.pending);
        let text = String::from_utf8_lossy(&pending);
        let sanitized = sanitize_log_line(&text);
        self.write_sanitized_frame_locked(state, &sanitized);
    }

    fn append_locked(&self, state: &mut WriterState, bytes: &[u8]) -> io::Result<()> {
        state.pending.extend_from_slice(bytes);
        let pending_limit = self.pending_limit();
        let remaining = std::mem::take(&mut state.pending);
        let mut consumed = 0;
        while let Some(position) = remaining[consumed..].iter().position(|byte| *byte == b'\n') {
            let line_end = consumed + position + 1;
            let line = &remaining[consumed..line_end];
            let text = String::from_utf8_lossy(line);
            let sanitized = sanitize_log_line(&text);
            self.write_sanitized_frame_locked(state, &sanitized);
            consumed = line_end;
        }
        state.pending.extend_from_slice(&remaining[consumed..]);
        if state.pending.len() > pending_limit {
            self.flush_pending_locked(state);
        }
        Ok(())
    }

    /// 刷新未完成行缓冲与底层文件句柄。
    pub fn flush_best_effort(&self) -> io::Result<()> {
        let mut state = self.lock()?;
        self.flush_pending_locked(&mut state);
        if let Some(file) = state.file.as_mut() {
            file.flush()?;
        }
        Ok(())
    }

    pub(crate) fn stats(&self) -> io::Result<WriterStats> {
        let state = self.lock()?;
        Ok(WriterStats {
            dropped_bytes: state.dropped_bytes,
            rotation_errors: state.rotation_errors,
            write_errors: state.write_errors,
            rotation_pending: state.pending_rotation.is_some(),
        })
    }
}

impl Write for LogFileWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut state = self.lock()?;
        self.append_locked(&mut state, bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_best_effort()
    }
}

fn split_utf8_chunks(text: &str, limit: usize) -> Vec<&str> {
    if limit == 0 || text.len() <= limit {
        return vec![text];
    }
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let mut end = start.saturating_add(limit).min(text.len());
        while end > start && !text.is_char_boundary(end) {
            end -= 1;
        }
        if end == start {
            let char_len = text[start..]
                .chars()
                .next()
                .map_or(text.len() - start, char::len_utf8);
            end = start + char_len;
        }
        chunks.push(&text[start..end]);
        start = end;
    }
    chunks
}

fn open_for_append(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

fn open_for_truncate(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logging::tests::TestDirectory;

    #[test]
    fn ordinary_write_failure_is_counted_separately_and_reopens_active_file() {
        let directory = TestDirectory::new();
        let policy = RotationPolicy {
            max_file_bytes: 64,
            max_files: 2,
        };
        let mut writer = LogFileWriter::open(directory.path(), "active.log", policy).unwrap();
        writer.write_all(b"before\n").unwrap();
        writer.lock().unwrap().file = Some(File::open(writer.active_path()).unwrap());

        writer.write_all(b"dropped\n").unwrap();
        let stats = writer.stats().unwrap();
        assert_eq!(stats.write_errors, 1);
        assert_eq!(stats.rotation_errors, 0);
        assert_eq!(stats.dropped_bytes, 8);
        assert!(!stats.rotation_pending);

        writer.write_all(b"after\n").unwrap();
        assert_eq!(
            fs::read_to_string(writer.active_path()).unwrap(),
            "before\nafter\n"
        );
    }

    #[test]
    fn utf8_chunks_never_split_multibyte_characters() {
        let text = "中文日志切分测试数据\n";
        for limit in [4usize, 5, 7, 16, 64] {
            let chunks = split_utf8_chunks(text, limit);
            assert_eq!(chunks.concat(), text);
            for chunk in chunks {
                assert!(chunk.len() <= limit || chunk.chars().count() == 1);
                assert!(std::str::from_utf8(chunk.as_bytes()).is_ok());
            }
        }
    }
}
