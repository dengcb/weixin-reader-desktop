//! 主窗口 `__ATREADER_BOOT__` 首绘引导快照生命周期管理。
//!
//! 过去首绘样式快照只在应用冷启动构建主窗口时一次性拼进 `inject.js`，
//! 会话内切换「隐藏导航栏 / 隐藏工具栏 / 宽屏」或安装/升级/启停插件后，
//! 下一次导航仍会套用过期快照导致首帧闪烁。
//!
//! 本模块把首绘快照拆分为独立初始化脚本，并在设置提交与 `plugins-updated`
//! 事件后按内容哈希去重、实时热替换主窗口的初始化脚本：
//! - macOS：通过 `WKUserContentController` 保留原有 `userScripts` 顺序，
//!   仅原地替换带 `BOOT_SCRIPT_MARKER` 标记的 `WKUserScript`；
//! - Windows：通过 WebView2 `RemoveScriptToExecuteOnDocumentCreated` +
//!   `AddScriptToExecuteOnDocumentCreated` 替换，并由新脚本回调页面侧
//!   `window.__ATREADER_REAPPLY_BOOT__()` 弥合脚本排在 `inject.js` 之后的时序差。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tauri::{AppHandle, Manager, Runtime, WebviewWindow};

/// 识别并原地替换首绘引导 `WKUserScript` 的脚本前缀标记。
pub const BOOT_SCRIPT_MARKER: &str = "/*__ATREADER_BOOT_SCRIPT__*/";

/// 本次应用进程启动时间戳（毫秒）：跨热刷新保持稳定，供前端过场层区分
/// 「启动恢复的首个页面」与「会话内手动切换书城」。
static LAUNCHED_AT_MS: AtomicU64 = AtomicU64::new(0);

/// 上一次成功写入主窗口的引导脚本哈希；设置变更若未改变快照（如写入
/// `lastReaderUrl`）则立即短路，避免无谓重建 WebView 用户脚本列表。
static LAST_BOOT_SCRIPT_HASH: Mutex<Option<u64>> = Mutex::new(None);

#[cfg(target_os = "windows")]
static WINDOWS_BOOT_SCRIPT_ID: Mutex<Option<String>> = Mutex::new(None);

#[cfg(target_os = "windows")]
static WINDOWS_BOOT_GEN: AtomicU64 = AtomicU64::new(0);

/// 返回本次应用启动的毫秒时间戳（首次调用初始化，之后保持不变）。
pub fn launched_at_ms() -> u64 {
    let existing = LAUNCHED_AT_MS.load(Ordering::Acquire);
    if existing != 0 {
        return existing;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1)
        .max(1);
    match LAUNCHED_AT_MS.compare_exchange(0, now, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => now,
        Err(prev) => prev,
    }
}

/// 纯函数：根据快照 JSON 与启动时间戳生成可热替换的引导初始化脚本。
///
/// 无论快照是否为空都带 `BOOT_SCRIPT_MARKER` 并重置 `window.__ATREADER_BOOT__`，
/// 确保所有插件被停用后也能清除旧快照，同时保留 `launchedAt`。
pub fn build_boot_script_from_snapshot(snapshot: Option<&str>, launched_at: u64) -> String {
    let assign = match snapshot {
        Some(json) if !json.is_empty() => format!(
            "window.__ATREADER_BOOT__={json};window.__ATREADER_BOOT__.launchedAt={launched_at};"
        ),
        _ => format!("window.__ATREADER_BOOT__={{launchedAt:{launched_at}}};"),
    };
    format!(
        "{BOOT_SCRIPT_MARKER}\n{assign}if(typeof window.__ATREADER_REAPPLY_BOOT__==='function')window.__ATREADER_REAPPLY_BOOT__();\n"
    )
}

/// Windows/Linux 主窗口构建时先于 `inject.js` 注入的轻量不可变桩脚本：
/// 确保 `inject.js` 执行瞬间即可读到 `window.__ATREADER_BOOT__.launchedAt`，
/// 完整插件快照由各平台可热替换的独立用户脚本在同阶段补齐。
#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
pub fn build_launch_stub() -> String {
    let launched_at = launched_at_ms();
    format!("window.__ATREADER_BOOT__=window.__ATREADER_BOOT__||{{launchedAt:{launched_at}}};\n")
}

fn compute_script_hash(script: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    script.hash(&mut hasher);
    hasher.finish()
}

fn build_current_boot_script<R: Runtime>(app: &AppHandle<R>) -> String {
    let settings =
        crate::settings::read_settings(app).unwrap_or_else(|_| crate::settings::default_settings());
    let snapshot = crate::commands::build_boot_snapshot(app, &settings)
        .ok()
        .flatten();
    build_boot_script_from_snapshot(snapshot.as_deref(), launched_at_ms())
}

/// 冷启动构建主窗口时生成初始引导脚本，并记录其内容哈希。
pub fn build_initial_boot_script<R: Runtime>(app: &AppHandle<R>) -> String {
    let script = build_current_boot_script(app);
    let hash = compute_script_hash(&script);
    if let Ok(mut slot) = LAST_BOOT_SCRIPT_HASH.lock() {
        *slot = Some(hash);
    }
    script
}

/// Windows/Linux 平台：主窗口构建完成后立即注册首份可热替换引导脚本。
/// macOS 平台在构建窗口时已通过 `.initialization_script(boot_script)` 注册。
#[cfg(any(target_os = "windows", target_os = "linux"))]
pub fn install_initial_boot_script<R: Runtime>(win: &WebviewWindow<R>, script: String) {
    replace_main_boot_script(win, script);
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
#[allow(dead_code)]
pub fn install_initial_boot_script<R: Runtime>(_win: &WebviewWindow<R>, _script: String) {}

/// 会话内实时刷新主窗口的首绘引导快照（设置变更与插件变更后调用）。
///
/// 若最新快照与已注册内容哈希完全一致则直接短路，零开销、不触碰 WebView。
pub fn refresh_main_boot_snapshot<R: Runtime>(app: &AppHandle<R>) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let script = build_current_boot_script(app);
    let next_hash = compute_script_hash(&script);
    {
        let Ok(mut slot) = LAST_BOOT_SCRIPT_HASH.lock() else {
            return;
        };
        if *slot == Some(next_hash) {
            return;
        }
        *slot = Some(next_hash);
    }
    replace_main_boot_script(&win, script);
}

#[cfg(target_os = "macos")]
fn replace_main_boot_script<R: Runtime>(win: &WebviewWindow<R>, script: String) {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    use std::ffi::CStr;

    let result = win.with_webview(move |pw| unsafe {
        let ucc = pw.controller() as *mut AnyObject;
        if ucc.is_null() {
            log::warn!("[BootSnapshot] WKUserContentController 为空，跳过热刷新");
            return;
        }

        // 先构造新的 WKUserScript（injectionTime = 0 表示 AtDocumentStart）
        let alloc: *mut AnyObject = msg_send![class!(WKUserScript), alloc];
        if alloc.is_null() {
            return;
        }
        let ns_source = NSString::from_str(&script);
        let new_script: *mut AnyObject = msg_send![
            alloc,
            initWithSource: &*ns_source,
            injectionTime: 0isize,
            forMainFrameOnly: false
        ];
        if new_script.is_null() {
            return;
        }

        // 读取并 retain 现有脚本，保持包括 Tauri 内部脚本与 inject.js 在内的精确顺序。
        let existing_array: *mut AnyObject = msg_send![ucc, userScripts];
        let count: usize = if existing_array.is_null() {
            0
        } else {
            msg_send![existing_array, count]
        };

        let mut retained_old: Vec<*mut AnyObject> = Vec::with_capacity(count);
        let mut final_list: Vec<*mut AnyObject> = Vec::with_capacity(count + 1);
        let mut replaced = false;

        for idx in 0..count {
            let item: *mut AnyObject = msg_send![existing_array, objectAtIndex: idx];
            if item.is_null() {
                continue;
            }
            let source_obj: *mut AnyObject = msg_send![item, source];
            let is_boot = if !source_obj.is_null() {
                let utf8: *const std::ffi::c_char = msg_send![source_obj, UTF8String];
                !utf8.is_null()
                    && CStr::from_ptr(utf8)
                        .to_string_lossy()
                        .starts_with(BOOT_SCRIPT_MARKER)
            } else {
                false
            };

            if is_boot {
                if !replaced {
                    final_list.push(new_script);
                    replaced = true;
                }
                // 丢弃旧的 boot 脚本（不再保留进 final_list）
                continue;
            }

            let retained: *mut AnyObject = msg_send![item, retain];
            retained_old.push(retained);
            final_list.push(retained);
        }

        if !replaced {
            // 未找到已有标记槽位时插到队首，确保先于 inject.js 执行。
            final_list.insert(0, new_script);
        }

        let _: () = msg_send![ucc, removeAllUserScripts];
        for item in &final_list {
            let _: () = msg_send![ucc, addUserScript: *item];
        }

        // 释放临时持有的引用（ucc 内部已 retain 各脚本）
        let _: () = msg_send![new_script, release];
        for item in retained_old {
            let _: () = msg_send![item, release];
        }
        log::info!("[BootSnapshot] macOS 首绘快照已热刷新（scripts={}）", final_list.len());
    });

    if let Err(err) = result {
        log::warn!("[BootSnapshot] macOS 热刷新失败：{err}");
    }
}

#[cfg(target_os = "windows")]
fn replace_main_boot_script<R: Runtime>(win: &WebviewWindow<R>, script: String) {
    let gen = WINDOWS_BOOT_GEN.fetch_add(1, Ordering::SeqCst) + 1;

    let result = win.with_webview(move |pw| unsafe {
        let Ok(core) = pw.controller().CoreWebView2() else {
            log::warn!("[BootSnapshot] 获取 CoreWebView2 失败，跳过热刷新");
            return;
        };

        if let Ok(mut slot) = WINDOWS_BOOT_SCRIPT_ID.lock() {
            if let Some(prev_id) = slot.take() {
                let id_pwstr = webview2_com::CoTaskMemPWSTR::from(prev_id.as_str());
                let _ = core.RemoveScriptToExecuteOnDocumentCreated(*id_pwstr.as_ref().as_pcwstr());
            }
        }

        let core_for_cb = core.clone();
        let handler = webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(
            Box::new(move |status, script_id| {
                if status.is_err() || script_id.is_empty() {
                    return Ok(());
                }
                // 若已有更新的刷新任务发出，则立即摘除这条过期的异步注册结果。
                if WINDOWS_BOOT_GEN.load(Ordering::SeqCst) != gen {
                    let expired = webview2_com::CoTaskMemPWSTR::from(script_id.as_str());
                    let _ = core_for_cb
                        .RemoveScriptToExecuteOnDocumentCreated(*expired.as_ref().as_pcwstr());
                    return Ok(());
                }
                if let Ok(mut slot) = WINDOWS_BOOT_SCRIPT_ID.lock() {
                    if let Some(stale_id) = slot.replace(script_id) {
                        let stale = webview2_com::CoTaskMemPWSTR::from(stale_id.as_str());
                        let _ = core_for_cb
                            .RemoveScriptToExecuteOnDocumentCreated(*stale.as_ref().as_pcwstr());
                    }
                }
                Ok(())
            }),
        );

        let script_pwstr = webview2_com::CoTaskMemPWSTR::from(script.as_str());
        if let Err(err) = core.AddScriptToExecuteOnDocumentCreated(
            *script_pwstr.as_ref().as_pcwstr(),
            &handler,
        ) {
            log::warn!("[BootSnapshot] Windows 注册引导脚本失败：{err}");
        } else {
            log::info!("[BootSnapshot] Windows 首绘快照已热刷新（gen={gen}）");
        }
    });

    if let Err(err) = result {
        log::warn!("[BootSnapshot] Windows 热刷新失败：{err}");
    }
}

// WebKit 对象必须留在 GTK 主线程；只移除本模块持有的脚本，保留 Tauri IPC 和注入脚本。
#[cfg(target_os = "linux")]
thread_local! {
    static LINUX_BOOT_SCRIPT: std::cell::RefCell<Option<webkit2gtk::UserScript>> = const { std::cell::RefCell::new(None) };
}

#[cfg(target_os = "linux")]
fn replace_main_boot_script<R: Runtime>(win: &WebviewWindow<R>, script: String) {
    use webkit2gtk::{
        UserContentInjectedFrames, UserContentManagerExt, UserScript, UserScriptInjectionTime,
        WebViewExt,
    };
    if let Err(err) = win.with_webview(move |webview| {
        let Some(manager) = webview.inner().user_content_manager() else {
            return;
        };
        LINUX_BOOT_SCRIPT.with(|slot| {
            let mut current = slot.borrow_mut();
            if let Some(previous) = current.take() {
                manager.remove_script(&previous);
            }
            let next = UserScript::new(
                &script,
                UserContentInjectedFrames::TopFrame,
                UserScriptInjectionTime::Start,
                &[],
                &[],
            );
            manager.add_script(&next);
            *current = Some(next);
        });
    }) {
        log::warn!("[BootSnapshot] Linux 热刷新失败：{err}");
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn replace_main_boot_script<R: Runtime>(_win: &WebviewWindow<R>, _script: String) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_script_wraps_snapshot_with_marker_launched_at_and_reapply_hook() {
        let script = build_boot_script_from_snapshot(
            Some(r#"{"siteSettings":{"zread":{"hideNavbar":true}},"plugins":[]}"#),
            1700000000123,
        );
        assert!(script.starts_with(BOOT_SCRIPT_MARKER));
        assert!(script.contains(r#"window.__ATREADER_BOOT__={"siteSettings":{"zread":{"hideNavbar":true}},"plugins":[]};"#));
        assert!(script.contains("window.__ATREADER_BOOT__.launchedAt=1700000000123;"));
        assert!(script.contains("window.__ATREADER_REAPPLY_BOOT__"));
    }

    #[test]
    fn boot_script_clears_stale_snapshot_while_keeping_launched_at_when_none() {
        let script = build_boot_script_from_snapshot(None, 42);
        assert!(script.starts_with(BOOT_SCRIPT_MARKER));
        assert!(script.contains("window.__ATREADER_BOOT__={launchedAt:42};"));
        assert!(script.contains("window.__ATREADER_REAPPLY_BOOT__"));
    }

    #[test]
    fn script_hash_detects_snapshot_changes_and_deduplicates_identical_payloads() {
        let a = build_boot_script_from_snapshot(Some(r#"{"plugins":[{"id":"a"}]}"#), 100);
        let a_dup = build_boot_script_from_snapshot(Some(r#"{"plugins":[{"id":"a"}]}"#), 100);
        let b = build_boot_script_from_snapshot(Some(r#"{"plugins":[{"id":"b"}]}"#), 100);
        assert_eq!(compute_script_hash(&a), compute_script_hash(&a_dup));
        assert_ne!(compute_script_hash(&a), compute_script_hash(&b));
    }

    #[test]
    fn launched_at_is_stable_across_calls() {
        let first = launched_at_ms();
        let second = launched_at_ms();
        assert!(first > 0);
        assert_eq!(first, second);
    }
}
