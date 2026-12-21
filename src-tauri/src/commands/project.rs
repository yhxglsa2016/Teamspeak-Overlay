use crate::window_auth::{WindowAccessDenied, WindowRole};
use serde::Deserialize;
use tauri::WebviewWindow;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProjectLink {
    Repository,
    Issues,
}

fn project_url(label: &str, target: ProjectLink) -> Result<&'static str, WindowAccessDenied> {
    WindowRole::Main.require(label)?;
    Ok(match target {
        ProjectLink::Repository => "https://github.com/yhxglsa2016/Teamspeak-Overlay",
        ProjectLink::Issues => "https://github.com/yhxglsa2016/Teamspeak-Overlay/issues",
    })
}

#[tauri::command]
pub fn open_project_link(window: WebviewWindow, target: ProjectLink) -> Result<(), String> {
    let url = project_url(window.label(), target)?;
    super::bridge::shell_open(url.as_ref())
        .map_err(|_| "无法打开 GitHub，请检查系统默认浏览器设置。".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window_auth::{MAIN, OVERLAY_LYRICS, OVERLAY_VOICE};

    #[test]
    fn only_main_can_open_the_two_fixed_project_pages() {
        for (target, suffix) in [("repository", ""), ("issues", "/issues")] {
            let parse = || serde_json::from_value(serde_json::json!(target)).unwrap();
            assert_eq!(
                project_url(MAIN, parse()).unwrap(),
                format!("https://github.com/yhxglsa2016/Teamspeak-Overlay{suffix}")
            );
            for label in [OVERLAY_LYRICS, OVERLAY_VOICE, "Main", ""] {
                assert_eq!(project_url(label, parse()), Err(WindowAccessDenied));
            }
        }
        for raw in ["https://example.org", "file:///C:/", "issues/new", ""] {
            assert!(serde_json::from_value::<ProjectLink>(serde_json::json!(raw)).is_err());
        }
    }
}
