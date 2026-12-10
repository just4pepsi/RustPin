use std::mem::size_of;
use std::sync::Once;

use rustpin_core::CapturedFrame;
use rustpin_platform::{save_png_with_dialog, write_image_to_clipboard};
use tracing::{error, info};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FrameRect, InvalidateRect, SetBrushOrgEx,
    SetStretchBltMode, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    HALFTONE, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, VK_CONTROL, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, GetWindowRect, LoadCursorW,
    RegisterClassW, SendMessageW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, CS_DBLCLKS, GWLP_USERDATA, HTCAPTION, IDC_SIZEALL, LWA_ALPHA, SWP_NOACTIVATE,
    SWP_NOZORDER, SW_SHOW, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_MOUSEWHEEL, WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_PAINT, WM_RBUTTONUP, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const PIN_CLASS: PCWSTR = w!("RustPin.PinWindow");
static REGISTER_PIN_CLASS: Once = Once::new();

struct PinState {
    frame: CapturedFrame,
    scale: f32,
    opacity: u8,
}

/// 创建独立置顶贴图窗口：支持左键拖动、滚轮缩放、Ctrl+滚轮调透明度、Ctrl+C/S、双击/右键/Esc 关闭。
pub fn spawn_pin_window(frame: CapturedFrame) -> Result<(), windows::core::Error> {
    register_pin_class();

    let hinstance = unsafe { GetModuleHandleW(None)? };
    let b = frame.bounds;
    let state = Box::new(PinState {
        frame,
        scale: 1.0,
        opacity: 255,
    });
    let state_ptr = Box::into_raw(state);

    let hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            PIN_CLASS,
            w!("RustPin"),
            WS_POPUP,
            b.x - 1,
            b.y - 1,
            b.width as i32 + 2,
            b.height as i32 + 2,
            None,
            None,
            hinstance,
            None,
        )
    } {
        Ok(h) => h,
        Err(err) => {
            unsafe { drop(Box::from_raw(state_ptr)) };
            return Err(err);
        }
    };

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_SHOW);
    }

    Ok(())
}

fn register_pin_class() {
    REGISTER_PIN_CLASS.call_once(|| unsafe {
        let Ok(hinstance) = GetModuleHandleW(None) else {
            return;
        };
        let cursor = LoadCursorW(None, IDC_SIZEALL).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(pin_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: cursor,
            lpszClassName: PIN_CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
}

unsafe extern "system" fn pin_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PinState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *ptr;

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            paint_pin(hwnd, state);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let _ = ReleaseCapture();
            SendMessageW(
                hwnd,
                WM_NCLBUTTONDOWN,
                WPARAM(HTCAPTION as usize),
                LPARAM(0),
            );
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK | WM_RBUTTONUP => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as i32;
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            if ctrl {
                let step = if delta > 0 { 25i32 } else { -25i32 };
                state.opacity = (state.opacity as i32 + step).clamp(51, 255) as u8;
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), state.opacity, LWA_ALPHA);
            } else {
                let factor = if delta > 0 { 1.1 } else { 1.0 / 1.1 };
                state.scale = (state.scale * factor).clamp(0.2, 5.0);
                resize_centered(hwnd, state);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            match vk {
                x if x == VK_ESCAPE.0 => {
                    let _ = DestroyWindow(hwnd);
                }
                x if x == b'C' as u16 && ctrl => match write_image_to_clipboard(&state.frame) {
                    Ok(()) => info!("copied pinned image to clipboard"),
                    Err(err) => error!("clipboard write failed: {err}"),
                },
                x if x == b'S' as u16 && ctrl => match save_png_with_dialog(hwnd, &state.frame) {
                    Ok(Some(path)) => info!(path = %path.display(), "saved pinned image"),
                    Ok(None) => {}
                    Err(err) => error!("failed to save pinned image: {err}"),
                },
                _ => {}
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn paint_pin(hwnd: HWND, state: &PinState) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);

    let mut rc = RECT::default();
    let _ = GetWindowRect(hwnd, &mut rc);
    let win_w = (rc.right - rc.left).max(2);
    let win_h = (rc.bottom - rc.top).max(2);

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: state.frame.width() as i32,
            biHeight: -(state.frame.height() as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    SetStretchBltMode(hdc, HALFTONE);
    let _ = SetBrushOrgEx(hdc, 0, 0, None);
    StretchDIBits(
        hdc,
        1,
        1,
        win_w - 2,
        win_h - 2,
        0,
        0,
        state.frame.width() as i32,
        state.frame.height() as i32,
        Some(state.frame.bgra.as_ptr() as *const _),
        &bmi,
        DIB_RGB_COLORS,
        SRCCOPY,
    );

    let border_brush = CreateSolidBrush(COLORREF(0x00FF_8925));
    let border_rect = RECT {
        left: 0,
        top: 0,
        right: win_w,
        bottom: win_h,
    };
    FrameRect(hdc, &border_rect, border_brush);
    let _ = DeleteObject(border_brush);
    let _ = EndPaint(hwnd, &ps);
}

unsafe fn resize_centered(hwnd: HWND, state: &PinState) {
    let mut rc = RECT::default();
    if GetWindowRect(hwnd, &mut rc).is_err() {
        return;
    }
    let cx = (rc.left + rc.right) / 2;
    let cy = (rc.top + rc.bottom) / 2;
    let new_w = ((state.frame.width() as f32 * state.scale).round() as i32).max(24) + 2;
    let new_h = ((state.frame.height() as f32 * state.scale).round() as i32).max(24) + 2;

    let _ = SetWindowPos(
        hwnd,
        HWND::default(),
        cx - new_w / 2,
        cy - new_h / 2,
        new_w,
        new_h,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    let _ = InvalidateRect(hwnd, None, false);
}
