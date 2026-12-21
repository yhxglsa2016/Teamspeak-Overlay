pub mod bridge;
mod lyrics;
mod model;
mod persistence;

#[cfg(test)]
mod tests;

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

use serde_json::Value;
use thiserror::Error;

pub(crate) use lyrics::{parse_service_origin, LyricsAuthMode, LyricsDisplayMode, LyricsLockMode};
pub(crate) use model::LyricsOverlayConfig;
pub use model::{
    AppConfig, AppConfigPatch, Language, OverlayAlign, PreferredSource, SystemConfig,
    VoiceOverlayConfig, VoiceOverlayPosition,
};
use model::{LegacyV1AppConfig, LEGACY_SCHEMA_VERSION, SCHEMA_VERSION};
use persistence::{backup_corrupt, write_atomic};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ControlMode {
    #[default]
    VoiceOnly,
    Linked,
    Independent,
}

impl From<&LyricsOverlayConfig> for ControlMode {
    fn from(lyrics: &LyricsOverlayConfig) -> Self {
        match (lyrics.enabled, lyrics.lock_mode) {
            (false, _) => Self::VoiceOnly,
            (true, LyricsLockMode::Linked) => Self::Linked,
            (true, LyricsLockMode::Independent) => Self::Independent,
        }
    }
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("无法定位 AppData 配置目录")]
    AppDataUnavailable,
    #[error("配置使用较新版本，请升级应用后重试")]
    FutureVersion,
    #[error("配置结构无效")]
    InvalidStructure,
    #[error("配置字段 {0} 超出允许范围或违反约束")]
    InvalidField(&'static str),
    #[error("配置存储暂不可用")]
    StoreUnavailable,
    #[error("无法编码配置")]
    Encoding,
    #[error("请通过 TS3 卡片的专用端口设置修改 Bridge 端口")]
    BridgePortRequiresTransaction,
    #[error("请在通用与系统页面修改系统设置")]
    SystemSettingsRequireTransaction,
    #[error("{operation}失败")]
    Io {
        operation: &'static str,
        #[source]
        source: io::Error,
    },
}

struct ConfigStateInner {
    config: AppConfig,
    revision: u64,
}

pub struct ConfigStore {
    path: PathBuf,
    current: Mutex<ConfigStateInner>,
}

impl ConfigStore {
    pub fn open_app_data() -> Result<Self, ConfigError> {
        let app_data = env::var_os("APPDATA")
            .filter(|value| Path::new(value).is_absolute())
            .ok_or(ConfigError::AppDataUnavailable)?;
        Self::open_in(Path::new(&app_data).join("TeamSpeakOverlay"))
    }

    pub fn open_in(directory: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let directory = directory.as_ref();
        let path = directory.join("config.json");
        let config = match fs::read(&path) {
            Ok(bytes) => match decode(&bytes) {
                Ok((config, migrated)) => {
                    if migrated {
                        write_atomic(&path, &config)?;
                    }
                    config
                }
                Err(ConfigError::InvalidStructure | ConfigError::InvalidField(_)) => {
                    backup_corrupt(directory, &bytes)?;
                    let config = AppConfig::default();
                    write_atomic(&path, &config)?;
                    tracing::warn!("配置损坏，已备份并恢复默认值");
                    config
                }
                Err(error) => return Err(error),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir_all(directory).map_err(|source| ConfigError::Io {
                    operation: "创建配置目录",
                    source,
                })?;
                let config = AppConfig::default();
                write_atomic(&path, &config)?;
                config
            }
            Err(source) => {
                return Err(ConfigError::Io {
                    operation: "读取配置",
                    source,
                });
            }
        };
        Ok(Self {
            path,
            current: Mutex::new(ConfigStateInner {
                config,
                revision: 0,
            }),
        })
    }

    pub fn get(&self) -> Result<AppConfig, ConfigError> {
        Ok(self.lock()?.config.clone())
    }

    /// 完整替换并原子写盘；写盘成功后持锁递增单调版本号并返回 `(AppConfig, revision)`。
    pub fn update(&self, config: AppConfig) -> Result<(AppConfig, u64), ConfigError> {
        let mut current = self.lock()?;
        if config.system != current.config.system {
            return Err(ConfigError::SystemSettingsRequireTransaction);
        }
        let revision = self.commit(&mut current, config.clone())?;
        Ok((config, revision))
    }

    pub fn save_system(&self, system: SystemConfig) -> Result<(), ConfigError> {
        let mut current = self.lock()?;
        if current.config.system != system {
            let mut next = current.config.clone();
            next.system = system;
            self.commit(&mut current, next)?;
        }
        Ok(())
    }

    /// 在配置互斥锁内基于最新已提交状态合并字段补丁并原子写盘，返回 `(合并后配置, revision)`。
    pub fn apply_patch(&self, patch: AppConfigPatch) -> Result<(AppConfig, u64), ConfigError> {
        let mut current = self.lock()?;
        let mut next = current.config.clone();
        patch.apply_to(&mut next);
        let revision = self.commit(&mut current, next.clone())?;
        Ok((next, revision))
    }

    pub fn save_voice_position(&self, position: VoiceOverlayPosition) -> Result<(), ConfigError> {
        let mut current = self.lock()?;
        let mut next = current.config.clone();
        next.overlays.voice.x = position.x;
        next.overlays.voice.y = position.y;
        next.overlays.voice.monitor_id = position.monitor_id;
        let _ = self.commit(&mut current, next)?;
        Ok(())
    }

    pub(crate) fn save_lyrics_window(
        &self,
        change: impl FnOnce(&mut LyricsOverlayConfig),
    ) -> Result<(), ConfigError> {
        let mut current = self.lock()?;
        let mut next = current.config.clone();
        change(&mut next.overlays.lyrics);
        self.commit(&mut current, next)?;
        Ok(())
    }

    pub fn save_voice_visibility(&self, visible: bool) -> Result<(), ConfigError> {
        let mut current = self.lock()?;
        let mut next = current.config.clone();
        next.overlays.voice.visible = visible;
        self.commit(&mut current, next)?;
        Ok(())
    }

    fn lock(&self) -> Result<MutexGuard<'_, ConfigStateInner>, ConfigError> {
        self.current
            .lock()
            .map_err(|_| ConfigError::StoreUnavailable)
    }

    fn commit(&self, current: &mut ConfigStateInner, next: AppConfig) -> Result<u64, ConfigError> {
        next.validate()?;
        if next.data_source.ts3_bridge_port != current.config.data_source.ts3_bridge_port {
            return Err(ConfigError::BridgePortRequiresTransaction);
        }
        write_atomic(&self.path, &next)?;
        let revision = current.revision.saturating_add(1);
        current.config = next;
        current.revision = revision;
        Ok(revision)
    }
}

#[derive(Clone, Copy)]
enum SchemaVersion {
    LegacyFill,
    LegacyV1,
    CurrentV2,
}

fn resolve_schema_version(
    fields: &serde_json::Map<String, Value>,
) -> Result<SchemaVersion, ConfigError> {
    match fields.get("schemaVersion") {
        None => Ok(SchemaVersion::LegacyFill),
        Some(value) => match value.as_u64() {
            Some(0) => Ok(SchemaVersion::LegacyFill),
            Some(version) if version == u64::from(LEGACY_SCHEMA_VERSION) => {
                Ok(SchemaVersion::LegacyV1)
            }
            Some(version) if version == u64::from(SCHEMA_VERSION) => Ok(SchemaVersion::CurrentV2),
            Some(version) if version > u64::from(SCHEMA_VERSION) => Err(ConfigError::FutureVersion),
            _ if value
                .as_f64()
                .is_some_and(|version| version > f64::from(SCHEMA_VERSION)) =>
            {
                Err(ConfigError::FutureVersion)
            }
            _ => Err(ConfigError::InvalidStructure),
        },
    }
}

fn decode(bytes: &[u8]) -> Result<(AppConfig, bool), ConfigError> {
    let fields: serde_json::Map<String, Value> =
        serde_json::from_slice(bytes).map_err(|_| ConfigError::InvalidStructure)?;
    // Check version before any legacy fill or corruption recovery: future versions are
    // preserved byte-for-byte and never backed up, rewritten or re-derived.
    let schema_version = resolve_schema_version(&fields)?;
    let value = Value::Object(fields);
    match schema_version {
        SchemaVersion::CurrentV2 => {
            AppConfig::require_wire_objects(&value)?;
            // Validate the original bytes so duplicate fields cannot mask invalid input.
            let config: AppConfig =
                serde_json::from_slice(bytes).map_err(|_| ConfigError::InvalidStructure)?;
            config.validate()?;
            Ok((config, false))
        }
        SchemaVersion::LegacyV1 | SchemaVersion::LegacyFill => {
            let legacy = if matches!(schema_version, SchemaVersion::LegacyFill) {
                let mut value = value;
                value["schemaVersion"] = LEGACY_SCHEMA_VERSION.into();
                fill_missing(&mut value, legacy_v1_defaults()?);
                LegacyV1AppConfig::from_wire(value)?
            } else {
                LegacyV1AppConfig::from_slice(bytes, &value)?
            };
            // Validate with the independent v1 model before explicitly migrating to v2.
            legacy.validate()?;
            let migrated = legacy.migrate();
            migrated.validate()?;
            Ok((migrated, true))
        }
    }
}

/// v1 旧配置补齐缺失字段时使用的默认值：与 v2 默认配置共用同一事实来源，
/// 但不包含 v2 新增的 `overlays.voice.multiServer`。
fn legacy_v1_defaults() -> Result<Value, ConfigError> {
    let mut value =
        serde_json::to_value(AppConfig::default()).map_err(|_| ConfigError::Encoding)?;
    value["schemaVersion"] = LEGACY_SCHEMA_VERSION.into();
    if let Some(voice) = value
        .pointer_mut("/overlays/voice")
        .and_then(Value::as_object_mut)
    {
        voice.remove("multiServer");
    }
    Ok(value)
}

fn fill_missing(value: &mut Value, defaults: Value) {
    if let (Value::Object(fields), Value::Object(defaults)) = (value, defaults) {
        for (key, default) in defaults {
            match fields.get_mut(&key) {
                Some(value) => fill_missing(value, default),
                None => {
                    fields.insert(key, default);
                }
            }
        }
    }
}
