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
fn existing_version_one_config_keeps_saved_system_values_and_defaults_the_new_binding() {
    let directory = TestDirectory::new().unwrap();
    let mut legacy = serde_json::to_value(AppConfig::default()).unwrap();
    let system = legacy["system"].as_object_mut().unwrap();
    system.remove("toggleVisibilityHotkey");
    system.remove("closeBehaviorRemembered");
    system.insert("autoStart".into(), json!(true));
    system.insert("toggleLockHotkey".into(), json!("Ctrl+K"));
    let original = serde_json::to_vec(&legacy).unwrap();
    fs::write(directory.path(), &original).unwrap();

    let loaded = ConfigStore::open_in(&directory.0).unwrap().get().unwrap();
    assert_eq!(loaded.schema_version, 1);
    assert!(loaded.system.auto_start);
    assert!(loaded.system.minimize_to_tray_on_close);
    assert!(!loaded.system.close_behavior_remembered);
    assert!(!loaded.system.hotkey_enabled);
    assert_eq!(loaded.system.toggle_lock_hotkey.as_deref(), Some("Ctrl+K"));
    assert_eq!(loaded.system.toggle_visibility_hotkey, None);
    assert_eq!(fs::read(directory.path()).unwrap(), original);
}

#[test]
fn changing_system_settings_requires_the_dedicated_transaction() {
    let directory = TestDirectory::new().unwrap();
    let store = ConfigStore::open_in(&directory.0).unwrap();
    let mut next = store.get().unwrap();
    next.system.auto_start = true;
    assert!(matches!(
        store.update(next.clone()),
        Err(ConfigError::SystemSettingsRequireTransaction)
    ));
    assert!(AppConfigPatch::from_wire(json!({"system": {"autoStart": true}})).is_err());
    assert!(!store.get().unwrap().system.auto_start);
    store.save_system(next.system.clone()).unwrap();
    assert_eq!(store.get().unwrap(), next);
}

#[test]
fn full_update_and_position_update_round_trip() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let store = ConfigStore::open_in(&directory.0)?;
    let mut config = store.get()?;
    config.data_source.ts6_port = 1024;
    config.overlays.voice.max_visible_users = 20;
    config.overlays.voice.accent_color = "#aaBbc0".into();
    config.overlays.voice.bg_opacity = 0.0;
    config.overlays.voice.scale = 1.50;
    config.overlays.voice.activity_feed_duration_sec = 2;
    config.overlays.lyrics.bg_opacity = 0.90;
    config.overlays.lyrics.scale = 0.75;
    store.update(config.clone())?;
    config.system.auto_start = true;
    store.save_system(config.system.clone())?;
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

#[test]
fn apply_patch_preserves_latest_position_and_visibility_and_returns_merged_config(
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let store = ConfigStore::open_in(&directory.0)?;

    // 模拟托盘切换显隐与拖拽保存最新坐标。
    store.save_voice_visibility(false)?;
    store.save_voice_position(VoiceOverlayPosition {
        x: -1920,
        y: -480,
        monitor_id: Some("secondary".into()),
    })?;

    let (merged, rev1) = store.apply_patch(AppConfigPatch::from_wire(json!({
        "overlays": {
            "voice": {
                "maxVisibleUsers": 12,
                "bgOpacity": 0.3,
                "scale": 1.25,
                "accentColor": "#a78bfa",
                "align": "right",
                "activityFeedEnabled": false,
                "activityFeedDurationSec": 8
            }
        }
    }))?)?;
    assert!(rev1 >= 3);
    assert!(!merged.overlays.voice.visible);
    assert_eq!(merged.overlays.voice.x, -1920);
    assert_eq!(merged.overlays.voice.y, -480);
    assert_eq!(
        merged.overlays.voice.monitor_id.as_deref(),
        Some("secondary")
    );
    assert_eq!(merged.overlays.voice.max_visible_users, 12);
    assert_eq!(merged.overlays.voice.bg_opacity, 0.3);
    assert_eq!(merged.overlays.voice.scale, 1.25);
    assert_eq!(merged.overlays.voice.accent_color, "#a78bfa");
    assert_eq!(merged.overlays.voice.align, OverlayAlign::Right);
    assert!(!merged.overlays.voice.activity_feed_enabled);
    assert_eq!(merged.overlays.voice.activity_feed_duration_sec, 8);
    assert_eq!(store.get()?, merged);
    assert_eq!(ConfigStore::open_in(&directory.0)?.get()?, merged);

    let (merged, rev2) = store.apply_patch(AppConfigPatch::from_wire(json!({
        "dataSource": {
            "mode": "ts3",
            "defaultPreferred": "ts3",
            "ts6Port": 6000
        }
    }))?)?;
    assert_eq!(rev2, rev1 + 1);
    assert_eq!(merged.data_source.mode, model::DataSourceMode::Ts3);
    assert_eq!(
        merged.data_source.default_preferred,
        model::PreferredSource::Ts3
    );
    assert_eq!(merged.data_source.ts6_port, 6000);
    assert_eq!(merged.data_source.ts3_bridge_port, 23579);
    assert!(!merged.overlays.voice.visible);
    assert_eq!(merged.overlays.voice.x, -1920);
    assert_eq!(merged.overlays.voice.scale, 1.25);
    assert_eq!(ConfigStore::open_in(&directory.0)?.get()?, merged);
    Ok(())
}

#[test]
fn concurrent_patches_and_position_saves_never_clobber_each_other(
) -> Result<(), Box<dyn std::error::Error>> {
    use std::sync::Arc;
    use std::thread;

    let directory = TestDirectory::new()?;
    let store = Arc::new(ConfigStore::open_in(&directory.0)?);
    let mut config = store.get()?;
    config.overlays.voice.visible = false;
    store.update(config)?;

    let save_store = Arc::clone(&store);
    let saves = thread::spawn(move || {
        for step in 1..=50i32 {
            save_store
                .save_voice_position(VoiceOverlayPosition {
                    x: step * 10,
                    y: step * -5,
                    monitor_id: Some(format!("monitor-{step}")),
                })
                .unwrap();
        }
    });

    let scale_store = Arc::clone(&store);
    let scales = thread::spawn(move || {
        for step in 0..50u32 {
            let scale = 0.75 + f64::from(step) * 0.015;
            scale_store
                .apply_patch(
                    AppConfigPatch::from_wire(json!({
                        "overlays": {"voice": {"scale": scale}}
                    }))
                    .unwrap(),
                )
                .unwrap();
        }
    });

    let opacity_store = Arc::clone(&store);
    let opacities = thread::spawn(move || {
        for step in 0..50u32 {
            let bg_opacity = f64::from(step) * 0.01;
            opacity_store
                .apply_patch(
                    AppConfigPatch::from_wire(json!({
                        "overlays": {"voice": {"bgOpacity": bg_opacity}}
                    }))
                    .unwrap(),
                )
                .unwrap();
        }
    });

    let count_store = Arc::clone(&store);
    let counts = thread::spawn(move || {
        for step in 0..50u32 {
            let max_visible_users = 3 + (step % 18) as u8;
            count_store
                .apply_patch(
                    AppConfigPatch::from_wire(json!({
                        "overlays": {"voice": {"maxVisibleUsers": max_visible_users}}
                    }))
                    .unwrap(),
                )
                .unwrap();
        }
    });

    saves.join().unwrap();
    scales.join().unwrap();
    opacities.join().unwrap();
    counts.join().unwrap();

    let merged = store.get()?;
    assert!(!merged.overlays.voice.visible);
    assert_eq!(merged.overlays.voice.x, 500);
    assert_eq!(merged.overlays.voice.y, -250);
    assert_eq!(
        merged.overlays.voice.monitor_id.as_deref(),
        Some("monitor-50")
    );
    let expected_scale = 0.75 + 49.0 * 0.015;
    let expected_opacity = 49.0 * 0.01;
    assert!((merged.overlays.voice.scale - expected_scale).abs() < 1e-12);
    assert!((merged.overlays.voice.bg_opacity - expected_opacity).abs() < 1e-12);
    assert_eq!(merged.overlays.voice.max_visible_users, 3 + 49 % 18);

    let reopened = ConfigStore::open_in(&directory.0)?.get()?;
    assert!(!reopened.overlays.voice.visible);
    assert_eq!(reopened.overlays.voice.x, 500);
    assert_eq!(reopened.overlays.voice.y, -250);
    assert_eq!(
        reopened.overlays.voice.monitor_id.as_deref(),
        Some("monitor-50")
    );
    assert!((reopened.overlays.voice.scale - expected_scale).abs() < 1e-9);
    assert!((reopened.overlays.voice.bg_opacity - expected_opacity).abs() < 1e-9);
    assert_eq!(reopened.overlays.voice.max_visible_users, 3 + 49 % 18);
    Ok(())
}

#[test]
fn apply_patch_rejects_out_of_range_unknown_locked_and_secret_fields(
) -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let store = ConfigStore::open_in(&directory.0)?;
    let original = fs::read(directory.path())?;

    for patch in [
        json!({"dataSource": {"ts6Port": 1023}}),
        json!({"dataSource": {"ts6Port": 23579}}),
        json!({"overlays": {"voice": {"maxVisibleUsers": 2}}}),
        json!({"overlays": {"voice": {"maxVisibleUsers": 21}}}),
        json!({"overlays": {"voice": {"bgOpacity": -0.01}}}),
        json!({"overlays": {"voice": {"bgOpacity": 0.91}}}),
        json!({"overlays": {"voice": {"scale": 0.74}}}),
        json!({"overlays": {"voice": {"scale": 1.51}}}),
        json!({"overlays": {"voice": {"accentColor": "#ABC"}}}),
        json!({"overlays": {"voice": {"accentColor": "AA0000"}}}),
        json!({"overlays": {"voice": {"activityFeedDurationSec": 1}}}),
        json!({"overlays": {"voice": {"activityFeedDurationSec": 11}}}),
    ] {
        let parsed = AppConfigPatch::from_wire(patch.clone())?;
        assert!(
            matches!(store.apply_patch(parsed), Err(ConfigError::InvalidField(_))),
            "{patch}"
        );
    }

    for bad in [
        json!([]),
        json!({"unknown": 1}),
        json!({"dataSource": []}),
        json!({"dataSource": {"ts3BridgePort": 1023}}),
        json!({"dataSource": {"apiKey": "secret"}}),
        json!({"dataSource": {"locked": true}}),
        json!({"dataSource": {"token": "secret"}}),
        json!({"overlays": {"locked": true}}),
        json!({"overlays": {"lyrics": {}}}),
        json!({"overlays": {"voice": []}}),
        json!({"overlays": {"voice": {"locked": true}}}),
        json!({"overlays": {"voice": {"x": 1}}}),
        json!({"overlays": {"voice": {"y": 1}}}),
        json!({"overlays": {"voice": {"monitorId": "secondary"}}}),
        json!({"overlays": {"voice": {"visible": false}}}),
        json!({"overlays": {"voice": {"tokenDpapi": "secret"}}}),
        json!({"overlays": {"voice": {"apiKey": "secret"}}}),
        json!({"overlays": {"voice": {"unknown": 1}}}),
        json!({"schemaVersion": 1}),
        json!({"system": {"autoStart": true}}),
        json!({"token": "secret"}),
    ] {
        assert!(
            matches!(
                AppConfigPatch::from_wire(bad.clone()),
                Err(ConfigError::InvalidStructure)
            ),
            "{bad}"
        );
    }

    assert_eq!(fs::read(directory.path())?, original);
    assert_eq!(store.get()?, AppConfig::default());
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
    next.overlays.voice.visible = false;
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
