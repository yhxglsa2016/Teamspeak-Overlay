use std::{ffi::OsStr, os::windows::ffi::OsStrExt};

use windows_sys::{
    core::w,
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ,
            RRF_NOEXPAND, RRF_RT_ANY,
        },
    },
};

pub(crate) const LOGIN_ARGUMENT: &str = "--autostart";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RunValue {
    kind: u32,
    bytes: Vec<u8>,
}

pub(super) trait AutostartBackend {
    fn read(&self) -> Result<Option<RunValue>, String>;
    fn write(&mut self, value: Option<&RunValue>) -> Result<(), String>;
}

pub(super) fn apply(
    backend: &mut impl AutostartBackend,
    desired: Option<RunValue>,
    save: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let previous = backend.read()?;
    if previous == desired {
        return save();
    }
    backend.write(desired.as_ref())?;
    if let Err(error) = save() {
        return Err(match backend.write(previous.as_ref()) {
            Ok(()) => error,
            Err(rollback) => format!("{error}；恢复原有开机启动项失败：{rollback}"),
        });
    }
    Ok(())
}

pub(super) fn desired(enabled: bool) -> Result<Option<RunValue>, String> {
    if !enabled {
        return Ok(None);
    }
    let executable = std::env::current_exe().map_err(|_| "无法定位应用程序，无法设置开机自启")?;
    run_value(executable.as_os_str()).map(Some)
}

fn run_value(executable: &OsStr) -> Result<RunValue, String> {
    let mut command = vec![u16::from(b'"')];
    for code in executable.encode_wide() {
        // A Windows executable path cannot contain a literal double quote or NUL.
        if code == u16::from(b'"') || code == 0 {
            return Err("应用程序路径包含无效字符，无法设置开机自启".into());
        }
        command.push(code);
    }
    command.extend(format!("\" {LOGIN_ARGUMENT}").encode_utf16());
    if command.len() > 260 {
        return Err("应用程序路径过长，无法设置开机自启".into());
    }
    command.push(0);
    Ok(RunValue {
        kind: REG_SZ,
        bytes: command.into_iter().flat_map(u16::to_le_bytes).collect(),
    })
}

const PATH: *const u16 = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: *const u16 = w!("TeamSpeakOverlay");

pub(super) struct WindowsAutostart;

impl AutostartBackend for WindowsAutostart {
    fn read(&self) -> Result<Option<RunValue>, String> {
        let mut bytes = vec![0; 4096];
        let mut size = bytes.len() as u32;
        let mut kind = 0;
        // SAFETY: The key and name are static UTF-16 strings and the output buffer has size bytes.
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                PATH,
                NAME,
                RRF_RT_ANY | RRF_NOEXPAND,
                &mut kind,
                bytes.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match result {
            ERROR_SUCCESS => {
                bytes.truncate(size as usize);
                Ok(Some(RunValue { kind, bytes }))
            }
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
            code => Err(format!("读取开机启动项失败（Windows 错误 {code}）")),
        }
    }

    fn write(&mut self, value: Option<&RunValue>) -> Result<(), String> {
        // SAFETY: The key and name are static UTF-16 strings and any value stays alive for the call.
        let code = unsafe {
            match value {
                Some(value) => RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    PATH,
                    NAME,
                    value.kind,
                    value.bytes.as_ptr().cast(),
                    value.bytes.len() as u32,
                ),
                None => RegDeleteKeyValueW(HKEY_CURRENT_USER, PATH, NAME),
            }
        };
        match code {
            ERROR_SUCCESS => Ok(()),
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND if value.is_none() => Ok(()),
            code => Err(format!("更新开机启动项失败（Windows 错误 {code}）")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeRegistry {
        value: Option<RunValue>,
        fail: bool,
        writes: usize,
    }

    impl AutostartBackend for FakeRegistry {
        fn read(&self) -> Result<Option<RunValue>, String> {
            Ok(self.value.clone())
        }

        fn write(&mut self, value: Option<&RunValue>) -> Result<(), String> {
            if self.fail {
                return Err("更新开机启动项失败".into());
            }
            self.writes += 1;
            self.value = value.cloned();
            Ok(())
        }
    }

    #[test]
    fn quotes_executable_and_passes_one_fixed_login_argument() {
        let value = run_value(OsStr::new(r"D:\Program Files\语音悬浮窗\overlay.exe")).unwrap();
        let units: Vec<_> = value
            .bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect();
        assert_eq!(value.kind, REG_SZ);
        assert_eq!(units.last(), Some(&0));
        assert_eq!(
            String::from_utf16(&units[..units.len() - 1]).unwrap(),
            r#""D:\Program Files\语音悬浮窗\overlay.exe" --autostart"#
        );
        assert!(run_value(OsStr::new("invalid\".exe")).is_err());
        assert!(run_value(OsStr::new(&"x".repeat(261))).is_err());
    }

    #[test]
    fn toggles_and_does_not_rewrite_an_already_synchronized_entry() {
        let entry = run_value(OsStr::new(r"C:\overlay.exe")).unwrap();
        let mut registry = FakeRegistry::default();
        apply(&mut registry, Some(entry.clone()), || Ok(())).unwrap();
        assert_eq!(registry.value, Some(entry.clone()));
        apply(&mut registry, Some(entry), || Ok(())).unwrap();
        assert_eq!(registry.writes, 1);
        apply(&mut registry, None, || Ok(())).unwrap();
        assert_eq!(registry.value, None);
        assert_eq!(registry.writes, 2);
    }

    #[test]
    fn registry_failure_leaves_config_and_previous_entry_intact() {
        let previous = run_value(OsStr::new(r"C:\Old Path\overlay.exe")).unwrap();
        let mut registry = FakeRegistry {
            value: Some(previous.clone()),
            fail: true,
            writes: 0,
        };
        let error =
            apply(&mut registry, None, || panic!("启动项未更新时不能保存配置")).unwrap_err();
        assert!(error.contains("更新开机启动项失败"));
        assert_eq!(registry.value, Some(previous));
    }

    #[test]
    fn save_failure_restores_registry_on_both_enable_and_disable() {
        let entry = run_value(OsStr::new(r"C:\overlay.exe")).unwrap();
        for (previous, next) in [(None, Some(entry.clone())), (Some(entry.clone()), None)] {
            let mut registry = FakeRegistry {
                value: previous.clone(),
                ..Default::default()
            };
            assert_eq!(
                apply(&mut registry, next, || Err("配置写入失败".into())),
                Err("配置写入失败".into())
            );
            assert_eq!(registry.value, previous);
            assert_eq!(registry.writes, 2);
        }
    }
}
