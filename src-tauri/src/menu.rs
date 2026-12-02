use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem, MenuItemKind, PredefinedMenuItem, Submenu},
    App, AppHandle, Emitter, Manager, Runtime, WebviewUrl, WebviewWindowBuilder,
};

use crate::menu_model::{self, id as menu_id};
use crate::plugin_manager;
use crate::settings;
use crate::sites;

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsTarget {
    page: String,
    anchor: Option<String>,
    action: Option<String>,
}

static PENDING_SETTINGS_TARGET: std::sync::Mutex<Option<SettingsTarget>> =
    std::sync::Mutex::new(None);

/// macOS：退出全屏后恢复 WKWebView 键盘响应。
///
/// 编程式全屏（菜单/遥控器）退出时 NSWindow 的 firstResponder 不再是
/// WKWebView：组合键（Cmd 系）走 key equivalents 仍可触发菜单，但单键
/// （遥控器 Enter/PageUp/方向键）走 responder chain，全部丢失（NSBeep）。
///
/// DOM 元素 focus 和 set_focus（makeKeyAndOrderFront）都改不了
/// firstResponder（实证无效）。唯一有效的是 wry 内部 focus() 做的
/// `window.makeFirstResponder(wkwebview)`，但 Tauri 2.11 未暴露该 API，
/// 只能用 objc 直接调：从 contentView 子视图里找到 WKWebView 实例，
/// 调 makeFirstResponder。
///
/// 时机：退出全屏完成后（windowDidExitFullscreen 后的第二次 Resized），
/// 在 NSWindow 层直接设置，不受页面布局影响。
#[cfg(target_os = "macos")]
pub fn watch_fullscreen_exit<R: Runtime>(app: &AppHandle<R>) {
    use std::sync::atomic::{AtomicU8, Ordering};

    // 0=未全屏 1=全屏中 2=已退出全屏待聚焦
    static FS_STATE: AtomicU8 = AtomicU8::new(0);

    if let Some(win) = app.get_webview_window("main") {
        let win_clone = win.clone();
        win.on_window_event(move |event| {
            if let tauri::WindowEvent::Resized(_) = event {
                let is_fs = win_clone.is_fullscreen().unwrap_or(false);
                let prev = FS_STATE.swap(if is_fs { 1 } else { 0 }, Ordering::SeqCst);
                if !is_fs && prev == 1 {
                    // 全屏→非全屏转换：等下一次 Resized（windowDidExitFullscreen
                    // 里 tao 会 emit_resize_event）再聚焦，确保动画完全结束
                    FS_STATE.store(2, Ordering::SeqCst);
                } else if !is_fs && prev == 2 {
                    // 第二次 Resized：全屏退出流程彻底完成，恢复 first responder
                    FS_STATE.store(0, Ordering::SeqCst);
                    make_webview_first_responder(&win_clone);
                }
            }
        });
    }
}

/// 深度优先找 WKWebView：切到 atreader:// 本地页后视图可能被包进容器层，
/// 仅扫 contentView 直接子视图会漏掉，导致 firstResponder 设不上、快捷键失焦 beep。
#[cfg(all(target_os = "macos", not(test)))]
pub(crate) unsafe fn find_wkwebview(
    view: *mut objc::runtime::Object,
    wk_class: &objc::runtime::Class,
) -> Option<*mut objc::runtime::Object> {
    use objc::{msg_send, sel, sel_impl};
    type Id = *mut objc::runtime::Object;
    let is_wk: bool = msg_send![view, isKindOfClass: wk_class];
    if is_wk {
        return Some(view);
    }
    let subviews: Id = msg_send![view, subviews];
    if subviews.is_null() {
        return None;
    }
    let count: usize = msg_send![subviews, count];
    for i in 0..count {
        let child: Id = msg_send![subviews, objectAtIndex: i];
        if let Some(found) = find_wkwebview(child, wk_class) {
            return Some(found);
        }
    }
    None
}

/// 取窗口内的 WKWebView 指针（原生钩子用）。MockRuntime 的 ns_window 是假指针，
/// 单测里一律返回 None，避免 objc 调用 SIGSEGV。
#[cfg(target_os = "macos")]
pub(crate) fn window_wkwebview<R: Runtime>(
    win: &tauri::WebviewWindow<R>,
) -> Option<*mut objc::runtime::Object> {
    #[cfg(test)]
    {
        let _ = win;
        None
    }
    #[cfg(not(test))]
    {
        use objc::{class, msg_send, sel, sel_impl};
        type Id = *mut objc::runtime::Object;
        let ns_window = win.ns_window().ok()? as Id;
        if ns_window.is_null() {
            return None;
        }
        unsafe {
            let content_view: Id = msg_send![ns_window, contentView];
            if content_view.is_null() {
                return None;
            }
            find_wkwebview(content_view, class!(WKWebView))
        }
    }
}

/// 遍历 main 窗口 contentView 子视图找到 WKWebView，调 makeFirstResponder。
/// 等价于 wry WebView::focus()（Tauri 2.11 未暴露）。
#[cfg(target_os = "macos")]
pub(crate) fn make_webview_first_responder<R: Runtime>(win: &tauri::WebviewWindow<R>) {
    #[cfg(test)]
    let _ = win;
    #[cfg(not(test))]
    {
        use objc::runtime::Object;
        use objc::{msg_send, sel, sel_impl};
        type Id = *mut Object;

        let Ok(ns_window_ptr) = win.ns_window() else {
            return;
        };
        let ns_window = ns_window_ptr as Id;
        if ns_window.is_null() {
            return;
        }

        unsafe {
            // 只在主窗本就是 key window 时接管 firstResponder；否则（如设置窗在前台）
            // 不抢焦点，交给 Focused 事件处理。
            let is_key: bool = msg_send![ns_window, isKeyWindow];
            if !is_key {
                return;
            }
            if let Some(view) = window_wkwebview(win) {
                let _: () = msg_send![ns_window, makeFirstResponder: view];
            }
        }
    }
}

/// 守住焦点不变量：主窗口只要激活，WKWebView 必须是 firstResponder。
///
/// 否则遥控单键（Enter/方向键/PageUp）走 responder chain 无人消费 → NSBeep，
/// 而 ⌘ 组合键走 key equivalents 仍可用（「单键死、组合键活」指纹）。失焦触发点
/// 众多（菜单跟踪、跨站导航、全屏退出、应用切回……），逐个补会反复发作；统一在
/// 导航/激活漏斗调用本函数兜底。幂等：已是 firstResponder 时为无操作。
pub(crate) fn focus_main_webview<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(target_os = "macos")]
    if let Some(win) = app.get_webview_window("main") {
        make_webview_first_responder(&win);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// Chrome 风格的缩放级别
const ZOOM_LEVELS: [f64; 11] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];

/// 从设置文件读取当前站点的 zoom 值（zoom 按站点独立存储）
fn get_current_zoom<R: Runtime>(app: &AppHandle<R>, site_id: &str) -> f64 {
    let s = settings::read_settings(app).unwrap_or_else(|_| settings::default_settings());
    s.get("sites")
        .and_then(|sites| sites.get(site_id))
        .and_then(|site| site.get("zoom"))
        .and_then(|z| z.as_f64())
        .unwrap_or(1.0)
}

/// 保存 zoom 值到设置文件（按站点存储）
fn save_zoom<R: Runtime>(app: &AppHandle<R>, site_id: &str, zoom: f64) {
    let path = format!("sites.{}.zoom", site_id);
    let _ = settings::update_setting(app, &path, serde_json::json!(zoom));
    // 通知前端更新 UI
    let _ = app.emit("menu-action", "zoom_changed");
}

/// 计算下一个缩放级别
fn next_zoom_level(current: f64, zoom_in: bool) -> f64 {
    if zoom_in {
        for &level in &ZOOM_LEVELS {
            if level > current {
                return level;
            }
        }
        *ZOOM_LEVELS.last().unwrap()
    } else {
        for &level in ZOOM_LEVELS.iter().rev() {
            if level < current {
                return level;
            }
        }
        *ZOOM_LEVELS.first().unwrap()
    }
}

/// 插件网站菜单项信息
struct PluginSiteMenuItem {
    id: String,
    name: String,
    #[allow(dead_code)]
    url: String,
}

/// 原生端不知道远程页面当前是否已经进入正文，因此创建、重建和跨站导航时
/// 一律先禁用阅读功能。前端 MenuManager 在确认正文路由后再读取插件能力并启用。
pub fn disable_reader_menu_items<R: Runtime>(app: &AppHandle<R>) {
    menu_model::invalidate_reader_actions();
    let Some(menu) = app.menu() else { return };
    let Ok(top_items) = menu.items() else { return };
    disable_reader_items(&top_items);
}

fn disable_reader_items<R: Runtime>(items: &[MenuItemKind<R>]) {
    for item in items {
        if menu_model::is_reader_action(item.id().as_ref()) {
            if let Some(check_item) = item.as_check_menuitem() {
                let _ = check_item.set_enabled(false);
            } else if let Some(menu_item) = item.as_menuitem() {
                let _ = menu_item.set_enabled(false);
            }
        }
        if let Some(submenu) = item.as_submenu() {
            if let Ok(children) = submenu.items() {
                disable_reader_items(&children);
            }
        }
    }
}

fn for_each_menu_item<R: Runtime>(
    items: &[MenuItemKind<R>],
    id: &str,
    callback: &mut impl FnMut(&MenuItemKind<R>),
) {
    for item in items {
        if item.id().as_ref() == id {
            callback(item);
        }
        if let Some(submenu) = item.as_submenu() {
            if let Ok(children) = submenu.items() {
                for_each_menu_item(&children, id, callback);
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub fn set_menu_check_state<R: Runtime>(app: &AppHandle<R>, id: &str, checked: bool) {
    let Some(menu) = app.menu() else { return };
    let Ok(items) = menu.items() else { return };
    for_each_menu_item(&items, id, &mut |item| {
        if let Some(check) = item.as_check_menuitem() {
            let _ = check.set_checked(checked);
        }
    });
}

fn set_source_checks<R: Runtime>(items: &[MenuItemKind<R>], target: &tauri::menu::MenuId) {
    for item in items {
        if let Some(check) = item.as_check_menuitem() {
            let _ = check.set_checked(*item.id() == *target);
        }
        if let Some(submenu) = item.as_submenu() {
            if let Ok(children) = submenu.items() {
                set_source_checks(&children, target);
            }
        }
    }
}

/// 动态显示/隐藏编辑菜单
/// macOS 不支持隐藏 Submenu，只能 remove/insert
/// 这里用 remove_at + 重建的方式实现
pub fn set_edit_menu_visible<R: Runtime>(app: &AppHandle<R>, visible: bool) {
    let Some(menu) = app.menu() else { return };
    let Ok(top_items) = menu.items() else { return };

    // 查找编辑菜单的位置
    let mut edit_index: Option<usize> = None;
    for (i, top) in top_items.iter().enumerate() {
        let Some(submenu) = top.as_submenu() else {
            continue;
        };
        if submenu.id().as_ref() == menu_id::EDIT {
            edit_index = Some(i);
            break;
        }
    }

    match (visible, edit_index) {
        (false, Some(i)) => {
            // 隐藏：从菜单移除
            let _ = menu.remove_at(i);
        }
        (true, None) => {
            // macOS 有“应用、文件”两个前置菜单；其他平台只有“文件”。
            let edit_menu = match Submenu::with_id_and_items(
                app,
                menu_id::EDIT,
                "编辑",
                true,
                &[
                    &PredefinedMenuItem::undo(app, Some("撤销")).unwrap(),
                    &PredefinedMenuItem::redo(app, Some("重做")).unwrap(),
                    &PredefinedMenuItem::separator(app).unwrap(),
                    &PredefinedMenuItem::cut(app, Some("剪切")).unwrap(),
                    &PredefinedMenuItem::copy(app, Some("拷贝")).unwrap(),
                    &PredefinedMenuItem::paste(app, Some("粘贴")).unwrap(),
                    &PredefinedMenuItem::select_all(app, Some("全选")).unwrap(),
                ],
            ) {
                Ok(m) => m,
                Err(_) => return,
            };
            #[cfg(target_os = "macos")]
            let edit_index = 2;
            #[cfg(not(target_os = "macos"))]
            let edit_index = 1;
            let _ = menu.insert(&edit_menu, edit_index);
        }
        _ => {} // 状态已正确，无需操作
    }
}

/// 获取已安装插件的网站菜单项
fn get_plugin_site_items<R: Runtime>(handle: &tauri::AppHandle<R>) -> Vec<PluginSiteMenuItem> {
    let settings = settings::read_settings(handle).unwrap_or_else(|_| settings::default_settings());

    // 只显示当前启用的外部插件；被禁用的站点不能从菜单重新打开。
    // 展示顺序与 ⌘1~7 快捷键、书城切换浮层共用 ordered_enabled_sites 单点。
    match plugin_manager::get_installed_plugins(handle) {
        Ok(mut plugins) => sites::ordered_enabled_sites(&settings, &mut plugins)
            .into_iter()
            .map(|site| PluginSiteMenuItem {
                id: format!("switch_site_{}", site.id),
                name: site.name,
                url: site.home_url,
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// 构建「在线来源」子菜单。
/// 在线站点保持现有顺序，当前来源前面显示对勾；本地图书入口归入「文件」。
fn build_sources_menu<R: Runtime>(
    manager: &tauri::AppHandle<R>,
    plugin_sites: &[PluginSiteMenuItem],
    current_site_id: &str,
) -> tauri::Result<Option<Submenu<R>>> {
    let menu = Submenu::with_id(manager, menu_id::SOURCES, "在线来源", true)?;
    let target_id = format!("switch_site_{}", current_site_id);
    for site in plugin_sites {
        // site.id 形如 switch_site_<pluginId>
        let item = CheckMenuItem::with_id(
            manager,
            &site.id,
            &site.name,
            true,
            site.id == target_id,
            None::<&str>,
        )?;
        menu.append(&item)?;
    }
    if !plugin_sites.is_empty() {
        menu.append(&PredefinedMenuItem::separator(manager)?)?;
    }
    menu.append(&MenuItem::with_id(
        manager,
        "add_online_source",
        "添加在线来源…",
        true,
        None::<&str>,
    )?)?;
    Ok(Some(menu))
}

fn build_recent_books_menu<R: Runtime>(
    manager: &tauri::AppHandle<R>,
    manage_history: &MenuItem<R>,
) -> tauri::Result<Submenu<R>> {
    let menu = Submenu::with_id(manager, menu_id::RECENT, "最近打开", true)?;
    // 清除阅读历史后各书 last_opened_at 归零（书架保留）——零时间戳的书
    // 不算“最近打开”，过滤后自然落入下方空态。
    let recent: Vec<_> = crate::local_books::list_recent(manager)
        .into_iter()
        .filter(|book| book.last_opened_at > 0)
        .collect();
    if recent.is_empty() {
        menu.append(&MenuItem::with_id(
            manager,
            "no_recent_books",
            "暂无最近打开的图书",
            false,
            None::<&str>,
        )?)?;
    } else {
        let current_book_id = crate::local_books::current_book_id(manager);
        for book in recent.into_iter().take(10) {
            let item = CheckMenuItem::with_id(
                manager,
                format!("open_local_book_{}", book.book_id),
                &book.title,
                true,
                current_book_id.as_deref() == Some(book.book_id.as_str()),
                None::<&str>,
            )?;
            menu.append(&item)?;
        }
    }
    menu.append(&PredefinedMenuItem::separator(manager)?)?;
    menu.append(manage_history)?;
    Ok(menu)
}

/// 读取当前活跃站点 id（供书店菜单初始对勾与未知域名回退），来自 settings.global.lastSiteId
pub(crate) fn current_site_id<R: Runtime>(handle: &tauri::AppHandle<R>) -> String {
    crate::settings::read_settings(handle)
        .unwrap_or_else(|_| crate::settings::default_settings())
        .get("global")
        .and_then(|g| g.get("lastSiteId"))
        .and_then(|v| v.as_str())
        .unwrap_or("local")
        .to_string()
}

/// 切站权威状态：记录本次切站目标，用于在页面加载事件里校验落地页是否为目标站。
/// 旧页面（如多看受限书籍页）可能在切站瞬间自我跳转到别处、覆盖我们的导航；
/// 这里以「目标站」为权威，落地不是目标站就按事件重发导航（有限次，非计时器）。
struct PendingSiteSwitch {
    is_local: bool,
    domains: Vec<String>,
    target: String,
    attempts: u8,
}
static PENDING_SITE_SWITCH: std::sync::Mutex<Option<PendingSiteSwitch>> =
    std::sync::Mutex::new(None);
const MAX_SWITCH_REISSUE: u8 = 3;

fn site_domains<R: Runtime>(app: &tauri::AppHandle<R>, site_id: &str) -> Vec<String> {
    crate::plugin_manager::get_installed_plugins(app)
        .unwrap_or_default()
        .into_iter()
        .find(|plugin| plugin.id == site_id)
        .and_then(|plugin| plugin.site)
        .map(|site| match site.domain {
            serde_json::Value::String(domain) => vec![domain],
            serde_json::Value::Array(domains) => domains
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        })
        .unwrap_or_default()
}

fn note_site_switch<R: Runtime>(app: &tauri::AppHandle<R>, site_id: &str, target: &str) {
    let is_local = site_id == "local";
    let domains = if is_local { Vec::new() } else { site_domains(app, site_id) };
    if let Ok(mut guard) = PENDING_SITE_SWITCH.lock() {
        *guard = Some(PendingSiteSwitch {
            is_local,
            domains,
            target: target.to_string(),
            attempts: 0,
        });
    }
}

/// 是否仍有切站意图在博弈中（壳层落定钩子据此决定保持 disarm 还是恢复旧页）。
pub fn site_switch_pending() -> bool {
    PENDING_SITE_SWITCH
        .lock()
        .map(|guard| guard.is_some())
        .unwrap_or(false)
}

/// 主窗每次文档开始加载（或导航落定但未提交）时调用：若存在切站目标而落地页
/// 不属于目标站（被旧页劫持、或导航失败），立即以目标站为权威重发一次导航，
/// 直到落地正确或用尽重试。返回 true 表示已重发，调用方不应再按这个错误 URL 做事。
pub fn on_main_page_started<R: Runtime>(app: &tauri::AppHandle<R>, url: &tauri::Url) -> bool {
    let Ok(mut guard) = PENDING_SITE_SWITCH.lock() else {
        return false;
    };
    let Some(pending) = guard.as_ref() else {
        return false;
    };
    let landed = if pending.is_local {
        url.scheme() == "atreader" || url.host_str() == Some("atreader.localhost")
    } else {
        let host = url.host_str().unwrap_or("").to_ascii_lowercase();
        pending.domains.iter().any(|domain| {
            let domain = domain.to_ascii_lowercase();
            host == domain || host.ends_with(&format!(".{domain}"))
        })
    };
    if landed || pending.attempts >= MAX_SWITCH_REISSUE {
        let gave_up = !landed;
        *guard = None;
        drop(guard);
        if gave_up {
            crate::site_switch_mask::reveal_old_page(app);
        }
        return false;
    }
    let target = pending.target.clone();
    let attempts = pending.attempts + 1;
    if let Some(pending) = guard.as_mut() {
        pending.attempts = attempts;
    }
    drop(guard);
    log::warn!(
        target: "bookstore",
        "切站落地被劫持：landed={} target={} 第{}次重发",
        url.as_str(),
        target,
        attempts
    );
    // 劫持页刚提交：重铺过场 + disarm 它，用户全程只见过场、它也无法再取消重发。
    crate::site_switch_mask::reassert(app);
    if let Some(win) = app.get_webview_window("main") {
        if let Ok(target) = target.parse::<tauri::Url>() {
            // 本函数跑在 didCommitNavigation 回调里：同步 loadRequest 会被
            // WebKit 吞掉（实测重发后无任何加载事件）。排队到主循环下一轮再发。
            let _ = app.run_on_main_thread(move || {
                if let Some(win) = win.app_handle().get_webview_window("main") {
                    match win.navigate(target) {
                        Ok(()) => log::info!(target: "bookstore", "切站重发已提交"),
                        Err(error) => {
                            log::warn!(target: "bookstore", "切站重发失败：{error}");
                        }
                    }
                }
            });
            return true;
        }
    }
    false
}

/// 切换到指定站点（菜单点击和快捷键共用）
/// 写 lastSiteId → 更新对勾 → 禁用阅读菜单 → 导航
pub fn switch_to_site<R: Runtime>(app: &tauri::AppHandle<R>, site_id: &str) {
    let current = current_site_id(app);
    let is_same_site = site_id == current;
    // 预铺过场活在**旧页面**里，且目标站缩放到新文档 commit 才切换，
    // 直接按 WebView 当前实际缩放抵消（不猜 lastSiteId，连切与失败回退同样准确）。
    let veil_scale = crate::site_switch_mask::scale_for_current_webview();

    // Rust 端直接写入 lastSiteId
    let _ = crate::settings::update_setting(app, "global.lastSiteId", serde_json::json!(site_id));

    // 立即更新书店菜单对勾
    let target = tauri::menu::MenuId::from(format!("switch_site_{}", site_id).as_str());
    if let Some(menu) = app.menu() {
        if let Ok(items) = menu.items() {
            for_each_menu_item(&items, menu_id::SOURCES, &mut |item| {
                let Some(submenu) = item.as_submenu() else {
                    return;
                };
                if let Ok(sub_items) = submenu.items() {
                    set_source_checks(&sub_items, &target);
                }
            });
        }
    }

    // 如果点击的就是当前站点，只更新对勾，不导航
    if is_same_site {
        return;
    }

    // 新页面确认进入正文前，不允许旧站点能力残留在菜单中
    disable_reader_menu_items(app);

    let settings =
        crate::settings::read_settings(app).unwrap_or_else(|_| crate::settings::default_settings());
    let remember_page = settings
        .get("global")
        .and_then(|g| g.get("lastPage"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let target = if remember_page {
        settings
            .get("sites")
            .and_then(|s| s.get(site_id))
            .and_then(|s| s.get("lastReaderUrl"))
            .and_then(|u| u.as_str())
            .map(|s| s.to_string())
            // 无正文记忆时按「默认页面」设置回首页或书架
            .or_else(|| crate::sites::resolve_default_page_url(app, site_id))
    } else {
        crate::sites::resolve_default_page_url(app, site_id)
    };
    if let Some(url) = target {
        note_site_switch(app, site_id, &url);
        if let Some(win) = app.get_webview_window("main") {
            // 离开微信读书阅读页时窗口外观可能被 set_theme 钉住；跨站导航
            // 不会自动复位。先恢复系统跟随，避免新站点按泄漏的假主题首屏
            // 渲染（matchMedia 被劫持）后再闪烁修正。
            let _ = win.set_theme(None);
            // 离开本地：窗底复位中性暗色，在线站 commit 帧不残留本地纸色。
            let _ = win.set_background_color(Some(tauri::window::Color::from((26, 26, 26))));
            // 提交瞬间由壳层铺过场：最早可见，不依赖旧页面/新页面脚本。
            // 严禁在此处提前修改 WebView 缩放：此时屏幕上仍是旧页面及其预铺过场，
            // 提前切到目标站缩放会让旧页过场在等待响应期间按 target_zoom/old_zoom
            // 瞬间闪缩或闪大（如多看 175% 切 100% 站缩成 57%、反向暴涨至 175%）。
            // 目标站缩放推迟到 `PageLoadEvent::Started`（文档真正 commit）与
            // `compensate_veil_zoom` 成对执行，保证全程 webview_zoom × veil_scale ≡ 1.0。
            crate::site_switch_mask::show(app, veil_scale);
            match url.parse::<tauri::Url>() {
                Ok(u) => {
                    let _ = win.navigate(u);
                }
                Err(e) => {
                    if let Ok(mut guard) = PENDING_SITE_SWITCH.lock() {
                        *guard = None;
                    }
                    crate::site_switch_mask::reveal_old_page(app);
                    log::warn!(target: "bookstore", "Invalid URL '{}': {:?}", url, e);
                }
            }
        }
    }
}

/// 本地阅读页首帧纸色：与 local-reader `applyTypography` 同源（深色取背景黑度档，
/// 浅色固定纸色）。导航前把窗底设成它，commit 到首绘之间不露异色帧（否则浅色用户
/// 见暗帧、深色用户见亮帧，渐现动画反而把主题切换闪暴露出来）。
/// 按目标本地页取首帧纸色：书架跟随系统深浅（CSS media 首帧即生效），
/// 阅读页跟随用户主题设置（深色取背景黑度档）。
pub(crate) fn local_paper_color_for_url<R: Runtime>(
    app: &tauri::AppHandle<R>,
    url: &tauri::Url,
) -> tauri::window::Color {
    parse_hex_color(&local_look(app, url).1).unwrap_or(tauri::window::Color::from((26, 26, 26)))
}

/// 目标本地页的（主题, 纸色）。
pub(crate) fn local_look<R: Runtime>(
    app: &tauri::AppHandle<R>,
    url: &tauri::Url,
) -> (&'static str, String) {
    if crate::is_local_shelf_url(url) {
        let dark = app
            .get_webview_window("main")
            .and_then(|w| w.theme().ok())
            == Some(tauri::Theme::Dark);
        return (
            if dark { "dark" } else { "light" },
            if dark { "#17181a" } else { "#f7f7f5" }.to_string(),
        );
    }
    let settings =
        crate::settings::read_settings(app).unwrap_or_else(|_| crate::settings::default_settings());
    let cfg = settings.get("pluginConfigs").and_then(|c| c.get("local"));
    let dark = cfg.and_then(|c| c.get("theme")).and_then(|v| v.as_str()) == Some("dark");
    let paper = if dark {
        cfg.and_then(|c| c.get("backgroundBlackness"))
            .and_then(|v| v.as_str())
            .unwrap_or("#16171a")
    } else {
        "#f5f1e8"
    };
    (if dark { "dark" } else { "light" }, paper.to_string())
}

/// 本地页工具栏/导航栏的持久化隐藏态：首帧就要生效，否则进页先闪一下再藏。
pub(crate) fn local_bars_hidden<R: Runtime>(app: &tauri::AppHandle<R>) -> (bool, bool) {
    let settings =
        crate::settings::read_settings(app).unwrap_or_else(|_| crate::settings::default_settings());
    let site = settings.get("sites").and_then(|s| s.get("local"));
    let flag = |key: &str| {
        site.and_then(|s| s.get(key))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    };
    (flag("hideToolbar"), flag("hideNavbar"))
}

/// 导航前把目标本地页的主题/纸色写进 window.name：跨导航存活的同步通道，
/// 供 local-reader.html 首绘前读取（atreader:// 源下 localStorage 不可用，实测）。
pub(crate) fn prime_local_look<R: Runtime>(app: &tauri::AppHandle<R>, url: &tauri::Url) {
    let (theme, paper) = local_look(app, url);
    let (tb, nb) = local_bars_hidden(app);
    let js = format!(
        "window.name=JSON.stringify({{atreaderLook:{{theme:'{theme}',paper:'{paper}',tb:{tb},nb:{nb}}}}});"
    );
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.eval(&js);
    }
}

/// 首帧主题的**唯一可靠同步通道**：URL 参数。localStorage 在 atreader:// 源下
/// 抛 SecurityError、window.name 被 WebKit 跨域导航清空（均实测），只有 URL
/// 必然存活。先剔除旧 look/tb/nb 再追加，避免记忆 URL 里的过期状态覆盖当前设置。
pub(crate) fn with_local_look(
    url: &tauri::Url,
    theme: &str,
    paper: &str,
    tb: bool,
    nb: bool,
) -> tauri::Url {
    let mut out = url.clone();
    let pairs: Vec<(String, String)> = out
        .query_pairs()
        .filter(|(k, _)| k != "look" && k != "tb" && k != "nb")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    out.set_query(None);
    {
        let mut q = out.query_pairs_mut();
        for (k, v) in pairs {
            q.append_pair(&k, &v);
        }
        q.append_pair("look", &format!("{theme}.{}", paper.trim_start_matches('#')));
        q.append_pair("tb", if tb { "1" } else { "0" });
        q.append_pair("nb", if nb { "1" } else { "0" });
    }
    out
}

fn parse_hex_color(hex: &str) -> Option<tauri::window::Color> {
    let h = hex.trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some(tauri::window::Color::from((r, g, b)))
}

/// 切换到「本地图书」书城（书城列表序号 0）：允许恢复且有正文记忆时回到
/// 上次图书，否则打开本地书架页。已在本地页面时只写 lastSiteId 不重复导航。
pub fn switch_to_local<R: Runtime>(app: &tauri::AppHandle<R>) {
    let already_local = app
        .get_webview_window("main")
        .and_then(|window| window.url().ok())
        .is_some_and(|url| {
            crate::local_books::is_local_reader_url(&url) || crate::is_local_shelf_url(&url)
        });
    let _ = crate::settings::update_setting(app, "global.lastSiteId", serde_json::json!("local"));
    if already_local {
        return;
    }
    disable_reader_menu_items(app);
    let settings =
        crate::settings::read_settings(app).unwrap_or_else(|_| crate::settings::default_settings());
    let remember_page = settings
        .get("global")
        .and_then(|g| g.get("lastPage"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let last_reader_url = remember_page
        .then(|| {
            settings
                .get("sites")
                .and_then(|s| s.get("local"))
                .and_then(|s| s.get("lastReaderUrl"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .flatten();
    let url = last_reader_url
        .and_then(|value| value.parse::<tauri::Url>().ok())
        .filter(|url| crate::local_books::is_local_reader_url(url))
        .unwrap_or_else(crate::local_shelf_page_url);
    note_site_switch(app, "local", url.as_str());
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_theme(None);
        // 窗底先换成目标纸色：commit 到首绘之间不露异色帧。
        let (theme, paper) = local_look(app, &url);
        let _ = win.set_background_color(Some(
            parse_hex_color(&paper).unwrap_or(tauri::window::Color::from((26, 26, 26))),
        ));
        // 首帧主题同步通道（window.name 同源存活 + URL 参数跨域存活）。
        prime_local_look(app, &url);
        let (tb, nb) = local_bars_hidden(app);
        let nav_url = with_local_look(&url, theme, &paper, tb, nb);
        // 本地页面加载极快，过场只会一闪而过，切本地不铺过场。
        // 本地缩放延后至 PageLoadEvent::Started（本地文档 commit）应用，离开高缩放在线站时旧页不闪缩。
        let _ = win.navigate(nav_url);
    }
}

// Re-export monitor module functions for convenience
#[cfg(target_os = "macos")]
use crate::monitor::{
    get_current_monitor_index as get_current_screen_index, get_macos_display_names,
    move_main_window_to_monitor, start_position_monitoring,
};

#[cfg(target_os = "windows")]
use crate::monitor::{
    get_current_monitor_index as get_current_screen_index, get_display_names,
    move_main_window_to_monitor, start_position_monitoring,
};

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use crate::monitor::{
    get_current_monitor_index as get_current_screen_index, get_display_names,
    move_main_window_to_monitor,
};

/// Build menu items for available monitors (excluding current)
/// Returns a vector of menu items that can be added directly to the window menu
fn build_monitor_menu_items<R: Runtime>(
    handle: &tauri::AppHandle<R>,
) -> tauri::Result<Vec<MenuItem<R>>> {
    let mut monitor_items = Vec::new();

    // Get the index of the screen that the main window is on
    let current_screen_index = get_current_screen_index(handle);

    // Get display names based on platform
    #[cfg(target_os = "macos")]
    let display_names = get_macos_display_names();

    #[cfg(not(target_os = "macos"))]
    let display_names = get_display_names(handle);

    // Use Tauri's available_monitors to get all monitors
    if let Ok(monitors) = handle.available_monitors() {
        for (index, _monitor) in monitors.iter().enumerate() {
            // Skip if this is the monitor where the main window is currently located
            let should_skip = current_screen_index == Some(index);

            if should_skip {
                continue; // Skip current monitor
            }

            // Get display name or fall back to generic name
            let name_str: String = display_names
                .get(index)
                .cloned()
                .unwrap_or_else(|| format!("显示器 {}", index + 1));

            // Create menu item with ID like "move_to_monitor_0"
            let item_id = format!("move_to_monitor_{}", index);
            // Use Chinese double quotes: "..."
            let left_quote = "\u{201C}"; // "
            let right_quote = "\u{201D}"; // "
            let item_text = format!("移到 {}{}{}", left_quote, name_str, right_quote);

            if let Ok(item) = MenuItem::with_id(handle, &item_id, &item_text, true, None::<&str>) {
                monitor_items.push(item);
            }
        }
    }

    Ok(monitor_items)
}

/// 处理菜单动作（菜单点击和前端快捷键模拟共用）
///
/// 背景：Windows + WebView2 下 muda 菜单 accelerator 全面失效（Edge 引擎在菜单
/// 消息循环之前消费了所有 Ctrl 系列键盘事件），前端需要通过 keydown 监听模拟
/// 快捷键，调用此函数复用菜单点击逻辑。
/// macOS 上菜单 accelerator 正常工作，此函数仅供菜单点击和前端模拟调用。
fn open_settings_target<R: Runtime>(
    app: &AppHandle<R>,
    page: &str,
    anchor: Option<&str>,
    action: Option<&str>,
) {
    let target = SettingsTarget {
        page: page.to_string(),
        anchor: anchor.map(str::to_string),
        action: action.map(str::to_string),
    };
    if let Ok(mut pending) = PENDING_SETTINGS_TARGET.lock() {
        *pending = Some(target.clone());
    }
    let page_value = target.page.clone();
    let anchor_value = target.anchor.clone();
    let action_value = target.action.clone();
    let url = {
        let mut query = format!("?tab={}", page_value);
        if let Some(anchor) = anchor_value.as_deref() {
            query.push_str("&anchor=");
            query.push_str(anchor);
        }
        if let Some(action) = action_value.as_deref() {
            query.push_str("&action=");
            query.push_str(action);
        }
        format!("settings.html{query}")
    };
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(win) = app_clone.get_webview_window("settings") {
            let _ = win.set_focus();
            let _ = win.emit("settings-target-pending", ());
        } else {
            let _ = WebviewWindowBuilder::new(&app_clone, "settings", WebviewUrl::App(url.into()))
                .title("设置")
                .inner_size(900.0, 700.0)
                .min_inner_size(760.0, 560.0)
                .center()
                .resizable(true)
                .build();
        }
    });
}

#[tauri::command]
pub fn claim_settings_target(
    window: tauri::WebviewWindow,
) -> Result<Option<SettingsTarget>, String> {
    if window.label() != "settings" {
        return Err("只有设置窗口可以领取设置导航目标".to_string());
    }
    PENDING_SETTINGS_TARGET
        .lock()
        .map(|mut pending| pending.take())
        .map_err(|_| "设置导航状态锁已损坏".to_string())
}

/// 当前进程物理内存占用（字节）。
/// macOS 取 MACH_TASK_BASIC_INFO 的 resident_size（RSS，已与 `ps` 对拍一致），
/// Windows 取 PrivateUsage（任务管理器「提交大小」口径）。
/// 仅统计主进程；WKWebView / WebView2 渲染子进程暂不聚合。
#[cfg(target_os = "macos")]
fn current_process_memory_bytes() -> Option<u64> {
    // mach/task_info.h：MACH_TASK_BASIC_INFO = 20，结构 48 字节（count 12），
    // resident_size 位于偏移 8..16。曾尝试 proc_pidinfo(PROC_PIDTASKINFO) 与
    // TASK_VM_INFO 的 phys_footprint：前者 flavor 常量与文档不符，后者该
    // 字段实测恒为 0（真机 2026-09 实证），故采用稳定多年的 RSS 口径。
    const MACH_TASK_BASIC_INFO: u32 = 20;

    #[repr(C, align(8))]
    struct MachTaskBasicInfoBuffer([u8; 48]);

    extern "C" {
        fn task_info(
            target: u32,
            flavor: u32,
            task_info_out: *mut std::os::raw::c_void,
            task_info_outCnt: *mut u32,
        ) -> i32;

        static mach_task_self_: u32;
    }

    unsafe {
        let mut buffer = MachTaskBasicInfoBuffer([0u8; 48]);
        let mut count = (buffer.0.len() / 4) as u32;
        let ret = task_info(
            mach_task_self_,
            MACH_TASK_BASIC_INFO,
            buffer.0.as_mut_ptr() as *mut std::os::raw::c_void,
            &mut count,
        );
        if ret != 0 {
            return None;
        }
        let resident = u64::from_ne_bytes(buffer.0[8..16].try_into().ok()?);
        (resident > 0).then_some(resident)
    }
}

#[cfg(target_os = "windows")]
fn current_process_memory_bytes() -> Option<u64> {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    unsafe {
        let mut counters: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX as *mut _,
            counters.cb,
        );
        (ok != 0)
            .then(|| counters.PrivateUsage as u64)
            .filter(|bytes| *bytes > 0)
    }
}

/// 其余平台未发布，统一显示未知占位。
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn current_process_memory_bytes() -> Option<u64> {
    None
}

fn format_memory_toast(bytes: u64) -> String {
    format!("{} MB", bytes / (1024 * 1024))
}

fn action_requires_main_focus(id: &str) -> bool {
    matches!(
        id,
        "refresh"
            | "back"
            | "forward"
            | "reader_wide"
            | "show_memory"
            | "hide_toolbar"
            | "hide_navbar"
            | "auto_flip"
            | "reader_prev_page"
            | "reader_next_page"
            | "reader_prev_chapter"
            | "reader_next_chapter"
            | "reader_style"
            | "zoom_in"
            | "zoom_out"
            | "zoom_reset"
            | "bookstore_shelf"
            | "toggle_fullscreen"
    )
}

pub fn handle_menu_action<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<(), String> {
    if action_requires_main_focus(id) && !menu_model::is_main_window_focused() {
        return Err(format!("当前窗口不能执行菜单动作：{id}"));
    }
    if menu_model::is_reader_action(id) && !menu_model::is_reader_action_enabled(id) {
        return Err(format!("当前页面不支持菜单动作：{id}"));
    }
    if menu_model::is_reader_action(id) {
        let Some(window) = app.get_webview_window("main") else {
            return Err("主阅读窗口不存在".to_string());
        };
        let url = window
            .url()
            .map_err(|error| format!("无法读取主窗口地址：{error}"))?;
        if !sites::reader_action_supported(app, &url, id) {
            disable_reader_menu_items(app);
            return Err(format!("非阅读页面不能执行菜单动作：{id}"));
        }
    }
    match id {
        "open_local_book" => {
            crate::local_books::open_dialog(app);
        }
        "refresh" => {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.eval("window.location.reload()");
            }
        }
        "back" => {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.eval("window.__ATREADER_RUNTIME__?.back ? window.__ATREADER_RUNTIME__.back() : window.history.back()");
            }
        }
        "forward" => {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.eval("window.__ATREADER_RUNTIME__?.forward ? window.__ATREADER_RUNTIME__.forward() : window.history.forward()");
            }
        }
        "reader_wide" => {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.emit("menu-action", "reader_wide");
            }
        }
        "hide_toolbar" => {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.emit("menu-action", "hide_toolbar");
            }
        }
        "hide_navbar" => {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.emit("menu-action", "hide_navbar");
            }
        }
        "auto_flip" => {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.emit("menu-action", "auto_flip");
            }
        }
        "reader_prev_page" | "reader_next_page" | "reader_prev_chapter" | "reader_next_chapter" => {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.emit("menu-action", id);
            }
        }
        "reader_style" => {
            if let Some(win) = app.get_webview_window("main") {
                // 菜单栏隐藏时先解除隐藏，再弹出阅读样式面板，
                // 否则隐藏态下用户无从操作菜单、样式调不出来。
                #[cfg(target_os = "windows")]
                crate::commands::show_menu_bar_persistent(app);
                let _ = win.emit("menu-action", id);
            }
        }
        "zoom_in" => {
            if let Some(win) = app.get_webview_window("main") {
                let site_id = current_site_id(app);
                let current = get_current_zoom(app, &site_id);
                let next = next_zoom_level(current, true);
                crate::commands::set_main_zoom(app, next);
                crate::site_switch_mask::sync_active_veil_zoom(app);
                save_zoom(app, &site_id, next);
                let pct = (next * 100.0).round() as i32;
                let _ = win.emit("show-toast", format!("{}%", pct));
            }
        }
        "zoom_out" => {
            if let Some(win) = app.get_webview_window("main") {
                let site_id = current_site_id(app);
                let current = get_current_zoom(app, &site_id);
                let next = next_zoom_level(current, false);
                crate::commands::set_main_zoom(app, next);
                crate::site_switch_mask::sync_active_veil_zoom(app);
                save_zoom(app, &site_id, next);
                let pct = (next * 100.0).round() as i32;
                let _ = win.emit("show-toast", format!("{}%", pct));
            }
        }
        "zoom_reset" => {
            if let Some(win) = app.get_webview_window("main") {
                let site_id = current_site_id(app);
                crate::commands::set_main_zoom(app, 1.0);
                crate::site_switch_mask::sync_active_veil_zoom(app);
                save_zoom(app, &site_id, 1.0);
                let _ = win.emit("show-toast", "100%");
            }
        }
        // 遥控器主页键长按：按全局「默认页面」设置回书城首页或书架（书架
        // 未配置回退首页）。本地书由 local-reader 前端直接回本地书架——
        // 本地书屋无首页，书架即首页，不经过这里也不受设置影响。
        "bookstore_shelf" => {
            let site_id = current_site_id(app);
            log::info!(target: "bookstore", "bookstore_shelf: site={site_id}");
            if site_id == "local" {
                return Ok(());
            }
            let url = crate::sites::resolve_default_page_url(app, &site_id);
            let Some(url) = url else {
                log::warn!(target: "bookstore", "bookstore_shelf: 未解析到 {site_id} 的首页/书架 URL");
                return Ok(());
            };
            log::info!(target: "bookstore", "bookstore_shelf: navigate {url}");
            if let Some(win) = app.get_webview_window("main") {
                // 跨页外观复位；目标站缩放由 PageLoadEvent::Started 统一按落地 URL 应用
                let _ = win.set_theme(None);
                match url.parse::<tauri::Url>() {
                    Ok(u) => {
                        let _ = win.navigate(u);
                    }
                    Err(e) => log::warn!(target: "bookstore", "Invalid URL '{}': {:?}", url, e),
                }
            }
        }
        "show_memory" => {
            if let Some(win) = app.get_webview_window("main") {
                let text = current_process_memory_bytes()
                    .map(format_memory_toast)
                    .unwrap_or_else(|| "内存占用未知".to_string());
                let _ = win.emit("show-toast", text);
            }
        }
        "toggle_fullscreen" => {
            if let Some(win) = app.get_webview_window("main") {
                if let Ok(is_fullscreen) = win.is_fullscreen() {
                    let _ = win.set_fullscreen(!is_fullscreen);
                    // Windows: 全屏时自动隐藏菜单栏，退出全屏时恢复。
                    // 回读自愈与 toggle_menu_bar 同构：真值校验走
                    // is_menu_visible，达成后才同步 MENU_HIDDEN
                    #[cfg(target_os = "windows")]
                    {
                        let hidden_after = !is_fullscreen; // 进入全屏(切前非全屏)→隐藏
                        if crate::commands::set_menu_bar_hidden(app, &win, hidden_after) {
                            crate::commands::sync_menu_hidden_for_fullscreen(app, hidden_after);
                        } else {
                            log::error!("全屏切换时同步菜单栏失败且自愈未达成");
                        }
                        // 全屏状态广播：前端据此启用「鼠标碰顶边唤出菜单栏」
                        // 命中带（hover reveal）。Windows 全屏是 borderless，
                        // OS 层无顶边唤出行为，需应用自建命中区
                        let _ = win.emit("fullscreen-changed", !is_fullscreen);
                    }
                    // Linux 的沉浸控件也依赖此事件在全屏时让位给退出按钮。
                    #[cfg(target_os = "linux")]
                    let _ = win.emit("fullscreen-changed", !is_fullscreen);
                    // macOS first responder 恢复由 watch_fullscreen_exit 负责
                    //（objc makeFirstResponder，此处立即聚焦会被全屏动画冲掉）
                }
            }
        }
        "settings" => {
            open_settings_target(app, "general", None, None);
        }
        "settings_reading" => open_settings_target(app, "reading", Some("auto-flip"), None),
        "show_bookstore_switcher" => crate::bookstore_switcher_window::toggle(app),
        "add_online_source" => {
            // 与「管理内容与扩展」区分：添加来源引导到官网插件 catalog，
            // 用默认浏览器打开，避免和上一层设置入口重复。
            use tauri_plugin_opener::OpenerExt;
            let _ = app
                .opener()
                .open_url("https://reader.dengcb.com/#plugins", None::<&str>);
        }
        "settings_content" => open_settings_target(app, "content", None, None),
        "settings_data" => {
            // 最近打开 → 打开本地书架：直接进本地书架页（本地书目与封面管理）
            let url = crate::local_shelf_page_url();
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_theme(None);
                let _ = win.navigate(url);
            }
        }
        "shortcuts" => open_settings_target(app, "reading", Some("shortcuts"), None),
        "help" => {
            use tauri_plugin_opener::OpenerExt;
            let _ = app.opener().open_url(
                "https://github.com/dengcb/weixin-reader-desktop#readme",
                None::<&str>,
            );
        }
        "feedback" => {
            use tauri_plugin_opener::OpenerExt;
            let _ = app.opener().open_url(
                "https://github.com/dengcb/weixin-reader-desktop/issues",
                None::<&str>,
            );
        }
        "about" => open_settings_target(app, "about", None, None),
        "check_update" => {
            // 静默更新完成下载后，菜单文本已变为「重启并安装」——此时点击
            // 必须执行重启安装，而不是再次打开关于页（此前文本与行为脱节：
            // 用户点击后只打开了关于窗口，已下载的更新永远不生效）
            if crate::update::is_update_downloaded(app.clone()) {
                let app_handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = crate::update::install_update_now(app_handle).await {
                        log::error!("[Update] 重启并安装失败：{error}");
                    }
                });
            } else {
                open_settings_target(app, "about", Some("update"), Some("check_update"));
            }
        }
        "stealth" => crate::commands::toggle_stealth(app.clone()),
        "toggle_menu" => crate::commands::toggle_menu_bar(app.clone()),
        _ => {}
    }
    Ok(())
}

/// 创建完整菜单树。启动和动态重建必须共用这一入口，避免菜单结构与状态句柄
/// 在两个实现中逐渐分叉。平台差异只保留在顶层菜单顺序和系统预定义项目上。
fn build_app_menu<R: Runtime>(
    handle: &tauri::AppHandle<R>,
) -> tauri::Result<(Menu<R>, MenuItem<R>)> {
    let document = settings::read_settings(handle).unwrap_or_else(|_| settings::default_settings());
    let initial = initial_settings_from_document(&document);
    // 仅 macOS 应用菜单使用；Windows 下避免 unused 警告。
    #[cfg(target_os = "macos")]
    let app_name = "艾特阅读";

    let about = MenuItem::with_id(handle, "about", "关于艾特阅读", true, None::<&str>)?;
    let check_update = MenuItem::with_id(handle, "check_update", "检查更新…", true, None::<&str>)?;
    let settings = MenuItem::with_id(handle, "settings", "设置…", true, Some("CmdOrCtrl+,"))?;
    let settings_reading = MenuItem::with_id(
        handle,
        "settings_reading",
        "自动翻页设置…",
        true,
        None::<&str>,
    )?;
    let settings_content = MenuItem::with_id(
        handle,
        "settings_content",
        "管理内容与扩展…",
        true,
        None::<&str>,
    )?;
    let settings_data =
        MenuItem::with_id(handle, "settings_data", "打开本地书架…", true, None::<&str>)?;

    let open_local = MenuItem::with_id(
        handle,
        "open_local_book",
        "打开本地图书…",
        true,
        Some("CmdOrCtrl+Shift+O"),
    )?;
    let recent_menu = build_recent_books_menu(handle, &settings_data)?;
    let file_sep = PredefinedMenuItem::separator(handle)?;
    // 仅 macOS 文件菜单使用；Windows 分支不展示关闭窗口项。
    #[cfg(target_os = "macos")]
    let close_window = PredefinedMenuItem::close_window(handle, Some("关闭窗口"))?;

    #[cfg(target_os = "macos")]
    let file_menu = Submenu::with_id_and_items(
        handle,
        menu_id::FILE,
        "文件",
        true,
        &[&open_local, &recent_menu, &file_sep, &close_window],
    )?;

    #[cfg(not(target_os = "macos"))]
    let file_menu = {
        let quit = PredefinedMenuItem::quit(handle, Some("退出"))?;
        let file_sep3 = PredefinedMenuItem::separator(handle)?;
        Submenu::with_id_and_items(
            handle,
            menu_id::FILE,
            "文件",
            true,
            &[
                &open_local,
                &recent_menu,
                &file_sep,
                &settings,
                &file_sep3,
                &quit,
            ],
        )?
    };

    let refresh = MenuItem::with_id(handle, "refresh", "重新加载", true, Some("CmdOrCtrl+R"))?;
    let back = MenuItem::with_id(handle, "back", "后退", true, Some("CmdOrCtrl+["))?;
    let forward = MenuItem::with_id(handle, "forward", "前进", true, Some("CmdOrCtrl+]"))?;
    let prev_page = MenuItem::with_id(handle, "reader_prev_page", "上一页 ←", true, None::<&str>)?;
    let next_page = MenuItem::with_id(handle, "reader_next_page", "下一页 →", true, None::<&str>)?;
    let prev_chapter = MenuItem::with_id(
        handle,
        "reader_prev_chapter",
        "上一章 ↑",
        true,
        None::<&str>,
    )?;
    let next_chapter = MenuItem::with_id(
        handle,
        "reader_next_chapter",
        "下一章 ↓",
        true,
        None::<&str>,
    )?;
    let auto_flip = CheckMenuItem::with_id(
        handle,
        "auto_flip",
        "自动翻页",
        true,
        initial.auto_flip_active,
        Some(crate::shortcut_catalog::accelerator_for(&document, "auto_flip")),
    )?;
    let reader_style = MenuItem::with_id(handle, "reader_style", "阅读样式…", true, None::<&str>)?;
    let reading_sep = PredefinedMenuItem::separator(handle)?;
    let reading_sep2 = PredefinedMenuItem::separator(handle)?;
    let reading_menu = Submenu::with_id_and_items(
        handle,
        menu_id::READING,
        "阅读",
        true,
        &[
            &prev_page,
            &next_page,
            &prev_chapter,
            &next_chapter,
            &reading_sep,
            &auto_flip,
            &settings_reading,
            &reading_sep2,
            &reader_style,
        ],
    )?;

    let sources = build_sources_menu(
        handle,
        &get_plugin_site_items(handle),
        &current_site_id(handle),
    )?;
    let go_sep = PredefinedMenuItem::separator(handle)?;
    let go_sep2 = PredefinedMenuItem::separator(handle)?;
    // ⌘/Ctrl+L 由原生菜单快捷键捕获：即使站点 webview 丢了 firstResponder 也能唤起，
    // 浮层是应用自有窗口，与站点页面隔离。
    let show_switcher = MenuItem::with_id(
        handle,
        "show_bookstore_switcher",
        "切换书城…",
        true,
        Some(crate::shortcut_catalog::accelerator_for(&document, "show_bookstore_switcher")),
    )?;
    let go_items: Vec<&dyn tauri::menu::IsMenuItem<R>> = match sources.as_ref() {
        Some(sources) => vec![
            &back,
            &forward,
            &show_switcher,
            &go_sep,
            sources,
            &go_sep2,
            &settings_content,
        ],
        None => vec![
            &back,
            &forward,
            &show_switcher,
            &go_sep,
            &go_sep2,
            &settings_content,
        ],
    };
    let go_menu = Submenu::with_id_and_items(handle, menu_id::GO, "前往", true, &go_items)?;

    let zoom_reset =
        MenuItem::with_id(handle, "zoom_reset", "实际大小", true, Some("CmdOrCtrl+0"))?;
    let zoom_in = MenuItem::with_id(handle, "zoom_in", "放大", true, Some("CmdOrCtrl+="))?;
    let zoom_out = MenuItem::with_id(handle, "zoom_out", "缩小", true, Some("CmdOrCtrl+-"))?;
    let zoom_sep = PredefinedMenuItem::separator(handle)?;
    let zoom_menu = Submenu::with_id_and_items(
        handle,
        menu_id::ZOOM,
        "页面缩放",
        true,
        &[&zoom_in, &zoom_out, &zoom_sep, &zoom_reset],
    )?;
    let reader_wide = CheckMenuItem::with_id(
        handle,
        "reader_wide",
        "宽屏阅读",
        true,
        initial.reader_wide,
        Some(crate::shortcut_catalog::accelerator_for(&document, "reader_wide")),
    )?;
    let hide_toolbar = CheckMenuItem::with_id(
        handle,
        "hide_toolbar",
        "隐藏阅读工具栏",
        true,
        initial.hide_toolbar,
        Some(crate::shortcut_catalog::accelerator_for(&document, "hide_toolbar")),
    )?;
    let hide_navbar = CheckMenuItem::with_id(
        handle,
        "hide_navbar",
        "隐藏阅读导航栏",
        true,
        initial.hide_navbar,
        Some(crate::shortcut_catalog::accelerator_for(&document, "hide_navbar")),
    )?;
    #[cfg(target_os = "macos")]
    let fullscreen = PredefinedMenuItem::fullscreen(handle, Some("切换全屏"))?;
    #[cfg(not(target_os = "macos"))]
    let fullscreen = MenuItem::with_id(handle, "toggle_fullscreen", "切换全屏", true, Some("F11"))?;
    let view_sep = PredefinedMenuItem::separator(handle)?;
    let view_sep2 = PredefinedMenuItem::separator(handle)?;
    let view_sep3 = PredefinedMenuItem::separator(handle)?;
    #[cfg(target_os = "windows")]
    let toggle_menu = CheckMenuItem::with_id(
        handle,
        "toggle_menu",
        "显示菜单栏\tCtrl+H",
        true,
        crate::commands::is_menu_bar_visible(),
        None::<&str>,
    )?;

    #[cfg(target_os = "windows")]
    let view_menu = Submenu::with_id_and_items(
        handle,
        menu_id::VIEW,
        "视图",
        true,
        &[
            &refresh,
            &view_sep,
            &zoom_menu,
            &view_sep2,
            &reader_wide,
            &hide_toolbar,
            &hide_navbar,
            &view_sep3,
            &fullscreen,
            &toggle_menu,
        ],
    )?;
    #[cfg(not(target_os = "windows"))]
    let view_menu = Submenu::with_id_and_items(
        handle,
        menu_id::VIEW,
        "视图",
        true,
        &[
            &refresh,
            &view_sep,
            &zoom_menu,
            &view_sep2,
            &reader_wide,
            &hide_toolbar,
            &hide_navbar,
            &view_sep3,
            &fullscreen,
        ],
    )?;

    let minimize = PredefinedMenuItem::minimize(handle, Some("最小化"))?;
    let monitor_items = build_monitor_menu_items(handle)?;
    let monitor_menu = Submenu::with_id(
        handle,
        "menu_monitors",
        "移动到显示器",
        !monitor_items.is_empty(),
    )?;
    for item in &monitor_items {
        monitor_menu.append(item)?;
    }
    let window_sep = PredefinedMenuItem::separator(handle)?;
    let stealth = MenuItem::with_id(
        handle,
        "stealth",
        "快速隐藏",
        true,
        Some(crate::shortcut_catalog::accelerator_for(&document, "stealth")),
    )?;
    let window_menu = Submenu::with_id_and_items(
        handle,
        menu_id::WINDOW,
        "窗口",
        true,
        &[&minimize, &monitor_menu, &window_sep, &stealth],
    )?;

    #[cfg(not(target_os = "macos"))]
    let help_menu = {
        let help_sep = PredefinedMenuItem::separator(handle)?;
        Submenu::with_id_and_items(
            handle,
            menu_id::HELP,
            "帮助",
            true,
            &[
                &MenuItem::with_id(handle, "shortcuts", "快捷键参考…", true, None::<&str>)?,
                &MenuItem::with_id(handle, "show_memory", "内存占用", true, Some(crate::shortcut_catalog::accelerator_for(&document, "show_memory")))?,
                &MenuItem::with_id(handle, "help", "使用帮助", true, None::<&str>)?,
                &MenuItem::with_id(handle, "feedback", "反馈问题", true, None::<&str>)?,
                &help_sep,
                &check_update,
                &about,
            ],
        )?
    };
    #[cfg(target_os = "macos")]
    let help_menu = {
        Submenu::with_id_and_items(
            handle,
            menu_id::HELP,
            "帮助",
            true,
            &[
                &MenuItem::with_id(handle, "shortcuts", "快捷键参考…", true, None::<&str>)?,
                &MenuItem::with_id(handle, "show_memory", "内存占用", true, Some(crate::shortcut_catalog::accelerator_for(&document, "show_memory")))?,
                &MenuItem::with_id(handle, "help", "使用帮助", true, None::<&str>)?,
                &MenuItem::with_id(handle, "feedback", "反馈问题", true, None::<&str>)?,
            ],
        )?
    };

    #[cfg(target_os = "macos")]
    let app_menu = {
        let app_sep = PredefinedMenuItem::separator(handle)?;
        let app_sep2 = PredefinedMenuItem::separator(handle)?;
        let app_sep3 = PredefinedMenuItem::separator(handle)?;
        let hide = PredefinedMenuItem::hide(handle, Some("隐藏"))?;
        let hide_others = PredefinedMenuItem::hide_others(handle, Some("隐藏其他"))?;
        let show_all = PredefinedMenuItem::show_all(handle, Some("显示全部"))?;
        let quit = PredefinedMenuItem::quit(handle, Some("退出艾特阅读"))?;
        Submenu::with_id_and_items(
            handle,
            "menu_app",
            app_name,
            true,
            &[
                &about,
                &check_update,
                &app_sep,
                &settings,
                &app_sep2,
                &hide,
                &hide_others,
                &show_all,
                &app_sep3,
                &quit,
            ],
        )?
    };

    #[cfg(target_os = "macos")]
    let menu = Menu::with_items(
        handle,
        &[
            &app_menu,
            &file_menu,
            &reading_menu,
            &go_menu,
            &view_menu,
            &window_menu,
            &help_menu,
        ],
    )?;
    #[cfg(not(target_os = "macos"))]
    let menu = Menu::with_items(
        handle,
        &[
            &file_menu,
            &reading_menu,
            &go_menu,
            &view_menu,
            &window_menu,
            &help_menu,
        ],
    )?;

    Ok((menu, check_update))
}

/// Rebuild the entire menu (called after window moves)
/// This recreates the menu with updated monitor items based on current window position
pub fn rebuild_full_menu<R: Runtime>(handle: &tauri::AppHandle<R>) -> tauri::Result<()> {
    let (menu, check_update) = build_app_menu(handle)?;
    handle.set_menu(menu)?;
    if let Some(state) = handle.try_state::<crate::update::MenuState<R>>() {
        if let Ok(mut guard) = state.check_update_item.lock() {
            *guard = Some(check_update);
        }
    }
    disable_reader_menu_items(handle);
    // set_menu 会把 (Windows 上已隐藏的) 菜单栏重新挂回窗口——rebuild
    // 必须感知 MENU_HIDDEN，否则隐藏状态下任何一次重建（窗口移动/插件
    // 变化触发）都把菜单栏闪现出来，且 MENU_HIDDEN 与屏幕状态脱钩，
    // 下一次 Ctrl+H 从 toggle 变成对错误分支的 no-op（用户反馈的单向失效的
    // 现实触发器）。rebuild 后按持久状态补齐 hide。
    //
    // 同函数顺带覆盖「全屏路径不对称」：冷启动（window-state 回放
    // FULLSCREEN）与跨屏移动恢复全屏（monitor.rs）都直接调
    // set_fullscreen 绕过了 toggle_fullscreen 里的 hide_menu——这两条
    // 路径均伴随或不晚于此处的菜单重建，因此在这里按窗口实际全屏状态
    // 校正菜单可见性，不再各路径分散补丁。
    #[cfg(target_os = "windows")]
    if let Some(main_window) = handle.get_webview_window("main") {
        let should_hide = if main_window.is_fullscreen().unwrap_or(false) {
            true
        } else {
            !crate::commands::is_menu_bar_visible()
        };
        if should_hide {
            // 回读自愈（同 toggle_menu_bar）：tauri 层吞错使 Result 不可信，
            // 物理状态以 is_menu_visible 真值为准；rebuild 的 set_menu 已把
            // 菜单挂回，这里按目标态收敛并二次验证
            crate::commands::set_menu_bar_hidden(handle, &main_window, true);
            if main_window.is_fullscreen().unwrap_or(false) {
                crate::commands::sync_menu_hidden_for_fullscreen(handle, true);
            }
        }
    }
    if let Some(main_window) = handle.get_webview_window("main") {
        let _ = main_window.emit("menu-rebuilt", ());
    }
    // 重建出的菜单不含编辑子菜单（build_app_menu 从不构建 EDIT）。若此刻
    // 聚焦的正是 settings/plugin-editor，按聚焦状态补回，否则设置页里操作
    // 插件/跨屏移动会让 Cmd+C/V 静默失效直至下一次焦点变化（2026-11 审计
    // R-P1-5）。
    let edit_visible = menu_model::focused_window()
        .is_some_and(|label| label == "plugin-editor" || label == "settings");
    let _ = set_edit_menu_visible(handle, edit_visible);
    // build_app_menu 固定创建「检查更新…」文案；下载完成后点击行为按
    // UpdateState.downloaded 分流为重启安装——重建若不恢复文案，用户在
    // 「检查更新…」上的一次点击会直接触发应用重启（文本与行为脱节，
    // 2026-11 审计 R-P2-5）。
    if crate::update::is_update_downloaded(handle.clone()) {
        let downloaded_item = handle
            .try_state::<crate::update::MenuState<R>>()
            .and_then(|state| {
                state
                    .check_update_item
                    .lock()
                    .ok()
                    .and_then(|guard| guard.as_ref().cloned())
            });
        if let Some(item) = downloaded_item {
            let _ = item.set_text("重启并安装");
        }
    }
    Ok(())
}

pub fn init<R: Runtime>(app: &mut App<R>) -> tauri::Result<()> {
    let handle = app.handle();

    // Start window position monitoring (macOS and Windows)
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let handle_clone = handle.clone();
        start_position_monitoring(handle_clone.clone(), move |h| rebuild_full_menu(h));
    }

    let (menu, check_update) = build_app_menu(handle)?;
    app.manage(crate::update::MenuState {
        check_update_item: std::sync::Mutex::new(Some(check_update)),
    });
    app.set_menu(menu)?;

    // 启动时远程页面可能仍在首页，先保持所有阅读功能禁用。
    disable_reader_menu_items(handle);

    // Event Handling
    app.on_menu_event(move |app, event| {
        let id = event.id.as_ref();
        match id {
            // 以下动作已提取到 handle_menu_action，供菜单点击和前端快捷键模拟共用
            "refresh"
            | "back"
            | "forward"
            | "reader_prev_page"
            | "reader_next_page"
            | "reader_prev_chapter"
            | "reader_next_chapter"
            | "reader_style"
            | "reader_wide"
            | "show_memory"
            | "hide_toolbar"
            | "hide_navbar"
            | "auto_flip"
            | "zoom_in"
            | "zoom_out"
            | "zoom_reset"
            | "toggle_fullscreen"
            | "settings"
            | "settings_reading"
            | "show_bookstore_switcher"
            | "add_online_source"
            | "settings_content"
            | "settings_data"
            | "shortcuts"
            | "help"
            | "feedback"
            | "check_update" => {
                let _ = handle_menu_action(app, id);
            }
            "about" => {
                open_settings_target(app, "about", None, None);
            }
            "stealth" => {
                crate::commands::toggle_stealth(app.clone());
            }
            "toggle_menu" => {
                crate::commands::toggle_menu_bar(app.clone());
            }
            _ => {
                if id == "open_local_book" {
                    crate::local_books::open_dialog(app);
                    return;
                }
                if let Some(book_id) = id.strip_prefix("open_local_book_") {
                    if let Err(error) = crate::local_books::open_book_by_id(app, book_id) {
                        crate::local_books::notify_open_failure(app, &error);
                    }
                    return;
                }
                // 书店站点切换：菜单点击和快捷键共用 switch_to_site
                if id.starts_with("switch_site_") {
                    if let Some(site_id) = id.strip_prefix("switch_site_") {
                        if menu_model::is_main_window_focused() {
                            switch_to_site(app, site_id);
                        }
                    }
                    return;
                }

                // Check if this is a "move_to_monitor_*" event
                if id.starts_with("move_to_monitor_") {
                    if let Some(index_str) = id.strip_prefix("move_to_monitor_") {
                        if let Ok(index) = index_str.parse::<usize>() {
                            // First, check if window is already on the target monitor
                            let current_screen_index = get_current_screen_index(app);
                            // If already on target monitor, do nothing
                            if current_screen_index == Some(index) {
                                return;
                            }

                            if let Err(error) = move_main_window_to_monitor(app, index) {
                                log::warn!(target: "monitor", "Failed to move main window: {error}");
                            }
                        }
                    }
                }
            }
        }
    });

    Ok(())
}

// Helper struct to hold initial settings values
#[derive(Debug, PartialEq)]
struct InitialSettings {
    reader_wide: bool,
    hide_toolbar: bool,
    hide_navbar: bool,
    auto_flip_active: bool,
}

fn initial_settings_from_document(document: &serde_json::Value) -> InitialSettings {
    let global = document
        .get("global")
        .and_then(serde_json::Value::as_object);
    let site_id = global
        .and_then(|value| value.get("lastSiteId"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("local");
    let site = document
        .get("sites")
        .and_then(|value| value.get(site_id))
        .and_then(serde_json::Value::as_object);

    InitialSettings {
        reader_wide: site
            .and_then(|value| value.get("readerWide"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        hide_toolbar: site
            .and_then(|value| value.get("hideToolbar"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        hide_navbar: site
            .and_then(|value| value.get("hideNavbar"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        auto_flip_active: global
            .and_then(|value| value.get("autoFlip"))
            .and_then(serde_json::Value::as_object)
            .and_then(|value| value.get("active"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    }
}

// Load initial settings from the settings file (same path as settings.rs)
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn zoom_levels_move_to_the_nearest_supported_neighbor_and_clamp() {
        assert_eq!(next_zoom_level(0.75, true), 0.8);
        assert_eq!(next_zoom_level(0.75, false), 0.67);
        assert_eq!(next_zoom_level(0.1, false), 0.5);
        assert_eq!(next_zoom_level(0.1, true), 0.5);
        assert_eq!(next_zoom_level(3.0, true), 2.0);
        assert_eq!(next_zoom_level(3.0, false), 2.0);
        assert_eq!(next_zoom_level(0.750_000_1, true), 0.8);
        assert_eq!(next_zoom_level(0.749_999_9, false), 0.67);
    }

    #[test]
    fn memory_toast_formats_whole_megabytes() {
        assert_eq!(format_memory_toast(0), "0 MB");
        assert_eq!(format_memory_toast(128 * 1024 * 1024), "128 MB");
        assert_eq!(
            format_memory_toast(128 * 1024 * 1024 + 1024 * 1024 - 1),
            "128 MB"
        );
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn current_process_memory_reports_positive_plausible_bytes() {
        let bytes = current_process_memory_bytes().expect("进程内存读取应成功");
        assert!(bytes > 0);
        // 口径哨兵：读错字段时常见为 0 或天文数字，16 GiB 上限拦截。
        assert!(bytes < 16 * 1024 * 1024 * 1024);
    }

    #[test]
    fn show_memory_belongs_to_main_focus_actions() {
        assert!(action_requires_main_focus("show_memory"));
        assert!(!action_requires_main_focus("about"));
    }

    #[test]
    fn initial_menu_state_reads_global_and_active_site_from_schema_v2() {
        let document = json!({
            "schemaVersion": 2,
            "_version": 3,
            "global": {
                "lastSiteId": "fanqie",
                "autoFlip": { "active": true, "interval": 20, "keepAwake": false }
            },
            "sites": {
                "weread": { "readerWide": false, "hideToolbar": false },
                "fanqie": {
                    "readerWide": true,
                    "hideToolbar": true,
                    "hideNavbar": true
                }
            },
            "pluginConfigs": {}
        });

        assert_eq!(
            initial_settings_from_document(&document),
            InitialSettings {
                reader_wide: true,
                hide_toolbar: true,
                hide_navbar: true,
                auto_flip_active: true,
            }
        );
    }

    #[test]
    fn initial_menu_state_defaults_missing_or_mistyped_values() {
        assert_eq!(
            initial_settings_from_document(&json!({})),
            InitialSettings {
                reader_wide: false,
                hide_toolbar: false,
                hide_navbar: false,
                auto_flip_active: false,
            }
        );
        assert_eq!(
            initial_settings_from_document(&json!({
                "global": { "lastSiteId": 7 },
                "sites": { "weread": { "readerWide": "yes" } }
            })),
            InitialSettings {
                reader_wide: false,
                hide_toolbar: false,
                hide_navbar: false,
                auto_flip_active: false,
            }
        );
    }
}
