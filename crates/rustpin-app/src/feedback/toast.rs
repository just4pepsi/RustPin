//! 轻量级非阻塞桌面提示浮窗（Toast）。
//!
//! 顶部提示胶囊（`TopBanner`）与右下角通知卡片（`ToastCard`）均已迁移至 Slint 跨平台声明式 UI，
//! 统一复用 `settings_ui` 的常驻 Slint 线程驱动。
//! 顶部轻量成功通知（`show_pill_success` / `show_capture_copied`）统一按 [`NotificationMode`] 路由：
//! 静默忽略、托盘居中对勾或顶部胶囊；右下角动作卡片（`show_toast` / `show_update_toast`）、
//! 错误警告与加载/倒计时状态始终保持原有方式展示。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use crate::config::NotificationMode;
use crate::controller_bus::{self, ControllerMsg};
use crate::settings_ui::{self, BannerRequest, ToastAction, ToastRequest};

const DISMISS_MS: u32 = 4500;
const UPDATE_DISMISS_MS: u32 = 10_000;
const PILL_MS: u32 = 1600;
const COPY_FEEDBACK_MS: u32 = 1200;
const TRAY_CHECK_COPY_MS: u32 = 1600;
const TRAY_CHECK_PILL_MS: u32 = 1800;

static CURRENT_NOTIFY_MODE: AtomicU8 = AtomicU8::new(NotificationMode::Popup as u8);

/// 同步当前生效的常规成功/完成通知方式。
pub fn set_notification_mode(mode: NotificationMode) {
    CURRENT_NOTIFY_MODE.store(mode.as_u8(), Ordering::Relaxed);
}

/// 读取当前生效的常规成功/完成通知方式。
pub fn current_notification_mode() -> NotificationMode {
    NotificationMode::from_u8(CURRENT_NOTIFY_MODE.load(Ordering::Relaxed))
}

fn format_tooltip_hint(title: &str, subtitle: &str) -> String {
    let t = title.trim();
    let s = subtitle.trim();
    if s.is_empty() {
        format!("RustPin · {t}")
    } else {
        format!("RustPin · {t}：{s}")
    }
}

fn flash_tray_check(duration_ms: u32, tooltip_hint: Option<String>) {
    controller_bus::send(ControllerMsg::TrayFlashCheck {
        duration_ms,
        tooltip_hint,
    });
}

/// 关闭当前正在显示的桌面提示卡片（如有）。
pub fn close_toast() {
    settings_ui::hide_toast_card();
}

/// 在主屏右下角弹出非阻塞通知卡片（保留给可点击定位文件、版本更新与重要失败等动作型通知）。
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
        version_tag: None,
    });
}

/// 按指定模式立即触发一次轻量通知效果预览（供设置中心「预览效果」按钮调用）。
pub fn preview_notification(mode: NotificationMode) {
    match mode {
        NotificationMode::Silent => {}
        NotificationMode::IconCheck => {
            flash_tray_check(
                TRAY_CHECK_PILL_MS,
                Some(format_tooltip_hint("通知预览", "已完成")),
            );
        }
        NotificationMode::Popup => {
            settings_ui::show_banner(BannerRequest::Copied {
                text: "通知预览：弹窗通知已启用".into(),
                ms: PILL_MS,
            });
        }
    }
}

/// 在主屏右下角弹出带摘要与快捷操作（立即更新/查看详情/跳过）的新版本升级卡片。
pub fn show_update_toast(version_tag: String, subtitle: String) {
    settings_ui::show_toast_card(ToastRequest {
        title: "发现新版本".into(),
        subtitle,
        action: ToastAction::OpenUpdateSettings,
        dismiss_ms: UPDATE_DISMISS_MS,
        version_tag: Some(version_tag),
    });
}

/// 在屏幕中上方弹出带旋转加载动画的 Slint 提示胶囊（可指定最大停留时长，避免异常时常驻）。
pub fn show_pill_loading_ms(text: String, ms: u32) {
    settings_ui::show_banner(BannerRequest::Text {
        text,
        ms,
        loading: true,
        is_success: false,
        is_error: false,
    });
}

/// 按当前通知方式展示常规成功提示。
pub fn show_pill_success(text: String) {
    match current_notification_mode() {
        NotificationMode::Silent => {}
        NotificationMode::IconCheck => {
            flash_tray_check(TRAY_CHECK_PILL_MS, Some(format_tooltip_hint(&text, "")));
        }
        NotificationMode::Popup => {
            settings_ui::show_banner(BannerRequest::Text {
                text,
                ms: PILL_MS,
                loading: false,
                is_success: true,
                is_error: false,
            });
        }
    }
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

/// 截图复制成功后按当前通知方式提示（弹窗模式下显示顶部勾选胶囊并穿透鼠标）。
pub fn show_capture_copied() {
    match current_notification_mode() {
        NotificationMode::Silent => {}
        NotificationMode::IconCheck => {
            flash_tray_check(
                TRAY_CHECK_COPY_MS,
                Some(format_tooltip_hint("已复制到剪贴板", "")),
            );
        }
        NotificationMode::Popup => {
            settings_ui::show_banner(BannerRequest::Copied {
                text: "已复制到剪贴板".into(),
                ms: COPY_FEEDBACK_MS,
            });
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_hint_omits_empty_subtitle() {
        assert_eq!(
            format_tooltip_hint("已复制到剪贴板", ""),
            "RustPin · 已复制到剪贴板"
        );
        assert_eq!(
            format_tooltip_hint("已快速保存", "demo.png"),
            "RustPin · 已快速保存：demo.png"
        );
    }

    #[test]
    fn notification_mode_atomic_roundtrip() {
        set_notification_mode(NotificationMode::Silent);
        assert_eq!(current_notification_mode(), NotificationMode::Silent);
        set_notification_mode(NotificationMode::IconCheck);
        assert_eq!(current_notification_mode(), NotificationMode::IconCheck);
        set_notification_mode(NotificationMode::Popup);
        assert_eq!(current_notification_mode(), NotificationMode::Popup);
    }
}
