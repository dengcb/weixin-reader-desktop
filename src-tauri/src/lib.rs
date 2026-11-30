#![allow(unexpected_cfgs)]

use tauri::webview::PageLoadEvent;
use tauri::window::Color;
use tauri::{Emitter, Listener, Manager, WebviewUrl, WebviewWindowBuilder};

mod atvv_core;
mod bookstore_switcher_window;
mod boot_snapshot;
mod commands;
mod font_cache;
mod local_books;
mod local_covers;
#[cfg(target_os = "macos")]
mod media_key_suppressor;
mod menu;
mod menu_model;
pub mod monitor;
mod plugin_installer;
pub mod plugin_manager;
mod plugin_updates;
mod power_key_guard;
mod reading_progress;
mod remote_actions;
#[cfg(target_os = "macos")]
mod remote_hid;
mod remote_hid_windows;
#[cfg(target_os = "macos")]
mod remote_voice;
#[cfg(target_os = "windows")]
mod remote_voice_windows;
mod settings;
mod sites;
mod site_switch_mask;
mod tracker_blocker;
mod update;
mod voice_turner;
mod webview_prefs;

const LIBRARY_PAGE_PATH: &str = "/library";
const LIBRARY_SCHEME: &str = "atreader";
const LIBRARY_PAGE_HTML: &[u8] = include_bytes!("../../src/windows/library.html");
/// 本地书架页：与默认页同走专用本地协议，避免经 Tauri 前端资产协议请求
const LOCAL_SHELF_PAGE_PATH: &str = "/local-shelf";
const LOCAL_SHELF_PAGE_HTML: &[u8] = include_bytes!("../../src/windows/local-shelf.html");
/// 本地裸页（默认页/本地书架）共用的 ⌘L 书城切换浮层脚本
const BOOKSTORE_OVERLAY_PATH: &str = "/bookstore-overlay.js";
const BOOKSTORE_OVERLAY_JS: &[u8] = include_bytes!("../../src/scripts/local_page_overlay.js");
const ATRD_LOGO_SVG: &[u8] = include_bytes!("../../atrd-logo.svg");
const STARTUP_PAGE: &str = "index.html";
const STARTUP_REVEAL_DELAY_MS: u64 = 320;
const STARTUP_REVEAL_TIMEOUT_MS: u64 = 15_000;

fn library_protocol_response(path: &str) -> tauri::http::Response<Vec<u8>> {
    match path {
        LIBRARY_PAGE_PATH => tauri::http::Response::builder()
            .header("content-type", "text/html; charset=utf-8")
            .body(LIBRARY_PAGE_HTML.to_vec())
            .expect("valid local library response"),
        LOCAL_SHELF_PAGE_PATH => tauri::http::Response::builder()
            .header("content-type", "text/html; charset=utf-8")
            .body(LOCAL_SHELF_PAGE_HTML.to_vec())
            .expect("valid local shelf response"),
        BOOKSTORE_OVERLAY_PATH => tauri::http::Response::builder()
            .header("content-type", "text/javascript; charset=utf-8")
            .body(BOOKSTORE_OVERLAY_JS.to_vec())
            .expect("valid bookstore overlay response"),
        "/atrd-logo.svg" => tauri::http::Response::builder()
            .header("content-type", "image/svg+xml")
            .body(ATRD_LOGO_SVG.to_vec())
            .expect("valid logo response"),
        _ => tauri::http::Response::builder()
            .status(404)
            .header("content-type", "text/plain; charset=utf-8")
            .body(b"Not Found".to_vec())
            .expect("valid local error response"),
    }
}

fn reveal_main_window_once<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    revealed: &std::sync::atomic::AtomicBool,
) {
    use std::sync::atomic::Ordering;

    if revealed
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let startup = app.get_webview_window("startup");
    let should_focus = startup
        .as_ref()
        .and_then(|window| window.is_focused().ok())
        .unwrap_or(false);
    let Some(main) = app.get_webview_window("main") else {
        revealed.store(false, Ordering::Release);
        return;
    };
    if main.show().is_err() {
        revealed.store(false, Ordering::Release);
        return;
    }
    if should_focus {
        let _ = main.set_focus();
    }
    if let Some(startup) = startup {
        let _ = startup.close();
    }
}

/// Windows：在非主窗口销毁前同步摘除共享 HMENU，防止 Win32 DestroyWindow 自动
/// DestroyMenu 误杀主窗口正在使用的同一个 HMENU。
///
/// 注意：tauri 的 `window.remove_menu()` 通过 `run_on_main_thread` 异步派发
/// `muda::remove_for_hwnd`，若仅依赖它，在 `CloseRequested` 返回后同步执行的
/// `DestroyWindow` 可能抢在闭包之前销毁 HMENU。因此这里先在主线程同步调用
/// `SetMenu(hwnd, NULL)` 立即脱钩，再调用 `remove_menu()` 清理 Tauri/muda 状态。
#[cfg(target_os = "windows")]
fn detach_shared_menu_on_windows<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetMenu;
    if let Ok(hwnd) = window.hwnd() {
        unsafe {
            SetMenu(hwnd.0 as _, std::ptr::null_mut());
        }
    }
    let _ = window.remove_menu();
}

/// Windows 兜底：若某个辅助窗口绕过 CloseRequested 直接 destroy() 导致主窗口的
/// 共享 HMENU 已被系统销毁（`GetMenu` 非空但 `IsMenu == 0`），立即重建主窗口菜单。
#[cfg(target_os = "windows")]
fn ensure_main_menu_alive_on_windows<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetMenu, IsMenu};
    let Some(main) = app.get_webview_window("main") else {
        return;
    };
    let Ok(hwnd) = main.hwnd() else {
        return;
    };
    let menu_dead = unsafe {
        let hmenu = GetMenu(hwnd.0 as _);
        !hmenu.is_null() && IsMenu(hmenu) == 0
    };
    if menu_dead {
        let _ = main.remove_menu();
        let _ = menu::rebuild_full_menu(app);
    }
}

enum MainStartupTarget {
    Online(String),
    Local(tauri::Url),
}

fn selected_startup_site_id(settings: &serde_json::Value) -> &str {
    let remember_site = settings
        .get("global")
        .and_then(|global| global.get("rememberSite"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    if !remember_site {
        return "local";
    }
    settings
        .get("global")
        .and_then(|global| global.get("lastSiteId"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("local")
}

#[cfg(test)]
fn resolve_startup_url<F>(settings: &serde_json::Value, mut resolve_home: F) -> Option<String>
where
    F: FnMut(&str) -> Option<String>,
{
    let site_id = selected_startup_site_id(settings);
    sites::is_site_enabled(settings, site_id)
        .then(|| resolve_site_url(settings, site_id, &mut resolve_home))
        .flatten()
}

fn resolve_site_url<F>(
    settings: &serde_json::Value,
    site_id: &str,
    resolve_home: &mut F,
) -> Option<String>
where
    F: FnMut(&str) -> Option<String>,
{
    let remember_page = settings
        .get("global")
        .and_then(|global| global.get("lastPage"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    if remember_page {
        settings
            .get("sites")
            .and_then(|sites| sites.get(site_id))
            .and_then(|site| site.get("lastReaderUrl"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .or_else(|| resolve_home(site_id))
    } else {
        resolve_home(site_id)
    }
}

/// 仅恢复已安装且启用的记忆来源，其余情况打开本地书架。
fn resolve_enabled_startup_url<F>(
    settings: &serde_json::Value,
    external_site_ids: &[String],
    mut resolve_home: F,
) -> Option<String>
where
    F: FnMut(&str) -> Option<String>,
{
    let id = selected_startup_site_id(settings);
    if id == "local"
        || !external_site_ids.iter().any(|installed| installed == id)
        || !sites::is_site_enabled(settings, id)
    {
        return None;
    }
    resolve_site_url(settings, id, &mut resolve_home)
}

fn installed_external_site_ids(app: &tauri::AppHandle) -> Vec<String> {
    plugin_manager::get_installed_plugins(app)
        .unwrap_or_default()
        .into_iter()
        .filter(|plugin| plugin.site.is_some())
        .map(|plugin| plugin.id)
        .collect()
}

/// 本次若改打开本地页，不改写已记住的在线来源。
/// 来源稍后装回、重新启用，或重新打开「记住上次阅读来源」后，还能回到该站点。
fn site_id_persisted_on_startup(_opened_local: bool, _remembered: Option<&str>) -> Option<&str> {
    None
}

fn main_startup_target(app: &tauri::AppHandle, settings: &serde_json::Value) -> MainStartupTarget {
    if selected_startup_site_id(settings) == "local" {
        if let Some(url) = local_books::resolve_saved_local_url(app, settings) {
            return MainStartupTarget::Local(url);
        }
        // 记住的来源是本地但没有正文记忆（回过书架被清，或书已丢）：落
        // 本地书架。本地也是「阅读来源」，不能掉进在线站点候选——那里的
        // 语义是「无本地可用」，会直接跳去微信读书（2026-11-10 实证）。
        return MainStartupTarget::Local(local_shelf_page_url());
    }
    let external_site_ids = installed_external_site_ids(app);
    // 非正文回退页（无 lastReaderUrl 时）按「默认页面」设置回首页或书架。
    resolve_enabled_startup_url(settings, &external_site_ids, |site_id| {
        sites::resolve_default_page_url(app, site_id)
    })
    .map(MainStartupTarget::Online)
    .unwrap_or_else(|| MainStartupTarget::Local(local_shelf_page_url()))
}

pub(crate) fn navigate_away_after_local_history_clear(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let is_local = window
        .url()
        .ok()
        .is_some_and(|url| local_books::is_local_reader_url(&url));
    if !is_local {
        return;
    }
    let _ = settings::update_setting(app, "sites.local.lastReaderUrl", serde_json::Value::Null);
    let settings = settings::read_settings(app).unwrap_or_else(|_| settings::default_settings());
    match main_startup_target(app, &settings) {
        MainStartupTarget::Online(url) => {
            if let Ok(url) = url.parse::<tauri::Url>() {
                let _ = window.navigate(url);
            }
        }
        MainStartupTarget::Local(url) => {
            let _ = window.navigate(url);
        }
    }
}

fn is_library_page_url(url: &tauri::Url) -> bool {
    let is_local_origin = (url.scheme() == LIBRARY_SCHEME && url.host_str() == Some("localhost"))
        || (url.scheme() == "http" && url.host_str() == Some("atreader.localhost"));
    is_local_origin && url.path().trim_end_matches('/') == LIBRARY_PAGE_PATH
}

/// 本地书架页 URL：菜单「打开本地书架」与书城切换到本地的落点。
#[cfg(target_os = "windows")]
pub(crate) fn local_shelf_page_url() -> tauri::Url {
    "http://atreader.localhost/local-shelf"
        .parse()
        .expect("valid local shelf URL")
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn local_shelf_page_url() -> tauri::Url {
    "atreader://localhost/local-shelf"
        .parse()
        .expect("valid local shelf URL")
}

pub(crate) fn is_local_shelf_url(url: &tauri::Url) -> bool {
    let is_local_origin = (url.scheme() == LIBRARY_SCHEME && url.host_str() == Some("localhost"))
        || (url.scheme() == "http" && url.host_str() == Some("atreader.localhost"));
    is_local_origin && url.path().trim_end_matches('/') == LOCAL_SHELF_PAGE_PATH
}

/// 插件启用集合变化后，主窗口该怎么走。
#[derive(Debug, Clone, PartialEq, Eq)]
enum PluginUpdateNavigation {
    Stay,
    LocalShelf,
    Online(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MainPageKind {
    Library,
    LocalShelf,
    LocalReader,
    Remote,
}

fn classify_main_page(url: &tauri::Url) -> MainPageKind {
    if is_library_page_url(url) {
        MainPageKind::Library
    } else if is_local_shelf_url(url) {
        MainPageKind::LocalShelf
    } else if local_books::is_local_reader_url(url) {
        MainPageKind::LocalReader
    } else if matches!(url.scheme(), "http" | "https")
        && url.host_str() != Some("atreader.localhost")
    {
        MainPageKind::Remote
    } else {
        // 其它本地协议页（法律文档等）不联动。
        MainPageKind::LocalReader
    }
}

/// 远程页是否该退回本地：仅当「当前域名所属插件已全部停用」，
/// 或「已没有任何启用的在线来源」。登录/支付等未声明域名不因其它来源变动被赶走。
fn should_evacuate_remote_host(
    host: &str,
    settings: &serde_json::Value,
    plugins: &[plugin_manager::PluginInfo],
) -> bool {
    let mut matched = false;
    let mut matched_enabled = false;
    let mut any_enabled_online = false;
    for plugin in plugins {
        if plugin.site.is_none() {
            continue;
        }
        let enabled = sites::is_site_enabled(settings, &plugin.id);
        if enabled {
            any_enabled_online = true;
        }
        if plugin_manager::manifest_matches_host(plugin, host) {
            matched = true;
            if enabled {
                matched_enabled = true;
            }
        }
    }
    if matched_enabled {
        return false;
    }
    if matched {
        return true;
    }
    !any_enabled_online
}

fn decide_plugin_update_navigation(
    page: MainPageKind,
    host: Option<&str>,
    settings: &serde_json::Value,
    plugins: &[plugin_manager::PluginInfo],
    online_startup_url: Option<String>,
) -> PluginUpdateNavigation {
    match page {
        MainPageKind::LocalReader => PluginUpdateNavigation::Stay,
        MainPageKind::Library | MainPageKind::LocalShelf => {
            if let Some(url) = online_startup_url {
                PluginUpdateNavigation::Online(url)
            } else if page == MainPageKind::Library {
                PluginUpdateNavigation::LocalShelf
            } else {
                PluginUpdateNavigation::Stay
            }
        }
        MainPageKind::Remote => {
            let Some(host) = host else {
                return PluginUpdateNavigation::Stay;
            };
            if should_evacuate_remote_host(host, settings, plugins) {
                PluginUpdateNavigation::LocalShelf
            } else {
                PluginUpdateNavigation::Stay
            }
        }
    }
}

fn apply_plugin_update_navigation(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let Ok(url) = window.url() else { return };
    let Ok(plugins) = plugin_manager::get_installed_plugins(app) else {
        return;
    };
    let settings = settings::read_settings(app).unwrap_or_else(|_| settings::default_settings());
    let online_startup = match main_startup_target(app, &settings) {
        MainStartupTarget::Online(target) => Some(target),
        MainStartupTarget::Local(_) => None,
    };
    match decide_plugin_update_navigation(
        classify_main_page(&url),
        url.host_str(),
        &settings,
        &plugins,
        online_startup,
    ) {
        PluginUpdateNavigation::Stay => {}
        PluginUpdateNavigation::LocalShelf => menu::switch_to_local(app),
        PluginUpdateNavigation::Online(target) => {
            // lastSiteId 往往已是目标站；switch_to_site 会当成「同站」而不导航。
            // 目标站缩放由 PageLoadEvent::Started 在新文档 commit 时统一应用。
            if let Ok(parsed) = target.parse::<tauri::Url>() {
                let _ = window.set_theme(None);
                let _ = window.navigate(parsed);
            }
        }
    }
}

/// 拖拽文件到主窗口：优先处理全部本地图书（单本直接打开，多本批量上架）；
/// 否则按插件安装包处理；其余类型静默忽略。
fn handle_dropped_paths(app: &tauri::AppHandle, paths: &[std::path::PathBuf]) {
    let book_paths: Vec<std::path::PathBuf> = paths
        .iter()
        .filter(|path| local_books::is_book_path(path))
        .cloned()
        .collect();
    if !book_paths.is_empty() {
        let app_handle = app.clone();
        std::thread::spawn(move || {
            local_books::open_books_from_paths(&app_handle, &book_paths);
        });
        return;
    }
    if let Some(path) = paths
        .iter()
        .find(|path| plugin_installer::is_atrd_path(path))
    {
        plugin_installer::try_request_plugin_install(app, path);
    }
}

/// 清理 autoFlip.active 状态
/// 当窗口关闭或应用退出时，确保自动翻页状态被正确保存为 false
fn clear_auto_flip_active(app_handle: tauri::AppHandle, _event_name: &str) {
    let settings =
        settings::read_settings(&app_handle).unwrap_or_else(|_| settings::default_settings());

    if let Some(auto_flip) = settings
        .get("global")
        .and_then(|g| g.get("autoFlip"))
        .and_then(|v| v.as_object())
    {
        let is_active = auto_flip
            .get("active")
            .and_then(|a| a.as_bool())
            .unwrap_or(false);

        if is_active {
            let _ = settings::update_setting(
                &app_handle,
                "global.autoFlip.active",
                serde_json::json!(false),
            );
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let inject_script = include_str!("../../src/scripts/inject.js");

    let mut builder =
        tauri::Builder::default().manage(plugin_installer::PendingPluginInstallState::default());

    // 文件关联在 Windows/Linux 会启动一个新进程；必须最先注册单实例插件，
    // 才能把 .atrd 插件包和 EPUB 图书路径转交给已经运行的应用。
    #[cfg(desktop)]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            plugin_installer::handle_external_arguments(app, &args, std::path::Path::new(&cwd));
            local_books::handle_external_arguments(app, &args, std::path::Path::new(&cwd));
        }));
    }

    // 远程阅读页运行期间切换到默认页时，直接由专用本地协议返回编译进二进制的
    // 页面内容，避免再次经 Tauri 前端资产协议请求 library.html。
    builder = builder.register_uri_scheme_protocol(LIBRARY_SCHEME, |context, request| {
        // 本地书封面：与书架页同级隐私处理——仅主窗口可取；404 由书架回退占位封面
        if let Some(book_id) = request.uri().path().strip_prefix("/local-book-cover/") {
            return if context.webview_label() == "main" {
                local_covers::cover_response(context.app_handle(), book_id)
            } else {
                tauri::http::Response::builder()
                    .status(404)
                    .header("content-type", "text/plain; charset=utf-8")
                    .body(b"Not Found".to_vec())
                    .expect("valid local cover response")
            };
        }
        // 书架页含本地书目（隐私数据）：仅主窗口可取；默认页与 logo 公开
        if request.uri().path() == LOCAL_SHELF_PAGE_PATH {
            return if context.webview_label() == "main" {
                // 回到书架=离开正文：清掉 lastReaderUrl，下次进「本地」停在书架
                // 而不是跳回书里（与在线站「回首页即清」的注入层行为对齐）。
                // 每本书的进度文件不受影响；异步写，不阻塞页面响应。阅读页的
                // 注入运行时会随路由持续回写 lastReaderUrl，Esc 返回正文亦恢复。
                let app = context.app_handle().clone();
                std::thread::spawn(move || {
                    let _ = settings::update_setting(
                        &app,
                        "sites.local.lastReaderUrl",
                        serde_json::Value::Null,
                    );
                });
                library_protocol_response(request.uri().path())
            } else {
                tauri::http::Response::builder()
                    .status(404)
                    .header("content-type", "text/plain; charset=utf-8")
                    .body(b"Not Found".to_vec())
                    .expect("valid local shelf response")
            };
        }
        if matches!(
            request.uri().path(),
            "/library" | "/atrd-logo.svg" | "/bookstore-overlay.js"
        ) {
            library_protocol_response(request.uri().path())
        } else {
            local_books::protocol_response_with_referer(
                context.app_handle(),
                context.webview_label(),
                request.uri().path(),
                request.uri().query(),
                request
                    .headers()
                    .get("referer")
                    .and_then(|value| value.to_str().ok()),
            )
        }
    });

    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        // 设置窗口是 resizable(false) 的固定尺寸窗口，尺寸由 menu.rs 的
        // inner_size 唯一决定；若纳入 window-state 持久化，旧记录会在窗口创建
        // 后回放并覆盖代码尺寸，导致改码不生效。
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(
                    tauri_plugin_window_state::StateFlags::SIZE
                        | tauri_plugin_window_state::StateFlags::POSITION
                        | tauri_plugin_window_state::StateFlags::MAXIMIZED
                        | tauri_plugin_window_state::StateFlags::DECORATIONS
                        | tauri_plugin_window_state::StateFlags::FULLSCREEN,
                )
                .with_denylist(&[
                    "settings",
                    "startup",
                    // 应用自有浮层窗口：尺寸位置每次由代码算出，回放旧记录会在
                    // 换显示器/缩放比时覆盖代码几何（同 settings）。
                    bookstore_switcher_window::LABEL,
                ])
                .build(),
        )
        .plugin(tauri_plugin_log::Builder::new()
            // Info 及以上：tao/wry 的 TRACE（窗口移动/缩放每次几十行）是日志
            // 体积的大头，全部过滤；前端 logToFile 走 info（target=frontend）
            // 不受影响。
            .level(log::LevelFilter::Info)
            .targets([
                tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
                tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Webview),
                tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir { file_name: None }),
            ])
            .max_file_size(2 * 1024 * 1024)
            .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepSome(2))
            .build())
        .plugin(tauri_plugin_updater::Builder::default().build())
        .setup(move |app| {
            log::info!(
                target: "frontend",
                "[LocalBooks] diagnostics protocol_referer_v2"
            );
            // Register cleanup callback using app.manage() + listen for exit events
            // Tauri v2 doesn't have cleanup(), use window close event instead
            // For menu quit, we handle it in menu.rs custom quit item

            if let Err(error) = plugin_manager::install_bundled_plugin(app.handle()) {
                log::warn!("预装插件未完成，下次启动重试：{error}");
            }

            // Update Manager Init
            update::init(app.handle());

            // Create Main Window - determine initial URL
            // Check if we should restore the last reader page directly (to avoid flash of homepage)
            // 首绘样式引导：把已启用站点插件的导航/工具栏/MPA 分栏隐藏 CSS 与设置快照
            // 拆分为独立初始化脚本（见 boot_snapshot），会话内改设置或启停/升级插件后
            // 可实时热替换，不必重启应用。
            let initial_boot_script = boot_snapshot::build_initial_boot_script(app.handle());
            println!(
                "[Init] App starting... Inject script size: {} bytes, boot snapshot size: {} bytes",
                inject_script.len(),
                initial_boot_script.len()
            );

            let startup_target = {
                let settings = settings::read_settings(app.handle())
                    .unwrap_or_else(|_| settings::default_settings());
                main_startup_target(app.handle(), &settings)
            };
            let is_local_page = matches!(&startup_target, MainStartupTarget::Local(_));
            let remembered_site = settings::read_settings(app.handle()).ok().and_then(|state| {
                state["global"]["lastSiteId"]
                    .as_str()
                    .map(str::to_owned)
            });
            if let Some(site_id) =
                site_id_persisted_on_startup(is_local_page, remembered_site.as_deref())
            {
                let _ = settings::update_setting(
                    app.handle(),
                    "global.lastSiteId",
                    serde_json::json!(site_id),
                );
            }

            let url = match startup_target {
                MainStartupTarget::Online(url_str) => {
                    println!("[Init] Restoring enabled online site: {}", url_str);
                    // lastReaderUrl 来自 settings.json（旧数据/手改/坏写入都可能污染）。
                    // 同文件其它解析点全部容错，唯独这里 unwrap：非法字符串会让应用
                    // 每次启动都在 setup 阶段 panic（窗口都出不来）。回落站点首页。
                    match url_str.parse() {
                        Ok(online) => WebviewUrl::External(online),
                        Err(error) => {
                            eprintln!(
                                "[Init] 存储的 lastReaderUrl 非法，改用本地书架：{url_str} ({error})"
                            );
                            WebviewUrl::CustomProtocol(local_shelf_page_url())
                        }
                    }
                }
                MainStartupTarget::Local(url) => {
                    println!("[Init] Restoring local book: {}", url);
                    // 首帧同步通道：启动恢复同样携带主题/纸色/隐藏态，避免首帧闪。
                    let (theme, paper) = crate::menu::local_look(app.handle(), &url);
                    let (tb, nb) = crate::menu::local_bars_hidden(app.handle());
                    WebviewUrl::CustomProtocol(crate::menu::with_local_look(
                        &url, theme, &paper, tb, nb,
                    ))
                }
            };

            let app_name = app.config().product_name.clone().unwrap_or("艾特阅读".to_string());

            // 启动页是短生命周期的品牌遮罩；主阅读窗口在后台恢复上次页面，
            // 页面稳定后再显示，避免用户看到远程站点重定向与本地页面装配过程。
            WebviewWindowBuilder::new(
                app,
                "startup",
                WebviewUrl::App(STARTUP_PAGE.into()),
            )
            .title(&app_name)
            .inner_size(520.0, 360.0)
            .center()
            .resizable(false)
            .decorations(false)
            .shadow(true)
            .skip_taskbar(true)
            .background_color(Color::from((23, 28, 27)))
            .build()?;

            let startup_revealed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let navigation_generation =
                std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let reveal_on_load = startup_revealed.clone();
            let generation_on_load = navigation_generation.clone();

            // IMPORTANT: Single Window Architecture
            // This application uses a single main window (label = "main") for all navigation.
            // DO NOT create additional windows for the same site - this would cause:
            // 1. Settings conflicts (multiple windows modifying the same site settings)
            // 2. Lost updates (last window to save overwrites others)
            // 3. User confusion (multiple instances of the same site)
            //
            // If multi-window support is needed in the future:
            // - Use unique labels per site (e.g., "main-weread", "main-other")
            // - Implement window focus instead of creating duplicates
            // - Add site-specific locking in settings manager

            // Platform-specific User-Agent
            // Windows: 不设置自定义 UA，使用 WebView2 原生 UA。
            //   原因：硬编码 UA 版本会与 WebView2 底层真实的 Sec-CH-UA 版本产生矛盾
            //   （navigator.userAgent 说旧版、Sec-CH-UA 说真实新版），触发微信扫码登录
            //   风控导致二维码空白。用原生 UA 表里如一，且随 WebView2 更新永不过期。
            #[cfg(target_os = "macos")]
            let user_agent: Option<&str> = Some("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.1 Safari/605.1.15");
            #[cfg(target_os = "windows")]
            let user_agent: Option<&str> = None;
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            let user_agent: Option<&str> = Some("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36");

            let mut builder = WebviewWindowBuilder::new(app, "main", url)
                .title(&app_name)
                .inner_size(1280.0, 800.0)
                .center()
                // #1a1a1a 深灰色：减少启动白屏，也接管 MPA 站点（起点/七猫）
                // 切章换文档间隙的底色（macOSPrivateApi 生效后 WKWebView
                // 不再画自己的默认白底，见 Cargo.toml macos-private-api）。
                .background_color(Color::from((26, 26, 26)))
                .visible(false);
            #[cfg(target_os = "windows")]
            {
                // Windows：先注入不可变 launchedAt 桩脚本与 inject.js；完整快照在 build() 后
                // 通过 WebView2 AddScriptToExecuteOnDocumentCreated 注册，便于会话内热替换。
                builder = builder
                    .initialization_script(boot_snapshot::build_windows_launch_stub())
                    .initialization_script(inject_script);
            }
            #[cfg(not(target_os = "windows"))]
            {
                builder = builder
                    .initialization_script(initial_boot_script.clone())
                    .initialization_script(inject_script);
            }
            let mut builder = builder
                .on_page_load(move |window, payload| {
                    if payload.event() == PageLoadEvent::Started {
                        log::info!(target: "bookstore", "文档起始 {}", payload.url());
                        generation_on_load.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                        menu::disable_reader_menu_items(window.app_handle());
                        // 导航切换时兜底恢复光标，防止跨文档/跨进程跳转残留隐藏态。
                        commands::restore_cursor_on_app(window.app_handle());
                        // 文档起始校验切站落地：被旧页面劫持则按目标站重发导航（事件驱动）。
                        // 已重发时这个 URL 不是权威目标，别按它预置沉浸或切缩放（会闪一次错态）。
                        if menu::on_main_page_started(window.app_handle(), payload.url()) {
                            return;
                        }
                        // 目标文档已提交：在首绘揭示过场内容前切换到目标站点缩放，
                        // 再紧接着下发过场反向抵消倍率，确保同一主线程队列中先 SetZoom、
                        // 后 EvaluateScript，全程保持 webview_zoom × veil_scale ≡ 1.0。
                        let target_site_id =
                            crate::sites::site_id_for_url(window.app_handle(), payload.url())
                                .unwrap_or_else(|| menu::current_site_id(window.app_handle()));
                        commands::apply_site_zoom_for_site(window.app_handle(), &target_site_id);
                        // 首绘前预置沉浸，避免新文档先以原生标题栏画一帧、注入就绪后才消失的闪烁。
                        commands::set_immersive_title_bar(
                            window.app_handle().clone(),
                            commands::immersive_hidden_for_url(window.app_handle(), payload.url()),
                        );
                        // 过场内容反向抵消站点缩放（就绪层与壳层 eval 的时序都覆盖）。
                        site_switch_mask::compensate_veil_zoom(window.app_handle());
                        // 跨进程导航会把 WKWebView 的 drawsBackground 复位成默认白底：
                        // commit 到首绘之间仍会露白帧。本地页在 Started 再压一次目标纸色。
                        if crate::sites::reader_site_id_for_url(window.app_handle(), payload.url())
                            .as_deref()
                            == Some("local")
                            || crate::is_local_shelf_url(payload.url())
                        {
                            let _ = window.set_background_color(Some(
                                crate::menu::local_paper_color_for_url(
                                    window.app_handle(),
                                    payload.url(),
                                ),
                            ));
                        }
                        return;
                    }
                    if payload.event() != PageLoadEvent::Finished {
                        return;
                    }
                    // 页面加载完成（跨站导航会换 web 进程）会重置 firstResponder：
                    // 在此召回 WKWebView，遥控单键（Enter/方向键/PageUp）才有人消费。
                    // 导航刚发起时恢复太早，会被随后的文档加载再次夺走，故以加载
                    // 完成为准（事件驱动，非固定延迟）。覆盖菜单/TV 键/⌘/浮层一切导航。
                    menu::focus_main_webview(window.app_handle());
                    // 导航落定即收预铺过场：新文档的就绪层不带持久标记，不会被误撤；
                    // Windows 上失败也发 Finished，旧页面若还在则由此撤掉预铺层。
                    site_switch_mask::hide(window.app_handle());
                    let finished_generation =
                        generation_on_load.load(std::sync::atomic::Ordering::Acquire);
                    let reveal = reveal_on_load.clone();
                    let generation = generation_on_load.clone();
                    let reveal_app = window.app_handle().clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(
                            STARTUP_REVEAL_DELAY_MS,
                        ))
                        .await;
                        if generation.load(std::sync::atomic::Ordering::Acquire)
                            == finished_generation
                        {
                            reveal_main_window_once(&reveal_app, &reveal);
                        }
                    });
                    let Some((book_id, title)) = local_books::take_startup_missing_book() else {
                        return;
                    };
                    let dialog_app = window.app_handle().clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                        local_books::prompt_remove_missing_book(&dialog_app, &book_id, &title);
                    });
                });
            if let Some(ua) = user_agent {
                builder = builder.user_agent(ua);
            }
            let win = builder.build()?;
            // wry 创建期只把 drawsBackground=false 写在 WKWebViewConfiguration
            // 上（该私有键在 WKWebView 实例上才可靠生效），换文档间隙仍可能
            // 画默认白底。显式走一次运行时 setter 落到实例：drawsBackground
            // 关闭 + underPageBackgroundColor 染成窗口底色，MPA 站点切章的
            // 间隙帧（黑→白→黑的「白」）由此消除。
            if let Err(error) = win.set_background_color(Some(Color::from((26, 26, 26)))) {
                eprintln!("[Init] 主窗口底色运行时设置失败: {error}");
            }
            menu_model::set_focused_window(None);

            // 应用初始缩放（Tauri 2.11/wry 0.55 需要在窗口创建后主动设置）
            // zoom 按站点独立存储：在线站从 sites[lastSiteId].zoom 读取，
            // 本地阅读页从 sites.local.zoom 读取（菜单缩放在本地图书时写入该键）；
            // 书城页不参与缩放，恒为 1.0。
            {
                let settings = settings::read_settings(app.handle())
                    .unwrap_or_else(|_| settings::default_settings());
                let zoom = if is_local_page {
                    commands::site_zoom_from_settings(app.handle(), "local")
                } else {
                    let site_id = selected_startup_site_id(&settings);
                    commands::site_zoom_from_settings(app.handle(), site_id)
                };
                commands::set_main_zoom(app.handle(), zoom);
            }

            // 安装 tracker 拦截规则（macOS 原生 WKContentRuleList；非 macOS 为空操作）
            tracker_blocker::install(&win);

            // Windows 平台注册可热替换的首绘快照脚本（非 Windows 为空操作）
            boot_snapshot::install_windows_initial_boot_script(&win, initial_boot_script);

            // 关闭 WebKit「欺诈/有害网站」红屏（掌阅 pc.ireader.com 被 Safe
            // Browsing 整域标记；非 macOS 为空操作）
            webview_prefs::disable_fraudulent_warning(&win);

            // 切站过场的失败收口（macOS：wry 导航失败不发 Finished，靠 loading KVO）
            #[cfg(target_os = "macos")]
            site_switch_mask::install_load_settled_hook(app.handle());

            let app_handle = app.handle().clone(); // Re-declare app_handle since we commented out the previous one

            // Handle window close event to clear autoFlip.active
            let app_handle_clone = app_handle.clone();
            win.on_window_event(move |event| {
                if let tauri::WindowEvent::CloseRequested { .. } = event {
                    // KVO 观察者必须在 WKWebView 释放前摘除，否则退出时抛异常。
                    #[cfg(target_os = "macos")]
                    site_switch_mask::remove_load_settled_hook();
                    clear_auto_flip_active(app_handle_clone.clone(), "Window Close");
                }
                // 拖拽文件到主窗口：直接打开图书或插件安装确认窗
                if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) =
                    event
                {
                    handle_dropped_paths(&app_handle_clone, paths);
                }
                // 全屏状态广播（去重）：F11 热路径之外，window-state 冷启动
                // FULLSCREEN 回放与 monitor 跨屏恢复都直接 set_fullscreen——
                // 前端 hover 唤出（inject.ts 订阅 fullscreen-changed）必须能
                // 感知这些路径。Resized 在全屏进出都会触发，按状态变化去重
                if let tauri::WindowEvent::Resized(_) = event {
                    if let Some(main_win) = app_handle_clone.get_webview_window("main") {
                        use std::sync::atomic::{AtomicBool, Ordering};
                        static LAST_FS: AtomicBool = AtomicBool::new(false);
                        let is_fs = main_win.is_fullscreen().unwrap_or(false);
                        if LAST_FS.swap(is_fs, Ordering::SeqCst) != is_fs {
                            let _ = main_win.emit("fullscreen-changed", is_fs);
                        }
                    }
                }
            });

            // Menu Init - AFTER main window is created
            menu::init(app)?;
            // Windows：app.set_menu 会把同一个 Win32 HMENU 共享挂到所有已存在窗口
            //（包含无边框启动遮罩窗 startup）。startup 关闭时 DestroyWindow 会自动
            // DestroyMenu 销毁共享 HMENU，导致主窗口暗色菜单栏退化为白底黑字且
            // 首次 show_menu 失败（ERROR_INVALID_MENU_HANDLE）。启动窗无需菜单，
            // 挂载后立刻同步摘除。
            #[cfg(target_os = "windows")]
            if let Some(startup) = app.get_webview_window("startup") {
                detach_shared_menu_on_windows(&startup);
            }

            // 语音翻页：注册监听管理状态，并按记忆的开关状态恢复监听。
            app.manage(voice_turner::VoiceTurnerState::new());
            // 遥控器 ATVV 语音链路（macOS 三期）：注入句柄。
            // 建链与语音翻页开关解耦；首次发现后缓存 CoreBluetooth 标识，
            // 后续启动按标识直连，避免遥控器已作为 HID 连接时不再广播。
            #[cfg(target_os = "macos")]
            {
                remote_voice::init(app.handle().clone());
                // 曾配对过的遥控器立即建链（可直连）；首次使用等 HID 连接触发，
                // 进入配对模式后链路不拆，扫描仍可发现广播。
                remote_voice::ensure_started_if_known();
            }
            let startup_settings = settings::read_settings(app.handle())
                .unwrap_or_else(|_| settings::default_settings());
            voice_turner::sync_from_settings(app.handle(), &startup_settings);

            // 蓝牙遥控器 HID 识别（macOS）：监听小米遥控器原始报文，
            // 识别全部按键（含系统不映射的音量/返回/语音键），
            // 广播 remote-hid-button 事件给主窗口。
            #[cfg(target_os = "macos")]
            remote_hid::start(app.handle());

            // 蓝牙遥控器 Raw Input + 前台轻量钩子识别（Windows，零提权）：
            // 修复 BLE 路径匹配、支持消费页 0x0C/0x01，补通主页/菜单/语音键，
            // 并在前景/摸鱼期轻量拦截 VK_SLEEP 与 F5。
            #[cfg(target_os = "windows")]
            {
                let initial_focus = app
                    .get_webview_window("main")
                    .and_then(|win| win.is_focused().ok())
                    .unwrap_or(true);
                remote_hid_windows::set_main_window_focused(initial_focus);
                remote_hid_windows::start(app.handle());
            }

            // 网络错误或第三方页面永远不发送 Finished 时不能把用户永久困在启动页。
            // 正常路径通常在数百毫秒到数秒内由上面的稳定窗口提前揭示。
            let fallback_app = app.handle().clone();
            let fallback_reveal = startup_revealed.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(
                    STARTUP_REVEAL_TIMEOUT_MS,
                ))
                .await;
                reveal_main_window_once(&fallback_app, &fallback_reveal);
            });

            // macOS：退出全屏后恢复 WebView 焦点（编程式全屏会丢失 first responder，
            // 导致蓝牙遥控器/键盘后续事件无法派发）
            #[cfg(target_os = "macos")]
            menu::watch_fullscreen_exit(app.handle());

            // 当前来源停用/卸掉，或已无任何在线来源时回本地书架；
            // 人在书架且记住的在线来源重新可用时再回去。登录页等未声明域名不联动。
            let navigation_handle = app.handle().clone();
            app.listen("plugins-updated", move |_| {
                boot_snapshot::refresh_main_boot_snapshot(&navigation_handle);
                commands::refresh_app_menu(&navigation_handle);
                apply_plugin_update_navigation(&navigation_handle);
            });

            // 设置页拖拽调整书城顺序：只影响菜单展示顺序，不改变启用集合，
            // 因此不触发 plugins-updated 的导航联动。
            let order_handle = app.handle().clone();
            app.listen("site-order-changed", move |_| {
                commands::refresh_app_menu(&order_handle);
            });

            // Windows/Linux 冷启动时，关联文件路径由命令行参数传入。
            // macOS 使用下方的 RunEvent::Opened，不在这里重复处理。
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            {
                let args: Vec<String> = std::env::args().collect();
                let cwd = std::env::current_dir().unwrap_or_default();
                plugin_installer::handle_external_arguments(app.handle(), &args, &cwd);
                local_books::handle_external_arguments(app.handle(), &args, &cwd);
            }
            plugin_installer::focus_pending_plugin_install(app.handle())?;
            // 补开先于主窗口 setup 到达的关联图书（macOS Opened 冷启动竞态）
            local_books::drain_pending_open_book(app.handle());

            // 摸鱼键全局热键：Cmd/Ctrl + `
            // 必须用全局热键，因为窗口 hide() 后不接收键盘事件，窗口内 keydown 监听失效。
            // 被其他程序占用时不得阻断启动（issue #24：Windows 上 Ctrl+` 被占用 →
            // AlreadyRegistered → setup panic → 启动闪退）：降级为停用后台热键并记
            // 日志；应用内菜单「快速隐藏 ⌘`」仍可用。
            #[cfg(desktop)]
            {
                use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
                // macOS = Cmd+`，Windows/Linux = Ctrl+`
                #[cfg(target_os = "macos")]
                let mod_key = Modifiers::SUPER;
                #[cfg(not(target_os = "macos"))]
                let mod_key = Modifiers::CONTROL;
                let stealth_key = Shortcut::new(Some(mod_key), Code::Backquote);
                let stealth_handle = app.handle().clone();
                let stealth_plugin = tauri_plugin_global_shortcut::Builder::new()
                    .with_handler(move |_app, shortcut, event| {
                        if shortcut == &stealth_key && event.state() == ShortcutState::Pressed {
                            commands::toggle_stealth(stealth_handle.clone());
                        }
                    })
                    .build();
                if let Err(plugin_error) = app.handle().plugin(stealth_plugin) {
                    log::warn!(
                        "[Init] 全局快捷键插件初始化失败，摸鱼键已停用（应用内菜单「快速隐藏 ⌘`」仍可用）：{plugin_error}"
                    );
                } else {
                    match app.global_shortcut().register(stealth_key) {
                        Ok(()) => {}
                        Err(register_error) => log::warn!(
                            "[Init] 摸鱼键热键已被其他程序占用，后台唤出已停用（应用内菜单「快速隐藏 ⌘`」仍可用）：{register_error}"
                        ),
                    }
                }
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::log_to_file,
            commands::update_menu_state,
            commands::set_menu_item_enabled,
            commands::set_active_bookstore,
            settings::get_settings,
            settings::patch_settings,
            reading_progress::get_reading_position,
            reading_progress::save_reading_position,
            local_books::get_local_book,
            local_books::get_local_books,
            local_books::open_local_book_by_id,
            local_books::remove_local_books,
            local_books::rename_local_book,
            local_books::set_local_book_cover,
            local_books::reset_local_book_customization,
            local_covers::save_local_book_cover,
            local_books::get_local_reading_progress,
            local_books::save_local_reading_progress,
            local_books::local_sha1,
            local_books::clear_local_history,
            commands::set_title,
            commands::toggle_stealth,
            commands::quit_app,
            commands::toggle_menu_bar,
            #[cfg(target_os = "windows")]
            commands::reveal_menu_bar_transient,
            commands::is_main_fullscreen,
            commands::simulate_menu_click,
            commands::set_content_source_enabled,
            menu::claim_settings_target,
            commands::switch_bookstore_by_index,
            commands::get_bookstore_list,
            commands::has_online_sources,
            commands::open_plugin_catalog,
            commands::apply_site_zoom,
            commands::get_immersive_title_bar,
            commands::set_cursor_hidden,
            font_cache::ensure_font_cache,
            commands::get_app_name,
            commands::get_app_version,
            commands::install_plugin,
            commands::uninstall_plugin,
            commands::get_installed_plugins,
            commands::check_plugin_updates,
            commands::update_plugin,
            commands::get_runtime_plugin,
            commands::load_plugin_for_edit,
            commands::save_plugin,
            commands::export_plugin,
            commands::install_plugin_from_editor,
            plugin_installer::prepare_plugin_install,
            plugin_installer::get_pending_plugin_install,
            plugin_installer::confirm_pending_plugin_install,
            plugin_installer::cancel_pending_plugin_install,
            update::check_update_manual,
            update::install_update_now,
            update::is_update_downloaded
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            match event {
                // ExitRequested - triggered in some cases but NOT macOS Command+Q (known bug)
                tauri::RunEvent::ExitRequested { .. } => {
                    clear_auto_flip_active(app_handle.clone(), "ExitRequested");
                }
                // Exit - triggered when event loop is exiting (including macOS Command+Q)
                tauri::RunEvent::Exit => {
                    clear_auto_flip_active(app_handle.clone(), "Exit");
                    // 光标隐藏是进程级状态：退出前收回，不留给系统。
                    commands::restore_cursor();
                    // 退出前还原 macOS 遥控器电源键防息屏映射与卸载 Windows 轻量键盘钩子。
                    power_key_guard::restore();
                    remote_hid_windows::stop();
                }
                // WindowEvent - monitor for destroyed/close events
                tauri::RunEvent::WindowEvent { label, event, .. } => {
                    // Windows：非主窗口（settings / plugin-editor / plugin-installer /
                    // startup / 法律文档窗等）与主窗口共享同一个 app 级 Win32 HMENU。
                    // 窗口销毁时 Win32 DestroyWindow 会自动 DestroyMenu 销毁挂载其上的
                    // HMENU，导致主窗口菜单栏变成死句柄（暗色绘制 GetMenuItemInfoW 失败
                    // 退化为白底黑字，且 show_menu 返回 ERROR_INVALID_MENU_HANDLE）。
                    // 1) CloseRequested 时在主线程同步 SetMenu(hwnd, NULL) + remove_menu；
                    // 2) 对绕过 CloseRequested 直接 destroy() 的辅助窗，在 Destroyed 后
                    //    校验主窗口 HMENU 存活，失效则自愈重建。
                    #[cfg(target_os = "windows")]
                    if label != "main" {
                        match event {
                            tauri::WindowEvent::CloseRequested { .. } => {
                                if let Some(win) = app_handle.get_webview_window(&label) {
                                    detach_shared_menu_on_windows(&win);
                                }
                            }
                            tauri::WindowEvent::Destroyed => {
                                ensure_main_menu_alive_on_windows(app_handle);
                            }
                            _ => {}
                        }
                    }
                    if label == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
                        println!("[WindowEvent] Window '{}' destroyed", label);
                        clear_auto_flip_active(app_handle.clone(), "WindowEvent");
                        commands::restore_cursor_on_app(app_handle);
                        remote_hid_windows::set_main_window_focused(false);
                        power_key_guard::restore();
                    }
                    // 编辑器窗口获得焦点时显示编辑菜单，失去焦点时隐藏
                    if let tauri::WindowEvent::Focused(focused) = event {
                        if label == "main" {
                            remote_hid_windows::set_main_window_focused(focused);
                        }
                        if focused {
                            menu_model::set_focused_window(Some(&label));
                            menu::set_edit_menu_visible(
                                app_handle,
                                label == "plugin-editor" || label == "settings",
                            );
                            // 主窗口重新激活（应用切回/点窗口/离开全屏）时召回
                            // WKWebView firstResponder，防遥控单键失焦（NSBeep）
                            if label == "main" {
                                menu::focus_main_webview(app_handle);
                            }
                        } else {
                            menu_model::clear_focused_window_if(&label);
                            // 主窗口失焦立即收回光标：切应用/开设置窗/唤起书城浮层时不留隐藏态。
                            if label == "main" {
                                commands::restore_cursor_on_app(app_handle);
                            }
                            // 书城浮层失焦即收起（点别处/切走），由壳层掌管显隐。
                            if label == bookstore_switcher_window::LABEL {
                                bookstore_switcher_window::dismiss(app_handle);
                            }
                        }
                    }
                }
                // macOS 在冷启动和应用已运行时都通过 Opened 交付关联文件。
                // Windows/Linux 没有此变体，需 cfg 门控。
                #[cfg(target_os = "macos")]
                tauri::RunEvent::Opened { urls } => {
                    plugin_installer::handle_opened_urls(app_handle, &urls);
                    local_books::handle_opened_urls(app_handle, &urls);
                }
                _ => {}
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn home(site_id: &str) -> Option<String> {
        match site_id {
            "weread" => Some("https://weread.qq.com/".to_string()),
            "fanqie" => Some("https://fanqienovel.com/".to_string()),
            _ => None,
        }
    }

    #[test]
    fn startup_url_restores_the_selected_sites_last_reader_page() {
        let settings = json!({
            "global": {
                "rememberSite": true,
                "lastPage": true,
                "lastSiteId": "fanqie"
            },
            "sites": {
                "fanqie": { "lastReaderUrl": "https://fanqienovel.com/reader/123" }
            }
        });
        assert_eq!(
            resolve_startup_url(&settings, home),
            Some("https://fanqienovel.com/reader/123".to_string())
        );
    }

    #[test]
    fn startup_url_uses_site_home_when_page_restore_is_disabled_or_missing() {
        let disabled = json!({
            "global": {
                "rememberSite": true,
                "lastPage": false,
                "lastSiteId": "fanqie"
            },
            "sites": {
                "fanqie": { "lastReaderUrl": "https://fanqienovel.com/reader/123" }
            }
        });
        assert_eq!(
            resolve_startup_url(&disabled, home),
            Some("https://fanqienovel.com/".to_string())
        );

        let missing = json!({
            "global": {
                "rememberSite": true,
                "lastPage": true,
                "lastSiteId": "fanqie"
            },
            "sites": {}
        });
        assert_eq!(
            resolve_startup_url(&missing, home),
            Some("https://fanqienovel.com/".to_string())
        );
    }

    #[test]
    fn startup_url_uses_local_when_site_memory_is_disabled() {
        let settings = json!({
            "global": {
                "rememberSite": false,
                "lastPage": true,
                "lastSiteId": "fanqie"
            },
            "sites": {
                "weread": { "lastReaderUrl": "https://weread.qq.com/web/reader/book" },
                "fanqie": { "lastReaderUrl": "https://fanqienovel.com/reader/123" }
            }
        });
        assert_eq!(resolve_startup_url(&settings, home), None);
        assert_eq!(selected_startup_site_id(&settings), "local");
    }

    #[test]
    fn startup_url_defaults_both_flags_and_handles_unknown_sites() {
        assert_eq!(resolve_startup_url(&json!({}), home), None);
        let unknown = json!({
            "global": { "lastSiteId": "missing" },
            "sites": {}
        });
        assert_eq!(resolve_startup_url(&unknown, home), None);
        assert_eq!(selected_startup_site_id(&json!({})), "local");
        assert_eq!(selected_startup_site_id(&unknown), "missing");
    }

    #[test]
    fn local_fallback_keeps_the_remembered_online_site() {
        assert_eq!(site_id_persisted_on_startup(true, Some("weread")), None);
        assert_eq!(site_id_persisted_on_startup(true, Some("fanqie")), None);
        assert_eq!(site_id_persisted_on_startup(true, Some("local")), None);
        assert_eq!(site_id_persisted_on_startup(true, None), None);
        assert_eq!(site_id_persisted_on_startup(false, Some("weread")), None);
    }

    #[test]
    fn startup_uses_local_when_remembered_site_is_disabled() {
        let settings = json!({
            "global": {
                "enabledPlugins": ["fanqie"],
                "lastSiteId": "weread"
            }
        });
        assert_eq!(
            resolve_enabled_startup_url(&settings, &["fanqie".to_string()], home),
            None
        );
    }

    #[test]
    fn startup_has_no_online_target_when_every_plugin_is_disabled() {
        let settings = json!({
            "global": {
                "enabledPlugins": [],
                "lastSiteId": "weread"
            }
        });
        assert_eq!(
            resolve_enabled_startup_url(&settings, &["fanqie".to_string()], home),
            None
        );
    }

    fn web_plugin(id: &str, domain: &str) -> plugin_manager::PluginInfo {
        plugin_manager::PluginInfo {
            id: id.into(),
            name: id.into(),
            version: "1.0.0".into(),
            description: None,
            author: None,
            homepage: None,
            icon: None,
            source_type: "web".into(),
            site: Some(plugin_manager::PluginSiteConfig {
                domain: json!(domain),
                home_url: format!("https://{domain}/"),
                shelf: None,
                reader_pattern: "/reader/".into(),
                boot_theme: None,
                reader_boot: false,
                progress_header_selector: None,
            }),
            capabilities: None,
            config_schema: None,
            builtin: false,
            enabled: true,
        }
    }

    #[test]
    fn remote_evacuate_only_when_own_source_disabled_or_no_online_left() {
        let weread = web_plugin("weread", "weread.qq.com");
        let fanqie = web_plugin("fanqie", "fanqienovel.com");
        let both = [weread.clone(), fanqie.clone()];
        let all_on = json!({});
        let weread_off = json!({ "global": { "enabledPlugins": ["fanqie"] } });
        let none_on = json!({ "global": { "enabledPlugins": [] } });

        assert!(!should_evacuate_remote_host("weread.qq.com", &all_on, &both));
        assert!(!should_evacuate_remote_host("open.weixin.qq.com", &all_on, &both));
        assert!(!should_evacuate_remote_host(
            "open.weixin.qq.com",
            &weread_off,
            &both
        ));
        assert!(should_evacuate_remote_host(
            "weread.qq.com",
            &weread_off,
            &both
        ));
        assert!(should_evacuate_remote_host(
            "open.weixin.qq.com",
            &none_on,
            &both
        ));
        assert!(should_evacuate_remote_host(
            "weread.qq.com",
            &all_on,
            &[]
        ));
    }

    #[test]
    fn plugin_update_restores_online_from_shelf_and_migrates_library() {
        let weread = web_plugin("weread", "weread.qq.com");
        let settings = json!({});
        assert_eq!(
            decide_plugin_update_navigation(
                MainPageKind::LocalShelf,
                Some("localhost"),
                &settings,
                &[weread.clone()],
                Some("https://weread.qq.com/".into()),
            ),
            PluginUpdateNavigation::Online("https://weread.qq.com/".into())
        );
        assert_eq!(
            decide_plugin_update_navigation(
                MainPageKind::Library,
                Some("localhost"),
                &settings,
                &[weread.clone()],
                None,
            ),
            PluginUpdateNavigation::LocalShelf
        );
        assert_eq!(
            decide_plugin_update_navigation(
                MainPageKind::LocalReader,
                Some("localhost"),
                &settings,
                &[weread],
                Some("https://weread.qq.com/".into()),
            ),
            PluginUpdateNavigation::Stay
        );
        assert_eq!(
            decide_plugin_update_navigation(
                MainPageKind::Remote,
                Some("open.weixin.qq.com"),
                &json!({ "global": { "enabledPlugins": ["fanqie"] } }),
                &[
                    web_plugin("weread", "weread.qq.com"),
                    web_plugin("fanqie", "fanqienovel.com")
                ],
                None,
            ),
            PluginUpdateNavigation::Stay
        );
        assert_eq!(
            decide_plugin_update_navigation(
                MainPageKind::Remote,
                Some("weread.qq.com"),
                &json!({ "global": { "enabledPlugins": ["fanqie"] } }),
                &[
                    web_plugin("weread", "weread.qq.com"),
                    web_plugin("fanqie", "fanqienovel.com")
                ],
                None,
            ),
            PluginUpdateNavigation::LocalShelf
        );
    }

    #[test]
    fn local_library_protocol_serves_the_embedded_default_page() {
        let response = library_protocol_response("/library");

        assert!(response.status().is_success());
        assert_eq!(response.body().as_slice(), LIBRARY_PAGE_HTML);
        assert_eq!(
            response.headers().get("content-type").unwrap(),
            "text/html; charset=utf-8"
        );
        assert_eq!(library_protocol_response("/missing").status(), 404);

        let logo = library_protocol_response("/atrd-logo.svg");
        assert!(logo.status().is_success());
        assert_eq!(logo.body().as_slice(), ATRD_LOGO_SVG);
        assert_eq!(logo.headers().get("content-type").unwrap(), "image/svg+xml");
    }

    #[test]
    fn library_page_url_detection_accepts_both_platform_protocol_forms() {
        assert!(is_library_page_url(
            &"atreader://localhost/library".parse().unwrap()
        ));
        assert!(is_library_page_url(
            &"atreader://localhost/library/".parse().unwrap()
        ));
        assert!(is_library_page_url(
            &"http://atreader.localhost/library".parse().unwrap()
        ));
        assert!(!is_library_page_url(
            &"https://weread.qq.com/library".parse().unwrap()
        ));
        assert!(!is_library_page_url(
            &"atreader://localhost/local-reader".parse().unwrap()
        ));
    }
}
