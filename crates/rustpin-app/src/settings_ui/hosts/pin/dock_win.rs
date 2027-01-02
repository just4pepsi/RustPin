//! Windows 原生轻量 Win32 + `UpdateLayeredWindow` 贴图顶部停靠栏。
//!
//! 相比 Slint OpenGL 窗口：
//! - 零 WGL/OpenGL 上下文开销，单块显示器内存占用仅 ~10 KB（而非 ~30–50 MB），无需预热；
//! - 原生 `WS_POPUP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST` + `WM_MOUSEACTIVATE => MA_NOACTIVATE`，
//!   绝不会出现在 Alt+Tab 列表中、绝不会冒出系统标题栏/文件名、绝不会抢占焦点；
//! - 拖拽靠近顶边吸附时重绘耗时 < 0.05ms，全程零卡顿。

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::null_mut;
use std::sync::OnceLock;

use rustpin_core::{PhysicalRect, Rgba};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::Ime::{ImmAssociateContext, HIMC};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, LoadCursorW, RegisterClassW,
    SetCursor, SetWindowPos, ShowWindow, UpdateLayeredWindow, HTCLIENT, HWND_TOPMOST, IDC_HAND,
    MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WM_ERASEBKGND, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
    WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

use super::dock::{
    on_dock_tab_clicked, on_dock_tab_hovered, on_dock_tab_right_clicked_screen,
    on_dock_tab_unhovered, BAR_PAD_X, TAB_LOGICAL_GAP, TAB_LOGICAL_W,
};

const CLASS_NAME: PCWSTR = w!("RustPin.WinPinDockBar");
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Copy)]
struct DockHitInfo {
    monitor: PhysicalRect,
    scale: f32,
    tab_count: usize,
    hovered_tab: Option<usize>,
    tracking_leave: bool,
}

thread_local! {
    static DOCK_HWND_INFO: RefCell<HashMap<isize, DockHitInfo>> = RefCell::new(HashMap::new());
}

fn ensure_class_registered() -> bool {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    *REGISTERED.get_or_init(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(dock_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        RegisterClassW(&wc) != 0
    })
}

fn hit_test_tab(local_x: i32, scale: f32, tab_count: usize) -> Option<usize> {
    if tab_count == 0 {
        return None;
    }
    let s = scale.clamp(1.0, 4.0);
    let lx = local_x as f32 / s;
    let rel = lx - BAR_PAD_X;
    if rel < 0.0 {
        return None;
    }
    let step = TAB_LOGICAL_W + TAB_LOGICAL_GAP;
    let idx = (rel / step).floor() as usize;
    if idx >= tab_count {
        return None;
    }
    let in_slot = rel - idx as f32 * step;
    if in_slot <= TAB_LOGICAL_W + 2.0 {
        Some(idx)
    } else {
        None
    }
}

unsafe extern "system" fn dock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let raw = hwnd.0 as isize;
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                if let Ok(h) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(h);
                }
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let local_x = (lparam.0 & 0xFFFF) as i16 as i32;
            let update = DOCK_HWND_INFO.with(|slot| {
                let mut map = slot.try_borrow_mut().ok()?;
                let info = map.get_mut(&raw)?;
                if !info.tracking_leave {
                    info.tracking_leave = true;
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                }
                let next_tab = hit_test_tab(local_x, info.scale, info.tab_count);
                let changed = next_tab != info.hovered_tab;
                info.hovered_tab = next_tab;
                Some((info.monitor, next_tab, changed))
            });
            if let Some((monitor, Some(idx), true)) = update {
                on_dock_tab_hovered(monitor, idx);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let was_tracking = DOCK_HWND_INFO.with(|slot| {
                let Ok(mut map) = slot.try_borrow_mut() else {
                    return false;
                };
                if let Some(info) = map.get_mut(&raw) {
                    info.tracking_leave = false;
                    info.hovered_tab = None;
                    return true;
                }
                false
            });
            if was_tracking {
                on_dock_tab_unhovered();
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let local_x = (lparam.0 & 0xFFFF) as i16 as i32;
            let hit = DOCK_HWND_INFO.with(|slot| {
                let map = slot.try_borrow().ok()?;
                let info = map.get(&raw)?;
                let idx = hit_test_tab(local_x, info.scale, info.tab_count)?;
                Some((info.monitor, idx))
            });
            if let Some((monitor, idx)) = hit {
                on_dock_tab_clicked(monitor, idx);
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let local_x = (lparam.0 & 0xFFFF) as i16 as i32;
            let hit = DOCK_HWND_INFO.with(|slot| {
                let map = slot.try_borrow().ok()?;
                let info = map.get(&raw)?;
                let idx = hit_test_tab(local_x, info.scale, info.tab_count)?;
                Some((info.monitor, idx))
            });
            if let Some((monitor, idx)) = hit {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                on_dock_tab_right_clicked_screen(monitor, idx, pt.x, pt.y);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 在预乘 BGRA 缓冲中按单像素叠加混合（支持透明底轨与圆角色块）。
#[inline]
fn blend_premul_pixel(buf: &mut [u8], w: usize, h: usize, x: i32, y: i32, c: Rgba, cov: f32) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || cov <= 0.0 {
        return;
    }
    let a = ((f32::from(c.a) * cov).round() as i32).clamp(0, 255) as u32;
    if a == 0 {
        return;
    }
    let idx = (y as usize * w + x as usize) * 4;
    let inv = 255 - a;
    let sb = (u32::from(c.b) * a + 127) / 255;
    let sg = (u32::from(c.g) * a + 127) / 255;
    let sr = (u32::from(c.r) * a + 127) / 255;
    buf[idx] = (sb + (u32::from(buf[idx]) * inv + 127) / 255).min(255) as u8;
    buf[idx + 1] = (sg + (u32::from(buf[idx + 1]) * inv + 127) / 255).min(255) as u8;
    buf[idx + 2] = (sr + (u32::from(buf[idx + 2]) * inv + 127) / 255).min(255) as u8;
    buf[idx + 3] = (a + (u32::from(buf[idx + 3]) * inv + 127) / 255).min(255) as u8;
}

/// 绘制顶部平直、底部圆角的抗锯齿矩形（可选 1px 描边）。
#[allow(clippy::too_many_arguments)]
fn draw_bottom_rounded_rect(
    buf: &mut [u8],
    buf_w: usize,
    buf_h: usize,
    x0: f32,
    y0: f32,
    rect_w: f32,
    rect_h: f32,
    bottom_radius: f32,
    fill: Rgba,
    border: Option<(Rgba, f32)>,
) {
    let r = bottom_radius.min(rect_w * 0.5).min(rect_h);
    let min_x = x0.floor().max(0.0) as i32;
    let max_x = (x0 + rect_w).ceil().min(buf_w as f32) as i32;
    let min_y = y0.floor().max(0.0) as i32;
    let max_y = (y0 + rect_h).ceil().min(buf_h as f32) as i32;

    for py in min_y..max_y {
        let fy = py as f32 + 0.5;
        for px in min_x..max_x {
            let fx = px as f32 + 0.5;
            // 计算到底部圆角矩形的有符号距离（顶边直角，底边两角为圆角）
            let d_left = x0 - fx;
            let d_right = fx - (x0 + rect_w);
            let d_top = y0 - fy;
            let d_bottom = fy - (y0 + rect_h);

            let dist = if fy > y0 + rect_h - r && fx < x0 + r {
                let dx = (x0 + r) - fx;
                let dy = fy - (y0 + rect_h - r);
                (dx * dx + dy * dy).sqrt() - r
            } else if fy > y0 + rect_h - r && fx > x0 + rect_w - r {
                let dx = fx - (x0 + rect_w - r);
                let dy = fy - (y0 + rect_h - r);
                (dx * dx + dy * dy).sqrt() - r
            } else {
                d_left.max(d_right).max(d_top).max(d_bottom)
            };

            let outer_cov = (0.5 - dist).clamp(0.0, 1.0);
            if outer_cov <= 0.0 {
                continue;
            }
            if let Some((border_col, bw)) = border {
                let inner_cov = (0.5 - (dist + bw)).clamp(0.0, 1.0);
                let border_cov = (outer_cov - inner_cov).clamp(0.0, 1.0);
                if inner_cov > 0.0 {
                    blend_premul_pixel(buf, buf_w, buf_h, px, py, fill, inner_cov);
                }
                if border_cov > 0.0 {
                    blend_premul_pixel(buf, buf_w, buf_h, px, py, border_col, border_cov);
                }
            } else {
                blend_premul_pixel(buf, buf_w, buf_h, px, py, fill, outer_cov);
            }
        }
    }
}

/// 单个显示器的 Windows 原生分层停靠栏窗口。
pub(in crate::settings_ui) struct WinPinDockBar {
    hwnd: HWND,
    monitor: PhysicalRect,
}

impl WinPinDockBar {
    pub(super) fn create(monitor: PhysicalRect, scale: f32) -> Option<Self> {
        if !ensure_class_registered() {
            return None;
        }
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                CLASS_NAME,
                PCWSTR::null(),
                WS_POPUP,
                monitor.x,
                monitor.y,
                1,
                1,
                None,
                None,
                hinst,
                None,
            )
            .ok()?
        };
        unsafe {
            let no_round: u32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(33),
                (&no_round as *const u32).cast::<c_void>(),
                size_of::<u32>() as u32,
            );
            let disable_anim = BOOL::from(true);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(3),
                (&disable_anim as *const BOOL).cast::<c_void>(),
                size_of::<BOOL>() as u32,
            );
            let _ = ImmAssociateContext(hwnd, HIMC::default());
        }
        DOCK_HWND_INFO.with(|slot| {
            slot.borrow_mut().insert(
                hwnd.0 as isize,
                DockHitInfo {
                    monitor,
                    scale,
                    tab_count: 0,
                    hovered_tab: None,
                    tracking_leave: false,
                },
            );
        });
        Some(Self { hwnd, monitor })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn update_and_show(
        &self,
        rect: PhysicalRect,
        scale: f32,
        colors: &[Rgba],
        active_idx: Option<usize>,
        snap_hint: bool,
        dark: bool,
        accent: Rgba,
    ) {
        let w = rect.width.max(1) as usize;
        let h = rect.height.max(1) as usize;
        let s = scale.clamp(1.0, 4.0);

        DOCK_HWND_INFO.with(|slot| {
            if let Some(info) = slot.borrow_mut().get_mut(&(self.hwnd.0 as isize)) {
                info.monitor = self.monitor;
                info.scale = s;
                info.tab_count = colors.len();
            }
        });

        let mut pixels = vec![0u8; w * h * 4];
        let rail_h = if colors.is_empty() {
            (8.0 * s).round().min(h as f32)
        } else if active_idx.is_some() {
            (12.0 * s).round().min(h as f32)
        } else {
            (9.0 * s).round().min(h as f32)
        };

        let (rail_bg, rail_border) = if snap_hint {
            (
                Rgba::new(accent.r, accent.g, accent.b, if dark { 72 } else { 52 }),
                Rgba::new(accent.r, accent.g, accent.b, 220),
            )
        } else if dark {
            (
                Rgba::new(0x1A, 0x20, 0x2C, 224),
                Rgba::new(0x47, 0x55, 0x69, 184),
            )
        } else {
            (
                Rgba::new(0xFF, 0xFF, 0xFF, 224),
                Rgba::new(0xCB, 0xD5, 0xE1, 216),
            )
        };

        draw_bottom_rounded_rect(
            &mut pixels,
            w,
            h,
            0.0,
            0.0,
            w as f32,
            rail_h,
            6.0 * s,
            rail_bg,
            Some((rail_border, (1.0 * s).max(1.0))),
        );

        if colors.is_empty() && snap_hint {
            let pill_w = (72.0 * s).min((w as f32 - 12.0 * s).max(20.0));
            let pill_h = (4.0 * s).max(2.0);
            let pill_x = (w as f32 - pill_w) * 0.5;
            draw_bottom_rounded_rect(
                &mut pixels,
                w,
                h,
                pill_x,
                1.0 * s,
                pill_w,
                pill_h,
                2.0 * s,
                accent,
                None,
            );
        } else {
            let active_border_col = if dark {
                Rgba::new(0xF8, 0xFA, 0xFC, 255)
            } else {
                Rgba::new(0x1E, 0x29, 0x3B, 255)
            };
            for (idx, &col) in colors.iter().enumerate() {
                let is_active = active_idx == Some(idx);
                let tx = (BAR_PAD_X + idx as f32 * (TAB_LOGICAL_W + TAB_LOGICAL_GAP)) * s;
                let tw = TAB_LOGICAL_W * s;
                let th = (if is_active { 9.0 } else { 6.0 }) * s;
                let border = is_active.then_some((active_border_col, (1.0 * s).max(1.0)));
                draw_bottom_rounded_rect(&mut pixels, w, h, tx, 0.0, tw, th, 3.0 * s, col, border);
            }
        }

        self.upload_layered(rect, &pixels);
    }

    fn upload_layered(&self, rect: PhysicalRect, premul_bgra: &[u8]) {
        let w = rect.width.max(1) as i32;
        let h = rect.height.max(1) as i32;
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mem_dc = CreateCompatibleDC(None);
            if mem_dc.is_invalid() {
                return;
            }
            let mut bits = null_mut();
            let Ok(bmp) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(mem_dc);
                return;
            };
            if !bmp.is_invalid() && !bits.is_null() {
                std::ptr::copy_nonoverlapping(
                    premul_bgra.as_ptr(),
                    bits.cast::<u8>(),
                    premul_bgra.len(),
                );
                let prev = SelectObject(mem_dc, bmp);
                let pt_dst = POINT {
                    x: rect.x,
                    y: rect.y,
                };
                let sz = SIZE { cx: w, cy: h };
                let pt_src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let _ = UpdateLayeredWindow(
                    self.hwnd,
                    None,
                    Some(&pt_dst),
                    Some(&sz),
                    mem_dc,
                    Some(&pt_src),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
                let _ = SelectObject(mem_dc, prev);
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            if !bmp.is_invalid() {
                let _ = DeleteObject(bmp);
            }
            let _ = DeleteDC(mem_dc);
        }
    }

    pub(super) fn hide(&self) {
        DOCK_HWND_INFO.with(|slot| {
            if let Some(info) = slot.borrow_mut().get_mut(&(self.hwnd.0 as isize)) {
                info.hovered_tab = None;
                info.tracking_leave = false;
            }
        });
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for WinPinDockBar {
    fn drop(&mut self) {
        let raw = self.hwnd.0 as isize;
        DOCK_HWND_INFO.with(|slot| {
            slot.borrow_mut().remove(&raw);
        });
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
