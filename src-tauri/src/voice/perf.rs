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
    domain::{SyncState, TalkStatus, VoiceDeltaEvent, VoiceDeltaKind},
    window_auth::WindowRole,
};

use super::VoiceEvent;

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

pub(super) fn observe_store(event: VoiceEvent<'_>) -> Option<FrameProbe> {
    OUTPUT.get()?;
    PROBE
        .try_with(|probe| {
            match event {
                VoiceEvent::Snapshot { snapshot, .. }
                    if snapshot.sync_state == SyncState::Ready =>
                {
                    probe.event.set(Some(("snapshot", snapshot.members.len())));
                }
                VoiceEvent::Delta { delta, .. } => {
                    let kind = match delta.kind {
                        VoiceDeltaKind::TalkChanged
                            if delta.patch.as_ref().and_then(|patch| patch.talk_status)
                                == Some(TalkStatus::Talking) =>
                        {
                            "talk_start"
                        }
                        VoiceDeltaKind::TalkChanged => "talk",
                        VoiceDeltaKind::MemberJoined | VoiceDeltaKind::MemberLeft => "roster",
                        VoiceDeltaKind::MemberUpdated => "update",
                    };
                    probe.event.set(Some((kind, 0)));
                    if kind == "talk_start" {
                        return Some(FrameProbe {
                            seq: probe.seq,
                            received_us: probe.receipt.unix_us,
                        });
                    }
                }
                _ => {}
            }
            None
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
