//! 设置中心模块（已迁移至 Slint 跨平台声明式 UI）。
//!
//! 对外保持与原 Win32 自绘设置中心完全一致的接口，内部由 [`slint_bridge`] 在独立线程运行
//! `ui/settings.slint`，并通过 [`WM_SETTINGS_APPLY`] 将配置变更安全回传主线程。

mod slint_bridge;

use rustpin_platform::PlatformError;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::WM_USER;

use crate::config::AppConfig;

/// 设置页内检查更新导致新版本状态变化时，通知主控制器刷新托盘提示。
pub const WM_UPDATE_STATE_CHANGED: u32 = WM_USER + 142;
/// Slint 设置窗口提交配置变更时，通知主线程执行 `apply_config`。
pub const WM_SETTINGS_APPLY: u32 = WM_USER + 143;

/// 当前实际成功注册的全局热键标签快照。
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct ActiveHotkeys {
    pub capture: String,
    pub capture_extra: Vec<Option<String>>,
    pub quick_copy: Option<String>,
    pub delayed_capture: Option<String>,
    pub pin: Option<String>,
    pub toggle_pins: Option<String>,
}

pub fn set_controller_hwnd(hwnd: HWND) {
    slint_bridge::set_controller_hwnd(hwnd);
}

pub fn refresh_theme_if_open() {
    slint_bridge::refresh_theme_if_open();
}

pub fn refresh_update_badge() {
    slint_bridge::refresh_update_badge();
}

pub fn sync_external_update_prefs(auto_check_update: bool, ignored_version: &str) {
    slint_bridge::sync_external_update_prefs(auto_check_update, ignored_version);
}

pub fn sync_update_metadata(config: &AppConfig) {
    slint_bridge::sync_update_metadata(config);
}

pub fn update_is_busy() -> bool {
    slint_bridge::update_is_busy()
}

/// 当前设置中心窗口是否处于打开状态。
pub fn is_open() -> bool {
    slint_bridge::is_open()
}

/// 当前设置中心是否正在录制全局快捷键。
pub fn is_recording_hotkey() -> bool {
    slint_bridge::is_recording_hotkey()
}

/// 主线程收到 [`WM_SETTINGS_APPLY`] 时调用，应用所有待保存配置。
pub fn handle_apply_message() {
    slint_bridge::handle_apply_message();
}

/// 顶部居中 Slint 悬浮提示胶囊请求类型。
#[derive(Debug, Clone)]
pub enum BannerRequest {
    Text {
        text: String,
        ms: u32,
        loading: bool,
        is_success: bool,
        is_error: bool,
    },
    Copied {
        text: String,
        ms: u32,
    },
    CaptureDelay {
        deadline: std::time::Instant,
        duration: std::time::Duration,
    },
}

pub fn show_banner(req: BannerRequest) {
    slint_bridge::show_banner(req);
}

pub fn refresh_banner_delay() {
    slint_bridge::refresh_banner_delay();
}

pub fn hide_banner() -> bool {
    slint_bridge::hide_banner()
}

/// 打开或前置 Slint 设置中心窗口。
pub fn open_settings_window(
    current: &AppConfig,
    active_hotkeys: ActiveHotkeys,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    slint_bridge::open_window(current, active_hotkeys, 0, on_saved)
}

/// 打开 Slint 设置中心并直接定位至“关于”页。
pub fn open_settings_about(
    current: &AppConfig,
    active_hotkeys: ActiveHotkeys,
    _auto_start_update: bool,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    slint_bridge::open_window(current, active_hotkeys, 5, on_saved)
}
