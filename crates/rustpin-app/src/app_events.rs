//! 平台无关的应用主控事件模型与 ID 映射层。
//!
//! 将 Windows `WM_HOTKEY` / `WM_COMMAND` 与未来 macOS `GlobalHotKeyEvent` / `MenuEvent`
//! 统一收敛为 [`AppEvent`]，以便阶段 3 切换至 Slint/`winit` 统一事件循环时直接复用主控分发逻辑。

use rustpin_platform::{
    is_capture_hotkey_id, CAPTURE_DELAY_SECONDS, CMD_CAPTURE, CMD_DELAYED_CAPTURE_BASE,
    CMD_DISABLE_UPDATE_NOTIFY, CMD_EXIT, CMD_HISTORY, CMD_IGNORE_UPDATE, CMD_PIN_CLIPBOARD,
    CMD_RECENT_COLOR_BASE, CMD_RESTORE_PIN, CMD_SETTINGS, CMD_TOGGLE_PINS, CMD_UNTHRU_PINS,
    CMD_UPDATE, HOTKEY_DELAYED_CAPTURE_ID, HOTKEY_PIN_ID, HOTKEY_QUICK_COPY_ID,
    HOTKEY_TOGGLE_PINS_ID,
};

/// 跨平台主控制器事件枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEvent {
    StartCapture,
    QuickCopyCapture,
    DelayedCapture(u32),
    PinClipboard,
    TogglePinsVisibility,
    RestoreLastPin,
    DisableAllClickThrough,
    CopyRecentColor(usize),
    OpenHistory,
    OpenSettings,
    OpenUpdateSettings,
    IgnoreUpdate,
    DisableUpdateNotify,
    Exit,
}

/// 将全局快捷键 ID 映射为平台无关的 [`AppEvent`]。
pub fn hotkey_id_to_event(id: i32) -> Option<AppEvent> {
    if is_capture_hotkey_id(id) {
        return Some(AppEvent::StartCapture);
    }
    match id {
        HOTKEY_QUICK_COPY_ID => Some(AppEvent::QuickCopyCapture),
        HOTKEY_DELAYED_CAPTURE_ID => Some(AppEvent::DelayedCapture(CAPTURE_DELAY_SECONDS[0])),
        HOTKEY_PIN_ID => Some(AppEvent::PinClipboard),
        HOTKEY_TOGGLE_PINS_ID => Some(AppEvent::TogglePinsVisibility),
        _ => None,
    }
}

/// 将系统托盘菜单命令 ID 映射为平台无关的 [`AppEvent`]。
pub fn tray_command_to_event(cmd: usize) -> Option<AppEvent> {
    match cmd {
        CMD_CAPTURE => Some(AppEvent::StartCapture),
        c if (CMD_DELAYED_CAPTURE_BASE..CMD_DELAYED_CAPTURE_BASE + CAPTURE_DELAY_SECONDS.len())
            .contains(&c) =>
        {
            Some(AppEvent::DelayedCapture(
                CAPTURE_DELAY_SECONDS[c - CMD_DELAYED_CAPTURE_BASE],
            ))
        }
        CMD_PIN_CLIPBOARD => Some(AppEvent::PinClipboard),
        CMD_TOGGLE_PINS => Some(AppEvent::TogglePinsVisibility),
        CMD_RESTORE_PIN => Some(AppEvent::RestoreLastPin),
        CMD_UNTHRU_PINS => Some(AppEvent::DisableAllClickThrough),
        c if (CMD_RECENT_COLOR_BASE..CMD_RECENT_COLOR_BASE + 10).contains(&c) => {
            Some(AppEvent::CopyRecentColor(c - CMD_RECENT_COLOR_BASE))
        }
        CMD_HISTORY => Some(AppEvent::OpenHistory),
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
    use rustpin_platform::{HOTKEY_CAPTURE_EXTRA_BASE_ID, HOTKEY_CAPTURE_ID};

    #[test]
    fn maps_hotkey_ids_to_app_events() {
        assert_eq!(
            hotkey_id_to_event(HOTKEY_CAPTURE_ID),
            Some(AppEvent::StartCapture)
        );
        assert_eq!(
            hotkey_id_to_event(HOTKEY_CAPTURE_EXTRA_BASE_ID),
            Some(AppEvent::StartCapture)
        );
        assert_eq!(
            hotkey_id_to_event(HOTKEY_QUICK_COPY_ID),
            Some(AppEvent::QuickCopyCapture)
        );
        assert_eq!(
            hotkey_id_to_event(HOTKEY_DELAYED_CAPTURE_ID),
            Some(AppEvent::DelayedCapture(CAPTURE_DELAY_SECONDS[0]))
        );
        assert_eq!(
            hotkey_id_to_event(HOTKEY_PIN_ID),
            Some(AppEvent::PinClipboard)
        );
        assert_eq!(
            hotkey_id_to_event(HOTKEY_TOGGLE_PINS_ID),
            Some(AppEvent::TogglePinsVisibility)
        );
        assert_eq!(hotkey_id_to_event(9999), None);
    }

    #[test]
    fn maps_tray_commands_to_app_events() {
        assert_eq!(
            tray_command_to_event(CMD_CAPTURE),
            Some(AppEvent::StartCapture)
        );
        assert_eq!(
            tray_command_to_event(CMD_DELAYED_CAPTURE_BASE + 1),
            Some(AppEvent::DelayedCapture(CAPTURE_DELAY_SECONDS[1]))
        );
        assert_eq!(
            tray_command_to_event(CMD_RECENT_COLOR_BASE + 3),
            Some(AppEvent::CopyRecentColor(3))
        );
        assert_eq!(tray_command_to_event(CMD_EXIT), Some(AppEvent::Exit));
        assert_eq!(tray_command_to_event(99999), None);
    }
}
