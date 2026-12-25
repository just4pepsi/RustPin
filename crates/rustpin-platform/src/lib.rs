//! `rustpin-platform` 跨平台系统集成层。
//!
//! 对外只暴露平台无关的 Trait、数据类型与零开销门面函数；
//! 实际平台实现通过 `cfg(target_os = ...)` 在编译期选择，确保构建某一平台产物时
//! 不会下载、编译或链接其他平台的依赖与实现代码。

pub mod error;
pub mod filter;
pub mod hotkey_parse;
mod platform;
pub mod traits;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalRect};
use tracing::warn;

pub use error::PlatformError;
pub use filter::parse_file_filter;
pub use hotkey_parse::{
    format_hotkey, format_hotkey_with_meta, is_capture_hotkey_id, parse_hotkey, HotKeyModifiers,
    ParsedHotKey, DEFAULT_CAPTURE_HOTKEY, DEFAULT_PIN_HOTKEY, DEFAULT_QUICK_COPY_HOTKEY,
    DEFAULT_TOGGLE_PINS_HOTKEY, HOTKEY_CAPTURE_EXTRA_BASE_ID, HOTKEY_CAPTURE_ID,
    HOTKEY_DELAYED_CAPTURE_ID, HOTKEY_PIN_ID, HOTKEY_QUICK_COPY_ID, HOTKEY_RECORD_ID,
    HOTKEY_TOGGLE_PINS_ID, MAX_EXTRA_CAPTURE_HOTKEYS,
};
pub use platform::NativePlatform;
pub use traits::{
    ClipboardContent, ClipboardService, DialogService, DisplayService, HotKeyHandle, InstanceLock,
    Platform, SnapWindow, SystemService, TrayHandle, TrayMenuState, WindowHandle, WindowService,
};

#[cfg(target_os = "windows")]
pub use platform::{
    CAPTURE_DELAY_SECONDS, CMD_CAPTURE, CMD_DELAYED_CAPTURE_BASE, CMD_DEMO_CANVAS,
    CMD_DISABLE_UPDATE_NOTIFY, CMD_EXIT, CMD_FULLSCREEN_CAPTURE, CMD_HISTORY, CMD_IGNORE_UPDATE,
    CMD_IMAGE_EDITOR, CMD_OPEN_SAVE_DIR, CMD_PIN_CLIPBOARD, CMD_RECENT_COLOR_BASE,
    CMD_RECORD_SCREEN, CMD_RESTORE_PIN, CMD_SETTINGS, CMD_TOGGLE_PINS, CMD_UPDATE, WM_TRAY_ICON,
};

#[cfg(target_os = "macos")]
pub use platform::{
    CAPTURE_DELAY_SECONDS, CMD_CAPTURE, CMD_DELAYED_CAPTURE_BASE, CMD_DEMO_CANVAS,
    CMD_DISABLE_UPDATE_NOTIFY, CMD_EXIT, CMD_FULLSCREEN_CAPTURE, CMD_HISTORY, CMD_IGNORE_UPDATE,
    CMD_IMAGE_EDITOR, CMD_OPEN_SAVE_DIR, CMD_PIN_CLIPBOARD, CMD_RECENT_COLOR_BASE,
    CMD_RECORD_SCREEN, CMD_RESTORE_PIN, CMD_SETTINGS, CMD_TOGGLE_PINS, CMD_UPDATE, WM_TRAY_ICON,
};

/// 获取当前目标平台的零成本单例实现（实现了 [`Platform`] 及全部子 Trait）。
#[inline]
pub const fn native() -> &'static NativePlatform {
    &platform::NATIVE_PLATFORM
}

/// 跨平台单实例锁守卫（内部直接包装当前目标平台的 [`InstanceLock`] 实现）。
pub struct SingleInstance(#[allow(dead_code)] <NativePlatform as Platform>::Instance);

impl SingleInstance {
    pub fn acquire() -> Result<Self, PlatformError> {
        <NativePlatform as Platform>::Instance::acquire().map(Self)
    }
}

/// 跨平台全局热键注册守卫（内部直接包装当前目标平台的 [`HotKeyHandle`] 实现）。
pub struct HotKeyRegistration(<NativePlatform as Platform>::HotKey);

impl HotKeyRegistration {
    pub fn register_capture(owner: WindowHandle, preferred: &str) -> Result<Self, PlatformError> {
        Self::register_single(owner, HOTKEY_CAPTURE_ID, preferred, DEFAULT_CAPTURE_HOTKEY)
    }

    pub fn register_capture_extra(
        owner: WindowHandle,
        index: usize,
        spec: &str,
    ) -> Result<Self, PlatformError> {
        if index >= MAX_EXTRA_CAPTURE_HOTKEYS || spec.trim().is_empty() {
            return Err(PlatformError::HotkeyRegistrationFailed);
        }
        Self::register_spec(owner, HOTKEY_CAPTURE_EXTRA_BASE_ID + index as i32, spec)
    }

    pub fn register_quick_copy(
        owner: WindowHandle,
        preferred: &str,
    ) -> Result<Self, PlatformError> {
        Self::register_single(
            owner,
            HOTKEY_QUICK_COPY_ID,
            preferred,
            DEFAULT_QUICK_COPY_HOTKEY,
        )
    }

    pub fn register_delayed_capture(
        owner: WindowHandle,
        spec: &str,
    ) -> Result<Self, PlatformError> {
        Self::register_spec(owner, HOTKEY_DELAYED_CAPTURE_ID, spec)
    }

    pub fn register_record(owner: WindowHandle, spec: &str) -> Result<Self, PlatformError> {
        Self::register_spec(owner, HOTKEY_RECORD_ID, spec)
    }

    pub fn register_pin(owner: WindowHandle, preferred: &str) -> Result<Self, PlatformError> {
        Self::register_single(owner, HOTKEY_PIN_ID, preferred, DEFAULT_PIN_HOTKEY)
    }

    pub fn register_toggle_pins(
        owner: WindowHandle,
        preferred: &str,
    ) -> Result<Self, PlatformError> {
        Self::register_single(
            owner,
            HOTKEY_TOGGLE_PINS_ID,
            preferred,
            DEFAULT_TOGGLE_PINS_HOTKEY,
        )
    }

    fn register_single(
        owner: WindowHandle,
        id: i32,
        preferred: &str,
        default_spec: &str,
    ) -> Result<Self, PlatformError> {
        let target = preferred.trim();
        let spec = if target.is_empty() {
            default_spec
        } else {
            target
        };
        Self::register_spec(owner, id, spec)
    }

    fn register_spec(owner: WindowHandle, id: i32, spec: &str) -> Result<Self, PlatformError> {
        let Some(parsed) = parse_hotkey(spec) else {
            warn!("invalid hotkey '{spec}'");
            return Err(PlatformError::HotkeyRegistrationFailed);
        };
        <NativePlatform as Platform>::HotKey::register(owner, id, &parsed).map(Self)
    }

    pub fn id(&self) -> i32 {
        self.0.id()
    }

    pub fn label(&self) -> &str {
        self.0.label()
    }
}

/// 跨平台系统剪贴板变更监听守卫（Drop 时自动注销）。
pub struct ClipboardListener {
    owner: WindowHandle,
}

impl ClipboardListener {
    /// 启动系统剪贴板变更监听。Windows 下会向 `owner` 窗口投递 `WM_CLIPBOARDUPDATE`；
    /// macOS / Linux 等尚未接入后端的平台返回 [`PlatformError::Unsupported`]。
    pub fn start(owner: WindowHandle) -> Result<Self, PlatformError> {
        native().start_clipboard_listener(owner)?;
        Ok(Self { owner })
    }
}

impl Drop for ClipboardListener {
    fn drop(&mut self) {
        native().stop_clipboard_listener(self.owner);
    }
}

/// 跨平台系统托盘图标与菜单门面（内部直接包装当前目标平台的 [`TrayHandle`] 实现）。
pub struct TrayIcon(<NativePlatform as Platform>::Tray);

impl TrayIcon {
    pub fn create(owner: WindowHandle, tooltip: &str) -> Result<Self, PlatformError> {
        <NativePlatform as Platform>::Tray::create(owner, tooltip).map(Self)
    }

    pub fn update_tooltip(&self, tooltip: &str) {
        self.0.update_tooltip(tooltip);
    }

    pub fn show_notification(&self, title: &str, message: &str) -> bool {
        self.0.show_notification(title, message)
    }

    pub fn show_context_menu(owner: WindowHandle, state: &TrayMenuState<'_>) {
        <NativePlatform as Platform>::Tray::show_context_menu(owner, state);
    }
}

// --- 面向现有调用方的零成本门面函数 ---

#[inline]
pub fn write_image_to_clipboard(frame: &CapturedFrame) -> Result<(), PlatformError> {
    native().write_image(frame)
}

#[inline]
pub fn write_text_to_clipboard(text: &str) -> Result<(), PlatformError> {
    native().write_text(text)
}

#[inline]
pub fn read_clipboard_content() -> Result<Option<ClipboardContent>, PlatformError> {
    native().read_content()
}

#[inline]
pub fn enable_per_monitor_v2() {
    native().enable_hidpi();
}

#[inline]
pub fn enumerate_monitors() -> Result<Vec<MonitorInfo>, PlatformError> {
    native().enumerate_monitors()
}

#[inline]
pub fn enumerate_visible_windows(virtual_bounds: PhysicalRect) -> Vec<SnapWindow> {
    native().enumerate_visible_windows(virtual_bounds)
}

#[inline]
pub fn collect_window_elements(
    targets: &[(isize, PhysicalRect)],
    cancel: &AtomicBool,
) -> Vec<Vec<PhysicalRect>> {
    native().collect_window_elements(targets, cancel)
}

#[inline]
pub fn save_png_with_dialog(
    owner: WindowHandle,
    frame: &CapturedFrame,
) -> Result<Option<PathBuf>, PlatformError> {
    native().save_png(owner, frame)
}

#[inline]
pub fn pick_folder_dialog(
    owner: WindowHandle,
    title: &str,
    initial_dir: Option<&Path>,
) -> Option<PathBuf> {
    native().pick_folder(owner, title, initial_dir)
}

#[inline]
pub fn pick_file_dialog(
    owner: WindowHandle,
    title: &str,
    filter: &str,
    initial_path: Option<&Path>,
) -> Option<PathBuf> {
    native().pick_file(owner, title, filter, initial_path)
}

#[inline]
pub fn save_file_dialog(
    owner: WindowHandle,
    title: &str,
    filter: &str,
    def_ext: &str,
    default_name: &str,
    initial_dir: Option<&Path>,
) -> Option<PathBuf> {
    native().save_file(owner, title, filter, def_ext, default_name, initial_dir)
}

#[inline]
pub fn decode_image_file(path: &Path) -> Result<CapturedFrame, PlatformError> {
    native().decode_image_file(path)
}

#[inline]
pub fn trim_working_set() {
    native().trim_working_set();
}

#[inline]
pub fn local_datetime_stamp() -> String {
    native().local_datetime_stamp()
}

#[inline]
pub fn local_time_offset_secs() -> i64 {
    native().local_time_offset_secs()
}

#[inline]
pub fn default_app_data_dir() -> PathBuf {
    native().default_app_data_dir()
}

#[inline]
pub fn default_pictures_dir() -> Option<PathBuf> {
    native().default_pictures_dir()
}

#[inline]
pub fn system_prefers_dark() -> bool {
    native().system_prefers_dark()
}

#[inline]
pub fn set_auto_start(enabled: bool) -> std::io::Result<()> {
    native().set_auto_start(enabled)
}

#[inline]
pub fn reveal_in_file_manager(path: &Path) -> std::io::Result<()> {
    native().reveal_in_file_manager(path)
}

#[inline]
pub fn atomic_write_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    native().atomic_write_file(path, data)
}

#[inline]
pub fn wait_compositor_frame() {
    native().wait_compositor_frame();
}
