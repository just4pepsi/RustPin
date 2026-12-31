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
    format_hotkey, format_hotkey_display, format_hotkey_with_meta, format_mouse_hotkey,
    format_system_hotkey, parse_hotkey, parse_system_hotkey, HotKeyModifiers, HotKeyTrigger,
    MouseButtonKey, ParsedHotKey, DEFAULT_CAPTURE_HOTKEY, DEFAULT_CLIPBOARD_POPUP_HOTKEY,
    DEFAULT_PIN_HOTKEY, DEFAULT_QUICK_COPY_HOTKEY, DEFAULT_QUICK_TRANSLATE_HOTKEY,
    DEFAULT_TOGGLE_PINS_HOTKEY, HOTKEY_CAPTURE_ID, HOTKEY_CLIPBOARD_POPUP_ID,
    HOTKEY_DELAYED_CAPTURE_ID, HOTKEY_DEMO_CANVAS_ID, HOTKEY_FULLSCREEN_ID, HOTKEY_IMAGE_EDITOR_ID,
    HOTKEY_OPEN_HISTORY_ID, HOTKEY_PIN_ID, HOTKEY_QUICK_COPY_ID, HOTKEY_QUICK_TRANSLATE_ID,
    HOTKEY_RECORD_ID, HOTKEY_REC_ANNOTATE_ID, HOTKEY_REC_HUD_ID, HOTKEY_REC_MIC_AUDIO_ID,
    HOTKEY_REC_PAUSE_ID, HOTKEY_REC_SYS_AUDIO_ID, HOTKEY_REC_TOGGLE_ID, HOTKEY_RESTORE_PIN_ID,
    HOTKEY_TOGGLE_PINS_ID,
};
pub use platform::NativePlatform;
#[cfg(target_os = "windows")]
pub use platform::{HotkeyCaptureEvent, HotkeyCaptureGuard};
pub use traits::{
    AutoStartMode, ClipboardContent, ClipboardService, DialogService, DisplayService, HotKeyHandle,
    InstanceLock, Platform, SnapWindow, SystemService, TrayHandle, TrayMenuState, WindowHandle,
    WindowService,
};

#[cfg(target_os = "windows")]
pub use platform::{
    CAPTURE_DELAY_SECONDS, CMD_CAPTURE, CMD_DELAYED_CAPTURE_BASE, CMD_DEMO_CANVAS,
    CMD_DISABLE_UPDATE_NOTIFY, CMD_EXIT, CMD_FULLSCREEN_CAPTURE, CMD_HISTORY, CMD_IGNORE_UPDATE,
    CMD_IMAGE_EDITOR, CMD_OPEN_SAVE_DIR, CMD_PIN_CLIPBOARD, CMD_QUICK_COPY_CAPTURE,
    CMD_RECENT_COLOR_BASE, CMD_RECORD_SCREEN, CMD_RESTORE_PIN, CMD_SETTINGS, CMD_TOGGLE_PINS,
    CMD_UPDATE, WM_TRAY_ICON,
};

#[cfg(target_os = "macos")]
pub use platform::{
    CAPTURE_DELAY_SECONDS, CMD_CAPTURE, CMD_DELAYED_CAPTURE_BASE, CMD_DEMO_CANVAS,
    CMD_DISABLE_UPDATE_NOTIFY, CMD_EXIT, CMD_FULLSCREEN_CAPTURE, CMD_HISTORY, CMD_IGNORE_UPDATE,
    CMD_IMAGE_EDITOR, CMD_OPEN_SAVE_DIR, CMD_PIN_CLIPBOARD, CMD_QUICK_COPY_CAPTURE,
    CMD_RECENT_COLOR_BASE, CMD_RECORD_SCREEN, CMD_RESTORE_PIN, CMD_SETTINGS, CMD_TOGGLE_PINS,
    CMD_UPDATE, WM_TRAY_ICON,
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
    /// 按指定 ID 与快捷键文本注册全局热键（文本为空直接返回 `Err`，不静默回退默认值）。
    pub fn register_by_id(owner: WindowHandle, id: i32, spec: &str) -> Result<Self, PlatformError> {
        let Some(parsed) = parse_hotkey(spec) else {
            warn!("invalid hotkey '{spec}'");
            return Err(PlatformError::HotkeyRegistrationFailed);
        };
        <NativePlatform as Platform>::HotKey::register(owner, id, &parsed).map(Self)
    }

    /// 若 `spec` 非空则注册，留空返回 `Ok(None)` 表示用户已显式清空解绑。
    pub fn register_optional(
        owner: WindowHandle,
        id: i32,
        spec: &str,
    ) -> Result<Option<Self>, PlatformError> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        Self::register_by_id(owner, id, trimmed).map(Some)
    }

    pub fn id(&self) -> i32 {
        self.0.id()
    }

    pub fn label(&self) -> &str {
        self.0.label()
    }

    /// 返回面向 UI / 托盘菜单展示的可读快捷键名称（如 `鼠标中键`、`Ctrl+鼠标侧键1`）。
    pub fn display_label(&self) -> String {
        format_hotkey_display(self.0.label())
    }
}

/// 非 Windows 平台的快捷键实时捕获占位类型（保持跨平台编译兼容）。
#[cfg(not(target_os = "windows"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyCaptureEvent {
    Key {
        vk: u16,
        ctrl: bool,
        alt: bool,
        shift: bool,
    },
    Mouse {
        button: MouseButtonKey,
        ctrl: bool,
        alt: bool,
        shift: bool,
    },
    Clear,
    Cancel,
}

#[cfg(not(target_os = "windows"))]
pub struct HotkeyCaptureGuard;

#[cfg(not(target_os = "windows"))]
impl HotkeyCaptureGuard {
    pub fn start(_callback: impl Fn(HotkeyCaptureEvent) + Send + Sync + 'static) -> Self {
        Self
    }
}

/// 启动底层实时按键/鼠标捕获（用于设置中心快捷键录制，Drop 返回值即停止）。
pub fn start_hotkey_capture(
    callback: impl Fn(HotkeyCaptureEvent) + Send + Sync + 'static,
) -> HotkeyCaptureGuard {
    HotkeyCaptureGuard::start(callback)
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

    pub fn set_icon_rgba(&mut self, width: u32, height: u32, rgba: Option<&[u8]>) -> bool {
        self.0.set_icon_rgba(width, height, rgba)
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

/// 尝试抓取当前前台窗口中鼠标划选的文本（优先无侵入 UIA，必要时静默模拟 Ctrl+C 并还原剪贴板）。
#[inline]
pub fn capture_selected_text() -> Option<String> {
    native().capture_selected_text()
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

/// 仅弹出原生 PNG 保存路径选择对话框，不执行编码或落盘。
#[inline]
pub fn pick_save_png_path(owner: WindowHandle) -> Result<Option<PathBuf>, PlatformError> {
    native().pick_save_png_path(owner)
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
pub fn set_auto_start(mode: AutoStartMode) -> std::io::Result<()> {
    native().set_auto_start(mode)
}

#[inline]
pub fn auto_start_needs_sync(expected_mode: AutoStartMode, recorded_exe: &str) -> bool {
    native().auto_start_needs_sync(expected_mode, recorded_exe)
}

#[inline]
pub fn is_process_elevated() -> bool {
    native().is_process_elevated()
}

#[inline]
pub fn is_builtin_admin_account() -> bool {
    native().is_builtin_admin_account()
}

#[inline]
pub fn spawn_elevated(args: &str) -> std::io::Result<bool> {
    native().spawn_elevated(args)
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

#[inline]
pub fn is_user_busy_or_fullscreen() -> bool {
    native().is_user_busy_or_fullscreen()
}
