//! 跨平台快捷键解析、校验与格式化工具（纯逻辑，不依赖系统 GUI API）。
//!
//! 统一支持：
//! - 全局键盘快捷键（含 `F1`~`F24`、小键盘、导航键及常见鼠标/键盘宏功能键如 `BrowserBack`/`LaunchApp1`）；
//! - 鼠标按键与鼠标宏键（`MouseMiddle`、`MouseX1`、`MouseX2`、`MouseBtn6`~`MouseBtn16`），支持独立或搭配修饰键；
//! - 系统窗口内单键与组合键（如 `C`、`M`、`Tab`、`Ctrl+C`、`Ctrl+Z`、`Shift+R`）。

/// 全局快捷键 ID 常量表。
pub const HOTKEY_CAPTURE_ID: i32 = 1;
pub const HOTKEY_PIN_ID: i32 = 2;
pub const HOTKEY_TOGGLE_PINS_ID: i32 = 3;
pub const HOTKEY_QUICK_COPY_ID: i32 = 4;
pub const HOTKEY_DELAYED_CAPTURE_ID: i32 = 5;
pub const HOTKEY_RECORD_ID: i32 = 6;
pub const HOTKEY_FULLSCREEN_ID: i32 = 7;
pub const HOTKEY_DEMO_CANVAS_ID: i32 = 8;
pub const HOTKEY_IMAGE_EDITOR_ID: i32 = 9;
pub const HOTKEY_RESTORE_PIN_ID: i32 = 10;
pub const HOTKEY_OPEN_HISTORY_ID: i32 = 11;
pub const HOTKEY_CLIPBOARD_POPUP_ID: i32 = 12;
pub const HOTKEY_QUICK_TRANSLATE_ID: i32 = 13;

/// 录屏会话期临时全局热键 ID 常量表（仅在区域录屏开启期间动态注册，关闭即释放）。
pub const HOTKEY_REC_TOGGLE_ID: i32 = 0x5201;
pub const HOTKEY_REC_PAUSE_ID: i32 = 0x5202;
pub const HOTKEY_REC_SYS_AUDIO_ID: i32 = 0x5203;
pub const HOTKEY_REC_MIC_AUDIO_ID: i32 = 0x5204;
pub const HOTKEY_REC_ANNOTATE_ID: i32 = 0x5205;
pub const HOTKEY_REC_HUD_ID: i32 = 0x5206;

pub const DEFAULT_CAPTURE_HOTKEY: &str = "F1";
pub const DEFAULT_QUICK_COPY_HOTKEY: &str = "F4";
pub const DEFAULT_PIN_HOTKEY: &str = "F3";
pub const DEFAULT_TOGGLE_PINS_HOTKEY: &str = "Shift+F3";
pub const DEFAULT_CLIPBOARD_POPUP_HOTKEY: &str = "Alt+V";
pub const DEFAULT_QUICK_TRANSLATE_HOTKEY: &str = "Alt+C";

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

    pub const fn from_flags(ctrl: bool, alt: bool, shift: bool, meta: bool) -> Self {
        let mut bits = 0u8;
        if ctrl {
            bits |= Self::CTRL.0;
        }
        if alt {
            bits |= Self::ALT.0;
        }
        if shift {
            bits |= Self::SHIFT.0;
        }
        if meta {
            bits |= Self::META.0;
        }
        Self(bits)
    }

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

/// 可绑定的鼠标按键类型（排除左键与右键以防误锁日常点击与菜单操作）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButtonKey {
    /// 鼠标中键（滚轮按下）。
    Middle,
    /// 鼠标侧键 1（XButton1 / 后退）。
    X1,
    /// 鼠标侧键 2（XButton2 / 前进）。
    X2,
    /// 扩展鼠标按键 / 硬件宏键（编号 6..=16，对应 `RAWMOUSE.ulRawButtons` 第 6~16 位）。
    Extra(u8),
}

impl MouseButtonKey {
    /// 持久化与规范匹配用的英文键名（如 `MouseMiddle`、`MouseX1`、`MouseBtn6`）。
    pub fn canonical_name(self) -> String {
        match self {
            Self::Middle => "MouseMiddle".to_string(),
            Self::X1 => "MouseX1".to_string(),
            Self::X2 => "MouseX2".to_string(),
            Self::Extra(n) => format!("MouseBtn{n}"),
        }
    }

    /// 面向界面的中文可读名称（如 `鼠标中键`、`鼠标侧键1`、`鼠标键6`）。
    pub fn display_name(self) -> String {
        match self {
            Self::Middle => "鼠标中键".to_string(),
            Self::X1 => "鼠标侧键1".to_string(),
            Self::X2 => "鼠标侧键2".to_string(),
            Self::Extra(n) => format!("鼠标键{n}"),
        }
    }

    /// 从配置或用户输入 token 解析鼠标按键。
    pub fn from_token(token: &str) -> Option<Self> {
        let trimmed = token.trim();
        let upper = trimmed.to_ascii_uppercase();
        match upper.as_str() {
            "MOUSEMIDDLE" | "MBUTTON" | "MIDDLE" | "鼠标中键" => return Some(Self::Middle),
            "MOUSEX1" | "XBUTTON1" | "MOUSE4" | "MOUSEBTN4" | "鼠标侧键1" => {
                return Some(Self::X1);
            }
            "MOUSEX2" | "XBUTTON2" | "MOUSE5" | "MOUSEBTN5" | "鼠标侧键2" => {
                return Some(Self::X2);
            }
            _ => {}
        }
        if let Some(rest) = upper
            .strip_prefix("MOUSEBTN")
            .or_else(|| upper.strip_prefix("MOUSEBUTTON"))
            .or_else(|| trimmed.strip_prefix("鼠标键"))
        {
            if let Ok(n) = rest.parse::<u8>() {
                if (6..=16).contains(&n) {
                    return Some(Self::Extra(n));
                }
            }
        }
        None
    }
}

/// 快捷键主触发源（键盘虚拟键码或鼠标按键）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotKeyTrigger {
    Key(u32),
    Mouse(MouseButtonKey),
}

/// 解析后的跨平台快捷键描述（`vk` 对键盘键保留 Win32 虚拟键码，对鼠标键为 `0`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedHotKey {
    pub modifiers: HotKeyModifiers,
    pub trigger: HotKeyTrigger,
    pub vk: u32,
    pub label: String,
}

impl ParsedHotKey {
    pub const fn is_mouse(&self) -> bool {
        matches!(self.trigger, HotKeyTrigger::Mouse(_))
    }

    /// 返回面向 UI 的可读标签（鼠标与特殊宏键本地化为中文，键盘组合保持标准格式）。
    pub fn display_label(&self) -> String {
        format_hotkey_display(&self.label)
    }

    /// 将显示标签拆分为键帽数组（供悬浮 Tooltip 逐键帽绘制，如 `["Ctrl", "Z"]`）。
    pub fn display_keycaps(&self) -> Vec<String> {
        self.display_label()
            .split('+')
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect()
    }
}

/// 全局热键允许无修饰键独立绑定的安全虚拟键码集合。
fn is_standalone_safe_vk(vk: u32) -> bool {
    // 放开 ~ (`0xC0`)、F1~F24、PrintScreen/Insert/Delete/Pause/ScrollLock、导航键、数字小键盘，
    // 以及常见鼠标/键盘宏发送的浏览器/媒体/应用启动虚拟键（0xA6~0xB7）；
    // 仍拦截裸字母/主键盘数字/空格/Tab，防止全局劫持日常打字。
    (0x70..=0x87).contains(&vk)
        || (0x60..=0x6F).contains(&vk)
        || (0xA6..=0xB7).contains(&vk)
        || matches!(vk, 0xC0 | 0x2C | 0x2D | 0x2E | 0x13 | 0x91 | 0x21..=0x24)
}

fn is_modifier_vk(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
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
        // 常见鼠标/键盘宏键映射的扩展虚拟键码
        0xA6 => "BrowserBack",
        0xA7 => "BrowserForward",
        0xA8 => "BrowserRefresh",
        0xA9 => "BrowserStop",
        0xAA => "BrowserSearch",
        0xAB => "BrowserFavorites",
        0xAC => "BrowserHome",
        0xAD => "VolumeMute",
        0xAE => "VolumeDown",
        0xAF => "VolumeUp",
        0xB0 => "MediaNext",
        0xB1 => "MediaPrev",
        0xB2 => "MediaStop",
        0xB3 => "MediaPlayPause",
        0xB4 => "LaunchMail",
        0xB5 => "LaunchMedia",
        0xB6 => "LaunchApp1",
        0xB7 => "LaunchApp2",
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
        "BROWSERBACK" => Some(0xA6),
        "BROWSERFORWARD" => Some(0xA7),
        "BROWSERREFRESH" => Some(0xA8),
        "BROWSERSTOP" => Some(0xA9),
        "BROWSERSEARCH" => Some(0xAA),
        "BROWSERFAVORITES" => Some(0xAB),
        "BROWSERHOME" => Some(0xAC),
        "VOLUMEMUTE" => Some(0xAD),
        "VOLUMEDOWN" => Some(0xAE),
        "VOLUMEUP" => Some(0xAF),
        "MEDIANEXT" => Some(0xB0),
        "MEDIAPREV" => Some(0xB1),
        "MEDIASTOP" => Some(0xB2),
        "MEDIAPLAYPAUSE" => Some(0xB3),
        "LAUNCHMAIL" => Some(0xB4),
        "LAUNCHMEDIA" => Some(0xB5),
        "LAUNCHAPP1" => Some(0xB6),
        "LAUNCHAPP2" => Some(0xB7),
        _ => None,
    }
}

fn join_combo(ctrl: bool, alt: bool, shift: bool, meta: bool, main_key: &str) -> String {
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
    parts.push(main_key);
    parts.join("+")
}

/// 将全局键盘组合键按标准顺序格式化为持久化字符串（如 `Ctrl+Shift+A`、`F1`）。
pub fn format_hotkey(ctrl: bool, alt: bool, shift: bool, vk: u16) -> Option<String> {
    format_hotkey_with_meta(ctrl, alt, shift, false, vk)
}

/// 支持 Meta/Command 修饰键的全局键盘组合键格式化。
pub fn format_hotkey_with_meta(
    ctrl: bool,
    alt: bool,
    shift: bool,
    meta: bool,
    vk: u16,
) -> Option<String> {
    let vk_u32 = vk as u32;
    if is_modifier_vk(vk_u32) {
        return None;
    }
    if !ctrl && !alt && !shift && !meta && !is_standalone_safe_vk(vk_u32) {
        return None;
    }
    let key_name = vk_to_key_name(vk_u32)?;
    Some(join_combo(ctrl, alt, shift, meta, &key_name))
}

/// 格式化系统（窗口内）键盘快捷键，允许单键字母/数字/Tab/符号（如 `C`、`M`、`Tab`、`Shift+R`）。
pub fn format_system_hotkey(ctrl: bool, alt: bool, shift: bool, vk: u16) -> Option<String> {
    let vk_u32 = vk as u32;
    if is_modifier_vk(vk_u32) || vk_u32 == 0x1B {
        // 屏蔽纯修饰键与保留退出键 Esc
        return None;
    }
    let key_name = vk_to_key_name(vk_u32)?;
    Some(join_combo(ctrl, alt, shift, false, &key_name))
}

/// 格式化鼠标按键快捷键（全局与系统共用，允许无修饰键或搭配 Ctrl / Alt / Shift）。
pub fn format_mouse_hotkey(ctrl: bool, alt: bool, shift: bool, button: MouseButtonKey) -> String {
    let key_name = button.canonical_name();
    join_combo(ctrl, alt, shift, false, &key_name)
}

fn parse_hotkey_inner(spec: &str, allow_bare_typing_key: bool) -> Option<ParsedHotKey> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut meta = false;
    let mut trigger: Option<HotKeyTrigger> = None;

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
                if trigger.is_some() {
                    return None;
                }
                if let Some(btn) = MouseButtonKey::from_token(tok) {
                    trigger = Some(HotKeyTrigger::Mouse(btn));
                } else {
                    trigger = Some(HotKeyTrigger::Key(key_name_to_vk(tok)?));
                }
            }
        }
    }

    let trig = trigger?;
    let modifiers = HotKeyModifiers::from_flags(ctrl, alt, shift, meta);
    match trig {
        HotKeyTrigger::Mouse(btn) => {
            let label = join_combo(ctrl, alt, shift, meta, &btn.canonical_name());
            Some(ParsedHotKey {
                modifiers,
                trigger: trig,
                vk: 0,
                label,
            })
        }
        HotKeyTrigger::Key(vk) => {
            let label = if allow_bare_typing_key {
                if is_modifier_vk(vk) || vk == 0x1B {
                    return None;
                }
                let key_name = vk_to_key_name(vk)?;
                join_combo(ctrl, alt, shift, meta, &key_name)
            } else {
                format_hotkey_with_meta(ctrl, alt, shift, meta, vk as u16)?
            };
            Some(ParsedHotKey {
                modifiers,
                trigger: trig,
                vk,
                label,
            })
        }
    }
}

/// 解析持久化全局快捷键字符串（含键盘组合、功能键、鼠标按键与宏键）。
pub fn parse_hotkey(spec: &str) -> Option<ParsedHotKey> {
    parse_hotkey_inner(spec, false)
}

/// 解析持久化系统（窗口内）快捷键字符串（允许单键字母/数字/Tab/符号与鼠标按键）。
pub fn parse_system_hotkey(spec: &str) -> Option<ParsedHotKey> {
    parse_hotkey_inner(spec, true)
}

fn display_token(token: &str) -> String {
    if let Some(btn) = MouseButtonKey::from_token(token) {
        return btn.display_name();
    }
    match token.trim().to_ascii_uppercase().as_str() {
        "BROWSERBACK" => "后退键".to_string(),
        "BROWSERFORWARD" => "前进键".to_string(),
        "BROWSERREFRESH" => "刷新键".to_string(),
        "BROWSERSTOP" => "停止键".to_string(),
        "BROWSERSEARCH" => "搜索键".to_string(),
        "BROWSERFAVORITES" => "收藏键".to_string(),
        "BROWSERHOME" => "主页键".to_string(),
        "VOLUMEMUTE" => "静音键".to_string(),
        "VOLUMEDOWN" => "音量减".to_string(),
        "VOLUMEUP" => "音量加".to_string(),
        "MEDIANEXT" => "下一曲".to_string(),
        "MEDIAPREV" => "上一曲".to_string(),
        "MEDIASTOP" => "媒体停止".to_string(),
        "MEDIAPLAYPAUSE" => "播放/暂停".to_string(),
        "LAUNCHMAIL" => "邮件键".to_string(),
        "LAUNCHMEDIA" => "媒体键".to_string(),
        "LAUNCHAPP1" => "宏键1".to_string(),
        "LAUNCHAPP2" => "宏键2".to_string(),
        _ => token.trim().to_string(),
    }
}

/// 将持久化快捷键字符串转换为界面展示文案（如 `Ctrl+MouseX1` → `Ctrl+鼠标侧键1`）。
pub fn format_hotkey_display(spec: &str) -> String {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed
        .split('+')
        .map(display_token)
        .collect::<Vec<_>>()
        .join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mouse_and_macro_hotkeys() {
        let mid = parse_hotkey("MouseMiddle").expect("middle button");
        assert_eq!(mid.trigger, HotKeyTrigger::Mouse(MouseButtonKey::Middle));
        assert_eq!(mid.label, "MouseMiddle");
        assert_eq!(mid.display_label(), "鼠标中键");

        let x1 = parse_hotkey("Ctrl+MouseX1").expect("ctrl+x1");
        assert_eq!(x1.modifiers, HotKeyModifiers::CTRL);
        assert_eq!(x1.trigger, HotKeyTrigger::Mouse(MouseButtonKey::X1));
        assert_eq!(x1.display_label(), "Ctrl+鼠标侧键1");

        let btn6 = parse_hotkey("Alt+MouseBtn6").expect("alt+mouse6");
        assert_eq!(btn6.modifiers, HotKeyModifiers::ALT);
        assert_eq!(btn6.trigger, HotKeyTrigger::Mouse(MouseButtonKey::Extra(6)));
        assert_eq!(btn6.display_label(), "Alt+鼠标键6");

        let f15 = parse_hotkey("F15").expect("f15 macro");
        assert_eq!(f15.vk, 0x7E);
        assert_eq!(f15.label, "F15");

        let app1 = parse_hotkey("LaunchApp1").expect("launch app1 macro");
        assert_eq!(app1.vk, 0xB6);
        assert_eq!(app1.display_label(), "宏键1");
    }

    #[test]
    fn separates_global_and_system_bare_key_rules() {
        assert!(parse_hotkey("C").is_none());
        assert!(parse_hotkey("Tab").is_none());

        let sys_c = parse_system_hotkey("c").expect("system single letter");
        assert_eq!(sys_c.label, "C");
        assert_eq!(sys_c.vk, b'C' as u32);

        let sys_tab = parse_system_hotkey("Tab").expect("system tab");
        assert_eq!(sys_tab.label, "Tab");
        assert_eq!(sys_tab.vk, 0x09);

        let sys_mouse = parse_system_hotkey("MouseX2").expect("system mouse x2");
        assert_eq!(sys_mouse.display_label(), "鼠标侧键2");
    }
}
