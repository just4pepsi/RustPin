//! 平台无关的应用主控事件模型与 ID 映射层。
//!
//! 将 Windows `WM_HOTKEY` / `WM_COMMAND` 与未来 macOS `GlobalHotKeyEvent` / `MenuEvent`
//! 统一收敛为 [`AppEvent`]，以便阶段 3 切换至 Slint/`winit` 统一事件循环时直接复用主控分发逻辑。

use rustpin_platform::{
    CAPTURE_DELAY_SECONDS, CMD_CAPTURE, CMD_DELAYED_CAPTURE_BASE, CMD_DEMO_CANVAS,
    CMD_DISABLE_UPDATE_NOTIFY, CMD_EXIT, CMD_FULLSCREEN_CAPTURE, CMD_HISTORY, CMD_IGNORE_UPDATE,
    CMD_IMAGE_EDITOR, CMD_OPEN_SAVE_DIR, CMD_PIN_CLIPBOARD, CMD_QUICK_COPY_CAPTURE,
    CMD_RECENT_COLOR_BASE, CMD_RECORD_SCREEN, CMD_RESTORE_PIN, CMD_SETTINGS, CMD_TOGGLE_PINS,
    CMD_UPDATE, HOTKEY_CAPTURE_ID, HOTKEY_CLIPBOARD_POPUP_ID, HOTKEY_DELAYED_CAPTURE_ID,
    HOTKEY_DEMO_CANVAS_ID, HOTKEY_FULLSCREEN_ID, HOTKEY_IMAGE_EDITOR_ID, HOTKEY_OPEN_HISTORY_ID,
    HOTKEY_PIN_ID, HOTKEY_QUICK_COPY_ID, HOTKEY_QUICK_TRANSLATE_ID, HOTKEY_RECORD_ID,
    HOTKEY_RESTORE_PIN_ID, HOTKEY_TOGGLE_PINS_ID,
};

/// 跨平台主控制器事件枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEvent {
    StartCapture,
    QuickCopyCapture,
    DelayedCapture(u32),
    CaptureFullscreen,
    RecordScreen,
    DemoCanvas,
    OpenImageEditor,
    PinClipboard,
    TogglePinsVisibility,
    RestoreLastPin,
    CopyRecentColor(usize),
    OpenHistory,
    OpenClipboardPopup,
    OpenQuickTranslate,
    OpenSaveDir,
    OpenSettings,
    OpenUpdateSettings,
    IgnoreUpdate,
    DisableUpdateNotify,
    Exit,
}

/// 将全局快捷键 ID 映射为平台无关的 [`AppEvent`]。
pub fn hotkey_id_to_event(id: i32) -> Option<AppEvent> {
    match id {
        HOTKEY_CAPTURE_ID => Some(AppEvent::StartCapture),
        HOTKEY_QUICK_COPY_ID => Some(AppEvent::QuickCopyCapture),
        HOTKEY_DELAYED_CAPTURE_ID => Some(AppEvent::DelayedCapture(CAPTURE_DELAY_SECONDS[0])),
        HOTKEY_FULLSCREEN_ID => Some(AppEvent::CaptureFullscreen),
        HOTKEY_RECORD_ID => Some(AppEvent::RecordScreen),
        HOTKEY_DEMO_CANVAS_ID => Some(AppEvent::DemoCanvas),
        HOTKEY_IMAGE_EDITOR_ID => Some(AppEvent::OpenImageEditor),
        HOTKEY_PIN_ID => Some(AppEvent::PinClipboard),
        HOTKEY_TOGGLE_PINS_ID => Some(AppEvent::TogglePinsVisibility),
        HOTKEY_RESTORE_PIN_ID => Some(AppEvent::RestoreLastPin),
        HOTKEY_OPEN_HISTORY_ID => Some(AppEvent::OpenHistory),
        HOTKEY_CLIPBOARD_POPUP_ID => Some(AppEvent::OpenClipboardPopup),
        HOTKEY_QUICK_TRANSLATE_ID => Some(AppEvent::OpenQuickTranslate),
        _ => None,
    }
}

/// 将系统托盘菜单命令 ID 映射为平台无关的 [`AppEvent`]。
pub fn tray_command_to_event(cmd: usize) -> Option<AppEvent> {
    match cmd {
        CMD_CAPTURE => Some(AppEvent::StartCapture),
        CMD_QUICK_COPY_CAPTURE => Some(AppEvent::QuickCopyCapture),
        c if (CMD_DELAYED_CAPTURE_BASE..CMD_DELAYED_CAPTURE_BASE + CAPTURE_DELAY_SECONDS.len())
            .contains(&c) =>
        {
            Some(AppEvent::DelayedCapture(
                CAPTURE_DELAY_SECONDS[c - CMD_DELAYED_CAPTURE_BASE],
            ))
        }
        CMD_FULLSCREEN_CAPTURE => Some(AppEvent::CaptureFullscreen),
        CMD_RECORD_SCREEN => Some(AppEvent::RecordScreen),
        CMD_DEMO_CANVAS => Some(AppEvent::DemoCanvas),
        CMD_IMAGE_EDITOR => Some(AppEvent::OpenImageEditor),
        CMD_PIN_CLIPBOARD => Some(AppEvent::PinClipboard),
        CMD_TOGGLE_PINS => Some(AppEvent::TogglePinsVisibility),
        CMD_RESTORE_PIN => Some(AppEvent::RestoreLastPin),
        c if (CMD_RECENT_COLOR_BASE..CMD_RECENT_COLOR_BASE + 10).contains(&c) => {
            Some(AppEvent::CopyRecentColor(c - CMD_RECENT_COLOR_BASE))
        }
        CMD_HISTORY => Some(AppEvent::OpenHistory),
        CMD_OPEN_SAVE_DIR => Some(AppEvent::OpenSaveDir),
        CMD_SETTINGS => Some(AppEvent::OpenSettings),
        CMD_UPDATE => Some(AppEvent::OpenUpdateSettings),
        CMD_IGNORE_UPDATE => Some(AppEvent::IgnoreUpdate),
        CMD_DISABLE_UPDATE_NOTIFY => Some(AppEvent::DisableUpdateNotify),
        CMD_EXIT => Some(AppEvent::Exit),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_and_record_hotkey_mappings_match() {
        assert_eq!(
            hotkey_id_to_event(HOTKEY_RECORD_ID),
            Some(AppEvent::RecordScreen)
        );
        assert_eq!(
            hotkey_id_to_event(HOTKEY_CLIPBOARD_POPUP_ID),
            Some(AppEvent::OpenClipboardPopup)
        );
        assert_eq!(
            hotkey_id_to_event(HOTKEY_QUICK_TRANSLATE_ID),
            Some(AppEvent::OpenQuickTranslate)
        );
        assert_eq!(
            tray_command_to_event(CMD_FULLSCREEN_CAPTURE),
            Some(AppEvent::CaptureFullscreen)
        );
        assert_eq!(
            tray_command_to_event(CMD_RECORD_SCREEN),
            Some(AppEvent::RecordScreen)
        );
        assert_eq!(
            tray_command_to_event(CMD_DEMO_CANVAS),
            Some(AppEvent::DemoCanvas)
        );
        assert_eq!(
            tray_command_to_event(CMD_IMAGE_EDITOR),
            Some(AppEvent::OpenImageEditor)
        );
        assert_eq!(
            tray_command_to_event(CMD_OPEN_SAVE_DIR),
            Some(AppEvent::OpenSaveDir)
        );
    }
}
