//! 书城切换浮层：**应用自有窗口**，与站点页面完全隔离。
//!
//! 交互语义（与旧版控制器一致，但全部由壳层 + 自有窗口完成，站点页面碰不到）：
//! - ⌘/Ctrl+L：弹出浮层并高亮「当前站的下一个」；按住修饰键连按 L 继续前进；
//!   松开修饰键时提交高亮书城。菜单项永不禁用，重复 ⌘L 落到浮层继续前进。
//! - 遥控 TV：短按直接切下一个（不弹浮层）；长按 0.5s 弹浮层，持续按住每 0.5s
//!   前进一格，松手提交当前高亮。
//! - Esc / 点击面板外 / 失焦：仅收起，不切换。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewUrl, WebviewWindowBuilder};

pub const LABEL: &str = "bookstore-switcher";
const PAGE: &str = "bookstore-switcher.html";
/// 浮层窗口内消费的壳层事件。
pub const SHOW_EVENT: &str = "bookstore-switcher:show";
pub const ADVANCE_EVENT: &str = "bookstore-switcher:advance";
pub const COMMIT_EVENT: &str = "bookstore-switcher:commit";
/// 按住这么久唤起浮层（与遥控器其它长按语义一致）。
const TV_HOLD_MS: u64 = 500;
const TV_ADVANCE_MS: u64 = 500;

static TV_PRESSED: AtomicBool = AtomicBool::new(false);
static TV_HOLD_FIRED: AtomicBool = AtomicBool::new(false);
static TV_GENERATION: AtomicU64 = AtomicU64::new(0);

/// 浮层「按住修饰键连按前进」的键位跟随自定义：由壳层随事件下发，浮层零权限扩张。
fn switcher_token<R: Runtime>(app: &AppHandle<R>) -> String {
    let document =
        crate::settings::read_settings(app).unwrap_or_else(|_| crate::settings::default_settings());
    crate::shortcut_catalog::effective_token(&document, "show_bookstore_switcher")
}

/// 浮层页面是否已完成加载并注册好事件监听。
static PAGE_READY: AtomicBool = AtomicBool::new(false);
/// 待投递的 show 意图：首帧早于页面监听时在此暂存，页面就绪后补发。
static PENDING_SHOW: Mutex<Option<bool>> = Mutex::new(None);

/// ⌘/Ctrl+L 或菜单点击：隐藏时唤出（高亮当前站的下一个），已显示时前进一格。
/// 菜单项永不禁用——避免页面自行隐藏后把快捷键卡在禁用态。
pub fn toggle<R: Runtime>(app: &AppHandle<R>) {
    if let Some(win) = app.get_webview_window(LABEL) {
        if win.is_visible().unwrap_or(false) {
            let _ = app.emit_to(
                LABEL,
                ADVANCE_EVENT,
                serde_json::json!({ "token": switcher_token(app) }),
            );
            let _ = win.set_focus();
            focus_switcher(&win);
            return;
        }
    }
    show(app, true);
}

/// 浮层窗口按需创建：⌘L 与遥控长按都可能是冷启动后的第一次唤起。
fn ensure_window<R: Runtime>(app: &AppHandle<R>) -> Option<tauri::WebviewWindow<R>> {
    if let Some(win) = app.get_webview_window(LABEL) {
        return Some(win);
    }
    match WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App(PAGE.into()))
        .title("切换书城")
        .inner_size(820.0, 200.0)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .center()
        .focused(true)
        .visible(false)
        .on_page_load(|window, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                PAGE_READY.store(true, Ordering::SeqCst);
                let pending = PENDING_SHOW.lock().ok().and_then(|mut slot| slot.take());
                if let Some(advance) = pending {
                    let handle = window.app_handle();
                    let _ = handle.emit_to(
                        LABEL,
                        SHOW_EVENT,
                        serde_json::json!({ "advance": advance, "token": switcher_token(handle) }),
                    );
                }
            } else {
                PAGE_READY.store(false, Ordering::SeqCst);
            }
        })
        .build()
    {
        Ok(win) => Some(win),
        Err(error) => {
            log::error!("[BookstoreSwitcher] 浮层窗口创建失败：{error}");
            None
        }
    }
}

/// 显示并聚焦浮层；`advance` 决定高亮「下一个」（true）还是当前站（false）。
fn show<R: Runtime>(app: &AppHandle<R>, advance: bool) {
    let Some(win) = ensure_window(app) else {
        return;
    };
    let _ = win.show();
    let _ = win.set_focus();
    focus_switcher(&win);
    // 主窗即将失焦：受限书页会在失焦瞬间启动竞争跳转取消随后的切站导航。
    // disarm 必须赶在失焦前注入，提交时再注入已经晚了。
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.eval(crate::site_switch_mask::DISARM_JS);
    }
    // 页面可能尚未就绪（首次创建时）——先暂存意图，等页面加载完成再投递。
    if PAGE_READY.load(Ordering::SeqCst) {
        let _ = app.emit_to(
            LABEL,
            SHOW_EVENT,
            serde_json::json!({ "advance": advance, "token": switcher_token(app) }),
        );
    } else if let Ok(mut slot) = PENDING_SHOW.lock() {
        *slot = Some(advance);
    }
    log::info!(
        target: "bookstore",
        "浮层已唤起 focused={} main_focused={}",
        win.is_focused().unwrap_or(false),
        app.get_webview_window("main")
            .and_then(|m| m.is_focused().ok())
            .unwrap_or(false)
    );
}

/// 隐藏浮层、恢复 ⌘L 菜单项，并把焦点交还主窗。
pub fn hide<R: Runtime>(app: &AppHandle<R>) {
    dismiss(app);
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.set_focus();
        crate::menu::focus_main_webview(app);
    }
}

/// 仅收起（失焦/取消路径）：清掉待投递意图，但**不抢焦点**——失焦可能是因为
/// 用户点了设置窗或切到别的应用，把焦点硬塞回主窗会打断人家。
pub fn dismiss<R: Runtime>(app: &AppHandle<R>) {
    if let Some(win) = app.get_webview_window(LABEL) {
        let _ = win.hide();
    }
    if let Ok(mut slot) = PENDING_SHOW.lock() {
        *slot = None;
    }
    // 浮层收起（取消/失焦/提交）：主窗不再处于「即将切站」的保护态，恢复旧页
    // 原语。触发跳转的失焦事件已在 disarm 期间被拦掉，恢复后不会有人再武装。
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.eval(crate::site_switch_mask::REARM_JS);
    }
}

/// 遥控 TV 键：长按判定与轮播全在壳层。
/// 返回 `true` 表示这是一次短按，页面可继续执行「切下一个书城」。
pub fn handle_tv_phase<R: Runtime>(app: &AppHandle<R>, phase: &str) -> bool {
    match phase {
        "press" => {
            TV_PRESSED.store(true, Ordering::SeqCst);
            TV_HOLD_FIRED.store(false, Ordering::SeqCst);
            let generation = TV_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
            let app = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(TV_HOLD_MS));
                if TV_GENERATION.load(Ordering::SeqCst) != generation
                    || !TV_PRESSED.load(Ordering::SeqCst)
                {
                    return;
                }
                TV_HOLD_FIRED.store(true, Ordering::SeqCst);
                let app_show = app.clone();
                let _ = app.run_on_main_thread(move || show(&app_show, true));
                // 持续按住：每 0.5s 前进一格，直到松手或代次作废。
                while TV_PRESSED.load(Ordering::SeqCst)
                    && TV_GENERATION.load(Ordering::SeqCst) == generation
                {
                    std::thread::sleep(Duration::from_millis(TV_ADVANCE_MS));
                    if !TV_PRESSED.load(Ordering::SeqCst)
                        || TV_GENERATION.load(Ordering::SeqCst) != generation
                    {
                        break;
                    }
                    // 页面尚未注册监听时投递会丢格；首帧意图已由 PENDING_SHOW 兜住。
                    if PAGE_READY.load(Ordering::SeqCst) {
                        let _ = app.emit_to(
                            LABEL,
                            ADVANCE_EVENT,
                            serde_json::json!({ "token": switcher_token(&app) }),
                        );
                    }
                }
            });
            false
        }
        "release" => {
            TV_PRESSED.store(false, Ordering::SeqCst);
            TV_GENERATION.fetch_add(1, Ordering::SeqCst);
            if TV_HOLD_FIRED.swap(false, Ordering::SeqCst) {
                // 长按松手：提交当前高亮（由浮层页面落地切站）。
                let _ = app.emit_to(LABEL, COMMIT_EVENT, ());
                false
            } else {
                true
            }
        }
        _ => false,
    }
}

/// macOS：无边框浮层必须显式 makeKeyAndOrderFront 才能拿到键盘。
#[cfg(target_os = "macos")]
fn focus_switcher<R: Runtime>(win: &tauri::WebviewWindow<R>) {
    // 真实窗口才做 objc 调用：MockRuntime 的 ns_window 是假指针，单测里必须短路。
    #[cfg(not(test))]
    {
        use objc::runtime::Object;
        use objc::{msg_send, sel, sel_impl};
        type Id = *mut Object;
        let Ok(ptr) = win.ns_window() else { return };
        let ns_window = ptr as Id;
        if ns_window.is_null() {
            return;
        }
        unsafe {
            let _: () = msg_send![ns_window, makeKeyAndOrderFront: std::ptr::null_mut::<Object>()];
        }
        crate::menu::make_webview_first_responder(win);
    }
    #[cfg(test)]
    let _ = win;
}

#[cfg(not(target_os = "macos"))]
fn focus_switcher<R: Runtime>(_win: &tauri::WebviewWindow<R>) {}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::test::{mock_builder, mock_context, noop_assets};

    /// TV 状态是全局的，测试串行执行避免相互串扰。
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn mock_app() -> AppHandle<tauri::test::MockRuntime> {
        mock_builder()
            .build(mock_context(noop_assets()))
            .unwrap()
            .handle()
            .clone()
    }

    #[test]
    fn short_tap_is_forwarded_to_the_page() {
        let _guard = SERIAL.lock().unwrap();
        let app = mock_app();
        assert!(!handle_tv_phase(&app, "press"));
        assert!(handle_tv_phase(&app, "release"));
    }

    #[test]
    fn long_press_is_consumed_by_the_shell() {
        let _guard = SERIAL.lock().unwrap();
        let app = mock_app();
        assert!(!handle_tv_phase(&app, "press"));
        std::thread::sleep(Duration::from_millis(TV_HOLD_MS + 200));
        assert!(!handle_tv_phase(&app, "release"));
    }

    #[test]
    fn tv_long_press_builds_the_switcher_on_cold_start() {
        let _guard = SERIAL.lock().unwrap();
        let app = mock_app();
        assert!(app.get_webview_window(LABEL).is_none());
        assert!(!handle_tv_phase(&app, "press"));
        std::thread::sleep(Duration::from_millis(TV_HOLD_MS + 200));
        assert!(
            app.get_webview_window(LABEL).is_some(),
            "冷启动后首次遥控长按必须自建浮层窗口"
        );
        assert!(!handle_tv_phase(&app, "release"));
    }

    #[test]
    fn menu_action_opens_the_app_owned_switcher() {
        let _guard = SERIAL.lock().unwrap();
        let app = mock_app();
        crate::menu::handle_menu_action(&app, "show_bookstore_switcher").unwrap();
        assert!(app.get_webview_window(LABEL).is_some());
    }

    #[test]
    fn switcher_is_an_app_owned_window_not_page_dom() {
        let _guard = SERIAL.lock().unwrap();
        let app = mock_app();
        assert!(app.get_webview_window(LABEL).is_none());
        toggle(&app);
        let win = app
            .get_webview_window(LABEL)
            .expect("浮层必须是应用自有的独立窗口");
        assert_eq!(win.label(), LABEL);
        assert!(win.url().unwrap().as_str().contains(PAGE));
        toggle(&app);
        assert!(app.get_webview_window(LABEL).is_some());
    }
}