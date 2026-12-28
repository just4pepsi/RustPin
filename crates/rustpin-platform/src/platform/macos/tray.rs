//! macOS 顶部菜单栏托盘实现（基于 `tray-icon`）。
//!
//! 菜单点击事件在阶段 3 接入统一 Slint/`winit` 事件循环后通过 `MenuEvent::receiver()` 消费。

use tray_icon::{TrayIcon, TrayIconBuilder};

use crate::error::PlatformError;
use crate::traits::{TrayHandle, TrayMenuState, WindowHandle};

pub const WM_TRAY_ICON: u32 = 0;
pub const CMD_CAPTURE: usize = 1001;
pub const CMD_EXIT: usize = 1002;
pub const CMD_PIN_CLIPBOARD: usize = 1003;
pub const CMD_RESTORE_PIN: usize = 1004;
pub const CMD_HISTORY: usize = 1006;
pub const CMD_SETTINGS: usize = 1007;
pub const CMD_TOGGLE_PINS: usize = 1008;
pub const CMD_UPDATE: usize = 1009;
pub const CMD_IGNORE_UPDATE: usize = 1010;
pub const CMD_DISABLE_UPDATE_NOTIFY: usize = 1011;
pub const CMD_DELAYED_CAPTURE_BASE: usize = 1012;
pub const CAPTURE_DELAY_SECONDS: [u32; 3] = [3, 5, 10];
pub const CMD_FULLSCREEN_CAPTURE: usize = 1015;
pub const CMD_RECORD_SCREEN: usize = 1016;
pub const CMD_DEMO_CANVAS: usize = 1017;
pub const CMD_IMAGE_EDITOR: usize = 1018;
pub const CMD_OPEN_SAVE_DIR: usize = 1019;
pub const CMD_QUICK_COPY_CAPTURE: usize = 1020;
pub const CMD_RECENT_COLOR_BASE: usize = 1100;

pub struct MacosTray {
    inner: TrayIcon,
}

impl TrayHandle for MacosTray {
    fn create(_owner: WindowHandle, tooltip: &str) -> Result<Self, PlatformError> {
        let icon = TrayIconBuilder::new()
            .with_tooltip(tooltip)
            .build()
            .map_err(|e| PlatformError::Native(e.to_string()))?;
        Ok(Self { inner: icon })
    }

    fn update_tooltip(&self, tooltip: &str) {
        let _ = self.inner.set_tooltip(Some(tooltip));
    }

    fn show_notification(&self, _title: &str, _message: &str) -> bool {
        // macOS 原生系统通知需要 .app Bundle + UNUserNotificationCenter，将在阶段 4 打包接入。
        false
    }

    fn show_context_menu(_owner: WindowHandle, _state: &TrayMenuState<'_>) {
        // macOS 菜单栏为常驻附着菜单，将在统一事件循环阶段绑定 `muda::Menu`。
    }
}
