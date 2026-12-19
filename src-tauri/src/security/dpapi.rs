//! Windows CurrentUser DPAPI protection for local secrets.
//!
//! TS6 `apiKey` ciphertext is stored only in `%APPDATA%\TeamSpeakOverlay\ts6_apikey.dpapi`
//! through an atomic replacement write. Plaintext secrets never reach config files, logs or
//! frontend payloads.

use std::{
    env, fmt, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{compiler_fence, AtomicU64, Ordering},
};

use thiserror::Error;

pub const TS6_API_KEY_FILE: &str = "ts6_apikey.dpapi";
/// Bridge 共享密钥固定为 256-bit（32 字节）。
pub const BRIDGE_SECRET_BYTES: usize = 32;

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
    #[error("生成 Bridge 随机密钥失败")]
    RandomUnavailable,
    #[error("{operation}失败")]
    Io {
        operation: &'static str,
        #[source]
        source: io::Error,
    },
}

/// Reliably zero sensitive bytes using volatile writes so the compiler cannot elide
/// clearing before buffer deallocation.
pub(crate) fn secure_zero_slice(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, aligned, uniquely borrowed mutable reference inside
        // the live slice `bytes`.
        unsafe {
            std::ptr::write_volatile(byte, 0);
        }
    }
    compiler_fence(Ordering::SeqCst);
}

struct ZeroizingBuffer(Vec<u8>);

impl ZeroizingBuffer {
    fn from_slice(bytes: &[u8]) -> Self {
        Self(bytes.to_vec())
    }

    fn as_mut_ptr(&mut self) -> *mut u8 {
        self.0.as_mut_ptr()
    }
}

impl Drop for ZeroizingBuffer {
    fn drop(&mut self) {
        secure_zero_slice(&mut self.0);
    }
}

/// RAII guard for a Windows DPAPI output `CRYPT_INTEGER_BLOB` allocated via `LocalAlloc`.
/// Guarantees deterministic `LocalFree` on drop and optional volatile zeroing of plaintext
/// buffers before freeing.
#[cfg(windows)]
pub(crate) struct DpapiBlobGuard {
    blob: windows_sys::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB,
    zero_on_drop: bool,
}

#[cfg(windows)]
impl DpapiBlobGuard {
    pub(crate) fn new(zero_on_drop: bool) -> Self {
        Self {
            blob: windows_sys::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB::default(),
            zero_on_drop,
        }
    }

    fn as_mut_ptr(
        &mut self,
    ) -> *mut windows_sys::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB {
        &mut self.blob
    }

    fn as_slice(&self) -> Option<&[u8]> {
        if self.blob.pbData.is_null() || self.blob.cbData == 0 {
            return None;
        }
        // SAFETY: `CryptProtectData` / `CryptUnprotectData` populated `pbData` with a
        // valid, readable `LocalAlloc` buffer of `cbData` bytes that remains owned by this
        // guard until `LocalFree` runs in `Drop`.
        Some(unsafe { std::slice::from_raw_parts(self.blob.pbData, self.blob.cbData as usize) })
    }
}

#[cfg(windows)]
impl Drop for DpapiBlobGuard {
    fn drop(&mut self) {
        if !self.blob.pbData.is_null() {
            if self.zero_on_drop && self.blob.cbData > 0 {
                // SAFETY: `pbData` points to a non-null writable `LocalAlloc` buffer of
                // `cbData` bytes exclusively owned by this guard; zeroing completes before
                // `LocalFree` releases the allocation.
                let plaintext = unsafe {
                    std::slice::from_raw_parts_mut(self.blob.pbData, self.blob.cbData as usize)
                };
                secure_zero_slice(plaintext);
            }
            // SAFETY: `pbData` was allocated by Windows DPAPI (`LocalAlloc`), has not been
            // freed yet, and is cleared to null immediately afterward to prevent double-free.
            unsafe {
                windows_sys::Win32::Foundation::LocalFree(self.blob.pbData.cast());
            }
            self.blob.pbData = std::ptr::null_mut();
            self.blob.cbData = 0;
        }
    }
}

/// Protect bytes with Windows DPAPI in the CurrentUser scope.
#[cfg(windows)]
pub fn protect_bytes(plaintext: &[u8]) -> Result<Vec<u8>, SecurityError> {
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    if plaintext.is_empty() {
        return Err(SecurityError::InvalidSecret);
    }
    let length = u32::try_from(plaintext.len()).map_err(|_| SecurityError::InvalidSecret)?;
    let mut input_bytes = ZeroizingBuffer::from_slice(plaintext);
    let input = CRYPT_INTEGER_BLOB {
        cbData: length,
        pbData: input_bytes.as_mut_ptr(),
    };
    let mut output_guard = DpapiBlobGuard::new(false);
    // SAFETY: `input.pbData` points to `length` readable bytes inside `input_bytes`, which
    // outlives this synchronous FFI call; `output_guard.as_mut_ptr()` points to a valid
    // initialized `CRYPT_INTEGER_BLOB` whose allocated `pbData` is freed in `Drop`.
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            output_guard.as_mut_ptr(),
        )
    };

    if ok == 0 {
        return Err(SecurityError::ProtectFailed);
    }
    output_guard
        .as_slice()
        .map(|bytes| bytes.to_vec())
        .ok_or(SecurityError::ProtectFailed)
}

/// Decrypt bytes protected by Windows DPAPI in the CurrentUser scope.
#[cfg(windows)]
pub fn unprotect_bytes(ciphertext: &[u8]) -> Result<Vec<u8>, SecurityError> {
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    if ciphertext.is_empty() {
        return Err(SecurityError::UnprotectFailed);
    }
    let length = u32::try_from(ciphertext.len()).map_err(|_| SecurityError::UnprotectFailed)?;
    let mut input_bytes = ZeroizingBuffer::from_slice(ciphertext);
    let input = CRYPT_INTEGER_BLOB {
        cbData: length,
        pbData: input_bytes.as_mut_ptr(),
    };
    let mut output_guard = DpapiBlobGuard::new(true);
    // SAFETY: `input.pbData` points to `length` readable bytes inside `input_bytes`, which
    // outlives this synchronous FFI call; `output_guard.as_mut_ptr()` points to a valid
    // initialized `CRYPT_INTEGER_BLOB` whose plaintext `pbData` is volatile-zeroed and
    // freed via `LocalFree` when `output_guard` drops.
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            output_guard.as_mut_ptr(),
        )
    };

    if ok == 0 {
        return Err(SecurityError::UnprotectFailed);
    }
    output_guard
        .as_slice()
        .map(|bytes| bytes.to_vec())
        .ok_or(SecurityError::UnprotectFailed)
}

#[cfg(not(windows))]
pub fn protect_bytes(_plaintext: &[u8]) -> Result<Vec<u8>, SecurityError> {
    Err(SecurityError::Unsupported)
}

#[cfg(not(windows))]
pub fn unprotect_bytes(_ciphertext: &[u8]) -> Result<Vec<u8>, SecurityError> {
    Err(SecurityError::Unsupported)
}

const BASE64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = u32::from(chunk.get(1).copied().unwrap_or(0));
        let third = u32::from(chunk.get(2).copied().unwrap_or(0));
        let triple = (first << 16) | (second << 8) | third;
        encoded.push(BASE64_TABLE[((triple >> 18) & 0x3f) as usize] as char);
        encoded.push(BASE64_TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            encoded.push(BASE64_TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            encoded.push('=');
        }
        if chunk.len() > 2 {
            encoded.push(BASE64_TABLE[(triple & 0x3f) as usize] as char);
        } else {
            encoded.push('=');
        }
    }
    encoded
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn base64_decode_legacy(text: &str) -> Result<Vec<u8>, SecurityError> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return Err(SecurityError::UnprotectFailed);
    }
    let mut decoded = Vec::with_capacity(bytes.len() / 4 * 3);
    let total_chunks = bytes.len() / 4;
    for (index, chunk) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let is_last = index + 1 == total_chunks;
        let padding = match (chunk[2], chunk[3]) {
            (b'=', b'=') => 2,
            (_, b'=') => 1,
            _ => 0,
        };
        if padding > 0 && !is_last {
            return Err(SecurityError::UnprotectFailed);
        }
        let active = 4 - padding;
        let mut values = [0u8; 4];
        for (slot, byte) in chunk[..active].iter().enumerate() {
            values[slot] = base64_value(*byte).ok_or(SecurityError::UnprotectFailed)?;
        }
        let triple = (u32::from(values[0]) << 18)
            | (u32::from(values[1]) << 12)
            | (u32::from(values[2]) << 6)
            | u32::from(values[3]);
        decoded.push(((triple >> 16) & 0xff) as u8);
        if padding < 2 {
            decoded.push(((triple >> 8) & 0xff) as u8);
        }
        if padding < 1 {
            decoded.push((triple & 0xff) as u8);
        }
    }
    Ok(decoded)
}

fn base64_decode(text: &str) -> Result<Vec<u8>, SecurityError> {
    let decoded = base64_decode_legacy(text)?;
    if base64_encode(&decoded) != text {
        return Err(SecurityError::UnprotectFailed);
    }
    Ok(decoded)
}

/// RAII guard for the 256-bit Bridge shared secret. The buffer is volatile-zeroed on drop and
/// never works out its plaintext bytes through `Debug` or `Display`.
pub struct BridgeSecret {
    bytes: [u8; BRIDGE_SECRET_BYTES],
}

impl BridgeSecret {
    pub fn from_bytes(bytes: [u8; BRIDGE_SECRET_BYTES]) -> Self {
        Self { bytes }
    }

    pub fn expose(&self) -> &[u8; BRIDGE_SECRET_BYTES] {
        &self.bytes
    }
}

impl fmt::Debug for BridgeSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("BridgeSecret([REDACTED])")
    }
}

impl Drop for BridgeSecret {
    fn drop(&mut self) {
        secure_zero_slice(&mut self.bytes);
    }
}

/// Generate a cryptographically random 256-bit Bridge shared secret via Windows CNG.
#[cfg(windows)]
pub fn generate_bridge_secret() -> Result<BridgeSecret, SecurityError> {
    use windows_sys::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };

    let mut bytes = [0u8; BRIDGE_SECRET_BYTES];
    // SAFETY: `bytes` is a live, writable 32-byte buffer and `BCryptGenRandom` writes exactly
    // `bytes.len()` bytes into it; nullptr selects the system preferred RNG provider.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        secure_zero_slice(&mut bytes);
        return Err(SecurityError::RandomUnavailable);
    }
    Ok(BridgeSecret { bytes })
}

#[cfg(not(windows))]
pub fn generate_bridge_secret() -> Result<BridgeSecret, SecurityError> {
    Err(SecurityError::Unsupported)
}

/// Protect the Bridge shared secret with CurrentUser DPAPI and encode the ciphertext as Base64
/// for the derived `tokenDpapi` field.
pub fn protect_bridge_secret(secret: &BridgeSecret) -> Result<String, SecurityError> {
    let ciphertext = protect_bytes(secret.expose())?;
    Ok(base64_encode(&ciphertext))
}

/// Decode and decrypt `tokenDpapi`, verifying the recovered plaintext is exactly 32 bytes.
pub fn unprotect_bridge_secret(token_dpapi: &str) -> Result<BridgeSecret, SecurityError> {
    let ciphertext = base64_decode(token_dpapi)?;
    unprotect_bridge_ciphertext(&ciphertext)
}

/// 启动修复路径保留可解密的历史密钥，同时返回规范编码用于原子重写 INI。
pub(crate) fn unprotect_bridge_secret_for_repair(
    token_dpapi: &str,
) -> Result<(BridgeSecret, String), SecurityError> {
    let ciphertext = base64_decode_legacy(token_dpapi)?;
    let secret = unprotect_bridge_ciphertext(&ciphertext)?;
    Ok((secret, base64_encode(&ciphertext)))
}

fn unprotect_bridge_ciphertext(ciphertext: &[u8]) -> Result<BridgeSecret, SecurityError> {
    let mut plaintext = unprotect_bytes(ciphertext)?;
    if plaintext.len() != BRIDGE_SECRET_BYTES {
        secure_zero_slice(&mut plaintext);
        return Err(SecurityError::InvalidSecret);
    }
    let mut secret = BridgeSecret {
        bytes: [0u8; BRIDGE_SECRET_BYTES],
    };
    secret.bytes.copy_from_slice(&plaintext);
    secure_zero_slice(&mut plaintext);
    Ok(secret)
}

#[cfg(test)]
mod bridge_encoding_tests {
    use super::*;

    #[test]
    fn strict_base64_rejects_noncanonical_padding_bits() {
        for (canonical, legacy, decoded) in [
            ("Zg==", "Zh==", b"f".as_slice()),
            ("Zm8=", "Zm9=", b"fo".as_slice()),
        ] {
            assert_eq!(base64_decode(canonical).unwrap(), decoded);
            assert!(base64_decode(legacy).is_err());
            assert_eq!(base64_decode_legacy(legacy).unwrap(), decoded);
        }
        assert_eq!(base64_decode("Zm9v").unwrap(), b"foo");
        for malformed in ["", "Zg", "=g==", "Zg==AAAA", "Zg=+", "Zg==\n"] {
            assert!(base64_decode(malformed).is_err());
            assert!(base64_decode_legacy(malformed).is_err());
        }
    }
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
                match String::from_utf8(plaintext) {
                    Ok(secret) => Ok(Some(secret)),
                    Err(error) => {
                        let mut raw = error.into_bytes();
                        secure_zero_slice(&mut raw);
                        Err(SecurityError::CorruptSecret)
                    }
                }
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
        write_secret_atomically(&self.path, "ts6_apikey.tmp", &ciphertext)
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

pub(super) fn write_secret_atomically(
    path: &Path,
    prefix: &str,
    ciphertext: &[u8],
) -> Result<(), SecurityError> {
    let directory = path.parent().ok_or(SecurityError::AppDataUnavailable)?;
    fs::create_dir_all(directory).map_err(|source| SecurityError::Io {
        operation: "创建密钥存储目录",
        source,
    })?;
    let temp = write_temp(directory, prefix, ciphertext)?;
    replace(&temp, path).map_err(|source| {
        remove_incomplete(&temp);
        SecurityError::Io {
            operation: "原子替换授权密钥文件",
            source,
        }
    })
}

fn write_temp(directory: &Path, prefix: &str, bytes: &[u8]) -> Result<PathBuf, SecurityError> {
    let (path, mut file) =
        create_temp_file(directory, prefix).map_err(|source| SecurityError::Io {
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

fn create_temp_file(directory: &Path, prefix: &str) -> io::Result<(PathBuf, fs::File)> {
    loop {
        let sequence = FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("{prefix}-{}-{sequence}.dpapi", std::process::id()));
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
    // SAFETY: Both `source` and `target` are valid null-terminated UTF-16 buffers with no
    // interior NULs and remain alive for the entire synchronous `MoveFileExW` call.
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
