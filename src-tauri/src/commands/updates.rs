use std::time::Duration;

use crate::window_auth::WindowRole;
use reqwest::{redirect::Policy, Client, StatusCode};
use serde::{Deserialize, Serialize};
use tauri::WebviewWindow;

const REPOSITORY: &str = "https://github.com/yhxglsa2016/Teamspeak-Overlay";
const RELEASES: &str = "https://api.github.com/repos/yhxglsa2016/Teamspeak-Overlay/releases";
const INVALID: &str = "GitHub 发布信息不完整，请稍后重试。";
const NETWORK: &str = "无法连接 GitHub，请检查网络后重试。";
const PAGE_SIZE: usize = 50;
const MAX_PAGES: usize = 10;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    latest_version: String,
    update_available: bool,
    notes: String,
    installer_sha256: Option<String>,
    plugin_sha256: Option<String>,
}

type Version = [u64; 3];

fn version(text: &str) -> Option<Version> {
    let mut fields = text.split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        let field = fields.next()?;
        if !field.bytes().all(|byte| byte.is_ascii_digit())
            || (field.len() > 1 && field.starts_with('0'))
        {
            return None;
        }
        *number = field.parse().ok()?;
    }
    fields.next().is_none().then_some(numbers)
}

fn scan_page(page: &[u8], best: &mut Option<(Version, Release)>) -> Result<bool, &'static str> {
    let releases: Vec<Release> = serde_json::from_slice(page).map_err(|_| INVALID)?;
    let more = releases.len() == PAGE_SIZE;
    for item in releases {
        if item.draft || item.prerelease {
            continue;
        }
        if let Some(n) = item.tag_name.strip_prefix('v').and_then(version) {
            if best.as_ref().is_none_or(|(previous, _)| n > *previous) {
                *best = Some((n, item));
            }
        }
    }
    Ok(more)
}

fn checksum(text: &str, paths: &[&str]) -> Option<String> {
    let mut found = None;
    for line in text.lines() {
        let Some((hash, path)) = line.split_once(' ') else {
            continue;
        };
        let path = path.trim_start().trim_start_matches('*');
        if paths.contains(&path) {
            if found.is_some() || hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            found = Some(hash.to_ascii_lowercase());
        }
    }
    found
}

impl UpdateInfo {
    fn from_release((number, release): (Version, Release), current: Version) -> Self {
        Self {
            latest_version: release.tag_name[1..].to_owned(),
            update_available: number > current,
            notes: release.body.unwrap_or_default(),
            installer_sha256: None,
            plugin_sha256: None,
        }
    }

    fn apply_checksums(&mut self, manifest: &str) {
        let file = format!("TeamSpeak Overlay_{}_x64-setup.exe", self.latest_version);
        self.installer_sha256 = checksum(
            manifest,
            &[
                &format!("src-tauri/target/release/bundle/nsis/{file}"),
                &file,
                &file.replace(' ', "."),
            ],
        );
        self.plugin_sha256 = checksum(
            manifest,
            &[
                "ts3-plugin/ts_overlay_bridge.ts3_plugin",
                "ts_overlay_bridge.ts3_plugin",
            ],
        );
    }
}

fn status_error(status: StatusCode) -> &'static str {
    match status {
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => {
            "GitHub 访问受限或请求次数已达上限，请稍后重试。"
        }
        _ => NETWORK,
    }
}

async fn fetch(client: &Client, url: String, limit: usize) -> Result<Vec<u8>, &'static str> {
    let mut response = client.get(url).send().await.map_err(|_| NETWORK)?;
    if response.status() != StatusCode::OK {
        return Err(status_error(response.status()));
    }
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(INVALID);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
        if chunk.len() > limit - bytes.len() {
            return Err(INVALID);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn latest(client: &Client) -> Result<Option<UpdateInfo>, &'static str> {
    let mut best = None;
    for page in 1..=MAX_PAGES {
        let url = format!("{RELEASES}?per_page={PAGE_SIZE}&page={page}");
        let data = fetch(client, url, 2 * 1024 * 1024).await?;
        if !scan_page(&data, &mut best)? {
            let current = version(env!("CARGO_PKG_VERSION")).ok_or(INVALID)?;
            return Ok(best.map(|item| UpdateInfo::from_release(item, current)));
        }
    }
    // 避免部分结果误报“没有更新”。
    Err(INVALID)
}

#[tauri::command]
pub async fn check_for_updates(window: WebviewWindow) -> Result<Option<UpdateInfo>, String> {
    WindowRole::Main.require(window.label())?;
    let client = Client::builder()
        .user_agent("TeamSpeak-Overlay")
        .https_only(true)
        .redirect(Policy::custom(|attempt| {
            let target = attempt.url();
            if attempt.previous().len() <= 2
                && target.scheme() == "https"
                && target.host_str() == Some("release-assets.githubusercontent.com")
                && target.port().is_none()
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .timeout(Duration::from_secs(6))
        .build()
        .map_err(|_| NETWORK)?;
    let mut info = tokio::time::timeout(Duration::from_secs(12), latest(&client))
        .await
        .map_err(|_| NETWORK)??;
    if let Some(item) = info.as_mut().filter(|item| item.update_available) {
        let url = format!(
            "{REPOSITORY}/releases/download/v{}/SHA256SUMS.txt",
            item.latest_version
        );
        if let Ok(data) = fetch(&client, url, 32 * 1024).await {
            if let Ok(text) = std::str::from_utf8(&data) {
                item.apply_checksums(text);
            }
        }
    }
    Ok(info)
}

fn release_url(label: &str, number: &str) -> Result<String, String> {
    WindowRole::Main.require(label)?;
    version(number).ok_or(INVALID)?;
    Ok(format!("{REPOSITORY}/releases/tag/v{number}"))
}

#[tauri::command]
pub fn open_release_page(window: WebviewWindow, version: String) -> Result<(), String> {
    let url = release_url(window.label(), &version)?;
    super::bridge::shell_open(url.as_ref())
        .map_err(|_| "无法打开 GitHub，请检查系统默认浏览器设置。".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_strict_stable_tags_survive_across_pages() {
        let mut best = None;
        let item = |tag: &str| json!({"tag_name":tag, "draft":false, "prerelease":false});
        let first = vec![item("v1.9.1"); PAGE_SIZE];
        assert!(scan_page(&serde_json::to_vec(&first).unwrap(), &mut best).unwrap());
        let mut second = vec![item("v1.10.0"), item("v3.0.0"), item("v4.0.0")];
        second[1]["draft"] = json!(true);
        second[2]["prerelease"] = json!(true);
        for bad in [
            "2.0.0",
            "v2.0.0-rc.6",
            "v3.0.1+build",
            "V2.0.0",
            "v3.0.00",
            "v+2.1.0",
            "v3.1",
            "v2.1.1.1",
            "v2.0.0-beta",
        ] {
            second.push(item(bad));
        }
        assert!(!scan_page(&serde_json::to_vec(&second).unwrap(), &mut best).unwrap());
        let winner = best.unwrap();
        assert_eq!(winner.0, [1, 10, 0]);
        let info = UpdateInfo::from_release(winner, [1, 10, 0]);
        assert!(!info.update_available);
        assert_eq!(info.latest_version, "1.10.0");
        assert_eq!(scan_page(b"{}", &mut None), Err(INVALID));
    }

    #[test]
    fn checksums_are_exact_versioned_and_unambiguous() {
        let mut best = None;
        scan_page(
            br#"[{"tag_name":"v2.0.0","draft":false,"prerelease":false}]"#,
            &mut best,
        )
        .unwrap();
        let mut info = UpdateInfo::from_release(best.unwrap(), [1, 99, 99]);
        assert!(info.update_available);
        let hash = "a".repeat(64);
        let lines = format!("{hash}  src-tauri/target/release/bundle/nsis/TeamSpeak Overlay_2.0.0_x64-setup.exe\r\n{hash}  ts3-plugin/ts_overlay_bridge.ts3_plugin\r\n");
        info.apply_checksums(&lines);
        assert_eq!(info.installer_sha256.as_ref(), Some(&hash));
        assert_eq!(info.plugin_sha256.as_ref(), Some(&hash));
        info.apply_checksums(&lines.repeat(2));
        assert!(info.installer_sha256.is_none() && info.plugin_sha256.is_none());
        info.apply_checksums(
            &lines
                .replace("2.0.0", "1.0.0")
                .replace("ts3-plugin/", "wrong/"),
        );
        assert!(info.installer_sha256.is_none() && info.plugin_sha256.is_none());
        assert!(checksum("invalid  file", &["file"]).is_none());
    }

    #[test]
    fn download_target_is_fixed_and_rate_limits_are_readable() {
        assert_eq!(
            release_url("main", "1.10.0").unwrap(),
            format!("{REPOSITORY}/releases/tag/v1.10.0")
        );
        for bad in [
            "../issues",
            "1.1.0?ref=x",
            "https://example.org",
            "1.1.0-rc.1",
        ] {
            assert!(release_url("main", bad).is_err());
        }
        for label in ["overlay-voice", "overlay-lyrics", "Main"] {
            assert!(release_url(label, "1.2.0").is_err());
        }
        assert_eq!(
            status_error(StatusCode::FORBIDDEN),
            status_error(StatusCode::TOO_MANY_REQUESTS)
        );
        assert!(status_error(StatusCode::FORBIDDEN).contains("上限"));
    }
}
