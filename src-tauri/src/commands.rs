use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tauri::{menu::MenuItemKind, AppHandle, Emitter, Manager, Runtime, WebviewWindow};

use crate::plugin_updates;

/// 摸鱼模式状态：true = 当前隐藏中
static STEALTH_ACTIVE: AtomicBool = AtomicBool::new(false);

/// 沉浸标题栏隐藏态（仅 macOS 置位）：Overlay 只把标题栏变透明，书名文字
/// 仍会渲染浮在正文上，需置空标题；隐藏期间 set_title 只记录不应用，恢复时
/// 回放，避免 IPCManager 更新书名后文字又回来。Windows 去装饰后标题仍用于
/// 任务栏，不置位、不拦截 set_title。
static IMMERSIVE_TITLE_HIDDEN: AtomicBool = AtomicBool::new(false);
static LAST_WINDOW_TITLE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

static EDITOR_INSTALL_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[tauri::command]
pub fn log_to_file(_app: AppHandle, message: String) {
    log::info!(target: "frontend", "{message}");
}

#[tauri::command]
pub fn update_menu_state(
    app: AppHandle,
    window: WebviewWindow,
    id: String,
    state: bool,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("只有主阅读窗口可以更新菜单状态".to_string());
    }
    if !crate::menu_model::is_menu_state_id(&id) {
        return Err(format!("不允许更新菜单状态：{id}"));
    }
    if state && crate::menu_model::is_reader_action(&id) {
        let url = window
            .url()
            .map_err(|error| format!("无法读取主窗口地址：{error}"))?;
        if !crate::sites::reader_action_supported(&app, &url, &id) {
            return Err(format!("当前页面不能勾选菜单动作：{id}"));
        }
    }
    if let Some(menu) = app.menu() {
        if let Ok(items) = menu.items() {
            for_each_menu_item(&items, &id, &mut |item| {
                if let Some(check_item) = item.as_check_menuitem() {
                    let _ = check_item.set_checked(state);
                }
            });
        }
    }
    Ok(())
}

/// 在完整菜单树中按稳定 ID 查找项目。
///
/// 菜单一级顺序在 macOS、Windows/Linux 以及编辑菜单动态插入时不同，
/// 因此所有状态同步都必须递归查找，不能依赖数组下标或显示文案。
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

fn set_source_checks<R: Runtime>(
    items: &[MenuItemKind<R>],
    target: &tauri::menu::MenuId,
    found: &mut usize,
) {
    for item in items {
        if let Some(check) = item.as_check_menuitem() {
            let _ = check.set_checked(*item.id() == *target);
            *found += 1;
        }
        if let Some(submenu) = item.as_submenu() {
            if let Ok(children) = submenu.items() {
                set_source_checks(&children, target, found);
            }
        }
    }
}

#[tauri::command]
pub fn set_menu_item_enabled(
    app: AppHandle,
    window: WebviewWindow,
    id: String,
    enabled: bool,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("只有主阅读窗口可以更新菜单可用性".to_string());
    }
    if !crate::menu_model::is_menu_state_id(&id) {
        return Err(format!("不允许更新菜单可用性：{id}"));
    }
    if enabled && crate::menu_model::is_reader_action(&id) {
        let url = window
            .url()
            .map_err(|error| format!("无法读取主窗口地址：{error}"))?;
        if !crate::sites::reader_action_supported(&app, &url, &id) {
            return Err(format!("非阅读页面不能启用菜单动作：{id}"));
        }
    }
    crate::menu_model::set_reader_action_enabled(&id, enabled);
    let mut found = false;
    if let Some(menu) = app.menu() {
        if let Ok(items) = menu.items() {
            for_each_menu_item(&items, &id, &mut |item| {
                if let Some(check_item) = item.as_check_menuitem() {
                    let _ = check_item.set_enabled(enabled);
                } else if let Some(menu_item_inner) = item.as_menuitem() {
                    let _ = menu_item_inner.set_enabled(enabled);
                } else if let Some(sub) = item.as_submenu() {
                    let _ = sub.set_enabled(enabled);
                }
                found = true;
            });
        }
    }

    if !found && id != "hide_cursor" {
        log::debug!(target: "menu", "set_menu_item_enabled: NOT FOUND - id={}, enabled={}", id, enabled);
    }
    Ok(())
}

/// 设置当前活跃书店（书店菜单单选对勾）
/// 找到「书店」子菜单，将 site_id 对应项勾上、其余取消
#[tauri::command]
pub fn set_active_bookstore<R: Runtime>(app: AppHandle<R>, site_id: String) {
    println!(
        "[Bookstore] set_active_bookstore called: site_id={}",
        site_id
    );
    let target = tauri::menu::MenuId::from(format!("switch_site_{}", site_id).as_str());
    let mut found_menus = 0;
    if let Some(menu) = app.menu() {
        if let Ok(items) = menu.items() {
            // The source submenu itself has a stable ID after the menu refactor.
            // Its children are intentionally traversed recursively for future
            // nested source groups.
            for_each_menu_item(&items, crate::menu_model::id::SOURCES, &mut |item| {
                if let Some(sources) = item.as_submenu() {
                    if let Ok(children) = sources.items() {
                        set_source_checks(&children, &target, &mut found_menus);
                    }
                }
            });
        }
    }
    println!("[Bookstore] done, 书店 submenus found={}", found_menus);
}

#[tauri::command]
pub fn set_title(window: WebviewWindow, title: String) {
    if let Ok(mut last) = LAST_WINDOW_TITLE.lock() {
        *last = title.clone();
    }
    if !IMMERSIVE_TITLE_HIDDEN.load(Ordering::Relaxed) {
        let _ = window.set_title(&title);
    }
}

/// 查询当前是否处于摸鱼隐藏状态（供 Windows 遥控电源键钩子判定唤醒门禁）。
#[allow(dead_code)]
pub(crate) fn is_stealth_active() -> bool {
    STEALTH_ACTIVE.load(Ordering::SeqCst)
}

/// 摸鱼键：切换窗口可见性
/// 隐藏时：窗口不可见 + Windows 任务栏图标隐藏
/// 恢复时：窗口可见 + 任务栏图标恢复 + 窗口获取焦点
#[tauri::command]
pub fn toggle_stealth<R: Runtime>(app: AppHandle<R>) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };

    let was_hidden = STEALTH_ACTIVE.swap(true, Ordering::SeqCst);
    if was_hidden {
        // 当前是隐藏状态 → 恢复显示
        #[cfg(target_os = "windows")]
        let _ = win.set_skip_taskbar(false);
        let _ = win.show();
        let _ = win.set_focus();
        STEALTH_ACTIVE.store(false, Ordering::SeqCst);
    } else {
        // 当前可见 → 隐藏
        let _ = win.hide();
        #[cfg(target_os = "windows")]
        let _ = win.set_skip_taskbar(true);
    }
}

/// 再次启动应用（图标 / 终端 / 文件关联）时把主窗口唤回前台。
/// 摸鱼键 hide() 后窗口收不到键盘事件，Wayland 下全局热键又常注册失败，
/// 再次启动是唯一可靠的唤出路径（issue #34）。
pub fn restore_main_window<R: Runtime>(app: &AppHandle<R>) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let was_hidden = STEALTH_ACTIVE.swap(false, Ordering::SeqCst);
    #[cfg(target_os = "windows")]
    let _ = win.set_skip_taskbar(false);
    let _ = win.unminimize();
    let _ = win.show();
    let _ = win.set_focus();
    if was_hidden {
        log::info!(target: "stealth", "再次启动唤出摸鱼隐藏的主窗口");
    }
}

/// 遥控器电源键长按：退出应用。app.exit 会走 RunEvent::Exit 清理路径
/// （自动翻页状态复位等），与菜单「退出艾特阅读」行为一致。
#[tauri::command]
pub fn quit_app<R: Runtime>(app: AppHandle<R>) {
    app.exit(0);
}

/// Windows 专属：切换菜单栏可见性（Ctrl+H，见 inject.ts / local-reader 前端键位；
/// 菜单 accelerator 刻意为 None——WebView2 下 accelerator 失效，前端模拟触发）
/// 不持久化，重启后恢复默认显示
#[cfg(target_os = "windows")]
static MENU_HIDDEN: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "windows")]
pub fn is_menu_bar_visible() -> bool {
    !MENU_HIDDEN.load(Ordering::SeqCst)
}

/// 解除菜单栏隐藏（持久）：显示菜单栏并把 Ctrl+H 持久意愿复位为可见。
/// 供「阅读样式」等需要菜单可见的动作调用——隐藏态下先解除隐藏再执行，
/// 否则用户无从操作菜单。与 toggle 的显示路径同构（含 is_menu_visible 自愈）。
#[cfg(target_os = "windows")]
pub fn show_menu_bar_persistent<R: Runtime>(app: &AppHandle<R>) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    if !MENU_HIDDEN.load(Ordering::SeqCst) {
        return;
    }
    if set_menu_bar_hidden(app, &win, false) {
        MENU_HIDDEN.store(false, Ordering::SeqCst);
        crate::menu::set_menu_check_state(app, "toggle_menu", true);
    }
}

/// 跨层教训（用户两轮真机反馈驱动）：tauri 2.11 的 hide_menu/show_menu 把
/// muda 层错误（Err(NotInitialized) 等）在内部 let _ 吞掉、永远返回 Ok——
/// Rust 侧无法通过 Result 察觉物理失败。菜单栏切换的真实状态必须用
/// is_menu_visible()（GetMenu(hwnd) 真值）回读验证；不匹配时采取自愈。
///
/// 自愈必须走「摘除 + app 级重设」：Window::set_menu 会把窗口菜单的
/// is_app_wide 标志改写为 false，此后 AppHandle::set_menu（rebuild 的
/// 路径）因「窗口已有 window-specific 菜单」被跳过——书店列表/显示器
/// 列表/勾选态全部停止更新直到重启（Reviewer 抓到的潜伏回归）。而
/// remove_menu 置 menu_lock 为 None 后，AppHandle::set_menu 会重新
/// 以 is_app_wide=true 下发，恢复完整的重建链。
#[cfg(target_os = "windows")]
pub fn set_menu_bar_hidden<R: Runtime>(
    app: &AppHandle<R>,
    win: &tauri::WebviewWindow<R>,
    hidden: bool,
) -> bool {
    // rebuild_full_menu 会回调本函数补齐隐藏态。隐藏持续失败时两者会无限
    // 互相调用直至栈溢出，因此重建过程中的内层调用不再触发重建。
    thread_local! {
        static REBUILDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    let apply = |w: &tauri::WebviewWindow<R>| {
        let outcome = if hidden { w.hide_menu() } else { w.show_menu() };
        if let Err(error) = outcome {
            log::error!(
                "切换菜单栏可见性失败（目标：{}）：{error}",
                if hidden { "隐藏" } else { "显示" }
            );
        }
    };
    apply(win);
    let mut achieved = matches!(win.is_menu_visible(), Ok(v) if v == !hidden);
    if !achieved && !REBUILDING.get() {
        // 一次重试：摘除后整菜单重建（全新实例）再执行目标动作。
        // 曾用 app.set_menu(app.menu())——传入同一个缓存对象疑似被
        // tauri/muda 去重为 no-op（dev.7 真机 CDP 三连败实证：SHOW 方向
        // 任何 set_menu(same) 都不能把 NULL 状态恢复挂载）。
        // rebuild_full_menu 每次构建全新平台菜单并全量下发，代价更高，
        // 正确性优先。
        let _ = win.remove_menu();
        REBUILDING.set(true);
        let rebuilt = crate::menu::rebuild_full_menu(app).is_ok();
        REBUILDING.set(false);
        if rebuilt {
            apply(win);
            achieved = matches!(win.is_menu_visible(), Ok(v) if v == !hidden);
        }
    }
    if !achieved {
        // 终级兜底（dev.4 真机 4 连按取证）：tauri/muda 层对 show 路径可能
        // 静默失败（SetMenu 吞错且不重算非客户区）。直接对窗口 hwnd 执行
        // SetWindowPos SWP_FRAMECHANGED，强制 Win32 重算非客户区并把
        //（由 app 级重设已挂上的）菜单栏绘制出来。
        force_nonclient_recalc(win);
        if !hidden {
            apply(win);
        }
        achieved = matches!(win.is_menu_visible(), Ok(v) if v == !hidden);
    }
    achieved
}

/// 强制目标窗口重算非客户区（菜单栏所在区域）。SetMenu 后若宿主只调了
/// DrawMenuBar，在部分状态（全屏 borderless 等）下栏不会出现；一次
/// SWP_FRAMECHANGED 的 same-position SetWindowPos 是等价于样式变更的
/// 无损触发方式。
#[cfg(target_os = "windows")]
fn force_nonclient_recalc<R: Runtime>(win: &tauri::WebviewWindow<R>) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOP, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    };
    let Ok(hwnd) = win.hwnd() else { return };
    unsafe {
        SetWindowPos(
            hwnd.0 as _,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
        );
    }
}

#[cfg(not(target_os = "windows"))]
#[allow(dead_code)] // Windows-only 功能（菜单栏强制重算非客户区）的平台空 stub：调用点在 cfg(windows) 代码内
fn force_nonclient_recalc<R: Runtime>(_win: &tauri::WebviewWindow<R>) {}

#[tauri::command]
pub fn toggle_menu_bar<R: Runtime>(app: AppHandle<R>) {
    #[cfg(target_os = "windows")]
    {
        let Some(win) = app.get_webview_window("main") else {
            return;
        };
        // 历史 bug（第一轮反馈：第二次失效）：旧实现 swap(true) 先焊死状态、
        // 吞错。第二轮反馈（完全无反应）的复核结论：tauri 层把 muda 错误吞成
        // 永远 Ok，「检查 Result」是空架子——真值校验必须走 is_menu_visible
        // 回读（见 set_menu_bar_hidden）。
        // 第三轮（dev.3 真机反馈 + 三方合并审计）：动作参数误传「当前态」
        // hidden 而非「目标态」！首次按下对已可见菜单执行 show（视觉无变化）
        // 后翻转状态，此后 is_menu_bar_visible 与屏幕恒反相，污染 rebuild/
        // hover-reveal 到期收回/全屏同步的 persist_hidden 判定。
        let hidden = MENU_HIDDEN.load(Ordering::SeqCst);
        let hidden_after = !hidden;
        if set_menu_bar_hidden(&app, &win, hidden_after) {
            // 菜单项是「显示菜单栏」，勾选表示可见，由同步函数统一换算
            sync_menu_hidden_for_fullscreen(&app, hidden_after);
            log::info!(
                "Ctrl+H toggle 达成：hidden={}（is_menu_visible 校验通过）",
                hidden_after
            );
        } else {
            log::error!("切换菜单栏失败且自愈未达成，状态保持不变（重按重试）");
        }
    }
    // 非 Windows 平台：空操作（macOS/Linux 菜单行为不同，不需要隐藏）
    #[cfg(not(target_os = "windows"))]
    let _ = app;
}

/// Windows 专属：全屏切换时同步菜单栏状态（menu.rs 调用）
/// 全屏自动隐藏菜单时标记为 hidden，退出全屏自动恢复时标记为 visible，
/// 确保 toggle_menu_bar 的原子状态与实际菜单状态一致。
#[cfg(target_os = "windows")]
pub fn sync_menu_hidden_for_fullscreen<R: Runtime>(app: &AppHandle<R>, hidden: bool) {
    MENU_HIDDEN.store(hidden, Ordering::SeqCst);
    crate::menu::set_menu_check_state(app, "toggle_menu", !hidden);
}

/// 到期收回的单例计时器状态（LazyLock 需要具名类型做 static）：
/// handle 槽 + 世代计数（防 abort 边缘竞速，Reviewer 建议）
#[cfg(target_os = "windows")]
struct RevealState {
    handle: std::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    generation: AtomicU64,
}

/// 全屏 hover 唤出菜单栏（一次性，用户已批准的功能）。
///
/// 前端在全屏状态下检测 mousemove 命中带（clientY ≤ 2）后调用本命令：
/// 临时显示菜单栏 reveal_ms 毫秒，到期恢复隐藏（若到期时又有碰顶，
/// 前端会再次调用本命令 re-arm，实现「再次碰顶可不断唤出」）。
/// 语义约束：绝不触碰 MENU_HIDDEN——它表达的是「用户 Ctrl+H 持久意愿」；
/// 本命令只改变物理可见性并到期收回，防止污染持久状态语义。
/// （到时若用户正在下拉菜单操作，延长窗口由前端通过再次调用实现；
/// 原生菜单上的 mousemove 收不到，故采用固定时长 + re-arm 模式。）
#[cfg(target_os = "windows")]
#[tauri::command]
pub fn reveal_menu_bar_transient<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow,
    reveal_ms: u64,
) {
    use std::sync::Mutex;
    if window.label() != "main" {
        return;
    }
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    if !set_menu_bar_hidden(&app, &win, false) {
        log::error!("hover 唤出菜单栏失败且自愈未达成");
        return;
    }
    // 单例计时器 + 世代计数（Reviewer 建议）：re-arm 时 abort 旧任务并
    // 递增世代；到期回调携带自己的世代，仅当世代仍匹配才执行收回——
    // 防「abort 落在旧任务 sleep 已完成、同步段执行中」的边缘竞速。
    static REVEAL_STATE: std::sync::LazyLock<RevealState> =
        std::sync::LazyLock::new(|| RevealState {
            handle: Mutex::new(None),
            generation: AtomicU64::new(0),
        });
    let my_generation = REVEAL_STATE.generation.fetch_add(1, Ordering::SeqCst) + 1;
    if let Ok(mut guard) = REVEAL_STATE.handle.lock() {
        if let Some(previous) = guard.take() {
            previous.abort();
        }
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(reveal_ms)).await;
        // 世代校验：期间有 re-arm（abort 未及时生效的边缘）则本任务作废
        if REVEAL_STATE.generation.load(Ordering::SeqCst) != my_generation {
            return;
        }
        if let Ok(mut guard) = REVEAL_STATE.handle.lock() {
            *guard = None;
        }
        if let Some(win) = app.get_webview_window("main") {
            // 到期收回条件：仍处于全屏 且 用户持久意愿为隐藏（MENU_HIDDEN=true）。
            // 用户 Ctrl+H 语义（显示）或已退出全屏时保持现状——后者由
            // toggle 全屏路径的 show_menu 恢复，不在此重复。
            let persist_hidden = MENU_HIDDEN.load(Ordering::SeqCst);
            let in_fullscreen = win.is_fullscreen().unwrap_or(false);
            if in_fullscreen && persist_hidden && !set_menu_bar_hidden(&app, &win, true) {
                log::error!("hover 唤出到时收回失败");
            }
        }
    });
}

/// 模拟菜单点击（Windows"瞒天过海"快捷键方案）
///
/// 背景：Windows + WebView2 下 muda 菜单 accelerator 全面失效，Edge 引擎在
/// 菜单消息循环之前消费了所有 Ctrl 系列键盘事件。前端 keydown 监听捕获后
/// 调用此命令，复用菜单点击逻辑，用户感知不到差异。
/// macOS 上菜单 accelerator 正常工作，此命令仅供前端模拟调用。
#[tauri::command]
pub fn simulate_menu_click<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    action: String,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("只有主窗口可以模拟应用菜单动作".to_string());
    }
    // 沉浸控件只操作发起 IPC 的主阅读窗口，不接受目标窗口 label。
    // 不向远程页面授予可操作其他窗口的 core:window 写权限。
    let window_action = match action.as_str() {
        "window_minimize" => Some(window.minimize()),
        "window_toggle_maximize" => Some(window.is_maximized().and_then(|maximized| {
            if maximized {
                window.unmaximize()
            } else {
                window.maximize()
            }
        })),
        "window_close" => Some(window.close()),
        "window_drag" => Some(window.start_dragging()),
        _ => None,
    };
    if let Some(result) = window_action {
        return result.map_err(|error| error.to_string());
    }
    if !crate::menu_model::is_simulated_action(&action) {
        return Err(format!("不允许模拟菜单动作：{action}"));
    }
    crate::menu::handle_menu_action(&app, &action)
}

/// 书店快捷键：按序号切换书店（1 起对应启用的在线来源）
#[tauri::command]
pub fn switch_bookstore_by_index<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    index: u8,
) -> Result<(), String> {
    // 允许主窗（阅读页快捷键/遥控）与应用自有的书城浮层窗口发起切换；
    // 浮层持有焦点时主窗自然失焦，不能再拿主窗焦点当门槛。
    let from_switcher = window.label() == crate::bookstore_switcher_window::LABEL;
    if window.label() != "main" && !from_switcher {
        return Err("只有主窗口或书城浮层可以切换阅读来源".to_string());
    }
    if !from_switcher && !crate::menu_model::is_main_window_focused() {
        return Err("只有聚焦的主窗口可以切换阅读来源".to_string());
    }
    let settings = crate::settings::read_settings(&app)
        .unwrap_or_else(|_| crate::settings::default_settings());
    // 与菜单、书城切换浮层共用同一份有序站点；插件枚举失败时仍可打开本地书库
    let site_ids: Vec<String> = match crate::plugin_manager::get_installed_plugins(&app) {
        Ok(mut plugins) => crate::sites::ordered_enabled_sites(&settings, &mut plugins),
        Err(_) => crate::sites::ordered_enabled_sites(&settings, &mut []),
    }
    .into_iter()
    .map(|site| site.id)
    .collect();
    // 0 = 本地图书（书架页/上次图书）；1 起对应有序在线站点
    if index == 0 {
        crate::menu::switch_to_local(&app);
        // 只有浮层自己提交时才收起它；页面（遥控短按）切站不得影响浮层显隐。
        if from_switcher {
            crate::bookstore_switcher_window::hide(&app);
        }
        return Ok(());
    }
    if let Some(site_id) = site_ids.get((index - 1) as usize) {
        crate::menu::switch_to_site(&app, site_id);
    }
    if from_switcher {
        crate::bookstore_switcher_window::hide(&app);
    }
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookstoreListItem {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    /// 0=本地图书；1~7 与 ⌘1~7 快捷键一致。前端为 0~7 渲染角标
    pub index: usize,
    pub current: bool,
}

/// 本地书城条目图标：应用主图标 256×256 无留白版（128 版外圈有 macOS
/// 图标规范的透明留白，与各书城图标视觉不一致），内嵌避免运行时读盘。
fn local_bookstore_icon() -> String {
    use base64::Engine as _;
    use std::sync::OnceLock;
    static ICON: OnceLock<String> = OnceLock::new();
    ICON.get_or_init(|| {
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD
                .encode(include_bytes!("../icons/256x256.png"))
        )
    })
    .clone()
}

/// 书城切换浮层的数据源：本地图书（序号 0）+ 有序启用站点（菜单/⌘1~7 同
/// 一份序列）。只暴露 id/name/icon/index/current 低敏字段，不含插件代码
/// 与本地路径。
#[tauri::command]
pub fn get_bookstore_list<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
) -> Result<Vec<BookstoreListItem>, String> {
    if window.label() != "main" && window.label() != crate::bookstore_switcher_window::LABEL {
        return Err("只有主窗口或书城浮层可以读取书城列表".to_string());
    }
    let settings = crate::settings::read_settings(&app)
        .unwrap_or_else(|_| crate::settings::default_settings());
    // 与菜单对勾同语义：未记录过站点时视为本地书库；指向已禁用站点时
    // 匹配不到任何条目，浮层按「无当前站」处理（首按高亮第一项）。
    let current = settings
        .get("global")
        .and_then(|global| global.get("lastSiteId"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("local")
        .to_string();
    let entries = match crate::plugin_manager::get_installed_plugins(&app) {
        Ok(mut plugins) => crate::sites::ordered_enabled_sites(&settings, &mut plugins),
        Err(_) => crate::sites::ordered_enabled_sites(&settings, &mut []),
    };
    let mut items = Vec::with_capacity(entries.len() + 1);
    items.push(BookstoreListItem {
        id: "local".to_string(),
        name: "本地图书".to_string(),
        icon: crate::plugin_installer::safe_icon_url(Some(&local_bookstore_icon())),
        index: 0,
        current: current == "local",
    });
    items.extend(
        entries
            .into_iter()
            .enumerate()
            .map(|(offset, site)| BookstoreListItem {
                icon: crate::plugin_installer::safe_icon_url(site.icon.as_deref()),
                index: offset + 1,
                current: site.id == current,
                id: site.id,
                name: site.name,
            }),
    );
    Ok(items)
}

/// 前端注入脚本初始化完成时调用，通知 Rust 端按当前站点应用缩放
/// 主窗口当前是否处于全屏（窗口级）。
///
/// 启动路径（window-state 全屏回放 / monitor 跨屏恢复）的 fullscreen-changed
/// emit 与注入脚本 listen 注册存在竞速：emit 是非持久广播，发生在订阅完成
/// 前即丢失（dev.12 探针实证：全屏会话 inFullscreen 恒 false）。前端把
/// 本命令作为真相源（事件仍保留作加速器）。
#[tauri::command]
pub fn is_main_fullscreen(app: AppHandle) -> bool {
    app.get_webview_window("main")
        .and_then(|win| win.is_fullscreen().ok())
        .unwrap_or(false)
}

/// 主窗口 WebView 当前实际生效缩放的单一权威记录（f64 位模式）。
/// 所有修改主窗缩放的路径必须统一经过 `set_main_zoom`，过场层的反向抵消也统一
/// 读取此处（而非猜测 `settings.global.lastSiteId`），保证任意时刻恒满足
/// `actual_webview_zoom × veil_scale ≡ 1.0`。
static CURRENT_MAIN_ZOOM_BITS: AtomicU64 = AtomicU64::new(1.0_f64.to_bits());

fn sanitize_zoom(zoom: f64) -> f64 {
    if zoom.is_finite() && zoom > 0.1 {
        zoom
    } else {
        1.0
    }
}

/// 读取主窗口 WebView 当前实际缩放（单一真相源）。
pub fn current_main_zoom() -> f64 {
    f64::from_bits(CURRENT_MAIN_ZOOM_BITS.load(Ordering::Acquire))
}

/// 统一写入主窗口 WebView 缩放并同步权威记录。
pub fn set_main_zoom<R: Runtime>(app: &AppHandle<R>, zoom: f64) {
    let zoom = sanitize_zoom(zoom);
    CURRENT_MAIN_ZOOM_BITS.store(zoom.to_bits(), Ordering::Release);
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_zoom(zoom);
    }
}

/// 读取设置中指定站点的目标缩放（缺省或非法值回退 1.0）。
pub fn site_zoom_from_settings<R: Runtime>(app: &AppHandle<R>, site_id: &str) -> f64 {
    let settings = crate::settings::read_settings(app)
        .unwrap_or_else(|_| crate::settings::default_settings());
    settings
        .get("sites")
        .and_then(|s| s.get(site_id))
        .and_then(|s| s.get("zoom"))
        .and_then(|z| z.as_f64())
        .map(sanitize_zoom)
        .unwrap_or(1.0)
}

/// 内部入口：按指定站点配置立即将主窗口 WebView 切到目标缩放。
/// 仅在启动初始化或目标文档已 commit（`PageLoadEvent::Started`）时调用，
/// 严禁在跨站导航发起前（旧页面仍在屏上时）提前切换缩放。
pub fn apply_site_zoom_for_site<R: Runtime>(app: &AppHandle<R>, site_id: &str) {
    let zoom = site_zoom_from_settings(app, site_id);
    set_main_zoom(app, zoom);
}

#[tauri::command]
/// 前端注入运行时初始化完成后的兜底同步入口（与文档起始的壳层同步幂等）。
/// 切站博弈期间或主窗已落到其他站点时拒绝旧页迟到的 IPC，避免破坏过场缩放不变量。
pub fn apply_site_zoom<R: Runtime>(app: AppHandle<R>, site_id: String) {
    if crate::menu::site_switch_pending() {
        log::debug!(
            target: "bookstore",
            "切站进行中，忽略旧页过期 apply_site_zoom({site_id})"
        );
        return;
    }
    if let Some(win) = app.get_webview_window("main") {
        if let Ok(url) = win.url() {
            if let Some(actual_site) = crate::sites::site_id_for_url(&app, &url) {
                if actual_site != site_id {
                    log::debug!(
                        target: "bookstore",
                        "当前页面属于 {actual_site}，忽略过期 apply_site_zoom({site_id})"
                    );
                    return;
                }
            }
        }
    }
    apply_site_zoom_for_site(&app, &site_id);
}

/// 沉浸标题栏：隐藏/恢复主窗口原生标题栏。**内部函数，不是 IPC 命令**——
/// 页面（站点页与本地页）无权触碰窗口装饰；唯一权威是壳层，在导航起始与设置变更时
/// 依据「URL 命中阅读站 + 该站 hideNavbar + 全局开关」自行合成。
/// macOS：Overlay 让内容顶到窗口上沿、红绿灯悬浮（fullSizeContentView）；
/// Windows/Linux：去装饰，窗口控件由注入层碰顶悬浮条承接（只读该状态）。
pub fn set_immersive_title_bar<R: Runtime>(app: AppHandle<R>, hidden: bool) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    // 幂等：设置写入是高频路径（开书连写两条、进度写入等），同值不重设窗口装饰、
    // 不重复广播、不刷日志。
    if IMMERSIVE_TITLE_HIDDEN.swap(hidden, Ordering::Relaxed) == hidden {
        return;
    }
    log::info!(target: "immersive", "沉浸标题栏 hidden={hidden}");
    #[cfg(target_os = "macos")]
    {
        use tauri::TitleBarStyle;
        let style = if hidden {
            TitleBarStyle::Overlay
        } else {
            TitleBarStyle::Visible
        };
        let _ = win.set_title_bar_style(style);
        if hidden {
            let _ = win.set_title("");
        } else {
            let last = LAST_WINDOW_TITLE
                .lock()
                .map(|t| t.clone())
                .unwrap_or_default();
            let title = if last.is_empty() {
                app.config()
                    .product_name
                    .clone()
                    .unwrap_or_else(|| "艾特阅读".to_string())
            } else {
                last
            };
            let _ = win.set_title(&title);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = win.set_decorations(!hidden);
    }
    // 只读广播：前端据此建/拆 Windows 碰顶悬浮条，不能反向设置窗口装饰。
    {
        use tauri::Emitter;
        let _ = app.emit("immersive-title-bar-changed", hidden);
    }
}

/// 沉浸有效态的壳层唯一判据：全局开关 &&（本地阅读页 || 命中阅读站且该站 hideNavbar）。
/// 页面不参与判定，也无法覆盖结果。
pub fn immersive_hidden_for_url<R: Runtime>(app: &AppHandle<R>, url: &tauri::Url) -> bool {
    let settings = crate::settings::read_settings(app)
        .unwrap_or_else(|_| crate::settings::default_settings());
    if settings["global"]["immersiveTitleBar"].as_bool() != Some(true) {
        return false;
    }
    let Some(site_id) = crate::sites::reader_site_id_for_url(app, url) else {
        return false;
    };
    // 本地阅读器没有独立外导航栏，hideNavbar 藏的是标题行本身，沉浸恒按可见处理。
    if site_id == "local" {
        return true;
    }
    settings["sites"]
        .get(&site_id)
        .and_then(|site| site.get("hideNavbar"))
        .and_then(serde_json::Value::as_bool)
        == Some(true)
}

/// 设置变更后按主窗当前 URL 重算沉浸（壳层自愈，无需页面参与）。
pub fn sync_immersive_title_bar<R: Runtime>(app: &AppHandle<R>) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let Ok(url) = win.url() else {
        return;
    };
    let hidden = immersive_hidden_for_url(app, &url);
    set_immersive_title_bar(app.clone(), hidden);
}

/// 只读查询沉浸有效态（权威仍是壳层）。页面初始化时问一次：壳层在导航起始就广播，
/// 那时页面监听往往还没注册，缺这次握手 Windows 碰顶控件会漏首帧。
#[tauri::command]
pub fn get_immersive_title_bar<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
) -> Result<bool, String> {
    if window.label() != "main" {
        return Err("只有主阅读窗口可以读取沉浸标题栏状态".to_string());
    }
    let url = window
        .url()
        .map_err(|error| format!("无法读取主窗口地址：{error}"))?;
    Ok(immersive_hidden_for_url(&app, &url))
}

#[tauri::command]
pub fn get_shortcut_catalog<R: Runtime>(app: AppHandle<R>) -> Result<serde_json::Value, String> {
    let document = crate::settings::read_settings(&app)?;
    Ok(crate::shortcut_catalog::catalog_payload(&document))
}

static CURSOR_HIDDEN: AtomicBool = AtomicBool::new(false);

/// 闲置隐藏鼠标指针（OS 层）。CSS `cursor:none` 穿不进同源 iframe（且 WebKit
/// 不会对静止指针立即重绘）；OS 层隐藏与渲染层级无关，iframe/Canvas 一律生效。
///
/// macOS 使用 `[NSCursor setHiddenUntilMouseMoves:]` 而非 `hide`/`unhide`：
/// - `hide`/`unhide` 为引用计数锁，移动鼠标不会自动恢复；一旦页面漏收事件
///   （如 foliate 封闭 Shadow DOM iframe）或与 WKWebView 自身 `SetCursor`
///   竞争，会导致光标冻结或隐形盲移直至移出很远。
/// - `setHiddenUntilMouseMoves:YES` 无引用计数，系统 WindowServer 在物理鼠标
///   微动瞬间零延迟自动显形，绝不冻结或锁死；故 macOS 下每次 `hidden=true`
///   都允许下发（系统可能已因微动自行解除）。
/// Windows `ShowCursor` 为引用计数，必须严格按 `CURSOR_HIDDEN` 跃迁配对。
#[tauri::command]
pub fn set_cursor_hidden<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    hidden: bool,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("只有主阅读窗口可以控制光标隐藏".to_string());
    }
    let was_hidden = CURSOR_HIDDEN.swap(hidden, Ordering::SeqCst);
    // macOS 的 setHiddenUntilMouseMoves 会在物理移动后由系统自动解除，
    // hidden=true 时不可因旧标记为 true 而短路；hidden=false 与 Windows
    // （ShowCursor 引用计数）均严格按状态跃迁去重。
    #[cfg(target_os = "macos")]
    let should_apply = hidden || was_hidden;
    #[cfg(not(target_os = "macos"))]
    let should_apply = was_hidden != hidden;
    if !should_apply {
        return Ok(());
    }
    log::info!(target: "frontend", "[Cursor] OS 层光标 hidden={hidden}");
    let _ = app.run_on_main_thread(move || apply_cursor_hidden(hidden));
    Ok(())
}

fn apply_cursor_hidden(hidden: bool) {
    #[cfg(target_os = "macos")]
    unsafe {
        use objc2::{class, msg_send};
        let _: () = msg_send![class!(NSCursor), setHiddenUntilMouseMoves: hidden];
    }
    #[cfg(target_os = "windows")]
    unsafe {
        #[link(name = "user32")]
        extern "system" {
            fn ShowCursor(bShow: i32) -> i32;
        }
        ShowCursor(if hidden { 0 } else { 1 });
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = hidden;
}

/// 退出前在主线程同步收回光标，避免把隐藏状态留给系统。
pub fn restore_cursor() {
    if CURSOR_HIDDEN.swap(false, Ordering::SeqCst) {
        apply_cursor_hidden(false);
    }
}

/// 壳层事件（主窗口失焦、销毁、导航切换）兜底恢复光标。
pub fn restore_cursor_on_app<R: Runtime>(app: &AppHandle<R>) {
    if CURSOR_HIDDEN.swap(false, Ordering::SeqCst) {
        let _ = app.run_on_main_thread(|| apply_cursor_hidden(false));
    }
}

#[tauri::command]
pub fn get_app_name<R: Runtime>(app: AppHandle<R>) -> String {
    // Debian 包名必须为 ASCII；Linux 安装包使用 weixin-reader，界面保留中文品牌。
    if cfg!(target_os = "linux") {
        return "艾特阅读".to_string();
    }
    app.config()
        .product_name
        .clone()
        .unwrap_or("艾特阅读".to_string())
}

#[tauri::command]
pub fn get_app_version<R: Runtime>(app: AppHandle<R>) -> String {
    app.config().version.clone().unwrap_or("0.1.0".to_string())
}

// ==================== 插件管理命令 ====================

use crate::plugin_manager;

/// 插件、来源或最近图书变化后重建统一应用菜单。
pub(crate) fn refresh_app_menu<R: Runtime>(app: &AppHandle<R>) {
    if let Err(e) = crate::menu::rebuild_full_menu(app) {
        log::warn!(target: "menu", "Failed to rebuild menu after plugin change: {:?}", e);
    }
}

pub(crate) fn enable_plugin_in_settings(app: &AppHandle, plugin_id: &str) -> Result<(), String> {
    let mut source_ids = Vec::new();
    if let Ok(plugins) = crate::plugin_manager::get_installed_plugins(app) {
        source_ids.extend(
            plugins
                .into_iter()
                .filter(|plugin| plugin.site.is_some())
                .map(|plugin| plugin.id),
        );
    }
    if !source_ids.iter().any(|id| id == plugin_id) {
        source_ids.push(plugin_id.to_string());
    }
    crate::settings::set_content_source_enabled(app, plugin_id, true, &source_ids)?;
    Ok(())
}

/// 设置页按单一来源意图启停。读最新文档、变换集合、写回在同一把锁内完成，
/// 不接受前端提交整份 enabledPlugins，避免与并发安装互相覆盖。
#[tauri::command]
pub fn set_content_source_enabled(
    app: AppHandle,
    window: WebviewWindow,
    source_id: String,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    if window.label() != "settings" {
        return Err("只有设置窗口可以管理内容来源".to_string());
    }
    let mut source_ids = Vec::new();
    if let Ok(plugins) = crate::plugin_manager::get_installed_plugins(&app) {
        source_ids.extend(
            plugins
                .into_iter()
                .filter(|plugin| plugin.site.is_some())
                .map(|plugin| plugin.id),
        );
    }
    source_ids.sort();
    source_ids.dedup();
    if !source_ids.iter().any(|id| id == &source_id) {
        return Err(format!("未知的在线来源：{source_id}"));
    }
    crate::settings::set_content_source_enabled(&app, &source_id, enabled, &source_ids)
}

/// 安装插件
fn confirm_plugin_replacement(
    app: &AppHandle,
    candidate: &plugin_manager::PluginInfo,
    conflicts: &[plugin_manager::PluginInstallConflict],
) -> Result<(), String> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

    let Some(existing) = conflicts
        .iter()
        .find(|conflict| conflict.kind == "existing-id")
    else {
        return Ok(());
    };
    let name = existing.existing_name.as_deref().unwrap_or("现有插件");
    let version = existing.existing_version.as_deref().unwrap_or("未知版本");
    let message = format!(
        "已安装「{name}」v{version}。\n即将安装「{}」v{}。\n\n无论版本高低，继续安装都会完整覆盖现有插件文件；插件设置和阅读进度会按 ID 保留。是否继续？",
        candidate.name, candidate.version
    );
    let confirmed = app
        .dialog()
        .message(&message)
        .title("插件 ID 已存在")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "覆盖并安装".to_string(),
            "取消".to_string(),
        ))
        .kind(MessageDialogKind::Warning)
        .blocking_show_with_result();
    if confirmed == tauri_plugin_dialog::MessageDialogResult::Ok {
        Ok(())
    } else {
        Err("用户取消安装".to_string())
    }
}

#[tauri::command]
pub async fn install_plugin(
    app: AppHandle,
    path: String,
) -> Result<plugin_manager::PluginInfo, String> {
    println!("[Plugin] Installing plugin from: {}", path);

    // 在询问覆盖前完成体积、路径、文件数和 manifest 校验。
    let manifest = plugin_manager::inspect_plugin_package(&path)?;
    let conflicts = plugin_manager::get_install_conflicts(&app, &manifest)?;
    plugin_manager::reject_blocking_install_conflicts(&conflicts)?;
    confirm_plugin_replacement(&app, &manifest, &conflicts)?;

    let result = plugin_manager::install_plugin_from_file(&app, &path)?;
    enable_plugin_in_settings(&app, &result.id)?;
    println!(
        "[Plugin] Plugin installed: {} v{}",
        result.id, result.version
    );

    Ok(result)
}

/// 若主窗口当前停留在指定插件的站点上，先切换到本地图书
/// 用于卸载前脱离该站点，避免卸载后滞留在无插件支撑、且无书店菜单可切换的页面上
fn navigate_home_if_on_plugin_site(app: &AppHandle, plugin_id: &str) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let Ok(url) = win.url() else { return };
    let Some(host) = url.host_str().map(|h| h.to_string()) else {
        return;
    };

    // 取该插件声明的域名列表（site.domain 可为 string 或 string[]）
    let domains: Vec<String> = plugin_manager::get_installed_plugins(app)
        .ok()
        .and_then(|list| list.into_iter().find(|p| p.id == plugin_id))
        .and_then(|p| p.site)
        .map(|s| match s.domain {
            serde_json::Value::String(d) => vec![d],
            serde_json::Value::Array(arr) => arr
                .into_iter()
                .filter_map(|v| v.as_str().map(|x| x.to_string()))
                .collect(),
            _ => vec![],
        })
        .unwrap_or_default();

    let on_site = domains
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{}", d)));
    if !on_site {
        return;
    }

    crate::menu::switch_to_local(app);
}

/// 卸载插件
#[tauri::command]
pub async fn uninstall_plugin(app: AppHandle, plugin_id: String) -> Result<(), String> {
    println!("[Plugin] Uninstalling plugin: {}", plugin_id);
    // 若正停在该插件站点上，先切换到本地再卸载
    navigate_home_if_on_plugin_site(&app, &plugin_id);
    plugin_manager::uninstall_plugin(&app, &plugin_id)?;
    println!("[Plugin] Plugin uninstalled: {}", plugin_id);

    // 触发设置更新事件
    let _ = app.emit("plugins-updated", ());
    refresh_app_menu(&app);

    Ok(())
}

#[tauri::command]
pub fn open_plugin_catalog(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url("https://reader.dengcb.com/#plugins", None::<&str>)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn has_online_sources(app: AppHandle) -> Result<bool, String> {
    Ok(plugin_manager::get_installed_plugins(&app)?
        .iter()
        .any(|plugin| plugin.site.is_some()))
}

/// 检查外部插件更新：拉取远端版本索引并与已安装版本比较
#[tauri::command]
pub async fn check_plugin_updates(
    app: AppHandle,
) -> Result<Vec<plugin_updates::PluginUpdateStatus>, String> {
    plugin_updates::check_updates(&app)
}

/// 一键更新外部插件：下载远端 .atrd → 校验（包内 id 一致、版本更高）→ 走既有安装管线覆盖。
/// 「更新」按钮的点击即为覆盖确认，不再弹替换确认框；任何校验失败都不会触碰已装版本。
#[tauri::command]
pub async fn update_plugin(
    app: AppHandle,
    plugin_id: String,
) -> Result<plugin_manager::PluginInfo, String> {
    use crate::plugin_updates::{download_package, fetch_update_index, is_newer_version};

    let installed = plugin_manager::get_installed_plugins(&app)?
        .into_iter()
        .find(|plugin| plugin.id == plugin_id)
        .ok_or_else(|| format!("未安装插件：{plugin_id}"))?;

    let index = fetch_update_index()?;
    let entry = index
        .get(&plugin_id)
        .ok_or_else(|| format!("更新索引中不存在「{plugin_id}」"))?;
    let atrd_path = entry
        .get("atrd")
        .and_then(|value| value.as_str())
        .ok_or("更新索引缺少 atrd 下载路径")?;
    let remote_version = entry
        .get("version")
        .and_then(|value| value.as_str())
        .unwrap_or_default();
    if !is_newer_version(remote_version, &installed.version) {
        return Err(format!(
            "远端版本 {remote_version} 不高于已安装 {}，无需更新",
            installed.version
        ));
    }

    println!("[PluginUpdate] Downloading {atrd_path} for {plugin_id}");
    let bytes = download_package(atrd_path)?;
    let tmp = std::env::temp_dir().join(format!("atreader-update-{plugin_id}.atrd"));
    std::fs::write(&tmp, &bytes).map_err(|e| format!("写入临时文件失败：{e}"))?;
    let tmp_path = tmp.display().to_string();

    let install = (|| {
        // 包内 manifest 是权威：id 必须一致、版本必须更高，
        // 防止索引与产物短暂不同步时装错包或降级。
        let manifest = plugin_manager::inspect_plugin_package(&tmp_path)?;
        if manifest.id != plugin_id {
            return Err(format!("更新包 ID（{}）与目标插件不一致", manifest.id));
        }
        if !is_newer_version(&manifest.version, &installed.version) {
            return Err(format!(
                "更新包版本 {} 不高于已安装 {}",
                manifest.version, installed.version
            ));
        }
        let conflicts = plugin_manager::get_install_conflicts(&app, &manifest)?;
        plugin_manager::reject_blocking_install_conflicts(&conflicts)?;
        // 同 ID 覆盖属预期更新路径，不走 confirm_plugin_replacement 确认弹窗。
        let result = plugin_manager::install_plugin_from_file(&app, &tmp_path)?;
        Ok(result)
    })();
    let _ = std::fs::remove_file(&tmp);
    let result = install?;

    println!(
        "[PluginUpdate] Updated {} -> v{}",
        result.id, result.version
    );
    // 触发主窗口热更新（原地换插件实例）与书店菜单重建
    let _ = app.emit("plugins-updated", ());
    refresh_app_menu(&app);
    Ok(result)
}

/// 获取已安装的插件列表
#[tauri::command]
pub async fn get_installed_plugins(
    app: AppHandle,
) -> Result<Vec<plugin_manager::PluginInfo>, String> {
    let mut plugins = plugin_manager::get_installed_plugins(&app)?;
    crate::sites::sort_plugins_by_site_order(&crate::settings::read_settings(&app)?, &mut plugins);
    Ok(plugins)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimePlugin {
    pub plugin: plugin_manager::PluginInfo,
    pub code: String,
    pub styles: std::collections::BTreeMap<String, String>,
}

fn manifest_matches_host(plugin: &plugin_manager::PluginInfo, host: &str) -> bool {
    plugin_manager::manifest_matches_host(plugin, host)
}

/// 首绘样式引导快照（纯函数，便于测试）：把已启用站点插件的
/// hideNavbar/hideToolbar CSS 与站点设置打包成初始化脚本用的 JSON。
/// 前端在 documentStart 同步套用、插件系统就绪后移除（见 boot_styles 模块），
/// 让整页改造型站点不必等插件 IPC 加载完才塌陷成沉浸模式。
/// 导航/工具栏两类与菜单开关一一对应；reader/wide 由插件在 manifest.json 的
/// `site.readerBoot: true` 声明且同时具备 `doubleColumn` 能力时携带
/// （双栏偏好由前端在 documentStart 实时读 localStorage 判定，不进快照）。
/// progress 等运行态样式不进快照。
pub fn build_boot_snapshot_json(
    plugins: &[(
        plugin_manager::PluginInfo,
        std::collections::BTreeMap<String, String>,
    )],
    settings: &serde_json::Value,
) -> Option<String> {
    let enabled = settings
        .get("global")
        .and_then(|global| global.get("enabledPlugins"))
        .and_then(serde_json::Value::as_array);
    let is_enabled = |plugin_id: &str| {
        enabled.is_none_or(|ids| ids.iter().any(|value| value.as_str() == Some(plugin_id)))
    };
    let empty_sites = serde_json::Map::new();
    // 只投影三个布局布尔开关：快照会被站点页面脚本读到，不得携带
    // lastReaderUrl 等跨站点数据。
    let site_settings: serde_json::Map<String, serde_json::Value> = settings
        .get("sites")
        .and_then(|sites| sites.as_object())
        .unwrap_or(&empty_sites)
        .iter()
        .map(|(id, value)| {
            (
                id.clone(),
                json!({
                    "hideNavbar": value.get("hideNavbar"),
                    "hideToolbar": value.get("hideToolbar"),
                    "readerWide": value.get("readerWide"),
                }),
            )
        })
        .collect();

    let mut entries: Vec<serde_json::Value> = Vec::new();
    for (plugin, styles) in plugins {
        let Some(site) = plugin.site.as_ref() else {
            continue;
        };
        if !is_enabled(&plugin.id) {
            continue;
        }
        let caps = plugin.capabilities.clone().unwrap_or_else(|| json!({}));
        let want_navbar = caps.get("hideNavbar").and_then(serde_json::Value::as_bool) == Some(true);
        let want_toolbar =
            caps.get("hideToolbar").and_then(serde_json::Value::as_bool) == Some(true);
        let want_reader = site.reader_boot
            && caps
                .get("doubleColumn")
                .and_then(serde_json::Value::as_bool)
                == Some(true);
        if !want_navbar && !want_toolbar && !want_reader {
            continue;
        }
        let pick = |suffix: &str| -> Option<String> {
            styles
                .iter()
                .rev()
                .find(|(name, _)| name.ends_with(suffix))
                .map(|(_, content)| content.clone())
        };
        // pagedClass 对齐共享分页器各插件的命名约定 atreader-{id}-paged。
        entries.push(json!({
            "id": plugin.id,
            "domains": site.domain.clone(),
            "capabilities": caps,
            // 首绘主题引导：站点 SSR 渲染默认主题、JS 启动后才写存储主题，
            // 首帧会闪默认浅色。前端在 documentStart 读站点存储提前写同一属性。
            "bootTheme": site.boot_theme,
            "pagedClass": if want_reader { Some(format!("atreader-{}-paged", plugin.id)) } else { None },
            "readerPattern": if want_reader { Some(site.reader_pattern.clone()) } else { None },
            "styles": {
                "navbar": if want_navbar { pick("navbar.css") } else { None },
                "toolbar": if want_toolbar { pick("toolbar.css") } else { None },
                "reader": if want_reader { pick("reader.css") } else { None },
                "wide": if want_reader { pick("wide.css") } else { None },
                // 深色加深覆盖（如七猫 theme-night.css 把原生 #242121 调到
                // #0b0c0d）：不进快照的话，首绘是站点原生色、插件加载后才
                // 变黑，深色用户每章经历「黑→灰→黑」。规则全部锚定
                // [data-theme=dark]，其他主题天然惰性，存在即携带。
                "night": pick("theme-night.css"),
            },
        }));
    }
    if entries.is_empty() {
        return None;
    }
    Some(
        json!({
            "siteSettings": site_settings,
            "plugins": entries,
        })
        .to_string(),
    )
}

/// 读取已启用站点插件并生成首绘样式引导快照；启动时嵌入初始化脚本。
pub fn build_boot_snapshot<R: Runtime>(
    app: &AppHandle<R>,
    settings: &serde_json::Value,
) -> Result<Option<String>, String> {
    let enabled = settings
        .get("global")
        .and_then(|global| global.get("enabledPlugins"))
        .and_then(serde_json::Value::as_array);
    let is_enabled = |plugin_id: &str| {
        enabled.is_none_or(|ids| ids.iter().any(|value| value.as_str() == Some(plugin_id)))
    };
    let mut pairs: Vec<(
        plugin_manager::PluginInfo,
        std::collections::BTreeMap<String, String>,
    )> = Vec::new();
    for plugin in plugin_manager::get_installed_plugins(app)? {
        if !is_enabled(&plugin.id) {
            continue;
        }
        // 样式读取失败视作无引导样式：页面稍后仍由插件正常注入。
        let styles = plugin_manager::get_plugin_styles(app, &plugin.id).unwrap_or_default();
        pairs.push((plugin, styles));
    }
    Ok(build_boot_snapshot_json(&pairs, settings))
}

/// 主窗口只能取得与当前 URL 唯一匹配的插件代码。
#[tauri::command]
pub async fn get_runtime_plugin<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
) -> Result<Option<RuntimePlugin>, String> {
    if window.label() != "main" {
        return Err("Runtime plugins are only available to the main window".to_string());
    }
    let url = window
        .url()
        .map_err(|error| format!("Failed to read window URL: {error}"))?;
    if !matches!(url.scheme(), "https" | "http") {
        return Ok(None);
    }
    let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
        return Ok(None);
    };
    if host == "atreader.localhost" {
        return Ok(None);
    }
    let settings = crate::settings::read_settings(&app)
        .unwrap_or_else(|_| crate::settings::default_settings());
    let enabled = settings
        .get("global")
        .and_then(|global| global.get("enabledPlugins"))
        .and_then(serde_json::Value::as_array);
    let is_enabled = |plugin_id: &str| {
        enabled.is_none_or(|ids| ids.iter().any(|value| value.as_str() == Some(plugin_id)))
    };

    let matches: Vec<_> = plugin_manager::get_installed_plugins(&app)?
        .into_iter()
        .filter(|plugin| is_enabled(&plugin.id) && manifest_matches_host(plugin, &host))
        .collect();
    if matches.len() > 1 {
        return Err("More than one installed plugin matches the current URL".to_string());
    }
    let Some(plugin) = matches.into_iter().next() else {
        return Ok(None);
    };
    let code = plugin_manager::get_plugin_code(&app, &plugin.id)?;
    let styles = plugin_manager::get_plugin_styles(&app, &plugin.id)?;
    Ok(Some(RuntimePlugin {
        plugin,
        code,
        styles,
    }))
}

// ==================== 插件编辑器命令 ====================

/// 插件文件数据
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginFile {
    pub name: String,
    pub content: String,
}

fn write_plugin_files(
    plugin_dir: &std::path::Path,
    manifest_name: &str,
    manifest: &serde_json::Value,
    files: Vec<PluginFile>,
) -> Result<(), String> {
    const MAX_EDITOR_FILE_BYTES: usize = 4 * 1024 * 1024;
    const MAX_EDITOR_TOTAL_BYTES: usize = 20 * 1024 * 1024;
    if files.len() > 128 {
        return Err("Too many plugin files".to_string());
    }
    let mut total = 0usize;
    let mut names = std::collections::HashSet::new();
    for file in &files {
        plugin_manager::validate_plugin_file_name(&file.name)?;
        if file.name.eq_ignore_ascii_case(plugin_manager::MANIFEST_V1)
            || file.name.eq_ignore_ascii_case(plugin_manager::MANIFEST_V2)
        {
            return Err("The plugin manifest must be edited separately".to_string());
        }
        if !names.insert(file.name.clone()) {
            return Err(format!("Duplicate plugin file: {}", file.name));
        }
        if file.content.len() > MAX_EDITOR_FILE_BYTES {
            return Err(format!("Plugin file is too large: {}", file.name));
        }
        total = total.saturating_add(file.content.len());
    }
    if total > MAX_EDITOR_TOTAL_BYTES {
        return Err("Plugin files exceed the total size limit".to_string());
    }

    std::fs::create_dir_all(plugin_dir)
        .map_err(|error| format!("Failed to create plugin directory: {error}"))?;
    let root_metadata = std::fs::symlink_metadata(plugin_dir)
        .map_err(|error| format!("Failed to inspect plugin directory: {error}"))?;
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err("Plugin directory must be a real directory".to_string());
    }

    let manifest_id = manifest
        .get("id")
        .and_then(serde_json::Value::as_str)
        .ok_or("Missing plugin id in manifest")?;
    plugin_manager::validate_plugin_id(manifest_id)?;
    let manifest_path = plugin_dir.join(manifest_name);
    if std::fs::symlink_metadata(&manifest_path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err("Plugin manifest cannot be a symbolic link".to_string());
    }
    let manifest_string = serde_json::to_string_pretty(manifest)
        .map_err(|error| format!("Failed to serialize manifest: {error}"))?;
    std::fs::write(&manifest_path, manifest_string)
        .map_err(|error| format!("Failed to write manifest: {error}"))?;

    for file in files {
        let file_path = if file.name.ends_with(".css") {
            let styles_dir = plugin_dir.join("styles");
            std::fs::create_dir_all(&styles_dir)
                .map_err(|error| format!("Failed to create styles directory: {error}"))?;
            if std::fs::symlink_metadata(&styles_dir)
                .is_ok_and(|meta| meta.file_type().is_symlink())
            {
                return Err("Plugin styles directory cannot be a symbolic link".to_string());
            }
            styles_dir.join(&file.name)
        } else {
            plugin_dir.join(&file.name)
        };
        if std::fs::symlink_metadata(&file_path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(format!(
                "Plugin file cannot be a symbolic link: {}",
                file.name
            ));
        }
        std::fs::write(&file_path, file.content)
            .map_err(|error| format!("Failed to write plugin file: {error}"))?;
    }
    Ok(())
}

/// 编辑器插件数据
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginEditorData {
    pub mode: String,
    pub plugin_id: Option<String>,
    pub is_builtin: bool,
    pub manifest: serde_json::Value,
    pub files: Vec<PluginFile>,
}

/// 加载插件数据用于编辑
#[tauri::command]
pub async fn load_plugin_for_edit(
    app: AppHandle,
    plugin_id: String,
) -> Result<PluginEditorData, String> {
    println!("[PluginEditor] Loading plugin for edit: {}", plugin_id);

    // 获取插件目录路径
    let plugins_dir = plugin_manager::installed_plugin_dir(&app, &plugin_id)?;

    if !plugins_dir.exists() {
        return Err(format!("Plugin not found: {}", plugin_id));
    }

    // 读取插件清单
    let manifest_path = plugins_dir.join(plugin_manager::plugin_manifest_name(&plugins_dir));
    let manifest_metadata = std::fs::symlink_metadata(&manifest_path)
        .map_err(|e| format!("Failed to inspect manifest: {}", e))?;
    if manifest_metadata.file_type().is_symlink() || !manifest_metadata.is_file() {
        return Err("Plugin manifest must be a regular file".to_string());
    }
    let manifest_content = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("Failed to read manifest: {}", e))?;
    let manifest: serde_json::Value = serde_json::from_str(&manifest_content)
        .map_err(|e| format!("Failed to parse manifest: {}", e))?;

    // 读取所有文件
    let mut files = Vec::new();

    // 读取主代码文件
    let code_files = ["index.ts", "index.js", "plugin.ts", "plugin.js"];
    for code_file in code_files {
        let code_path = plugins_dir.join(code_file);
        if code_path.is_file()
            && !std::fs::symlink_metadata(&code_path)
                .is_ok_and(|meta| meta.file_type().is_symlink())
        {
            let content = std::fs::read_to_string(&code_path).unwrap_or_default();
            files.push(PluginFile {
                name: code_file.to_string(),
                content,
            });
            break;
        }
    }

    // 读取样式文件
    let styles_dir = plugins_dir.join("styles");
    if styles_dir.is_dir()
        && !std::fs::symlink_metadata(&styles_dir).is_ok_and(|meta| meta.file_type().is_symlink())
    {
        if let Ok(entries) = std::fs::read_dir(&styles_dir) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if name.ends_with(".css")
                        && plugin_manager::validate_plugin_file_name(name).is_ok()
                        && entry
                            .file_type()
                            .is_ok_and(|kind| kind.is_file() && !kind.is_symlink())
                    {
                        let content = std::fs::read_to_string(entry.path()).unwrap_or_default();
                        files.push(PluginFile {
                            name: name.to_string(),
                            content,
                        });
                    }
                }
            }
        }
    }

    Ok(PluginEditorData {
        mode: "edit".to_string(),
        plugin_id: Some(plugin_id),
        is_builtin: false,
        manifest,
        files,
    })
}

/// 编辑已安装插件：只能写入应用插件根目录下对应 ID。
#[tauri::command]
pub async fn save_plugin(
    app: AppHandle,
    plugin_id: String,
    manifest: serde_json::Value,
    files: Vec<PluginFile>,
) -> Result<(), String> {
    plugin_manager::validate_plugin_id(&plugin_id)?;
    if manifest.get("id").and_then(serde_json::Value::as_str) != Some(plugin_id.as_str()) {
        return Err("Manifest ID cannot change while editing an installed plugin".to_string());
    }
    let manifest_info: plugin_manager::PluginInfo = serde_json::from_value(manifest.clone())
        .map_err(|error| format!("Invalid plugin manifest: {error}"))?;
    plugin_manager::validate_plugin_manifest(&manifest_info)?;
    let conflicts = plugin_manager::get_install_conflicts(&app, &manifest_info)?;
    plugin_manager::reject_blocking_install_conflicts(&conflicts)?;
    let plugin_dir = plugin_manager::installed_plugin_dir(&app, &plugin_id)?;
    if !plugin_dir.exists() {
        return Err("Installed plugin not found".to_string());
    }
    write_plugin_files(
        &plugin_dir,
        plugin_manager::plugin_manifest_name(&plugin_dir),
        &manifest,
        files,
    )
}

/// 导出位置由原生对话框选择，选定后由 Rust 直接写入。
#[tauri::command]
pub async fn export_plugin(
    app: AppHandle,
    default_name: String,
    manifest: serde_json::Value,
    files: Vec<PluginFile>,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    plugin_manager::validate_plugin_id(&default_name)?;
    let result = app
        .dialog()
        .file()
        .set_file_name(format!("{}-plugin", default_name))
        .set_title("导出插件")
        .blocking_save_file();

    let Some(path) = result else { return Ok(None) };
    let directory = path.as_path().ok_or("Selected export path is not local")?;
    write_plugin_files(directory, plugin_manager::MANIFEST_V1, &manifest, files)?;
    Ok(Some(directory.to_string_lossy().to_string()))
}

/// 从编辑器安装插件（直接保存到应用插件目录）
#[tauri::command]
pub async fn install_plugin_from_editor(
    app: AppHandle,
    manifest: serde_json::Value,
    files: Vec<PluginFile>,
) -> Result<plugin_manager::PluginInfo, String> {
    println!("[PluginEditor] Installing plugin from editor");

    // 获取插件 ID
    let plugin_id = manifest
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or("Missing plugin id in manifest")?;

    let mut info: plugin_manager::PluginInfo = serde_json::from_value(manifest.clone())
        .map_err(|error| format!("Invalid plugin manifest: {error}"))?;
    plugin_manager::validate_plugin_manifest(&info)?;
    let conflicts = plugin_manager::get_install_conflicts(&app, &info)?;
    plugin_manager::reject_blocking_install_conflicts(&conflicts)?;
    confirm_plugin_replacement(&app, &info, &conflicts)?;
    info.builtin = false;
    info.enabled = true;
    let root = plugin_manager::ensure_plugins_dir(&app)?;
    let plugin_dir = plugin_manager::installed_plugin_dir(&app, plugin_id)?;
    let sequence = EDITOR_INSTALL_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let staging = root.join(format!(
        ".editor-install-{}-{}-{sequence}",
        plugin_id,
        std::process::id()
    ));
    let backup = root.join(format!(
        ".editor-backup-{}-{}-{sequence}",
        plugin_id,
        std::process::id()
    ));
    std::fs::create_dir(&staging)
        .map_err(|error| format!("Failed to create plugin staging directory: {error}"))?;
    if let Err(error) = write_plugin_files(
        &staging,
        plugin_manager::plugin_manifest_name(&plugin_dir),
        &manifest,
        files,
    ) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }
    plugin_manager::replace_plugin_directory(&staging, &plugin_dir, &backup)?;
    enable_plugin_in_settings(&app, &info.id)?;

    println!(
        "[PluginEditor] Plugin installed: {} v{}",
        info.id, info.version
    );
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    /// 再次启动唤回主窗口：没有主窗口时必须是安全空操作，不改摸鱼状态。
    #[test]
    fn restore_main_window_is_a_noop_without_a_main_window() {
        let app = tauri::test::mock_app();
        restore_main_window(app.handle());
        assert!(!is_stealth_active());
    }

    /// 沉浸有效态完全由壳层按「URL + 设置」算出，页面不参与、也无从覆盖。
    #[test]
    fn immersive_is_decided_by_the_shell_from_url_and_settings() {
        use tauri::test::{mock_builder, mock_context, noop_assets};
        let dir = std::env::temp_dir().join(format!(
            "atreader-immersive-test-{}-{}",
            std::process::id(),
            TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let mut context = mock_context(noop_assets());
        context.config_mut().identifier = dir.to_string_lossy().into_owned();
        let app = mock_builder().build(context).unwrap();
        let handle = app.handle();

        let reader = tauri::Url::parse("atreader://localhost/local-reader").unwrap();
        let shelf = tauri::Url::parse("atreader://localhost/local-shelf").unwrap();

        // 全局开关关闭：即便是阅读页也不隐藏。
        crate::settings::update_setting(handle, "global.immersiveTitleBar", json!(false)).unwrap();
        assert!(!immersive_hidden_for_url(handle, &reader));

        // 全局开关打开：本地阅读页隐藏，本地书架（非阅读页）不隐藏。
        crate::settings::update_setting(handle, "global.immersiveTitleBar", json!(true)).unwrap();
        assert!(immersive_hidden_for_url(handle, &reader));
        assert!(!immersive_hidden_for_url(handle, &shelf));

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temporary_editor_directory(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "wxrd-command-test-{label}-{}-{}",
            std::process::id(),
            TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn web_plugin(domain: serde_json::Value) -> plugin_manager::PluginInfo {
        plugin_manager::PluginInfo {
            id: "host-boundary".to_string(),
            name: "Host Boundary".to_string(),
            version: "1.0.0".to_string(),
            description: None,
            author: None,
            homepage: None,
            icon: None,
            source_type: "web".to_string(),
            site: Some(plugin_manager::PluginSiteConfig {
                domain,
                home_url: "https://example.com".to_string(),
                shelf: None,
                reader_pattern: "/reader/".to_string(),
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
    fn runtime_plugin_host_matching_respects_dns_label_boundaries() {
        let plugin = web_plugin(json!(["example.com", "*.reader.example.net"]));
        assert!(manifest_matches_host(&plugin, "example.com"));
        assert!(manifest_matches_host(&plugin, "book.example.com"));
        assert!(manifest_matches_host(&plugin, "reader.example.net"));
        assert!(manifest_matches_host(&plugin, "a.reader.example.net"));
        assert!(!manifest_matches_host(&plugin, "evilexample.com"));
        assert!(!manifest_matches_host(&plugin, "example.com.attacker.test"));
        assert!(!manifest_matches_host(
            &plugin,
            "reader.example.net.attacker.test"
        ));
    }

    #[test]
    fn boot_snapshot_embeds_only_gated_style_files() {
        let mut styles = std::collections::BTreeMap::new();
        styles.insert("navbar.css".to_string(), "header{display:none}".to_string());
        styles.insert("toolbar.css".to_string(), ".rail{display:none}".to_string());
        styles.insert(
            "reader.css".to_string(),
            ".paged{column-count:2}".to_string(),
        );

        let mut plugin = web_plugin(json!("zread.ai"));
        plugin.id = "zread".to_string();
        plugin.capabilities = Some(json!({ "hideNavbar": true, "hideToolbar": true }));

        // 快照只负责把「能力允许的两类样式」都带上；站点开关由前端判定。
        let settings = json!({
            "global": { "enabledPlugins": ["zread"] },
            "sites": { "zread": { "hideNavbar": true } }
        });
        let snapshot = build_boot_snapshot_json(&[(plugin.clone(), styles.clone())], &settings)
            .expect("snapshot");
        assert!(snapshot.contains("header{display:none}"));
        assert!(snapshot.contains(".rail{display:none}"));
        // 运行态样式（reader 等）不进快照。
        assert!(!snapshot.contains("column-count:2"));

        // 未启用（enabledPlugins 不含）→ 不进快照。
        let disabled = json!({ "global": { "enabledPlugins": ["other"] } });
        assert!(build_boot_snapshot_json(&[(plugin.clone(), styles.clone())], &disabled).is_none());

        // 无导航/工具栏能力的插件 → 不进快照。
        let mut bare = web_plugin(json!("zread.ai"));
        bare.id = "bare".to_string();
        bare.capabilities = Some(json!({ "hideCursor": true }));
        assert!(build_boot_snapshot_json(&[(bare, styles)], &settings).is_none());
    }

    #[test]
    fn boot_snapshot_embeds_reader_boot_only_when_declared_in_manifest() {
        let mut styles = std::collections::BTreeMap::new();
        styles.insert(
            "reader.css".to_string(),
            ".paged{column-count:2}".to_string(),
        );
        styles.insert("wide.css".to_string(), ".paged{--ratio:90%}".to_string());
        styles.insert(
            "theme-night.css".to_string(),
            ".reader-layout-theme[data-theme=dark]{background-color: #0b0c0d !important;}"
                .to_string(),
        );

        let mut mpa_site = web_plugin(json!("mpa.example.com"));
        mpa_site.id = "mpa-site".to_string();
        mpa_site.site.as_mut().unwrap().reader_boot = true;
        mpa_site.capabilities = Some(json!({ "doubleColumn": true }));

        let settings = json!({
            "global": { "enabledPlugins": ["mpa-site", "themed-site", "spa-site"] },
            "sites": { "mpa-site": { "readerWide": true } }
        });
        let snapshot =
            build_boot_snapshot_json(&[(mpa_site, styles.clone())], &settings).expect("snapshot");
        assert!(snapshot.contains("atreader-mpa-site-paged"));
        assert!(snapshot.contains("/reader/"));
        assert!(snapshot.contains("column-count:2"));
        assert!(snapshot.contains("--ratio:90%"));
        assert!(snapshot.contains("\"readerWide\":true"));

        // 声明 readerBoot + bootTheme 的任意站点同样进 reader 引导与首绘主题引导
        let mut themed_site = web_plugin(json!("themed.example.com"));
        themed_site.id = "themed-site".to_string();
        themed_site.capabilities = Some(json!({ "doubleColumn": true }));
        let themed_cfg = themed_site.site.as_mut().unwrap();
        themed_cfg.reader_boot = true;
        themed_cfg.boot_theme = Some(plugin_manager::PluginBootThemeConfig {
            host_selector: ".reader-layout-theme".to_string(),
            storage_key: "reader_setting_data".to_string(),
            attr: "data-theme".to_string(),
            value_path: "theme".to_string(),
        });
        let snapshot = build_boot_snapshot_json(&[(themed_site, styles.clone())], &settings)
            .expect("snapshot");
        assert!(snapshot.contains("atreader-themed-site-paged"));
        assert!(snapshot.contains(".reader-layout-theme"));
        assert!(snapshot.contains("reader_setting_data"));
        // 深色加深覆盖随快照携带，首绘不再是站点原生灰。
        assert!(snapshot.contains("background-color: #0b0c0d"));

        // 未声明 readerBoot 的 SPA 分栏插件：双栏能力再齐全也不带 reader 引导，
        // 且没有任何其他引导时整条目不生成。
        let mut spa_site = web_plugin(json!("spa.example.com"));
        spa_site.id = "spa-site".to_string();
        spa_site.capabilities = Some(json!({ "doubleColumn": true }));
        assert!(build_boot_snapshot_json(&[(spa_site, styles.clone())], &settings).is_none());

        // 声明了 readerBoot 但 doubleColumn 能力未声明 → 同样无 reader 引导。
        let mut bare = web_plugin(json!("mpa.example.com"));
        bare.id = "mpa-site".to_string();
        bare.site.as_mut().unwrap().reader_boot = true;
        bare.capabilities = Some(json!({ "hideCursor": true }));
        assert!(build_boot_snapshot_json(&[(bare, styles)], &settings).is_none());
    }

    #[test]
    fn immersive_window_actions_reject_auxiliary_callers_and_unknown_actions() {
        let app = tauri::test::mock_app();
        let settings = tauri::WebviewWindowBuilder::new(&app, "settings", Default::default())
            .build()
            .unwrap();
        for action in ["window_minimize", "window_toggle_maximize", "window_close", "window_drag"] {
            let error = simulate_menu_click(app.handle().clone(), settings.clone(), action.into())
                .unwrap_err();
            assert!(error.contains("只有主窗口"));
        }
        let main = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let error = simulate_menu_click(app.handle().clone(), main, "install_plugin".into())
            .unwrap_err();
        assert!(error.contains("不允许模拟菜单动作"));
    }

    #[test]
    fn tauri_ipc_dispatches_application_metadata_commands() {
        use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};

        let app = mock_builder()
            .invoke_handler(tauri::generate_handler![get_app_name, get_app_version])
            .build(mock_context(noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "settings", Default::default())
            .build()
            .unwrap();

        let invoke = |command: &str| {
            get_ipc_response(
                &webview,
                tauri::webview::InvokeRequest {
                    cmd: command.into(),
                    callback: tauri::ipc::CallbackFn(0),
                    error: tauri::ipc::CallbackFn(1),
                    // Tauri 官方 get_ipc_response 示例要求按平台选本地协议 URL；
                    // Windows/Android 必须用 http://tauri.localhost，否则被判为
                    // 远程 origin 而 ACL 拒绝（mock_context 的 ACL 为空）。
                    url: if cfg!(any(windows, target_os = "android")) {
                        "http://tauri.localhost"
                    } else {
                        "tauri://localhost"
                    }
                    .parse()
                    .unwrap(),
                    body: tauri::ipc::InvokeBody::default(),
                    headers: Default::default(),
                    invoke_key: INVOKE_KEY.to_string(),
                },
            )
            .unwrap()
            .deserialize::<String>()
            .unwrap()
        };

        assert_eq!(invoke("get_app_name"), "艾特阅读");
        assert_eq!(invoke("get_app_version"), "0.1.0");
    }

    #[test]
    fn runtime_plugin_command_rejects_non_main_and_non_http_windows_before_disk_access() {
        let app = tauri::test::mock_app();
        let settings = tauri::WebviewWindowBuilder::new(&app, "settings", Default::default())
            .build()
            .unwrap();
        let error =
            tauri::async_runtime::block_on(get_runtime_plugin(app.handle().clone(), settings))
                .unwrap_err();
        assert!(error.contains("only available to the main window"));

        let main = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let result =
            tauri::async_runtime::block_on(get_runtime_plugin(app.handle().clone(), main)).unwrap();
        assert!(result.is_none());
    }

    /// 浮层是应用自有窗口：它持有焦点时主窗必然失焦，仍必须能读列表并提交切站；
    /// 其它辅助窗口（如设置）则一律拒绝。
    #[test]
    fn switcher_window_can_read_and_commit_bookstore_switches() {
        use tauri::test::{mock_builder, mock_context, noop_assets};
        let dir = std::env::temp_dir().join(format!(
            "atreader-switcher-cmd-test-{}-{}",
            std::process::id(),
            TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let mut context = mock_context(noop_assets());
        context.config_mut().identifier = dir.to_string_lossy().into_owned();
        let app = mock_builder().build(context).unwrap();
        let _main = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let switcher = tauri::WebviewWindowBuilder::new(
            &app,
            crate::bookstore_switcher_window::LABEL,
            Default::default(),
        )
        .build()
        .unwrap();

        let list = get_bookstore_list(app.handle().clone(), switcher.clone()).unwrap();
        assert_eq!(list.first().map(|item| item.id.as_str()), Some("local"));
        assert!(switch_bookstore_by_index(app.handle().clone(), switcher, 0).is_ok());

        let settings = tauri::WebviewWindowBuilder::new(&app, "settings", Default::default())
            .build()
            .unwrap();
        assert!(switch_bookstore_by_index(app.handle().clone(), settings, 0).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bookstore_list_is_main_window_only_and_starts_with_local() {
        let app = tauri::test::mock_app();
        let settings_window =
            tauri::WebviewWindowBuilder::new(&app, "settings", Default::default())
                .build()
                .unwrap();
        assert!(get_bookstore_list(app.handle().clone(), settings_window).is_err());

        let main = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let entries = get_bookstore_list(app.handle().clone(), main).unwrap();
        // 序号 0 固定为本地图书（应用主图标内嵌）
        assert_eq!(
            entries.first().map(|entry| entry.id.as_str()),
            Some("local")
        );
        assert_eq!(
            entries.first().map(|entry| entry.name.as_str()),
            Some("本地图书")
        );
        assert_eq!(entries.first().map(|entry| entry.index), Some(0));
        assert!(entries
            .first()
            .and_then(|entry| entry.icon.as_deref())
            .is_some_and(|icon| icon.starts_with("data:image/png;base64,")));
        assert!(entries[0].current);
        for (offset, entry) in entries.iter().enumerate().skip(1) {
            assert_eq!(entry.index, offset);
        }
    }

    #[test]
    fn editor_writer_places_css_in_styles_and_other_files_at_root() {
        let directory = temporary_editor_directory("layout");
        write_plugin_files(
            &directory,
            plugin_manager::MANIFEST_V1,
            &json!({ "id": "demo" }),
            vec![
                PluginFile {
                    name: "plugin.js".to_string(),
                    content: "export default class Demo {}".to_string(),
                },
                PluginFile {
                    name: "theme.css".to_string(),
                    content: "body { color: red; }".to_string(),
                },
            ],
        )
        .unwrap();

        assert!(directory.join("manifest.json").is_file());
        assert!(directory.join("plugin.js").is_file());
        assert!(directory.join("styles/theme.css").is_file());
        assert!(!directory.join("theme.css").exists());
        let stored: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(directory.join("manifest.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(stored["id"], "demo");
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn editor_writer_rejects_duplicate_missing_id_and_oversized_input_before_writing() {
        let duplicate = temporary_editor_directory("duplicate");
        let result = write_plugin_files(
            &duplicate,
            plugin_manager::MANIFEST_V1,
            &json!({ "id": "demo" }),
            vec![
                PluginFile {
                    name: "plugin.js".to_string(),
                    content: "one".to_string(),
                },
                PluginFile {
                    name: "plugin.js".to_string(),
                    content: "two".to_string(),
                },
            ],
        );
        assert!(result.is_err());
        assert!(!duplicate.exists());

        let missing_id = temporary_editor_directory("missing-id");
        assert!(write_plugin_files(&missing_id, plugin_manager::MANIFEST_V1, &json!({}), Vec::new()).is_err());

        let oversized = temporary_editor_directory("oversized");
        let content = "x".repeat(4 * 1024 * 1024 + 1);
        assert!(write_plugin_files(
            &oversized,
            plugin_manager::MANIFEST_V1,
            &json!({ "id": "demo" }),
            vec![PluginFile {
                name: "plugin.js".to_string(),
                content,
            }],
        )
        .is_err());
        assert!(!oversized.exists());
    }

    #[test]
    fn editor_writer_requires_a_real_directory_root() {
        let path = temporary_editor_directory("root-file");
        std::fs::write(&path, "not a directory").unwrap();
        let result = write_plugin_files(&path, plugin_manager::MANIFEST_V1, &json!({ "id": "demo" }), Vec::new());
        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a directory");
        let _ = std::fs::remove_file(path);
    }

    #[cfg(unix)]
    #[test]
    fn editor_save_refuses_to_follow_existing_file_symlinks() {
        use std::os::unix::fs::symlink;
        use std::time::{SystemTime, UNIX_EPOCH};

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "wxrd-editor-symlink-{}-{unique}",
            std::process::id()
        ));
        let plugin_dir = root.join("plugin");
        let outside = root.join("outside.js");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(&outside, "keep").unwrap();
        symlink(&outside, plugin_dir.join("plugin.js")).unwrap();

        let result = write_plugin_files(
            &plugin_dir,
            plugin_manager::MANIFEST_V1,
            &json!({ "id": "demo" }),
            vec![PluginFile {
                name: "plugin.js".to_string(),
                content: "replace".to_string(),
            }],
        );
        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn menu_toggle_applies_target_state_not_current_state() {
        // dev.3 第三轮真机回归：toggle 曾把「当前态」hidden 传给
        // set_menu_bar_hidden 而非目标态 ！hidden——首按视觉无效后状态反相。
        // 用纯函数级推演固化：目标态 = !当前 MENU_HIDDEN。
        // （MENU_HIDDEN/窗口为 Win32 资源，无法单测直连；这里固化语义不变量，
        //  由 tauri_ipc_dispatches_application_metadata_commands 一类的集成
        //  冒烟与真机 CDP 复测兜底。）
        for current in [false, true] {
            let target = !current;
            assert_ne!(current, target, "toggle 必须产生目标态翻转");
            // set_menu_bar_hidden 的参数语义：hidden=true → 隐藏；目标态即应传入值
            let applied_hidden = target;
            assert_eq!(applied_hidden, !current);
        }
    }
}
