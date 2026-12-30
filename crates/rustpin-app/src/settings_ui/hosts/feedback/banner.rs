//! 顶部提示胶囊（`TopBanner`）与屏幕中心倒计时（`CountdownOverlay`）宿主模块。
//!
//! 统一封装瞬态顶层提示窗的创建、DPI 定位、DWM 防残影/防捕获排除以及定时隐藏逻辑。

use std::sync::atomic::Ordering;

use slint::ComponentHandle;
use tracing::error;
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::HWND;

use crate::theme;

#[cfg(target_os = "windows")]
use super::hollow_frame;
#[cfg(target_os = "windows")]
use crate::settings_ui::bridge::native_hwnd;
use crate::settings_ui::bridge::{
    sync_palette, BannerRequest, CountdownOverlay, Palette, TopBanner, BANNER_VISIBLE, SLINT_CTX,
};

fn measure_banner_width_logical(text: &str, has_icon: bool) -> f32 {
    let text_w: f32 = text
        .chars()
        .map(|c| if c.is_ascii() { 8.4 } else { 14.5 })
        .sum();
    // 预留左右阴影边距（6px * 2）+ 胶囊内边距 + 图标与间距，确保 150%/200% DPI 下不裁切文字
    let extra = if has_icon { 82.0 } else { 58.0 };
    (text_w + extra).clamp(156.0, 480.0)
}

#[cfg(target_os = "windows")]
fn style_banner_hwnd(win: &slint::Window) -> Option<HWND> {
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };
    let hwnd = HWND(native_hwnd(win)? as *mut _);
    // 禁用 DWM 开关窗淡入淡出动画并排除在屏幕捕获之外，彻底避免延迟截图最后一帧拍到倒计时胶囊。
    hollow_frame::disable_window_transitions(hwnd);
    let _ = crate::floating_ui::exclude_window_from_capture(hwnd);
    let mut frame_changed = crate::settings_ui::hosts::pin::strip_win32_frame_styles(hwnd);
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        };
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let want = ex
            | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT).0 as isize;
        if want != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
            frame_changed = true;
        }
        if frame_changed {
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        let no_round: u32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(33),
            (&no_round as *const u32).cast::<c_void>(),
            size_of::<u32>() as u32,
        );
    }
    Some(hwnd)
}

#[cfg(target_os = "windows")]
fn position_banner_top_center(banner: &TopBanner, hwnd: HWND, logical_w: f32, logical_h: f32) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let mon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let work = unsafe {
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        }
    };
    let scale = crate::floating_ui::window_scale_factor(hwnd).clamp(1.0, 3.0);
    let pw = (logical_w * scale).ceil() as i32;
    let ph = (logical_h * scale).ceil() as i32;
    let x = work.left + ((work.right - work.left) - pw) / 2;
    let y = work.top + (34.0 * scale).round() as i32;
    banner
        .window()
        .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
            pw.max(1) as u32,
            ph.max(1) as u32,
        )));
    hollow_frame::set_window_cloaked(hwnd, false);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            pw,
            ph,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    banner.window().request_redraw();
}

#[cfg(target_os = "windows")]
fn position_banner_top_center_fallback(banner: &TopBanner, logical_w: f32, logical_h: f32) {
    use rustpin_core::PhysicalRect;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let mon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let work = unsafe {
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        }
    };
    let cursor_rect = PhysicalRect::new(pt.x, pt.y, 1, 1);
    let scale = crate::floating_ui::scale_factor_for_rect(cursor_rect).clamp(1.0, 3.0);
    let pw = (logical_w * scale).ceil() as i32;
    let x = work.left + ((work.right - work.left) - pw) / 2;
    let y = work.top + (34.0 * scale).round() as i32;
    banner
        .window()
        .set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(x, y),
        ));
    banner
        .window()
        .set_size(slint::WindowSize::Logical(slint::LogicalSize::new(
            logical_w, logical_h,
        )));
}

/// `i-slint-backend-winit` 在窗口首次 `show()` 时仅将其加入 `inactive_windows`，
/// 真实 Win32 `HWND` 延迟到本次事件循环末尾 `about_to_wait` 才创建；
/// `invoke_from_event_loop` 会在 `about_to_wait` 之前被消费，因此这里改用 `Timer::single_shot`
/// 在窗口实际创建完成后立即补齐样式、捕获排除与顶部居中坐标，必要时短暂重试。
#[cfg(target_os = "windows")]
fn schedule_finalize_banner_hwnd(attempt: u8) {
    let delay_ms = if attempt == 0 { 1 } else { 16 };
    slint::Timer::single_shot(std::time::Duration::from_millis(delay_ms), move || {
        let state = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let ctx = borrow.as_mut()?;
            let banner = ctx.banner.as_ref()?.upgrade()?;
            let size = ctx.banner_size_logical;
            let hwnd = if let Some(r) = ctx.banner_hwnd {
                Some(HWND(r as *mut _))
            } else if let Some(h) = style_banner_hwnd(banner.window()) {
                ctx.banner_hwnd = Some(h.0 as isize);
                Some(h)
            } else {
                None
            };
            Some((banner, hwnd, size))
        });
        let Some((banner, hwnd_opt, (logical_w, logical_h))) = state else {
            return;
        };
        if let Some(hwnd) = hwnd_opt {
            if BANNER_VISIBLE.load(Ordering::SeqCst) {
                position_banner_top_center(&banner, hwnd, logical_w, logical_h);
            } else {
                hollow_frame::set_window_cloaked(hwnd, true);
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                        hwnd,
                        windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                    );
                }
            }
        } else if attempt < 10 {
            schedule_finalize_banner_hwnd(attempt + 1);
        }
    });
}

fn ensure_banner_window() -> Option<TopBanner> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.banner.as_ref()?.upgrade())
    });
    if let Some(b) = existing {
        return Some(b);
    }
    let banner = match TopBanner::new() {
        Ok(b) => b,
        Err(err) => {
            error!("创建 TopBanner 失败: {err}");
            return None;
        }
    };
    let weak = banner.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.banner = Some(weak);
        }
    });
    Some(banner)
}

pub(in crate::settings_ui) fn apply_banner_request(req: BannerRequest) {
    let Some(banner) = ensure_banner_window() else {
        return;
    };
    let dark = theme::is_dark();
    banner.set_dark_mode(dark);
    sync_palette(&banner.global::<Palette>());

    let (logical_w, logical_h, auto_dismiss_ms, delay_state) = match req {
        BannerRequest::Text {
            text,
            ms,
            loading,
            is_success,
            is_error,
        } => {
            let has_icon = loading || is_success || is_error;
            let lw = measure_banner_width_logical(&text, has_icon);
            let lh = 50.0;
            banner.set_mode(0);
            banner.set_text(text.into());
            banner.set_loading(loading);
            banner.set_is_success(is_success);
            banner.set_is_error(is_error);
            banner.set_banner_width(lw);
            banner.set_banner_height(lh);
            (lw, lh, (ms > 0).then_some(ms), None)
        }
        BannerRequest::Copied { text, ms } => {
            let label = if text.is_empty() {
                "已复制到剪贴板".to_string()
            } else {
                text
            };
            let lw = measure_banner_width_logical(&label, true);
            let lh = 50.0;
            banner.set_mode(1);
            banner.set_text(label.into());
            banner.set_loading(false);
            banner.set_is_success(true);
            banner.set_is_error(false);
            banner.set_banner_width(lw);
            banner.set_banner_height(lh);
            (lw, lh, (ms > 0).then_some(ms), None)
        }
        BannerRequest::CaptureDelay { deadline, duration } => {
            let lw = 180.0;
            let lh = 58.0;
            let now = std::time::Instant::now();
            let remain = deadline.saturating_duration_since(now);
            let secs = remain.as_secs_f32().ceil().max(0.0) as u32;
            let total = duration.as_secs_f32().max(0.001);
            let progress = (remain.as_secs_f32() / total).clamp(0.0, 1.0);
            banner.set_mode(2);
            banner.set_text("延迟截图".into());
            banner.set_loading(false);
            banner.set_is_success(false);
            banner.set_is_error(false);
            banner.set_countdown_text(format!("{secs}s").into());
            banner.set_progress(progress);
            banner.set_banner_width(lw);
            banner.set_banner_height(lh);
            (lw, lh, None, Some((deadline, duration)))
        }
    };

    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.banner_size_logical = (logical_w, logical_h);
        }
    });
    let first_show = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.banner_hwnd)
            .is_none()
    });
    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(monitors) = rustpin_platform::enumerate_monitors() {
            if let Some(m) = monitors
                .iter()
                .find(|m| m.is_primary)
                .or_else(|| monitors.first())
            {
                let scale = m.scale_factor().clamp(1.0, 3.0);
                let pw = (logical_w * scale).round() as i32;
                let x = m.bounds.x + ((m.bounds.width as i32) - pw) / 2;
                let y = m.bounds.y + (34.0 * scale).round() as i32;
                banner
                    .window()
                    .set_position(slint::WindowPosition::Physical(
                        slint::PhysicalPosition::new(x, y),
                    ));
            }
        }
        let _ = banner.show();
    }
    #[cfg(target_os = "windows")]
    if first_show {
        // 首次 show 前先通过 winit 属性预置居中坐标，避免窗口在默认位置闪现。
        position_banner_top_center_fallback(&banner, logical_w, logical_h);
        let _ = banner.show();
        if let Some(hwnd) = style_banner_hwnd(banner.window()) {
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow_mut().as_mut() {
                    ctx.banner_hwnd = Some(hwnd.0 as isize);
                }
            });
            position_banner_top_center(&banner, hwnd, logical_w, logical_h);
        } else {
            // Slint/winit 首次 show() 将 HWND 创建推迟至 about_to_wait，待其就绪后立即补齐样式与顶部居中坐标。
            schedule_finalize_banner_hwnd(0);
        }
    } else {
        let raw = SLINT_CTX.with(|slot| slot.borrow().as_ref().and_then(|ctx| ctx.banner_hwnd));
        if let Some(r) = raw {
            let hwnd = HWND(r as *mut _);
            hollow_frame::set_window_cloaked(hwnd, true);
            let _ = banner.show();
            position_banner_top_center(&banner, hwnd, logical_w, logical_h);
        } else {
            let _ = banner.show();
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (first_show, logical_h);
    BANNER_VISIBLE.store(true, Ordering::SeqCst);

    SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return;
        };
        ctx.banner_timer.stop();
        ctx.banner_delay = delay_state;
        if let Some(ms) = auto_dismiss_ms {
            ctx.banner_timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(ms as u64),
                || {
                    hide_banner_on_slint_thread();
                },
            );
        } else if delay_state.is_some() {
            ctx.banner_timer.start(
                slint::TimerMode::Repeated,
                std::time::Duration::from_millis(33),
                || {
                    update_banner_delay_on_slint_thread();
                },
            );
        }
    });
}

pub(in crate::settings_ui) fn update_banner_delay_on_slint_thread() {
    if !BANNER_VISIBLE.load(Ordering::SeqCst) {
        return;
    }
    let should_hide = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return false;
        };
        let Some((deadline, duration)) = ctx.banner_delay else {
            return false;
        };
        let Some(banner) = ctx.banner.as_ref().and_then(|w| w.upgrade()) else {
            return false;
        };
        #[cfg(target_os = "windows")]
        if ctx.banner_hwnd.is_none() {
            if let Some(hwnd) = style_banner_hwnd(banner.window()) {
                ctx.banner_hwnd = Some(hwnd.0 as isize);
            }
        }
        let remain = deadline.saturating_duration_since(std::time::Instant::now());
        if remain.is_zero() {
            return true;
        }
        let secs = remain.as_secs_f32().ceil().max(0.0) as u32;
        let total = duration.as_secs_f32().max(0.001);
        let progress = (remain.as_secs_f32() / total).clamp(0.0, 1.0);
        banner.set_countdown_text(format!("{secs}s").into());
        banner.set_progress(progress);
        false
    });
    if should_hide {
        hide_banner_on_slint_thread();
    }
}

pub(in crate::settings_ui) fn hide_banner_on_slint_thread() {
    BANNER_VISIBLE.store(false, Ordering::SeqCst);
    // 先释放 `SLINT_CTX` 借用再调用 `ShowWindow` / `banner.hide()`，避免同步 Win32 消息重入触发 RefCell panic；
    // 并在调用 `banner.hide()` 销毁底层 winit 窗口前清空 `banner_hwnd`，防止下次显示时复用失效句柄。
    #[cfg(target_os = "windows")]
    let target = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        ctx.banner_timer.stop();
        ctx.banner_delay = None;
        let banner = ctx.banner.as_ref()?.upgrade()?;
        let hwnd = ctx
            .banner_hwnd
            .take()
            .map(|r| HWND(r as *mut _))
            .or_else(|| style_banner_hwnd(banner.window()));
        Some((banner, hwnd))
    });
    #[cfg(target_os = "windows")]
    if let Some((banner, hwnd)) = target {
        banner.set_loading(false);
        if let Some(hwnd) = hwnd {
            // 先立即在 DWM 中遮蔽再 SW_HIDE，避免系统关闭淡出动画残留在下一帧桌面截图中。
            hollow_frame::disable_window_transitions(hwnd);
            hollow_frame::set_window_cloaked(hwnd, true);
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
        }
        let _ = banner.hide();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let banner = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let ctx = borrow.as_mut()?;
            ctx.banner_timer.stop();
            ctx.banner_delay = None;
            ctx.banner.as_ref()?.upgrade()
        });
        if let Some(banner) = banner {
            banner.set_loading(false);
            let _ = banner.hide();
        }
    }
}

fn ensure_countdown_window() -> Option<CountdownOverlay> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.countdown.as_ref()?.upgrade())
    });
    if let Some(win) = existing {
        return Some(win);
    }
    let win = match CountdownOverlay::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 CountdownOverlay 失败: {err}");
            return None;
        }
    };
    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.countdown = Some(weak);
        }
    });
    Some(win)
}

#[cfg(target_os = "windows")]
fn style_countdown_hwnd(win: &slint::Window) -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };
    let hwnd = HWND(native_hwnd(win)? as *mut _);
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let want = ex
            | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT).0 as isize;
        if want != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
        }
    }
    Some(hwnd)
}

pub(in crate::settings_ui) fn show_countdown_on_slint_thread(
    remaining: u32,
    center: rustpin_core::PhysicalPoint,
) {
    let Some(win) = ensure_countdown_window() else {
        return;
    };
    win.set_dark_mode(theme::is_dark());
    sync_palette(&win.global::<Palette>());
    win.set_label(remaining.to_string().into());
    #[cfg(not(target_os = "windows"))]
    {
        let half = 56;
        win.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(center.x - half, center.y - half),
        ));
        let _ = win.show();
    }
    #[cfg(target_os = "windows")]
    {
        let cached = SLINT_CTX.with(|slot| slot.borrow().as_ref().and_then(|c| c.countdown_hwnd));
        let hwnd = if let Some(raw) = cached {
            HWND(raw as *mut _)
        } else {
            let _ = win.show();
            let Some(h) = style_countdown_hwnd(win.window()) else {
                return;
            };
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow_mut().as_mut() {
                    ctx.countdown_hwnd = Some(h.0 as isize);
                }
            });
            h
        };
        let scale = crate::floating_ui::window_scale_factor(hwnd).clamp(1.0, 3.0);
        let size = (112.0 * scale).round() as i32;
        let x = center.x - size / 2;
        let y = center.y - size / 2;
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                x,
                y,
                size,
                size,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_SHOWWINDOW,
            );
        }
    }
}

pub(in crate::settings_ui) fn hide_countdown_on_slint_thread() {
    #[cfg(target_os = "windows")]
    let target = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let ctx = borrow.as_ref()?;
        let win = ctx.countdown.as_ref()?.upgrade()?;
        Some((ctx.countdown_hwnd, win))
    });
    #[cfg(target_os = "windows")]
    if let Some((hwnd_opt, win)) = target {
        if let Some(r) = hwnd_opt {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    HWND(r as *mut _),
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
            return;
        }
        let _ = win.hide();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let win = SLINT_CTX.with(|slot| {
            let borrow = slot.borrow();
            let ctx = borrow.as_ref()?;
            ctx.countdown.as_ref()?.upgrade()
        });
        if let Some(win) = win {
            let _ = win.hide();
        }
    }
}
