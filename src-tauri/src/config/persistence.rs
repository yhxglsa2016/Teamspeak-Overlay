use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use super::{AppConfig, ConfigError};

static FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(super) fn write_atomic(path: &Path, config: &AppConfig) -> Result<(), ConfigError> {
    let bytes = serde_json::to_vec_pretty(config).map_err(|_| ConfigError::Encoding)?;
    let directory = path.parent().ok_or(ConfigError::AppDataUnavailable)?;
    let temp = write_new(directory, "config.tmp", &bytes).map_err(|source| ConfigError::Io {
        operation: "写入并同步配置临时文件",
        source,
    })?;
    replace(&temp, path).map_err(|source| {
        remove_incomplete(&temp);
        ConfigError::Io {
            operation: "原子替换配置",
            source,
        }
    })
}

pub(super) fn backup_corrupt(directory: &Path, bytes: &[u8]) -> Result<(), ConfigError> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis());
    write_new(directory, &format!("config.corrupt.{timestamp}"), bytes)
        .map(|_| ())
        .map_err(|source| ConfigError::Io {
            operation: "备份损坏配置",
            source,
        })
}

fn write_new(directory: &Path, prefix: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    let (path, mut file) = create_new(directory, prefix)?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = result {
        remove_incomplete(&path);
        return Err(error);
    }
    Ok(path)
}

fn create_new(directory: &Path, prefix: &str) -> io::Result<(PathBuf, File)> {
    loop {
        let sequence = FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("{prefix}-{}-{sequence}.json", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

fn remove_incomplete(path: &Path) {
    if let Err(error) = fs::remove_file(path) {
        tracing::warn!(kind = ?error.kind(), "清理未完成的配置文件失败");
    }
}

#[cfg(windows)]
fn replace(source: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let mut path: Vec<_> = path.as_os_str().encode_wide().collect();
        if path.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "路径包含空字符",
            ));
        }
        path.push(0);
        Ok(path)
    }

    let source = wide(source)?;
    let target = wide(target)?;
    // Both buffers are null-terminated and remain alive through this same-directory move.
    let moved = unsafe {
        MoveFileExW(
            source.as_ptr(),
            target.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if moved == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn replace(source: &Path, target: &Path) -> io::Result<()> {
    fs::rename(source, target)
}
