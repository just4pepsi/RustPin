//! Slint 窗口调色板、工具栏规格同步与 Windows 标题栏深浅色/应用图标辅助。

use slint::{Color, ComponentHandle};
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::HWND;

use super::{Palette, ToolbarSpec, SLINT_CTX};
#[cfg(target_os = "windows")]
use crate::settings_ui::hosts::pin::native_hwnd;
use crate::theme;

#[inline]
fn rgba_to_slint(c: rustpin_core::Rgba) -> Color {
    Color::from_argb_u8(c.a, c.r, c.g, c.b)
}

/// 同步更新单个原生窗口的标题栏/任务栏图标。
pub(in crate::settings_ui) fn apply_window_app_icon(win: &slint::Window, icon_spec: &str) {
    #[cfg(target_os = "windows")]
    if let Some(raw) = native_hwnd(win) {
        crate::app_icon::apply_window_icon_by_hwnd(raw, icon_spec);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (win, icon_spec);
    }
}

/// 同步更新所有已创建的带标题栏窗口（设置中心、翻译、快捷翻译、剪贴板弹窗、录屏结果）的图标。
pub(in crate::settings_ui) fn refresh_all_window_icons_on_slint_thread(icon_spec: &str) {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        if let Some(w) = ctx.win.as_ref().and_then(|wk| wk.upgrade()) {
            apply_window_app_icon(w.window(), icon_spec);
        }
        if let Some(w) = ctx.quick_translate_win.as_ref().and_then(|wk| wk.upgrade()) {
            apply_window_app_icon(w.window(), icon_spec);
        }
        if let Some(w) = ctx.clipboard_popup_win.as_ref().and_then(|wk| wk.upgrade()) {
            apply_window_app_icon(w.window(), icon_spec);
        }
        if let Some(w) = ctx.record_result_win.as_ref().and_then(|wk| wk.upgrade()) {
            apply_window_app_icon(w.window(), icon_spec);
        }
        for entry in ctx.translate_wins.values() {
            if let Some(w) = entry.win.upgrade() {
                apply_window_app_icon(w.window(), icon_spec);
            }
        }
    });
}

/// 同步 Windows 原生标题栏深浅色（DWM `DWMWA_USE_IMMERSIVE_DARK_MODE`），消除深色模式下白标题栏割裂感。
pub(in crate::settings_ui) fn apply_window_dark_titlebar(win: &slint::Window, dark: bool) {
    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;
        use std::mem::size_of;
        use windows::Win32::Foundation::BOOL;
        use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};

        let Some(raw) = native_hwnd(win) else {
            return;
        };
        let hwnd = HWND(raw as *mut c_void);
        let value = BOOL::from(dark);
        unsafe {
            // Windows 10 2004+ 与 Windows 11 使用属性 20，旧版 Windows 10 1903/1909 回退至 19
            if DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(20),
                (&value as *const BOOL).cast::<c_void>(),
                size_of::<BOOL>() as u32,
            )
            .is_err()
            {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWINDOWATTRIBUTE(19),
                    (&value as *const BOOL).cast::<c_void>(),
                    size_of::<BOOL>() as u32,
                );
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (win, dark);
    }
}

/// 将 Rust 全局 `theme::slint_palette()` 同步至任意 Slint 窗口的 `Palette` 全局对象。
pub(in crate::settings_ui) fn sync_palette(pal: &Palette<'_>) {
    let t = theme::slint_palette();
    pal.set_dark(t.is_dark);
    pal.set_bg_window(rgba_to_slint(t.bg_window));
    pal.set_bg_sidebar(rgba_to_slint(t.bg_sidebar));
    pal.set_bg_card(rgba_to_slint(t.bg_card));
    pal.set_bg_toolbar(rgba_to_slint(t.bg_toolbar));
    pal.set_bg_row_subtle(rgba_to_slint(t.bg_row_subtle));
    pal.set_bg_tag(rgba_to_slint(t.bg_tag));
    pal.set_bg_tag_blue(rgba_to_slint(t.bg_tag_blue));
    pal.set_bg_nav_active(rgba_to_slint(t.bg_nav_active));
    pal.set_bg_nav_hover(rgba_to_slint(t.bg_nav_hover));
    pal.set_bg_btn(rgba_to_slint(t.bg_btn));
    pal.set_bg_btn_hover(rgba_to_slint(t.bg_btn_hover));
    pal.set_bg_plain_hover(rgba_to_slint(t.bg_plain_hover));
    pal.set_bg_tooltip(rgba_to_slint(t.bg_tooltip));
    pal.set_bg_input(rgba_to_slint(t.bg_input));
    pal.set_border(rgba_to_slint(t.border));
    pal.set_border_control(rgba_to_slint(t.border_control));
    pal.set_text_primary(rgba_to_slint(t.text_primary));
    pal.set_text_secondary(rgba_to_slint(t.text_secondary));
    pal.set_text_muted(rgba_to_slint(t.text_muted));
    pal.set_text_accent(rgba_to_slint(t.text_accent));
    pal.set_accent(rgba_to_slint(t.accent));
    pal.set_accent_hover(rgba_to_slint(t.accent_hover));
}

/// 将 Rust `theme::ToolbarTheme::for_logical_ui()` 同步至任意 Slint 窗口的 `ToolbarSpec`。
pub(in crate::settings_ui) fn sync_toolbar_spec(spec: &ToolbarSpec<'_>) {
    let t = theme::ToolbarTheme::for_logical_ui();
    spec.set_icon_size(t.icon_size);
    spec.set_btn_size(t.btn_size as f32);
    spec.set_pad_x(t.pad_x as f32);
    spec.set_pad_y(t.pad_y as f32);
    spec.set_gap(t.gap as f32);
    spec.set_grip_w(t.grip_w as f32);
    spec.set_bar_h(t.bar_h as f32);
    spec.set_bar_radius(t.bar_radius);
    spec.set_btn_radius(t.btn_radius);
    spec.set_chip_h(t.chip_h as f32);
}
