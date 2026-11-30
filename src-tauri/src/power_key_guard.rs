//! macOS 遥控器电源键防息屏保护（设备级 HID UserKeyMapping）。
//!
//! 小米蓝牙遥控器（VID 0x2717 / PID 0x32B8）的电源键在键盘页上报
//! usage 0x66（Keyboard Power）。macOS 的 loginwindow 会在应用层
//! CGEventTap 之前捕获该键，按住约 1 秒直接触发系统息屏，无法仅靠
//! 事件吞除拦截。
//!
//! 本模块使用苹果公开的 IOKit `UserKeyMapping` 机制（同 `hidutil`）：
//! 仅对匹配 VID/PID 的遥控器 HID 服务，将 `0x700000066`（Keyboard Power）
//! 映射为无害的 `0x70000006F`（F20）。该映射工作在事件翻译层，不影响
//! `IOHIDManager` 的原始输入报文回调（`remote_hid.rs` 仍收到原始 0x66），
//! 因而可以安全支持「短按摸鱼 / 长按 1 秒退出应用」而不触发息屏。
//!
//! 安全边界：
//! - 只修改 VID=0x2717 / PID=0x32B8 的服务，绝不触碰内建键盘或其它外设；
//! - 首次写入前按 RegistryID 备份原有映射，退出应用时精准还原并保留外部
//!   期间对其它键位所做的修改；
//! - 映射属于内存态，即便进程异常终止，重连遥控器或重启系统亦会自动清空。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// HID Keyboard/Keypad 页（0x07）的 Keyboard Power（0x66）。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const SRC_KEYBOARD_POWER: u64 = 0x0000_0007_0000_0066;
/// HID Keyboard/Keypad 页（0x07）的 F20（0x6F）：无系统级息屏副作用。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const DST_KEYBOARD_F20: u64 = 0x0000_0007_0000_006F;

/// 小米蓝牙语音遥控器设备标识。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const XIAOMI_VENDOR_ID: i64 = 0x2717;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const XIAOMI_PRODUCT_ID: i64 = 0x32B8;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const TARGET: &str = "remote-hid";

/// 当前是否已成功对至少一个小米遥控器服务生效并回读确认。
static REMAP_ACTIVE: AtomicBool = AtomicBool::new(false);

/// 单条 HID UserKeyMapping 记录。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyMappingEntry {
    pub src: u64,
    pub dst: u64,
}

/// 纯策略：在保留其它键映射的前提下，将电源键映射为 F20。
/// 返回 `(新映射列表, 本次是否需要写入)`，并仅在首次触碰该服务时记录原始电源键映射。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn plan_apply(
    existing: &[KeyMappingEntry],
    registry_id: u64,
    originals: &mut HashMap<u64, Option<u64>>,
) -> (Vec<KeyMappingEntry>, bool) {
    let current_power_dst = existing
        .iter()
        .find(|entry| entry.src == SRC_KEYBOARD_POWER)
        .map(|entry| entry.dst);

    originals.entry(registry_id).or_insert(current_power_dst);

    if current_power_dst == Some(DST_KEYBOARD_F20) {
        return (existing.to_vec(), false);
    }

    let mut next: Vec<KeyMappingEntry> = existing
        .iter()
        .copied()
        .filter(|entry| entry.src != SRC_KEYBOARD_POWER)
        .collect();
    next.push(KeyMappingEntry {
        src: SRC_KEYBOARD_POWER,
        dst: DST_KEYBOARD_F20,
    });
    (next, true)
}

/// 纯策略：按备份恢复电源键映射，同时完整保留其它键位上的现有映射。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn plan_restore(
    current: &[KeyMappingEntry],
    original_dst: Option<u64>,
) -> Vec<KeyMappingEntry> {
    let mut next: Vec<KeyMappingEntry> = current
        .iter()
        .copied()
        .filter(|entry| entry.src != SRC_KEYBOARD_POWER)
        .collect();
    if let Some(dst) = original_dst {
        next.push(KeyMappingEntry {
            src: SRC_KEYBOARD_POWER,
            dst,
        });
    }
    next
}

/// 查询电源键防息屏映射当前是否已生效。
#[allow(dead_code)]
pub fn is_active() -> bool {
    REMAP_ACTIVE.load(Ordering::SeqCst)
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{
        plan_apply, plan_restore, KeyMappingEntry, DST_KEYBOARD_F20, REMAP_ACTIVE,
        SRC_KEYBOARD_POWER, TARGET, XIAOMI_PRODUCT_ID, XIAOMI_VENDOR_ID,
    };
    use std::collections::HashMap;
    use std::ffi::CString;
    use std::os::raw::{c_char, c_void};
    use std::sync::atomic::Ordering;
    use std::sync::{Mutex, OnceLock};

    type CFAllocatorRef = *const c_void;
    type CFArrayRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFIndex = isize;
    type CFNumberRef = *const c_void;
    type CFStringRef = *const c_void;
    type IOHIDEventSystemClientRef = *mut c_void;
    type IOHIDServiceClientRef = *mut c_void;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    /// CoreFoundation `kCFNumberSInt64Type`。
    const K_CF_NUMBER_SINT64_TYPE: CFIndex = 4;

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOHIDEventSystemClientCreateSimpleClient(
            allocator: CFAllocatorRef,
        ) -> IOHIDEventSystemClientRef;
        fn IOHIDEventSystemClientCopyServices(client: IOHIDEventSystemClientRef) -> CFArrayRef;
        fn IOHIDServiceClientCopyProperty(
            service: IOHIDServiceClientRef,
            key: CFStringRef,
        ) -> *const c_void;
        fn IOHIDServiceClientSetProperty(
            service: IOHIDServiceClientRef,
            key: CFStringRef,
            property: *const c_void,
        ) -> u8;
        fn IOHIDServiceClientGetRegistryID(service: IOHIDServiceClientRef) -> *const c_void;
    }

    // 与 remote_hid / media_key_suppressor 共享 CoreFoundation 同名符号（指针 ABI 一致）。
    #[allow(clashing_extern_declarations)]
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFTypeArrayCallBacks: c_void;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFStringCreateWithCString(
            allocator: CFAllocatorRef,
            c_str: *const c_char,
            encoding: u32,
        ) -> CFStringRef;
        fn CFNumberCreate(
            allocator: CFAllocatorRef,
            number_type: CFIndex,
            value_ptr: *const c_void,
        ) -> CFNumberRef;
        fn CFNumberGetValue(
            number: CFNumberRef,
            the_type: CFIndex,
            value_ptr: *mut c_void,
        ) -> u8;
        fn CFArrayCreate(
            allocator: CFAllocatorRef,
            values: *const *const c_void,
            num_values: CFIndex,
            call_backs: *const c_void,
        ) -> CFArrayRef;
        fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
        fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> *const c_void;
        fn CFDictionaryCreate(
            allocator: CFAllocatorRef,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: CFIndex,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFDictionaryRef;
        fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFArrayGetTypeID() -> usize;
        fn CFDictionaryGetTypeID() -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFRelease(cf: *const c_void);
    }

    static ORIGINALS: OnceLock<Mutex<HashMap<u64, Option<u64>>>> = OnceLock::new();

    fn originals_lock() -> &'static Mutex<HashMap<u64, Option<u64>>> {
        ORIGINALS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    /// 构造带 NUL 结尾的 CFString；调用方负责 CFRelease。
    unsafe fn cf_string(s: &str) -> CFStringRef {
        let Ok(cstr) = CString::new(s) else {
            return std::ptr::null();
        };
        CFStringCreateWithCString(std::ptr::null(), cstr.as_ptr(), K_CF_STRING_ENCODING_UTF8)
    }

    /// 安全读取 CFNumber 为 i64（先校验非空与 CFTypeID）。
    unsafe fn cf_number_to_i64(ptr: *const c_void) -> Option<i64> {
        if ptr.is_null() || CFGetTypeID(ptr) != CFNumberGetTypeID() {
            return None;
        }
        let mut value: i64 = 0;
        let ok = CFNumberGetValue(ptr, K_CF_NUMBER_SINT64_TYPE, (&mut value as *mut i64).cast());
        (ok != 0).then_some(value)
    }

    /// 读取服务的数值属性（内部释放 Copy 所得对象）。
    unsafe fn copy_service_i64(service: IOHIDServiceClientRef, key_name: &str) -> Option<i64> {
        let key = cf_string(key_name);
        if key.is_null() {
            return None;
        }
        let val = IOHIDServiceClientCopyProperty(service, key);
        CFRelease(key);
        if val.is_null() {
            return None;
        }
        let result = cf_number_to_i64(val);
        CFRelease(val);
        result
    }

    /// 读取服务的 RegistryID（Get 规则：返回值由系统持有，不得 CFRelease）。
    unsafe fn service_registry_id(service: IOHIDServiceClientRef) -> Option<u64> {
        let val = IOHIDServiceClientGetRegistryID(service);
        cf_number_to_i64(val).map(|n| n as u64)
    }

    /// 判断 HID 服务是否属于目标小米蓝牙遥控器。
    unsafe fn is_xiaomi_remote(service: IOHIDServiceClientRef) -> bool {
        copy_service_i64(service, "VendorID") == Some(XIAOMI_VENDOR_ID)
            && copy_service_i64(service, "ProductID") == Some(XIAOMI_PRODUCT_ID)
    }

    /// 读取服务当前的 UserKeyMapping 列表。
    unsafe fn read_mappings(service: IOHIDServiceClientRef) -> Vec<KeyMappingEntry> {
        let key = cf_string("UserKeyMapping");
        if key.is_null() {
            return Vec::new();
        }
        let raw = IOHIDServiceClientCopyProperty(service, key);
        CFRelease(key);
        if raw.is_null() {
            return Vec::new();
        }
        let mut entries = Vec::new();
        if CFGetTypeID(raw) == CFArrayGetTypeID() {
            let src_key = cf_string("HIDKeyboardModifierMappingSrc");
            let dst_key = cf_string("HIDKeyboardModifierMappingDst");
            if !src_key.is_null() && !dst_key.is_null() {
                let count = CFArrayGetCount(raw);
                for i in 0..count {
                    let item = CFArrayGetValueAtIndex(raw, i);
                    if item.is_null() || CFGetTypeID(item) != CFDictionaryGetTypeID() {
                        continue;
                    }
                    let src_ptr = CFDictionaryGetValue(item, src_key);
                    let dst_ptr = CFDictionaryGetValue(item, dst_key);
                    if let (Some(src), Some(dst)) =
                        (cf_number_to_i64(src_ptr), cf_number_to_i64(dst_ptr))
                    {
                        entries.push(KeyMappingEntry {
                            src: src as u64,
                            dst: dst as u64,
                        });
                    }
                }
            }
            if !src_key.is_null() {
                CFRelease(src_key);
            }
            if !dst_key.is_null() {
                CFRelease(dst_key);
            }
        }
        CFRelease(raw);
        entries
    }

    /// 写入服务的 UserKeyMapping 列表。
    unsafe fn write_mappings(service: IOHIDServiceClientRef, entries: &[KeyMappingEntry]) -> bool {
        let prop_key = cf_string("UserKeyMapping");
        let src_key = cf_string("HIDKeyboardModifierMappingSrc");
        let dst_key = cf_string("HIDKeyboardModifierMappingDst");
        if prop_key.is_null() || src_key.is_null() || dst_key.is_null() {
            if !prop_key.is_null() {
                CFRelease(prop_key);
            }
            if !src_key.is_null() {
                CFRelease(src_key);
            }
            if !dst_key.is_null() {
                CFRelease(dst_key);
            }
            return false;
        }

        let mut dicts: Vec<CFDictionaryRef> = Vec::with_capacity(entries.len());
        for entry in entries {
            let src_i64 = entry.src as i64;
            let dst_i64 = entry.dst as i64;
            let src_num = CFNumberCreate(
                std::ptr::null(),
                K_CF_NUMBER_SINT64_TYPE,
                (&src_i64 as *const i64).cast(),
            );
            let dst_num = CFNumberCreate(
                std::ptr::null(),
                K_CF_NUMBER_SINT64_TYPE,
                (&dst_i64 as *const i64).cast(),
            );
            if !src_num.is_null() && !dst_num.is_null() {
                let keys = [src_key, dst_key];
                let vals = [src_num, dst_num];
                let dict = CFDictionaryCreate(
                    std::ptr::null(),
                    keys.as_ptr(),
                    vals.as_ptr(),
                    2,
                    std::ptr::addr_of!(kCFTypeDictionaryKeyCallBacks),
                    std::ptr::addr_of!(kCFTypeDictionaryValueCallBacks),
                );
                if !dict.is_null() {
                    dicts.push(dict);
                }
            }
            if !src_num.is_null() {
                CFRelease(src_num);
            }
            if !dst_num.is_null() {
                CFRelease(dst_num);
            }
        }

        let array = CFArrayCreate(
            std::ptr::null(),
            if dicts.is_empty() {
                std::ptr::null()
            } else {
                dicts.as_ptr()
            },
            dicts.len() as CFIndex,
            std::ptr::addr_of!(kCFTypeArrayCallBacks),
        );
        // CFArrayCreate 已 retain 每个字典，临时引用可立刻释放。
        for dict in dicts {
            CFRelease(dict);
        }

        let ok = if array.is_null() {
            false
        } else {
            let written = IOHIDServiceClientSetProperty(service, prop_key, array) != 0;
            CFRelease(array);
            written
        };

        CFRelease(prop_key);
        CFRelease(src_key);
        CFRelease(dst_key);
        ok
    }

    /// 遍历匹配的小米遥控器 HID 服务并执行闭包。
    fn with_xiaomi_services<F>(mut visit: F)
    where
        F: FnMut(IOHIDServiceClientRef, u64),
    {
        unsafe {
            let client = IOHIDEventSystemClientCreateSimpleClient(std::ptr::null());
            if client.is_null() {
                return;
            }
            let services = IOHIDEventSystemClientCopyServices(client);
            if !services.is_null() {
                if CFGetTypeID(services) == CFArrayGetTypeID() {
                    let count = CFArrayGetCount(services);
                    for i in 0..count {
                        let service = CFArrayGetValueAtIndex(services, i).cast_mut();
                        if service.is_null() || !is_xiaomi_remote(service) {
                            continue;
                        }
                        if let Some(reg_id) = service_registry_id(service) {
                            visit(service, reg_id);
                        }
                    }
                }
                CFRelease(services);
            }
            CFRelease(client.cast());
        }
    }

    /// 应用电源键防息屏映射（幂等）。至少有一个服务回读确认生效时返回 true。
    pub fn apply() -> bool {
        let Ok(mut originals) = originals_lock().lock() else {
            return false;
        };
        let mut matched = 0usize;
        let mut verified = 0usize;
        let mut wrote = 0usize;
        with_xiaomi_services(|service, reg_id| {
            matched += 1;
            let existing = unsafe { read_mappings(service) };
            let (desired, needs_write) = plan_apply(&existing, reg_id, &mut originals);
            if needs_write {
                if unsafe { write_mappings(service, &desired) } {
                    wrote += 1;
                }
            }
            // 回读确认映射真正落地，避免静音失败造成长按误息屏。
            let after = unsafe { read_mappings(service) };
            if after
                .iter()
                .any(|e| e.src == SRC_KEYBOARD_POWER && e.dst == DST_KEYBOARD_F20)
            {
                verified += 1;
            }
        });
        let active = verified > 0;
        REMAP_ACTIVE.store(active, Ordering::SeqCst);
        if matched > 0 {
            log::info!(
                target: TARGET,
                "电源键防息屏映射检查完成 matched={matched} wrote={wrote} verified={verified}"
            );
        }
        active
    }

    /// 若尚未生效则尝试补一次映射（用于首次按下电源键前的快速兜底）。
    pub fn ensure_applied() -> bool {
        if REMAP_ACTIVE.load(Ordering::SeqCst) {
            return true;
        }
        apply()
    }

    /// 退出应用时恢复所有曾修改过的小米遥控器服务，保留其它键映射。
    pub fn restore() {
        let saved = {
            let Ok(mut originals) = originals_lock().lock() else {
                REMAP_ACTIVE.store(false, Ordering::SeqCst);
                return;
            };
            std::mem::take(&mut *originals)
        };
        REMAP_ACTIVE.store(false, Ordering::SeqCst);
        if saved.is_empty() {
            return;
        }
        let mut restored = 0usize;
        with_xiaomi_services(|service, reg_id| {
            let Some(&original_dst) = saved.get(&reg_id) else {
                return;
            };
            let current = unsafe { read_mappings(service) };
            let next = plan_restore(&current, original_dst);
            if unsafe { write_mappings(service, &next) } {
                restored += 1;
            }
        });
        log::info!(
            target: TARGET,
            "电源键防息屏映射已恢复 tracked={} restored={restored}",
            saved.len()
        );
    }

    #[cfg(test)]
    pub(crate) fn cf_number_roundtrip_test(value: u64) -> Option<u64> {
        unsafe {
            let v = value as i64;
            let num = CFNumberCreate(
                std::ptr::null(),
                K_CF_NUMBER_SINT64_TYPE,
                (&v as *const i64).cast(),
            );
            if num.is_null() {
                return None;
            }
            let back = cf_number_to_i64(num).map(|n| n as u64);
            CFRelease(num);
            back
        }
    }
}

#[cfg(target_os = "macos")]
pub fn apply() -> bool {
    macos::apply()
}

#[cfg(target_os = "macos")]
pub fn ensure_applied() -> bool {
    macos::ensure_applied()
}

#[cfg(target_os = "macos")]
pub fn restore() {
    macos::restore();
}

#[cfg(not(target_os = "macos"))]
#[allow(dead_code)]
pub fn apply() -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
#[allow(dead_code)]
pub fn ensure_applied() -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
#[allow(dead_code)]
pub fn restore() {
    REMAP_ACTIVE.store(false, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_adds_power_to_f20_and_preserves_other_mappings() {
        let existing = vec![KeyMappingEntry {
            src: 0x0000_0007_0000_003E,
            dst: 0x0000_00FF_0000_0003,
        }];
        let mut originals = HashMap::new();
        let (next, needs_write) = plan_apply(&existing, 1001, &mut originals);
        assert!(needs_write);
        assert_eq!(originals.get(&1001), Some(&None));
        assert_eq!(
            next,
            vec![
                KeyMappingEntry {
                    src: 0x0000_0007_0000_003E,
                    dst: 0x0000_00FF_0000_0003,
                },
                KeyMappingEntry {
                    src: SRC_KEYBOARD_POWER,
                    dst: DST_KEYBOARD_F20,
                },
            ]
        );

        // 幂等重复应用：不重写，也不覆盖初次备份
        let (again, needs_write_again) = plan_apply(&next, 1001, &mut originals);
        assert!(!needs_write_again);
        assert_eq!(again, next);
        assert_eq!(originals.get(&1001), Some(&None));
    }

    #[test]
    fn restore_reverts_power_without_clobbering_external_changes() {
        let mut originals = HashMap::new();
        let initial = vec![KeyMappingEntry {
            src: SRC_KEYBOARD_POWER,
            dst: 0x0000_0007_0000_0029,
        }];
        let (applied, needs_write) = plan_apply(&initial, 2002, &mut originals);
        assert!(needs_write);
        assert_eq!(originals.get(&2002), Some(&Some(0x0000_0007_0000_0029)));

        // 运行期间外部工具添加了语音键映射
        let mut runtime_current = applied;
        runtime_current.push(KeyMappingEntry {
            src: 0x0000_0007_0000_003E,
            dst: 0x0000_00FF_0000_0003,
        });

        let restored = plan_restore(&runtime_current, originals[&2002]);
        assert_eq!(
            restored,
            vec![
                KeyMappingEntry {
                    src: 0x0000_0007_0000_003E,
                    dst: 0x0000_00FF_0000_0003,
                },
                KeyMappingEntry {
                    src: SRC_KEYBOARD_POWER,
                    dst: 0x0000_0007_0000_0029,
                },
            ]
        );

        // 原本无电源映射时，恢复应仅移除电源项
        let restored_empty = plan_restore(&runtime_current, None);
        assert_eq!(
            restored_empty,
            vec![KeyMappingEntry {
                src: 0x0000_0007_0000_003E,
                dst: 0x0000_00FF_0000_0003,
            }]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_cf_number_preserves_64bit_hid_usage() {
        assert_eq!(
            macos::cf_number_roundtrip_test(SRC_KEYBOARD_POWER),
            Some(SRC_KEYBOARD_POWER)
        );
        assert_eq!(
            macos::cf_number_roundtrip_test(DST_KEYBOARD_F20),
            Some(DST_KEYBOARD_F20)
        );
    }
}
