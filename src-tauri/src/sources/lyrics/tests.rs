use std::time::Duration;

use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use super::{
    playback::{BotStatus, LyricsBody, Playback, WsEvent},
    transport::Failure,
    worker::Backoff,
    Phase,
};
use crate::config::LyricsDisplayMode::{DoubleLine, SingleLine};

mod network;

const BOT: &str = "fixture-bot-a";
const KEY: &str = "fixture-only-api-key";
const COOKIE: &str = "fixture-only-session-token";

fn playback_fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../docs/fixtures/lyrics/playback-replay.json"
    ))
    .unwrap()
}

fn transport_fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../docs/fixtures/lyrics/transport-cases.json"
    ))
    .unwrap()
}

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn lines(body: &Value) -> Vec<super::playback::LyricLine> {
    serde_json::from_value::<LyricsBody>(body.clone())
        .unwrap()
        .lines(KEY)
}

fn status(body: &Value) -> BotStatus {
    serde_json::from_value(body.clone()).unwrap()
}

fn ws(body: &Value) -> WsEvent {
    serde_json::from_value(body.clone()).unwrap()
}

#[test]
fn replays_all_fifteen_playback_events() {
    let fixture = playback_fixture();
    assert_eq!(fixture["version"], 1);
    assert_eq!(fixture["botId"], BOT);
    let events = fixture["events"].as_array().unwrap();
    assert_eq!(events.len(), 15);
    let mut player = Playback::new(BOT.into());
    let mut connection = Phase::Connecting;
    let mut retry = Backoff::reconnect();
    for (index, event) in events.iter().enumerate() {
        let now = ms(event["atMs"].as_u64().unwrap());
        let body = &event["body"];
        match event["kind"].as_str().unwrap() {
            "wsText" => {
                let confirm = player.ws(ws(body), now);
                assert_eq!(confirm, matches!(index, 0 | 5 | 8 | 11 | 13));
                if matches!(index, 5 | 8) {
                    assert!(!player.project(now, DoubleLine).visible);
                    assert!(player.playing_track_to_fetch().is_none());
                    assert!(player.rest(player.revision, status(&body["status"]), now));
                }
            }
            "http" => {
                assert_eq!(event["status"], 200);
                assert_eq!(event["method"], "GET");
                let path = event["path"].as_str().unwrap();
                if path == "/api/bot/fixture-bot-a" {
                    assert!(player.rest(player.revision, status(body), now));
                    retry.reset();
                } else {
                    let track = player.playing_track_to_fetch().unwrap();
                    assert_eq!(
                        path,
                        format!("/api/music/lyrics/{}?platform=netease", track.id)
                    );
                    player.set_lines(player.track_epoch, lines(body));
                }
            }
            "wsEof" => {
                player = Playback::new(BOT.into());
                assert_eq!(retry.next(1.0), ms(1000));
                connection = Phase::Reconnecting;
            }
            "wsClose" => {
                assert_eq!(event["code"], 1008);
                assert_eq!(
                    Failure::close(Some(CloseCode::Policy)),
                    Failure::Authentication
                );
                player = Playback::new(BOT.into());
                connection = Phase::AuthenticationRequired;
            }
            kind => panic!("unhandled fixture event {kind}"),
        }
        let next = player.project(now, DoubleLine);
        match index {
            0 | 1 | 5 | 6 | 8 | 9 => assert!(!next.visible),
            2 => {
                let first = player.project(ms(80), DoubleLine);
                assert_eq!(first.primary.as_deref(), Some("纸船沿河出发"));
                assert_eq!(first.secondary.as_deref(), Some("The paper boat sets sail"));
                let second = player.project(ms(2320), DoubleLine);
                assert_eq!(second.primary.as_deref(), Some("晨光照在船尾"));
                assert_eq!(
                    second.secondary.as_deref(),
                    Some("Morning light falls astern")
                );
            }
            3 => {
                assert_eq!(next.primary.as_deref(), Some("晨光照在船尾"));
                assert!(!player.project(now + ms(26_200), DoubleLine).visible);
            }
            4 => {
                assert_eq!(next.status, Phase::Paused);
                assert!(!next.visible);
            }
            7 => {
                assert_eq!(next.primary.as_deref(), Some("窗边响起节拍"));
                assert_eq!(next.secondary.as_deref(), Some("指尖轻敲桌面"));
                assert_eq!(player.project(now, SingleLine).secondary, None);
            }
            10 | 11 => {
                assert_eq!(
                    next.status,
                    if index == 10 {
                        Phase::Idle
                    } else {
                        Phase::BotUnavailable
                    }
                );
                assert!(!next.visible);
            }
            12 => {
                assert_eq!(connection, Phase::Reconnecting);
                assert!(!next.visible);
            }
            13 => {
                assert!(!next.visible);
                assert!(player.playing_track_to_fetch().is_none());
                let bot = &body["bots"][0];
                assert!(player.rest(player.revision, status(bot), now));
                player.set_lines(player.track_epoch, lines(&events[6]["body"]));
                assert_eq!(
                    player.project(now, DoubleLine).primary.as_deref(),
                    Some("窗边响起节拍")
                );
                retry.reset();
                assert_eq!(retry.next(1.0), ms(1000));
            }
            14 => {
                assert_eq!(connection, Phase::AuthenticationRequired);
                assert!(!next.visible);
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn revisions_reject_late_state_and_lyrics_and_seek_reanchors_both_directions() {
    let fixture = playback_fixture();
    let old = &fixture["events"][1]["body"];
    let next = &fixture["events"][5]["body"];
    let mut player = Playback::new(BOT.into());
    assert!(player.rest(0, status(old), ms(0)));
    let epoch = player.track_epoch;
    let revision = player.revision;
    assert!(player.ws(ws(next), ms(50)));
    assert!(!player.rest(revision, status(old), ms(60)));
    assert!(!player.rest(player.revision, status(old), ms(62)));
    assert!(player.rest(player.revision, status(&next["status"]), ms(65)));
    player.set_lines(epoch, lines(&fixture["events"][2]["body"]));
    assert!(!player.project(ms(100), DoubleLine).visible);
    assert!(player.playing_track_to_fetch().is_some());
    player.set_lines(player.track_epoch, lines(&fixture["events"][6]["body"]));
    for (elapsed, projected) in [
        (4.0, Some("指尖轻敲桌面")),
        (0.0, None),
        (1.0, Some("窗边响起节拍")),
    ] {
        let mut seek = next.clone();
        seek["status"]["elapsed"] = json!(elapsed);
        assert!(!player.ws(ws(&seek), ms(500)));
        assert_eq!(
            player.project(ms(500), DoubleLine).primary.as_deref(),
            projected
        );
    }
    assert!(!player.stale(ms(9499), ms(0)));
    assert!(player.stale(ms(9500), ms(0)));
}

#[test]
fn malformed_oversized_unsynced_and_duplicate_lines_are_handled() {
    let mut body = vec![
        json!({"time": 1, "text": "first"}),
        json!({"time": 0, "text": "start"}),
        json!({"time": 1, "text": "last", "translation": "译"}),
        json!({"time": -1, "text": "negative"}),
        json!({"time": 2, "text": " "}),
        json!({"time": 2, "text": "无时间", "synced": false}),
        json!({"time": "NaN", "text": "invalid"}),
        json!({"time": 2, "text": "汉".repeat(513)}),
        json!({"time": 2, "text": KEY}),
    ];
    body.resize(4096, Value::Null);
    body.push(json!({"time": 0, "text": "beyond cap"}));
    let fixture = playback_fixture();
    let mut state = fixture["events"][1]["body"].clone();
    state["elapsed"] = json!(0);
    let mut player = Playback::new(BOT.into());
    assert!(player.rest(0, status(&state), ms(0)));
    player.set_lines(player.track_epoch, lines(&json!({"lyrics": body})));
    assert_eq!(
        player.project(ms(0), DoubleLine).primary.as_deref(),
        Some("start")
    );
    let later = player.project(ms(1000), DoubleLine);
    assert_eq!(later.primary.as_deref(), Some("last"));
    assert_eq!(later.secondary.as_deref(), Some("译"));
    assert_eq!(player.project(ms(2000), DoubleLine), later);
}

#[test]
fn reconnect_backoff_is_capped_jittered_and_resettable() {
    let mut backoff = Backoff::reconnect();
    for delay in [1, 2, 4, 8, 16, 30, 30] {
        assert_eq!(backoff.next(1.0), Duration::from_secs(delay));
    }
    assert_eq!(backoff.next(1.2), Duration::from_secs(30));
    backoff.reset();
    assert_eq!(backoff.next(0.8), ms(800));
    assert_eq!(backoff.next(1.2), ms(2400));
}
