//! Windows CurrentUser DPAPI protection for local secrets.
//!
//! TS6 `apiKey` ciphertext is stored only in `%APPDATA%\TeamSpeakOverlay\ts6_apikey.dpapi`
//! through an atomic replacement write. Plaintext secrets never reach config files, logs or
//! frontend payloads.

use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use thiserror::Error;

pub const TS6_API_KEY_FILE: &str = "ts6_apikey.dpapi";
const TEMP_PREFIX: &str = "ts6_apikey.tmp";

static FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Error)]
pub enum SecurityError {
    #[error("无法定位 AppData 密钥目录")]
    AppDataUnavailable,
    #[error("密钥文件已损坏，无法解密")]
    CorruptSecret,
    #[error("DPAPI 保护密钥失败")]
    ProtectFailed,
    #[error("DPAPI 解密密钥失败")]
    UnprotectFailed,
    #[error("当前平台不支持 Windows DPAPI")]
    Unsupported,
    #[error("密钥内容无效")]
    InvalidSecret,
    #[error("{operation}失败")]
    Io {
        operation: &'static str,
        #[source]
        source: io::Error,
    },
}

/// Protect bytes with Windows DPAPI in the CurrentUser scope.
#[cfg(windows)]
pub fn protect_bytes(plaintext: &[u8]) -> Result<Vec<u8>, SecurityError> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    if plaintext.is_empty() {
        return Err(SecurityError::InvalidSecret);
    }
    let length = u32::try_from(plaintext.len()).map_err(|_| SecurityError::InvalidSecret)?;
    let mut input_bytes = plaintext.to_vec();
    let input = CRYPT_INTEGER_BLOB {
        cbData: length,
        pbData: input_bytes.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // All pointers remain valid for the duration of the synchronous DPAPI call.
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };

    let result = if ok == 0 || output.pbData.is_null() || output.cbData == 0 {
        Err(SecurityError::ProtectFailed)
    } else {
        let bytes =
            unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
        Ok(bytes)
    };

    if !output.pbData.is_null() {
        unsafe {
            LocalFree(output.pbData.cast());
        }
    }
    input_bytes.fill(0);
    result
}

/// Decrypt bytes protected by Windows DPAPI in the CurrentUser scope.
#[cfg(windows)]
pub fn unprotect_bytes(ciphertext: &[u8]) -> Result<Vec<u8>, SecurityError> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    if ciphertext.is_empty() {
        return Err(SecurityError::UnprotectFailed);
    }
    let length = u32::try_from(ciphertext.len()).map_err(|_| SecurityError::UnprotectFailed)?;
    let mut input_bytes = ciphertext.to_vec();
    let input = CRYPT_INTEGER_BLOB {
        cbData: length,
        pbData: input_bytes.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // All pointers remain valid for the duration of the synchronous DPAPI call.
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };

    let result = if ok == 0 || output.pbData.is_null() || output.cbData == 0 {
        Err(SecurityError::UnprotectFailed)
    } else {
        Ok(unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec())
    };

    if !output.pbData.is_null() {
        unsafe {
            LocalFree(output.pbData.cast());
        }
    }
    input_bytes.fill(0);
    result
}

#[cfg(not(windows))]
pub fn protect_bytes(_plaintext: &[u8]) -> Result<Vec<u8>, SecurityError> {
    Err(SecurityError::Unsupported)
}

#[cfg(not(windows))]
pub fn unprotect_bytes(_ciphertext: &[u8]) -> Result<Vec<u8>, SecurityError> {
    Err(SecurityError::Unsupported)
}

/// Rust-owned persistent storage for the TS6 Remote Apps `apiKey`.
#[derive(Clone, Debug)]
pub struct Ts6ApiKeyStore {
    path: PathBuf,
}

impl Ts6ApiKeyStore {
    /// Open the production store under `%APPDATA%\TeamSpeakOverlay\`.
    pub fn open_app_data() -> Result<Self, SecurityError> {
        let app_data = env::var_os("APPDATA")
            .filter(|value| Path::new(value).is_absolute())
            .ok_or(SecurityError::AppDataUnavailable)?;
        Ok(Self::in_directory(
            Path::new(&app_data).join("TeamSpeakOverlay"),
        ))
    }

    /// Construct a store in an explicit directory for tests or isolated environments.
    pub fn in_directory(directory: impl AsRef<Path>) -> Self {
        Self {
            path: directory.as_ref().join(TS6_API_KEY_FILE),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Load and decrypt the stored key. A missing file is normal (`Ok(None)`); unreadable
    /// ciphertext yields `CorruptSecret` so callers can explicitly recover or quarantine it.
    pub fn load(&self) -> Result<Option<String>, SecurityError> {
        match fs::read(&self.path) {
            Ok(bytes) => {
                let plaintext =
                    unprotect_bytes(&bytes).map_err(|_| SecurityError::CorruptSecret)?;
                String::from_utf8(plaintext)
                    .map(Some)
                    .map_err(|_| SecurityError::CorruptSecret)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(SecurityError::Io {
                operation: "读取 TS6 授权密钥文件",
                source,
            }),
        }
    }

    /// Encrypt and atomically replace the stored key.
    pub fn save(&self, api_key: &str) -> Result<(), SecurityError> {
        if api_key.is_empty() {
            return Err(SecurityError::InvalidSecret);
        }
        let ciphertext = protect_bytes(api_key.as_bytes())?;
        let directory = self
            .path
            .parent()
            .ok_or(SecurityError::AppDataUnavailable)?;
        fs::create_dir_all(directory).map_err(|source| SecurityError::Io {
            operation: "创建密钥存储目录",
            source,
        })?;
        let temp = write_temp(directory, &ciphertext)?;
        replace(&temp, &self.path).map_err(|source| {
            remove_incomplete(&temp);
            SecurityError::Io {
                operation: "原子替换 TS6 授权密钥文件",
                source,
            }
        })
    }

    /// Remove the stored key. Returns whether a file was deleted.
    pub fn clear(&self) -> Result<bool, SecurityError> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(SecurityError::Io {
                operation: "清除 TS6 授权密钥文件",
                source,
            }),
        }
    }
}

fn write_temp(directory: &Path, bytes: &[u8]) -> Result<PathBuf, SecurityError> {
    let (path, mut file) = create_temp_file(directory).map_err(|source| SecurityError::Io {
        operation: "写入密钥临时文件",
        source,
    })?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(source) = result {
        remove_incomplete(&path);
        return Err(SecurityError::Io {
            operation: "同步密钥临时文件",
            source,
        });
    }
    Ok(path)
}

fn create_temp_file(directory: &Path) -> io::Result<(PathBuf, fs::File)> {
    loop {
        let sequence = FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(
            "{TEMP_PREFIX}-{}-{sequence}.dpapi",
            std::process::id()
        ));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

fn remove_incomplete(path: &Path) {
    if let Err(error) = fs::remove_file(path) {
        tracing::warn!(kind = ?error.kind(), "清理未完成的密钥临时文件失败");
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
