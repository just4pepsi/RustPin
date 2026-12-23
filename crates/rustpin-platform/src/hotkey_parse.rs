//! 跨平台快捷键解析与格式化工具（纯逻辑，不依赖系统 GUI API）。

pub const HOTKEY_CAPTURE_ID: i32 = 1;
pub const HOTKEY_PIN_ID: i32 = 2;
pub const HOTKEY_TOGGLE_PINS_ID: i32 = 3;
pub const HOTKEY_QUICK_COPY_ID: i32 = 4;
pub const HOTKEY_DELAYED_CAPTURE_ID: i32 = 5;
pub const HOTKEY_CAPTURE_EXTRA_BASE_ID: i32 = 100;
pub const MAX_EXTRA_CAPTURE_HOTKEYS: usize = 5;

pub const DEFAULT_CAPTURE_HOTKEY: &str = "F1";
pub const DEFAULT_QUICK_COPY_HOTKEY: &str = "F4";
pub const DEFAULT_PIN_HOTKEY: &str = "F3";
pub const DEFAULT_TOGGLE_PINS_HOTKEY: &str = "Shift+F3";

/// 判断给定快捷键 ID 是否属于截图快捷键（主快捷键或附加自定义快捷键）。
pub const fn is_capture_hotkey_id(id: i32) -> bool {
    id == HOTKEY_CAPTURE_ID
        || (id >= HOTKEY_CAPTURE_EXTRA_BASE_ID
            && id < HOTKEY_CAPTURE_EXTRA_BASE_ID + MAX_EXTRA_CAPTURE_HOTKEYS as i32)
}

/// 平台无关的修饰键位掩码。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct HotKeyModifiers(pub u8);

impl HotKeyModifiers {
    pub const NONE: Self = Self(0);
    pub const CTRL: Self = Self(1 << 0);
    pub const ALT: Self = Self(1 << 1);
    pub const SHIFT: Self = Self(1 << 2);
    /// macOS Command / Linux Super / Windows Win 修饰键预留位。
    pub const META: Self = Self(1 << 3);

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// 解析后的跨平台快捷键描述（`vk` 使用通用 Win32 风格虚拟键码，各平台后端自行映射）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedHotKey {
    pub modifiers: HotKeyModifiers,
    pub vk: u32,
    pub label: String,
}

fn is_standalone_safe_vk(vk: u32) -> bool {
    // 放开 ~ (`0xC0`)、F1~F24、PrintScreen/Insert/Delete/Pause/ScrollLock、导航键与数字小键盘，
    // 仍拦截裸字母/主键盘数字/空格/Tab，防止全局劫持日常打字。
    (0x70..=0x87).contains(&vk)
        || (0x60..=0x6F).contains(&vk)
        || matches!(vk, 0xC0 | 0x2C | 0x2D | 0x2E | 0x13 | 0x91 | 0x21..=0x24)
}

fn vk_to_key_name(vk: u32) -> Option<String> {
    if (0x70..=0x87).contains(&vk) {
        return Some(format!("F{}", vk - 0x70 + 1));
    }
    if (0x60..=0x69).contains(&vk) {
        return Some(format!("Num{}", vk - 0x60));
    }
    if (b'A' as u32..=b'Z' as u32).contains(&vk) || (b'0' as u32..=b'9' as u32).contains(&vk) {
        return Some((vk as u8 as char).to_string());
    }
    let name = match vk {
        0x2C => "PrintScreen",
        0x2D => "Insert",
        0x2E => "Delete",
        0x13 => "Pause",
        0x91 => "ScrollLock",
        0x24 => "Home",
        0x23 => "End",
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x20 => "Space",
        0x09 => "Tab",
        0x26 => "Up",
        0x28 => "Down",
        0x25 => "Left",
        0x27 => "Right",
        0x6A => "NumMul",
        0x6B => "NumAdd",
        0x6D => "NumSub",
        0x6E => "NumDot",
        0x6F => "NumDiv",
        0xBC => ",",
        0xBE => ".",
        0xBD => "-",
        0xBB => "=",
        0xDB => "[",
        0xDD => "]",
        0xBA => ";",
        0xDE => "'",
        0xC0 => "~",
        0xBF => "/",
        0xDC => "\\",
        _ => return None,
    };
    Some(name.to_string())
}

fn key_name_to_vk(token: &str) -> Option<u32> {
    let upper = token.trim().to_ascii_uppercase();
    if upper.len() == 1 {
        let ch = upper.as_bytes()[0];
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            return Some(ch as u32);
        }
    }
    if let Some(num) = upper.strip_prefix('F') {
        if let Ok(n) = num.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x70 + n - 1);
            }
        }
    }
    if let Some(num) = upper.strip_prefix("NUM") {
        if let Ok(n) = num.parse::<u32>() {
            if n <= 9 {
                return Some(0x60 + n);
            }
        }
    }
    match upper.as_str() {
        "PRINTSCREEN" | "PRTSC" | "SNAPSHOT" => Some(0x2C),
        "INSERT" | "INS" => Some(0x2D),
        "DELETE" | "DEL" => Some(0x2E),
        "PAUSE" => Some(0x13),
        "SCROLLLOCK" | "SCROLL" => Some(0x91),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PAGEUP" | "PGUP" => Some(0x21),
        "PAGEDOWN" | "PGDN" => Some(0x22),
        "SPACE" => Some(0x20),
        "TAB" => Some(0x09),
        "UP" => Some(0x26),
        "DOWN" => Some(0x28),
        "LEFT" => Some(0x25),
        "RIGHT" => Some(0x27),
        "NUMMUL" | "NUM*" => Some(0x6A),
        "NUMADD" => Some(0x6B),
        "NUMSUB" | "NUM-" => Some(0x6D),
        "NUMDOT" | "NUM." => Some(0x6E),
        "NUMDIV" | "NUM/" => Some(0x6F),
        "," | "COMMA" => Some(0xBC),
        "." | "PERIOD" => Some(0xBE),
        "-" | "MINUS" => Some(0xBD),
        "=" | "EQUALS" => Some(0xBB),
        "[" => Some(0xDB),
        "]" => Some(0xDD),
        ";" => Some(0xBA),
        "'" => Some(0xDE),
        "~" | "`" | "TILDE" | "GRAVE" => Some(0xC0),
        "/" => Some(0xBF),
        "\\" => Some(0xDC),
        _ => None,
    }
}

/// 将组合键按标准顺序格式化为持久化字符串（如 `Ctrl+Shift+A`、`F1`）。
pub fn format_hotkey(ctrl: bool, alt: bool, shift: bool, vk: u16) -> Option<String> {
    format_hotkey_with_meta(ctrl, alt, shift, false, vk)
}

/// 支持 Meta/Command 修饰键的组合键格式化。
pub fn format_hotkey_with_meta(
    ctrl: bool,
    alt: bool,
    shift: bool,
    meta: bool,
    vk: u16,
) -> Option<String> {
    let vk_u32 = vk as u32;
    // 忽略纯修饰键本身
    if matches!(vk_u32, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5 | 0x5B | 0x5C) {
        return None;
    }
    if !ctrl && !alt && !shift && !meta && !is_standalone_safe_vk(vk_u32) {
        return None;
    }
    let key_name = vk_to_key_name(vk_u32)?;
    let mut parts = Vec::with_capacity(5);
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    if meta {
        parts.push("Cmd");
    }
    parts.push(&key_name);
    Some(parts.join("+"))
}

/// 解析持久化快捷键字符串为跨平台 [`ParsedHotKey`]。
pub fn parse_hotkey(spec: &str) -> Option<ParsedHotKey> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut meta = false;
    let mut key_vk: Option<u32> = None;

    for raw in trimmed.split('+') {
        let tok = raw.trim();
        if tok.is_empty() {
            return None;
        }
        match tok.to_ascii_uppercase().as_str() {
            "CTRL" | "CONTROL" => ctrl = true,
            "ALT" | "OPTION" => alt = true,
            "SHIFT" => shift = true,
            "CMD" | "COMMAND" | "META" | "SUPER" => meta = true,
            _ => {
                if key_vk.is_some() {
                    return None;
                }
                key_vk = Some(key_name_to_vk(tok)?);
            }
        }
    }

    let vk = key_vk?;
    let label = format_hotkey_with_meta(ctrl, alt, shift, meta, vk as u16)?;
    let mut modifiers = HotKeyModifiers::NONE;
    if ctrl {
        modifiers = modifiers.with(HotKeyModifiers::CTRL);
    }
    if alt {
        modifiers = modifiers.with(HotKeyModifiers::ALT);
    }
    if shift {
        modifiers = modifiers.with(HotKeyModifiers::SHIFT);
    }
    if meta {
        modifiers = modifiers.with(HotKeyModifiers::META);
    }
    Some(ParsedHotKey {
        modifiers,
        vk,
        label,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_canonicalizes_valid_hotkeys() {
        let p = parse_hotkey("shift+ctrl+a").unwrap();
        assert_eq!(p.label, "Ctrl+Shift+A");
        assert_eq!(p.vk, b'A' as u32);
        assert_eq!(
            p.modifiers,
            HotKeyModifiers::CTRL.with(HotKeyModifiers::SHIFT)
        );

        let f1 = parse_hotkey("f1").unwrap();
        assert_eq!(f1.label, "F1");
        assert_eq!(f1.vk, 0x70);
        assert!(f1.modifiers.is_empty());

        let toggle = parse_hotkey("Shift+F3").unwrap();
        assert_eq!(toggle.label, "Shift+F3");
        assert_eq!(toggle.vk, 0x72);

        // 支持单独 ~、Ctrl+~ 以及旧版 ` 写法兼容规范化为 ~
        let tilde = parse_hotkey("~").unwrap();
        assert_eq!(tilde.label, "~");
        assert_eq!(tilde.vk, 0xC0);
        assert!(tilde.modifiers.is_empty());

        let ctrl_tilde = parse_hotkey("ctrl+`").unwrap();
        assert_eq!(ctrl_tilde.label, "Ctrl+~");
        assert_eq!(ctrl_tilde.vk, 0xC0);
        assert_eq!(ctrl_tilde.modifiers, HotKeyModifiers::CTRL);

        let cmd_shift = parse_hotkey("command+shift+4").unwrap();
        assert_eq!(cmd_shift.label, "Shift+Cmd+4");
        assert!(cmd_shift.modifiers.contains(HotKeyModifiers::META));
        assert!(cmd_shift.modifiers.contains(HotKeyModifiers::SHIFT));

        assert_eq!(DEFAULT_QUICK_COPY_HOTKEY, "F4");
        assert_eq!(parse_hotkey(DEFAULT_QUICK_COPY_HOTKEY).unwrap().label, "F4");
        assert_eq!(parse_hotkey("Ctrl+~").unwrap().label, "Ctrl+~");

        // 支持 F13~F24、数字小键盘、Home/End/PageUp/PageDown/ScrollLock 单键绑定
        assert_eq!(parse_hotkey("F13").unwrap().label, "F13");
        assert_eq!(parse_hotkey("Num5").unwrap().label, "Num5");
        assert_eq!(parse_hotkey("Home").unwrap().label, "Home");
        assert_eq!(parse_hotkey("ScrollLock").unwrap().label, "ScrollLock");
    }

    #[test]
    fn recognizes_capture_hotkey_id_range() {
        assert!(is_capture_hotkey_id(HOTKEY_CAPTURE_ID));
        assert!(is_capture_hotkey_id(HOTKEY_CAPTURE_EXTRA_BASE_ID));
        assert!(is_capture_hotkey_id(
            HOTKEY_CAPTURE_EXTRA_BASE_ID + MAX_EXTRA_CAPTURE_HOTKEYS as i32 - 1
        ));
        assert!(!is_capture_hotkey_id(
            HOTKEY_CAPTURE_EXTRA_BASE_ID + MAX_EXTRA_CAPTURE_HOTKEYS as i32
        ));
        assert!(!is_capture_hotkey_id(HOTKEY_PIN_ID));
        assert!(!is_capture_hotkey_id(HOTKEY_TOGGLE_PINS_ID));
    }

    #[test]
    fn rejects_unsafe_or_modifier_only_hotkeys() {
        assert!(parse_hotkey("A").is_none());
        assert!(parse_hotkey("1").is_none());
        assert!(parse_hotkey("Ctrl").is_none());
        assert!(parse_hotkey("Ctrl+Shift").is_none());
        assert!(format_hotkey(false, false, false, b'A' as u16).is_none());
        assert!(format_hotkey(true, false, false, 0x11).is_none());
        assert_eq!(
            format_hotkey(true, true, false, b'S' as u16).as_deref(),
            Some("Ctrl+Alt+S")
        );
    }
}
