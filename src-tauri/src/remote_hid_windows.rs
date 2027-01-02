//! Windows Raw Input + 前台轻量低级键盘钩子识别层（零提权）。
//!
//! 机制边界（均经真机取证确认）：
//! - **BLE 路径匹配**：Windows BLE HID over GATT（HOGP）设备路径形如
//!   `\\?\hid#{00001812-...}_dev_vid&012717_pid&32b8_rev&00a4_<addr>#...`，
//!   与经典 USB/HID 的 `VID_2717&PID_32B8` 分隔符及前缀不同，两者都必须匹配。
//! - **驱动硬件边界**：RC003 固件把返回 0xF1 / 音量± 0x80/0x81 声明在键盘页
//!   report 1，但 Windows `kbdhid` 驱动缺少这三个 usage 的 VK 映射，在翻译阶段
//!   直接丢弃（系统层面零事件）。本项目不做提权注入或驱动安装，维持此边界。
//! - **零提权 Raw Input（键盘 0x01/0x06 + 消费页 0x0C/0x01）**：
//!   - 键盘通道按 `hDevice` 归因补通：主页（`0x24`）、菜单（`0x5D`）、
//!     TV（`VK_OEM_3`）、语音（`F5` 兜底）、标准媒体音量键（`0xAF/0xAE`）以及
//!     RC001 老固件厂商键族（`VK 0xFF` + 扫描码：返回/音量±/电源）。
//!   - 消费页通道接收支持 Consumer Control TLC 的型号原始 HID 报告。
//!   - 同一次物理按压可能经键盘/消费页（及电源/语音的 LL 钩子）镜像到达，
//!     派发前经 `dedup_cross_channel` 做 40ms 跨通道镜像去重，防一次按键双触发。
//!   - 方向（`0x25–0x28`）与 OK（`0x0D`）继续由 WebView 键盘路径承接。
//! - **前景轻量 `WH_KEYBOARD_LL`（零提权、纯原子微秒裁决）**：
//!   - 仅当小米遥控器在位且主窗口聚焦（`VK_SLEEP` 额外允许摸鱼隐藏态以便唤醒）
//!     时生效，离开应用或断开遥控器 100% 透传；
//!   - 拦截 `VK_SLEEP (0x5F)`：吞掉防电脑休眠，转交壳层实现短按摸鱼 / 长按 1 秒退出；
//!   - 拦截 `VK_F5 (0x74)`：吞掉防 WebView2 刷新，转交壳层实现语音键短按切换语音翻页；
//!   - 严格遵守防粘键配对（DOWN 全吞才吞 UP，任一 DOWN 泄漏则 UP 必放行），
//!     且跳过全部 `LLKHF_INJECTED` 事件，绝不干扰模拟按键或输入法。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg_attr(not(target_os = "windows"), allow(unused_imports))]
use tauri::{AppHandle, Wry};

/// 主窗口消费的事件名，与 macOS `remote_hid.rs` 对齐。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub const BUTTON_EVENT: &str = "remote-hid-button";
/// 日志 target 与 macOS 侧一致，便于统一检索。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const TARGET: &str = "remote-hid";

/// 轻量钩子关注的虚拟键码。
pub(crate) const VK_SLEEP: u32 = 0x5F;
pub(crate) const VK_F5: u32 = 0x74;

/// 防粘键配对状态：无按住 / 本次按下沿全部被吞 / 任一按下沿已泄漏进系统。
pub(crate) const PAIRING_NONE: u8 = 0;
pub(crate) const PAIRING_SWALLOWED_ALL: u8 = 1;
pub(crate) const PAIRING_LEAKED: u8 = 2;

/// 主窗口当前是否聚焦（由 `lib.rs` 焦点事件同步，驱动前景轻量钩子门禁）。
static MAIN_WINDOW_FOCUSED: AtomicBool = AtomicBool::new(false);

/// 同步主窗口焦点状态（跨平台可调用，非 Windows 仅更新原子状态）。
pub fn set_main_window_focused(focused: bool) {
    MAIN_WINDOW_FOCUSED.store(focused, Ordering::SeqCst);
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn is_main_window_focused() -> bool {
    MAIN_WINDOW_FOCUSED.load(Ordering::SeqCst)
}

// ---- 纯逻辑：设备路径匹配、VK/HID 解析、边沿状态机、LL 钩子裁决（跨平台可单测） ----

/// 判定 Windows Raw Input 设备路径是否属于小米蓝牙遥控器（VID 0x2717 / PID 0x32B8）。
/// 同时兼容经典 HID（`vid_2717` / `pid_32b8`）与 BLE HOGP（`dev_vid&012717` 或
/// `dev_vid&002717` + `pid&32b8`）。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn device_path_matches_xiaomi_remote(path: &str) -> bool {
    let lower = path.trim().to_ascii_lowercase();
    let classic = lower.contains("vid_2717") && lower.contains("pid_32b8");
    let ble = (lower.contains("dev_vid&002717") || lower.contains("dev_vid&012717"))
        && lower.contains("pid&32b8");
    classic || ble
}

/// `RAWKEYBOARD` 的 VK / 扫描码 → 稳定按键名。
///
/// - 方向（`0x25–0x28`）/ OK（`0x0D`）继续由 WebView 键盘路径处理，返回 `None`；
/// - `VK_SLEEP (0x5F)` 不走 Raw Input（仅当轻量 LL 钩子拦截成功时由钩子侧直接派发
///   `"power"`，避免钩子未生效时按下既休眠又触发应用动作）；
/// - 主页（`0x24`）与菜单（`0x5D`）补通到 `remote-hid-button`，与前端长短按分流对齐。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn button_for_keyboard(virtual_key: u16, make_code: u16) -> Option<&'static str> {
    // RC001 系固件的厂商键族：VK 0xFF 携带真实键义在扫描码里，物理键盘不会产生 0xFF。
    if virtual_key == 0xFF {
        return match make_code {
            0x5E => Some("power"),
            0x6A => Some("back"),
            0x30 => Some("volume_up"),
            0x2E => Some("volume_down"),
            _ => None,
        };
    }
    match virtual_key {
        0x24 => Some("home"),        // VK_HOME（短按显隐导航栏 / 长按回默认页或书架）
        0x5D => Some("menu"),        // VK_APPS（短按工具栏或收目录 / 长按开目录）
        0xC0 => Some("tv"),          // VK_OEM_3（` 键：短按切下一站 / 长按书城浮层）
        0x74 => Some("voice"),       // F5（语音键短按兜底，正常由前景钩子先吞掉）
        0xAF => Some("volume_up"),   // VK_VOLUME_UP 媒体键
        0xAE => Some("volume_down"), // VK_VOLUME_DOWN 媒体键
        // 0x25-0x28 方向 / 0x0D OK：DOM 键盘路径承接；
        // 0x5F VK_SLEEP：仅在前台钩子吞键后由钩子派发；0xAD 静音：无绑定动作。
        _ => None,
    }
}

/// 按键边沿状态机：自动重复的连续 keyDown 只出一次按下，松开出一次松开。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn edge_phase(
    active: &mut HashMap<&'static str, bool>,
    button: &'static str,
    is_release: bool,
) -> Option<&'static str> {
    let was = *active.get(button).unwrap_or(&false);
    let now = !is_release;
    if was == now {
        return None;
    }
    active.insert(button, now);
    Some(if is_release { "release" } else { "press" })
}

/// 解析 `RAWHID` 数据区（`dwSizeHid(4) + dwCount(4) + bRawData`）为单条原始报告切片列表。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn parse_raw_hid_body(body: &[u8]) -> Option<Vec<&[u8]>> {
    if body.len() < 8 {
        return None;
    }
    let size = u32::from_le_bytes([body[0], body[1], body[2], body[3]]) as usize;
    let count = u32::from_le_bytes([body[4], body[5], body[6], body[7]]) as usize;
    if size == 0 || count == 0 {
        return None;
    }
    let total = size.checked_mul(count)?;
    let expected = 8usize.checked_add(total)?;
    if body.len() < expected {
        return None;
    }
    Some(body[8..expected].chunks_exact(size).collect())
}

/// 将单条 Consumer Control / 紧凑 HID 报告解析为语义按键集合（仅覆盖增补键，不重复方向/OK）。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn buttons_for_hid_report(report: &[u8]) -> Option<HashSet<&'static str>> {
    let usages: Vec<u16> = match report.len() {
        // 小米遥控器紧凑键盘/厂商报告：9 字节 `01 00 00 <u16×3>`
        9 if report[..3] == [0x01, 0x00, 0x00] => report[3..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .filter(|&u| u != 0)
            .collect(),
        // 7 字节 `01 <u16×3>` 或 6 字节 `<u16×3>`
        7 if report[0] == 0x01 => report[1..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .filter(|&u| u != 0)
            .collect(),
        6 => report
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .filter(|&u| u != 0)
            .collect(),
        // 标准 Consumer Control 报告：`[report_id, lo, hi]` 或 `[lo, hi]`
        3 => {
            let usage = u16::from_le_bytes([report[1], report[2]]);
            if usage == 0 {
                Vec::new()
            } else {
                vec![usage]
            }
        }
        2 => {
            let usage = u16::from_le_bytes([report[0], report[1]]);
            if usage == 0 {
                Vec::new()
            } else {
                vec![usage]
            }
        }
        _ => return None,
    };

    let mut buttons = HashSet::new();
    for usage in usages {
        if let Some(name) = hid_usage_to_button(usage) {
            buttons.insert(name);
        }
    }
    Some(buttons)
}

fn hid_usage_to_button(usage: u16) -> Option<&'static str> {
    Some(match usage {
        // 键盘页增补键（紧凑报告）
        0x0035 => "tv",
        0x003E => "voice",
        0x004A => "home",
        0x0065 => "menu",
        0x0066 => "power",
        0x0080 => "volume_up",
        0x0081 => "volume_down",
        0x00F1 => "back",
        // Consumer Control 页标准 usage
        0x00E9 => "volume_up",   // Volume Increment
        0x00EA => "volume_down", // Volume Decrement
        0x0223 => "back",        // AC Home / Back 变体
        0x0224 => "back",        // AC Back
        _ => return None,
    })
}

/// 计算消费页 HID 报告前后按键集合的边沿（先 release 后 press）。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn hid_button_transitions(
    prev: &HashSet<&'static str>,
    next: &HashSet<&'static str>,
) -> Vec<(&'static str, &'static str)> {
    let mut events = Vec::new();
    let mut released: Vec<&'static str> = prev.difference(next).copied().collect();
    released.sort_unstable();
    for button in released {
        events.push((button, "release"));
    }
    let mut pressed: Vec<&'static str> = next.difference(prev).copied().collect();
    pressed.sort_unstable();
    for button in pressed {
        events.push((button, "press"));
    }
    events
}

/// Raw Input / 低级钩子的按键来源通道。同一次物理按压可能经键盘通道与
/// HID 通道（以及电源/语音的 LL 钩子）镜像到达，需跨通道去重。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) enum HidSource {
    Keyboard,
    Hid,
    Hook,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
impl HidSource {
    fn bit(self) -> u8 {
        match self {
            Self::Keyboard => 1,
            Self::Hid => 2,
            Self::Hook => 4,
        }
    }
}

/// 跨通道镜像去重窗口：同一物理按压在键盘/HID/钩子间的到达时间差极小
/// （参考 remote-mic Windows 真机结论，40ms 内成对出现）。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const CROSS_CHANNEL_WINDOW_MS: u64 = 40;

/// 单按键的一次「物理按压对」：首个到达的通道为主，窗口内其余通道的
/// 按下沿视为镜像被吞，其配对松开也一并吞掉。
#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) struct MirrorPair {
    primary: HidSource,
    primary_at_ms: u64,
    primary_released: bool,
    /// 已吞掉按下沿的镜像通道位掩码。
    mirror_pressed: u8,
    /// 已吞掉松开沿的镜像通道位掩码。
    mirror_released: u8,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn new_mirror_pair(source: HidSource, now_ms: u64) -> MirrorPair {
    MirrorPair {
        primary: source,
        primary_at_ms: now_ms,
        primary_released: false,
        mirror_pressed: 0,
        mirror_released: 0,
    }
}

/// 跨通道镜像去重纯裁决（零 IO、跨平台可单测）。返回 `true` 表示应派发。
///
/// 规则：
/// - 窗口内（≤40ms）同一按键来自其它通道的按下沿视为镜像吞掉（含第三通道），
///   只有首个按下沿派发；同通道在松开之后的新按下沿开启新对（保留快速连按），
///   窗口外的按下沿 likewise 开启新对。
/// - 主通道松开照常派发；已吞按下的镜像通道松开一并吞掉。
/// - 按压对在主与全部镜像松开到齐、且已超出窗口后才清除，以便吸收快速轻点
///   时迟到的镜像沿；设备移除时由 `reset_active_states` 统一清空。
/// - 未记录过按下沿的来源，其松开照常派发，避免丢失合法松开。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn dedup_cross_channel(
    pairs: &mut HashMap<&'static str, MirrorPair>,
    button: &'static str,
    phase: &str,
    source: HidSource,
    now_ms: u64,
) -> bool {
    if phase == "press" {
        if let Some(pair) = pairs.get(&button).copied() {
            if now_ms.saturating_sub(pair.primary_at_ms) <= CROSS_CHANNEL_WINDOW_MS {
                if source == pair.primary && pair.primary_released {
                    pairs.insert(button, new_mirror_pair(source, now_ms));
                    return true;
                }
                let mut updated = pair;
                if source != pair.primary {
                    updated.mirror_pressed |= source.bit();
                }
                pairs.insert(button, updated);
                return false;
            }
        }
        pairs.insert(button, new_mirror_pair(source, now_ms));
        return true;
    }

    match pairs.get(&button).copied() {
        Some(mut pair) => {
            if pair.mirror_pressed & source.bit() != 0 {
                pair.mirror_released |= source.bit();
                settle_mirror_pair(pairs, button, pair, now_ms);
                return false;
            }
            if source == pair.primary {
                pair.primary_released = true;
                settle_mirror_pair(pairs, button, pair, now_ms);
                return true;
            }
            true
        }
        None => true,
    }
}

/// 松开到齐且超出窗口后清除按压对；否则保留以吸收迟到的镜像沿。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn settle_mirror_pair(
    pairs: &mut HashMap<&'static str, MirrorPair>,
    button: &'static str,
    pair: MirrorPair,
    now_ms: u64,
) {
    let done = pair.primary_released
        && (pair.mirror_released & pair.mirror_pressed) == pair.mirror_pressed;
    if done && now_ms.saturating_sub(pair.primary_at_ms) > CROSS_CHANNEL_WINDOW_MS {
        pairs.remove(&button);
    } else {
        pairs.insert(button, pair);
    }
}

/// 前台轻量 `WH_KEYBOARD_LL` 钩子的单事件纯裁决结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LlHookDecision {
    /// 是否吞掉本次系统按键事件（返回 `LRESULT(1)`）。
    pub swallow: bool,
    /// 若需驱动应用语义动作，对应的按键名与相位（`"press"` / `"release"`）。
    pub button: Option<&'static str>,
    pub phase: Option<&'static str>,
    /// 更新后的防粘键配对状态。
    pub next_pairing: u8,
}

/// 轻量前台低级键盘钩子纯裁决（零 IO、零锁、跨平台可单测）。
///
/// 规则：
/// 1. 任何带 `LLKHF_INJECTED` 标记的事件直接透传；
/// 2. 只处理 `VK_SLEEP`（`(main_focused || stealth_active) && remote_present`）
///    与 `VK_F5`（`main_focused && remote_present`），其余按键一律透传；
/// 3. 严格防粘键：只有本次按住的所有 DOWN 沿均被吞下（`PAIRING_SWALLOWED_ALL`），
///    松开时才吞 UP 并派发 `"release"`；任一 DOWN 沿泄漏则 UP 必放行。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn decide_ll_hook(
    vk_code: u32,
    is_key_up: bool,
    injected: bool,
    main_focused: bool,
    stealth_active: bool,
    remote_present: bool,
    pairing: u8,
) -> LlHookDecision {
    if injected {
        return LlHookDecision {
            swallow: false,
            button: None,
            phase: None,
            next_pairing: pairing,
        };
    }

    let (button, should_intercept) = match vk_code {
        VK_SLEEP => ("power", remote_present && (main_focused || stealth_active)),
        VK_F5 => ("voice", remote_present && main_focused),
        _ => {
            return LlHookDecision {
                swallow: false,
                button: None,
                phase: None,
                next_pairing: pairing,
            }
        }
    };

    if is_key_up {
        if pairing == PAIRING_SWALLOWED_ALL {
            return LlHookDecision {
                swallow: true,
                button: Some(button),
                phase: Some("release"),
                next_pairing: PAIRING_NONE,
            };
        }
        return LlHookDecision {
            swallow: false,
            button: None,
            phase: None,
            next_pairing: PAIRING_NONE,
        };
    }

    // DOWN 沿（含按住自动重复）：一旦此前已泄漏，后续整轮维持 LEAKED 避免粘键。
    if pairing == PAIRING_LEAKED {
        return LlHookDecision {
            swallow: false,
            button: None,
            phase: None,
            next_pairing: PAIRING_LEAKED,
        };
    }
    if !should_intercept {
        return LlHookDecision {
            swallow: false,
            button: None,
            phase: None,
            next_pairing: PAIRING_LEAKED,
        };
    }
    let first_press = pairing == PAIRING_NONE;
    LlHookDecision {
        swallow: true,
        button: first_press.then_some(button),
        phase: first_press.then_some("press"),
        next_pairing: PAIRING_SWALLOWED_ALL,
    }
}

// ---- Win32 实现 ----

#[cfg(target_os = "windows")]
mod win {
    use super::{
        button_for_keyboard, buttons_for_hid_report, decide_ll_hook, dedup_cross_channel,
        device_path_matches_xiaomi_remote, edge_phase, hid_button_transitions,
        is_main_window_focused, parse_raw_hid_body, HidSource, MirrorPair, BUTTON_EVENT,
        PAIRING_NONE, TARGET, VK_F5, VK_SLEEP,
    };
    use serde_json::json;
    use std::collections::{HashMap, HashSet};
    use std::mem::size_of;
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::thread;
    use tauri::{AppHandle, Emitter, Manager, Wry};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::{
        GetRawInputData, GetRawInputDeviceInfoW, GetRawInputDeviceList, RegisterRawInputDevices,
        HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTDEVICELIST, RAWINPUTHEADER, RIDEV_DEVNOTIFY,
        RIDEV_INPUTSINK, RIDI_DEVICENAME, RID_INPUT, RIM_TYPEHID, RIM_TYPEKEYBOARD,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer,
        PostMessageW, PostQuitMessage, RegisterClassW, SetTimer, SetWindowsHookExW,
        TranslateMessage, UnhookWindowsHookEx, HHOOK, HWND_MESSAGE, KBDLLHOOKSTRUCT,
        LLKHF_INJECTED, MSG, WH_KEYBOARD_LL, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_DESTROY,
        WM_INPUT, WM_INPUT_DEVICE_CHANGE, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
        WM_TIMER, WNDCLASSW,
    };

    /// `WM_INPUT_DEVICE_CHANGE` 的 wParam（windows crate 未导出）。
    const GIDC_ARRIVAL: usize = 1;
    const GIDC_REMOVAL: usize = 2;
    /// `RAWKEYBOARD.Flags` 的断开位（Win32 文档值）。
    const RI_KEY_BREAK: u16 = 0x0001;
    /// 遥控器在位定时审计周期（10 秒，弥补休眠唤醒后漏发设备移除通知的场景）。
    const AUDIT_TIMER_ID: usize = 0x4154;
    const AUDIT_TIMER_MS: u32 = 10_000;

    struct WinContext {
        app: AppHandle<Wry>,
        /// `hDevice` → 是否目标遥控器（设备路径查询结果缓存）。
        attribution: Mutex<HashMap<isize, bool>>,
        /// 键盘通道按键边沿状态（自动重复去重）。
        active_keyboard: Mutex<HashMap<&'static str, bool>>,
        /// 消费页 HID 通道当前按下的按键集合。
        active_hid: Mutex<HashSet<&'static str>>,
        /// 跨通道（键盘/HID/LL 钩子）镜像去重状态。
        dedup: Mutex<HashMap<&'static str, MirrorPair>>,
    }

    static STARTED: AtomicBool = AtomicBool::new(false);
    static CONTEXT: OnceLock<Box<WinContext>> = OnceLock::new();
    /// 消息窗口句柄（供 `stop()` 投递 `WM_CLOSE` 优雅退出）。
    static MESSAGE_HWND: AtomicIsize = AtomicIsize::new(0);
    /// 当前系统中是否存在在位的小米蓝牙遥控器（驱动前景轻量钩子门禁）。
    static REMOTE_PRESENT: AtomicBool = AtomicBool::new(false);
    /// 轻量低级键盘钩子的防粘键配对状态（独立按 VK 维护）。
    static SLEEP_PAIRING: AtomicU8 = AtomicU8::new(PAIRING_NONE);
    static F5_PAIRING: AtomicU8 = AtomicU8::new(PAIRING_NONE);

    /// 启动监听（幂等）：专用线程承载 message-only 窗口、Raw Input 与前台轻量钩子。
    pub fn start(app: &AppHandle<Wry>) {
        if STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = CONTEXT.set(Box::new(WinContext {
            app: app.clone(),
            attribution: Mutex::new(HashMap::new()),
            active_keyboard: Mutex::new(HashMap::new()),
            active_hid: Mutex::new(HashSet::new()),
            dedup: Mutex::new(HashMap::new()),
        }));
        thread::Builder::new()
            .name("remote-hid-raw-input".into())
            .spawn(move || {
                if let Err(error) = run_message_loop() {
                    log::warn!(target: TARGET, "Raw Input 监听启动失败：{error}");
                } else {
                    log::info!(target: TARGET, "Raw Input 监听已停止");
                }
            })
            .ok();
    }

    /// 退出应用时停止消息泵并卸载低级键盘钩子。
    pub fn stop() {
        let raw_hwnd = MESSAGE_HWND.swap(0, Ordering::SeqCst);
        if raw_hwnd != 0 {
            let hwnd = HWND(raw_hwnd as *mut core::ffi::c_void);
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        crate::remote_actions::cancel_pending_power_press();
        crate::remote_actions::cancel_pending_voice_press();
    }

    fn run_message_loop() -> Result<(), String> {
        unsafe {
            let module = GetModuleHandleW(None).map_err(|e| e.to_string())?;
            let instance = HINSTANCE(module.0);
            let class_name: PCWSTR = w!("AtReaderRemoteHidSink");
            let class = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: instance,
                lpszClassName: class_name,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err("RegisterClassW 失败".to_string());
            }
            // message-only 窗口：不参与可见 UI，仅接收投递到线程的消息。
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                w!("AtReaderRemoteHidSink"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance),
                None,
            )
            .map_err(|e| format!("CreateWindowExW 失败：{e}"))?;
            MESSAGE_HWND.store(hwnd.0 as isize, Ordering::SeqCst);

            let devices = [
                // 键盘 TLC：RIDEV_INPUTSINK 允许无焦点接收，DEVNOTIFY 拿插拔事件。
                RAWINPUTDEVICE {
                    usUsagePage: 0x01,
                    usUsage: 0x06,
                    dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
                    hwndTarget: hwnd,
                },
                // Consumer Control TLC：兼容上报消费页原始报告的遥控器固件。
                RAWINPUTDEVICE {
                    usUsagePage: 0x0C,
                    usUsage: 0x01,
                    dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
                    hwndTarget: hwnd,
                },
            ];
            RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32)
                .map_err(|e| format!("RegisterRawInputDevices 失败：{e}"))?;

            // 初始枚举更新遥控器在位状态。
            refresh_remote_presence("startup");
            let _ = SetTimer(Some(hwnd), AUDIT_TIMER_ID, AUDIT_TIMER_MS, None);

            // 安装前台轻量 WH_KEYBOARD_LL 钩子（失败不阻断 Raw Input）。
            let hook: Option<HHOOK> =
                match SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), Some(instance), 0)
                {
                    Ok(h) => {
                        log::info!(
                            target: TARGET,
                            "前景轻量低级键盘钩子已安装（遥控在线且聚焦时拦截电源/F5）"
                        );
                        Some(h)
                    }
                    Err(error) => {
                        log::warn!(target: TARGET, "前景轻量低级键盘钩子安装失败（降级为纯 Raw Input）：{error}");
                        None
                    }
                };

            log::info!(target: TARGET, "Raw Input 监听已打开（键盘 + 消费页通道）");

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = KillTimer(Some(hwnd), AUDIT_TIMER_ID);
            if let Some(h) = hook {
                let _ = UnhookWindowsHookEx(h);
            }
            MESSAGE_HWND.store(0, Ordering::SeqCst);
            Ok(())
        }
    }

    unsafe extern "system" fn ll_keyboard_proc(
        code: i32,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        if code >= 0 && l_param.0 != 0 {
            let msg = w_param.0 as u32;
            let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
            if is_down || is_up {
                let info = &*(l_param.0 as *const KBDLLHOOKSTRUCT);
                let vk = info.vkCode;
                if vk == VK_SLEEP || vk == VK_F5 {
                    let injected = (info.flags.0 & LLKHF_INJECTED.0) != 0;
                    let slot = if vk == VK_SLEEP {
                        &SLEEP_PAIRING
                    } else {
                        &F5_PAIRING
                    };
                    let pairing = slot.load(Ordering::SeqCst);
                    let decision = decide_ll_hook(
                        vk,
                        is_up,
                        injected,
                        is_main_window_focused(),
                        crate::commands::is_stealth_active(),
                        REMOTE_PRESENT.load(Ordering::SeqCst),
                        pairing,
                    );
                    slot.store(decision.next_pairing, Ordering::SeqCst);
                    if let (Some(button), Some(phase)) = (decision.button, decision.phase) {
                        if let Some(ctx) = CONTEXT.get() {
                            dispatch_gated(ctx, button, phase, HidSource::Hook);
                        }
                    }
                    if decision.swallow {
                        return LRESULT(1);
                    }
                }
            }
        }
        CallNextHookEx(None, code, w_param, l_param)
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_INPUT => {
                handle_raw_input(l_param);
                DefWindowProcW(hwnd, msg, w_param, l_param)
            }
            WM_INPUT_DEVICE_CHANGE => {
                // 设备插拔：清除归属缓存并刷新在位状态；移除时复位边沿与挂起长按防粘键。
                if w_param.0 == GIDC_ARRIVAL || w_param.0 == GIDC_REMOVAL {
                    if let Some(ctx) = CONTEXT.get() {
                        if let Ok(mut attribution) = ctx.attribution.lock() {
                            attribution.clear();
                        }
                        if w_param.0 == GIDC_REMOVAL {
                            reset_active_states(ctx);
                            log::info!(target: TARGET, "输入设备已移除，状态已复位");
                        }
                    }
                    refresh_remote_presence(if w_param.0 == GIDC_ARRIVAL {
                        "arrival"
                    } else {
                        "removal"
                    });
                }
                DefWindowProcW(hwnd, msg, w_param, l_param)
            }
            WM_TIMER => {
                if w_param.0 == AUDIT_TIMER_ID {
                    refresh_remote_presence("audit");
                }
                DefWindowProcW(hwnd, msg, w_param, l_param)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, w_param, l_param),
        }
    }

    fn reset_active_states(ctx: &WinContext) {
        if let Ok(mut active) = ctx.active_keyboard.lock() {
            active.clear();
        }
        if let Ok(mut active_hid) = ctx.active_hid.lock() {
            active_hid.clear();
        }
        if let Ok(mut dedup) = ctx.dedup.lock() {
            dedup.clear();
        }
        SLEEP_PAIRING.store(PAIRING_NONE, Ordering::SeqCst);
        F5_PAIRING.store(PAIRING_NONE, Ordering::SeqCst);
        crate::remote_actions::cancel_pending_power_press();
        crate::remote_actions::cancel_pending_voice_press();
    }

    /// 枚举当前 Raw Input 设备列表，判断是否存在小米蓝牙遥控器并更新 `REMOTE_PRESENT`。
    unsafe fn refresh_remote_presence(reason: &str) {
        let mut count: u32 = 0;
        let item_size = size_of::<RAWINPUTDEVICELIST>() as u32;
        if GetRawInputDeviceList(None, &mut count, item_size) == u32::MAX || count == 0 {
            update_remote_presence(false, reason);
            return;
        }
        let mut list = vec![RAWINPUTDEVICELIST::default(); count as usize];
        let got = GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut count, item_size);
        if got == u32::MAX {
            return;
        }
        let mut found = false;
        for entry in list.into_iter().take(got as usize) {
            if query_device_is_remote(entry.hDevice) {
                found = true;
                break;
            }
        }
        update_remote_presence(found, reason);
    }

    fn update_remote_presence(present: bool, reason: &str) {
        let prev = REMOTE_PRESENT.swap(present, Ordering::SeqCst);
        if prev != present {
            log::info!(
                target: TARGET,
                "遥控器在位状态变化 present={present} reason={reason}"
            );
            if !present {
                if let Some(ctx) = CONTEXT.get() {
                    reset_active_states(ctx);
                }
            }
        }
    }

    unsafe fn handle_raw_input(l_param: LPARAM) {
        let raw_handle = HRAWINPUT(l_param.0 as *mut core::ffi::c_void);
        let mut size: u32 = 0;
        let header_size = size_of::<RAWINPUTHEADER>() as u32;
        if GetRawInputData(raw_handle, RID_INPUT, None, &mut size, header_size) == u32::MAX
            || size == 0
        {
            return;
        }
        let mut buffer = vec![0u8; size as usize];
        let copied = GetRawInputData(
            raw_handle,
            RID_INPUT,
            Some(buffer.as_mut_ptr() as *mut _),
            &mut size,
            header_size,
        );
        if copied == u32::MAX || (copied as usize) < size_of::<RAWINPUTHEADER>() {
            return;
        }
        let header = &*(buffer.as_ptr() as *const RAWINPUTHEADER);
        let device = header.hDevice;
        // `hDevice` 为空的事件来自系统注入/遗留路径，不归因到遥控器。
        if device.0.is_null() {
            return;
        }
        let Some(ctx) = CONTEXT.get() else { return };
        if !device_is_remote(ctx, device) {
            return;
        }
        // 收到遥控器真实事件即确认在位（弥补偶发枚举竞态）。
        if !REMOTE_PRESENT.load(Ordering::Relaxed) {
            update_remote_presence(true, "input");
        }

        if header.dwType == RIM_TYPEKEYBOARD.0 {
            if (copied as usize) < size_of::<RAWINPUT>() {
                return;
            }
            let raw = &*(buffer.as_ptr() as *const RAWINPUT);
            let keyboard = raw.data.keyboard;
            let Some(button) = button_for_keyboard(keyboard.VKey, keyboard.MakeCode) else {
                return;
            };
            let is_release = keyboard.Flags & RI_KEY_BREAK != 0;
            let Ok(mut active) = ctx.active_keyboard.lock() else {
                return;
            };
            let Some(phase) = edge_phase(&mut active, button, is_release) else {
                return;
            };
            drop(active);
            dispatch_gated(ctx, button, phase, HidSource::Keyboard);
            return;
        }

        if header.dwType == RIM_TYPEHID.0 {
            let body_offset = size_of::<RAWINPUTHEADER>();
            let Some(reports) = parse_raw_hid_body(&buffer[body_offset..copied as usize]) else {
                return;
            };
            for report in reports {
                let Some(next) = buttons_for_hid_report(report) else {
                    continue;
                };
                let events = {
                    let Ok(mut active_hid) = ctx.active_hid.lock() else {
                        return;
                    };
                    let events = hid_button_transitions(&active_hid, &next);
                    *active_hid = next;
                    events
                };
                for (button, phase) in events {
                    dispatch_gated(ctx, button, phase, HidSource::Hid);
                }
            }
        }
    }

    /// 单调毫秒时钟（跨通道去重窗口判定用）。
    fn now_ms() -> u64 {
        static EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
        EPOCH
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_millis() as u64
    }

    /// 来源感知的门控派发：先经跨通道镜像去重，仅主通道事件真正派发。
    fn dispatch_gated(
        ctx: &WinContext,
        button: &'static str,
        phase: &'static str,
        source: HidSource,
    ) {
        let dispatch = {
            let Ok(mut pairs) = ctx.dedup.lock() else {
                return;
            };
            dedup_cross_channel(&mut pairs, button, phase, source, now_ms())
        };
        if dispatch {
            dispatch_button(&ctx.app, button, phase);
        }
    }

    /// 统一按键派发：壳层先消费应用级按键（电源/语音/TV长按），其余转主窗口前端。
    fn dispatch_button(app: &AppHandle<Wry>, button: &'static str, phase: &'static str) {
        log::info!(target: TARGET, "按键 {button} {phase}");
        if button == "power" {
            crate::remote_actions::handle_power_phase(app, phase);
            return;
        }
        if button == "voice" {
            crate::remote_actions::handle_voice_phase(app, phase);
            return;
        }
        // TV 长按由壳层直接唤起书城浮层；只有短按才转给页面（切下一站）。
        if button == "tv" && !crate::bookstore_switcher_window::handle_tv_phase(app, phase) {
            return;
        }
        if let Some(win) = app.get_webview_window("main") {
            let _ = win.emit(
                BUTTON_EVENT,
                json!({ "button": button, "phase": phase, "usage": 0 }),
            );
        }
    }

    /// 查询单个设备句柄路径是否匹配小米遥控器（无缓存）。
    unsafe fn query_device_is_remote(device: HANDLE) -> bool {
        if device.0.is_null() {
            return false;
        }
        let mut size: u32 = 0;
        let _ = GetRawInputDeviceInfoW(Some(device), RIDI_DEVICENAME, None, &mut size);
        if size == 0 {
            return false;
        }
        let mut path = vec![0u16; size as usize];
        let ok = GetRawInputDeviceInfoW(
            Some(device),
            RIDI_DEVICENAME,
            Some(path.as_mut_ptr() as *mut _),
            &mut size,
        );
        if ok == u32::MAX {
            return false;
        }
        let trimmed = match path.iter().position(|&c| c == 0) {
            Some(nul) => &path[..nul],
            None => &path[..],
        };
        let text = String::from_utf16_lossy(trimmed);
        device_path_matches_xiaomi_remote(&text)
    }

    /// 设备归属：`hDevice` → 是否小米遥控器（结果缓存）。
    unsafe fn device_is_remote(ctx: &WinContext, device: HANDLE) -> bool {
        let key = device.0 as isize;
        if let Ok(attribution) = ctx.attribution.lock() {
            if let Some(known) = attribution.get(&key) {
                return *known;
            }
        }
        let is_remote = query_device_is_remote(device);
        if let Ok(mut attribution) = ctx.attribution.lock() {
            attribution.insert(key, is_remote);
        }
        is_remote
    }
}

#[cfg(target_os = "windows")]
pub fn start(app: &AppHandle<Wry>) {
    win::start(app);
}

#[cfg(target_os = "windows")]
pub fn stop() {
    win::stop();
}

#[cfg(not(target_os = "windows"))]
#[allow(dead_code)]
pub fn start(_app: &AppHandle<Wry>) {}

#[cfg(not(target_os = "windows"))]
#[allow(dead_code)]
pub fn stop() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_classic_and_ble_hogp_device_paths() {
        // 经典 USB/HID 格式
        assert!(device_path_matches_xiaomi_remote(
            r"\\?\HID#VID_2717&PID_32B8#7&1234&0&0000#{884b96c3}"
        ));
        // Windows BLE HOGP 实机格式（RC003 / RC001）
        assert!(device_path_matches_xiaomi_remote(
            r"\\?\hid#{00001812-0000-1000-8000-00805f9b34fb}_dev_vid&012717_pid&32b8_rev&00a4_c05d39c2d9db#a&435f0b9&0&0000#{4d1e55b2}\kbd"
        ));
        assert!(device_path_matches_xiaomi_remote(
            r"\\?\HID#{00001812-0000-1000-8000-00805F9B34FB}_DEV_VID&002717_PID&32B8#..."
        ));
        // 普通键盘与其它设备不得误匹配
        assert!(!device_path_matches_xiaomi_remote(
            r"\\?\HID#VID_046D&PID_C52B#..."
        ));
        assert!(!device_path_matches_xiaomi_remote(
            r"\\?\hid#{00001812}_dev_vid&012717_pid&9999"
        ));
    }

    #[test]
    fn maps_supplementary_and_reconnected_keys() {
        // 增补与补通键
        assert_eq!(button_for_keyboard(0x24, 0), Some("home"));
        assert_eq!(button_for_keyboard(0x5D, 0), Some("menu"));
        assert_eq!(button_for_keyboard(0xC0, 0), Some("tv"));
        assert_eq!(button_for_keyboard(0x74, 0), Some("voice"));
        assert_eq!(button_for_keyboard(0xAF, 0), Some("volume_up"));
        assert_eq!(button_for_keyboard(0xAE, 0), Some("volume_down"));
        // RC001 厂商键族（扫描码承载键义）
        assert_eq!(button_for_keyboard(0xFF, 0x6A), Some("back"));
        assert_eq!(button_for_keyboard(0xFF, 0x30), Some("volume_up"));
        assert_eq!(button_for_keyboard(0xFF, 0x2E), Some("volume_down"));
        assert_eq!(button_for_keyboard(0xFF, 0x5E), Some("power"));
        // 方向键与 OK 由 DOM 键盘路径承接，不重复发
        for vk in [0x25, 0x26, 0x27, 0x28, 0x0D] {
            assert_eq!(button_for_keyboard(vk, 0), None);
        }
        // VK_SLEEP 仅在前台轻量钩子吞键后由钩子派发，不直接走 Raw Input
        assert_eq!(button_for_keyboard(0x5F, 0), None);
        assert_eq!(button_for_keyboard(0xFF, 0x99), None);
    }

    #[test]
    fn parses_consumer_and_compact_raw_hid_reports() {
        // RAWHID 头：size=3, count=2（音量+ 按下 → 释放）
        let body = [
            3, 0, 0, 0, 2, 0, 0, 0, // header
            0x01, 0xE9, 0x00, // Consumer Volume Increment
            0x01, 0x00, 0x00, // release
        ];
        let reports = parse_raw_hid_body(&body).expect("有效 RAWHID");
        assert_eq!(reports.len(), 2);
        let first = buttons_for_hid_report(reports[0]).unwrap();
        let second = buttons_for_hid_report(reports[1]).unwrap();
        assert!(first.contains("volume_up"));
        assert!(second.is_empty());

        let press = hid_button_transitions(&HashSet::new(), &first);
        let release = hid_button_transitions(&first, &second);
        assert_eq!(press, vec![("volume_up", "press")]);
        assert_eq!(release, vec![("volume_up", "release")]);

        // 紧凑 9 字节报告：返回 0xF1 + 音量- 0x81
        let compact = [0x01, 0x00, 0x00, 0xF1, 0x00, 0x81, 0x00, 0x00, 0x00];
        let parsed = buttons_for_hid_report(&compact).unwrap();
        assert!(parsed.contains("back"));
        assert!(parsed.contains("volume_down"));
    }

    #[test]
    fn ll_hook_intercepts_sleep_and_f5_only_when_gated_and_prevents_sticky_keys() {
        // 遥控在线 + 前台聚焦：拦截 VK_SLEEP 触发 power press/release
        let down = decide_ll_hook(VK_SLEEP, false, false, true, false, true, PAIRING_NONE);
        assert!(down.swallow);
        assert_eq!(down.button, Some("power"));
        assert_eq!(down.phase, Some("press"));
        assert_eq!(down.next_pairing, PAIRING_SWALLOWED_ALL);

        // 按住自动重复：继续吞，但不重复发 press
        let repeat = decide_ll_hook(
            VK_SLEEP,
            false,
            false,
            true,
            false,
            true,
            down.next_pairing,
        );
        assert!(repeat.swallow);
        assert_eq!(repeat.button, None);
        assert_eq!(repeat.next_pairing, PAIRING_SWALLOWED_ALL);

        // 松开：配对吞掉并派发 release
        let up = decide_ll_hook(
            VK_SLEEP,
            true,
            false,
            true,
            false,
            true,
            repeat.next_pairing,
        );
        assert!(up.swallow);
        assert_eq!(up.button, Some("power"));
        assert_eq!(up.phase, Some("release"));
        assert_eq!(up.next_pairing, PAIRING_NONE);

        // 摸鱼隐藏态（窗口未聚焦但 stealth=true）且遥控在线：仍拦 VK_SLEEP 允许唤醒/长按退出
        let stealth_down = decide_ll_hook(VK_SLEEP, false, false, false, true, true, PAIRING_NONE);
        assert!(stealth_down.swallow);
        assert_eq!(stealth_down.button, Some("power"));

        // 摸鱼隐藏态不拦 F5（只在前台聚焦时拦 F5）
        let stealth_f5 = decide_ll_hook(VK_F5, false, false, false, true, true, PAIRING_NONE);
        assert!(!stealth_f5.swallow);
        assert_eq!(stealth_f5.next_pairing, PAIRING_LEAKED);

        // 防粘键：若 DOWN 已泄漏（后台按下），哪怕松开时切回前台也必须放行 UP
        let leaked_up = decide_ll_hook(VK_F5, true, false, true, false, true, PAIRING_LEAKED);
        assert!(!leaked_up.swallow);
        assert_eq!(leaked_up.button, None);
        assert_eq!(leaked_up.next_pairing, PAIRING_NONE);

        // 注入事件与无遥控器时全部透传
        let injected = decide_ll_hook(VK_F5, false, true, true, false, true, PAIRING_NONE);
        assert!(!injected.swallow);
        let no_remote = decide_ll_hook(VK_SLEEP, false, false, true, true, false, PAIRING_NONE);
        assert!(!no_remote.swallow);
    }

    #[test]
    fn edge_phase_deduplicates_autorepeat() {
        let mut active = HashMap::new();
        assert_eq!(edge_phase(&mut active, "tv", false), Some("press"));
        assert_eq!(edge_phase(&mut active, "tv", false), None);
        assert_eq!(edge_phase(&mut active, "tv", true), Some("release"));
        assert_eq!(edge_phase(&mut active, "tv", true), None);
        assert_eq!(edge_phase(&mut active, "tv", false), Some("press"));
    }

    #[test]
    fn cross_channel_mirror_pair_swallowed() {
        let mut pairs = HashMap::new();
        // 键盘为主，HID 镜像：按下/松开各只派发一次
        assert!(dedup_cross_channel(&mut pairs, "home", "press", HidSource::Keyboard, 0));
        assert!(!dedup_cross_channel(&mut pairs, "home", "press", HidSource::Hid, 5));
        assert!(dedup_cross_channel(&mut pairs, "home", "release", HidSource::Keyboard, 100));
        assert!(!dedup_cross_channel(&mut pairs, "home", "release", HidSource::Hid, 105));
        assert!(pairs.is_empty());
    }

    #[test]
    fn cross_channel_interleaved_single_action() {
        let mut pairs = HashMap::new();
        let mut presses = 0;
        let mut releases = 0;
        for (phase, src, t) in [
            ("press", HidSource::Keyboard, 0u64),
            ("press", HidSource::Hid, 3),
            ("release", HidSource::Keyboard, 80),
            ("release", HidSource::Hid, 83),
        ] {
            if dedup_cross_channel(&mut pairs, "menu", phase, src, t) {
                if phase == "press" {
                    presses += 1;
                } else {
                    releases += 1;
                }
            }
        }
        assert_eq!((presses, releases), (1, 1));
    }

    #[test]
    fn cross_channel_three_sources_single_action() {
        let mut pairs = HashMap::new();
        // 电源/语音可能同时经 LL 钩子 + 键盘 + HID 三来源到达
        assert!(dedup_cross_channel(&mut pairs, "voice", "press", HidSource::Hook, 0));
        assert!(!dedup_cross_channel(&mut pairs, "voice", "press", HidSource::Keyboard, 2));
        assert!(!dedup_cross_channel(&mut pairs, "voice", "press", HidSource::Hid, 4));
        assert!(dedup_cross_channel(&mut pairs, "voice", "release", HidSource::Hook, 200));
        assert!(!dedup_cross_channel(&mut pairs, "voice", "release", HidSource::Keyboard, 202));
        assert!(!dedup_cross_channel(&mut pairs, "voice", "release", HidSource::Hid, 204));
        assert!(pairs.is_empty());
    }

    #[test]
    fn cross_channel_sequential_mirror_cycles_swallowed() {
        let mut pairs = HashMap::new();
        // 两通道各自闭合完整周期，但仍是同一次物理按压（HID 按下仍在 40ms 窗内）
        assert!(dedup_cross_channel(&mut pairs, "tv", "press", HidSource::Keyboard, 0));
        assert!(dedup_cross_channel(&mut pairs, "tv", "release", HidSource::Keyboard, 10));
        assert!(!dedup_cross_channel(&mut pairs, "tv", "press", HidSource::Hid, 20));
        assert!(!dedup_cross_channel(&mut pairs, "tv", "release", HidSource::Hid, 30));
    }

    #[test]
    fn cross_channel_rapid_repress_after_release_dispatched() {
        let mut pairs = HashMap::new();
        assert!(dedup_cross_channel(&mut pairs, "home", "press", HidSource::Keyboard, 0));
        assert!(dedup_cross_channel(&mut pairs, "home", "release", HidSource::Keyboard, 10));
        // 同通道松开后的新一次物理按压（快速连按）不被吞
        assert!(dedup_cross_channel(&mut pairs, "home", "press", HidSource::Keyboard, 20));
    }

    #[test]
    fn cross_channel_outside_window_starts_new_pair() {
        let mut pairs = HashMap::new();
        assert!(dedup_cross_channel(&mut pairs, "back", "press", HidSource::Keyboard, 0));
        // 超出 40ms 窗视为新按压
        assert!(dedup_cross_channel(&mut pairs, "back", "press", HidSource::Hid, 50));
    }

    #[test]
    fn cross_channel_unknown_release_dispatched() {
        let mut pairs = HashMap::new();
        // 无对应按下记录的松开照常派发，避免丢松开
        assert!(dedup_cross_channel(&mut pairs, "home", "release", HidSource::Hid, 0));
    }
}
