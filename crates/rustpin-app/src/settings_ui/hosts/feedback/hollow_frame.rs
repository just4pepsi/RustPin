//! 镂空选区四边边框宿主模块。
//!
//! 用 4 条 3px 宽/高的无边框置顶色条围住选区外沿：
//! - 选区内部完全没有窗口覆盖，点击、滚轮与抓屏 100% 直达底层目标窗口；
//! - Windows 端采用原生纯色 Win32 窗口 + `DWMWA_CLOAK` 离屏预绘后同步解除遮蔽（并禁用系统开窗动画），
//!   确保四条边在同一 DWM 帧瞬间齐现，消除逐条弹出闪烁与 Slint 交换链开销；
//! - 非 Windows 端继续复用 [`HollowEdgeWindow`] 保持跨平台兼容。

use rustpin_core::{PhysicalRect, Rgba};
#[cfg(not(target_os = "windows"))]
use slint::Color;

use crate::settings_ui::bridge::*;

const EDGE_THICKNESS: i32 = 3;

#[cfg(target_os = "windows")]
mod win_edges {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    use rustpin_core::Rgba;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_CLOAK, DWMWA_TRANSITIONS_FORCEDISABLED,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, EndPaint, ExtTextOutW, InvalidateRect, SetBkColor, UpdateWindow, ETO_OPAQUE,
        PAINTSTRUCT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, RegisterClassW,
        SetWindowLongPtrW, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HWND_TOPMOST,
        SW_SHOWNOACTIVATE, WM_ERASEBKGND, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOCOPYBITS};

    const CLASS_NAME: PCWSTR = w!("RustPin.HollowEdgeWin32");

    #[inline]
    fn to_colorref(color: Rgba) -> u32 {
        (color.r as u32) | ((color.g as u32) << 8) | ((color.b as u32) << 16)
    }

    unsafe extern "system" fn edge_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let color = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32;
                let _ = SetBkColor(hdc, COLORREF(color));
                let _ = ExtTextOutW(hdc, 0, 0, ETO_OPAQUE, Some(&ps.rcPaint), None, 0, None);
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn ensure_class_registered() -> bool {
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        *REGISTERED.get_or_init(|| unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(edge_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: CLASS_NAME,
                ..Default::default()
            };
            RegisterClassW(&wc) != 0
        })
    }

    pub(in crate::settings_ui) struct WinHollowEdges {
        hwnds: [HWND; 4],
        cloaked: std::cell::Cell<bool>,
    }

    impl WinHollowEdges {
        pub(in crate::settings_ui) fn create_and_show(
            rects: [(i32, i32, u32, u32); 4],
            color: Rgba,
            initially_cloaked: bool,
        ) -> Option<Self> {
            if !ensure_class_registered() {
                return None;
            }
            let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
            let ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE;
            let raw_color = to_colorref(color) as isize;
            let mut hwnds = [HWND::default(); 4];
            let cloak_on = BOOL::from(true);
            let cloak_off = BOOL::from(false);
            let disable_anim = BOOL::from(true);

            unsafe {
                for (idx, (x, y, w, h)) in rects.into_iter().enumerate() {
                    let Ok(hwnd) = CreateWindowExW(
                        ex_style,
                        CLASS_NAME,
                        PCWSTR::null(),
                        WS_POPUP,
                        x,
                        y,
                        w as i32,
                        h as i32,
                        None,
                        None,
                        hinst,
                        None,
                    ) else {
                        for prev in &hwnds[..idx] {
                            let _ = DestroyWindow(*prev);
                        }
                        return None;
                    };
                    let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_color);
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_TRANSITIONS_FORCEDISABLED,
                        &disable_anim as *const _ as *const c_void,
                        std::mem::size_of::<BOOL>() as u32,
                    );
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_CLOAK,
                        &cloak_on as *const _ as *const c_void,
                        std::mem::size_of::<BOOL>() as u32,
                    );
                    hwnds[idx] = hwnd;
                }

                // 在 DWM 遮蔽状态下完成全部 4 条边的首帧纯色绘制与置顶定位；
                // 若未请求等待工具栏同步，则立刻一次性解除遮蔽同步显示。
                for (hwnd, (x, y, w, h)) in hwnds.iter().zip(rects.iter()) {
                    let _ = ShowWindow(*hwnd, SW_SHOWNOACTIVATE);
                    let _ = SetWindowPos(
                        *hwnd,
                        HWND_TOPMOST,
                        *x,
                        *y,
                        *w as i32,
                        *h as i32,
                        SWP_NOACTIVATE | SWP_NOCOPYBITS,
                    );
                    let _ = UpdateWindow(*hwnd);
                }
                if !initially_cloaked {
                    for hwnd in &hwnds {
                        let _ = DwmSetWindowAttribute(
                            *hwnd,
                            DWMWA_CLOAK,
                            &cloak_off as *const _ as *const c_void,
                            std::mem::size_of::<BOOL>() as u32,
                        );
                    }
                }
            }
            Some(Self {
                hwnds,
                cloaked: std::cell::Cell::new(initially_cloaked),
            })
        }

        pub(in crate::settings_ui) fn reveal(&self) {
            if !self.cloaked.replace(false) {
                return;
            }
            let cloak_off = BOOL::from(false);
            unsafe {
                for &hwnd in &self.hwnds {
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_CLOAK,
                        &cloak_off as *const _ as *const c_void,
                        std::mem::size_of::<BOOL>() as u32,
                    );
                }
            }
        }

        pub(in crate::settings_ui) fn set_color(&self, color: Rgba) {
            let raw_color = to_colorref(color) as isize;
            unsafe {
                for &hwnd in &self.hwnds {
                    let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_color);
                    let _ = InvalidateRect(hwnd, None, false);
                    let _ = UpdateWindow(hwnd);
                }
            }
        }

        pub(in crate::settings_ui) fn hide_all(&self) {
            unsafe {
                for &hwnd in &self.hwnds {
                    if !hwnd.0.is_null() {
                        let _ = DestroyWindow(hwnd);
                    }
                }
            }
        }
    }
}

pub(in crate::settings_ui) struct HollowFrameSlot {
    #[cfg(target_os = "windows")]
    win: win_edges::WinHollowEdges,
    #[cfg(not(target_os = "windows"))]
    edges: [slint::Weak<HollowEdgeWindow>; 4],
}

impl HollowFrameSlot {
    fn hide_all(&self) {
        #[cfg(target_os = "windows")]
        self.win.hide_all();
        #[cfg(not(target_os = "windows"))]
        for weak in &self.edges {
            if let Some(w) = weak.upgrade() {
                let _ = w.hide();
            }
        }
    }

    fn set_color(&self, color: Rgba) {
        #[cfg(target_os = "windows")]
        self.win.set_color(color);
        #[cfg(not(target_os = "windows"))]
        {
            let c = Color::from_argb_u8(color.a, color.r, color.g, color.b);
            for weak in &self.edges {
                if let Some(w) = weak.upgrade() {
                    w.set_edge_color(c);
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn reveal(&self) {
        self.win.reveal();
    }
}

#[cfg(target_os = "windows")]
pub(in crate::settings_ui) fn disable_window_transitions(hwnd: HWND) {
    use std::ffi::c_void;
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
    let disable_anim = BOOL::from(true);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &disable_anim as *const _ as *const c_void,
            std::mem::size_of::<BOOL>() as u32,
        );
    }
}

/// 切换窗口的 DWM 遮蔽状态，用于在离屏预绘完成首帧后一次性同步呈现。
#[cfg(target_os = "windows")]
pub(in crate::settings_ui) fn set_window_cloaked(hwnd: HWND, cloaked: bool) {
    use std::ffi::c_void;
    use windows::Win32::Foundation::BOOL;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK};
    let flag = BOOL::from(cloaked);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK,
            &flag as *const _ as *const c_void,
            std::mem::size_of::<BOOL>() as u32,
        );
    }
}

#[cfg(target_os = "windows")]
pub(in crate::settings_ui) fn apply_passthrough_noactivate_styles(
    win: &slint::Window,
    exclude_capture: bool,
) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowLongW, GWL_EXSTYLE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };
    let Some(hwnd_raw) = pin::native_hwnd(win) else {
        return false;
    };
    let hwnd = HWND(hwnd_raw as *mut _);
    disable_window_transitions(hwnd);
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next = (ex | WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0)
            & !WS_EX_APPWINDOW.0;
        if next != ex {
            SetWindowLongW(hwnd, GWL_EXSTYLE, next as i32);
        }
    }
    if exclude_capture {
        crate::floating_ui::exclude_window_from_capture(hwnd)
    } else {
        false
    }
}

#[cfg(not(target_os = "windows"))]
pub(in crate::settings_ui) fn apply_passthrough_noactivate_styles(
    _win: &slint::Window,
    _exclude_capture: bool,
) -> bool {
    false
}

fn edge_rects(rect: PhysicalRect) -> [(i32, i32, u32, u32); 4] {
    let p = EDGE_THICKNESS;
    let w = rect.width as i32;
    let h = rect.height as i32;
    [
        // 顶边（含四角）
        (rect.x - p, rect.y - p, (w + p * 2).max(1) as u32, p as u32),
        // 底边（含四角）
        (
            rect.x - p,
            rect.bottom(),
            (w + p * 2).max(1) as u32,
            p as u32,
        ),
        // 左边
        (rect.x - p, rect.y, p as u32, h.max(1) as u32),
        // 右边
        (rect.right(), rect.y, p as u32, h.max(1) as u32),
    ]
}

pub(in crate::settings_ui) fn show_hollow_frame_on_slint_thread(
    id: u64,
    rect: PhysicalRect,
    color: Rgba,
    initially_cloaked: bool,
) {
    hide_hollow_frame_on_slint_thread(id);
    if rect.is_empty() {
        return;
    }
    let rects = edge_rects(rect);

    #[cfg(target_os = "windows")]
    {
        if let Some(win) =
            win_edges::WinHollowEdges::create_and_show(rects, color, initially_cloaked)
        {
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow_mut().as_mut() {
                    ctx.hollow_frames.insert(id, HollowFrameSlot { win });
                }
            });
        } else {
            error!("创建 Win32 HollowFrame 失败");
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = initially_cloaked;
        let c = Color::from_argb_u8(color.a, color.r, color.g, color.b);
        let mut created: Vec<(String, HollowEdgeWindow)> = Vec::with_capacity(4);
        for (idx, (x, y, w, h)) in rects.into_iter().enumerate() {
            let win = match HollowEdgeWindow::new() {
                Ok(win) => win,
                Err(err) => {
                    error!("创建 HollowEdgeWindow 失败 (edge {idx}): {err}");
                    for (_, prev) in created {
                        let _ = prev.hide();
                    }
                    return;
                }
            };
            let title = format!("RustPin.HollowEdge#{id}-{idx}");
            win.set_win_title(title.clone().into());
            win.set_edge_color(c);
            win.window()
                .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(w, h)));
            win.window().set_position(slint::WindowPosition::Physical(
                slint::PhysicalPosition::new(x, y),
            ));
            created.push((title, win));
        }

        let edges = [
            created[0].1.as_weak(),
            created[1].1.as_weak(),
            created[2].1.as_weak(),
            created[3].1.as_weak(),
        ];
        for (_title, win) in created {
            if let Err(err) = win.show() {
                error!("显示 HollowEdgeWindow 失败: {err}");
                continue;
            }
            let _ = apply_passthrough_noactivate_styles(win.window(), false);
        }

        SLINT_CTX.with(|slot| {
            if let Some(ctx) = slot.borrow_mut().as_mut() {
                ctx.hollow_frames.insert(id, HollowFrameSlot { edges });
            }
        });
    }
}

/// 一次性解除当前所有处于 DWM 遮蔽等待状态的镂空边框，使其与刚完成首帧渲染的 Slint 工具栏同帧显现。
pub(in crate::settings_ui) fn reveal_all_cloaked_hollow_frames_on_slint_thread() {
    #[cfg(target_os = "windows")]
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            for frame in ctx.hollow_frames.values() {
                frame.reveal();
            }
        }
    });
}

pub(in crate::settings_ui) fn set_hollow_frame_color_on_slint_thread(id: u64, color: Rgba) {
    SLINT_CTX.with(|slot| {
        if let Some(frame) = slot
            .borrow()
            .as_ref()
            .and_then(|ctx| ctx.hollow_frames.get(&id))
        {
            frame.set_color(color);
        }
    });
}

pub(in crate::settings_ui) fn hide_hollow_frame_on_slint_thread(id: u64) {
    let removed = SLINT_CTX.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.hollow_frames.remove(&id))
    });
    if let Some(frame) = removed {
        frame.hide_all();
    }
}
