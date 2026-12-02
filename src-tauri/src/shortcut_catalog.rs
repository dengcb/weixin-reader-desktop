//! 应用级快捷键键位的唯一来源：可自定义清单、默认键、保留组合与冲突校验。
//! token 统一使用物理键码（KeyboardEvent.code / keyboard_types::Code 名），
//! 菜单 accelerator 由固定前缀 CmdOrCtrl 与 token 拼接，前端映射直接比对 event.code。
use tauri_plugin_global_shortcut::Code;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub struct ShortcutDef {
    pub id: &'static str,
    pub label: &'static str,
    pub default_token: &'static str,
}

pub const CATALOG: [ShortcutDef; 7] = [
    ShortcutDef { id: "show_bookstore_switcher", label: "显示书城列表", default_token: "KeyL" },
    ShortcutDef { id: "auto_flip", label: "自动翻页", default_token: "KeyI" },
    ShortcutDef { id: "reader_wide", label: "阅读区域变宽", default_token: "Digit9" },
    ShortcutDef { id: "hide_toolbar", label: "隐藏阅读工具栏", default_token: "KeyO" },
    ShortcutDef { id: "hide_navbar", label: "隐藏顶部导航栏", default_token: "KeyP" },
    ShortcutDef { id: "stealth", label: "快速隐藏", default_token: "Backquote" },
    ShortcutDef { id: "show_memory", label: "内存占用", default_token: "Digit8" },
];

pub fn definition(id: &str) -> Option<&'static ShortcutDef> {
    CATALOG.iter().find(|def| def.id == id)
}

fn parse_code(token: &str) -> Option<Code> {
    let code = token.parse::<Code>().ok()?;
    // 纯修饰键不能单独成为快捷键后缀。
    match code {
        Code::ShiftLeft | Code::ShiftRight | Code::ControlLeft | Code::ControlRight
        | Code::AltLeft | Code::AltRight | Code::MetaLeft | Code::MetaRight => None,
        _ => Some(code),
    }
}

/// 旧设置文档可能没有 shortcutKeys；缺省/非法 token 一律回落默认键，不重置文档。
pub fn effective_token(document: &Value, id: &str) -> String {
    let fallback = definition(id).map(|def| def.default_token).unwrap_or("KeyL");
    let token = document
        .pointer(&format!("/global/shortcutKeys/{id}"))
        .and_then(Value::as_str)
        .unwrap_or(fallback);
    if parse_code(token).is_some() {
        token.to_string()
    } else {
        fallback.to_string()
    }
}

pub fn accelerator_for(document: &Value, id: &str) -> String {
    format!("CmdOrCtrl+{}", effective_token(document, id))
}

pub fn effective_map(document: &Value) -> BTreeMap<&'static str, String> {
    CATALOG
        .iter()
        .map(|def| (def.id, effective_token(document, def.id)))
        .collect()
}

pub fn stealth_code(document: &Value) -> Code {
    parse_code(&effective_token(document, "stealth")).unwrap_or(Code::Backquote)
}

/// 与「前缀 + 单键」组合可能撞车的固定/系统键（含说明，供冲突提示）。
/// 带 Shift/额外修饰的组合（如 Cmd+Shift+O、Ctrl+Cmd+F）与单键后缀天然不同，无需列入。
fn reserved_combos() -> Vec<(&'static str, &'static str)> {
    let mut reserved = vec![
        ("Comma", "打开设置"),
        ("KeyR", "重新加载"),
        ("BracketLeft", "后退"),
        ("BracketRight", "前进"),
        ("Digit0", "页面缩放重置"),
        ("Equal", "页面放大"),
        ("Minus", "页面缩小"),
        ("Digit1", "切换在线书城 1"),
        ("Digit2", "切换在线书城 2"),
        ("Digit3", "切换在线书城 3"),
        ("Digit4", "切换在线书城 4"),
        ("Digit5", "切换在线书城 5"),
        ("Digit6", "切换在线书城 6"),
        ("Digit7", "切换在线书城 7"),
        ("KeyZ", "撤销"),
        ("KeyX", "剪切"),
        ("KeyC", "复制"),
        ("KeyV", "粘贴"),
        ("KeyA", "全选"),
        ("KeyF", "设置页搜索"),
    ];
    #[cfg(target_os = "macos")]
    reserved.extend([
        ("KeyW", "关闭窗口"),
        ("KeyM", "最小化"),
        ("KeyH", "隐藏应用"),
        ("KeyQ", "退出"),
        ("Space", "系统聚焦搜索"),
        ("Tab", "系统应用切换"),
    ]);
    #[cfg(target_os = "windows")]
    reserved.extend([
        ("KeyH", "隐藏菜单栏"),
        ("Space", "输入法切换"),
        ("Escape", "系统开始菜单"),
    ]);
    #[cfg(target_os = "linux")]
    reserved.extend([("Space", "输入法切换")]);
    reserved
}

pub fn validate_shortcut_keys(document: &Value) -> Result<(), String> {
    let Some(map) = document.pointer("/global/shortcutKeys").and_then(Value::as_object) else {
        return Ok(());
    };
    for (id, value) in map {
        let def = definition(id).ok_or_else(|| format!("未知快捷键项：{id}"))?;
        let token = value
            .as_str()
            .filter(|token| !token.is_empty())
            .ok_or_else(|| format!("「{}」的键位必须是非空字符串", def.label))?;
        parse_code(token)
            .ok_or_else(|| format!("「{}」的键位 {token} 不是可用的单个按键", def.label))?;
    }
    let effective = effective_map(document);
    for (id, token) in &effective {
        let label = definition(id).map(|def| def.label).unwrap_or(id);
        if let Some((_, reserved_label)) = reserved_combos()
            .iter()
            .find(|(code, _)| *code == token.as_str())
        {
            return Err(format!(
                "「{label}」与固定/系统快捷键 Cmd/Ctrl+{token}（{reserved_label}）冲突"
            ));
        }
        if let Some((other_id, _)) = effective
            .iter()
            .find(|(oid, ot)| *oid != id && ot.as_str() == token.as_str())
        {
            let other_label = definition(other_id).map(|def| def.label).unwrap_or(other_id);
            return Err(format!("「{label}」与「{other_label}」使用了同一个键"));
        }
    }
    Ok(())
}

pub fn catalog_payload(document: &Value) -> Value {
    json!({
        "customizable": CATALOG
            .iter()
            .map(|def| json!({
                "id": def.id,
                "label": def.label,
                "defaultToken": def.default_token,
                "currentToken": effective_token(document, def.id),
            }))
            .collect::<Vec<_>>(),
        "reserved": reserved_combos()
            .iter()
            .map(|(code, label)| json!({ "code": code, "label": label }))
            .collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc_with(keys: Value) -> Value {
        json!({ "global": { "shortcutKeys": keys } })
    }

    #[test]
    fn missing_custom_map_falls_back_to_defaults() {
        assert_eq!(effective_token(&json!({}), "stealth"), "Backquote");
        assert_eq!(effective_token(&json!({}), "show_bookstore_switcher"), "KeyL");
        assert_eq!(accelerator_for(&json!({}), "auto_flip"), "CmdOrCtrl+KeyI");
        assert!(validate_shortcut_keys(&json!({})).is_ok());
    }

    #[test]
    fn invalid_token_falls_back_but_rejected_on_write() {
        assert_eq!(effective_token(&doc_with(json!({ "stealth": "ShiftLeft" })), "stealth"), "Backquote");
        assert!(validate_shortcut_keys(&doc_with(json!({ "stealth": "ShiftLeft" }))).is_err());
        assert!(validate_shortcut_keys(&doc_with(json!({ "stealth": "" }))).is_err());
        assert!(validate_shortcut_keys(&doc_with(json!({ "nope": "KeyK" }))).is_err());
    }

    #[test]
    fn conflicts_with_fixed_and_system_keys_are_rejected() {
        assert!(validate_shortcut_keys(&doc_with(json!({ "auto_flip": "KeyR" }))).is_err());
        assert!(validate_shortcut_keys(&doc_with(json!({ "stealth": "Digit3" }))).is_err());
        assert!(validate_shortcut_keys(&doc_with(json!({ "show_memory": "KeyC" }))).is_err());
    }

    #[test]
    fn mutual_conflicts_are_rejected() {
        let document = doc_with(json!({ "auto_flip": "KeyK", "stealth": "KeyK" }));
        assert!(validate_shortcut_keys(&document).is_err());
    }

    #[test]
    fn moving_a_key_frees_its_default_for_others() {
        assert!(validate_shortcut_keys(&doc_with(json!({ "stealth": "Escape" }))).is_ok());
        let document = doc_with(json!({ "stealth": "Escape", "auto_flip": "Backquote" }));
        assert!(validate_shortcut_keys(&document).is_ok());
        assert_eq!(effective_token(&document, "auto_flip"), "Backquote");
    }

    #[test]
    fn payload_reflects_custom_tokens_and_reserved_list() {
        let document = doc_with(json!({ "stealth": "Escape" }));
        let payload = catalog_payload(&document);
        let stealth = payload["customizable"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "stealth")
            .unwrap();
        assert_eq!(stealth["currentToken"], "Escape");
        assert_eq!(stealth["defaultToken"], "Backquote");
        assert!(payload["reserved"].as_array().unwrap().iter().any(|item| item["code"] == "KeyR"));
    }
}