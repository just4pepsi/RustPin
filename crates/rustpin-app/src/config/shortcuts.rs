//! 全局与系统快捷键统一模型、运行时只读缓存、匹配工具与冲突检测。

use std::sync::{OnceLock, RwLock};

use rustpin_platform::{
    parse_hotkey, parse_system_hotkey, HotKeyModifiers, HotKeyTrigger, MouseButtonKey,
    DEFAULT_CAPTURE_HOTKEY, DEFAULT_CLIPBOARD_POPUP_HOTKEY, DEFAULT_PIN_HOTKEY,
    DEFAULT_QUICK_COPY_HOTKEY, DEFAULT_QUICK_TRANSLATE_HOTKEY, DEFAULT_TOGGLE_PINS_HOTKEY,
};

use super::AppConfig;

/// 快捷键作用域分类（用于键位合法性分级与冲突隔离）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutScope {
    /// 全局热键（后台任意窗口生效，禁止裸打字键）。
    Global,
    /// 系统通用操作（截图 / 演示画布 / 录屏标注 / 图片编辑 / 贴图共用）。
    SystemCommon,
    /// 截图与标注窗口内专用操作。
    SystemCapture,
    /// 录屏会话期临时全局热键（录制期间焦点在其他窗口，禁止裸打字键）。
    SystemRecord,
}

impl ShortcutScope {
    /// 是否按全局热键防打字规则校验（禁止裸字母/主键盘数字/空格/Tab）。
    pub const fn requires_global_safety(self) -> bool {
        matches!(self, Self::Global | Self::SystemRecord)
    }

    fn conflicts_with(self, other: Self) -> bool {
        match (self, other) {
            // 全局热键与任何作用域冲突（避免后台全局热键抢先吞掉应用内快捷键）
            (Self::Global, _) | (_, Self::Global) => true,
            // 通用操作与所有系统场景共存
            (Self::SystemCommon, _) | (_, Self::SystemCommon) => true,
            // 截图与录屏为互斥会话，允许复用同一按键；同场景内部互斥
            (Self::SystemCapture, Self::SystemCapture) => true,
            (Self::SystemRecord, Self::SystemRecord) => true,
            (Self::SystemCapture, Self::SystemRecord)
            | (Self::SystemRecord, Self::SystemCapture) => false,
        }
    }
}

/// 应用内系统快捷键持久化配置（支持键盘单键/组合键与鼠标中键/侧键/宏键）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemShortcuts {
    // 通用操作
    pub copy: String,
    pub save: String,
    pub undo: String,
    pub redo: String,
    pub select_all: String,
    pub pin_dock: String,
    // 截图与标注
    pub toggle_snap: String,
    pub restore_selection: String,
    pub repeat_selection: String,
    pub ruler: String,
    pub copy_color: String,
    pub ocr: String,
    pub translate: String,
    pub long_screenshot: String,
    pub record_selection: String,
    pub toggle_whiteboard: String,
    pub toggle_cursor: String,
    // 录屏控制（默认全部留空）
    pub rec_toggle: String,
    pub rec_pause: String,
    pub rec_system_audio: String,
    pub rec_mic_audio: String,
    pub rec_annotate: String,
    pub rec_hud: String,
}

impl Default for SystemShortcuts {
    fn default() -> Self {
        Self {
            copy: "Ctrl+C".into(),
            save: "Ctrl+S".into(),
            undo: "Ctrl+Z".into(),
            redo: "Ctrl+Y".into(),
            select_all: "Ctrl+A".into(),
            pin_dock: "D".into(),
            toggle_snap: "Tab".into(),
            restore_selection: "R".into(),
            repeat_selection: "Shift+R".into(),
            ruler: "M".into(),
            copy_color: "C".into(),
            ocr: "O".into(),
            translate: "T".into(),
            long_screenshot: "L".into(),
            record_selection: "G".into(),
            toggle_whiteboard: "B".into(),
            toggle_cursor: String::new(),
            rec_toggle: String::new(),
            rec_pause: String::new(),
            rec_system_audio: String::new(),
            rec_mic_audio: String::new(),
            rec_annotate: String::new(),
            rec_hud: String::new(),
        }
    }
}

static RUNTIME_SYS_SHORTCUTS: OnceLock<RwLock<SystemShortcuts>> = OnceLock::new();
static RUNTIME_PIN_HOTKEY: OnceLock<RwLock<String>> = OnceLock::new();

/// 刷新全局只读缓存（启动及配置变更时调用，避免渲染与输入路径重复读盘）。
pub fn sync_runtime_system_shortcuts(shortcuts: &SystemShortcuts) {
    let lock = RUNTIME_SYS_SHORTCUTS.get_or_init(|| RwLock::new(SystemShortcuts::default()));
    if let Ok(mut guard) = lock.write() {
        *guard = shortcuts.clone();
    }
}

/// 获取当前生效的系统快捷键快照。
pub fn current_system_shortcuts() -> SystemShortcuts {
    let lock = RUNTIME_SYS_SHORTCUTS.get_or_init(|| RwLock::new(SystemShortcuts::default()));
    lock.read().map(|g| g.clone()).unwrap_or_default()
}

/// 刷新统一贴图全局热键缓存（供截图引导面板与图像编辑器读取）。
pub fn sync_runtime_pin_hotkey(hotkey: &str) {
    let lock = RUNTIME_PIN_HOTKEY.get_or_init(|| RwLock::new(DEFAULT_PIN_HOTKEY.into()));
    if let Ok(mut guard) = lock.write() {
        *guard = hotkey.to_string();
    }
}

/// 获取当前生效的统一贴图快捷键（默认 `F3`）。
pub fn current_pin_hotkey() -> String {
    let lock = RUNTIME_PIN_HOTKEY.get_or_init(|| RwLock::new(DEFAULT_PIN_HOTKEY.into()));
    lock.read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| DEFAULT_PIN_HOTKEY.into())
}

/// 所有可配置快捷键项的元数据描述符。
#[derive(Debug, Clone, Copy)]
pub struct ShortcutMeta {
    pub id: &'static str,
    pub label: &'static str,
    pub scope: ShortcutScope,
}

pub const ALL_SHORTCUTS: &[ShortcutMeta] = &[
    // 全局快捷键（13 项，按「截图 → 贴图 → 录屏与辅助工具」顺序排列）
    ShortcutMeta {
        id: "global_capture",
        label: "开始截图",
        scope: ShortcutScope::Global,
    },
    ShortcutMeta {
        id: "global_quick_copy",
        label: "快速复制选区",
        scope: ShortcutScope::Global,
    },
    ShortcutMeta {
        id: "global_delayed",
        label: "延迟截图",
        scope: ShortcutScope::Global,
    },
    ShortcutMeta {
        id: "global_fullscreen",
        label: "截取全屏",
        scope: ShortcutScope::Global,
    },
    ShortcutMeta {
        id: "global_pin",
        label: "贴图",
        scope: ShortcutScope::Global,
    },
    ShortcutMeta {
        id: "global_toggle_pins",
        label: "显示 / 隐藏所有贴图",
        scope: ShortcutScope::Global,
    },
    ShortcutMeta {
        id: "global_restore_pin",
        label: "恢复上次关闭的贴图",
        scope: ShortcutScope::Global,
    },
    ShortcutMeta {
        id: "global_record",
        label: "屏幕录制",
        scope: ShortcutScope::Global,
    },
    ShortcutMeta {
        id: "global_demo_canvas",
        label: "演示画布",
        scope: ShortcutScope::Global,
    },
    ShortcutMeta {
        id: "global_image_editor",
        label: "图片编辑",
        scope: ShortcutScope::Global,
    },
    ShortcutMeta {
        id: "global_open_history",
        label: "打开历史记录",
        scope: ShortcutScope::Global,
    },
    ShortcutMeta {
        id: "global_clipboard_popup",
        label: "剪贴板弹窗",
        scope: ShortcutScope::Global,
    },
    ShortcutMeta {
        id: "global_quick_translate",
        label: "快捷翻译",
        scope: ShortcutScope::Global,
    },
    // 系统 · 通用操作（5 项，已将选区贴图合并至全局「贴图」）
    ShortcutMeta {
        id: "sys_select_all",
        label: "全选",
        scope: ShortcutScope::SystemCommon,
    },
    ShortcutMeta {
        id: "sys_copy",
        label: "复制",
        scope: ShortcutScope::SystemCommon,
    },
    ShortcutMeta {
        id: "sys_save",
        label: "保存",
        scope: ShortcutScope::SystemCommon,
    },
    ShortcutMeta {
        id: "sys_undo",
        label: "撤销",
        scope: ShortcutScope::SystemCommon,
    },
    ShortcutMeta {
        id: "sys_redo",
        label: "重做",
        scope: ShortcutScope::SystemCommon,
    },
    ShortcutMeta {
        id: "sys_pin_dock",
        label: "图片贴边",
        scope: ShortcutScope::SystemCommon,
    },
    // 系统 · 截图与标注（11 项）
    ShortcutMeta {
        id: "sys_toggle_snap",
        label: "切换窗口吸附",
        scope: ShortcutScope::SystemCapture,
    },
    ShortcutMeta {
        id: "sys_restore_selection",
        label: "恢复上次选区",
        scope: ShortcutScope::SystemCapture,
    },
    ShortcutMeta {
        id: "sys_repeat_selection",
        label: "重复上次选区并复制",
        scope: ShortcutScope::SystemCapture,
    },
    ShortcutMeta {
        id: "sys_ruler",
        label: "像素标尺",
        scope: ShortcutScope::SystemCapture,
    },
    ShortcutMeta {
        id: "sys_copy_color",
        label: "复制色值",
        scope: ShortcutScope::SystemCapture,
    },
    ShortcutMeta {
        id: "sys_ocr",
        label: "识别文字",
        scope: ShortcutScope::SystemCapture,
    },
    ShortcutMeta {
        id: "sys_translate",
        label: "翻译",
        scope: ShortcutScope::SystemCapture,
    },
    ShortcutMeta {
        id: "sys_long_screenshot",
        label: "长截图",
        scope: ShortcutScope::SystemCapture,
    },
    ShortcutMeta {
        id: "sys_record_selection",
        label: "录制选区",
        scope: ShortcutScope::SystemCapture,
    },
    ShortcutMeta {
        id: "sys_toggle_whiteboard",
        label: "切换白板",
        scope: ShortcutScope::SystemCapture,
    },
    ShortcutMeta {
        id: "sys_toggle_cursor",
        label: "显隐鼠标光标",
        scope: ShortcutScope::SystemCapture,
    },
    // 系统 · 录屏控制（6 项）
    ShortcutMeta {
        id: "sys_rec_toggle",
        label: "开始 / 停止录屏",
        scope: ShortcutScope::SystemRecord,
    },
    ShortcutMeta {
        id: "sys_rec_pause",
        label: "暂停 / 继续录屏",
        scope: ShortcutScope::SystemRecord,
    },
    ShortcutMeta {
        id: "sys_rec_system_audio",
        label: "打开 / 关闭系统声音",
        scope: ShortcutScope::SystemRecord,
    },
    ShortcutMeta {
        id: "sys_rec_mic_audio",
        label: "打开 / 关闭麦克风",
        scope: ShortcutScope::SystemRecord,
    },
    ShortcutMeta {
        id: "sys_rec_annotate",
        label: "开启 / 退出录屏标注",
        scope: ShortcutScope::SystemRecord,
    },
    ShortcutMeta {
        id: "sys_rec_hud",
        label: "开启 / 关闭键鼠提示",
        scope: ShortcutScope::SystemRecord,
    },
];

pub fn shortcut_meta(id: &str) -> Option<ShortcutMeta> {
    ALL_SHORTCUTS.iter().copied().find(|m| m.id == id)
}

pub fn get_shortcut_value<'a>(cfg: &'a AppConfig, id: &str) -> Option<&'a str> {
    let s = match id {
        "global_capture" => &cfg.hotkey_capture,
        "global_quick_copy" => &cfg.hotkey_quick_copy,
        "global_delayed" => &cfg.hotkey_delayed_capture,
        "global_fullscreen" => &cfg.hotkey_fullscreen,
        "global_record" => &cfg.hotkey_record,
        "global_demo_canvas" => &cfg.hotkey_demo_canvas,
        "global_image_editor" => &cfg.hotkey_image_editor,
        "global_pin" => &cfg.hotkey_pin,
        "global_toggle_pins" => &cfg.hotkey_toggle_pins,
        "global_restore_pin" => &cfg.hotkey_restore_pin,
        "global_open_history" => &cfg.hotkey_open_history,
        "global_clipboard_popup" => &cfg.hotkey_clipboard_popup,
        "global_quick_translate" => &cfg.hotkey_quick_translate,
        "sys_copy" => &cfg.sys_shortcuts.copy,
        "sys_save" => &cfg.sys_shortcuts.save,
        "sys_undo" => &cfg.sys_shortcuts.undo,
        "sys_redo" => &cfg.sys_shortcuts.redo,
        "sys_select_all" => &cfg.sys_shortcuts.select_all,
        "sys_pin_dock" => &cfg.sys_shortcuts.pin_dock,
        "sys_toggle_snap" => &cfg.sys_shortcuts.toggle_snap,
        "sys_restore_selection" => &cfg.sys_shortcuts.restore_selection,
        "sys_repeat_selection" => &cfg.sys_shortcuts.repeat_selection,
        "sys_ruler" => &cfg.sys_shortcuts.ruler,
        "sys_copy_color" => &cfg.sys_shortcuts.copy_color,
        "sys_ocr" => &cfg.sys_shortcuts.ocr,
        "sys_translate" => &cfg.sys_shortcuts.translate,
        "sys_long_screenshot" => &cfg.sys_shortcuts.long_screenshot,
        "sys_record_selection" => &cfg.sys_shortcuts.record_selection,
        "sys_toggle_whiteboard" => &cfg.sys_shortcuts.toggle_whiteboard,
        "sys_toggle_cursor" => &cfg.sys_shortcuts.toggle_cursor,
        "sys_rec_toggle" => &cfg.sys_shortcuts.rec_toggle,
        "sys_rec_pause" => &cfg.sys_shortcuts.rec_pause,
        "sys_rec_system_audio" => &cfg.sys_shortcuts.rec_system_audio,
        "sys_rec_mic_audio" => &cfg.sys_shortcuts.rec_mic_audio,
        "sys_rec_annotate" => &cfg.sys_shortcuts.rec_annotate,
        "sys_rec_hud" => &cfg.sys_shortcuts.rec_hud,
        _ => return None,
    };
    Some(s.as_str())
}

pub fn set_shortcut_value(cfg: &mut AppConfig, id: &str, value: String) -> bool {
    let slot = match id {
        "global_capture" => &mut cfg.hotkey_capture,
        "global_quick_copy" => &mut cfg.hotkey_quick_copy,
        "global_delayed" => &mut cfg.hotkey_delayed_capture,
        "global_fullscreen" => &mut cfg.hotkey_fullscreen,
        "global_record" => &mut cfg.hotkey_record,
        "global_demo_canvas" => &mut cfg.hotkey_demo_canvas,
        "global_image_editor" => &mut cfg.hotkey_image_editor,
        "global_pin" => &mut cfg.hotkey_pin,
        "global_toggle_pins" => &mut cfg.hotkey_toggle_pins,
        "global_restore_pin" => &mut cfg.hotkey_restore_pin,
        "global_open_history" => &mut cfg.hotkey_open_history,
        "global_clipboard_popup" => &mut cfg.hotkey_clipboard_popup,
        "global_quick_translate" => &mut cfg.hotkey_quick_translate,
        "sys_copy" => &mut cfg.sys_shortcuts.copy,
        "sys_save" => &mut cfg.sys_shortcuts.save,
        "sys_undo" => &mut cfg.sys_shortcuts.undo,
        "sys_redo" => &mut cfg.sys_shortcuts.redo,
        "sys_select_all" => &mut cfg.sys_shortcuts.select_all,
        "sys_pin_dock" => &mut cfg.sys_shortcuts.pin_dock,
        "sys_toggle_snap" => &mut cfg.sys_shortcuts.toggle_snap,
        "sys_restore_selection" => &mut cfg.sys_shortcuts.restore_selection,
        "sys_repeat_selection" => &mut cfg.sys_shortcuts.repeat_selection,
        "sys_ruler" => &mut cfg.sys_shortcuts.ruler,
        "sys_copy_color" => &mut cfg.sys_shortcuts.copy_color,
        "sys_ocr" => &mut cfg.sys_shortcuts.ocr,
        "sys_translate" => &mut cfg.sys_shortcuts.translate,
        "sys_long_screenshot" => &mut cfg.sys_shortcuts.long_screenshot,
        "sys_record_selection" => &mut cfg.sys_shortcuts.record_selection,
        "sys_toggle_whiteboard" => &mut cfg.sys_shortcuts.toggle_whiteboard,
        "sys_toggle_cursor" => &mut cfg.sys_shortcuts.toggle_cursor,
        "sys_rec_toggle" => &mut cfg.sys_shortcuts.rec_toggle,
        "sys_rec_pause" => &mut cfg.sys_shortcuts.rec_pause,
        "sys_rec_system_audio" => &mut cfg.sys_shortcuts.rec_system_audio,
        "sys_rec_mic_audio" => &mut cfg.sys_shortcuts.rec_mic_audio,
        "sys_rec_annotate" => &mut cfg.sys_shortcuts.rec_annotate,
        "sys_rec_hud" => &mut cfg.sys_shortcuts.rec_hud,
        _ => return false,
    };
    *slot = value;
    true
}

/// 仅重置「全局」Tab 快捷键为标准默认值。
pub fn reset_global_shortcuts(cfg: &mut AppConfig) {
    cfg.hotkey_capture = DEFAULT_CAPTURE_HOTKEY.into();
    cfg.hotkey_quick_copy = DEFAULT_QUICK_COPY_HOTKEY.into();
    cfg.hotkey_delayed_capture.clear();
    cfg.hotkey_fullscreen.clear();
    cfg.hotkey_record.clear();
    cfg.hotkey_demo_canvas.clear();
    cfg.hotkey_image_editor.clear();
    cfg.hotkey_pin = DEFAULT_PIN_HOTKEY.into();
    cfg.hotkey_toggle_pins = DEFAULT_TOGGLE_PINS_HOTKEY.into();
    cfg.hotkey_restore_pin.clear();
    cfg.hotkey_open_history.clear();
    cfg.hotkey_clipboard_popup = DEFAULT_CLIPBOARD_POPUP_HOTKEY.into();
    cfg.hotkey_quick_translate = DEFAULT_QUICK_TRANSLATE_HOTKEY.into();
}

/// 仅重置「系统」Tab 快捷键为标准默认值。
pub fn reset_system_shortcuts(cfg: &mut AppConfig) {
    cfg.sys_shortcuts = SystemShortcuts::default();
}

/// 检查为 `target_id` 绑定 `candidate` 是否与同作用域或冲突作用域的其他已绑定项重复，返回冲突项名称。
pub fn find_shortcut_conflict(
    cfg: &AppConfig,
    target_id: &str,
    candidate: &str,
) -> Option<&'static str> {
    let target = shortcut_meta(target_id)?;
    let parsed_cand = if target.scope.requires_global_safety() {
        parse_hotkey(candidate)?
    } else {
        parse_system_hotkey(candidate)?
    };

    for other in ALL_SHORTCUTS {
        if other.id == target_id || !target.scope.conflicts_with(other.scope) {
            continue;
        }
        let existing = get_shortcut_value(cfg, other.id).unwrap_or("");
        if existing.trim().is_empty() {
            continue;
        }
        let parsed_existing = if other.scope.requires_global_safety() {
            parse_hotkey(existing)
        } else {
            parse_system_hotkey(existing)
        };
        if let Some(pe) = parsed_existing {
            if pe.modifiers == parsed_cand.modifiers && pe.trigger == parsed_cand.trigger {
                return Some(other.label);
            }
        }
    }
    None
}

/// 判断给定键盘输入（VK + 修饰键）是否命中指定系统快捷键配置。
pub fn matches_system_key(spec: &str, vk: u32, ctrl: bool, alt: bool, shift: bool) -> bool {
    let Some(parsed) = parse_system_hotkey(spec) else {
        return false;
    };
    parsed.modifiers == HotKeyModifiers::from_flags(ctrl, alt, shift, false)
        && parsed.trigger == HotKeyTrigger::Key(vk)
}

/// 判断给定鼠标按键（中键/侧键/扩展键 + 修饰键）是否命中指定系统快捷键配置。
pub fn matches_system_mouse(
    spec: &str,
    button: MouseButtonKey,
    ctrl: bool,
    alt: bool,
    shift: bool,
) -> bool {
    let Some(parsed) = parse_system_hotkey(spec) else {
        return false;
    };
    parsed.modifiers == HotKeyModifiers::from_flags(ctrl, alt, shift, false)
        && parsed.trigger == HotKeyTrigger::Mouse(button)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_detection_respects_scopes() {
        let mut cfg = AppConfig::default();
        // 全局间互斥
        assert_eq!(
            find_shortcut_conflict(&cfg, "global_record", "F1"),
            Some("开始截图")
        );
        // 全局与系统互斥
        assert_eq!(
            find_shortcut_conflict(&cfg, "sys_copy", "F1"),
            Some("开始截图")
        );
        // 同系统截图场景互斥
        assert_eq!(
            find_shortcut_conflict(&cfg, "sys_ruler", "C"),
            Some("复制色值")
        );
        // 录屏控制与截图场景互斥会话允许复用（例如二者均可用 MouseX1）
        cfg.sys_shortcuts.ruler = "MouseX1".into();
        assert_eq!(
            find_shortcut_conflict(&cfg, "sys_rec_system_audio", "MouseX1"),
            None
        );
        // 录屏控制内部互斥
        cfg.sys_shortcuts.rec_system_audio = "MouseX1".into();
        assert_eq!(
            find_shortcut_conflict(&cfg, "sys_rec_mic_audio", "MouseX1"),
            Some("打开 / 关闭系统声音")
        );
    }

    #[test]
    fn key_and_mouse_matching_works() {
        assert!(matches_system_key(
            "Ctrl+Z",
            b'Z' as u32,
            true,
            false,
            false
        ));
        assert!(!matches_system_key(
            "Ctrl+Z",
            b'Z' as u32,
            true,
            false,
            true
        ));
        assert!(matches_system_key("Tab", 0x09, false, false, false));
        assert!(matches_system_mouse(
            "MouseMiddle",
            MouseButtonKey::Middle,
            false,
            false,
            false
        ));
        assert!(matches_system_mouse(
            "Ctrl+MouseX1",
            MouseButtonKey::X1,
            true,
            false,
            false
        ));
    }

    #[test]
    fn shortcuts_toml_roundtrip_and_legacy_migration() {
        let mut cfg = AppConfig::default();
        cfg.hotkey_capture.clear(); // 用户主动清空后应保持空串，不再静默回退 F1
        cfg.hotkey_fullscreen = "MouseMiddle".into();
        cfg.hotkey_demo_canvas = "Ctrl+MouseX1".into();
        cfg.hotkey_image_editor = "MouseBtn6".into();
        cfg.hotkey_restore_pin = "LaunchApp1".into();
        cfg.sys_shortcuts.copy = "Alt+C".into();
        cfg.sys_shortcuts.rec_system_audio = "MouseX2".into();

        let toml = cfg.to_toml_string();
        let parsed = AppConfig::from_toml_str(&toml);
        assert_eq!(parsed.hotkey_capture, "");
        assert_eq!(parsed.hotkey_fullscreen, "MouseMiddle");
        assert_eq!(parsed.hotkey_demo_canvas, "Ctrl+MouseX1");
        assert_eq!(parsed.hotkey_image_editor, "MouseBtn6");
        assert_eq!(parsed.hotkey_restore_pin, "LaunchApp1");
        assert_eq!(parsed.sys_shortcuts.copy, "Alt+C");
        assert_eq!(parsed.sys_shortcuts.rec_system_audio, "MouseX2");

        // 旧版配置已将 translate 改为 O 且无 ocr 字段时，升级后应避免默认 O 与之冲突
        let custom_trans = "shortcuts_v2 = true\n[system_shortcuts]\ntranslate = \"O\"\n";
        let upgraded_ocr = AppConfig::from_toml_str(custom_trans);
        assert_eq!(upgraded_ocr.sys_shortcuts.translate, "O");
        assert_eq!(upgraded_ocr.sys_shortcuts.ocr, "");

        // 旧版无 shortcuts_v2 标记且包含废弃 hotkey_capture_extra 与 system_shortcuts.pin 的配置应平滑迁移
        let legacy = "hotkey_capture = \"\"\nhotkey_capture_extra = \"F2|Ctrl+F1\"\nhotkey_pin = \"\"\n[system_shortcuts]\npin = \"F2\"\n";
        let migrated = AppConfig::from_toml_str(legacy);
        assert_eq!(migrated.hotkey_capture, DEFAULT_CAPTURE_HOTKEY);
        assert_eq!(migrated.hotkey_pin, DEFAULT_PIN_HOTKEY);
        assert!(shortcut_meta("sys_pin").is_none());
        assert_eq!(
            migrated.hotkey_clipboard_popup,
            DEFAULT_CLIPBOARD_POPUP_HOTKEY
        );
        assert_eq!(
            migrated.hotkey_quick_translate,
            DEFAULT_QUICK_TRANSLATE_HOTKEY
        );
    }

    #[test]
    fn quick_popups_and_extended_translation_lang_roundtrip() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.hotkey_clipboard_popup, "Alt+V");
        assert_eq!(cfg.hotkey_quick_translate, "Alt+C");

        cfg.hotkey_clipboard_popup.clear();
        cfg.hotkey_quick_translate = "Alt+T".into();
        cfg.translation_target_lang = "pt-BR".into();

        let toml = cfg.to_toml_string();
        let parsed = AppConfig::from_toml_str(&toml);
        assert_eq!(parsed.hotkey_clipboard_popup, "");
        assert_eq!(parsed.hotkey_quick_translate, "Alt+T");
        assert_eq!(parsed.translation_target_lang, "pt-BR");

        // 兼容旧配置中未写新字段时自动启用默认 Alt+V / Alt+C
        let older_v2 =
            "shortcuts_v2 = true\nhotkey_capture = \"F1\"\n[translation]\ntarget_lang = \"fr\"\n";
        let upgraded = AppConfig::from_toml_str(older_v2);
        assert_eq!(upgraded.hotkey_clipboard_popup, "Alt+V");
        assert_eq!(upgraded.hotkey_quick_translate, "Alt+C");
        assert_eq!(upgraded.translation_target_lang, "fr");
    }

    #[test]
    fn default_shortcuts_are_omitted_from_toml_and_overrides_persist() {
        let default_toml = AppConfig::default().to_toml_string();
        assert!(!default_toml.contains("hotkey_capture ="));
        assert!(!default_toml.contains("hotkey_pin ="));
        assert!(!default_toml.contains("[system_shortcuts]"));

        let mut custom = AppConfig::default();
        custom.hotkey_capture.clear();
        custom.sys_shortcuts.ocr = "Alt+O".into();
        custom.sys_shortcuts.translate.clear();
        let custom_toml = custom.to_toml_string();
        assert!(custom_toml.contains("hotkey_capture = \"\""));
        assert!(!custom_toml.contains("hotkey_pin ="));
        assert!(custom_toml.contains("[system_shortcuts]"));
        assert!(custom_toml.contains("ocr = \"Alt+O\""));
        assert!(custom_toml.contains("translate = \"\""));
        assert!(!custom_toml.contains("copy ="));

        let parsed = AppConfig::from_toml_str(&custom_toml);
        assert_eq!(parsed.hotkey_capture, "");
        assert_eq!(parsed.hotkey_pin, DEFAULT_PIN_HOTKEY);
        assert_eq!(parsed.sys_shortcuts.ocr, "Alt+O");
        assert_eq!(parsed.sys_shortcuts.translate, "");
        assert_eq!(parsed.sys_shortcuts.copy, "Ctrl+C");
    }
}
