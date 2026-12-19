//! 显式启用的 TS3 Release 验收采样。只写数字与固定的事件分类。

use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use tauri::WebviewWindow;

use crate::{
    domain::{
        SyncState, TalkStatus, VoiceCollectionDeltaEvent, VoiceCollectionDeltaKind,
        VoiceDeltaEvent, VoiceDeltaKind,
    },
    window_auth::WindowRole,
};

use super::{CollectionVoiceEvent, VoiceEvent};

const MAX_RECORDS: u32 = 100_000;
static OUTPUT: OnceLock<Mutex<Output>> = OnceLock::new();

struct Output {
    file: File,
    remaining: u32,
}

pub(crate) fn initialize() {
    let Some(path) = std::env::var_os("TS_OVERLAY_PERF_FILE").map(PathBuf::from) else {
        return;
    };
    if path.is_absolute() {
        if let Ok(mut file) = OpenOptions::new().write(true).create_new(true).open(path) {
            if writeln!(file, "point,seq,kind,elapsed_us,members,received_us").is_ok() {
                let _ = OUTPUT.set(Mutex::new(Output {
                    file,
                    remaining: MAX_RECORDS,
                }));
                return;
            }
        }
    }
    tracing::warn!("无法创建性能采样文件");
}

fn record(line: std::fmt::Arguments<'_>) -> io::Result<()> {
    let Some(mut output) = OUTPUT.get().and_then(|lock| lock.lock().ok()) else {
        return Err(io::Error::other("性能采样未启用"));
    };
    if output.remaining == 0 {
        return Err(io::Error::other("性能采样达到记录上限"));
    }
    output.remaining -= 1;
    output.file.write_fmt(line)
}

#[derive(Clone, Copy)]
pub(crate) struct Receipt {
    start: Instant,
    unix_us: u64,
}

impl Receipt {
    pub(crate) fn capture() -> Option<Self> {
        OUTPUT.get()?;
        Some(Self {
            start: Instant::now(),
            unix_us: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_micros() as u64,
        })
    }

    pub(crate) fn observe(self, seq: u64, publish: impl FnOnce()) {
        PROBE.sync_scope(
            Probe {
                seq,
                receipt: self,
                event: std::cell::Cell::new(None),
            },
            || {
                publish();
                PROBE.with(|probe| {
                    if let Some((kind, members)) = probe.event.get() {
                        let elapsed = self.start.elapsed().as_micros();
                        let _ = record(format_args!(
                            "store,{seq},{kind},{elapsed},{members},{}\n",
                            self.unix_us
                        ));
                    }
                });
            },
        );
    }
}

struct Probe {
    seq: u64,
    receipt: Receipt,
    event: std::cell::Cell<Option<(&'static str, usize)>>,
}

tokio::task_local! {
    static PROBE: Probe;
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FrameProbe {
    seq: u64,
    received_us: u64,
}

#[derive(Clone, Serialize)]
pub(super) struct MeasuredDelta<'a> {
    #[serde(flatten)]
    pub delta: &'a VoiceDeltaEvent,
    #[serde(rename = "perfFrame")]
    pub frame: FrameProbe,
}

#[derive(Clone, Serialize)]
pub(super) struct MeasuredCollectionDelta<'a> {
    #[serde(flatten)]
    pub delta: &'a VoiceCollectionDeltaEvent,
    #[serde(rename = "perfFrame")]
    pub frame: FrameProbe,
}

pub(super) fn observe_store(event: VoiceEvent<'_>) -> Option<FrameProbe> {
    match event {
        VoiceEvent::Snapshot { snapshot, .. } if snapshot.sync_state == SyncState::Ready => {
            observe("snapshot", snapshot.members.len())
        }
        VoiceEvent::Delta { delta, .. } => {
            use VoiceDeltaKind::*;
            let kind = match delta.kind {
                TalkChanged => talk_kind(delta.patch.as_ref().and_then(|patch| patch.talk_status)),
                MemberJoined | MemberLeft => "roster",
                MemberUpdated => "update",
            };
            observe(kind, 0)
        }
        _ => None,
    }
}

pub(super) fn observe_collection(event: CollectionVoiceEvent<'_>) -> Option<FrameProbe> {
    match event {
        CollectionVoiceEvent::Collection { event, .. } => {
            if let [group] = event.added_groups.as_slice() {
                if group.snapshot.sync_state == SyncState::Ready {
                    return observe("snapshot", group.snapshot.members.len());
                }
            }
            None
        }
        CollectionVoiceEvent::Snapshot { event, .. }
            if event.group.snapshot.sync_state == SyncState::Ready =>
        {
            observe("snapshot", event.group.snapshot.members.len())
        }
        CollectionVoiceEvent::Delta { event, .. } => {
            use VoiceCollectionDeltaKind::*;
            let kind = match event.kind {
                TalkChanged => talk_kind(event.patch.as_ref().and_then(|patch| patch.talk_status)),
                MemberJoined | MemberLeft => "roster",
                GroupUpdated | MemberUpdated => "update",
            };
            observe(kind, 0)
        }
        _ => None,
    }
}

fn talk_kind(status: Option<TalkStatus>) -> &'static str {
    if status == Some(TalkStatus::Talking) {
        "talk_start"
    } else {
        "talk"
    }
}

fn observe(kind: &'static str, members: usize) -> Option<FrameProbe> {
    // The scope is installed only by a receipt captured with instrumentation enabled.
    PROBE
        .try_with(|probe| {
            probe.event.set(Some((kind, members)));
            (kind == "talk_start").then_some(FrameProbe {
                seq: probe.seq,
                received_us: probe.receipt.unix_us,
            })
        })
        .ok()
        .flatten()
}

#[tauri::command]
pub(crate) fn record_perf_frame(
    window: WebviewWindow,
    seq: u64,
    elapsed_us: u64,
) -> Result<(), String> {
    WindowRole::OverlayVoice.require(window.label())?;
    if seq == 0 || seq > 9_007_199_254_740_991 || elapsed_us > 5_000_000 {
        return Err("性能帧数据无效".into());
    }
    record(format_args!("frame,{seq},talk_start,{elapsed_us},0,\n"))
        .map_err(|_| "性能帧数据未写入".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collection_talk_start_observes_store_and_preserves_the_group_cursor_on_the_wire() {
        let delta: VoiceCollectionDeltaEvent = serde_json::from_value(serde_json::json!({
            "viewEpoch": "2",
            "collectionRevision": "3",
            "key": { "source": "ts3", "connectionId": "7" },
            "sessionId": "11",
            "revision": "13",
            "sequence": "17",
            "kind": "talk_changed",
            "memberId": "42",
            "patch": { "talkStatus": "talking" },
            "timestampMs": 123,
        }))
        .unwrap();
        fn event(delta: &VoiceCollectionDeltaEvent) -> CollectionVoiceEvent<'_> {
            CollectionVoiceEvent::Delta {
                event: delta,
                has_valid_data: true,
            }
        }
        assert!(observe_collection(event(&delta)).is_none());
        assert!(serde_json::to_value(&delta)
            .unwrap()
            .get("perfFrame")
            .is_none());

        PROBE.sync_scope(
            Probe {
                seq: 19,
                receipt: Receipt {
                    start: Instant::now(),
                    unix_us: 123_000,
                },
                event: std::cell::Cell::new(None),
            },
            || {
                let frame = observe_collection(event(&delta)).unwrap();
                let measured = serde_json::to_value(MeasuredCollectionDelta {
                    delta: &delta,
                    frame,
                })
                .unwrap();
                assert_eq!(
                    measured["perfFrame"],
                    serde_json::json!({ "seq": 19, "receivedUs": 123000 })
                );
                assert_eq!(
                    serde_json::from_value::<VoiceCollectionDeltaEvent>(measured).unwrap(),
                    delta
                );
                PROBE.with(|probe| assert_eq!(probe.event.get(), Some(("talk_start", 0))));

                let mut silent = delta.clone();
                silent.patch.as_mut().unwrap().talk_status = Some(TalkStatus::Silent);
                assert!(observe_collection(event(&silent)).is_none());
                PROBE.with(|probe| assert_eq!(probe.event.get(), Some(("talk", 0))));
            },
        );
    }
}
