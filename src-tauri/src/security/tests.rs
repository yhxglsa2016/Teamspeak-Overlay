use std::{
    env, fs, io,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use super::*;

static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> io::Result<Self> {
        loop {
            let sequence = TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!(
                "teamspeak-overlay-security-test-{}-{sequence}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn path(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(windows)]
#[test]
fn dpapi_round_trips_plaintext_without_exposing_it() -> Result<(), Box<dyn std::error::Error>> {
    let secret = "ts6-api-key-测试-🔑";
    let ciphertext = protect_bytes(secret.as_bytes())?;
    assert_ne!(ciphertext, secret.as_bytes());
    assert!(!ciphertext
        .windows(secret.len())
        .any(|window| window == secret.as_bytes()));
    let plaintext = unprotect_bytes(&ciphertext)?;
    assert_eq!(String::from_utf8(plaintext)?, secret);

    let tampered = ciphertext[..ciphertext.len().saturating_sub(1)].to_vec();
    assert!(unprotect_bytes(&tampered).is_err());
    assert!(matches!(
        protect_bytes(&[]),
        Err(SecurityError::InvalidSecret)
    ));
    assert!(unprotect_bytes(&[]).is_err());
    Ok(())
}

#[cfg(windows)]
#[test]
fn store_uses_dpapi_file_missing_is_empty_and_clear_removes(
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let store = Ts6ApiKeyStore::in_directory(directory.path());
    assert_eq!(
        store.path().file_name().and_then(|name| name.to_str()),
        Some(TS6_API_KEY_FILE)
    );
    assert_eq!(store.load()?, None);
    assert!(!store.clear()?);

    store.save("first-secret")?;
    assert_eq!(store.load()?, Some("first-secret".into()));
    let raw = fs::read(store.path())?;
    assert!(!raw
        .windows("first-secret".len())
        .any(|window| window == b"first-secret".as_slice()));
    let names: Vec<_> = fs::read_dir(directory.path())?
        .map(|entry| Ok(entry?.file_name()))
        .collect::<io::Result<_>>()?;
    assert_eq!(names, vec![std::ffi::OsString::from(TS6_API_KEY_FILE)]);

    store.save("second-secret")?;
    assert_eq!(store.load()?, Some("second-secret".into()));
    assert!(store.clear()?);
    assert_eq!(store.load()?, None);
    assert!(!store.clear()?);
    Ok(())
}

#[cfg(windows)]
#[test]
fn corrupt_ciphertext_reports_error_and_recovers_after_clear_and_save(
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let store = Ts6ApiKeyStore::in_directory(directory.path());
    fs::write(store.path(), b"corrupted-dpapi-ciphertext")?;
    assert!(matches!(store.load(), Err(SecurityError::CorruptSecret)));

    assert!(store.clear()?);
    assert_eq!(store.load()?, None);
    store.save("fresh-secret")?;
    assert_eq!(store.load()?, Some("fresh-secret".into()));
    Ok(())
}

#[cfg(windows)]
#[test]
fn bridge_secret_is_256_bit_and_dpapi_base64_round_trips() -> Result<(), Box<dyn std::error::Error>>
{
    let first = generate_bridge_secret()?;
    let second = generate_bridge_secret()?;
    assert_eq!(first.expose().len(), BRIDGE_SECRET_BYTES);
    assert_ne!(first.expose(), second.expose(), "随机密钥不得重复");
    assert_eq!(format!("{first:?}"), "BridgeSecret([REDACTED])");

    let token = protect_bridge_secret(&first)?;
    assert!(!token.is_empty());
    assert!(token
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')));
    let hex: String = first
        .expose()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert!(!token.contains(&hex));

    let recovered = unprotect_bridge_secret(&token)?;
    assert_eq!(recovered.expose(), first.expose());
    assert!(matches!(
        unprotect_bridge_secret("not-base64!"),
        Err(SecurityError::UnprotectFailed)
    ));
    assert!(matches!(
        unprotect_bridge_secret("QUJDREVGR0g="),
        Err(SecurityError::UnprotectFailed)
    ));
    let mut tampered = token.clone();
    tampered.pop();
    tampered.push(if tampered.ends_with('A') { 'B' } else { 'A' });
    assert!(unprotect_bridge_secret(&tampered).is_err());
    Ok(())
}

#[test]
fn secure_zero_slice_clears_every_byte() {
    let mut buffer = b"SUPER_SECRET_KEY_12345".to_vec();
    super::dpapi::secure_zero_slice(&mut buffer);
    assert!(buffer.iter().all(|&byte| byte == 0));
}

#[cfg(windows)]
#[test]
fn dpapi_blob_guard_handles_empty_drop_and_invalid_utf8_secret_clears(
) -> Result<(), Box<dyn std::error::Error>> {
    // Dropping an unpopulated guard must be a safe no-op.
    let empty_plain = super::dpapi::DpapiBlobGuard::new(true);
    let empty_cipher = super::dpapi::DpapiBlobGuard::new(false);
    drop(empty_plain);
    drop(empty_cipher);

    // Non-UTF-8 plaintext encrypted with DPAPI must fail cleanly as CorruptSecret.
    let directory = TestDirectory::new()?;
    let store = Ts6ApiKeyStore::in_directory(directory.path());
    let non_utf8_cipher = protect_bytes(&[0xFF, 0xFE, 0xFD])?;
    fs::write(store.path(), non_utf8_cipher)?;
    assert!(matches!(store.load(), Err(SecurityError::CorruptSecret)));
    assert!(matches!(store.save(""), Err(SecurityError::InvalidSecret)));
    Ok(())
}
