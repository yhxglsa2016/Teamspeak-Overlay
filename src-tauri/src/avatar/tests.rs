use std::{fs, io::Cursor, path::Path, process::Command};

use image::{
    codecs::{gif::GifEncoder, jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder},
    ImageEncoder, Rgba, RgbaImage,
};
use serde_json::json;

use super::*;
use crate::{
    domain::{DataSourceKind, VoiceSnapshot},
    voice::SessionReset,
};

const SERVER: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const NAME: &str = "avatar_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn png(color: [u8; 3]) -> Vec<u8> {
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(&color.repeat(8), 4, 2, image::ExtendedColorType::Rgb8)
        .unwrap();
    bytes
}

fn inspect(bytes: &[u8]) -> RgbaImage {
    let output = decode::thumbnail(bytes).expect("synthetic input accepted");
    assert!(output.len() <= decode::MAX_PNG);
    let image = image::load_from_memory_with_format(&output, image::ImageFormat::Png).unwrap();
    assert_eq!((image.width(), image.height()), (64, 64));
    image.to_rgba8()
}

#[test]
fn static_formats_and_center_crop() {
    assert_eq!(
        inspect(&png([21, 40, 90])).get_pixel(32, 32).0,
        [21, 40, 90, 255]
    );
    let mut jpeg = Vec::new();
    JpegEncoder::new(&mut jpeg)
        .encode(&[120; 24], 4, 2, image::ExtendedColorType::Rgb8)
        .unwrap();
    assert!((115..=125).contains(&inspect(&jpeg).get_pixel(32, 32).0[0]));
    let mut webp = Vec::new();
    WebPEncoder::new_lossless(&mut webp)
        .write_image(&[63; 24], 4, 2, image::ExtendedColorType::Rgb8)
        .unwrap();
    assert_eq!(inspect(&webp).get_pixel(32, 32).0, [63, 63, 63, 255]);

    let row = [255, 0, 0, 0, 200, 0, 0, 200, 0, 0, 0, 255];
    let mut wide = Vec::new();
    PngEncoder::new(&mut wide)
        .write_image(&row.repeat(2), 4, 2, image::ExtendedColorType::Rgb8)
        .unwrap();
    assert!(inspect(&wide).pixels().all(|p| p.0 == [0, 200, 0, 255]));
}

#[test]
fn gif_decodes_only_first_frame_and_rejects_invalid_first_frame() {
    let mut bytes = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut bytes);
        for color in [[220, 0, 0, 255], [0, 100, 0, 255]] {
            encoder
                .encode_frame(image::Frame::new(RgbaImage::from_pixel(2, 2, Rgba(color))))
                .unwrap();
        }
    }
    assert!(inspect(&bytes).pixels().all(|p| p.0 == [220, 0, 0, 255]));
    assert!(decode::thumbnail(&bytes[..20]).is_none());
    let mut oversized = bytes;
    oversized[6..8].copy_from_slice(&4097_u16.to_le_bytes());
    assert!(decode::thumbnail(&oversized).is_none());
}

#[test]
fn bounded_reads_and_invalid_headers() {
    let exact = vec![0; decode::MAX_INPUT];
    assert_eq!(
        decode::read_bounded(Cursor::new(&exact)).unwrap().len(),
        decode::MAX_INPUT
    );
    assert!(decode::read_bounded(std::io::repeat(0)).is_none());
    for bytes in [
        b"avatar.png".as_slice(),
        b"\x89PNG\r\n\x1a\n",
        b"\xff\xd8\xff\xd9",
        b"RIFF\0\0\0\0WEBP",
        b"GIF89a",
    ] {
        assert!(decode::thumbnail(bytes).is_none());
    }
    let mut truncated = png([0, 0, 0]);
    truncated.truncate(truncated.len() - 8);
    assert!(decode::thumbnail(&truncated).is_none());

    let mut oversized = Vec::new();
    PngEncoder::new(&mut oversized)
        .write_image(&vec![0; 4097], 4097, 1, image::ExtendedColorType::L8)
        .unwrap();
    assert!(decode::thumbnail(&oversized).is_none());
}

#[test]
fn animation_and_inconsistent_webp_canvas_are_rejected() {
    let mut animated = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut animated, 1, 1);
        encoder.set_animated(2, 0).unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0]).unwrap();
        writer.write_image_data(&[255]).unwrap();
        writer.finish().unwrap();
    }
    assert!(decode::thumbnail(&animated).is_none());

    let mut raw = Vec::new();
    WebPEncoder::new_lossless(&mut raw)
        .write_image(&[0; 12], 2, 2, image::ExtendedColorType::Rgb8)
        .unwrap();
    for flags in [0, 2] {
        let mut extended = b"RIFF\0\0\0\0WEBPVP8X\x0A\0\0\0".to_vec();
        extended.extend([flags, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        extended.extend_from_slice(&raw[12..]);
        let size = (extended.len() - 8) as u32;
        extended[4..8].copy_from_slice(&size.to_le_bytes());
        assert!(decode::thumbnail(&extended).is_none());
    }
}

fn read(root: &Path) -> Option<(Vec<u8>, local::FileStamp)> {
    local::read_hint(
        root,
        &local::RelativeHint::parse(&format!("{SERVER}\\clients\\{NAME}"), false)?,
    )
}

fn create_cache(root: &Path, bytes: &[u8]) {
    let clients = root.join(SERVER).join("clients");
    fs::create_dir_all(&clients).unwrap();
    fs::write(clients.join(NAME), bytes).unwrap();
}

#[test]
fn filesystem_refuses_traversal_oversize_hardlinks_and_junction_exchange() {
    for invalid in [
        format!("{SERVER}\\..\\{NAME}"),
        format!("{SERVER}/clients/{NAME}"),
        format!("\\{SERVER}\\clients\\{NAME}"),
        format!("{SERVER}\\clients\\{NAME}.png"),
        format!("{SERVER}\\clients\\{NAME}:stream"),
        format!("CON\\clients\\{NAME}"),
        format!("{SERVER}\\clients\\{NAME}\n"),
    ] {
        assert!(local::RelativeHint::parse(&invalid, false).is_none());
        assert!(local::RelativeHint::parse(&invalid, true).is_none());
    }
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let inside_png = png([1, 2, 3]);
    create_cache(root.path(), &inside_png);
    fs::write(outside.path().join(NAME), png([4, 5, 6])).unwrap();
    assert!(read(root.path()).is_some_and(|(bytes, _)| bytes == inside_png));

    let server = root.path().join(SERVER);
    let clients = server.join("clients");
    let file = clients.join(NAME);
    fs::write(&file, vec![0; decode::MAX_INPUT + 1]).unwrap();
    assert!(read(root.path()).is_none());
    fs::write(&file, &inside_png).unwrap();
    let hardlink = clients.join("other");
    fs::hard_link(&file, &hardlink).unwrap();
    assert!(read(root.path()).is_none());
    fs::remove_file(hardlink).unwrap();

    let swap = server.join("swap");
    let actual = server.join("actual");
    let junction = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "New-Item -ItemType Junction -Path $env:AVATAR_TEST_LINK -Target $env:AVATAR_TEST_TARGET -ErrorAction Stop | Out-Null"])
        .env("AVATAR_TEST_LINK", &swap)
        .env("AVATAR_TEST_TARGET", outside.path())
        .output().unwrap();
    assert!(junction.status.success(), "synthetic junction created");
    fs::rename(&clients, &actual).unwrap();
    fs::rename(&swap, &clients).unwrap();
    assert!(read(root.path()).is_none());
    fs::rename(&clients, &swap).unwrap();
    fs::rename(&actual, &clients).unwrap();

    std::thread::scope(|scope| {
        scope.spawn(|| {
            let rename_after_reader = |from: &Path, to: &Path| {
                for _ in 0..200 {
                    match fs::rename(from, to) {
                        Ok(()) => return,
                        Err(error) if error.raw_os_error() == Some(32) => {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        Err(_) => panic!("unexpected error while exchanging synthetic directories"),
                    }
                }
                panic!("reader did not release the directory in time");
            };
            for _ in 0..200 {
                if fs::rename(&clients, &actual).is_err() {
                    continue;
                }
                rename_after_reader(&swap, &clients);
                std::thread::yield_now();
                rename_after_reader(&clients, &swap);
                rename_after_reader(&actual, &clients);
            }
        });
        for _ in 0..200 {
            if let Some((bytes, _)) = read(root.path()) {
                assert!(bytes == inside_png, "read stayed inside the trusted cache");
            }
        }
    });
    fs::remove_dir(&swap).unwrap();
}

fn member() -> ChannelMember {
    serde_json::from_value(json!({
        "id": "ts3:1:2", "nickname": "Synthetic", "isSelf": false, "talkStatus": "silent",
        "inputMuted": false, "outputMuted": false, "inputHardwareDisabled": false,
        "away": false, "isRecording": false, "prioritySpeaker": false
    }))
    .unwrap()
}

#[tokio::test]
async fn trusted_hint_refresh_and_read_only_ipc_follow_the_current_version() {
    let store = Arc::new(VoiceStateStore::default());
    let initial = store
        .reset_session(SessionReset::Syncing(DataSourceKind::Ts3), 1)
        .unwrap();
    let mut snapshot = VoiceSnapshot {
        sync_state: SyncState::Ready,
        connection_id: Some(DecimalId(1)),
        members: vec![member()],
        ..initial
    };
    store.replace_snapshot(snapshot.clone()).unwrap().unwrap();
    let scope = AvatarScope {
        connection: ConnectionKey::new(ConnectionSource::Ts3, 1).unwrap(),
        session: snapshot.session_id.0,
        member: member().id,
    };
    let service = Arc::new(AvatarService::default());
    let root = tempfile::tempdir().unwrap();
    create_cache(root.path(), &png([1, 2, 3]));
    let fetch = || {
        let path = root.path().to_owned();
        let pending = Arc::clone(&service).reserve(scope.clone()).unwrap();
        service.load_hint(pending, Arc::clone(&store), move || read(&path))
    };
    let first = fetch().await.unwrap();
    assert!(lookup_current(&service, &store, &first).is_none());
    snapshot.members[0].avatar_hash = Some(first.clone());
    store.replace_snapshot(snapshot.clone()).unwrap().unwrap();
    assert!(lookup_current(&service, &store, &first)
        .unwrap()
        .starts_with("data:image/png;base64,"));
    assert_eq!(fetch().await.as_deref(), Some(first.as_str()));

    create_cache(root.path(), &png([10, 20, 30]));
    let second = fetch().await.unwrap();
    assert_ne!(first, second);
    assert!(lookup_current(&service, &store, &first).is_none());
    snapshot.members[0].avatar_hash = Some(second.clone());
    store.replace_snapshot(snapshot.clone()).unwrap().unwrap();
    assert!(lookup_current(&service, &store, &second).is_some());
    store.reset_session(SessionReset::Invalidated, 3).unwrap();
    assert!(lookup_current(&service, &store, &second).is_none());
    assert!(fetch().await.is_none());
}

#[test]
fn lru_limits_and_window_allowlist() {
    let root = tempfile::tempdir().unwrap();
    create_cache(root.path(), &png([0, 0, 0]));
    let (_, stamp) = read(root.path()).unwrap();
    let entry = |id: usize, capacity| Entry {
        scope: AvatarScope {
            connection: ConnectionKey::new(ConnectionSource::Ts3, 1).unwrap(),
            session: 1,
            member: id.to_string(),
        },
        version: id.to_string(),
        stamp: stamp.clone(),
        digest: [0; 32],
        png: vec![0; capacity],
    };
    let mut cache = Cache::default();
    for id in 0..MAX_ENTRIES {
        cache.insert(entry(id, 4));
    }
    assert!(cache.lookup("0").is_some());
    cache.insert(entry(MAX_ENTRIES, 4));
    assert!(cache.lookup("1").is_none());
    assert!(cache.lookup("0").is_some());
    assert_eq!(cache.entries.len(), MAX_ENTRIES);

    let mut cache = Cache::default();
    for id in 0..100 {
        cache.insert(entry(id, 48 * 1024));
    }
    assert!(cache.bytes <= MAX_BYTES);
    assert!(cache.lookup("0").is_none());
    assert!(cache.lookup("99").is_some());

    for label in ["main", "overlay-voice"] {
        assert!(require_avatar_reader(label).is_ok());
    }
    for label in ["overlay-lyrics", "overlay-voice-copy", ""] {
        assert!(require_avatar_reader(label).is_err());
    }
}

#[test]
fn pending_slots_are_bounded_and_superseded_work_is_revoked() {
    let service = Arc::new(AvatarService::default());
    let scope = AvatarScope {
        connection: ConnectionKey::new(ConnectionSource::Ts3, 1).unwrap(),
        session: 1,
        member: "ts3:1:2".into(),
    };
    let first = Arc::clone(&service).reserve(scope.clone()).unwrap();
    let replacement = Arc::clone(&service).reserve(scope.clone()).unwrap();
    assert!(!first.is_active());
    assert!(replacement.is_active());
    drop(first);
    assert!(replacement.is_active());
    service.invalidate(&scope);
    assert!(!replacement.is_active());
    drop(replacement);

    let pending: Vec<_> = (0..32)
        .map(|session| {
            Arc::clone(&service)
                .reserve(AvatarScope {
                    session,
                    ..scope.clone()
                })
                .unwrap()
        })
        .collect();
    assert!(Arc::clone(&service)
        .reserve(AvatarScope {
            session: 33,
            ..scope.clone()
        })
        .is_none());
    drop(pending);
    assert!(Arc::clone(&service).reserve(scope).is_some());
}

#[test]
fn ts6_cache_matches_only_valid_content_and_revokes_old_versions() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("x".repeat(88)).join("clients");
    fs::create_dir_all(&dir).unwrap();
    let bytes = png([42, 13, 17]);
    let raw = md5::Md5::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<String>();
    let check = Checksum::parse(&raw).unwrap();
    assert!(!format!("{check:?}").contains(&raw));
    assert!(Checksum::parse(&"+1".repeat(16)).is_none());
    fs::write(dir.join(NAME), b"wrong").unwrap();
    fs::write(dir.join("avatar_bad"), &bytes).unwrap();
    assert!(local::read_ts6(root.path(), check).is_none());
    for len in [40, 64] {
        let path = dir.join(format!("avatar_{}", "p".repeat(len)));
        fs::write(&path, &bytes).unwrap();
        assert_eq!(local::read_ts6(root.path(), check).unwrap().0, bytes);
        fs::remove_file(path).unwrap();
    }
    let mut slot = None;
    Ts6Avatar::update(&mut slot, Some(check));
    let version = slot.as_ref().unwrap().version.clone();
    Ts6Avatar::update(&mut slot, Some(check));
    assert_eq!(ts6_checksum(&version), Some(check));
    Ts6Avatar::update(&mut slot, Checksum::parse(&"a".repeat(32)));
    assert_eq!(ts6_checksum(&version), None);
    let changed = slot.as_ref().unwrap().version.clone();
    Ts6Avatar::update(&mut slot, None);
    assert_eq!(ts6_checksum(&changed), None);
}

#[tokio::test]
async fn ts6_thumbnail_requires_current_member_and_session() {
    let root = tempfile::tempdir().unwrap();
    let bytes = png([12, 34, 56]);
    create_cache(root.path(), &bytes);
    let service = AvatarService::with_test_root(root.path().to_owned());
    let store = VoiceStateStore::default();
    let initial = store
        .reset_session(SessionReset::Syncing(DataSourceKind::Ts6), 1)
        .unwrap();
    let mut slot = None;
    let checksum = Checksum(md5::Md5::digest(&bytes).into());
    Ts6Avatar::update(&mut slot, Some(checksum));
    let version = slot.as_ref().unwrap().version.clone();
    let mut client = member();
    client.id = "ts6:1:2".into();
    client.avatar_hash = Some(version.clone());
    let snapshot = VoiceSnapshot {
        sync_state: SyncState::Ready,
        connection_id: Some(DecimalId(1)),
        members: vec![client],
        ..initial
    };
    store.replace_snapshot(snapshot).unwrap().unwrap();
    let url = service
        .resolve_ts6(&store, version.clone(), checksum)
        .await
        .unwrap();
    assert!(url.starts_with("data:image/png;base64,"));
    store.reset_session(SessionReset::Invalidated, 2).unwrap();
    assert!(service
        .resolve_ts6(&store, version, checksum)
        .await
        .is_none());
}
