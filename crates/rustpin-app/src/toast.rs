//! 轻量级非阻塞桌面提示浮窗（Toast）。
//!
//! 顶部提示胶囊（`TopBanner`）与右下角通知卡片（`ToastCard`）均已迁移至 Slint 跨平台声明式 UI，
//! 统一复用 `settings_ui` 的常驻 Slint 线程驱动。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::settings_ui::{self, BannerRequest, ToastAction, ToastRequest};

const DISMISS_MS: u32 = 4500;
const ACTION_DISMISS_MS: u32 = 6500;
const PILL_MS: u32 = 1600;
const COPY_FEEDBACK_MS: u32 = 1200;

/// 关闭当前正在显示的桌面提示卡片（如有）。
pub fn close_toast() {
    settings_ui::hide_toast_card();
}

/// 在主屏右下角弹出非阻塞通知卡片；若提供 `reveal_path`，点击卡片可在文件管理器中选中文件。
pub fn show_toast(title: String, subtitle: String, reveal_path: Option<PathBuf>) {
    let action = match reveal_path {
        Some(p) => ToastAction::RevealFile(p),
        None => ToastAction::None,
    };
    settings_ui::show_toast_card(ToastRequest {
        title,
        subtitle,
        action,
        dismiss_ms: DISMISS_MS,
    });
}

/// 在主屏右下角弹出可点击前往设置更新页的提示卡片。
pub fn show_update_toast(title: String, subtitle: String) {
    settings_ui::show_toast_card(ToastRequest {
        title,
        subtitle,
        action: ToastAction::OpenUpdateSettings,
        dismiss_ms: ACTION_DISMISS_MS,
    });
}

/// 在屏幕中上方弹出轻量级 Slint 提示胶囊。
pub fn show_pill_toast(text: String) {
    show_pill_toast_ms(text, PILL_MS);
}

/// 同 [`show_pill_toast`]，但可指定停留时长（毫秒）。
pub fn show_pill_toast_ms(text: String, ms: u32) {
    settings_ui::show_banner(BannerRequest::Text {
        text,
        ms,
        loading: false,
        is_success: false,
        is_error: false,
    });
}

/// 在屏幕中上方弹出带旋转加载动画的 Slint 提示胶囊（直到后续提示或隐藏替换）。
pub fn show_pill_loading(text: String) {
    settings_ui::show_banner(BannerRequest::Text {
        text,
        ms: 0,
        loading: true,
        is_success: false,
        is_error: false,
    });
}

/// 在屏幕中上方弹出带成功勾选图标的 Slint 提示胶囊。
pub fn show_pill_success(text: String) {
    settings_ui::show_banner(BannerRequest::Text {
        text,
        ms: PILL_MS,
        loading: false,
        is_success: true,
        is_error: false,
    });
}

/// 在屏幕中上方弹出带错误图标的 Slint 提示胶囊。
pub fn show_pill_error(text: String) {
    settings_ui::show_banner(BannerRequest::Text {
        text,
        ms: PILL_MS,
        loading: false,
        is_success: false,
        is_error: true,
    });
}

/// 截图成功后在屏幕中上方显示短暂的 Slint 勾选胶囊，并让鼠标继续操作底下的窗口。
pub fn show_capture_copied() {
    settings_ui::show_banner(BannerRequest::Copied {
        text: "已复制到剪贴板".into(),
        ms: COPY_FEEDBACK_MS,
    });
}

/// 在鼠标所在屏幕的中上方显示 Slint 延迟截图进度胶囊。
pub fn show_capture_delay(deadline: Instant, duration: Duration) {
    settings_ui::show_banner(BannerRequest::CaptureDelay { deadline, duration });
}

pub fn refresh_capture_delay() {
    settings_ui::refresh_banner_delay();
}

pub fn hide_pill() {
    settings_ui::hide_banner();
}

pub fn hide_capture_feedback() -> bool {
    settings_ui::hide_banner()
}
