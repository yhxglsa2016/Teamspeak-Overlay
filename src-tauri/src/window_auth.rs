use thiserror::Error;

pub const MAIN: &str = "main";
pub const OVERLAY_LYRICS: &str = "overlay-lyrics";
pub const OVERLAY_VOICE: &str = "overlay-voice";

#[derive(Clone, Copy)]
pub enum WindowRole {
    Main,
    OverlayVoice,
    OverlayLyrics,
}

#[derive(Debug, PartialEq, Error)]
#[error("此窗口没有执行该操作的权限")]
pub struct WindowAccessDenied;

impl WindowRole {
    pub fn require(self, label: &str) -> Result<(), WindowAccessDenied> {
        let allowed = match self {
            Self::Main => MAIN,
            Self::OverlayVoice => OVERLAY_VOICE,
            Self::OverlayLyrics => OVERLAY_LYRICS,
        };
        if label == allowed {
            Ok(())
        } else {
            Err(WindowAccessDenied)
        }
    }
}

impl From<WindowAccessDenied> for String {
    fn from(error: WindowAccessDenied) -> Self {
        error.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_accept_only_their_own_exact_labels() {
        for (role, allowed, forbidden) in [
            (WindowRole::Main, MAIN, OVERLAY_VOICE),
            (WindowRole::OverlayVoice, OVERLAY_VOICE, MAIN),
        ] {
            assert_eq!(role.require(allowed), Ok(()));
            for label in [forbidden, "overlay-lyrics", "", "Main", "main-preview"] {
                assert_eq!(role.require(label), Err(WindowAccessDenied));
            }
        }
    }
}
