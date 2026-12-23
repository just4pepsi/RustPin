//! 录屏开始前的屏幕中央倒计时（3 → 2 → 1）。
//!
//! 已迁移至 Slint 跨平台声明式浮窗（`ui/components/countdown.slint`），
//! 复用 `settings_ui` 的常驻 Slint UI 线程驱动显示与隐藏。

use rustpin_core::PhysicalPoint;

/// 在指定屏幕点显示（或更新）倒计时大数字。
pub fn show(remaining: u32, center: PhysicalPoint) {
    crate::settings_ui::show_countdown(remaining, center);
}

/// 关闭倒计时窗口（如有）。
pub fn hide() {
    crate::settings_ui::hide_countdown();
}
