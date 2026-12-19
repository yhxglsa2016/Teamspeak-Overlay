use std::{
    future::{pending, Future},
    time::Duration,
};

use futures_util::future::BoxFuture;
use tokio::{
    sync::watch,
    time::{self, Instant},
};
use tokio_tungstenite::tungstenite::Message;

use super::{
    playback::{BotList, BotStatus, Clock, LyricsBody, Phase, Playback, Snapshot, WsEvent},
    transport::{ping, read_socket, Failure, Socket, Transport, IO_TIMEOUT},
};
use crate::{
    config::{LyricsAuthMode, LyricsDisplayMode},
    security::lyrics::{CredentialScope, Secret},
};

const CALIBRATION: Duration = Duration::from_secs(3);
const SLOW_RETRY: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_millis(50);
const PING_INTERVAL: Duration = Duration::from_secs(15);

pub(super) struct Backoff {
    delays: &'static [u64],
    attempt: usize,
}

impl Backoff {
    pub(super) fn reconnect() -> Self {
        Self {
            delays: &[1, 2, 4, 8, 16, 30],
            attempt: 0,
        }
    }

    fn lyrics() -> Self {
        Self {
            delays: &[3, 6, 12, 24, 30],
            attempt: 0,
        }
    }

    pub(super) fn next(&mut self, multiplier: f64) -> Duration {
        let base = self.delays[self.attempt] as f64;
        self.attempt = (self.attempt + 1).min(self.delays.len() - 1);
        Duration::from_secs_f64((base * multiplier).min(SLOW_RETRY.as_secs_f64()))
    }

    pub(super) fn reset(&mut self) {
        self.attempt = 0;
    }
}

pub(super) fn publish(sender: &watch::Sender<Snapshot>, next: Snapshot) {
    sender.send_if_modified(|current| {
        if *current == next {
            return false;
        }
        *current = next;
        true
    });
}

pub(super) async fn run(
    scope: CredentialScope,
    token: Secret,
    bot_id: Option<String>,
    mode: LyricsDisplayMode,
    snapshots: &watch::Sender<Snapshot>,
    jitter: impl Fn() -> f64,
) {
    let auth_mode = scope.mode;
    let transport = match Transport::new(scope) {
        Ok(transport) => transport,
        Err(error) => {
            let phase = if error == Failure::UnsafeOrigin {
                Phase::UnsafeOrigin
            } else {
                Phase::Reconnecting
            };
            publish(snapshots, Snapshot::hidden(phase, true));
            return;
        }
    };
    let mut backoff = Backoff::reconnect();
    loop {
        publish(snapshots, Snapshot::hidden(Phase::Connecting, true));
        let failure = async {
            let bots: BotList = transport.get(&["api", "bot"], None, &token).await?;
            let bot = match bot_id.as_deref() {
                Some(id) if bots.bots.iter().any(|bot| bot.id == id) => id,
                Some(_) => return Err(Failure::MissingBot),
                None => match bots.bots.as_slice() {
                    [only] if !only.id.is_empty() => &only.id,
                    [] => return Err(Failure::MissingBot),
                    _ => return Err(Failure::SelectBot),
                },
            };
            let socket = if auth_mode == LyricsAuthMode::Session {
                let mut socket = transport.open_socket(&token).await?;
                wait_for_init(&mut socket).await?;
                Some(socket)
            } else {
                None
            };
            Connection {
                transport: &transport,
                token: &token,
                bot,
                mode,
                snapshots,
            }
            .run(socket, &mut backoff)
            .await
        }
        .await
        .expect_err("connection loop only finishes on failure");

        let (phase, delay) = match failure {
            Failure::Authentication => (Phase::AuthenticationRequired, None),
            Failure::UnsafeOrigin => (Phase::UnsafeOrigin, None),
            Failure::MissingBot => (Phase::BotUnavailable, Some(SLOW_RETRY)),
            Failure::SelectBot => (Phase::SelectBot, Some(SLOW_RETRY)),
            _ => (Phase::Reconnecting, Some(backoff.next(jitter()))),
        };
        tracing::debug!(reason = ?failure, retry_ms = delay.map(|delay| delay.as_millis() as u64), "歌词连接状态变更");
        publish(snapshots, Snapshot::hidden(phase, true));
        match delay {
            Some(delay) => time::sleep(delay).await,
            None => break,
        }
    }
}

async fn wait_for_init(socket: &mut Socket) -> Result<(), Failure> {
    time::timeout(IO_TIMEOUT, async {
        loop {
            if let Message::Text(text) = read_socket(socket).await? {
                if matches!(serde_json::from_str(&text), Ok(WsEvent::Init { .. })) {
                    return Ok(());
                }
            }
        }
    })
    .await
    .map_err(|_| Failure::Timeout)?
}

async fn poll_active<F: Future + Unpin>(request: &mut Option<F>) -> F::Output {
    match request.as_mut() {
        Some(request) => request.await,
        None => pending().await,
    }
}

async fn socket_message(socket: &mut Option<Socket>) -> Result<Message, Failure> {
    match socket.as_mut() {
        Some(socket) => read_socket(socket).await,
        None => pending().await,
    }
}

struct Connection<'a> {
    transport: &'a Transport,
    token: &'a Secret,
    bot: &'a str,
    mode: LyricsDisplayMode,
    snapshots: &'a watch::Sender<Snapshot>,
}

type Request<'a, T> = Option<BoxFuture<'a, (u64, Result<T, Failure>)>>;

impl Connection<'_> {
    async fn run(self, mut socket: Option<Socket>, backoff: &mut Backoff) -> Result<(), Failure> {
        let clock = Clock::new();
        let mut playback = Playback::new(self.bot.into());
        let mut ticks = time::interval(TICK);
        ticks.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        let mut next_calibration = Instant::now();
        let mut next_lyrics = Instant::now();
        let mut lyrics_backoff = Backoff::lyrics();
        let mut status_request: Request<'_, BotStatus> = None;
        let mut lyrics_request: Request<'_, LyricsBody> = None;
        let mut next_ping = Instant::now() + PING_INTERVAL;
        let mut ping_nonce = 0_u64;
        let mut pong_deadline: Option<Instant> = None;
        let mut track_epoch = playback.track_epoch;
        let mut last_valid_rest = Duration::ZERO;

        loop {
            let now = Instant::now();
            if track_epoch != playback.track_epoch {
                track_epoch = playback.track_epoch;
                lyrics_request = None;
                lyrics_backoff.reset();
                next_lyrics = now;
            }
            if let Some(track) = playback.playing_track_to_fetch() {
                if lyrics_request.is_none() && now >= next_lyrics {
                    let track = track.clone();
                    let epoch = playback.track_epoch;
                    lyrics_request = Some(Box::pin(async move {
                        (
                            epoch,
                            self.transport
                                .get(
                                    &["api", "music", "lyrics", &track.id],
                                    track.platform.as_deref(),
                                    self.token,
                                )
                                .await,
                        )
                    }));
                }
            } else {
                lyrics_request = None;
                lyrics_backoff.reset();
                next_lyrics = now;
            }

            if status_request.is_none() && now >= next_calibration {
                next_calibration = now + CALIBRATION;
                let revision = playback.revision;
                status_request = Some(Box::pin(async move {
                    (
                        revision,
                        self.transport
                            .get(&["api", "bot", self.bot], None, self.token)
                            .await,
                    )
                }));
            }

            tokio::select! {
                message = socket_message(&mut socket) => {
                    match message? {
                        Message::Text(text) => {
                            if let Ok(event) = serde_json::from_str(&text) {
                                if playback.ws(event, clock.now()) {
                                    next_calibration = Instant::now();
                                }
                                publish(self.snapshots, playback.project(clock.now(), self.mode));
                            }
                        }
                        Message::Pong(bytes) if bytes.as_ref() == ping_nonce.to_be_bytes() => {
                            pong_deadline = None;
                        }
                        _ => {}
                    }
                }
                (revision, result) = poll_active(&mut status_request) => {
                    status_request = None;
                    match result {
                        Ok(status) => {
                            let now = clock.now();
                            if playback.rest(revision, status, now) {
                                backoff.reset();
                                last_valid_rest = now;
                                publish(self.snapshots, playback.project(now, self.mode));
                            }
                        }
                        Err(Failure::Authentication) => return Err(Failure::Authentication),
                        Err(error) if revision == playback.revision || error == Failure::Timeout =>
                            return Err(error),
                        Err(_) => {}
                    }
                }
                (epoch, result) = poll_active(&mut lyrics_request) => {
                    lyrics_request = None;
                    match result {
                        Ok(body) => {
                            playback.set_lines(epoch, body.lines(self.token.as_str()));
                            publish(self.snapshots, playback.project(clock.now(), self.mode));
                        }
                        Err(error @ (Failure::Authentication | Failure::Timeout)) => return Err(error),
                        Err(_) => next_lyrics = Instant::now() + lyrics_backoff.next(1.0),
                    }
                }
                _ = ticks.tick() => {
                    let now = Instant::now();
                    if playback.stale(clock.now(), Duration::ZERO)
                        || clock.now().saturating_sub(last_valid_rest) >= super::playback::STALE_AFTER
                        || pong_deadline.is_some_and(|deadline| now >= deadline)
                    {
                        return Err(Failure::Timeout);
                    }
                    publish(self.snapshots, playback.project(clock.now(), self.mode));
                    if let Some(socket) = socket.as_mut().filter(|_| now >= next_ping) {
                        ping_nonce = ping_nonce.wrapping_add(1);
                        pong_deadline = Some(now + IO_TIMEOUT);
                        next_ping = now + PING_INTERVAL;
                        ping(socket, ping_nonce).await?;
                    }
                }
            }
        }
    }
}
