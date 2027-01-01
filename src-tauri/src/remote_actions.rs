//! 跨平台壳层遥控动作：电源键（短按摸鱼 / 长按 1 秒退出）与语音键。
//!
//! 电源键与语音键属于应用级控制，直接由 Rust 壳层执行，避免：
//! - 窗口摸鱼隐藏后前端定时器被节流导致无法唤醒或长按退出；
//! - 本地书架、默认页与阅读页各写一份产生双触发或漏覆盖；
//! - 未受信任远程页面持有退出应用权限。

use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, Runtime};

/// 电源键长按退出应用的判定阈值（1 秒，避免短按摸鱼误触退出）。
pub const POWER_HOLD_QUIT_MS: u64 = 1000;
/// macOS 语音键短/长按分流阈值：短于此值翻转语音翻页开关，达到后启动 ATVV PTT。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const VOICE_TAP_THRESHOLD_MS: u64 = 300;

const TARGET: &str = "remote-hid";

/// 电源键状态（跨平台共用，防重入与断连误触发）。
static POWER_GENERATION: AtomicU64 = AtomicU64::new(0);
static POWER_PRESSED: AtomicBool = AtomicBool::new(false);
static POWER_LONG_FIRED: AtomicBool = AtomicBool::new(false);

/// 语音键状态。
static VOICE_PRESS_GENERATION: AtomicU64 = AtomicU64::new(0);
static VOICE_PRESS_PENDING: AtomicBool = AtomicBool::new(false);
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
static VOICE_PTT_STARTED: AtomicBool = AtomicBool::new(false);

/// 电源键状态机：短按摸鱼（松开生效），按住 1 秒关闭应用。
pub fn handle_power_phase<R: Runtime>(app: &AppHandle<R>, phase: &str) {
    let app_for_quit = app.clone();
    let app_for_stealth = app.clone();
    handle_power_phase_with(
        phase,
        Duration::from_millis(POWER_HOLD_QUIT_MS),
        move || {
            log::info!(target: TARGET, "电源键长按 1 秒：退出应用");
            // 退出前立即还原 macOS 电源键映射（RunEvent::Exit 中仍会幂等兜底一次）。
            crate::power_key_guard::restore();
            let exit_app = app_for_quit.clone();
            let _ = app_for_quit.run_on_main_thread(move || {
                exit_app.exit(0);
            });
        },
        move || {
            log::info!(target: TARGET, "电源键短按：切换摸鱼隐身");
            let stealth_app = app_for_stealth.clone();
            let _ = app_for_stealth.run_on_main_thread(move || {
                crate::commands::toggle_stealth(stealth_app);
            });
        },
    );
}

/// 可测试的电源键长短按分流内核。
fn handle_power_phase_with<Q, S>(phase: &str, hold_duration: Duration, on_quit: Q, on_stealth: S)
where
    Q: FnOnce() + Send + 'static,
    S: FnOnce(),
{
    match phase {
        "press" => {
            if POWER_PRESSED.swap(true, Ordering::SeqCst) {
                return;
            }
            let generation = POWER_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
            POWER_LONG_FIRED.store(false, Ordering::SeqCst);
            std::thread::spawn(move || {
                std::thread::sleep(hold_duration);
                if POWER_GENERATION.load(Ordering::SeqCst) != generation
                    || !POWER_PRESSED.load(Ordering::SeqCst)
                {
                    return;
                }
                POWER_LONG_FIRED.store(true, Ordering::SeqCst);
                POWER_PRESSED.store(false, Ordering::SeqCst);
                on_quit();
            });
        }
        "release" => {
            if !POWER_PRESSED.swap(false, Ordering::SeqCst) {
                // 长按已触发退出，或孤立 release：清标志后直接忽略。
                POWER_LONG_FIRED.store(false, Ordering::SeqCst);
                return;
            }
            POWER_GENERATION.fetch_add(1, Ordering::SeqCst);
            if POWER_LONG_FIRED.swap(false, Ordering::SeqCst) {
                return;
            }
            on_stealth();
        }
        _ => {}
    }
}

/// 遥控器断开时取消未完成的电源键长按计时，防断连后误退出应用。
pub fn cancel_pending_power_press() {
    POWER_GENERATION.fetch_add(1, Ordering::SeqCst);
    POWER_PRESSED.store(false, Ordering::SeqCst);
    POWER_LONG_FIRED.store(false, Ordering::SeqCst);
}

/// 语音键分流：
/// - macOS：短按（< 300ms）翻转语音翻页开关，长按启动遥控器 ATVV PTT；
/// - Windows：短按松开直接翻转本机麦克风语音翻页开关（不做 Windows ATVV）。
pub fn handle_voice_phase<R: Runtime>(app: &AppHandle<R>, phase: &str) {
    #[cfg(target_os = "macos")]
    {
        if phase == "press" {
            // 按键边沿即尝试恢复 ATVV 链路（未就绪时清退避/暂停重连）：
            // 睡眠唤醒或久置断链后，按键本身也能把语音链路拉回来。
            crate::remote_voice::on_voice_key_pressed();
            let generation = VOICE_PRESS_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
            VOICE_PRESS_PENDING.store(true, Ordering::SeqCst);
            VOICE_PTT_STARTED.store(false, Ordering::SeqCst);
            let app = app.clone();
            std::thread::spawn(move || {
                // 前 300ms 是按键爆破音；短按在这里被松开事件取消，不会启动识别。
                std::thread::sleep(Duration::from_millis(VOICE_TAP_THRESHOLD_MS));
                if VOICE_PRESS_GENERATION.load(Ordering::SeqCst) != generation {
                    return;
                }
                VOICE_PTT_STARTED.store(true, Ordering::SeqCst);
                crate::voice_turner::remote_voice_key_pressed(&app);
            });
            return;
        }
        if phase != "release" || !VOICE_PRESS_PENDING.swap(false, Ordering::SeqCst) {
            return;
        }
        VOICE_PRESS_GENERATION.fetch_add(1, Ordering::SeqCst);
        if VOICE_PTT_STARTED.swap(false, Ordering::SeqCst) {
            return;
        }
        let app = app.clone();
        std::thread::spawn(move || toggle_voice_page_turn(&app));
    }

    #[cfg(not(target_os = "macos"))]
    {
        if phase == "press" {
            VOICE_PRESS_GENERATION.fetch_add(1, Ordering::SeqCst);
            VOICE_PRESS_PENDING.store(true, Ordering::SeqCst);
            return;
        }
        if phase != "release" || !VOICE_PRESS_PENDING.swap(false, Ordering::SeqCst) {
            return;
        }
        let app = app.clone();
        std::thread::spawn(move || toggle_voice_page_turn(&app));
    }
}

/// 遥控器断开时取消挂起的语音键状态。
pub fn cancel_pending_voice_press() {
    VOICE_PRESS_GENERATION.fetch_add(1, Ordering::SeqCst);
    VOICE_PRESS_PENDING.store(false, Ordering::SeqCst);
    #[cfg(target_os = "macos")]
    VOICE_PTT_STARTED.store(false, Ordering::SeqCst);
}

/// 翻转全局「语音翻页」开关并在主窗口弹出 Toast。
pub fn toggle_voice_page_turn<R: Runtime>(app: &AppHandle<R>) {
    let Ok(settings) = crate::settings::read_settings(app) else {
        return;
    };
    let current = settings
        .pointer("/global/voicePageTurn")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let next = !current;
    if crate::settings::update_setting(app, "global.voicePageTurn", Value::Bool(next)).is_err() {
        return;
    }
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.emit(
            "show-toast",
            if next {
                "🗣️ 语音打开"
            } else {
                "🙊 语音关闭"
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// 状态为进程级静态，单测串行执行避免互相干扰。
    static SERIAL: Mutex<()> = Mutex::new(());

    #[test]
    fn power_short_press_triggers_stealth_only() {
        let _guard = SERIAL.lock().unwrap();
        cancel_pending_power_press();
        let quit_count = Arc::new(AtomicU64::new(0));
        let stealth_count = Arc::new(AtomicU64::new(0));

        let q = Arc::clone(&quit_count);
        let s = Arc::clone(&stealth_count);
        handle_power_phase_with(
            "press",
            Duration::from_millis(80),
            move || {
                q.fetch_add(1, Ordering::SeqCst);
            },
            move || {
                s.fetch_add(1, Ordering::SeqCst);
            },
        );
        std::thread::sleep(Duration::from_millis(20));
        let s2 = Arc::clone(&stealth_count);
        handle_power_phase_with(
            "release",
            Duration::from_millis(80),
            || {},
            move || {
                s2.fetch_add(1, Ordering::SeqCst);
            },
        );
        std::thread::sleep(Duration::from_millis(100));

        assert_eq!(stealth_count.load(Ordering::SeqCst), 1);
        assert_eq!(quit_count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn power_long_press_triggers_quit_and_release_does_not_stealth() {
        let _guard = SERIAL.lock().unwrap();
        cancel_pending_power_press();
        let quit_count = Arc::new(AtomicU64::new(0));
        let stealth_count = Arc::new(AtomicU64::new(0));

        let q = Arc::clone(&quit_count);
        handle_power_phase_with(
            "press",
            Duration::from_millis(50),
            move || {
                q.fetch_add(1, Ordering::SeqCst);
            },
            || {},
        );
        std::thread::sleep(Duration::from_millis(100));
        let s = Arc::clone(&stealth_count);
        handle_power_phase_with(
            "release",
            Duration::from_millis(50),
            || {},
            move || {
                s.fetch_add(1, Ordering::SeqCst);
            },
        );

        assert_eq!(quit_count.load(Ordering::SeqCst), 1);
        assert_eq!(stealth_count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn cancel_prevents_power_long_press_quit_on_disconnect() {
        let _guard = SERIAL.lock().unwrap();
        cancel_pending_power_press();
        let quit_count = Arc::new(AtomicU64::new(0));

        let q = Arc::clone(&quit_count);
        handle_power_phase_with(
            "press",
            Duration::from_millis(60),
            move || {
                q.fetch_add(1, Ordering::SeqCst);
            },
            || {},
        );
        cancel_pending_power_press();
        std::thread::sleep(Duration::from_millis(100));

        assert_eq!(quit_count.load(Ordering::SeqCst), 0);
    }
}
