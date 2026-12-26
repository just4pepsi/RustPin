//! 统一历史记录中心模块。
//!
//! 历史记录已并入设置中心（`ui/pages/history_page.slint`），不再单独创建独立窗口。
//! 所有入口（托盘菜单「历史记录...」、截图蒙层快捷键）统一打开设置中心并切换至「历史记录」Tab。

use rustpin_platform::PlatformError;

/// 当前历史记录页是否处于可见状态。
pub fn is_open() -> bool {
    crate::settings_ui::history_is_open()
}

/// 数据目录迁移或新增记录后，若历史记录页当前可见则立即刷新列表。
pub fn refresh_if_open() {
    crate::settings_ui::refresh_history_if_open();
}

/// 当主题模式或系统深浅色切换时，同步刷新设置中心（含历史记录页）。
pub fn refresh_theme_if_open() {
    crate::settings_ui::refresh_history_theme_if_open();
}

/// 打开或前置设置中心并切换至「历史记录」Tab。
pub fn open_history_window() -> Result<(), PlatformError> {
    crate::controller_bus::send(crate::controller_bus::ControllerMsg::OpenHistorySettings);
    Ok(())
}
