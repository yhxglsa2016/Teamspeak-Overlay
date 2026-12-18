//! 精确字节上限的本地日志文件轮转 Writer。

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use super::redact::sanitize_log_line;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RotationPolicy {
    pub max_file_bytes: u64,
    pub max_files: usize,
}

struct WriterState {
    file: Option<File>,
    current_size: u64,
    pending: Vec<u8>,
}

/// 线程安全、可克隆的轮转日志 Writer。
///
/// 写入内容按行缓冲并在落盘前统一脱敏；任一文件严格不超过 `max_file_bytes`，
/// 目录中最多保留 `max_files` 个文件（当前文件 + 编号 `1..max_files` 的历史文件）。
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
            })),
        };
        if existing_size >= policy.max_file_bytes {
            let mut state = writer.lock()?;
            writer.rotate_locked(&mut state)?;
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

    fn rotate_locked(&self, state: &mut WriterState) -> io::Result<()> {
        if let Some(file) = state.file.as_mut() {
            file.flush()?;
        }
        state.file.take();
        let active = self.active_path();
        if self.policy.max_files == 1 {
            remove_if_exists(&active)?;
        } else {
            let oldest = self.rotated_path(self.policy.max_files - 1);
            remove_if_exists(&oldest)?;
            for index in (2..self.policy.max_files).rev() {
                let source = self.rotated_path(index - 1);
                if source.exists() {
                    let destination = self.rotated_path(index);
                    remove_if_exists(&destination)?;
                    fs::rename(&source, &destination)?;
                }
            }
            if active.exists() {
                let first = self.rotated_path(1);
                remove_if_exists(&first)?;
                fs::rename(&active, &first)?;
            }
        }
        let file = open_for_truncate(&active)?;
        state.file = Some(file);
        state.current_size = 0;
        Ok(())
    }

    fn write_chunk_locked(&self, state: &mut WriterState, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            if state.current_size >= self.policy.max_file_bytes {
                self.rotate_locked(state)?;
            }
            let remaining = self.policy.max_file_bytes - state.current_size;
            let take = (bytes.len() as u64).min(remaining) as usize;
            let file = state
                .file
                .as_mut()
                .ok_or_else(|| io::Error::other("日志文件未打开"))?;
            file.write_all(&bytes[..take])?;
            state.current_size = state.current_size.saturating_add(take as u64);
            bytes = &bytes[take..];
        }
        Ok(())
    }

    fn append_locked(&self, state: &mut WriterState, bytes: &[u8]) -> io::Result<()> {
        state.pending.extend_from_slice(bytes);
        let pending = std::mem::take(&mut state.pending);
        let mut remaining: &[u8] = &pending;
        while let Some(position) = remaining.iter().position(|byte| *byte == b'\n') {
            let (line, rest) = remaining.split_at(position + 1);
            let text = String::from_utf8_lossy(line);
            let sanitized = sanitize_log_line(&text);
            self.write_chunk_locked(state, sanitized.as_bytes())?;
            remaining = rest;
        }
        state.pending.extend_from_slice(remaining);
        Ok(())
    }

    /// 刷新未完成行缓冲与底层文件句柄。
    pub fn flush_best_effort(&self) -> io::Result<()> {
        let mut state = self.lock()?;
        if !state.pending.is_empty() {
            let pending = std::mem::take(&mut state.pending);
            let text = String::from_utf8_lossy(&pending);
            let sanitized = sanitize_log_line(&text);
            self.write_chunk_locked(&mut state, sanitized.as_bytes())?;
        }
        if let Some(file) = state.file.as_mut() {
            file.flush()?;
        }
        Ok(())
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
