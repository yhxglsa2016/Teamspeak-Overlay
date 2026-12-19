use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;

use crate::config::LyricsDisplayMode;

pub(super) const STALE_AFTER: Duration = Duration::from_secs(9);

/// Explicit monotonic time input lets fixture tests drive the reducer without sleeps.
pub(super) struct Clock(Instant);

impl Clock {
    pub(super) fn new() -> Self {
        Self(Instant::now())
    }

    pub(super) fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    Disabled,
    NeedsConfiguration,
    NeedsCredential,
    UnsafeOrigin,
    Connecting,
    SelectBot,
    BotUnavailable,
    Idle,
    Paused,
    Playing,
    Reconnecting,
    AuthenticationRequired,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    pub(crate) status: Phase,
    pub(crate) has_credential: bool,
    pub(super) visible: bool,
    pub(super) primary: Option<String>,
    pub(super) secondary: Option<String>,
}

impl Snapshot {
    pub(super) fn hidden(status: Phase, has_credential: bool) -> Self {
        Self {
            status,
            has_credential,
            visible: false,
            primary: None,
            secondary: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct BotList {
    pub(super) bots: Vec<BotEntry>,
}

#[derive(Deserialize)]
pub(super) struct BotEntry {
    pub(super) id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BotStatus {
    pub(super) id: String,
    connected: bool,
    playing: bool,
    paused: bool,
    current_song: Option<Song>,
    elapsed: f64,
    effective_duration: Option<f64>,
}

#[derive(Deserialize)]
struct Song {
    id: String,
    platform: Option<String>,
    duration: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Track {
    pub(super) id: String,
    pub(super) platform: Option<String>,
}

impl Song {
    fn track(&self) -> Track {
        Track {
            id: self.id.clone(),
            platform: self.platform.clone(),
        }
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(super) enum WsEvent {
    Init {
        #[serde(rename = "bots")]
        _bots: Vec<BotEntry>,
    },
    StateChange {
        bot_id: String,
        status: BotStatus,
    },
    BotConnected {
        bot_id: String,
        status: BotStatus,
    },
    BotDisconnected {
        bot_id: String,
    },
    BotRemoved {
        bot_id: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
pub(super) struct LyricsBody {
    lyrics: Vec<Value>,
}

#[derive(Deserialize)]
pub(super) struct LyricLine {
    time: f64,
    text: String,
    translation: Option<String>,
    synced: Option<bool>,
}

impl LyricsBody {
    pub(super) fn lines(self, credential: &str) -> Vec<LyricLine> {
        fn acceptable(text: &str, credential: &str) -> bool {
            !text.trim().is_empty()
                && text.chars().take(513).count() <= 512
                && (credential.is_empty() || !text.contains(credential))
        }
        let mut lines: Vec<_> = self
            .lyrics
            .into_iter()
            .take(4096)
            .filter_map(|value| serde_json::from_value::<LyricLine>(value).ok())
            .filter(|line| {
                nonnegative(line.time)
                    && line.synced != Some(false)
                    && acceptable(&line.text, credential)
            })
            .map(|mut line| {
                line.translation = line.translation.filter(|text| acceptable(text, credential));
                line
            })
            .collect();
        // Stable ordering makes the last supplied line win for equal timestamps.
        lines.sort_by(|left, right| {
            left.time
                .partial_cmp(&right.time)
                .expect("validated timestamps")
        });
        lines.dedup_by(|later, earlier| {
            if later.time == earlier.time {
                std::mem::swap(later, earlier);
                true
            } else {
                false
            }
        });
        lines
    }
}

fn nonnegative(seconds: f64) -> bool {
    seconds.is_finite() && seconds >= 0.0
}

#[derive(Clone, Copy)]
struct Anchor {
    elapsed: f64,
    received_at: Duration,
    duration: Option<f64>,
}

impl Anchor {
    fn position(self, now: Duration) -> f64 {
        let position = self.elapsed + now.saturating_sub(self.received_at).as_secs_f64();
        self.duration
            .map_or(position, |duration| position.min(duration))
    }
}

pub(super) struct Playback {
    bot: String,
    status: Phase,
    track: Option<Track>,
    expected_track: Option<Track>,
    anchor: Option<Anchor>,
    last_calibration: Option<Duration>,
    rest_confirmed: bool,
    lines: Option<Vec<LyricLine>>,
    pub(super) revision: u64,
    pub(super) track_epoch: u64,
}

impl Playback {
    pub(super) fn new(bot: String) -> Self {
        Self {
            bot,
            status: Phase::Connecting,
            track: None,
            expected_track: None,
            anchor: None,
            last_calibration: None,
            rest_confirmed: false,
            lines: None,
            revision: 0,
            track_epoch: 0,
        }
    }

    fn change_track(&mut self, track: Option<Track>) {
        self.track = track;
        self.track_epoch += 1;
        self.lines = None;
        self.anchor = None;
    }

    pub(super) fn stale(&self, now: Duration, opened: Duration) -> bool {
        now.saturating_sub(self.last_calibration.unwrap_or(opened)) >= STALE_AFTER
    }

    pub(super) fn playing_track_to_fetch(&self) -> Option<&Track> {
        (self.status == Phase::Playing && self.lines.is_none())
            .then_some(self.track.as_ref())
            .flatten()
    }

    pub(super) fn set_lines(&mut self, epoch: u64, lines: Vec<LyricLine>) {
        if epoch == self.track_epoch && self.playing_track_to_fetch().is_some() {
            self.lines = Some(lines);
        }
    }

    /// A REST response is usable only for the target and the state revision
    /// captured when the request started.
    pub(super) fn rest(&mut self, revision: u64, state: BotStatus, now: Duration) -> bool {
        if revision != self.revision || state.id != self.bot || !nonnegative(state.elapsed) {
            return false;
        }
        if let Some(expected) = &self.expected_track {
            if state.connected
                && state.playing
                && !state.paused
                && state.current_song.as_ref().map(Song::track).as_ref() != Some(expected)
            {
                return false;
            }
        }
        self.expected_track = None;
        self.rest_confirmed = true;
        self.apply(state, now);
        true
    }

    /// Returns whether to coalesce an immediate REST confirmation.
    pub(super) fn ws(&mut self, event: WsEvent, now: Duration) -> bool {
        match event {
            WsEvent::Init { .. } => {
                self.restart_confirmation(Phase::Connecting);
                true
            }
            WsEvent::StateChange { bot_id, status } | WsEvent::BotConnected { bot_id, status }
                if bot_id == self.bot && status.id == self.bot =>
            {
                if !nonnegative(status.elapsed) {
                    return false;
                }
                self.revision += 1;
                if !self.rest_confirmed {
                    return true;
                }
                if status.connected && status.playing && !status.paused {
                    if let Some(song) = &status.current_song {
                        let track = song.track();
                        if self.track.as_ref() != Some(&track) || self.status != Phase::Playing {
                            if self.track.as_ref() != Some(&track) {
                                self.change_track(None);
                            }
                            self.expected_track = Some(track);
                            self.status = Phase::Connecting;
                            self.anchor = None;
                            return true;
                        }
                    }
                }
                self.expected_track = None;
                self.apply(status, now);
                false
            }
            WsEvent::BotDisconnected { bot_id } | WsEvent::BotRemoved { bot_id }
                if bot_id == self.bot =>
            {
                self.restart_confirmation(Phase::BotUnavailable);
                true
            }
            _ => false,
        }
    }

    fn restart_confirmation(&mut self, status: Phase) {
        self.revision += 1;
        self.change_track(None);
        self.expected_track = None;
        self.rest_confirmed = false;
        self.status = status;
    }

    fn apply(&mut self, state: BotStatus, now: Duration) {
        self.last_calibration = Some(now);
        let song = state.current_song.filter(|song| !song.id.is_empty());
        let phase = if !state.connected {
            Phase::BotUnavailable
        } else if state.paused {
            Phase::Paused
        } else if state.playing && song.is_some() {
            Phase::Playing
        } else {
            Phase::Idle
        };
        let track = if matches!(phase, Phase::Playing | Phase::Paused) {
            song.as_ref().map(Song::track)
        } else {
            None
        };
        if self.track != track {
            self.change_track(track);
        }
        let duration = state
            .effective_duration
            .filter(|value| nonnegative(*value))
            .or_else(|| {
                song.and_then(|song| song.duration)
                    .filter(|value| nonnegative(*value))
            });
        self.status = phase;
        self.anchor = (phase == Phase::Playing).then_some(Anchor {
            elapsed: state.elapsed,
            received_at: now,
            duration,
        });
    }

    pub(super) fn project(&self, now: Duration, mode: LyricsDisplayMode) -> Snapshot {
        let mut snapshot = Snapshot::hidden(self.status, true);
        let (Some(anchor), Some(lines)) = (self.anchor, self.lines.as_ref()) else {
            return snapshot;
        };
        let position = anchor.position(now);
        if anchor.duration.is_some_and(|end| position >= end) {
            return snapshot;
        }
        let next = lines.partition_point(|line| line.time <= position);
        if let Some(current) = next.checked_sub(1).and_then(|index| lines.get(index)) {
            snapshot.visible = true;
            snapshot.primary = Some(current.text.clone());
            if mode == LyricsDisplayMode::DoubleLine {
                snapshot.secondary = current
                    .translation
                    .clone()
                    .or_else(|| lines.get(next).map(|line| line.text.clone()));
            }
        }
        snapshot
    }
}
