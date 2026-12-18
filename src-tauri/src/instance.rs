use tauri::{AppHandle, Manager};

use crate::window_auth::MAIN;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MainAction {
    Show,
    Restore,
    Focus,
}

fn secondary_launch_actions(main_exists: bool) -> &'static [MainAction] {
    if main_exists {
        &[MainAction::Show, MainAction::Restore, MainAction::Focus]
    } else {
        &[]
    }
}

pub fn activate_existing_main(app: &AppHandle) {
    if crate::is_shutting_down(app) {
        return;
    }
    let main = app.get_webview_window(MAIN);
    let actions = secondary_launch_actions(main.is_some());
    if let Some(window) = main {
        for action in actions {
            let result = match action {
                MainAction::Show => window.show(),
                MainAction::Restore => window.unminimize(),
                MainAction::Focus => window.set_focus(),
            };
            if result.is_err() {
                tracing::warn!(?action, "唤起现有设置窗口失败");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secondary_launch_shows_restores_and_focuses_existing_main() {
        assert_eq!(
            secondary_launch_actions(true),
            [MainAction::Show, MainAction::Restore, MainAction::Focus],
        );
    }

    #[test]
    fn secondary_launch_with_no_main_window_has_no_action() {
        assert!(secondary_launch_actions(false).is_empty());
    }
}
