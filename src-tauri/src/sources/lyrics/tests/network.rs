use std::{collections::HashMap, sync::Arc, time::Duration};

use futures_util::SinkExt;
use reqwest::Url;
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::watch,
    time::{timeout, Instant},
};
use tokio_tungstenite::{
    tungstenite::{
        handshake::derive_accept_key,
        protocol::{CloseFrame, Role},
        Message,
    },
    WebSocketStream,
};

use super::{lines, playback_fixture, transport_fixture, BOT, COOKIE, KEY};
use crate::{
    config::{AppConfig, LyricsAuthMode, LyricsDisplayMode},
    security::lyrics::{CredentialScope, LyricsCredentialStore, Secret},
    sources::lyrics::{
        transport::{Failure, Transport},
        worker, CredentialInput, LyricsRuntime, Phase, Snapshot,
    },
};

struct Mock(TcpListener);

impl Mock {
    async fn bind() -> Self {
        Self(TcpListener::bind("127.0.0.1:0").await.unwrap())
    }

    fn scope(&self, mode: LyricsAuthMode) -> CredentialScope {
        CredentialScope {
            origin: Url::parse(&format!("http://{}", self.0.local_addr().unwrap())).unwrap(),
            mode,
        }
    }

    async fn request(
        &self,
        method: &str,
        target: &str,
        credential: Option<(&str, &str)>,
    ) -> Request {
        timeout(Duration::from_secs(5), async {
            let (socket, _) = self.0.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert_eq!(line, format!("{method} {target} HTTP/1.1\r\n"));
            let mut headers = HashMap::new();
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
            }
            for name in ["cookie", "x-api-key", "authorization"] {
                let expected = credential
                    .filter(|(header, _)| *header == name)
                    .map(|(_, value)| value);
                assert_eq!(headers.get(name).map(String::as_str), expected, "{name}");
            }
            let length = headers
                .get("content-length")
                .map_or(0, |value| value.parse().unwrap());
            let mut body = vec![0; length];
            reader.read_exact(&mut body).await.unwrap();
            Request {
                stream: reader.into_inner(),
                headers,
                body,
            }
        })
        .await
        .expect("expected loopback request")
    }
}

struct Request {
    stream: TcpStream,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl Request {
    async fn respond(self, code: u64, body: &Value) {
        self.raw_response(code, "", &serde_json::to_string(body).unwrap())
            .await;
    }

    async fn raw_response(mut self, code: u64, headers: &str, body: &str) {
        let response = format!("HTTP/1.1 {code} Mock\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}", body.len());
        self.stream.write_all(response.as_bytes()).await.unwrap();
        self.stream.shutdown().await.unwrap();
    }

    async fn upgrade(mut self) -> WebSocketStream<TcpStream> {
        assert_eq!(self.headers["upgrade"], "websocket");
        let key = derive_accept_key(self.headers["sec-websocket-key"].as_bytes());
        self.stream.write_all(format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {key}\r\n\r\n"
        ).as_bytes()).await.unwrap();
        WebSocketStream::from_raw_socket(self.stream, Role::Server, None).await
    }
}

const KEY_HEADER: Option<(&str, &str)> = Some(("x-api-key", KEY));
const COOKIE_HEADER: Option<(&str, &str)> =
    Some(("cookie", "tsmb_session=fixture-only-session-token"));
const STATE_PATH: &str = "/api/bot/fixture-bot-a";
const FIRST_LYRICS: &str = "/api/music/lyrics/10001?platform=netease";
const SECOND_LYRICS: &str = "/api/music/lyrics/10002?platform=netease";

#[tokio::test]
async fn transport_keeps_credentials_on_origin_and_bounds_response_body() {
    let mock = Mock::bind().await;
    let other_origin = Mock::bind().await;
    let token = secret(KEY);
    let scope = mock.scope(LyricsAuthMode::ApiKey);
    let transport = Transport::new(scope).unwrap();
    let target = other_origin.scope(LyricsAuthMode::ApiKey).origin;
    let (result, ()) = tokio::join!(
        transport.get::<Value>(&["api", "bot", "a/b?c#d"], None, &token),
        async {
            mock.request("GET", "/api/bot/a%2Fb%3Fc%23d", KEY_HEADER)
                .await
                .raw_response(302, &format!("Location: {target}\r\n"), "")
                .await;
        },
    );
    assert_eq!(result, Err(Failure::Transport));
    assert!(timeout(Duration::from_millis(50), other_origin.0.accept())
        .await
        .is_err());
    assert!(matches!(
        Transport::new(CredentialScope {
            origin: Url::parse("http://192.0.2.1").unwrap(),
            mode: LyricsAuthMode::ApiKey,
        }),
        Err(Failure::UnsafeOrigin)
    ));

    let (result, ()) = tokio::join!(
        transport.get::<Value>(&["api", "bot"], None, &token),
        async {
            let request = enumerate(&mock, KEY_HEADER).await;
            let mut stream = request.stream;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1048577\r\n\r\n")
                .await
                .unwrap();
        },
    );
    assert_eq!(result, Err(Failure::Protocol));
}

fn secret(text: &str) -> Secret {
    Secret::from_string(text.into())
}

async fn enumerate(mock: &Mock, header: Option<(&str, &str)>) -> Request {
    mock.request("GET", "/api/bot", header).await
}

fn bots() -> Value {
    json!({"bots": [{"id": BOT}]})
}

async fn wait_for(
    receiver: &mut watch::Receiver<Snapshot>,
    predicate: impl Fn(&Snapshot) -> bool,
) -> Snapshot {
    timeout(Duration::from_secs(3), receiver.wait_for(predicate))
        .await
        .unwrap()
        .unwrap()
        .clone()
}

fn run(
    mock: &Mock,
    mode: LyricsAuthMode,
    credential: &'static str,
) -> (tokio::task::JoinHandle<()>, watch::Receiver<Snapshot>) {
    let (send, receive) = watch::channel(Snapshot::hidden(Phase::Connecting, true));
    let scope = mock.scope(mode);
    let task = tokio::spawn(async move {
        worker::run(
            scope,
            secret(credential),
            None,
            LyricsDisplayMode::DoubleLine,
            &send,
            || 1.0,
        )
        .await;
    });
    (task, receive)
}

#[tokio::test]
async fn replays_all_eleven_transport_cases_on_loopback() {
    let fixture = transport_fixture();
    assert_eq!(fixture["version"], 1);
    let cases = fixture["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 11);
    let mock = Mock::bind().await;
    let mut player = super::Playback::new(BOT.into());
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let path = case["path"].as_str().unwrap();
        let code = case["status"].as_u64().unwrap();
        let mode = if matches!(
            name,
            "missing-session" | "wrong-password" | "ws-no-session" | "ws-origin-rejected"
        ) {
            LyricsAuthMode::Session
        } else {
            LyricsAuthMode::ApiKey
        };
        let transport = Transport::new(mock.scope(mode)).unwrap();
        let cookie = secret(COOKIE);
        let key = secret(KEY);
        let username = secret("fixture-user");
        let password = secret("fixture-password");
        let result: Result<Value, Failure>;
        if case["kind"] == "wsUpgradeRejected" {
            let (response, ()) = tokio::join!(transport.open_socket(&cookie), async {
                mock.request("GET", path, COOKIE_HEADER)
                    .await
                    .raw_response(code, "", "")
                    .await
            },);
            result = response.map(|_| Value::Null);
        } else if case["method"] == "POST" {
            let (response, ()) = tokio::join!(transport.login(&username, &password), async {
                let request = mock.request("POST", path, None).await;
                assert_eq!(
                    serde_json::from_slice::<Value>(&request.body).unwrap(),
                    json!({
                        "username": "fixture-user", "password": "fixture-password"
                    })
                );
                request.respond(code, &case["body"]).await;
            });
            result = response.map(|_| Value::Null);
        } else {
            let (route, query) = path
                .split_once("?platform=")
                .map_or((path, None), |(route, platform)| (route, Some(platform)));
            let segments: Vec<_> = route.trim_start_matches('/').split('/').collect();
            let (credential, header) = if mode == LyricsAuthMode::Session {
                (&cookie, COOKIE_HEADER)
            } else {
                (&key, KEY_HEADER)
            };
            (result, ()) = tokio::join!(transport.get(&segments, query, credential), async {
                mock.request("GET", path, header)
                    .await
                    .respond(code, &case["body"])
                    .await;
            });
        }
        match name {
            "missing-session" | "invalid-api-key" | "wrong-password" | "forbidden-bot"
            | "ws-no-session" | "ws-origin-rejected" => {
                assert_eq!(result, Err(Failure::Authentication), "{name}")
            }
            "unknown-bot" => assert_eq!(result, Err(Failure::MissingBot)),
            "api-key-playing" => {
                assert!(player.rest(0, super::status(&result.unwrap()), super::ms(0)))
            }
            "api-key-elapsed" => assert_eq!(result.unwrap()["elapsed"], 3.08),
            "api-key-lyrics" => {
                player.set_lines(player.track_epoch, lines(&result.unwrap()));
                let now = super::ms(case["atMs"].as_u64().unwrap());
                assert_eq!(
                    player
                        .project(now, LyricsDisplayMode::DoubleLine)
                        .primary
                        .as_deref(),
                    Some("指尖轻敲桌面")
                );
            }
            "unsynced-lines" => assert!(lines(&result.unwrap()).is_empty()),
            _ => panic!("unhandled fixture case {name}"),
        }
    }
}

#[tokio::test]
async fn api_key_worker_calibrates_switches_track_and_stops_on_403_or_401() {
    let mock = Mock::bind().await;
    let fixture = playback_fixture();
    let events = fixture["events"].as_array().unwrap();
    let (task, mut snapshots) = run(&mock, LyricsAuthMode::ApiKey, KEY);
    enumerate(&mock, KEY_HEADER)
        .await
        .respond(200, &bots())
        .await;
    mock.request("GET", STATE_PATH, KEY_HEADER)
        .await
        .respond(200, &events[1]["body"])
        .await;
    mock.request("GET", FIRST_LYRICS, KEY_HEADER)
        .await
        .respond(200, &events[2]["body"])
        .await;
    wait_for(&mut snapshots, |snapshot| snapshot.visible).await;
    mock.request("GET", STATE_PATH, KEY_HEADER)
        .await
        .respond(200, &events[5]["body"]["status"])
        .await;
    let next = mock.request("GET", SECOND_LYRICS, KEY_HEADER).await;
    assert!(!snapshots.borrow().visible);
    next.respond(200, &events[6]["body"]).await;
    let projection = wait_for(&mut snapshots, |snapshot| snapshot.visible).await;
    assert_eq!(projection.primary.as_deref(), Some("窗边响起节拍"));
    mock.request("GET", STATE_PATH, KEY_HEADER)
        .await
        .respond(403, &json!({"error": KEY}))
        .await;
    wait_for(&mut snapshots, |snapshot| {
        snapshot.status == Phase::AuthenticationRequired && !snapshot.visible
    })
    .await;
    timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap();

    let (task, mut snapshots) = run(&mock, LyricsAuthMode::ApiKey, KEY);
    enumerate(&mock, KEY_HEADER)
        .await
        .respond(401, &json!({"error": KEY}))
        .await;
    wait_for(&mut snapshots, |snapshot| {
        snapshot.status == Phase::AuthenticationRequired
    })
    .await;
    timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn session_worker_confirms_rest_clears_switch_and_reconnects_with_backoff() {
    let mock = Mock::bind().await;
    let fixture = playback_fixture();
    let events = fixture["events"].as_array().unwrap();
    let (task, mut snapshots) = run(&mock, LyricsAuthMode::Session, COOKIE);
    enumerate(&mock, COOKIE_HEADER)
        .await
        .respond(200, &bots())
        .await;
    let mut socket = mock
        .request("GET", "/ws", COOKIE_HEADER)
        .await
        .upgrade()
        .await;
    socket
        .send(Message::Text(events[0]["body"].to_string().into()))
        .await
        .unwrap();
    let initial = mock.request("GET", STATE_PATH, COOKIE_HEADER).await;
    assert!(!snapshots.borrow().visible);
    initial.respond(200, &events[1]["body"]).await;
    mock.request("GET", FIRST_LYRICS, COOKIE_HEADER)
        .await
        .respond(200, &events[2]["body"])
        .await;
    wait_for(&mut snapshots, |snapshot| snapshot.visible).await;
    socket
        .send(Message::Text(events[5]["body"].to_string().into()))
        .await
        .unwrap();
    let next = mock.request("GET", STATE_PATH, COOKIE_HEADER).await;
    assert!(!snapshots.borrow().visible);
    next.respond(200, &events[5]["body"]["status"]).await;
    mock.request("GET", SECOND_LYRICS, COOKIE_HEADER)
        .await
        .respond(200, &events[6]["body"])
        .await;
    let switched = wait_for(&mut snapshots, |snapshot| snapshot.visible).await;
    assert_eq!(switched.primary.as_deref(), Some("窗边响起节拍"));

    let lost = Instant::now();
    drop(socket);
    wait_for(&mut snapshots, |snapshot| {
        snapshot.status == Phase::Reconnecting && !snapshot.visible
    })
    .await;
    let retry = enumerate(&mock, COOKIE_HEADER).await;
    assert!(lost.elapsed() >= Duration::from_millis(950));
    retry.respond(200, &bots()).await;
    let socket = mock
        .request("GET", "/ws", COOKIE_HEADER)
        .await
        .upgrade()
        .await;
    let lost = Instant::now();
    drop(socket);
    let retry = enumerate(&mock, COOKIE_HEADER).await;
    assert!(lost.elapsed() >= Duration::from_millis(1950));
    retry.respond(200, &bots()).await;
    let mut socket = mock
        .request("GET", "/ws", COOKIE_HEADER)
        .await
        .upgrade()
        .await;
    socket
        .send(Message::Text(events[13]["body"].to_string().into()))
        .await
        .unwrap();
    mock.request("GET", STATE_PATH, COOKIE_HEADER)
        .await
        .respond(200, &events[13]["body"]["bots"][0])
        .await;
    mock.request("GET", SECOND_LYRICS, COOKIE_HEADER)
        .await
        .respond(200, &events[6]["body"])
        .await;
    wait_for(&mut snapshots, |snapshot| snapshot.visible).await;
    socket
        .send(Message::Close(Some(CloseFrame {
            code: super::CloseCode::Policy,
            reason: COOKIE.into(),
        })))
        .await
        .unwrap();
    wait_for(&mut snapshots, |snapshot| {
        snapshot.status == Phase::AuthenticationRequired && !snapshot.visible
    })
    .await;
    timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn runtime_persists_only_session_token_and_cancels_inflight_worker_on_shutdown() {
    let mock = Mock::bind().await;
    let directory = tempfile::tempdir().unwrap();
    let vault = LyricsCredentialStore::in_directory(directory.path());
    let scope = mock.scope(LyricsAuthMode::Session);
    let mut settings = AppConfig::default().overlays.lyrics;
    settings.enabled = true;
    settings.service_url = Some(scope.origin.as_str().into());
    settings.auth_mode = LyricsAuthMode::Session;
    let runtime = Arc::new(LyricsRuntime::new(
        tokio::runtime::Handle::current(),
        Some(vault.clone()),
        &settings,
    ));
    let wrong_origin = Url::parse("http://127.0.0.1:1").unwrap();
    assert_eq!(
        runtime
            .set_credential(
                LyricsAuthMode::Session,
                CredentialInput::Session {
                    username: secret("test-user"),
                    password: secret("test-password"),
                },
                Some(wrong_origin),
            )
            .await,
        Err(crate::sources::lyrics::SETTINGS_CHANGED.into()),
    );
    let (saved, ()) = tokio::join!(
        runtime.set_credential(
            LyricsAuthMode::Session,
            CredentialInput::Session {
                username: secret("test-user"),
                password: secret("test-password")
            },
            Some(scope.origin.clone()),
        ),
        async {
            let request = mock.request("POST", "/api/session/login", None).await;
            assert_eq!(
                serde_json::from_slice::<Value>(&request.body).unwrap(),
                json!({
                    "username": "test-user", "password": "test-password"
                })
            );
            request.raw_response(200, "Set-Cookie: other=ignore\r\nSet-Cookie: tsmb_session=fixture-only-session-token; HttpOnly\r\n", "{}").await;
        }
    );
    saved.unwrap();
    assert_eq!(vault.load(&scope).unwrap().unwrap().as_str(), COOKIE);
    enumerate(&mock, COOKIE_HEADER)
        .await
        .respond(200, &bots())
        .await;
    let pending = mock.request("GET", "/ws", COOKIE_HEADER).await;
    assert!(runtime.snapshot().has_credential);
    timeout(Duration::from_secs(1), runtime.shutdown())
        .await
        .unwrap();
    assert_eq!(runtime.snapshot(), Snapshot::hidden(Phase::Disabled, false));
    let mut stream = pending.stream;
    assert_eq!(
        timeout(Duration::from_secs(1), stream.read(&mut [0; 1]))
            .await
            .unwrap()
            .unwrap(),
        0
    );
}
