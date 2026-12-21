use std::sync::Mutex;

use tauri::{
    image::Image,
    menu::{CheckMenuItem, Menu, MenuBuilder, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, Wry,
};

use crate::{
    config::ControlMode,
    domain::{DataSourceKind, SourceStatus},
    instance,
    overlay::OverlayManager,
};

pub const TRAY_ID: &str = "main-tray";
pub const TRAY_MENU_TOGGLE_VISIBLE: &str = "tray-toggle-visible";
const LYRICS_VISIBLE: &str = "tray-lyrics-visible";
const LYRICS_LOCK: &str = "tray-lyrics-lock";
pub const TRAY_MENU_TOGGLE_LOCK: &str = "tray-toggle-lock";
pub const TRAY_MENU_RECOVER_TOPMOST: &str = "tray-recover-topmost";
pub const TRAY_MENU_OPEN_SETTINGS: &str = "tray-open-settings";
pub const TRAY_MENU_QUIT: &str = "tray-quit";

const ICON_EDITING: &[u8] = include_bytes!("../../icons/tray-editing.png");
const ICON_CONNECTED: &[u8] = include_bytes!("../../icons/tray-connected.png");
const ICON_DISCONNECTED: &[u8] = include_bytes!("../../icons/tray-disconnected.png");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayVisualKind {
    Editing,
    Connected,
    Disconnected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayVisualState {
    pub kind: TrayVisualKind,
    pub icon_bytes: &'static [u8],
    pub tooltip: &'static str,
}

/// Priority: editing (amber) > connected (green) > disconnected (gray).
pub fn resolve_tray_visual_state(locked: bool, active_source: DataSourceKind) -> TrayVisualState {
    if !locked {
        return TrayVisualState {
            kind: TrayVisualKind::Editing,
            icon_bytes: ICON_EDITING,
            tooltip: "编辑模式 · 语音悬浮窗已解锁",
        };
    }
    let tooltip = match active_source {
        DataSourceKind::Mock => "已连入 · Mock 预览中",
        DataSourceKind::Ts6 => "已连入 · TS6 官方通道",
        DataSourceKind::Ts3 => "已连入 · TS3 插件通道",
        DataSourceKind::None => {
            return TrayVisualState {
                kind: TrayVisualKind::Disconnected,
                icon_bytes: ICON_DISCONNECTED,
                tooltip: "未连接 · 等待语音数据源",
            };
        }
    };
    TrayVisualState {
        kind: TrayVisualKind::Connected,
        icon_bytes: ICON_CONNECTED,
        tooltip,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayMenuState {
    pub visible_label: &'static str,
    pub visible_checked: bool,
    pub lock_label: &'static str,
    pub lock_checked: bool,
}

pub fn tray_menu_state(user_visible: bool, locked: bool) -> TrayMenuState {
    TrayMenuState {
        visible_label: if user_visible {
            "隐藏语音悬浮窗"
        } else {
            "显示语音悬浮窗"
        },
        visible_checked: user_visible,
        lock_label: if locked {
            "解锁位置"
        } else {
            "锁定位置"
        },
        lock_checked: !locked,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayRuntimeState {
    pub locked: bool,
    pub user_visible: bool,
    pub sources: TraySources,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraySyncPlan {
    pub update_menu: bool,
    pub update_visual: bool,
}

pub fn diff_tray_sync(previous: TrayRuntimeState, next: TrayRuntimeState) -> TraySyncPlan {
    if previous == next {
        return TraySyncPlan {
            update_menu: false,
            update_visual: false,
        };
    }
    let update_menu = tray_menu_state(previous.user_visible, previous.locked)
        != tray_menu_state(next.user_visible, next.locked)
        || previous.sources != next.sources;
    let update_visual =
        previous.sources.visual(previous.locked) != next.sources.visual(next.locked);
    TraySyncPlan {
        update_menu,
        update_visual,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TraySources {
    primary: DataSourceKind,
    mixed: bool,
}

impl From<&SourceStatus> for TraySources {
    fn from(status: &SourceStatus) -> Self {
        Self {
            primary: status.active_sources.first().copied().unwrap_or_default(),
            mixed: status.active_sources.contains(&DataSourceKind::Ts6)
                && status.active_sources.contains(&DataSourceKind::Ts3),
        }
    }
}

impl TraySources {
    fn label(self) -> &'static str {
        if self.mixed {
            return "TS6 + TS3";
        }
        match self.primary {
            DataSourceKind::Ts6 => "TS6",
            DataSourceKind::Ts3 => "TS3",
            DataSourceKind::Mock => "Mock 预览",
            DataSourceKind::None => "无活动来源",
        }
    }

    fn visual(self, locked: bool) -> TrayVisualState {
        let mut visual = resolve_tray_visual_state(locked, self.primary);
        if self.mixed {
            visual.tooltip = if locked {
                "已连入 · TS6 + TS3"
            } else {
                "编辑模式 · TS6 + TS3"
            };
        }
        visual
    }
}

fn lock_label(mode: ControlMode, locked: bool) -> &'static str {
    match (mode, locked) {
        (ControlMode::VoiceOnly, _) => tray_menu_state(true, locked).lock_label,
        (ControlMode::Linked, true) => "解锁全部悬浮窗位置",
        (ControlMode::Linked, false) => "锁定全部悬浮窗位置",
        (ControlMode::Independent, true) => "解锁语音位置",
        (ControlMode::Independent, false) => "锁定语音位置",
    }
}

pub struct TrayController {
    menu: Menu<Wry>,
    lyrics_visible: CheckMenuItem<Wry>,
    lyrics_lock: CheckMenuItem<Wry>,
    mode: Mutex<ControlMode>,
    tray: TrayIcon<Wry>,
    source_item: MenuItem<Wry>,
    visible_item: CheckMenuItem<Wry>,
    lock_item: CheckMenuItem<Wry>,
    runtime: Mutex<TrayRuntimeState>,
}

impl TrayController {
    pub fn new(
        app: &AppHandle,
        locked: bool,
        user_visible: bool,
        sources: TraySources,
    ) -> tauri::Result<Self> {
        let menu_state = tray_menu_state(user_visible, locked);
        let visual = sources.visual(locked);
        let source_item =
            MenuItem::with_id(app, "tray-source", sources.label(), false, None::<&str>)?;
        let visible_item = CheckMenuItem::with_id(
            app,
            TRAY_MENU_TOGGLE_VISIBLE,
            menu_state.visible_label,
            true,
            menu_state.visible_checked,
            None::<&str>,
        )?;
        let lock_item = CheckMenuItem::with_id(
            app,
            TRAY_MENU_TOGGLE_LOCK,
            menu_state.lock_label,
            true,
            menu_state.lock_checked,
            None::<&str>,
        )?;
        let lyrics_visible = CheckMenuItem::with_id(
            app,
            LYRICS_VISIBLE,
            "显示歌词悬浮窗",
            true,
            false,
            None::<&str>,
        )?;
        let lyrics_lock =
            CheckMenuItem::with_id(app, LYRICS_LOCK, "解锁歌词位置", true, false, None::<&str>)?;
        let recover_item = MenuItem::with_id(
            app,
            TRAY_MENU_RECOVER_TOPMOST,
            "恢复悬浮窗置顶",
            true,
            None::<&str>,
        )?;
        let open_item =
            MenuItem::with_id(app, TRAY_MENU_OPEN_SETTINGS, "打开设置", true, None::<&str>)?;
        let quit_item = MenuItem::with_id(app, TRAY_MENU_QUIT, "退出程序", true, None::<&str>)?;
        let menu = MenuBuilder::new(app)
            .item(&source_item)
            .item(&visible_item)
            .item(&lock_item)
            .item(&recover_item)
            .separator()
            .item(&open_item)
            .item(&quit_item)
            .build()?;

        let tray = TrayIconBuilder::with_id(TRAY_ID)
            .icon(Image::from_bytes(visual.icon_bytes)?)
            .tooltip(visual.tooltip)
            .menu(&menu)
            .show_menu_on_left_click(false)
            .on_tray_icon_event(|tray, event| {
                let activate = matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    }
                );
                if activate {
                    instance::activate_existing_main(tray.app_handle());
                }
            })
            .on_menu_event(|app, event| {
                let id: &str = event.id().as_ref();
                handle_menu_event(app, id);
            })
            .build(app)?;

        Ok(Self {
            menu,
            lyrics_visible,
            lyrics_lock,
            mode: Mutex::default(),
            tray,
            source_item,
            visible_item,
            lock_item,
            runtime: Mutex::new(TrayRuntimeState {
                locked,
                user_visible,
                sources,
            }),
        })
    }

    fn mode(&self) -> ControlMode {
        *self
            .mode
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn sync_lyrics(
        &self,
        mode: ControlMode,
        visible: bool,
        locked: bool,
    ) -> tauri::Result<()> {
        if mode != self.mode() {
            let enabled = mode != ControlMode::VoiceOnly;
            let independent = mode == ControlMode::Independent;
            for (item, show, index) in [
                (&self.lyrics_visible, enabled, 2),
                (&self.lyrics_lock, independent, 4),
            ] {
                match (self.menu.get(item.id()).is_some(), show) {
                    (false, true) => self.menu.insert(item, index)?,
                    (true, false) => self.menu.remove(item)?,
                    _ => {}
                }
            }
            self.lock_item
                .set_text(lock_label(mode, self.current().locked))?;
            *self
                .mode
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = mode;
        }
        if mode != ControlMode::VoiceOnly {
            self.lyrics_visible.set_text(if visible {
                "隐藏歌词悬浮窗"
            } else {
                "显示歌词悬浮窗"
            })?;
            self.lyrics_visible.set_checked(visible)?;
        }
        if mode == ControlMode::Independent {
            self.lyrics_lock.set_text(if locked {
                "解锁歌词位置"
            } else {
                "锁定歌词位置"
            })?;
            self.lyrics_lock.set_checked(!locked)?;
        }
        Ok(())
    }

    pub fn current(&self) -> TrayRuntimeState {
        self.runtime.lock().map_or(
            TrayRuntimeState {
                locked: true,
                user_visible: true,
                sources: TraySources::default(),
            },
            |guard| *guard,
        )
    }

    pub fn sync(&self, locked: bool, user_visible: bool, sources: TraySources) {
        self.sync_with(|state| {
            state.locked = locked;
            state.user_visible = user_visible;
            state.sources = sources;
        });
    }

    /// Sync overlay runtime state while keeping the active data source.
    pub fn sync_overlay(&self, locked: bool, user_visible: bool) {
        self.sync_with(|state| {
            state.locked = locked;
            state.user_visible = user_visible;
        });
    }

    /// Sync the active data source while keeping overlay runtime state.
    pub fn sync_active_source(&self, sources: TraySources) {
        self.sync_with(|state| {
            state.sources = sources;
        });
    }

    fn sync_with(&self, mutate: impl FnOnce(&mut TrayRuntimeState)) {
        let (next, plan) = match self.runtime.lock() {
            Ok(mut guard) => {
                let previous = *guard;
                let mut next = previous;
                mutate(&mut next);
                let plan = diff_tray_sync(previous, next);
                if !plan.update_menu && !plan.update_visual {
                    return;
                }
                *guard = next;
                (next, plan)
            }
            Err(_) => return,
        };

        if plan.update_menu {
            let menu = tray_menu_state(next.user_visible, next.locked);
            if let Err(error) = self.source_item.set_text(next.sources.label()) {
                tracing::warn!(%error, "更新托盘来源失败");
            }
            if let Err(error) = self.visible_item.set_text(menu.visible_label) {
                tracing::warn!(%error, "更新托盘显隐菜单文案失败");
            }
            if let Err(error) = self.visible_item.set_checked(menu.visible_checked) {
                tracing::warn!(%error, "更新托盘显隐菜单勾选失败");
            }
            if let Err(error) = self
                .lock_item
                .set_text(lock_label(self.mode(), next.locked))
            {
                tracing::warn!(%error, "更新托盘锁定菜单文案失败");
            }
            if let Err(error) = self.lock_item.set_checked(menu.lock_checked) {
                tracing::warn!(%error, "更新托盘锁定菜单勾选失败");
            }
        }
        if plan.update_visual {
            let visual = next.sources.visual(next.locked);
            match Image::from_bytes(visual.icon_bytes) {
                Ok(image) => {
                    if let Err(error) = self.tray.set_icon(Some(image)) {
                        tracing::warn!(%error, "更新托盘状态图标失败");
                    }
                }
                Err(error) => tracing::warn!(%error, "解码托盘状态图标失败"),
            }
            if let Err(error) = self.tray.set_tooltip(Some(visual.tooltip)) {
                tracing::warn!(%error, "更新托盘提示文案失败");
            }
        }
    }
}

fn handle_menu_event(app: &AppHandle, id: &str) {
    if crate::is_shutting_down(app) {
        return;
    }
    match id {
        TRAY_MENU_TOGGLE_VISIBLE => {
            if let Err(error) = toggle_overlay_visibility(app) {
                tracing::warn!(%error, "托盘切换语音悬浮窗显隐失败");
            }
        }
        TRAY_MENU_TOGGLE_LOCK => {
            if let Err(error) = toggle_overlay_lock(app) {
                tracing::warn!(%error, "托盘切换语音悬浮窗锁定状态失败");
            }
        }
        LYRICS_VISIBLE | LYRICS_LOCK => {
            let result = if id == LYRICS_VISIBLE {
                crate::overlay::lyrics::toggle_visibility(app)
            } else {
                crate::overlay::lyrics::toggle_independent_lock(app)
            };
            if let Err(error) = result {
                tracing::warn!(%error,"托盘操作歌词悬浮窗失败");
            }
        }
        TRAY_MENU_RECOVER_TOPMOST => {
            if let Err(error) = app.state::<OverlayManager>().recover_topmost() {
                tracing::warn!(%error, "托盘恢复悬浮窗置顶失败");
            }
        }
        TRAY_MENU_OPEN_SETTINGS => instance::activate_existing_main(app),
        TRAY_MENU_QUIT => crate::shutdown_app(app),
        _ => {}
    }
}

pub(crate) fn toggle_overlay_visibility(app: &AppHandle) -> Result<(), String> {
    let overlay = app.state::<OverlayManager>();
    overlay.set_user_visible(!overlay.snapshot()?.voice.user_visible)?;
    Ok(())
}

pub(crate) fn toggle_overlay_lock(app: &AppHandle) -> Result<(), String> {
    let overlay = app.state::<OverlayManager>();
    overlay.set_locked(!overlay.snapshot()?.voice.locked)?;
    Ok(())
}

pub(crate) fn on_main_close(
    minimize_to_tray: bool,
    hide: impl FnOnce() -> tauri::Result<()>,
    exit: impl FnOnce(),
) {
    if minimize_to_tray {
        if let Err(error) = hide() {
            tracing::warn!(%error, "关闭设置窗口时隐藏到托盘失败");
        }
    } else {
        exit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_lock_text_matches_the_control_scope() {
        assert_eq!(lock_label(ControlMode::VoiceOnly, true), "解锁位置");
        assert_eq!(lock_label(ControlMode::Independent, false), "锁定语音位置");
        assert_eq!(lock_label(ControlMode::Linked, true), "解锁全部悬浮窗位置");
    }

    #[test]
    fn closing_to_tray_preserves_the_process_and_disabled_close_runs_shutdown() {
        let hide_calls = std::cell::Cell::new(0);
        let shutdown_calls = std::cell::Cell::new(0);
        on_main_close(
            true,
            || {
                hide_calls.set(hide_calls.get() + 1);
                Ok(())
            },
            || shutdown_calls.set(shutdown_calls.get() + 1),
        );
        assert_eq!((hide_calls.get(), shutdown_calls.get()), (1, 0));
        on_main_close(
            false,
            || {
                hide_calls.set(hide_calls.get() + 1);
                Ok(())
            },
            || shutdown_calls.set(shutdown_calls.get() + 1),
        );
        assert_eq!((hide_calls.get(), shutdown_calls.get()), (1, 1));
    }

    #[test]
    fn editing_state_has_highest_priority_over_connected_sources() {
        for source in [
            DataSourceKind::None,
            DataSourceKind::Mock,
            DataSourceKind::Ts6,
            DataSourceKind::Ts3,
        ] {
            let visual = resolve_tray_visual_state(false, source);
            assert_eq!(visual.kind, TrayVisualKind::Editing);
            assert_eq!(visual.icon_bytes, ICON_EDITING);
            assert!(visual.tooltip.contains("编辑模式"));
        }
    }

    #[test]
    fn locked_connected_source_uses_green_tray_icon() {
        for (source, suffix) in [
            (DataSourceKind::Mock, "Mock 预览中"),
            (DataSourceKind::Ts6, "TS6"),
            (DataSourceKind::Ts3, "TS3"),
        ] {
            let visual = resolve_tray_visual_state(true, source);
            assert_eq!(visual.kind, TrayVisualKind::Connected);
            assert_eq!(visual.icon_bytes, ICON_CONNECTED);
            assert!(visual.tooltip.contains("已连入"));
            assert!(visual.tooltip.contains(suffix));
        }
    }

    #[test]
    fn locked_without_source_falls_back_to_gray_tray_icon() {
        let visual = resolve_tray_visual_state(true, DataSourceKind::None);
        assert_eq!(visual.kind, TrayVisualKind::Disconnected);
        assert_eq!(visual.icon_bytes, ICON_DISCONNECTED);
        assert!(visual.tooltip.contains("未连接"));
    }

    #[test]
    fn menu_labels_and_check_state_follow_runtime_flags() {
        let visible_unlocked = tray_menu_state(true, true);
        assert_eq!(visible_unlocked.visible_label, "隐藏语音悬浮窗");
        assert!(visible_unlocked.visible_checked);
        assert_eq!(visible_unlocked.lock_label, "解锁位置");
        assert!(!visible_unlocked.lock_checked);

        let hidden_locked = tray_menu_state(false, false);
        assert_eq!(hidden_locked.visible_label, "显示语音悬浮窗");
        assert!(!hidden_locked.visible_checked);
        assert_eq!(hidden_locked.lock_label, "锁定位置");
        assert!(hidden_locked.lock_checked);
    }

    #[test]
    fn diff_tray_sync_skips_unchanged_and_isolates_menu_vs_visual_updates() {
        let base = TrayRuntimeState {
            locked: true,
            user_visible: true,
            sources: TraySources::default(),
        };
        assert_eq!(
            diff_tray_sync(base, base),
            TraySyncPlan {
                update_menu: false,
                update_visual: false,
            }
        );

        // Only user_visible toggles -> menu updates, icon/tooltip skipped.
        assert_eq!(
            diff_tray_sync(
                base,
                TrayRuntimeState {
                    user_visible: false,
                    ..base
                }
            ),
            TraySyncPlan {
                update_menu: true,
                update_visual: false,
            }
        );

        // A source change updates the source menu and locked tooltip.
        assert_eq!(
            diff_tray_sync(
                base,
                TrayRuntimeState {
                    sources: TraySources {
                        primary: DataSourceKind::Mock,
                        mixed: false
                    },
                    ..base
                }
            ),
            TraySyncPlan {
                update_menu: true,
                update_visual: true,
            }
        );

        // A single-source change while editing only updates the source menu.
        let editing = TrayRuntimeState {
            locked: false,
            ..base
        };
        assert_eq!(
            diff_tray_sync(
                editing,
                TrayRuntimeState {
                    sources: TraySources {
                        primary: DataSourceKind::Mock,
                        mixed: false
                    },
                    ..editing
                }
            ),
            TraySyncPlan {
                update_menu: true,
                update_visual: false,
            }
        );

        // Lock state toggles -> both menu and visual update.
        assert_eq!(
            diff_tray_sync(base, editing),
            TraySyncPlan {
                update_menu: true,
                update_visual: true,
            }
        );
    }
}
