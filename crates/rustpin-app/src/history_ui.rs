//! 截图历史记录中心模块。
//!
//! 已迁移至 Slint 跨平台声明式 UI（`ui/history_window.slint`），
//! 复用 `settings_ui` 的常驻 Slint 线程驱动窗口生命周期与交互。

use rustpin_platform::PlatformError;

/// 当前历史记录窗口是否处于打开状态。
pub fn is_open() -> bool {
    crate::settings_ui::history_is_open()
}

/// 数据目录迁移或切换后，若历史窗口当前已打开则重新绑定至新目录并刷新视图。
pub fn refresh_if_open() {
    crate::settings_ui::refresh_history_if_open();
}

/// 当主题模式或系统深浅色切换时，同步刷新已打开的截图历史窗口。
pub fn refresh_theme_if_open() {
    crate::settings_ui::refresh_history_theme_if_open();
}

/// 打开或前置 Slint 缩略图截图历史中心。
pub fn open_history_window() -> Result<(), PlatformError> {
    crate::settings_ui::open_history_window()
}
