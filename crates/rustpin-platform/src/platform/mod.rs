//! 按目标操作系统条件编译并导出唯一原生平台实现。
//!
//! 构建 Windows 包时，macOS 与 Linux 实现文件不会参与编译或链接，反之亦然。

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use self::windows::{
    HotkeyCaptureEvent, HotkeyCaptureGuard, WindowsPlatform as NativePlatform,
    CAPTURE_DELAY_SECONDS, CMD_CAPTURE, CMD_DELAYED_CAPTURE_BASE, CMD_DEMO_CANVAS,
    CMD_DISABLE_UPDATE_NOTIFY, CMD_EXIT, CMD_FULLSCREEN_CAPTURE, CMD_HISTORY, CMD_IGNORE_UPDATE,
    CMD_IMAGE_EDITOR, CMD_OPEN_SAVE_DIR, CMD_PIN_CLIPBOARD, CMD_QUICK_COPY_CAPTURE,
    CMD_RECENT_COLOR_BASE, CMD_RECORD_SCREEN, CMD_RESTORE_PIN, CMD_SETTINGS, CMD_TOGGLE_PINS,
    CMD_UPDATE, WM_TRAY_ICON,
};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use self::macos::{
    MacosPlatform as NativePlatform, CAPTURE_DELAY_SECONDS, CMD_CAPTURE, CMD_DELAYED_CAPTURE_BASE,
    CMD_DEMO_CANVAS, CMD_DISABLE_UPDATE_NOTIFY, CMD_EXIT, CMD_FULLSCREEN_CAPTURE, CMD_HISTORY,
    CMD_IGNORE_UPDATE, CMD_IMAGE_EDITOR, CMD_OPEN_SAVE_DIR, CMD_PIN_CLIPBOARD,
    CMD_QUICK_COPY_CAPTURE, CMD_RECENT_COLOR_BASE, CMD_RECORD_SCREEN, CMD_RESTORE_PIN,
    CMD_SETTINGS, CMD_TOGGLE_PINS, CMD_UPDATE, WM_TRAY_ICON,
};

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod stub;
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub use self::stub::StubPlatform as NativePlatform;

/// 当前编译目标的原生平台单例。
pub const NATIVE_PLATFORM: NativePlatform = NativePlatform;
