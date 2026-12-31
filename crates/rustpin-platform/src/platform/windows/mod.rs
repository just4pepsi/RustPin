//! Windows 平台具体实现（Win32 / DWM / UIA / Shell）。

mod autostart;
mod clipboard;
mod dpi;
mod hotkey;
mod image_decode;
mod instance;
mod memory;
mod monitor;
mod save;
mod selection;
mod system;
mod tray;
mod window;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalRect};
use windows::Win32::Foundation::HWND;

use crate::error::PlatformError;
use crate::traits::{
    AutoStartMode, ClipboardContent, ClipboardService, DialogService, DisplayService, Platform,
    SnapWindow, SystemService, WindowHandle, WindowService,
};

pub use hotkey::{HotkeyCaptureEvent, HotkeyCaptureGuard, WinHotKey};
pub use instance::SingleInstance as WinInstance;
pub use tray::{
    TrayIcon as WinTrayIcon, CAPTURE_DELAY_SECONDS, CMD_CAPTURE, CMD_DELAYED_CAPTURE_BASE,
    CMD_DEMO_CANVAS, CMD_DISABLE_UPDATE_NOTIFY, CMD_EXIT, CMD_FULLSCREEN_CAPTURE, CMD_HISTORY,
    CMD_IGNORE_UPDATE, CMD_IMAGE_EDITOR, CMD_OPEN_SAVE_DIR, CMD_PIN_CLIPBOARD,
    CMD_QUICK_COPY_CAPTURE, CMD_RECENT_COLOR_BASE, CMD_RECORD_SCREEN, CMD_RESTORE_PIN,
    CMD_SETTINGS, CMD_TOGGLE_PINS, CMD_UPDATE, WM_TRAY_ICON,
};

/// 将平台无关的 [`WindowHandle`] 还原为 Win32 `HWND`。
#[inline]
pub(crate) const fn to_hwnd(handle: WindowHandle) -> HWND {
    HWND(handle.as_raw() as *mut core::ffi::c_void)
}

/// Windows 平台实现类型（零尺寸类型，无运行时分发开销）。
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsPlatform;

impl ClipboardService for WindowsPlatform {
    fn write_image(&self, frame: &CapturedFrame) -> Result<(), PlatformError> {
        clipboard::write_image_to_clipboard(frame)
    }

    fn write_text(&self, text: &str) -> Result<(), PlatformError> {
        clipboard::write_text_to_clipboard(text)
    }

    fn read_content(&self) -> Result<Option<ClipboardContent>, PlatformError> {
        clipboard::read_clipboard_content()
    }

    fn start_clipboard_listener(&self, owner: WindowHandle) -> Result<(), PlatformError> {
        clipboard::start_clipboard_listener(to_hwnd(owner))
    }

    fn stop_clipboard_listener(&self, owner: WindowHandle) {
        clipboard::stop_clipboard_listener(to_hwnd(owner));
    }

    fn capture_selected_text(&self) -> Option<String> {
        selection::capture_selected_text()
    }
}

impl DialogService for WindowsPlatform {
    fn pick_save_png_path(&self, owner: WindowHandle) -> Result<Option<PathBuf>, PlatformError> {
        save::pick_save_png_path(to_hwnd(owner))
    }

    fn save_png(
        &self,
        owner: WindowHandle,
        frame: &CapturedFrame,
    ) -> Result<Option<PathBuf>, PlatformError> {
        save::save_png_with_dialog(to_hwnd(owner), frame)
    }

    fn pick_folder(
        &self,
        owner: WindowHandle,
        title: &str,
        initial_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        save::pick_folder_dialog(to_hwnd(owner), title, initial_dir)
    }

    fn pick_file(
        &self,
        owner: WindowHandle,
        title: &str,
        filter: &str,
        initial_path: Option<&Path>,
    ) -> Option<PathBuf> {
        save::pick_file_dialog(to_hwnd(owner), title, filter, initial_path)
    }

    fn save_file(
        &self,
        owner: WindowHandle,
        title: &str,
        filter: &str,
        def_ext: &str,
        default_name: &str,
        initial_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        save::save_file_dialog(
            to_hwnd(owner),
            title,
            filter,
            def_ext,
            default_name,
            initial_dir,
        )
    }

    fn decode_image_file(&self, path: &Path) -> Result<CapturedFrame, PlatformError> {
        image_decode::decode_image_file(path)
    }
}

impl DisplayService for WindowsPlatform {
    fn enable_hidpi(&self) {
        dpi::enable_per_monitor_v2();
    }

    fn enumerate_monitors(&self) -> Result<Vec<MonitorInfo>, PlatformError> {
        monitor::enumerate_monitors()
    }
}

impl WindowService for WindowsPlatform {
    fn enumerate_visible_windows(&self, virtual_bounds: PhysicalRect) -> Vec<SnapWindow> {
        window::enumerate_visible_windows(virtual_bounds)
    }

    fn collect_window_elements(
        &self,
        targets: &[(isize, PhysicalRect)],
        cancel: &AtomicBool,
    ) -> Vec<Vec<PhysicalRect>> {
        window::collect_window_elements(targets, cancel)
    }
}

impl SystemService for WindowsPlatform {
    fn trim_working_set(&self) {
        memory::trim_working_set();
    }

    fn local_datetime_stamp(&self) -> String {
        save::local_datetime_stamp()
    }

    fn local_time_offset_secs(&self) -> i64 {
        system::local_time_offset_secs()
    }

    fn default_app_data_dir(&self) -> PathBuf {
        system::default_app_data_dir()
    }

    fn default_pictures_dir(&self) -> Option<PathBuf> {
        system::default_pictures_dir()
    }

    fn system_prefers_dark(&self) -> bool {
        system::system_prefers_dark()
    }

    fn set_auto_start(&self, mode: AutoStartMode) -> std::io::Result<()> {
        autostart::set_auto_start(mode)
    }

    fn auto_start_needs_sync(&self, expected_mode: AutoStartMode, recorded_exe: &str) -> bool {
        autostart::auto_start_needs_sync(expected_mode, recorded_exe)
    }

    fn is_process_elevated(&self) -> bool {
        autostart::is_process_elevated()
    }

    fn is_builtin_admin_account(&self) -> bool {
        autostart::is_builtin_admin_account()
    }

    fn spawn_elevated(&self, args: &str) -> std::io::Result<bool> {
        autostart::spawn_elevated(args)
    }

    fn reveal_in_file_manager(&self, path: &Path) -> std::io::Result<()> {
        system::reveal_in_file_manager(path)
    }

    fn atomic_write_file(&self, path: &Path, data: &[u8]) -> std::io::Result<()> {
        system::atomic_write_file(path, data)
    }

    fn wait_compositor_frame(&self) {
        system::wait_compositor_frame();
    }

    fn is_user_busy_or_fullscreen(&self) -> bool {
        system::is_user_busy_or_fullscreen()
    }
}

impl Platform for WindowsPlatform {
    type Instance = WinInstance;
    type HotKey = WinHotKey;
    type Tray = WinTrayIcon;

    fn name(&self) -> &'static str {
        "windows"
    }
}
