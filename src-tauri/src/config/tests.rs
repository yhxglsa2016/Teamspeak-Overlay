use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;

use super::*;

static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> io::Result<Self> {
        loop {
            let sequence = TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!(
                "teamspeak-overlay-config-test-{}-{sequence}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn path(&self) -> PathBuf {
        self.0.join("config.json")
    }

    fn file_names(&self) -> io::Result<Vec<String>> {
        fs::read_dir(&self.0)?
            .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
            .collect()
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn first_run_persists_defaults_matching_typescript() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let config_dir = directory.0.join("TeamSpeakOverlay");
    let store = ConfigStore::open_in(&config_dir)?;
    let expected: Value =
        serde_json::from_str(include_str!("../../../src/types/config.defaults.test.json"))?;
    let saved: Value = serde_json::from_slice(&fs::read(config_dir.join("config.json"))?)?;
    assert_eq!(saved, expected);
    assert_eq!(store.get()?, AppConfig::default());
    Ok(())
}

#[test]
fn full_update_and_position_update_round_trip() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let store = ConfigStore::open_in(&directory.0)?;
    let mut config = store.get()?;
    config.data_source.ts6_port = 1024;
    config.data_source.ts3_bridge_port = 65535;
    config.overlays.voice.max_visible_users = 20;
    config.overlays.voice.accent_color = "#aaBbc0".into();
    config.overlays.voice.bg_opacity = 0.0;
    config.overlays.voice.scale = 1.50;
    config.overlays.voice.activity_feed_duration_sec = 2;
    config.overlays.lyrics.bg_opacity = 0.90;
    config.overlays.lyrics.scale = 0.75;
    config.system.auto_start = true;
    store.update(config.clone())?;
    assert_eq!(ConfigStore::open_in(&directory.0)?.get()?, config);

    store.save_voice_position(VoiceOverlayPosition {
        x: -1920,
        y: -480,
        monitor_id: Some("secondary".into()),
    })?;
    config.overlays.voice.x = -1920;
    config.overlays.voice.y = -480;
    config.overlays.voice.monitor_id = Some("secondary".into());
    assert_eq!(store.get()?, config);
    assert_eq!(ConfigStore::open_in(&directory.0)?.get()?, config);
    assert_eq!(directory.file_names()?, ["config.json"]);
    Ok(())
}

#[test]
fn migrates_missing_and_zero_versions_and_keeps_legacy_values(
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let mut legacy = json!({
        "overlays": {"voice": {"x": -100, "visible": false}},
        "dataSource": {"mode": "ts3"},
    });
    for version in [None, Some(0)] {
        if let Some(version) = version {
            legacy["schemaVersion"] = json!(version);
        }
        fs::write(directory.path(), serde_json::to_vec(&legacy)?)?;
        let store = ConfigStore::open_in(&directory.0)?;
        let mut expected = AppConfig::default();
        expected.overlays.voice.x = -100;
        expected.overlays.voice.visible = false;
        expected.data_source.mode = model::DataSourceMode::Ts3;
        assert_eq!(store.get()?, expected);
        let (saved, migrated) = decode(&fs::read(directory.path())?)?;
        assert!(!migrated);
        assert_eq!(saved, expected);
        assert_eq!(directory.file_names()?, ["config.json"]);
    }
    Ok(())
}

#[test]
fn newer_versions_leave_disk_untouched() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    for original in [
        r#"{"schemaVersion":2,"aFutureField":true}"#,
        r#"{"schemaVersion":18446744073709551616}"#,
    ] {
        fs::write(directory.path(), original)?;
        assert!(matches!(
            ConfigStore::open_in(&directory.0),
            Err(ConfigError::FutureVersion)
        ));
        assert_eq!(fs::read_to_string(directory.path())?, original);
        assert_eq!(directory.file_names()?, ["config.json"]);
    }
    Ok(())
}

#[test]
fn backs_up_malformed_and_invalid_files_before_restoring_defaults(
) -> Result<(), Box<dyn std::error::Error>> {
    for original in [
        "{broken",
        "[2]",
        r#"{"schemaVersion":1,"overlays":[]}"#,
        r#"{"schemaVersion":0,"dataSource":["auto","ts6",5899,23579]}"#,
        r#"{"schemaVersion":0,"dataSource":{"ts6Port":23579}}"#,
    ] {
        let directory = TestDirectory::new()?;
        fs::write(directory.path(), original)?;
        let store = ConfigStore::open_in(&directory.0)?;
        assert_eq!(store.get()?, AppConfig::default());
        let backups: Vec<_> = directory
            .file_names()?
            .into_iter()
            .filter(|name| name.starts_with("config.corrupt.") && name.ends_with(".json"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read_to_string(directory.0.join(&backups[0]))?, original);
        let (saved, migrated) = decode(&fs::read(directory.path())?)?;
        assert!(!migrated);
        assert_eq!(saved, AppConfig::default());
    }
    Ok(())
}

#[test]
fn rejects_out_of_range_fields_and_invalid_color() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let store = ConfigStore::open_in(&directory.0)?;
    let original = fs::read(directory.path())?;
    for (field, bad) in [
        ("/schemaVersion", json!(0)),
        ("/dataSource/ts6Port", json!(1023)),
        ("/dataSource/ts6Port", json!(23579)),
        ("/dataSource/ts3BridgePort", json!(1023)),
        ("/overlays/voice/maxVisibleUsers", json!(2)),
        ("/overlays/voice/maxVisibleUsers", json!(21)),
        ("/overlays/voice/bgOpacity", json!(-0.01)),
        ("/overlays/voice/bgOpacity", json!(0.91)),
        ("/overlays/voice/scale", json!(0.74)),
        ("/overlays/voice/scale", json!(1.51)),
        ("/overlays/voice/accentColor", json!("#ABC")),
        ("/overlays/voice/accentColor", json!("AA0000")),
        ("/overlays/voice/accentColor", json!("#00GH00")),
        ("/overlays/voice/activityFeedDurationSec", json!(1)),
        ("/overlays/voice/activityFeedDurationSec", json!(11)),
        ("/overlays/lyrics/bgOpacity", json!(-0.01)),
        ("/overlays/lyrics/bgOpacity", json!(0.91)),
        ("/overlays/lyrics/scale", json!(0.74)),
        ("/overlays/lyrics/scale", json!(1.51)),
    ] {
        let mut input = serde_json::to_value(AppConfig::default())?;
        *input.pointer_mut(field).ok_or("测试字段缺失")? = bad;
        assert!(
            matches!(
                store.update(serde_json::from_value(input)?),
                Err(ConfigError::InvalidField(_))
            ),
            "{field}"
        );
    }
    for field in ["ts6Port", "ts3BridgePort"] {
        for port in [json!(65536), json!(-1), json!(5899.5)] {
            let mut input = serde_json::to_value(AppConfig::default())?;
            input["dataSource"][field] = port;
            assert!(
                serde_json::from_value::<AppConfig>(input).is_err(),
                "{field}"
            );
        }
    }
    assert_eq!(fs::read(directory.path())?, original);
    assert_eq!(store.get()?, AppConfig::default());
    Ok(())
}

#[test]
fn rejects_sensitive_keys_and_runtime_lock_state_at_each_level(
) -> Result<(), Box<dyn std::error::Error>> {
    let defaults = serde_json::to_value(AppConfig::default())?;
    let encoded = serde_json::to_string(&defaults)?;
    let duplicate = format!(
        r#"{{"dataSource":{{"apiKey":"fixture-only"}},{}"#,
        &encoded[1..]
    );
    assert!(matches!(
        decode(duplicate.as_bytes()),
        Err(ConfigError::InvalidStructure)
    ));
    for location in [
        "",
        "/dataSource",
        "/overlays",
        "/overlays/voice",
        "/overlays/lyrics",
        "/system",
    ] {
        for key in [
            "apiKey",
            "token",
            "tokenDpapi",
            "clientProof",
            "serverProof",
            "locked",
        ] {
            assert!(defaults
                .pointer(location)
                .and_then(|node| node.get(key))
                .is_none());
            let mut config = defaults.clone();
            config.pointer_mut(location).ok_or("测试节点缺失")?[key] = json!("must not persist");
            assert!(
                serde_json::from_value::<AppConfig>(config.clone()).is_err(),
                "{location}/{key}"
            );
            config["schemaVersion"] = json!(0);
            assert!(matches!(
                decode(&serde_json::to_vec(&config)?),
                Err(ConfigError::InvalidStructure)
            ));
        }
    }
    assert!(serde_json::from_value::<VoiceOverlayPosition>(json!({
        "x": 1, "y": 2, "monitorId": null, "visible": false,
    }))
    .is_err());
    Ok(())
}

#[cfg(windows)]
#[test]
fn failed_atomic_replacement_preserves_disk_and_memory() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    let directory = TestDirectory::new()?;
    let store = ConfigStore::open_in(&directory.0)?;
    let original = fs::read(directory.path())?;
    let handle = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(directory.path())?;
    let mut next = AppConfig::default();
    next.system.auto_start = true;
    assert!(matches!(
        store.update(next.clone()),
        Err(ConfigError::Io {
            operation: "原子替换配置",
            ..
        })
    ));
    assert_eq!(fs::read(directory.path())?, original);
    assert_eq!(store.get()?, AppConfig::default());
    assert_eq!(directory.file_names()?, ["config.json"]);
    drop(handle);
    store.update(next.clone())?;
    assert_eq!(ConfigStore::open_in(&directory.0)?.get()?, next);
    Ok(())
}
