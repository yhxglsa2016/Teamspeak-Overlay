//! CurrentUser DPAPI vault. The encrypted record is scoped to one service and auth mode.

use std::{
    fmt, fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use reqwest::Url;
use serde::{Deserialize, Serialize};

use super::dpapi::{protect_bytes, secure_zero_slice, unprotect_bytes, write_secret_atomically};
use super::SecurityError;
use crate::config::LyricsAuthMode;

const FILE_NAME: &str = "lyrics_token.dpapi";
const VERSION: u8 = 1;
const MAX_CIPHERTEXT: u64 = 32 * 1024;
const MAX_TOKEN_BYTES: usize = 4096;

/// No formatting exposes this value. Owned buffers are wiped after use.
pub(crate) struct Secret(Vec<u8>);

impl Secret {
    pub(crate) fn from_string(value: String) -> Self {
        Self(value.into_bytes())
    }

    pub(crate) fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).expect("secret text is UTF-8")
    }

    pub(crate) fn valid_token(&self, mode: LyricsAuthMode) -> bool {
        !self.0.is_empty()
            && self.0.len() <= MAX_TOKEN_BYTES
            && self.0.iter().all(|byte| match mode {
                LyricsAuthMode::ApiKey => byte.is_ascii_graphic(),
                // RFC 6265 cookie-octet, with no delimiters or escape characters.
                LyricsAuthMode::Session => {
                    matches!(byte, 0x21 | 0x23..=0x2b | 0x2d..=0x3a | 0x3c..=0x5b | 0x5d..=0x7e)
                }
            })
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        secure_zero_slice(&mut self.0);
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([REDACTED])")
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::from_string)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CredentialScope {
    pub(crate) origin: Url,
    pub(crate) mode: LyricsAuthMode,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record<'a, T> {
    version: u8,
    origin: &'a str,
    mode: LyricsAuthMode,
    token: T,
}

#[derive(Clone)]
pub(crate) struct LyricsCredentialStore {
    path: PathBuf,
}

impl LyricsCredentialStore {
    pub(crate) fn open_app_data() -> Option<Self> {
        let directory = std::env::var_os("APPDATA").filter(|dir| Path::new(dir).is_absolute())?;
        Some(Self::in_directory(
            Path::new(&directory).join("TeamSpeakOverlay"),
        ))
    }

    pub(crate) fn in_directory(directory: impl AsRef<Path>) -> Self {
        Self {
            path: directory.as_ref().join(FILE_NAME),
        }
    }

    pub(crate) fn load(&self, scope: &CredentialScope) -> Result<Option<Secret>, SecurityError> {
        let file = match fs::File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(SecurityError::Io {
                    operation: "读取歌词凭据",
                    source,
                })
            }
        };
        let mut ciphertext = Vec::new();
        file.take(MAX_CIPHERTEXT + 1)
            .read_to_end(&mut ciphertext)
            .map_err(|source| SecurityError::Io {
                operation: "读取歌词凭据",
                source,
            })?;
        if ciphertext.len() as u64 > MAX_CIPHERTEXT {
            return Err(SecurityError::CorruptSecret);
        }
        let plaintext = Secret(unprotect_bytes(&ciphertext)?);
        let record: Record<'_, Secret> =
            serde_json::from_slice(&plaintext.0).map_err(|_| SecurityError::CorruptSecret)?;
        if record.version != VERSION {
            return Err(SecurityError::CorruptSecret);
        }
        if record.origin != scope.origin.as_str() || record.mode != scope.mode {
            return Ok(None);
        }
        if !record.token.valid_token(scope.mode) {
            return Err(SecurityError::CorruptSecret);
        }
        Ok(Some(record.token))
    }

    pub(crate) fn save(
        &self,
        scope: &CredentialScope,
        token: &Secret,
    ) -> Result<(), SecurityError> {
        if !token.valid_token(scope.mode) {
            return Err(SecurityError::InvalidSecret);
        }
        let record = Record {
            version: VERSION,
            origin: scope.origin.as_str(),
            mode: scope.mode,
            token: token.as_str(),
        };
        let plaintext =
            Secret(serde_json::to_vec(&record).map_err(|_| SecurityError::InvalidSecret)?);
        let ciphertext = protect_bytes(&plaintext.0)?;
        write_secret_atomically(&self.path, "lyrics_token.tmp", &ciphertext)
    }

    pub(crate) fn clear(&self) -> Result<(), SecurityError> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(SecurityError::Io {
                operation: "清除歌词凭据",
                source,
            }),
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn dpapi_keeps_api_keys_and_session_tokens_scoped_atomic_and_clearable() {
        let directory = tempfile::tempdir().unwrap();
        let store = LyricsCredentialStore::in_directory(directory.path());
        let mut scope = CredentialScope {
            origin: Url::parse("http://127.0.0.1:3000").unwrap(),
            mode: LyricsAuthMode::ApiKey,
        };
        assert!(store.load(&scope).unwrap().is_none());
        let token = Secret::from_string(r#"synthetic-"key"\tail"#.into());
        store.save(&scope, &token).unwrap();
        assert_eq!(
            store.load(&scope).unwrap().unwrap().as_str(),
            token.as_str()
        );
        let encrypted = fs::read(&store.path).unwrap();
        assert!(!encrypted
            .windows(token.0.len())
            .any(|window| window == token.0));
        assert!(!fs::exists(directory.path().join("config.json")).unwrap());
        let other_origin = CredentialScope {
            origin: Url::parse("http://127.0.0.1:3001").unwrap(),
            mode: scope.mode,
        };
        assert!(store.load(&other_origin).unwrap().is_none());
        scope.mode = LyricsAuthMode::Session;
        assert!(store.load(&scope).unwrap().is_none());
        assert!(store
            .save(&scope, &Secret::from_string("illegal;cookie".into()))
            .is_err());
        assert_eq!(fs::read(&store.path).unwrap(), encrypted);
        let session = Secret::from_string("synthetic-session".into());
        store.save(&scope, &session).unwrap();
        assert_eq!(
            store.load(&scope).unwrap().unwrap().as_str(),
            session.as_str()
        );
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
        fs::write(&store.path, b"corrupt").unwrap();
        assert!(store.load(&scope).is_err());
        store.clear().unwrap();
        store.clear().unwrap();
        assert!(store.load(&scope).unwrap().is_none());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }
}
