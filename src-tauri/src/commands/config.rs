use std::{future::Future, sync::Arc};

use serde_json::Value;
use tauri::{Manager, State, WebviewWindow};

use crate::{
    config::{
        AppConfig, AppConfigPatch, ConfigError, ConfigStore, PreferredSource as ConfigPreferred,
        VoiceOverlayConfig,
    },
    domain::{DataSourceMode, MultiServerLayout, VoiceCollectionLayout},
    overlay::OverlayManager,
    sources::{coordinator::SourceCoordinator, status::PreferredSource, ts6::runtime::Ts6Runtime},
    window_auth::{WindowAccessDenied, WindowRole},
};

type ConfigState = Result<ConfigStore, ConfigError>;
type Ts6RuntimeState = Option<Arc<Ts6Runtime>>;

/// 运行态配置同步顺序屏障：按 [`ConfigStore`] 返回的单调递增 `revision` 串行应用同步，
/// 拒绝并发交错场景下的过期旧版本覆盖新运行态配置。
#[derive(Default)]
pub struct ConfigSyncCoordinator {
    last_applied_revision: tokio::sync::Mutex<u64>,
}

impl ConfigSyncCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn sync_revision<F, Fut>(&self, revision: u64, apply: F) -> Result<bool, String>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(), String>>,
    {
        let mut last_applied = self.last_applied_revision.lock().await;
        if revision <= *last_applied {
            return Ok(false);
        }
        *last_applied = revision;
        apply().await?;
        Ok(true)
    }
}

fn available(store: &ConfigState) -> Result<&ConfigStore, String> {
    store
        .as_ref()
        .map_err(|error| crate::errors::report_error("读取配置存储失败", error))
}

fn require_full_config_access(label: &str) -> Result<(), WindowAccessDenied> {
    ConfigAccess::Full.require(label)
}

#[derive(Clone, Copy)]
enum ConfigAccess {
    Full,
    VoicePosition,
}

impl ConfigAccess {
    fn require(self, label: &str) -> Result<(), WindowAccessDenied> {
        match self {
            Self::Full => WindowRole::Main.require(label),
            Self::VoicePosition => WindowRole::Main
                .require(label)
                .or_else(|_| WindowRole::OverlayVoice.require(label)),
        }
    }
}

#[tauri::command]
pub fn get_config(
    window: WebviewWindow,
    store: State<'_, ConfigState>,
) -> Result<AppConfig, String> {
    require_full_config_access(window.label())?;
    available(&store)?
        .get()
        .map_err(|error| crate::errors::report_error("读取配置失败", error))
}

fn preferred_from_config(preferred: ConfigPreferred) -> PreferredSource {
    match preferred {
        ConfigPreferred::Ts6 => PreferredSource::Ts6,
        ConfigPreferred::Ts3 => PreferredSource::Ts3,
    }
}

pub(crate) fn voice_collection_layout(voice: &VoiceOverlayConfig) -> VoiceCollectionLayout {
    VoiceCollectionLayout {
        multi_server: MultiServerLayout {
            enabled: voice.multi_server.enabled,
            max_visible_servers: voice.multi_server.max_visible_servers,
            max_visible_users_per_group: voice.multi_server.max_visible_users_per_group,
            max_visible_users_total: voice.multi_server.max_visible_users_total,
        },
        max_visible_users: voice.max_visible_users,
        scale: voice.scale,
        activity_feed_enabled: voice.activity_feed_enabled,
        ..VoiceCollectionLayout::default()
    }
}

async fn apply_runtime_sync_steps<FO, FOFut, FC, FR, FRFut>(
    config: &AppConfig,
    sync_overlay: FO,
    sync_coordinator: FC,
    sync_clients: FR,
) -> Result<(), String>
where
    FO: FnOnce(VoiceOverlayConfig) -> FOFut,
    FOFut: Future<Output = Result<(), String>>,
    FC: FnOnce(DataSourceMode, PreferredSource) -> Result<(), String>,
    FR: FnOnce(u16) -> FRFut,
    FRFut: Future<Output = Result<(), String>>,
{
    let next_voice = config.overlays.voice.clone();
    let next_source_mode: DataSourceMode = config.data_source.mode.into();
    let next_preferred = preferred_from_config(config.data_source.default_preferred);
    let next_ts6_port = config.data_source.ts6_port;

    let mut errors = Vec::new();
    if let Err(error) = sync_overlay(next_voice).await {
        errors.push(format!("同步悬浮窗状态失败：{error}"));
    }
    if let Err(error) = sync_coordinator(next_source_mode, next_preferred) {
        errors.push(format!("同步数据源配置失败：{error}"));
    }
    if let Err(error) = sync_clients(next_ts6_port).await {
        errors.push(format!("同步客户端连接失败：{error}"));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "配置已保存，但运行态同步存在异常：{}",
            errors.join("；")
        ))
    }
}

async fn apply_runtime_sync(
    sync_guard: &ConfigSyncCoordinator,
    revision: u64,
    config: &AppConfig,
    overlay: &OverlayManager,
    coordinator: &SourceCoordinator,
    runtime: Option<Arc<Ts6Runtime>>,
    bridge: Option<Arc<crate::config::bridge::BridgeRuntime>>,
) -> Result<(), String> {
    sync_guard
        .sync_revision(revision, || {
            apply_runtime_sync_steps(
                config,
                |voice| overlay.sync_config_geometry(voice),
                |mode, preferred| {
                    coordinator
                        .apply_voice_config(
                            mode,
                            preferred,
                            voice_collection_layout(&config.overlays.voice),
                        )
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                },
                |port| async move {
                    let mut errors = Vec::new();
                    if let Some(runtime) = runtime {
                        if let Err(error) = runtime
                            .configure(port, config.data_source.mode.connects_ts6())
                            .await
                        {
                            errors.push(error.to_string());
                        }
                    }
                    if let Some(bridge) = bridge {
                        if let Err(error) = bridge.sync_mode(config).await {
                            let _ = coordinator.update_ts3_status(crate::domain::Ts3Status {
                                port: Some(config.data_source.ts3_bridge_port),
                                last_error: Some(error.to_string()),
                                ..Default::default()
                            });
                            errors.push(error.to_string());
                        }
                    }
                    if !errors.is_empty() {
                        return Err(errors.join("；"));
                    }
                    Ok(())
                },
            )
        })
        .await
        .map(|_| ())
}

#[tauri::command]
pub async fn update_config(
    window: WebviewWindow,
    store: State<'_, ConfigState>,
    sync_guard: State<'_, ConfigSyncCoordinator>,
    overlay: State<'_, OverlayManager>,
    coordinator: State<'_, Arc<SourceCoordinator>>,
    runtime: State<'_, Ts6RuntimeState>,
    config: Value,
) -> Result<(), String> {
    require_full_config_access(window.label())?;
    let mut config = AppConfig::from_wire(config)
        .map_err(|error| crate::errors::report_error("配置字段无效", error))?;
    let (committed, revision) = if !config.overlays.lyrics.enabled
        || !config.overlays.lyrics.visible
    {
        crate::overlay::lyrics::commit_before_hiding(window.app_handle(), move |store, flushed| {
            if flushed {
                let saved = store
                    .get()
                    .map_err(|error| error.to_string())?
                    .overlays
                    .lyrics;
                config.overlays.lyrics.x = saved.x;
                config.overlays.lyrics.y = saved.y;
                config.overlays.lyrics.monitor_id = saved.monitor_id;
            }
            store.update(config).map_err(|error| error.to_string())
        })
        .await?
    } else {
        available(&store)?
            .update(config)
            .map_err(|error| crate::errors::report_error("保存配置失败", error))?
    };
    window
        .state::<Arc<crate::sources::lyrics::LyricsRuntime>>()
        .sync_config(revision, &committed.overlays.lyrics);
    crate::overlay::lyrics::schedule_config(window.app_handle());
    apply_runtime_sync(
        &sync_guard,
        revision,
        &committed,
        &overlay,
        &coordinator,
        runtime.as_ref().cloned(),
        window
            .state::<Option<Arc<crate::config::bridge::BridgeRuntime>>>()
            .as_ref()
            .cloned(),
    )
    .await
}

#[tauri::command]
pub async fn patch_config(
    window: WebviewWindow,
    store: State<'_, ConfigState>,
    sync_guard: State<'_, ConfigSyncCoordinator>,
    overlay: State<'_, OverlayManager>,
    coordinator: State<'_, Arc<SourceCoordinator>>,
    runtime: State<'_, Ts6RuntimeState>,
    patch: Value,
) -> Result<AppConfig, String> {
    require_full_config_access(window.label())?;
    let patch = AppConfigPatch::from_wire(patch)
        .map_err(|error| crate::errors::report_error("配置补丁无效", error))?;
    let (merged, revision) = if patch
        .overlays
        .as_ref()
        .and_then(|overlays| overlays.lyrics.as_ref())
        .is_some_and(|lyrics| lyrics.disables_window())
    {
        crate::overlay::lyrics::commit_before_hiding(window.app_handle(), move |store, _| {
            store.apply_patch(patch).map_err(|error| error.to_string())
        })
        .await?
    } else {
        available(&store)?
            .apply_patch(patch)
            .map_err(|error| crate::errors::report_error("保存配置失败", error))?
    };
    window
        .state::<Arc<crate::sources::lyrics::LyricsRuntime>>()
        .sync_config(revision, &merged.overlays.lyrics);
    crate::overlay::lyrics::schedule_config(window.app_handle());
    apply_runtime_sync(
        &sync_guard,
        revision,
        &merged,
        &overlay,
        &coordinator,
        runtime.as_ref().cloned(),
        window
            .state::<Option<Arc<crate::config::bridge::BridgeRuntime>>>()
            .as_ref()
            .cloned(),
    )
    .await?;
    Ok(merged)
}

#[tauri::command]
pub fn submit_exit_config(window: WebviewWindow, patch: Option<Value>) -> Result<(), String> {
    require_full_config_access(window.label())?;
    let patch = patch
        .map(AppConfigPatch::from_wire)
        .transpose()
        .map_err(|error| crate::errors::report_error("退出配置无效", error))?;
    crate::accept_exit_config(window.app_handle(), patch)
}

#[tauri::command]
pub fn save_voice_overlay_position(
    window: WebviewWindow,
    store: State<'_, ConfigState>,
    position: Value,
) -> Result<(), String> {
    ConfigAccess::VoicePosition.require(window.label())?;
    if !position.is_object() {
        return Err(ConfigError::InvalidStructure.to_string());
    }
    let position =
        serde_json::from_value(position).map_err(|_| ConfigError::InvalidStructure.to_string())?;
    available(&store)?
        .save_voice_position(position)
        .map_err(|error| crate::errors::report_error("保存悬浮窗位置失败", error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_auth::{MAIN, OVERLAY_VOICE};

    #[test]
    fn full_config_is_main_only_and_voice_position_accepts_both_windows() {
        assert_eq!(ConfigAccess::Full.require(MAIN), Ok(()));
        assert_eq!(
            ConfigAccess::Full.require(OVERLAY_VOICE),
            Err(WindowAccessDenied)
        );
        assert_eq!(ConfigAccess::VoicePosition.require(MAIN), Ok(()));
        assert_eq!(ConfigAccess::VoicePosition.require(OVERLAY_VOICE), Ok(()));
        for access in [ConfigAccess::Full, ConfigAccess::VoicePosition] {
            for label in ["overlay-lyrics", "Main", "main-preview", ""] {
                assert_eq!(access.require(label), Err(WindowAccessDenied));
            }
        }
    }

    #[test]
    fn patch_config_is_main_only_and_rejects_overlay_voice() {
        assert_eq!(require_full_config_access(MAIN), Ok(()));
        for label in [OVERLAY_VOICE, "overlay-lyrics", "", "Main", "main-preview"] {
            assert_eq!(require_full_config_access(label), Err(WindowAccessDenied));
        }
    }

    #[test]
    fn future_version_config_state_rejects_all_config_access_before_writes() {
        let store: ConfigState = Err(ConfigError::FutureVersion);
        let error = available(&store)
            .err()
            .expect("FutureVersion 状态下配置访问必须失败，禁止写入或重建配置");
        assert!(error.contains("较新版本"), "error={error}");
    }

    #[tokio::test]
    async fn p106_stale_revision_never_overwrites_newer_runtime_sync() {
        use std::sync::Mutex;

        let sync_guard = Arc::new(ConfigSyncCoordinator::new());
        let applied_modes = Arc::new(Mutex::new(
            Vec::<(DataSourceMode, PreferredSource, u16)>::new(),
        ));

        let mut old_config = AppConfig::default();
        old_config.data_source.mode = crate::config::AppConfig::default().data_source.mode;
        old_config.data_source.ts6_port = 5901;

        let mut newer_config = AppConfig::default();
        newer_config.data_source.ts6_port = 5902;
        newer_config.data_source.default_preferred = ConfigPreferred::Ts3;

        // 新版本（revision = 2）先到达运行态同步并生效。
        let applied_new = sync_guard
            .sync_revision(2, || {
                let applied_modes = Arc::clone(&applied_modes);
                async move {
                    apply_runtime_sync_steps(
                        &newer_config,
                        |_| async { Ok(()) },
                        |mode, preferred| {
                            applied_modes.lock().unwrap().push((
                                mode,
                                preferred,
                                newer_config.data_source.ts6_port,
                            ));
                            Ok(())
                        },
                        |_| async { Ok(()) },
                    )
                    .await
                }
            })
            .await
            .unwrap();
        assert!(applied_new);

        // 并发交错的旧版本（revision = 1）晚到时必须被拒绝，绝不覆盖 revision = 2 的运行态。
        let applied_old = sync_guard
            .sync_revision(1, || {
                let applied_modes = Arc::clone(&applied_modes);
                async move {
                    apply_runtime_sync_steps(
                        &old_config,
                        |_| async { Ok(()) },
                        |mode, preferred| {
                            applied_modes.lock().unwrap().push((
                                mode,
                                preferred,
                                old_config.data_source.ts6_port,
                            ));
                            Ok(())
                        },
                        |_| async { Ok(()) },
                    )
                    .await
                }
            })
            .await
            .unwrap();
        assert!(!applied_old);

        let recorded = applied_modes.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec![(DataSourceMode::Auto, PreferredSource::Ts3, 5902)]
        );
    }

    #[tokio::test]
    async fn p106_runtime_sync_aggregates_all_subsystem_errors_without_short_circuiting() {
        use std::sync::Mutex;

        let mut config = AppConfig::default();
        config.data_source.ts6_port = 6100;
        let mut coordinator_called = false;
        let ts6_port_seen = Arc::new(Mutex::new(None::<u16>));
        let port_sink = Arc::clone(&ts6_port_seen);

        let result = apply_runtime_sync_steps(
            &config,
            |_| async { Err("悬浮窗句柄暂不可用".into()) },
            |_mode, _preferred| {
                coordinator_called = true;
                Ok(())
            },
            |port| {
                let port_sink = Arc::clone(&port_sink);
                async move {
                    *port_sink.lock().unwrap() = Some(port);
                    Err("TS6 运行时适配器已停止".into())
                }
            },
        )
        .await;

        assert!(
            coordinator_called,
            "Overlay 失败不得跳过 SourceCoordinator 同步"
        );
        assert_eq!(
            *ts6_port_seen.lock().unwrap(),
            Some(6100),
            "Overlay 失败不得跳过 Ts6Runtime 端口同步"
        );
        let error = result.unwrap_err();
        assert!(error.contains("同步悬浮窗状态失败"), "error={error}");
        assert!(error.contains("同步客户端连接失败"), "error={error}");
    }
}
