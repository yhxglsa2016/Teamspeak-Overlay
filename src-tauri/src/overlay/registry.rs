use serde::{Deserialize, Serialize};

use crate::window_auth::OVERLAY_VOICE;

pub const OVERLAY_LYRICS: &str = "overlay-lyrics";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OverlayId {
    Voice,
    Lyrics,
}

impl OverlayId {
    pub const fn window_label(self) -> &'static str {
        match self {
            Self::Voice => OVERLAY_VOICE,
            Self::Lyrics => OVERLAY_LYRICS,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OverlayKind {
    Voice,
    Lyrics,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayDescriptor {
    pub id: OverlayId,
    pub kind: OverlayKind,
    pub window_label: &'static str,
    pub title: &'static str,
    pub implemented: bool,
    pub window_created: bool,
}

#[derive(Clone, Debug)]
pub struct OverlayRegistry {
    descriptors: Vec<OverlayDescriptor>,
}

impl Default for OverlayRegistry {
    fn default() -> Self {
        Self {
            descriptors: vec![
                OverlayDescriptor {
                    id: OverlayId::Voice,
                    kind: OverlayKind::Voice,
                    window_label: OverlayId::Voice.window_label(),
                    title: "语音悬浮窗",
                    implemented: true,
                    window_created: true,
                },
                OverlayDescriptor {
                    id: OverlayId::Lyrics,
                    kind: OverlayKind::Lyrics,
                    window_label: OverlayId::Lyrics.window_label(),
                    title: "歌词悬浮窗（v2.0 预留）",
                    implemented: false,
                    window_created: false,
                },
            ],
        }
    }
}

impl OverlayRegistry {
    pub fn list(&self) -> &[OverlayDescriptor] {
        &self.descriptors
    }

    pub fn get(&self, id: OverlayId) -> Option<&OverlayDescriptor> {
        self.descriptors.iter().find(|entry| entry.id == id)
    }

    pub fn can_create_window(&self, id: OverlayId) -> bool {
        self.get(id).is_some_and(|entry| entry.implemented)
    }
}
