use std::{collections::BTreeMap, fmt, str::FromStr};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_SHIFT, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_HOME, VK_INSERT,
    VK_LEFT, VK_NEXT, VK_OEM_1, VK_OEM_2, VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7,
    VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD, VK_OEM_PLUS, VK_PRIOR, VK_RETURN, VK_RIGHT,
    VK_SPACE, VK_TAB, VK_UP,
};

use crate::config::{ControlMode, SystemConfig};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Hotkey {
    pub modifiers: u32,
    pub key: u16,
}

const NAMED_KEYS: &[(&str, u16)] = &[
    ("Backspace", VK_BACK),
    ("Delete", VK_DELETE),
    ("Down", VK_DOWN),
    ("End", VK_END),
    ("Enter", VK_RETURN),
    ("Home", VK_HOME),
    ("Insert", VK_INSERT),
    ("Left", VK_LEFT),
    ("PageDown", VK_NEXT),
    ("PageUp", VK_PRIOR),
    ("Right", VK_RIGHT),
    ("Space", VK_SPACE),
    ("Tab", VK_TAB),
    ("Up", VK_UP),
    ("[", VK_OEM_4),
    ("]", VK_OEM_6),
    ("-", VK_OEM_MINUS),
    ("=", VK_OEM_PLUS),
    ("`", VK_OEM_3),
    ("\\", VK_OEM_5),
    (";", VK_OEM_1),
    ("'", VK_OEM_7),
    (",", VK_OEM_COMMA),
    (".", VK_OEM_PERIOD),
    ("/", VK_OEM_2),
];
const INVALID: &str = "请输入 Ctrl、Alt 或 Shift 加一个有效主键的组合";
const NUMPAD_UNSUPPORTED: &str = "暂不支持小键盘按键，请使用主键盘区按键";

impl FromStr for Hotkey {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let mut parts = value
            .split('+')
            .map(|part| part.trim().to_ascii_uppercase());
        let key = parts.next_back().ok_or(INVALID)?;
        if key.starts_with("NUMPAD") {
            return Err(NUMPAD_UNSUPPORTED);
        }
        let mut modifiers = 0;
        for part in parts {
            let modifier = match part.as_str() {
                "CTRL" => MOD_CONTROL,
                "ALT" => MOD_ALT,
                "SHIFT" => MOD_SHIFT,
                _ => return Err(INVALID),
            };
            if modifiers & modifier != 0 {
                return Err(INVALID);
            }
            modifiers |= modifier;
        }
        if modifiers == 0 {
            return Err(INVALID);
        }
        let key = match key.as_bytes() {
            [key @ (b'A'..=b'Z' | b'0'..=b'9')] => u16::from(*key),
            _ => {
                if let Some((_, code)) = NAMED_KEYS
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(&key))
                {
                    *code
                } else {
                    let number = key
                        .strip_prefix('F')
                        .and_then(|number| number.parse::<u16>().ok())
                        .filter(|&number| (1..=24).contains(&number) && number != 12)
                        .filter(|number| key.len() == if *number < 10 { 2 } else { 3 })
                        .ok_or(INVALID)?;
                    0x6F + number
                }
            }
        };
        Ok(Self { modifiers, key })
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (modifier, name) in [
            (MOD_CONTROL, "Ctrl"),
            (MOD_ALT, "Alt"),
            (MOD_SHIFT, "Shift"),
        ] {
            if self.modifiers & modifier != 0 {
                write!(formatter, "{name}+")?;
            }
        }
        if let Some((name, _)) = NAMED_KEYS.iter().find(|(_, code)| *code == self.key) {
            formatter.write_str(name)
        } else if (0x70..=0x87).contains(&self.key) {
            write!(formatter, "F{}", self.key - 0x6F)
        } else {
            write!(formatter, "{}", char::from(self.key as u8))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    ToggleLock,
    ToggleVisibility,
    LyricsLock,
    LyricsVisibility,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Bindings([Option<Hotkey>; 4]);

impl Bindings {
    pub(super) fn parse(config: &SystemConfig, mode: ControlMode) -> Result<Self, String> {
        let parse = |name, value: Option<&str>| {
            value
                .map(str::parse::<Hotkey>)
                .transpose()
                .map_err(|error| format!("{name}：{error}"))
        };
        let lock = parse("切换锁定／编辑", config.toggle_lock_hotkey.as_deref())?;
        let visible = parse("切换显示／隐藏", config.toggle_visibility_hotkey.as_deref())?;
        let lyrics_lock = parse("歌词位置锁定", config.toggle_lyrics_lock_hotkey.as_deref())?;
        let lyrics_visible = parse(
            "歌词显示",
            config.toggle_lyrics_visibility_hotkey.as_deref(),
        )?;
        let mut keys = [lock, visible, lyrics_lock, lyrics_visible];
        for (i, key) in keys.iter().enumerate() {
            if key.is_some() && keys[..i].contains(key) {
                return Err("两个动作不能使用同一个快捷键".to_owned());
            }
        }
        if !config.hotkey_enabled {
            return Ok(Self::default());
        }
        if mode != ControlMode::Independent {
            keys[2] = None;
        }
        if mode == ControlMode::VoiceOnly {
            keys[3] = None;
        }
        Ok(Self(keys))
    }

    fn keys(self) -> impl Iterator<Item = Hotkey> {
        self.0.into_iter().flatten()
    }
}

pub(super) trait HotkeyBackend {
    fn register(&mut self, id: i32, hotkey: Hotkey) -> Result<(), String>;
    fn unregister(&mut self, id: i32) -> Result<(), String>;
}

pub(super) struct Hotkeys<B> {
    backend: B,
    registered: BTreeMap<Hotkey, i32>,
    active: Bindings,
    recovery_error: Option<String>,
    next_id: i32,
}

impl<B: HotkeyBackend> Hotkeys<B> {
    pub(super) fn new(backend: B) -> Self {
        Self {
            backend,
            registered: BTreeMap::new(),
            active: Bindings::default(),
            recovery_error: None,
            next_id: 1,
        }
    }

    pub(super) fn recovery_error(&self) -> Option<&str> {
        self.recovery_error.as_deref()
    }

    pub(super) fn show_active_bindings(&self, config: &mut SystemConfig) {
        let [lock, visibility, lyrics_lock, lyrics_visibility] = self.active.0;
        config.hotkey_enabled = self.active.keys().next().is_some();
        config.toggle_lock_hotkey = lock.map(|key| key.to_string());
        config.toggle_visibility_hotkey = visibility.map(|key| key.to_string());
        config.toggle_lyrics_lock_hotkey = lyrics_lock.map(|key| key.to_string());
        config.toggle_lyrics_visibility_hotkey = lyrics_visibility.map(|key| key.to_string());
    }

    pub(super) fn action(&self, id: i32) -> Option<(Action, Hotkey)> {
        [
            Action::ToggleLock,
            Action::ToggleVisibility,
            Action::LyricsLock,
            Action::LyricsVisibility,
        ]
        .into_iter()
        .zip(self.active.0)
        .find_map(|(action, key)| {
            key.filter(|key| self.registered.get(key) == Some(&id))
                .map(|key| (action, key))
        })
    }

    fn register(&mut self, key: Hotkey) -> Result<(), String> {
        if !self.registered.contains_key(&key) {
            let id = loop {
                let id = self.next_id;
                self.next_id = if id == 0xBFFF { 1 } else { id + 1 };
                if !self.registered.values().any(|&used| used == id) {
                    break id;
                }
            };
            self.backend.register(id, key)?;
            self.registered.insert(key, id);
        }
        Ok(())
    }

    fn remove_unused(&mut self, bindings: Bindings) -> Result<(), String> {
        let mut result = Ok(());
        self.registered.retain(|&key, &mut id| {
            if bindings.keys().any(|wanted| wanted == key) {
                return true;
            }
            match self.backend.unregister(id) {
                Ok(()) => false,
                Err(error) => {
                    result = Err(error);
                    true
                }
            }
        });
        result
    }

    // 启动和切换模式时配置已生效。逐项恢复，单个冲突不能停用其余动作。
    pub(super) fn reconcile(&mut self, wanted: Bindings) -> Result<(), String> {
        let mut errors = Vec::new();
        self.active = Bindings(wanted.0.map(|key| {
            key.filter(|&key| {
                if let Err(error) = self.register(key) {
                    errors.push(error);
                    false
                } else {
                    true
                }
            })
        }));
        if let Err(error) = self.remove_unused(self.active) {
            errors.push(error);
        }
        self.recovery_error = None;
        if errors.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "部分全局快捷键未生效，请在「通用与系统」中重新设置。{}",
                errors.join("；")
            ))
        }
    }

    pub(super) fn edit(
        &mut self,
        previous: Bindings,
        wanted: Bindings,
        save: impl FnOnce() -> Result<(), String>,
        restore: impl FnOnce() -> Result<(), String>,
    ) -> Result<Option<String>, String> {
        // Previously unavailable shortcuts are retried only after the edit commits.
        let mut required = wanted;
        for ((candidate, prior), active) in required.0.iter_mut().zip(previous.0).zip(self.active.0)
        {
            if *candidate == prior && active.is_none() {
                *candidate = None;
            }
        }
        self.replace(required, save, restore)?;
        Ok(if required == wanted {
            None
        } else {
            self.reconcile(wanted).err()
        })
    }

    pub(super) fn replace(
        &mut self,
        next: Bindings,
        save: impl FnOnce() -> Result<(), String>,
        restore_config: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let original = self.active;
        // Old combinations remain reserved through both conflict checks and persistence.
        let result = next
            .keys()
            .try_for_each(|key| self.register(key))
            .and_then(|()| save());
        if let Err(error) = result {
            return Err(match self.remove_unused(original) {
                Ok(()) => error,
                Err(cleanup) => {
                    let error = format!("{error}；释放新增快捷键失败：{cleanup}");
                    self.record_recovery_error(&error);
                    error
                }
            });
        }
        if let Err(mut error) = self.remove_unused(next) {
            let mut degraded = false;
            let persisted = match restore_config() {
                Ok(()) => {
                    for key in original.keys() {
                        if let Err(rollback) = self.register(key) {
                            error.push_str(&format!("；恢复原有快捷键失败：{rollback}"));
                            degraded = true;
                        }
                    }
                    original
                }
                Err(rollback) => {
                    error.push_str(&format!("；恢复快捷键配置失败：{rollback}"));
                    degraded = true;
                    next
                }
            };
            if let Err(cleanup) = self.remove_unused(persisted) {
                error.push_str(&format!("；释放多余快捷键失败：{cleanup}"));
                degraded = true;
            }
            self.active = Bindings(
                persisted
                    .0
                    .map(|key| key.filter(|key| self.registered.contains_key(key))),
            );
            if degraded {
                self.record_recovery_error(&error);
            }
            return Err(error);
        }
        self.active = next;
        self.recovery_error = None;
        Ok(())
    }

    fn record_recovery_error(&mut self, error: &str) {
        self.recovery_error = Some(format!(
            "快捷键未能完整恢复，当前显示实际生效的组合。{error}"
        ));
    }

    pub(super) fn shutdown(&mut self) -> Result<(), String> {
        self.active = Bindings::default();
        self.remove_unused(self.active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeOs {
        occupied: Option<Hotkey>,
        active: BTreeMap<i32, Hotkey>,
        registrations: usize,
        fail_unregister: Option<i32>,
    }

    impl HotkeyBackend for FakeOs {
        fn register(&mut self, id: i32, hotkey: Hotkey) -> Result<(), String> {
            self.registrations += 1;
            if self.occupied == Some(hotkey) || self.active.values().any(|key| *key == hotkey) {
                return Err(format!("快捷键 {hotkey} 已被占用"));
            }
            assert!(self.active.insert(id, hotkey).is_none());
            Ok(())
        }

        fn unregister(&mut self, id: i32) -> Result<(), String> {
            if self.fail_unregister == Some(id) {
                return Err("无法注销快捷键".into());
            }
            assert!(self.active.remove(&id).is_some());
            Ok(())
        }
    }

    fn key(value: &str) -> Hotkey {
        value.parse().unwrap()
    }

    #[test]
    fn rejects_numpad_bindings_and_preserves_main_keyboard_digits() {
        assert_eq!(key("Ctrl+1").key, u16::from(b'1'));
        for value in ["Ctrl+Numpad1", "Shift+numpad0", "Alt+NumpadEnter"] {
            assert_eq!(value.parse::<Hotkey>(), Err(NUMPAD_UNSUPPORTED), "{value}");
        }
    }

    #[test]
    fn main_keyboard_punctuation_round_trips_with_native_virtual_keys() {
        for &(symbol, virtual_key) in &NAMED_KEYS[14..] {
            let shortcut = format!("Alt+{symbol}");
            let hotkey = key(&shortcut);
            assert_eq!(hotkey.key, virtual_key);
            assert_eq!(hotkey.modifiers, MOD_ALT);
            assert_eq!(hotkey.to_string(), shortcut);
        }
        assert_eq!(key("Ctrl+1").key, 0x31);
        assert_eq!(key("Alt+[").key, VK_OEM_4);
    }

    #[test]
    fn normalizes_and_validates_combinations() {
        assert_eq!(key(" shift + Ctrl + a ").to_string(), "Ctrl+Shift+A");
        assert_eq!(key("Alt+PageDown").to_string(), "Alt+PageDown");
        assert_eq!(key("Ctrl+F24").to_string(), "Ctrl+F24");
        for value in [
            "",
            "A",
            "Ctrl",
            "Ctrl++A",
            "Ctrl+Ctrl+A",
            "Win+A",
            "Alt+F12",
            "Alt+F25",
            "Alt+F01",
            "Ctrl+Escape",
            "Ctrl+ß",
            "Ctrl+A+K",
        ] {
            assert!(value.parse::<Hotkey>().is_err(), "{value}");
        }
    }

    #[test]
    fn rejects_duplicate_combinations_even_while_disabled() {
        let mut config = crate::config::AppConfig::default().system;
        config.toggle_lock_hotkey = Some("Ctrl+Alt+K".into());
        config.toggle_visibility_hotkey = Some("alt+ctrl+k".into());
        assert_eq!(
            Bindings::parse(&config, ControlMode::VoiceOnly),
            Err("两个动作不能使用同一个快捷键".to_owned())
        );
    }

    #[test]
    fn mode_changes_release_and_restore_each_lyrics_binding_without_losing_voice() {
        let mut config = crate::config::AppConfig::default().system;
        config.hotkey_enabled = true;
        config.toggle_lock_hotkey = Some("Ctrl+A".into());
        config.toggle_visibility_hotkey = Some("Ctrl+B".into());
        config.toggle_lyrics_lock_hotkey = Some("Ctrl+C".into());
        config.toggle_lyrics_visibility_hotkey = Some("Ctrl+D".into());
        let bindings = |mode| Bindings::parse(&config, mode).unwrap();
        let mut h = Hotkeys::new(FakeOs::default());
        h.reconcile(bindings(ControlMode::Independent)).unwrap();
        assert_eq!(h.action(3), Some((Action::LyricsLock, key("Ctrl+C"))));
        assert_eq!(h.action(4), Some((Action::LyricsVisibility, key("Ctrl+D"))));
        h.reconcile(bindings(ControlMode::Linked)).unwrap();
        assert_eq!(h.action(3), None);
        assert_eq!(h.backend.active.len(), 3);
        h.reconcile(bindings(ControlMode::VoiceOnly)).unwrap();
        assert_eq!(h.backend.active.len(), 2);
        h.backend.occupied = Some(key("Ctrl+C"));
        assert!(h.reconcile(bindings(ControlMode::Independent)).is_err());
        assert_eq!(h.backend.active.len(), 3);
        assert_eq!(h.action(1), Some((Action::ToggleLock, key("Ctrl+A"))));
        h.backend.occupied = None;
        h.reconcile(bindings(ControlMode::Independent)).unwrap();
        assert_eq!(h.backend.active.len(), 4);
        config.toggle_lyrics_visibility_hotkey = Some("ctrl+a".into());
        assert!(Bindings::parse(&config, ControlMode::VoiceOnly).is_err());
    }

    #[test]
    fn restored_conflict_does_not_block_editing_an_unrelated_shortcut() {
        let blocked = key("Ctrl+L");
        let mut h = Hotkeys::new(FakeOs {
            occupied: Some(blocked),
            ..Default::default()
        });
        let old = Bindings([Some(key("Ctrl+A")), None, Some(blocked), None]);
        assert!(h.reconcile(old).is_err());
        let next = Bindings([Some(key("Ctrl+B")), None, Some(blocked), None]);
        assert!(h.edit(old, next, || Ok(()), || Ok(())).unwrap().is_some());
        assert_eq!(h.active, Bindings([Some(key("Ctrl+B")), None, None, None]));
        assert_eq!(h.backend.active.len(), 1);
        h.backend.occupied = None;
        h.reconcile(next).unwrap();
        assert_eq!(h.active, next);
    }

    #[test]
    fn multiple_restored_conflicts_can_be_cleared_one_at_a_time() {
        let mut h = Hotkeys::new(FakeOs::default());
        // Negative IDs represent registrations owned by another application.
        h.backend.active.insert(-1, key("Ctrl+A"));
        h.backend.active.insert(-2, key("Ctrl+L"));
        let old = Bindings([Some(key("Ctrl+A")), None, Some(key("Ctrl+L")), None]);
        assert!(h.reconcile(old).is_err());
        let remaining = Bindings([None, None, Some(key("Ctrl+L")), None]);
        assert!(h
            .edit(old, remaining, || Ok(()), || Ok(()))
            .unwrap()
            .is_some());
        assert!(h
            .edit(
                remaining,
                old,
                || panic!("must reject before saving"),
                || Ok(())
            )
            .is_err());
        assert!(h
            .edit(remaining, Bindings::default(), || Ok(()), || Ok(()))
            .unwrap()
            .is_none());
        assert_eq!(h.active, Bindings::default());
        assert_eq!(h.backend.active.len(), 2);
    }

    #[test]
    fn os_conflict_removes_partial_new_registrations_without_touching_the_old_ones() {
        let old = [Some(key("Ctrl+A")), Some(key("Alt+B")), None, None];
        let candidate = [Some(key("Ctrl+C")), Some(key("Alt+D")), None, None];
        let mut hotkeys = Hotkeys::new(FakeOs {
            occupied: candidate[1],
            ..Default::default()
        });
        hotkeys
            .replace(Bindings(old), || Ok(()), || Ok(()))
            .unwrap();
        let previous = hotkeys.backend.active.clone();

        let error = hotkeys
            .replace(
                Bindings(candidate),
                || panic!("冲突时不能保存配置"),
                || Ok(()),
            )
            .unwrap_err();
        assert!(error.contains("Alt+D"));
        assert_eq!(hotkeys.backend.active, previous);
        assert_eq!(
            hotkeys.action(1),
            Some((Action::ToggleLock, old[0].unwrap()))
        );
        assert_eq!(
            hotkeys.action(2),
            Some((Action::ToggleVisibility, old[1].unwrap()))
        );
        assert!(hotkeys.action(3).is_none());
    }

    #[test]
    fn failed_save_restores_previous_registrations_and_actions() {
        let old = Bindings([Some(key("Ctrl+A")), Some(key("Alt+B")), None, None]);
        let mut hotkeys = Hotkeys::new(FakeOs::default());
        hotkeys.replace(old, || Ok(()), || Ok(())).unwrap();
        let original = hotkeys.backend.active.clone();
        let next = Bindings([Some(key("Ctrl+C")), None, None, None]);
        assert_eq!(
            hotkeys.replace(
                next,
                || Err("配置写入失败".into()),
                || panic!("保存失败时无需回写配置")
            ),
            Err("配置写入失败".into())
        );
        assert_eq!(hotkeys.active, old);
        assert_eq!(hotkeys.backend.active, original);
    }

    #[test]
    fn failed_unregistration_rolls_back_saved_config_and_reacquires_released_bindings() {
        let old = Bindings([Some(key("Ctrl+A")), Some(key("Alt+B")), None, None]);
        let next = Bindings([Some(key("Ctrl+C")), None, None, None]);
        let saved = std::cell::Cell::new(old);
        let mut hotkeys = Hotkeys::new(FakeOs::default());
        hotkeys.replace(old, || Ok(()), || Ok(())).unwrap();
        hotkeys.backend.fail_unregister = Some(1);

        assert_eq!(
            hotkeys.replace(
                next,
                || {
                    saved.set(next);
                    Ok(())
                },
                || {
                    saved.set(old);
                    Ok(())
                },
            ),
            Err("无法注销快捷键".into())
        );
        assert_eq!(saved.get(), old);
        assert_eq!(hotkeys.active, old);
        assert!(hotkeys.recovery_error().is_none());
        assert_eq!(hotkeys.backend.active.len(), 2);
        for key in old.keys() {
            let id = hotkeys.registered[&key];
            assert_eq!(hotkeys.backend.active[&id], key);
        }
    }

    #[test]
    fn failed_unregistration_and_reregistration_only_keep_the_surviving_action() {
        let lock = key("Ctrl+A");
        let visibility = key("Alt+B");
        let old = Bindings([Some(lock), Some(visibility), None, None]);
        let saved = std::cell::Cell::new(old);
        let next = Bindings([Some(key("Ctrl+C")), None, None, None]);
        let mut hotkeys = Hotkeys::new(FakeOs::default());
        hotkeys.replace(old, || Ok(()), || Ok(())).unwrap();
        hotkeys.backend.fail_unregister = Some(1);
        hotkeys.backend.occupied = Some(visibility);

        let result = hotkeys.replace(
            next,
            || {
                saved.set(next);
                Ok(())
            },
            || {
                saved.set(old);
                Ok(())
            },
        );
        assert!(result.unwrap_err().contains("恢复原有快捷键失败"));
        assert_eq!(hotkeys.active, Bindings([Some(lock), None, None, None]));
        assert_eq!(hotkeys.backend.active, BTreeMap::from([(1, lock)]));
        assert_eq!(hotkeys.action(1), Some((Action::ToggleLock, lock)));
        assert!(hotkeys.action(2).is_none());
        assert_eq!(saved.get(), old);
        assert!(hotkeys
            .recovery_error()
            .unwrap()
            .contains("恢复原有快捷键失败"));
        let mut displayed = SystemConfig {
            toggle_visibility_hotkey: Some(visibility.to_string()),
            ..crate::config::AppConfig::default().system
        };
        hotkeys.show_active_bindings(&mut displayed);
        assert!(displayed.hotkey_enabled);
        assert_eq!(displayed.toggle_lock_hotkey.as_deref(), Some("Ctrl+A"));
        assert!(displayed.toggle_visibility_hotkey.is_none());
    }

    #[test]
    fn failed_unregistration_and_config_restore_keep_the_committed_candidate_actions() {
        let lock = key("Ctrl+A");
        let replacement = key("Ctrl+C");
        let old = Bindings([Some(lock), Some(key("Alt+B")), None, None]);
        let next = Bindings([Some(replacement), None, None, None]);
        let saved = std::cell::Cell::new(old);
        let mut hotkeys = Hotkeys::new(FakeOs::default());
        hotkeys.replace(old, || Ok(()), || Ok(())).unwrap();
        hotkeys.backend.fail_unregister = Some(1);

        let result = hotkeys.replace(
            next,
            || {
                saved.set(next);
                Ok(())
            },
            || Err("配置写入失败".into()),
        );
        assert!(result.unwrap_err().contains("恢复快捷键配置失败"));
        assert_eq!(saved.get(), next);
        assert_eq!(hotkeys.active, next);
        assert_eq!(
            hotkeys.backend.active,
            BTreeMap::from([(1, lock), (3, replacement)])
        );
        assert!(hotkeys.action(1).is_none());
        assert_eq!(hotkeys.action(3), Some((Action::ToggleLock, replacement)));
        assert!(hotkeys
            .recovery_error()
            .unwrap()
            .contains("恢复快捷键配置失败"));

        hotkeys.backend.fail_unregister = None;
        hotkeys.replace(next, || Ok(()), || Ok(())).unwrap();
        assert!(hotkeys.recovery_error().is_none());
        assert_eq!(hotkeys.backend.active, BTreeMap::from([(3, replacement)]));
    }

    #[test]
    fn reapplies_and_reassigns_bindings_without_registering_twice_and_shutdown_releases_all() {
        let keys = [Some(key("Ctrl+A")), Some(key("Alt+B")), None, None];
        let mut hotkeys = Hotkeys::new(FakeOs::default());
        hotkeys
            .replace(Bindings(keys), || Ok(()), || Ok(()))
            .unwrap();
        hotkeys
            .replace(Bindings(keys), || Ok(()), || Ok(()))
            .unwrap();
        hotkeys
            .replace(
                Bindings([keys[1], keys[0], None, None]),
                || Ok(()),
                || Ok(()),
            )
            .unwrap();
        assert_eq!(hotkeys.backend.registrations, 2);
        assert_eq!(
            hotkeys.action(1),
            Some((Action::ToggleVisibility, keys[0].unwrap()))
        );
        hotkeys.shutdown().unwrap();
        hotkeys.shutdown().unwrap();
        assert!(hotkeys.backend.active.is_empty());
        assert!(hotkeys.action(1).is_none());
        assert!(hotkeys.action(2).is_none());
    }
}
