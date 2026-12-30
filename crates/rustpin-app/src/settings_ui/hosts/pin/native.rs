//! 贴图和无边框浮窗共用的 Win32 窗口样式。
use windows::Win32::Foundation::HWND;

/// 从 Slint `Window` 直接读取底层 Win32 `HWND`（替代脆弱的 `FindWindowW` 按标题查窗）。
pub(in crate::settings_ui) fn native_hwnd(win: &slint::Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let wh = win.window_handle();
    let handle = wh.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

/// 移除 `winit` 默认保留的标题栏/边框样式并切换为纯 `WS_POPUP`，
/// 避免 Windows 10（尤其 150% 缩放）下 DWM/WGL 按非客户区高度裁切无边框透明窗口底边。
pub(in crate::settings_ui) fn strip_win32_frame_styles(hwnd: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowLongW, GWL_EXSTYLE, GWL_STYLE, WS_BORDER, WS_CAPTION,
        WS_CLIPSIBLINGS, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
        WS_THICKFRAME,
    };
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let strip_style = WS_CAPTION.0
            | WS_THICKFRAME.0
            | WS_BORDER.0
            | WS_SYSMENU.0
            | WS_MAXIMIZEBOX.0
            | WS_MINIMIZEBOX.0;
        let next_style = (style & !strip_style) | WS_POPUP.0 | WS_CLIPSIBLINGS.0;
        let mut changed = false;
        if next_style != style {
            SetWindowLongW(hwnd, GWL_STYLE, next_style as i32);
            changed = true;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next_ex = ex & !WS_EX_WINDOWEDGE.0;
        if next_ex != ex {
            SetWindowLongW(hwnd, GWL_EXSTYLE, next_ex as i32);
            changed = true;
        }
        changed
    }
}

pub(in crate::settings_ui) fn apply_pin_win32_styles(hwnd_raw: isize) {
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowLongW, SetWindowPos, GWL_EXSTYLE, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };
    let hwnd = HWND(hwnd_raw as *mut _);
    let mut frame_changed = strip_win32_frame_styles(hwnd);
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next = (ex | WS_EX_TOOLWINDOW.0) & !WS_EX_TRANSPARENT.0;
        if next != ex {
            SetWindowLongW(hwnd, GWL_EXSTYLE, next as i32);
            frame_changed = true;
        }
        if frame_changed {
            // 仅在样式确实变更时刷新非客户区缓存，防止稳态交互闪烁。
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
        // 禁用 Windows 11 DWM 默认圆角裁切（DWMWCP_DONOTROUND = 1），避免与贴图/浮条自绘圆角与投影冲突。
        let no_round: u32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(33),
            (&no_round as *const u32).cast::<c_void>(),
            size_of::<u32>() as u32,
        );
    }
}
