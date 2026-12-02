use crate::settings;
use serde::Serialize;
use std::sync::Mutex;
use std::time::Duration;
use tauri::menu::MenuItem;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_updater::UpdaterExt;

const INITIAL_CHECK_DELAY: Duration = Duration::from_secs(10);
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const SILENT_CHECK_TIMEOUT: Duration = Duration::from_secs(10);
/// 清单里的平台 URL 仍指向 GitHub，旧客户端继续从那里下载。
const GITHUB_RELEASES: &str = "https://github.com/dengcb/weixin-reader-desktop/releases/download";
/// 当前客户端核对 GitHub 地址后，改从这里下载同一文件。
const UPDATE_CDN: &str = "https://cdn.dengcb.net/reader";
// 静默下载放 10 分钟：安装包早已不是 3MB 量级，30 秒在慢网络下每 24h 必超时
// 中止（2026-11 审计 R-P2-5）；检查超时仍保持 10 秒。
const SILENT_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MANUAL_CHECK_TIMEOUT: Duration = Duration::from_secs(15);

fn auto_update_enabled(settings: &serde_json::Value) -> bool {
    settings
        .get("global")
        .and_then(|global| global.get("autoUpdate"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true)
}

fn formal_version(version: &str) -> bool {
    let mut parts = version.split('.');
    (0..3).all(|_| {
        parts
            .next()
            .is_some_and(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    }) && parts.next().is_none()
}

fn host_updater_platform() -> String {
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

fn updater_asset_name(version: &str, platform: &str) -> Option<String> {
    let suffix = match platform {
        "darwin-aarch64" => "macos-aarch64.app.tar.gz",
        "darwin-x86_64" => "macos-x86_64.app.tar.gz",
        "windows-x86_64" => "windows-x86_64-setup.exe",
        "windows-aarch64" => "windows-aarch64-setup.exe",
        _ => return None,
    };
    Some(format!("weixin-reader-{version}-{suffix}"))
}

/// 清单必须宣布官方 GitHub 资产；返回同一文件在 R2 上的地址。
fn cdn_download_url(
    raw: &serde_json::Value,
    version: &str,
    platform: &str,
) -> Result<String, &'static str> {
    if !formal_version(version) {
        return Err("更新版本号无效");
    }
    let name = updater_asset_name(version, platform).ok_or("不支持的更新平台")?;
    let expected = format!("{GITHUB_RELEASES}/v{version}/{name}");
    if raw["platforms"][platform]["url"].as_str() != Some(expected.as_str()) {
        return Err("更新包地址与官方发布不一致");
    }
    Ok(format!("{UPDATE_CDN}/v{version}/{name}"))
}

fn prepare_cdn_update(update: &mut tauri_plugin_updater::Update) -> Result<(), String> {
    let platform = host_updater_platform();
    let mirror = cdn_download_url(&update.raw_json, &update.version, &platform)?;
    let name = updater_asset_name(&update.version, &platform).ok_or("不支持的更新平台")?;
    let expected = format!("{GITHUB_RELEASES}/v{}/{name}", update.version);
    if update.download_url.as_str() != expected {
        return Err("更新包地址与官方发布不一致".into());
    }
    update.download_url = mirror.parse().map_err(|_| "镜像地址无效".to_string())?;
    Ok(())
}

// State to hold the menu item for updating text
pub struct MenuState<R: Runtime> {
    pub check_update_item: Mutex<Option<MenuItem<R>>>,
}

// State to track if update is downloaded
pub struct UpdateState {
    pub downloaded: Mutex<bool>,
}

#[derive(Serialize, Clone)]
pub struct UpdateInfo {
    pub has_update: bool,
    pub version: String,
    pub body: String,
}

pub(crate) fn github_channel<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.config()
        .plugins
        .0
        .get("distribution")
        .and_then(|value| value.get("channel"))
        .and_then(|channel| channel.as_str())
        == Some("github")
}

pub fn init<R: Runtime>(app: &AppHandle<R>) {
    app.manage(UpdateState {
        downloaded: Mutex::new(false),
    });

    if !github_channel(app) {
        return;
    }
    // Linux 仅手动更新（deb 覆盖安装）：不启动后台 updater 循环，
    // 避免对不含 Linux 平台的更新清单空转/误报。
    #[cfg(target_os = "linux")]
    {
        return;
    }
    let app_handle = app.clone();

    // Spawn background task
    tauri::async_runtime::spawn(async move {
        // Wait longer for menu to be fully initialized
        // MenuManager needs ~3 seconds, so we wait 10 seconds to be safe
        tokio::time::sleep(INITIAL_CHECK_DELAY).await;

        loop {
            check_silent(&app_handle).await;
            // Check every 24 hours
            tokio::time::sleep(UPDATE_CHECK_INTERVAL).await;
        }
    });
}

// Silent check (Background)
async fn check_silent<R: Runtime>(app: &AppHandle<R>) {
    // 1. Check settings
    let settings = settings::read_settings(app).unwrap_or_else(|_| settings::default_settings());
    let auto_update = auto_update_enabled(&settings);

    if !auto_update {
        return;
    }

    // 2. Check update with timeout protection
    if let Ok(updater) = app.updater_builder().build() {
        // Add 10 second timeout to prevent hanging on network issues
        let check_result = tokio::time::timeout(SILENT_CHECK_TIMEOUT, updater.check()).await;

        match check_result {
            Ok(Ok(Some(mut update))) => {
                log::info!(target: "update", "Found silent update: v{}", update.version);
                if let Err(error) = prepare_cdn_update(&mut update) {
                    log::warn!(target: "update", "拒绝非官方更新地址: {error}");
                    return;
                }
                // Disable menu item during download
                if let Some(menu_state) = app.try_state::<MenuState<R>>() {
                    if let Ok(guard) = menu_state.check_update_item.lock() {
                        if let Some(item) = guard.as_ref() {
                            let _ = item.set_enabled(false);
                            let _ = item.set_text("正在下载更新...");
                        }
                    }
                }
                // Found update, download it with timeout
                let download_result = tokio::time::timeout(
                    SILENT_DOWNLOAD_TIMEOUT,
                    update.download_and_install(|_, _| {}, || {}),
                )
                .await;

                match download_result {
                    Ok(Ok(())) => {
                        log::info!(target: "update", "Auto-update downloaded and installed (pending restart)");
                        // Mark as downloaded
                        if let Some(state) = app.try_state::<UpdateState>() {
                            *state.downloaded.lock().unwrap() = true;
                        }
                        // Update Menu Text and re-enable
                        if let Some(menu_state) = app.try_state::<MenuState<R>>() {
                            if let Ok(guard) = menu_state.check_update_item.lock() {
                                if let Some(item) = guard.as_ref() {
                                    let _ = item.set_text("重启并安装");
                                    let _ = item.set_enabled(true);
                                    log::info!(target: "update", "Menu updated to '重启并安装' and enabled");
                                }
                            }
                        }
                    }
                    Ok(Err(e)) => {
                        log::warn!(target: "update", "Auto-update failed: {}", e);
                        // Re-enable menu on error
                        if let Some(menu_state) = app.try_state::<MenuState<R>>() {
                            if let Ok(guard) = menu_state.check_update_item.lock() {
                                if let Some(item) = guard.as_ref() {
                                    let _ = item.set_text("检查更新...");
                                    let _ = item.set_enabled(true);
                                }
                            }
                        }
                    }
                    Err(_) => {
                        log::warn!(target: "update", "Auto-update download timed out");
                        // Re-enable menu on timeout
                        if let Some(menu_state) = app.try_state::<MenuState<R>>() {
                            if let Ok(guard) = menu_state.check_update_item.lock() {
                                if let Some(item) = guard.as_ref() {
                                    let _ = item.set_text("检查更新...");
                                    let _ = item.set_enabled(true);
                                }
                            }
                        }
                    }
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(e)) => log::warn!(target: "update", "Failed to check update: {}", e),
            Err(_) => log::warn!(target: "update", "Update check timed out (network issue)"),
        }
    }
}

// Manual Check (Command)
#[tauri::command]
pub async fn check_update_manual<R: Runtime>(app: AppHandle<R>) -> Result<UpdateInfo, String> {
    if !github_channel(&app) {
        return Err("请在 Microsoft Store 中检查应用更新".into());
    }
    // Disable menu during check
    if let Some(menu_state) = app.try_state::<MenuState<R>>() {
        if let Ok(guard) = menu_state.check_update_item.lock() {
            if let Some(item) = guard.as_ref() {
                let _ = item.set_enabled(false);
                let _ = item.set_text("正在检测更新...");
            }
        }
    }

    let updater = app.updater_builder().build().map_err(|e| e.to_string())?;

    // Add 15 second timeout for manual check
    let check_result = tokio::time::timeout(MANUAL_CHECK_TIMEOUT, updater.check()).await;

    match check_result {
        Ok(Ok(Some(update))) => {
            // Update Menu Text to indicate update is available
            if let Some(menu_state) = app.try_state::<MenuState<R>>() {
                if let Ok(guard) = menu_state.check_update_item.lock() {
                    if let Some(item) = guard.as_ref() {
                        let _ = item.set_text("发现新版本");
                        let _ = item.set_enabled(true);
                    }
                }
            }

            Ok(UpdateInfo {
                has_update: true,
                version: update.version,
                body: update.body.unwrap_or_default(),
            })
        }
        Ok(Ok(None)) => {
            // Re-enable menu when no update
            if let Some(menu_state) = app.try_state::<MenuState<R>>() {
                if let Ok(guard) = menu_state.check_update_item.lock() {
                    if let Some(item) = guard.as_ref() {
                        let _ = item.set_text("检查更新...");
                        let _ = item.set_enabled(true);
                    }
                }
            }
            // Get current version
            let version = app.package_info().version.to_string();
            Ok(UpdateInfo {
                has_update: false,
                version,
                body: String::new(),
            })
        }
        Ok(Err(e)) => {
            // Re-enable menu on error
            if let Some(menu_state) = app.try_state::<MenuState<R>>() {
                if let Ok(guard) = menu_state.check_update_item.lock() {
                    if let Some(item) = guard.as_ref() {
                        let _ = item.set_text("检查更新...");
                        let _ = item.set_enabled(true);
                    }
                }
            }
            Err(e.to_string())
        }
        Err(_) => {
            // Re-enable menu on timeout
            if let Some(menu_state) = app.try_state::<MenuState<R>>() {
                if let Ok(guard) = menu_state.check_update_item.lock() {
                    if let Some(item) = guard.as_ref() {
                        let _ = item.set_text("检查更新...");
                        let _ = item.set_enabled(true);
                    }
                }
            }
            Err("连接超时，请检查网络连接".to_string())
        }
    }
}

// Install Now (Command)
#[tauri::command]
pub async fn install_update_now<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    if !github_channel(&app) {
        return Err("请通过 Microsoft Store 更新应用".into());
    }
    // Check if update is already downloaded
    if let Some(state) = app.try_state::<UpdateState>() {
        if *state.downloaded.lock().unwrap() {
            // Already downloaded, just restart
            app.restart();
        } else {
            // Not downloaded yet, download and install
            let updater = app.updater_builder().build().map_err(|e| e.to_string())?;

            if let Some(mut update) = updater.check().await.map_err(|e| e.to_string())? {
                prepare_cdn_update(&mut update)?;
                update
                    .download_and_install(|_, _| {}, || {})
                    .await
                    .map_err(|e| e.to_string())?;

                // Restart app
                app.restart();
            }
        }
    } else {
        // No state found, proceed with download
        let updater = app.updater_builder().build().map_err(|e| e.to_string())?;

        if let Some(mut update) = updater.check().await.map_err(|e| e.to_string())? {
            prepare_cdn_update(&mut update)?;
            update
                .download_and_install(|_, _| {}, || {})
                .await
                .map_err(|e| e.to_string())?;

            // Restart app
            app.restart();
        }
    }

    Ok(())
}

// Check if update is already downloaded
#[tauri::command]
pub fn is_update_downloaded<R: Runtime>(app: AppHandle<R>) -> bool {
    if let Some(state) = app.try_state::<UpdateState>() {
        *state.downloaded.lock().unwrap()
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn auto_update_reads_schema_v2_global_setting_and_defaults_to_enabled() {
        assert!(auto_update_enabled(&json!({})));
        assert!(auto_update_enabled(&json!({ "global": {} })));
        assert!(auto_update_enabled(
            &json!({ "global": { "autoUpdate": true } })
        ));
        assert!(!auto_update_enabled(
            &json!({ "global": { "autoUpdate": false } })
        ));
        assert!(auto_update_enabled(&json!({ "autoUpdate": false })));
        assert!(auto_update_enabled(
            &json!({ "global": { "autoUpdate": "false" } })
        ));
    }

    #[test]
    fn update_timing_policy_matches_runtime_contract() {
        assert_eq!(INITIAL_CHECK_DELAY, Duration::from_secs(10));
        assert_eq!(UPDATE_CHECK_INTERVAL, Duration::from_secs(24 * 60 * 60));
        assert_eq!(SILENT_CHECK_TIMEOUT, Duration::from_secs(10));
        assert_eq!(SILENT_DOWNLOAD_TIMEOUT, Duration::from_secs(10 * 60));
        assert_eq!(MANUAL_CHECK_TIMEOUT, Duration::from_secs(15));
        assert!(SILENT_DOWNLOAD_TIMEOUT > SILENT_CHECK_TIMEOUT);
    }

    #[test]
    fn cdn_download_keeps_the_github_manifest_and_switches_the_asset_host() {
        let version = "2.3.1";
        let platform = "darwin-aarch64";
        let name = "weixin-reader-2.3.1-macos-aarch64.app.tar.gz";
        let github = format!("{GITHUB_RELEASES}/v{version}/{name}");
        let raw = serde_json::json!({
            "version": version,
            "platforms": { platform: { "url": github } }
        });
        assert_eq!(
            cdn_download_url(&raw, version, platform).unwrap(),
            format!("{UPDATE_CDN}/v{version}/{name}")
        );
        for (platform, name) in [
            (
                "darwin-x86_64",
                "weixin-reader-2.3.1-macos-x86_64.app.tar.gz",
            ),
            (
                "windows-x86_64",
                "weixin-reader-2.3.1-windows-x86_64-setup.exe",
            ),
            (
                "windows-aarch64",
                "weixin-reader-2.3.1-windows-aarch64-setup.exe",
            ),
        ] {
            let raw = serde_json::json!({
                "platforms": {
                    platform: { "url": format!("{GITHUB_RELEASES}/v{version}/{name}") }
                }
            });
            assert_eq!(
                cdn_download_url(&raw, version, platform).unwrap(),
                format!("{UPDATE_CDN}/v{version}/{name}")
            );
        }
    }

    #[test]
    fn cdn_download_rejects_a_manifest_that_does_not_name_the_github_asset() {
        let version = "2.3.1";
        let platform = "windows-x86_64";
        let official =
            format!("{GITHUB_RELEASES}/v{version}/weixin-reader-2.3.1-windows-x86_64-setup.exe");
        let raw = serde_json::json!({ "platforms": { platform: { "url": official } } });
        assert!(cdn_download_url(&raw, "2.3.1-beta", platform).is_err());
        assert!(cdn_download_url(&raw, version, "linux-x86_64").is_err());
        let redirected = serde_json::json!({
            "platforms": {
                platform: { "url": format!("{UPDATE_CDN}/v{version}/weixin-reader-2.3.1-windows-x86_64-setup.exe") }
            }
        });
        assert!(cdn_download_url(&redirected, version, platform).is_err());
        let other_file = serde_json::json!({
            "platforms": {
                platform: { "url": format!("{GITHUB_RELEASES}/v{version}/weixin-reader-2.3.1-windows-x86_64.msi") }
            }
        });
        assert!(cdn_download_url(&other_file, version, platform).is_err());
    }

    #[test]
    fn update_info_serializes_the_frontend_contract() {
        let value = serde_json::to_value(UpdateInfo {
            has_update: true,
            version: "2.0.0".to_string(),
            body: "Changes".to_string(),
        })
        .unwrap();
        assert_eq!(value["has_update"], true);
        assert_eq!(value["version"], "2.0.0");
        assert_eq!(value["body"], "Changes");
    }

    #[test]
    fn downloaded_state_is_shared_through_tauri_managed_state() {
        let app = tauri::test::mock_app();
        assert!(!is_update_downloaded(app.handle().clone()));

        app.manage(UpdateState {
            downloaded: Mutex::new(false),
        });
        assert!(!is_update_downloaded(app.handle().clone()));
        *app.state::<UpdateState>().downloaded.lock().unwrap() = true;
        assert!(is_update_downloaded(app.handle().clone()));
    }
}
