use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;

use super::*;

#[test]
fn language_defaults_without_rewriting_and_persists_on_change() {
    let directory = TestDirectory::new().unwrap();
    let mut old = json!(AppConfig::default());
    old["system"].as_object_mut().unwrap().remove("language");
    let original = serde_json::to_vec(&old).unwrap();
    fs::write(directory.path(), &original).unwrap();
    let store = ConfigStore::open_in(&directory.0).unwrap();
    let mut system = store.get().unwrap().system;
    assert_eq!(system.language, Language::Chinese);
    assert_eq!(fs::read(directory.path()).unwrap(), original);
    system.language = Language::English;
    store.save_system(system).unwrap();
    old["system"]["language"] = json!("en-US");
    let reloaded = ConfigStore::open_in(&directory.0).unwrap().get().unwrap();
    assert_eq!(json!(reloaded), old);
    assert!(serde_json::from_str::<Language>(r#""en""#).is_err());
}

static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[test]
fn old_config_checks_updates_by_default_and_can_opt_out() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = TestDirectory::new()?;
    let mut old = serde_json::to_value(AppConfig::default())?;
    old["system"]
        .as_object_mut()
        .unwrap()
        .remove("autoCheckUpdates");
    let original = serde_json::to_vec(&old)?;
    fs::write(directory.path(), &original)?;
    let store = ConfigStore::open_in(&directory.0)?;
    let mut system = store.get()?.system;
    assert!(system.auto_check_updates);
    assert_eq!(fs::read(directory.path())?, original);
    system.auto_check_updates = false;
    store.save_system(system)?;
    old["system"]["autoCheckUpdates"] = json!(false);
    let reloaded = ConfigStore::open_in(&directory.0)?.get()?;
    assert_eq!(serde_json::to_value(reloaded)?, old);
    Ok(())
}

#[test]
fn lyrics_settings_keep_schema_two_and_reject_credentials_and_invalid_patches() {
    let (migrated, changed) = decode(LEGACY_V1_SAMPLE.as_bytes()).unwrap();
    assert!(changed);
    let lyrics = &migrated.overlays.lyrics;
    assert_eq!(lyrics.service_url, None);
    assert_eq!(lyrics.auth_mode, LyricsAuthMode::ApiKey);
    assert_eq!(lyrics.display_mode, LyricsDisplayMode::DoubleLine);
    assert_eq!(lyrics.font_size, 28);
    let mut old_v2 = serde_json::to_value(&migrated).unwrap();
    old_v2["overlays"]["lyrics"] =
        serde_json::from_str::<Value>(LEGACY_V1_SAMPLE).unwrap()["overlays"]["lyrics"].clone();
    let (decoded, changed) = decode(&serde_json::to_vec(&old_v2).unwrap()).unwrap();
    assert!(!changed);
    assert_eq!(decoded, migrated);

    let directory = TestDirectory::new().unwrap();
    let store = ConfigStore::open_in(&directory.0).unwrap();
    let patch = AppConfigPatch::from_wire(json!({"overlays": {"lyrics": {
        "serviceUrl": "WSS://example.invalid:443/ws", "botId": "a/b", "authMode": "session",
        "fontSize": 64, "maxWidth": 240, "outlineStrength": 0, "opacity": 0.0
    }}}))
    .unwrap();
    let (saved, _) = store.apply_patch(patch).unwrap();
    assert_eq!(
        saved.overlays.lyrics.service_url.as_deref(),
        Some("https://example.invalid")
    );
    assert_eq!(saved.overlays.lyrics.bot_id.as_deref(), Some("a/b"));
    assert_eq!(
        saved.overlays.lyrics.bg_opacity,
        AppConfig::default().overlays.lyrics.bg_opacity
    );
    let original = fs::read(directory.path()).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&original).unwrap()["schemaVersion"],
        2
    );

    for (field, value) in [
        ("apiKey", json!("fixture-credential")),
        ("tsmb_session", json!("fixture-credential")),
        ("tokenDpapi", json!("fixture-credential")),
        ("password", json!("fixture-credential")),
        ("botId", json!("汉".repeat(43))),
        ("botId", json!("bot\n2")),
        ("displayMode", json!("unknown")),
        ("lockMode", json!("unknown")),
        ("fontSize", json!(11)),
        ("fontSize", json!(65)),
        ("opacity", json!(1.1)),
        ("outlineStrength", json!(5)),
        ("maxWidth", json!(1921)),
        ("maxWidth", json!(239)),
        ("primaryColor", json!("#fff")),
        ("secondaryColor", json!("#GFCDEF")),
        (
            "serviceUrl",
            json!("https://fixture-credential@example.invalid"),
        ),
    ] {
        let result = AppConfigPatch::from_wire(json!({"overlays":{"lyrics":{(field): value}}}))
            .and_then(|patch| store.apply_patch(patch));
        assert!(result.is_err(), "{field} patch must be rejected");
        assert_eq!(fs::read(directory.path()).unwrap(), original);
    }
    assert!(!String::from_utf8(original)
        .unwrap()
        .contains("fixture-credential"));
    let cleared_url =
        AppConfigPatch::from_wire(json!({"overlays":{"lyrics":{"serviceUrl": null}}})).unwrap();
    let (saved, _) = store.apply_patch(cleared_url).unwrap();
    assert_eq!(saved.overlays.lyrics.service_url, None);
    assert_eq!(saved.overlays.lyrics.bot_id.as_deref(), Some("a/b"));
    let cleared_bot =
        AppConfigPatch::from_wire(json!({"overlays":{"lyrics":{"botId": null}}})).unwrap();
    let (saved, _) = store.apply_patch(cleared_bot).unwrap();
    assert_eq!(saved.overlays.lyrics.bot_id, None);
    assert_eq!(saved.overlays.lyrics.auth_mode, LyricsAuthMode::Session);
}

#[test]
fn lyrics_service_url_accepts_only_a_canonical_service_origin_or_exact_ws_path() {
    for (input, expected) in [
        ("http://127.0.0.1:3000/", "http://127.0.0.1:3000"),
        ("ws://[::1]:80/ws", "http://[::1]"),
        (
            "wss://EXAMPLE.invalid:8080/ws",
            "https://example.invalid:8080",
        ),
    ] {
        assert_eq!(
            parse_service_origin(input)
                .unwrap()
                .origin()
                .ascii_serialization(),
            expected
        );
    }
    for invalid in [
        "//host",
        "file://host",
        "http:///host",
        "https://host:",
        "https://host:0",
        "https://host:65536",
        "https://@host",
        "https://host?",
        "https://host/#",
        "https://host/ws",
        "https://host/./",
        "ws://host/ws/",
        "ws://host/%77s",
        "http://ho\tst",
        "https://host\\ws",
        " https://host",
    ] {
        assert!(parse_service_origin(invalid).is_err(), "{invalid}");
    }
}

const LEGACY_V1_SAMPLE: &str = r##"{
  "schemaVersion": 1,
  "dataSource": {
    "mode": "ts3",
    "defaultPreferred": "ts3",
    "ts6Port": 6001,
    "ts3BridgePort": 24579
  },
  "overlays": {
    "voice": {
      "visible": false,
      "x": -1920,
      "y": 180,
      "monitorId": "secondary-150%",
      "maxVisibleUsers": 15,
      "bgOpacity": 0.42,
      "scale": 1.25,
      "accentColor": "#A78BFA",
      "align": "right",
      "activityFeedEnabled": false,
      "activityFeedDurationSec": 9
    },
    "lyrics": {
      "enabled": true,
      "visible": true,
      "x": 640,
      "y": -320,
      "monitorId": "primary",
      "bgOpacity": 0.77,
      "scale": 1.4,
      "align": "right"
    }
  },
  "system": {
    "autoStart": true,
    "minimizeToTrayOnClose": false,
    "closeBehaviorRemembered": true,
    "hotkeyEnabled": true,
    "toggleLockHotkey": "Ctrl+Alt+Shift+F9",
    "toggleVisibilityHotkey": "Ctrl+Alt+Shift+F10"
  }
}"##;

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
fn default_config_is_v2_with_disabled_multi_server_defaults() {
    let config = AppConfig::default();
    assert_eq!(config.schema_version, 2);
    config.validate().unwrap();
    assert_eq!(
        config.overlays.voice.multi_server,
        model::MultiServerConfig {
            enabled: false,
            max_visible_servers: 3,
            max_visible_users_per_group: 5,
            max_visible_users_total: 12,
        }
    );
}

#[test]
fn existing_version_one_config_keeps_saved_system_values_and_defaults_the_new_binding() {
    let directory = TestDirectory::new().unwrap();
    let mut legacy = legacy_v1_defaults().unwrap();
    let system = legacy["system"].as_object_mut().unwrap();
    system.remove("toggleVisibilityHotkey");
    system.remove("closeBehaviorRemembered");
    system.insert("autoStart".into(), json!(true));
    system.insert("toggleLockHotkey".into(), json!("Ctrl+K"));
    let original = serde_json::to_vec(&legacy).unwrap();
    fs::write(directory.path(), &original).unwrap();

    let loaded = ConfigStore::open_in(&directory.0).unwrap().get().unwrap();
    assert_eq!(loaded.schema_version, 2);
    assert!(loaded.system.auto_start);
    assert!(loaded.system.minimize_to_tray_on_close);
    assert!(!loaded.system.close_behavior_remembered);
    assert!(!loaded.system.hotkey_enabled);
    assert_eq!(loaded.system.toggle_lock_hotkey.as_deref(), Some("Ctrl+K"));
    assert_eq!(loaded.system.toggle_visibility_hotkey, None);
    assert_eq!(
        loaded.overlays.voice.multi_server,
        model::MultiServerConfig::default()
    );
    let saved: Value = serde_json::from_slice(&fs::read(directory.path()).unwrap()).unwrap();
    assert_eq!(saved["schemaVersion"], json!(2));
    assert_eq!(saved["system"]["autoStart"], json!(true));
    assert_eq!(saved["system"]["toggleLockHotkey"], json!("Ctrl+K"));
    assert_eq!(saved["system"]["closeBehaviorRemembered"], json!(false));
    assert_eq!(saved["system"]["toggleVisibilityHotkey"], Value::Null);
    assert_eq!(directory.file_names().unwrap(), ["config.json"]);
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
    config.overlays.voice.multi_server = model::MultiServerConfig {
        enabled: true,
        max_visible_servers: 5,
        max_visible_users_per_group: 10,
        max_visible_users_total: 20,
    };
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
        assert_eq!(expected.schema_version, 2);
        assert_eq!(store.get()?, expected);
        let (saved, migrated) = decode(&fs::read(directory.path())?)?;
        assert!(!migrated);
        assert_eq!(saved, expected);
        assert_eq!(directory.file_names()?, ["config.json"]);
    }
    Ok(())
}

#[test]
fn migrates_real_version_one_config_losslessly_to_v2() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    fs::write(directory.path(), LEGACY_V1_SAMPLE)?;

    let store = ConfigStore::open_in(&directory.0)?;
    let loaded = store.get()?;

    assert_eq!(loaded.schema_version, 2);
    assert_eq!(loaded.data_source.mode, model::DataSourceMode::Ts3);
    assert_eq!(
        loaded.data_source.default_preferred,
        model::PreferredSource::Ts3
    );
    assert_eq!(loaded.data_source.ts6_port, 6001);
    assert_eq!(loaded.data_source.ts3_bridge_port, 24579);

    let voice = &loaded.overlays.voice;
    assert!(!voice.visible);
    assert_eq!(voice.x, -1920);
    assert_eq!(voice.y, 180);
    assert_eq!(voice.monitor_id.as_deref(), Some("secondary-150%"));
    assert_eq!(voice.max_visible_users, 15);
    assert_eq!(voice.bg_opacity, 0.42);
    assert_eq!(voice.scale, 1.25);
    assert_eq!(voice.accent_color, "#A78BFA");
    assert_eq!(voice.align, OverlayAlign::Right);
    assert!(!voice.activity_feed_enabled);
    assert_eq!(voice.activity_feed_duration_sec, 9);
    assert_eq!(voice.multi_server, model::MultiServerConfig::default());

    let lyrics = &loaded.overlays.lyrics;
    assert!(lyrics.enabled);
    assert!(lyrics.visible);
    assert_eq!(lyrics.x, 640);
    assert_eq!(lyrics.y, -320);
    assert_eq!(lyrics.monitor_id.as_deref(), Some("primary"));
    assert_eq!(lyrics.bg_opacity, 0.77);
    assert_eq!(lyrics.scale, 1.4);
    assert_eq!(lyrics.align, OverlayAlign::Right);

    let system = &loaded.system;
    assert!(system.auto_start);
    assert!(system.auto_check_updates);
    assert!(!system.minimize_to_tray_on_close);
    assert!(system.close_behavior_remembered);
    assert!(system.hotkey_enabled);
    assert_eq!(
        system.toggle_lock_hotkey.as_deref(),
        Some("Ctrl+Alt+Shift+F9")
    );
    assert_eq!(
        system.toggle_visibility_hotkey.as_deref(),
        Some("Ctrl+Alt+Shift+F10")
    );

    // 原配置各节点逐项保留，补齐语音、歌词和自动检查默认值。
    let mut expected: Value = serde_json::from_str(LEGACY_V1_SAMPLE)?;
    expected["schemaVersion"] = json!(2);
    expected["system"]["language"] = json!("zh-CN");
    expected["system"]["autoCheckUpdates"] = json!(true);
    expected["overlays"]["voice"]["multiServer"] = json!({
        "enabled": false,
        "maxVisibleServers": 3,
        "maxVisibleUsersPerGroup": 5,
        "maxVisibleUsersTotal": 12,
    });
    let lyrics_defaults: Value =
        serde_json::from_str(include_str!("../../../src/types/config.defaults.test.json"))?;
    for (name, value) in lyrics_defaults["overlays"]["lyrics"].as_object().unwrap() {
        expected["overlays"]["lyrics"]
            .as_object_mut()
            .unwrap()
            .entry(name.clone())
            .or_insert_with(|| value.clone());
    }
    let first_saved = fs::read(directory.path())?;
    let saved: Value = serde_json::from_slice(&first_saved)?;
    assert_eq!(saved, expected);
    assert_eq!(directory.file_names()?, ["config.json"]);

    // 重新加载有效 v2 不重复迁移、不改写原文件。
    let reopened = ConfigStore::open_in(&directory.0)?;
    assert_eq!(reopened.get()?, loaded);
    assert_eq!(fs::read(directory.path())?, first_saved);
    let (_, migrated) = decode(&first_saved)?;
    assert!(!migrated);
    Ok(())
}

#[test]
fn version_two_requires_multi_server_and_strictly_rejects_invalid_shapes(
) -> Result<(), Box<dyn std::error::Error>> {
    let defaults = serde_json::to_value(AppConfig::default())?;
    let mut missing = defaults.clone();
    missing["overlays"]["voice"]
        .as_object_mut()
        .unwrap()
        .remove("multiServer");
    assert!(matches!(
        decode(&serde_json::to_vec(&missing)?),
        Err(ConfigError::InvalidStructure)
    ));

    let mut unknown = defaults.clone();
    unknown["overlays"]["voice"]["multiServer"]["unknown"] = json!(true);
    assert!(matches!(
        decode(&serde_json::to_vec(&unknown)?),
        Err(ConfigError::InvalidStructure)
    ));

    let mut legacy_with_multi = serde_json::from_str::<Value>(LEGACY_V1_SAMPLE)?;
    legacy_with_multi["overlays"]["voice"]["multiServer"] =
        defaults["overlays"]["voice"]["multiServer"].clone();
    assert!(matches!(
        decode(&serde_json::to_vec(&legacy_with_multi)?),
        Err(ConfigError::InvalidStructure)
    ));

    for (field, bad) in [
        ("maxVisibleServers", json!(1)),
        ("maxVisibleServers", json!(6)),
        ("maxVisibleUsersPerGroup", json!(1)),
        ("maxVisibleUsersPerGroup", json!(11)),
        ("maxVisibleUsersTotal", json!(3)),
        ("maxVisibleUsersTotal", json!(21)),
    ] {
        let mut input = defaults.clone();
        input["overlays"]["voice"]["multiServer"][field] = bad;
        assert!(
            matches!(
                decode(&serde_json::to_vec(&input)?),
                Err(ConfigError::InvalidField(_))
            ),
            "{field}"
        );
    }
    Ok(())
}

#[test]
fn newer_versions_leave_disk_untouched() -> Result<(), Box<dyn std::error::Error>> {
    let directory = TestDirectory::new()?;
    let ini_path = directory.0.join("ts3_bridge.ini");
    let ini_bytes = b"[bridge]\r\nport=23579\r\ntokenDpapi=QUJDREVGR0g=\r\n";
    fs::write(&ini_path, ini_bytes)?;
    let mut future = serde_json::to_value(AppConfig::default())?;
    future["schemaVersion"] = json!(3);
    let mut future_bytes = serde_json::to_vec_pretty(&future)?;
    future_bytes.extend_from_slice(b"\n");
    let originals: Vec<Vec<u8>> = vec![
        br#"{"schemaVersion":3,"aFutureField":true}"#.to_vec(),
        br#"{"schemaVersion":18446744073709551616}"#.to_vec(),
        future_bytes,
    ];
    for original in originals {
        fs::write(directory.path(), &original)?;
        assert!(matches!(
            ConfigStore::open_in(&directory.0),
            Err(ConfigError::FutureVersion)
        ));
        assert_eq!(fs::read(directory.path())?, original);
        assert_eq!(fs::read(&ini_path)?, ini_bytes);
        let mut names = directory.file_names()?;
        names.sort();
        assert_eq!(names, ["config.json", "ts3_bridge.ini"]);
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
        ("/overlays/voice/multiServer/maxVisibleServers", json!(1)),
        ("/overlays/voice/multiServer/maxVisibleServers", json!(6)),
        (
            "/overlays/voice/multiServer/maxVisibleUsersPerGroup",
            json!(1),
        ),
        (
            "/overlays/voice/multiServer/maxVisibleUsersPerGroup",
            json!(11),
        ),
        ("/overlays/voice/multiServer/maxVisibleUsersTotal", json!(3)),
        (
            "/overlays/voice/multiServer/maxVisibleUsersTotal",
            json!(21),
        ),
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
        "/overlays/voice/multiServer",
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
            "hidden",
            "serverUid",
            "serverUniqueIdentifier",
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

    let (merged, rev_multi) = store.apply_patch(AppConfigPatch::from_wire(json!({
        "overlays": {
            "voice": {
                "multiServer": {
                    "enabled": true,
                    "maxVisibleServers": 5
                }
            }
        }
    }))?)?;
    assert_eq!(rev_multi, rev1 + 1);
    assert_eq!(
        merged.overlays.voice.multi_server,
        model::MultiServerConfig {
            enabled: true,
            max_visible_servers: 5,
            max_visible_users_per_group: 5,
            max_visible_users_total: 12,
        }
    );
    assert_eq!(merged.overlays.voice.max_visible_users, 12);
    assert_eq!(merged.overlays.voice.scale, 1.25);
    assert!(!merged.overlays.voice.visible);
    assert_eq!(merged.overlays.voice.x, -1920);
    assert_eq!(ConfigStore::open_in(&directory.0)?.get()?, merged);

    let (merged, rev2) = store.apply_patch(AppConfigPatch::from_wire(json!({
        "dataSource": {
            "mode": "ts3",
            "defaultPreferred": "ts3",
            "ts6Port": 6000
        }
    }))?)?;
    assert_eq!(rev2, rev_multi + 1);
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
    assert!(merged.overlays.voice.multi_server.enabled);
    assert_eq!(merged.overlays.voice.multi_server.max_visible_servers, 5);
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
        json!({"overlays": {"voice": {"multiServer": {"maxVisibleServers": 1}}}}),
        json!({"overlays": {"voice": {"multiServer": {"maxVisibleServers": 6}}}}),
        json!({"overlays": {"voice": {"multiServer": {"maxVisibleUsersPerGroup": 1}}}}),
        json!({"overlays": {"voice": {"multiServer": {"maxVisibleUsersPerGroup": 11}}}}),
        json!({"overlays": {"voice": {"multiServer": {"maxVisibleUsersTotal": 3}}}}),
        json!({"overlays": {"voice": {"multiServer": {"maxVisibleUsersTotal": 21}}}}),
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
        json!({"overlays": {"lyrics": {"x": 1}}}),
        json!({"overlays": {"lyrics": {"locked": true}}}),
        json!({"overlays": {"voice": []}}),
        json!({"overlays": {"voice": {"locked": true}}}),
        json!({"overlays": {"voice": {"x": 1}}}),
        json!({"overlays": {"voice": {"y": 1}}}),
        json!({"overlays": {"voice": {"monitorId": "secondary"}}}),
        json!({"overlays": {"voice": {"visible": false}}}),
        json!({"overlays": {"voice": {"tokenDpapi": "secret"}}}),
        json!({"overlays": {"voice": {"apiKey": "secret"}}}),
        json!({"overlays": {"voice": {"serverUid": "secret"}}}),
        json!({"overlays": {"voice": {"multiServer": []}}}),
        json!({"overlays": {"voice": {"multiServer": {"unknown": 1}}}}),
        json!({"overlays": {"voice": {"multiServer": {"locked": true}}}}),
        json!({"overlays": {"voice": {"multiServer": {"hidden": true}}}}),
        json!({"overlays": {"voice": {"multiServer": {"serverUid": "secret"}}}}),
        json!({"overlays": {"voice": {"multiServer": {"apiKey": "secret"}}}}),
        json!({"overlays": {"voice": {"multiServer": {"maxVisibleServers": "3"}}}}),
        json!({"overlays": {"voice": {"multiServer": {"maxVisibleServers": 2.5}}}}),
        json!({"overlays": {"voice": {"multiServer": {"enabled": "false"}}}}),
        json!({"overlays": {"voice": {"unknown": 1}}}),
        json!({"schemaVersion": 2}),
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
fn migration_write_failure_preserves_original_v1_file() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    let directory = TestDirectory::new()?;
    let original = LEGACY_V1_SAMPLE.as_bytes().to_vec();
    fs::write(directory.path(), &original)?;
    let handle = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(directory.path())?;
    assert!(matches!(
        ConfigStore::open_in(&directory.0),
        Err(ConfigError::Io {
            operation: "原子替换配置",
            ..
        })
    ));
    assert_eq!(fs::read(directory.path())?, original);
    assert_eq!(directory.file_names()?, ["config.json"]);
    drop(handle);

    // 解除占用后同一 v1 文件仍可成功迁移并可重新加载。
    let store = ConfigStore::open_in(&directory.0)?;
    assert_eq!(store.get()?.schema_version, 2);
    assert_eq!(ConfigStore::open_in(&directory.0)?.get()?, store.get()?);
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

#[test]
fn lyrics_shortcuts_are_optional_and_survive_round_trip() {
    let mut config = super::AppConfig::default();
    let old = serde_json::to_value(&config).unwrap();
    assert!(old["system"].get("toggleLyricsLockHotkey").is_none());
    assert_eq!(super::AppConfig::from_wire(old).unwrap(), config);
    config.system.toggle_lyrics_lock_hotkey = Some("Alt+L".into());
    config.system.toggle_lyrics_visibility_hotkey = Some("Alt+V".into());
    let saved = serde_json::to_value(&config).unwrap();
    assert_eq!(saved["system"]["toggleLyricsVisibilityHotkey"], "Alt+V");
    assert_eq!(super::AppConfig::from_wire(saved).unwrap(), config);
}
