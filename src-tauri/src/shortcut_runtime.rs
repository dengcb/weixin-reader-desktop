//! 快捷键变更的运行时副作用：菜单重建与摸鱼键全局热键重注册（幂等）。
//! 必须用全局热键，因为窗口 hide() 后不接收键盘事件，窗口内 keydown 监听失效。
//! 被其他程序占用时不得阻断启动（issue #24：Windows 上 Ctrl+` 被占用 →
//! AlreadyRegistered → setup panic → 启动闪退）：降级为停用后台热键并记日志，
//! 应用内菜单「快速隐藏」仍可用。
use std::sync::Mutex;
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

pub struct StealthHotkeyState(pub Mutex<Shortcut>);

fn stealth_shortcut(document: &serde_json::Value) -> Shortcut {
    // macOS = Cmd+后缀，Windows/Linux = Ctrl+后缀
    #[cfg(target_os = "macos")]
    let mod_key = Modifiers::SUPER;
    #[cfg(not(target_os = "macos"))]
    let mod_key = Modifiers::CONTROL;
    Shortcut::new(Some(mod_key), crate::shortcut_catalog::stealth_code(document))
}

/// 启动时接管全局热键插件：handler 比对状态中的当前键，改键后旧键不再触发。
pub fn init<R: Runtime>(app: &AppHandle<R>) {
    let document =
        crate::settings::read_settings(app).unwrap_or_else(|_| crate::settings::default_settings());
    let shortcut = stealth_shortcut(&document);
    app.manage(StealthHotkeyState(Mutex::new(shortcut)));
    let handle = app.clone();
    let plugin = tauri_plugin_global_shortcut::Builder::new()
        .with_handler(move |app, pressed, event| {
            if event.state() != ShortcutState::Pressed {
                return;
            }
            let current = app
                .try_state::<StealthHotkeyState>()
                .and_then(|state| state.0.lock().ok().map(|guard| guard.clone()));
            if current.as_ref() == Some(pressed) {
                crate::commands::toggle_stealth(handle.clone());
            }
        })
        .build();
    if let Err(error) = app.plugin(plugin) {
        log::warn!(
            "[Init] 全局快捷键插件初始化失败，摸鱼键已停用（应用内菜单「快速隐藏」仍可用）：{error}"
        );
        return;
    }
    if let Err(error) = app.global_shortcut().register(shortcut) {
        log::warn!(
            "[Init] 摸鱼键热键已被其他程序占用，后台唤出已停用（应用内菜单「快速隐藏」仍可用）：{error}"
        );
    }
}

/// 设置写入后调用：effective 键位变化才重建菜单并重注册热键，无关写入直接短路。
pub fn sync<R: Runtime>(
    app: &AppHandle<R>,
    previous: &serde_json::Value,
    current: &serde_json::Value,
) {
    if crate::shortcut_catalog::effective_map(previous)
        == crate::shortcut_catalog::effective_map(current)
    {
        return;
    }
    if let Err(error) = crate::menu::rebuild_full_menu(app) {
        log::warn!("[Settings] 快捷键变更后菜单重建失败：{error}");
    }
    let Some(state) = app.try_state::<StealthHotkeyState>() else {
        return;
    };
    let target = stealth_shortcut(current);
    let previous_shortcut = match state.0.lock() {
        Ok(mut guard) => {
            let old = guard.clone();
            *guard = target;
            old
        }
        Err(_) => return,
    };
    if previous_shortcut == target {
        return;
    }
    // 插件初始化失败时没有 GlobalShortcut 状态：跳过注册，菜单内快捷键仍可用。
    let Some(global) = app.try_state::<tauri_plugin_global_shortcut::GlobalShortcut<R>>() else {
        return;
    };
    let _ = global.unregister(previous_shortcut);
    if let Err(error) = global.register(target) {
        log::warn!(
            "[Settings] 摸鱼键热键注册失败，后台唤出已停用（应用内菜单「快速隐藏」仍可用）：{error}"
        );
    }
}