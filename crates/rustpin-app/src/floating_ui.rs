use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::size_of;
use std::ptr::null_mut;

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreatePen, CreateRoundRectRgn,
    CreateSolidBrush, DeleteDC, DeleteObject, EndPaint, FillRect, GetDC, GetDeviceCaps,
    GetStockObject, InvalidateRect, Rectangle, ReleaseDC, SelectObject, SetWindowRgn, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, LOGPIXELSX, NULL_BRUSH, PAINTSTRUCT, PS_SOLID,
    SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, ReleaseCapture, TrackMouseEvent, UnregisterHotKey,
    HOT_KEY_MODIFIERS, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, GetWindowRect, LoadCursorW,
    RegisterClassW, SendMessageW, SetCursor, SetLayeredWindowAttributes, SetWindowPos, ShowWindow,
    CS_HREDRAW, CS_VREDRAW, HTCAPTION, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_SIZEALL,
    LWA_COLORKEY, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE,
    WM_ERASEBKGND, WM_NCLBUTTONDOWN, WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::render::{draw_toolbar_grip, Surface};
use crate::text::{FontSet, TextAlign, TextRun, TextStyle};
use crate::theme::{
    ToolbarTheme, ACCENT, TOOLBAR_ACTIVE, TOOLBAR_BG, TOOLBAR_BORDER, TOOLBAR_HOVER, TOOLBAR_ICON,
    TOOLBAR_ICON_DISABLED, TOOLTIP_KEY_BG, WHITE,
};

pub(crate) const WM_MOUSELEAVE: u32 = 0x02A3;
const COLOR_KEY_MAGENTA: u32 = 0x00FF_00FF;
const HOLLOW_FRAME_CLASS: windows::core::PCWSTR = w!("RustPin.HollowFrameWindow");
const FLOATING_TOOLTIP_CLASS: windows::core::PCWSTR = w!("RustPin.FloatingTooltipWindow");

/// 统一绘制白底圆角工具栏底板与左侧 6 点抓手。
pub(crate) fn draw_toolbar_shell(
    surface: &mut Surface<'_>,
    width: i32,
    height: i32,
    grip_rect: PhysicalRect,
    t: ToolbarTheme,
) {
    let full = PhysicalRect::new(0, 0, width as u32, height as u32);
    surface.fill_rect(0, 0, width, height, WHITE);
    surface.fill_rounded_rect(full, t.bar_radius, TOOLBAR_BG);
    surface.stroke_rounded_rect(full, t.bar_radius, t.border_width, TOOLBAR_BORDER);

    let grip_cx = grip_rect.x as f32 + grip_rect.width as f32 * 0.5;
    let cy = height as f32 * 0.5;
    draw_toolbar_grip(surface, grip_cx, cy, t.scale);
}

/// 统一绘制工具栏按钮激活/悬停圆角底色。
pub(crate) fn draw_toolbar_button_bg(
    surface: &mut Surface<'_>,
    rect: PhysicalRect,
    active: bool,
    hovered: bool,
    disabled: bool,
    t: ToolbarTheme,
) {
    if active {
        surface.fill_rounded_rect(rect, t.btn_radius, TOOLBAR_ACTIVE);
    } else if hovered && !disabled {
        surface.fill_rounded_rect(rect, t.btn_radius, TOOLBAR_HOVER);
    }
}

/// 统一计算工具栏按钮图标前景色。
pub(crate) fn toolbar_icon_color(active: bool, disabled: bool) -> Rgba {
    if active {
        ACCENT
    } else if disabled {
        TOOLBAR_ICON_DISABLED
    } else {
        TOOLBAR_ICON
    }
}

/// 统一绘制工具栏竖向分组分隔线。
pub(crate) fn draw_toolbar_divider(surface: &mut Surface<'_>, x: i32, bar_h: i32, scale: f32) {
    let div_y = (9.0 * scale).round() as i32;
    let div_h = (bar_h - (18.0 * scale).round() as i32).max(4);
    surface.fill_rect(x, div_y, 1, div_h, TOOLBAR_BORDER);
}

/// 计算白底圆角按键提示气泡的物理像素尺寸。
pub(crate) fn measure_tooltip(label: &str, keys: &[&str], scale: f32) -> (i32, i32, i32, [i32; 3]) {
    let t = ToolbarTheme::for_scale(scale);
    let pad_x = t.tooltip_pad_x;
    let gap = (5.0 * t.scale).round() as i32;
    let tip_h = t.tooltip_h;
    let label_w = ((label.chars().count() as f32 * 13.5 + 4.0) * t.scale).round() as i32;

    let mut key_widths = [0i32; 3];
    let mut keys_total_w = 0i32;
    for (i, key) in keys.iter().take(3).enumerate() {
        let kw = (((key.chars().count() as f32 * 7.2 + 12.0).max(20.0)) * t.scale).round() as i32;
        key_widths[i] = kw;
        keys_total_w += gap + kw;
    }

    let tip_w = pad_x * 2 + label_w + keys_total_w;
    (tip_w, tip_h, label_w, key_widths)
}

/// 在给定 `Surface` 上绘制统一风格的白底黑字 + 灰底按键胶囊提示气泡。
pub(crate) fn draw_tooltip_card(
    surface: &mut Surface<'_>,
    tip_rect: PhysicalRect,
    label: &str,
    keys: &[&str],
    scale: f32,
    with_shadow: bool,
    texts: &mut Vec<TextRun>,
) {
    let t = ToolbarTheme::for_scale(scale);
    let (_, _, label_w, key_widths) = measure_tooltip(label, keys, scale);
    let pad_x = t.tooltip_pad_x;
    let gap = (5.0 * t.scale).round() as i32;
    let key_h = t.tooltip_key_h;
    let tip_radius = t.tooltip_radius;

    if with_shadow {
        surface.draw_soft_shadow(tip_rect, tip_radius, (2.5 * t.scale).round() as i32);
    }
    surface.fill_rounded_rect(tip_rect, tip_radius, TOOLBAR_BG);
    surface.stroke_rounded_rect(tip_rect, tip_radius, t.border_width, TOOLBAR_BORDER);

    let mut cx = tip_rect.x + pad_x;
    texts.push(TextRun {
        x: cx,
        y: tip_rect.y,
        width: label_w,
        height: tip_rect.height as i32,
        text: label.into(),
        style: TextStyle::UiSemibold,
        align: TextAlign::Center,
        color: TOOLBAR_ICON,
    });
    cx += label_w;

    let key_y = tip_rect.y + (tip_rect.height as i32 - key_h) / 2;
    for (i, key) in keys.iter().take(3).enumerate() {
        cx += gap;
        let kw = key_widths[i];
        let krc = PhysicalRect::new(cx, key_y, kw as u32, key_h as u32);
        surface.fill_rounded_rect(krc, t.tooltip_key_radius, TOOLTIP_KEY_BG);
        texts.push(TextRun {
            x: krc.x,
            y: krc.y,
            width: kw,
            height: key_h,
            text: (*key).into(),
            style: TextStyle::UiCaption,
            align: TextAlign::Center,
            color: TOOLBAR_ICON,
        });
        cx += kw;
    }
}

/// 根据目标选区计算悬浮栏的屏幕坐标（默认贴选区右下下方，触底时自动上翻）。
pub(crate) fn compute_floating_bar_pos(
    anchor: PhysicalRect,
    bar_w: i32,
    bar_h: i32,
    scale: f32,
) -> (i32, i32) {
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let margin = (10.0 * scale).round() as i32;
    let bar_x = (anchor.right() - bar_w).clamp(8, (screen_w - bar_w - 8).max(8));
    let bar_y = if anchor.bottom() + margin + bar_h + 8 <= screen_h {
        anchor.bottom() + margin
    } else if anchor.y - margin - bar_h >= 8 {
        anchor.y - margin - bar_h
    } else {
        (anchor.bottom() - margin - bar_h).max(8)
    };
    (bar_x, bar_y)
}

#[inline]
pub(crate) fn mouse_point(lparam: LPARAM) -> PhysicalPoint {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    PhysicalPoint::new(x, y)
}

pub(crate) fn track_mouse_leave(hwnd: HWND) {
    let mut tme = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    unsafe {
        let _ = TrackMouseEvent(&mut tme);
    }
}

pub(crate) fn begin_window_drag(hwnd: HWND) {
    unsafe {
        let _ = ReleaseCapture();
        SendMessageW(
            hwnd,
            WM_NCLBUTTONDOWN,
            WPARAM(HTCAPTION as usize),
            LPARAM(0),
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CursorKind {
    Arrow,
    Hand,
    Move,
}

pub(crate) fn apply_cursor(kind: CursorKind) -> bool {
    let id = match kind {
        CursorKind::Arrow => IDC_ARROW,
        CursorKind::Hand => IDC_HAND,
        CursorKind::Move => IDC_SIZEALL,
    };
    unsafe {
        if let Ok(cur) = LoadCursorW(None, id) {
            SetCursor(cur);
            return true;
        }
    }
    false
}

/// 将自绘 BGRA 像素缓冲与 ClearType 文本合成为双缓冲并一次性贴到目标 DC（无闪烁）。
pub(crate) fn blit_surface_with_texts(
    hdc: HDC,
    width: i32,
    height: i32,
    bgra: &[u8],
    fonts: &FontSet,
    texts: &[TextRun],
) {
    if width <= 0 || height <= 0 {
        return;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let mem_dc = CreateCompatibleDC(hdc);
        if mem_dc.is_invalid() {
            return;
        }
        let mut bits = null_mut();
        if let Ok(bitmap) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let prev = SelectObject(mem_dc, bitmap);
            let byte_len = (width as usize) * (height as usize) * 4;
            if bgra.len() >= byte_len && !bits.is_null() {
                std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, byte_len);
            }
            fonts.draw_runs(mem_dc, texts);
            let _ = BitBlt(hdc, 0, 0, width, height, mem_dc, 0, 0, SRCCOPY);
            SelectObject(mem_dc, prev);
            let _ = DeleteObject(bitmap);
        }
        let _ = DeleteDC(mem_dc);
    }
}

/// 为独立悬浮工具栏/弹层窗口启用 Win11 原生 DWM 抗锯齿圆角与柔和投影；旧版系统自动回退圆角区域裁剪。
pub(crate) fn apply_rounded_window_region(hwnd: HWND, width: i32, height: i32, radius: i32) {
    unsafe {
        let pref = DWMWCP_ROUND;
        let dwm_ok = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&pref as *const _) as *const _,
            size_of::<u32>() as u32,
        )
        .is_ok();
        if dwm_ok {
            let border = rgba_to_colorref(TOOLBAR_BORDER);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&border as *const _) as *const _,
                size_of::<u32>() as u32,
            );
            return;
        }
        let rgn = CreateRoundRectRgn(0, 0, width + 1, height + 1, radius * 2, radius * 2);
        if !rgn.is_invalid() {
            let _ = SetWindowRgn(hwnd, rgn, true);
        }
    }
}

/// 获取指定窗口当前所在显示器的 DPI 缩放倍率（1.0 ~ 3.0）。
pub(crate) fn window_scale_factor(hwnd: HWND) -> f32 {
    unsafe {
        let hdc = GetDC(hwnd);
        if hdc.is_invalid() {
            return 1.0;
        }
        let dpi = GetDeviceCaps(hdc, LOGPIXELSX);
        ReleaseDC(hwnd, hdc);
        (dpi as f32 / 96.0).clamp(1.0, 3.0)
    }
}

/// 临时全局 Esc 热键守卫（附带轮询兜底），析构时自动注销，确保任意焦点下均可按 Esc 退出。
pub(crate) struct GlobalEscGuard {
    hwnd: HWND,
    hotkey_id: i32,
    registered: bool,
    was_down: bool,
}

impl GlobalEscGuard {
    pub(crate) fn register(hwnd: HWND, hotkey_id: i32) -> Self {
        let registered = unsafe {
            RegisterHotKey(hwnd, hotkey_id, HOT_KEY_MODIFIERS(0), VK_ESCAPE.0 as u32).is_ok()
        };
        let was_down = unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0 };
        Self {
            hwnd,
            hotkey_id,
            registered,
            was_down,
        }
    }

    pub(crate) fn is_hotkey_registered(&self) -> bool {
        self.registered
    }

    /// 仅在系统热键注册失败时作为兜底检测 Esc 按下边沿。
    pub(crate) fn poll_fallback_pressed(&mut self) -> bool {
        if self.registered {
            return false;
        }
        let down = unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0 };
        let pressed = down && !self.was_down;
        self.was_down = down;
        pressed
    }
}

impl Drop for GlobalEscGuard {
    fn drop(&mut self) {
        if self.registered {
            unsafe {
                let _ = UnregisterHotKey(self.hwnd, self.hotkey_id);
            }
        }
    }
}

/// 镂空且鼠标穿透的置顶选区边框窗口，供长截图与区域录屏共用。
pub(crate) struct HollowFrameWindow {
    hwnd: HWND,
}

thread_local! {
    static FRAME_COLORS: RefCell<HashMap<isize, u32>> = RefCell::new(HashMap::new());
}

fn rgba_to_colorref(c: Rgba) -> u32 {
    (c.r as u32) | ((c.g as u32) << 8) | ((c.b as u32) << 16)
}

impl HollowFrameWindow {
    pub(crate) fn new(
        rect: PhysicalRect,
        border_color: Rgba,
    ) -> Result<Self, windows::core::Error> {
        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(hollow_frame_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: HOLLOW_FRAME_CLASS,
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }

        let pad = 3;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE,
                HOLLOW_FRAME_CLASS,
                w!(""),
                WS_POPUP,
                rect.x - pad,
                rect.y - pad,
                rect.width as i32 + pad * 2,
                rect.height as i32 + pad * 2,
                None,
                None,
                hinstance,
                None,
            )?
        };

        FRAME_COLORS.with(|map| {
            map.borrow_mut()
                .insert(hwnd.0 as isize, rgba_to_colorref(border_color));
        });

        unsafe {
            let _ =
                SetLayeredWindowAttributes(hwnd, COLORREF(COLOR_KEY_MAGENTA), 255, LWA_COLORKEY);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(Self { hwnd })
    }

    pub(crate) fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub(crate) fn set_color(&self, border_color: Rgba) {
        FRAME_COLORS.with(|map| {
            map.borrow_mut()
                .insert(self.hwnd.0 as isize, rgba_to_colorref(border_color));
        });
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }
}

impl Drop for HollowFrameWindow {
    fn drop(&mut self) {
        FRAME_COLORS.with(|map| {
            map.borrow_mut().remove(&(self.hwnd.0 as isize));
        });
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn hollow_frame_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_PAINT {
        let color = FRAME_COLORS.with(|map| {
            map.borrow()
                .get(&(hwnd.0 as isize))
                .copied()
                .unwrap_or(0x00FF_8925)
        });
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let bg = CreateSolidBrush(COLORREF(COLOR_KEY_MAGENTA));
        FillRect(hdc, &ps.rcPaint, bg);
        let _ = DeleteObject(bg);

        let pen = CreatePen(PS_SOLID, 3, COLORREF(color));
        let old_pen = SelectObject(hdc, pen);
        let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
        let _ = Rectangle(
            hdc,
            ps.rcPaint.left + 1,
            ps.rcPaint.top + 1,
            ps.rcPaint.right - 1,
            ps.rcPaint.bottom - 1,
        );
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        let _ = DeleteObject(pen);
        let _ = EndPaint(hwnd, &ps);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

struct TooltipRenderState {
    label: &'static str,
    keys: &'static [&'static str],
    scale: f32,
    width: i32,
    height: i32,
}

thread_local! {
    static ACTIVE_TOOLTIP: RefCell<Option<TooltipRenderState>> = const { RefCell::new(None) };
}

/// 独立悬浮栏共用的白底圆角按键提示气泡，样式与主截图工具栏保持完全一致。
pub(crate) struct FloatingTooltip {
    hwnd: HWND,
    scale: f32,
    visible: bool,
    last_label: Option<&'static str>,
}

impl FloatingTooltip {
    pub(crate) fn new(scale: f32) -> Result<Self, windows::core::Error> {
        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(tooltip_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: FLOATING_TOOLTIP_CLASS,
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                FLOATING_TOOLTIP_CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                hinstance,
                None,
            )?
        };
        Ok(Self {
            hwnd,
            scale,
            visible: false,
            last_label: None,
        })
    }

    pub(crate) fn show_for_button(
        &mut self,
        bar_hwnd: HWND,
        btn_rect: PhysicalRect,
        label: &'static str,
        keys: &'static [&'static str],
    ) {
        let mut bar_rc = RECT::default();
        unsafe {
            if GetWindowRect(bar_hwnd, &mut bar_rc).is_err() {
                return;
            }
        }

        let s = self.scale;
        let t = ToolbarTheme::for_scale(s);
        let (tip_w, tip_h, _, _) = measure_tooltip(label, keys, s);
        let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
        let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
        let anchor_cx = bar_rc.left + btn_rect.x + btn_rect.width as i32 / 2;
        let tip_gap = t.tooltip_gap;
        let tip_x = (anchor_cx - tip_w / 2).clamp(8, (screen_w - tip_w - 8).max(8));
        let tip_y = if bar_rc.top - tip_gap - tip_h >= 4 {
            bar_rc.top - tip_gap - tip_h
        } else {
            (bar_rc.bottom + tip_gap).min((screen_h - tip_h - 4).max(4))
        };

        ACTIVE_TOOLTIP.with(|slot| {
            *slot.borrow_mut() = Some(TooltipRenderState {
                label,
                keys,
                scale: s,
                width: tip_w,
                height: tip_h,
            });
        });

        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                tip_x,
                tip_y,
                tip_w,
                tip_h,
                SWP_NOACTIVATE,
            );
        }
        apply_rounded_window_region(self.hwnd, tip_w, tip_h, (9.0 * s).round() as i32);
        unsafe {
            if !self.visible {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                self.visible = true;
            }
            if self.last_label != Some(label) || self.visible {
                self.last_label = Some(label);
                let _ = InvalidateRect(self.hwnd, None, false);
            }
        }
    }

    pub(crate) fn hide(&mut self) {
        if self.visible {
            self.visible = false;
            self.last_label = None;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for FloatingTooltip {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn tooltip_wnd_proc(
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
            ACTIVE_TOOLTIP.with(|slot| {
                if let Some(tip) = slot.borrow().as_ref() {
                    let w = tip.width;
                    let h = tip.height;
                    let s = tip.scale;
                    let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
                    let mut texts = Vec::with_capacity(4);
                    {
                        let mut surface = Surface::new(w as usize, h as usize, &mut bgra);
                        surface.fill_rect(0, 0, w, h, WHITE);
                        draw_tooltip_card(
                            &mut surface,
                            PhysicalRect::new(0, 0, w as u32, h as u32),
                            tip.label,
                            tip.keys,
                            s,
                            false,
                            &mut texts,
                        );
                    }
                    let fonts = FontSet::new(s);
                    blit_surface_with_texts(hdc, w, h, &bgra, &fonts, &texts);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
