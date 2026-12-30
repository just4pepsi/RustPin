//! 贴图内容纹理、外观及物理窗口矩形。滚轮只更新矩形，不再重建纹理。

use crate::pin::PinState;
use crate::settings_ui::bridge::*;
use rustpin_core::{PhysicalRect, Rgba};

/// 仅当源图或圆角变化时上传。缩放始终从同一份带透明度的原图采样。
pub(super) fn update_image(win: &PinWindow, st: &PinState) {
    let frame = &st.frame;
    let (w, h) = (frame.width(), frame.height());
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    let rgba = buf.make_mut_bytes();
    for (src, dst) in frame
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba.as_chunks_mut::<4>().0)
    {
        *dst = [src[2], src[1], src[0], src[3]];
    }
    rustpin_core::frame::apply_corner_radius_alpha(rgba, w, h, st.metrics().inner_radius as u32);
    win.set_card_image(slint::Image::from_rgba8(buf));
}

pub(super) fn update_style(win: &PinWindow, st: &PinState) {
    let m = st.metrics();
    win.set_shadow_x(m.shadow_x);
    win.set_shadow_top(m.shadow_top);
    win.set_shadow_bottom(m.shadow_bottom);
    win.set_mat_pad(m.mat_pad);
    let short_side = st.frame.width().min(st.frame.height()) as f32;
    win.set_radius_ratio((m.inner_radius / short_side).min(0.5));

    let color = |c: Rgba, a| slint::Color::from_argb_u8(a, c.r, c.g, c.b);
    let accent = st.prefs.border_color.unwrap_or_else(theme::accent);
    let accent_glow = st.prefs.elevated_card && st.topmost;
    win.set_accent(color(accent, 255));
    win.set_accent_glow(accent_glow);
    win.set_frame_color(if accent_glow || st.prefs.border_color.is_some() {
        color(accent, 245)
    } else if st.topmost {
        color(theme::TEXT_HINT, 204)
    } else {
        color(theme::TEXT_SECONDARY, 184)
    });
    win.set_glow_color(if accent_glow {
        color(accent, 115)
    } else if st.prefs.elevated_card {
        color(theme::FLOATING_BG, 71)
    } else {
        color(theme::TOOLBAR_ICON, 51)
    });
    win.set_topmost(st.topmost);
    win.set_card_opacity(st.effective_opacity());
}

pub(super) fn window_physical_rect(win: &slint::Window) -> PhysicalRect {
    #[cfg(target_os = "windows")]
    if let Some(raw) = native_hwnd(win) {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let mut rc = RECT::default();
        if unsafe { GetWindowRect(HWND(raw as *mut _), &mut rc) }.is_ok() {
            return PhysicalRect::from_ltrb(rc.left, rc.top, rc.right, rc.bottom);
        }
    }
    let pos = win.position();
    let sz = win.size();
    PhysicalRect::new(pos.x, pos.y, sz.width, sz.height)
}

/// Windows 同时移动和缩放，避免单独更新位置和大小产生中间帧。
pub(super) fn apply_rect(win: &PinWindow, rect: PhysicalRect) {
    #[cfg(target_os = "windows")]
    if let Some(raw) = native_hwnd(win.window()) {
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
        unsafe {
            let _ = SetWindowPos(
                HWND(raw as *mut _),
                HWND::default(),
                rect.x,
                rect.y,
                rect.width as i32,
                rect.height as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
        return;
    }
    win.window()
        .set_size(slint::PhysicalSize::new(rect.width, rect.height));
    win.window()
        .set_position(slint::PhysicalPosition::new(rect.x, rect.y));
}

pub(super) fn update_content(win: &PinWindow, st: &PinState) {
    update_image(win, st);
    update_style(win, st);
    apply_rect(win, st.window_rect());
}

/// 等待 Slint/winit 创建贴图真实 HWND 后，补齐 Win32 样式并按真实显示器 DPI 锁定 1:1 物理尺寸，
/// 彻底消除 150%/200% 缩放下底部被裁切导致下两角变直角或热区偏移的问题。
#[cfg(target_os = "windows")]
pub(super) fn schedule_finalize_pin_window(id: u64, attempt: u8) {
    let delay_ms = if attempt == 0 { 1 } else { 16 };
    slint::Timer::single_shot(std::time::Duration::from_millis(delay_ms), move || {
        let done = SLINT_CTX.with(|slot| {
            let borrow = slot.borrow();
            let Some(entry) = borrow.as_ref().and_then(|c| c.pin_wins.get(&id)) else {
                return true;
            };
            let PinWindowHandle::Slint(weak) = &entry.win else {
                return true;
            };
            let Some(win) = weak.upgrade() else {
                return true;
            };
            let Some(h) = native_hwnd(win.window()) else {
                return false;
            };
            super::apply_pin_win32_styles(h);
            apply_rect(&win, entry.state.borrow().window_rect());
            true
        });
        if !done && attempt < 15 {
            schedule_finalize_pin_window(id, attempt + 1);
        }
    });
}
