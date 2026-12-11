use std::cell::RefCell;

use rustpin_capture::gdi::capture_gdi;
use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect, Rgba};
use rustpin_platform::{save_png_with_dialog, write_image_to_clipboard, PlatformError};
use rustpin_stitch::{ScrollStitcher, StitchUpdate};
use tracing::{error, info};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, HDC, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, KillTimer, PostMessageW,
    RegisterClassW, SetTimer, SetWindowPos, WindowFromPoint, CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST,
    SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, WM_DESTROY, WM_ERASEBKGND, WM_HOTKEY, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_MOVE, WM_PAINT, WM_SETCURSOR, WM_TIMER,
    WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::floating_ui::{
    apply_cursor, apply_rounded_window_region, begin_window_drag, blit_surface_with_texts,
    compute_floating_bar_pos, draw_toolbar_button_bg, draw_toolbar_divider, draw_toolbar_shell,
    mouse_point, toolbar_icon_color, track_mouse_leave, window_scale_factor, CursorKind,
    FloatingTooltip, GlobalEscGuard, HollowFrameWindow, WM_MOUSELEAVE,
};
use crate::pin;
use crate::render::{draw_chevron, draw_toolbar_icon, Surface};
use crate::session::ToolbarAction;
use crate::text::{FontSet, TextAlign, TextRun, TextStyle};
use crate::theme::{ToolbarTheme, ACCENT, SUCCESS_GREEN, TEXT_MUTED, TOOLBAR_HOVER, TOOLBAR_ICON};

const STITCH_BAR_CLASS: windows::core::PCWSTR = w!("RustPin.StitchBarWindow");
const STITCH_PREVIEW_CLASS: windows::core::PCWSTR = w!("RustPin.StitchPreviewWindow");

const TIMER_CAPTURE: usize = 1;
const TIMER_AUTO_SCROLL: usize = 2;
const HOTKEY_ESC_STITCH: i32 = 0x5101;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StitchBtn {
    AutoScroll,
    Pin,
    Save,
    Cancel,
    Copy,
}

impl StitchBtn {
    const fn tooltip_parts(self, auto_scrolling: bool) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::AutoScroll => {
                if auto_scrolling {
                    ("停止滚动", &[])
                } else {
                    ("自动滚动", &[])
                }
            }
            Self::Pin => ("贴图", &[]),
            Self::Save => ("保存", &[]),
            Self::Cancel => ("取消", &["Esc"]),
            Self::Copy => ("复制", &[]),
        }
    }
}

#[derive(Clone, Copy)]
struct StitchBtnRect {
    kind: StitchBtn,
    rect: PhysicalRect,
}

struct StitchBarLayout {
    m: ToolbarTheme,
    width: i32,
    grip_rect: PhysicalRect,
    size_rect: PhysicalRect,
    arrow_cx: f32,
    divider_x: i32,
    dir_pill_rect: PhysicalRect,
    buttons: [StitchBtnRect; 5],
}

impl StitchBarLayout {
    fn compute(scale: f32) -> Self {
        let m = ToolbarTheme::for_scale(scale);
        let s = m.scale;
        let div_w = m.divider_w;
        let size_w = (108.0 * s).round() as i32;
        let arrow_w = (22.0 * s).round() as i32;
        let dir_w = (76.0 * s).round() as i32;
        let dir_h = (32.0 * s).round() as i32;
        let by = m.pad_y;

        let mut cx = m.pad_x;
        let grip_rect = PhysicalRect::new(cx, by, m.grip_w as u32, m.btn_size as u32);
        cx += m.grip_w + m.gap;

        let size_rect = PhysicalRect::new(cx, by, size_w as u32, m.btn_size as u32);
        cx += size_w;

        let arrow_cx = cx as f32 + arrow_w as f32 * 0.5;
        cx += arrow_w;

        let divider_x = cx + div_w / 2;
        cx += div_w;

        let dir_y = (m.bar_h - dir_h) / 2;
        let dir_pill_rect = PhysicalRect::new(cx, dir_y, dir_w as u32, dir_h as u32);
        cx += dir_w + (8.0 * s).round() as i32;

        let kinds = [
            StitchBtn::AutoScroll,
            StitchBtn::Pin,
            StitchBtn::Save,
            StitchBtn::Cancel,
            StitchBtn::Copy,
        ];
        let mut buttons = [StitchBtnRect {
            kind: StitchBtn::Copy,
            rect: PhysicalRect::default(),
        }; 5];
        for (i, kind) in kinds.into_iter().enumerate() {
            buttons[i] = StitchBtnRect {
                kind,
                rect: PhysicalRect::new(cx, by, m.btn_size as u32, m.btn_size as u32),
            };
            cx += m.btn_size + m.gap;
        }
        let width = cx - m.gap + m.pad_x;

        Self {
            m,
            width,
            grip_rect,
            size_rect,
            arrow_cx,
            divider_x,
            dir_pill_rect,
            buttons,
        }
    }

    fn hit_button(&self, pt: PhysicalPoint) -> Option<StitchBtnRect> {
        self.buttons.iter().copied().find(|b| b.rect.contains(pt))
    }
}

struct PreviewMetrics {
    x: i32,
    bottom_anchor: i32,
    width: i32,
    height: i32,
    max_height: i32,
}

impl PreviewMetrics {
    fn compute(rect: PhysicalRect, scale: f32, screen_h: i32) -> (i32, i32, Self) {
        let width = (rect.width as f32 * 0.22)
            .round()
            .clamp(150.0 * scale, 220.0 * scale) as i32;
        let gap = (10.0 * scale).round() as i32;
        let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };

        // 优先停靠在选区左侧底齐，左侧空间不足时自动切到右侧
        let x = if rect.x - gap - width >= 8 {
            rect.x - gap - width
        } else if rect.right() + gap + width + 8 <= screen_w {
            rect.right() + gap
        } else if rect.x > screen_w - rect.right() {
            8
        } else {
            (screen_w - width - 8).max(8)
        };

        let bottom_anchor = rect.bottom().min(screen_h - 8);
        let max_height = (rect.height as i32)
            .min((bottom_anchor - 8).max(120))
            .max(120);

        let init_h = ((rect.height as u64 * width as u64) / rect.width.max(1) as u64) as i32;
        let height = init_h.clamp((64.0 * scale).round() as i32, max_height);
        let y = (bottom_anchor - height).max(8);

        (
            x,
            y,
            Self {
                x,
                bottom_anchor,
                width,
                height,
                max_height,
            },
        )
    }

    fn desired_height(&self, total_w: u32, total_h: u32, scale: f32) -> i32 {
        let scaled_h = ((total_h as u64 * self.width as u64) / total_w.max(1) as u64) as i32;
        scaled_h.clamp((64.0 * scale).round() as i32, self.max_height)
    }

    fn top_y(&self, height: i32) -> i32 {
        (self.bottom_anchor - height).max(8)
    }
}

struct StitchSessionState {
    rect: PhysicalRect,
    frame: HollowFrameWindow,
    bar_hwnd: HWND,
    preview_hwnd: HWND,
    tooltip: FloatingTooltip,
    esc_guard: GlobalEscGuard,
    layout: StitchBarLayout,
    preview: PreviewMetrics,
    fonts: FontSet,
    bgra: Vec<u8>,
    preview_bgra: Vec<u8>,
    stitcher: ScrollStitcher,
    auto_scrolling: bool,
    scroll_anim_phase: f32,
    stale_ticks: u32,
    hovered: Option<StitchBtn>,
    hovering_grip: bool,
    tracking_mouse: bool,
}

thread_local! {
    static ACTIVE_STITCH: RefCell<Option<StitchSessionState>> = const { RefCell::new(None) };
}

/// 启动长截图悬浮框、侧边实时缩略图预览窗与自绘白底圆角工具栏
pub fn spawn_stitch_session(rect: PhysicalRect) -> Result<(), PlatformError> {
    close_active_stitch();

    let first_frame = capture_gdi(rect).map_err(|_| windows::core::Error::from_win32())?;
    let stitcher = ScrollStitcher::new(&first_frame);

    let frame = HollowFrameWindow::new(rect, ACCENT)?;
    let scale = window_scale_factor(frame.hwnd());
    let layout = StitchBarLayout::compute(scale);
    let (bar_x, bar_y) = compute_floating_bar_pos(rect, layout.width, layout.m.bar_h, scale);

    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let (prev_x, prev_y, preview) = PreviewMetrics::compute(rect, scale, screen_h);

    let hinstance = unsafe { GetModuleHandleW(None)? };
    let bar_wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(bar_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: STITCH_BAR_CLASS,
        ..Default::default()
    };
    let preview_wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(preview_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: STITCH_PREVIEW_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&bar_wc);
        RegisterClassW(&preview_wc);
    }

    let bar_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            STITCH_BAR_CLASS,
            w!("RustPin 长截图"),
            WS_POPUP | WS_VISIBLE,
            bar_x,
            bar_y,
            layout.width,
            layout.m.bar_h,
            None,
            None,
            hinstance,
            None,
        )?
    };
    apply_rounded_window_region(
        bar_hwnd,
        layout.width,
        layout.m.bar_h,
        layout.m.bar_radius.round() as i32,
    );

    let preview_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            STITCH_PREVIEW_CLASS,
            w!(""),
            WS_POPUP | WS_VISIBLE,
            prev_x,
            prev_y,
            preview.width,
            preview.height,
            None,
            None,
            hinstance,
            None,
        )?
    };

    let esc_guard = GlobalEscGuard::register(bar_hwnd, HOTKEY_ESC_STITCH);
    let tooltip = FloatingTooltip::new(scale)?;
    let bgra = vec![0u8; (layout.width as usize) * (layout.m.bar_h as usize) * 4];
    let preview_bgra = vec![0u8; (preview.width as usize) * (preview.max_height as usize) * 4];
    let fonts = FontSet::new(scale);

    ACTIVE_STITCH.with(|slot| {
        *slot.borrow_mut() = Some(StitchSessionState {
            rect,
            frame,
            bar_hwnd,
            preview_hwnd,
            tooltip,
            esc_guard,
            layout,
            preview,
            fonts,
            bgra,
            preview_bgra,
            stitcher,
            auto_scrolling: false,
            scroll_anim_phase: 0.0,
            stale_ticks: 0,
            hovered: None,
            hovering_grip: false,
            tracking_mouse: false,
        });
    });

    unsafe {
        SetTimer(bar_hwnd, TIMER_CAPTURE, 100, None);
        let _ = InvalidateRect(bar_hwnd, None, false);
        let _ = InvalidateRect(preview_hwnd, None, false);
    }

    info!(
        width = rect.width,
        height = rect.height,
        "started long screenshot session"
    );
    Ok(())
}

fn close_active_stitch() {
    let old = ACTIVE_STITCH.with(|slot| slot.borrow_mut().take());
    if let Some(state) = old {
        unsafe {
            let _ = KillTimer(state.bar_hwnd, TIMER_CAPTURE);
            let _ = KillTimer(state.bar_hwnd, TIMER_AUTO_SCROLL);
            let _ = DestroyWindow(state.preview_hwnd);
            let _ = DestroyWindow(state.bar_hwnd);
        }
    }
}

fn export_snapshot() -> Option<CapturedFrame> {
    ACTIVE_STITCH.with(|slot| slot.borrow().as_ref().map(|s| s.stitcher.snapshot()))
}

/// 直接向选区中心下的目标窗口投递平滑滚轮消息，完全不移动系统鼠标指针，彻底消除光标闪烁。
fn post_smooth_wheel_scroll(
    rect: PhysicalRect,
    frame_hwnd: HWND,
    bar_hwnd: HWND,
    preview_hwnd: HWND,
) {
    let cx = rect.x + rect.width as i32 / 2;
    let cy = rect.y + rect.height as i32 / 2;
    unsafe {
        let target = WindowFromPoint(POINT { x: cx, y: cy });
        if target.0.is_null()
            || target == frame_hwnd
            || target == bar_hwnd
            || target == preview_hwnd
        {
            return;
        }
        // 使用细腻的 -72 增量（0.6 格滚轮）配合 55ms 定时器，实现平滑匀速下滑效果
        let delta: i16 = -72;
        let wparam = WPARAM(((delta as u16) as usize) << 16);
        let lparam = LPARAM((((cy as u16) as isize) << 16) | ((cx as u16) as isize));
        let _ = PostMessageW(target, WM_MOUSEWHEEL, wparam, lparam);
    }
}

fn sync_preview_window(state: &mut StitchSessionState) {
    let desired_h = state.preview.desired_height(
        state.stitcher.width(),
        state.stitcher.total_height(),
        state.layout.m.scale,
    );
    if desired_h != state.preview.height {
        state.preview.height = desired_h;
        let top_y = state.preview.top_y(desired_h);
        unsafe {
            let _ = SetWindowPos(
                state.preview_hwnd,
                HWND_TOPMOST,
                state.preview.x,
                top_y,
                state.preview.width,
                desired_h,
                SWP_NOACTIVATE,
            );
        }
    }
    unsafe {
        let _ = InvalidateRect(state.preview_hwnd, None, false);
    }
}

fn render_preview_window(state: &mut StitchSessionState, hdc: HDC) {
    let w = state.preview.width;
    let h = state.preview.height;
    let border = (2.0 * state.layout.m.scale).round().max(2.0) as i32;

    let total_w = state.stitcher.width().max(1) as usize;
    let total_h = state.stitcher.total_height().max(1) as usize;
    let frame_h = state.stitcher.frame_height().max(1) as usize;

    let visible_src_h = ((h as u64 * total_w as u64) / w.max(1) as u64).max(1) as usize;
    let (src_y_start, src_h) = if total_h <= visible_src_h {
        (0, total_h)
    } else {
        (total_h - visible_src_h, visible_src_h)
    };

    let byte_len = (w as usize) * (h as usize) * 4;
    if state.preview_bgra.len() < byte_len {
        state.preview_bgra.resize(byte_len, 0);
    }
    let slice = &mut state.preview_bgra[..byte_len];

    // 铺满纯画面缩略图（无标题栏、无白边）
    state.stitcher.render_preview_into(
        slice,
        w as usize,
        0,
        0,
        w as usize,
        h as usize,
        src_y_start,
        src_h,
    );

    {
        let mut surface = Surface::new(w as usize, h as usize, slice);
        // 外围蓝色边框（已拼接区域）
        surface.fill_rect(0, 0, w, border, ACCENT);
        surface.fill_rect(0, h - border, w, border, ACCENT);
        surface.fill_rect(0, 0, border, h, ACCENT);
        surface.fill_rect(w - border, 0, border, h, ACCENT);

        // 底部当前可视采集区绿色高亮框
        let cur_h = ((frame_h as u64 * h as u64) / src_h.max(1) as u64)
            .clamp(border as u64 * 4, h as u64) as i32;
        let cur_y = (h - cur_h).max(0);
        surface.fill_rect(0, cur_y, w, border, SUCCESS_GREEN);
        surface.fill_rect(0, h - border, w, border, SUCCESS_GREEN);
        surface.fill_rect(0, cur_y, border, cur_h, SUCCESS_GREEN);
        surface.fill_rect(w - border, cur_y, border, cur_h, SUCCESS_GREEN);
    }

    blit_surface_with_texts(hdc, w, h, slice, &state.fonts, &[]);
}

fn render_stitch_bar(state: &mut StitchSessionState, hdc: HDC) {
    let m = state.layout.m;
    let w = state.layout.width;
    let h = m.bar_h;
    let s = m.scale;

    let mut texts = Vec::with_capacity(4);
    {
        let mut surface = Surface::new(w as usize, h as usize, &mut state.bgra);
        draw_toolbar_shell(&mut surface, w, h, state.layout.grip_rect, m);

        let cy = h as f32 * 0.5;
        let size_text = format!(
            "{} x {}",
            state.stitcher.width(),
            state.stitcher.total_height()
        );
        texts.push(TextRun {
            x: state.layout.size_rect.x,
            y: state.layout.size_rect.y,
            width: state.layout.size_rect.width as i32,
            height: state.layout.size_rect.height as i32,
            text: size_text,
            style: TextStyle::UiValue,
            align: TextAlign::Center,
            color: TEXT_MUTED,
        });

        let ax = state.layout.arrow_cx;
        surface.draw_line_aa(ax, cy - 6.5 * s, ax, cy + 6.5 * s, m.stroke_w, TOOLBAR_ICON);
        surface.draw_line_aa(
            ax,
            cy - 6.5 * s,
            ax - 3.0 * s,
            cy - 3.3 * s,
            m.stroke_w,
            TOOLBAR_ICON,
        );
        surface.draw_line_aa(
            ax,
            cy - 6.5 * s,
            ax + 3.0 * s,
            cy - 3.3 * s,
            m.stroke_w,
            TOOLBAR_ICON,
        );
        surface.draw_line_aa(
            ax,
            cy + 6.5 * s,
            ax - 3.0 * s,
            cy + 3.3 * s,
            m.stroke_w,
            TOOLBAR_ICON,
        );
        surface.draw_line_aa(
            ax,
            cy + 6.5 * s,
            ax + 3.0 * s,
            cy + 3.3 * s,
            m.stroke_w,
            TOOLBAR_ICON,
        );

        draw_toolbar_divider(&mut surface, state.layout.divider_x, h, s);

        let pill = state.layout.dir_pill_rect;
        surface.fill_rounded_rect(pill, pill.height as f32 * 0.5, TOOLBAR_HOVER);
        texts.push(TextRun {
            x: pill.x + (6.0 * s).round() as i32,
            y: pill.y,
            width: (pill.width as i32 - (22.0 * s).round() as i32).max(24),
            height: pill.height as i32,
            text: "纵向".into(),
            style: TextStyle::UiSemibold,
            align: TextAlign::Center,
            color: TOOLBAR_ICON,
        });
        draw_chevron(&mut surface, pill.right() as f32 - 12.0 * s, cy, s, false);

        for btn in state.layout.buttons {
            let active = btn.kind == StitchBtn::AutoScroll && state.auto_scrolling;
            let hovered = state.hovered == Some(btn.kind);
            draw_toolbar_button_bg(&mut surface, btn.rect, active, hovered, false, m);
            let icon_color = toolbar_icon_color(active, false);
            let is = m.icon_scale;
            let iw = (1.7 * is).max(1.4);
            let bcx = btn.rect.x as f32 + btn.rect.width as f32 * 0.5;
            let bcy = btn.rect.y as f32 + btn.rect.height as f32 * 0.5;
            match btn.kind {
                StitchBtn::AutoScroll => {
                    let r = PhysicalRect::new(
                        (bcx - 5.2 * is).round() as i32,
                        (bcy - 6.6 * is).round() as i32,
                        (10.4 * is).round() as u32,
                        (13.2 * is).round() as u32,
                    );
                    surface.stroke_rounded_rect(r, 5.0 * is, iw, icon_color);
                    if active {
                        // 自动滚动激活态：柔和向下循环滑移的双箭头流动动画
                        for wave in [0.0f32, 0.5] {
                            let t = (state.scroll_anim_phase + wave) % 1.0;
                            let alpha = ((t * std::f32::consts::PI).sin() * 255.0)
                                .round()
                                .clamp(0.0, 255.0) as u8;
                            let c = Rgba::new(ACCENT.r, ACCENT.g, ACCENT.b, alpha);
                            let ay = bcy + (t - 0.5) * 5.8 * is;
                            surface.draw_line_aa(
                                bcx - 2.4 * is,
                                ay - 1.3 * is,
                                bcx,
                                ay + 1.3 * is,
                                iw,
                                c,
                            );
                            surface.draw_line_aa(
                                bcx + 2.4 * is,
                                ay - 1.3 * is,
                                bcx,
                                ay + 1.3 * is,
                                iw,
                                c,
                            );
                        }
                    } else {
                        surface.draw_line_aa(
                            bcx,
                            bcy - 3.0 * is,
                            bcx,
                            bcy + 3.2 * is,
                            iw,
                            icon_color,
                        );
                        surface.draw_line_aa(
                            bcx,
                            bcy + 3.2 * is,
                            bcx - 2.4 * is,
                            bcy + 0.8 * is,
                            iw,
                            icon_color,
                        );
                        surface.draw_line_aa(
                            bcx,
                            bcy + 3.2 * is,
                            bcx + 2.4 * is,
                            bcy + 0.8 * is,
                            iw,
                            icon_color,
                        );
                    }
                }
                StitchBtn::Pin => {
                    draw_toolbar_icon(&mut surface, ToolbarAction::Pin, bcx, bcy, is, icon_color)
                }
                StitchBtn::Save => {
                    draw_toolbar_icon(&mut surface, ToolbarAction::Save, bcx, bcy, is, icon_color)
                }
                StitchBtn::Cancel => draw_toolbar_icon(
                    &mut surface,
                    ToolbarAction::Cancel,
                    bcx,
                    bcy,
                    is,
                    icon_color,
                ),
                StitchBtn::Copy => {
                    draw_toolbar_icon(&mut surface, ToolbarAction::Copy, bcx, bcy, is, icon_color)
                }
            }
        }
    }

    blit_surface_with_texts(hdc, w, h, &state.bgra, &state.fonts, &texts);
}

unsafe extern "system" fn preview_wnd_proc(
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
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    render_preview_window(state, hdc);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn bar_wnd_proc(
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
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    render_stitch_bar(state, hdc);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOVE => {
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.tooltip.hide();
                }
            });
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 == HOTKEY_ESC_STITCH as usize => {
            close_active_stitch();
            LRESULT(0)
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => {
            close_active_stitch();
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = mouse_point(lparam);
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !state.tracking_mouse {
                        track_mouse_leave(hwnd);
                        state.tracking_mouse = true;
                    }
                    let hit = state.layout.hit_button(pt);
                    let next = hit.map(|b| b.kind);
                    state.hovering_grip = state.layout.grip_rect.contains(pt);
                    if next != state.hovered {
                        state.hovered = next;
                        if let Some(btn) = hit {
                            let (label, keys) = btn.kind.tooltip_parts(state.auto_scrolling);
                            state.tooltip.show_for_button(hwnd, btn.rect, label, keys);
                        } else {
                            state.tooltip.hide();
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.tracking_mouse = false;
                    state.hovering_grip = false;
                    state.tooltip.hide();
                    if state.hovered.take().is_some() {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let kind = ACTIVE_STITCH.with(|slot| {
                slot.borrow().as_ref().map(|s| {
                    if s.hovered.is_some() {
                        CursorKind::Hand
                    } else if s.hovering_grip {
                        CursorKind::Move
                    } else {
                        CursorKind::Arrow
                    }
                })
            });
            if let Some(k) = kind {
                if apply_cursor(k) {
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            let pt = mouse_point(lparam);
            let clicked = ACTIVE_STITCH.with(|slot| {
                let state = slot.borrow();
                let s = state.as_ref()?;
                if s.layout.grip_rect.contains(pt) {
                    return Some(Err(()));
                }
                s.layout.hit_button(pt).map(Ok)
            });

            match clicked {
                Some(Err(())) => {
                    ACTIVE_STITCH.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            state.tooltip.hide();
                        }
                    });
                    begin_window_drag(hwnd);
                }
                Some(Ok(btn)) if btn.kind == StitchBtn::AutoScroll => {
                    ACTIVE_STITCH.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            state.auto_scrolling = !state.auto_scrolling;
                            state.stale_ticks = 0;
                            state.scroll_anim_phase = 0.0;
                            if state.auto_scrolling {
                                SetTimer(state.bar_hwnd, TIMER_AUTO_SCROLL, 55, None);
                            } else {
                                let _ = KillTimer(state.bar_hwnd, TIMER_AUTO_SCROLL);
                            }
                            let (label, keys) = btn.kind.tooltip_parts(state.auto_scrolling);
                            state.tooltip.show_for_button(hwnd, btn.rect, label, keys);
                            let _ = InvalidateRect(state.bar_hwnd, None, false);
                        }
                    });
                }
                Some(Ok(btn)) if btn.kind == StitchBtn::Pin => {
                    if let Some(frame) = export_snapshot() {
                        close_active_stitch();
                        if let Err(err) = pin::spawn_pin_window(frame) {
                            error!("failed to pin stitched image: {err}");
                        }
                    }
                }
                Some(Ok(btn)) if btn.kind == StitchBtn::Save => {
                    if let Some(frame) = export_snapshot() {
                        close_active_stitch();
                        match save_png_with_dialog(HWND::default(), &frame) {
                            Ok(Some(path)) => info!(?path, "saved stitched PNG"),
                            Ok(None) => {}
                            Err(err) => error!("failed to save stitched PNG: {err}"),
                        }
                    }
                }
                Some(Ok(btn)) if btn.kind == StitchBtn::Copy => {
                    if let Some(frame) = export_snapshot() {
                        close_active_stitch();
                        if let Err(err) = write_image_to_clipboard(&frame) {
                            error!("failed to copy stitched image: {err}");
                        }
                    }
                }
                Some(Ok(btn)) if btn.kind == StitchBtn::Cancel => close_active_stitch(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let timer_id = wparam.0;
            if timer_id == TIMER_CAPTURE {
                let mut should_close = false;
                ACTIVE_STITCH.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut() {
                        if state.esc_guard.poll_fallback_pressed() {
                            should_close = true;
                            return;
                        }
                        if let Ok(frame) = capture_gdi(state.rect) {
                            match state.stitcher.add_frame(&frame) {
                                StitchUpdate::Appended { .. } => {
                                    state.stale_ticks = 0;
                                    let _ = InvalidateRect(state.bar_hwnd, None, false);
                                    sync_preview_window(state);
                                }
                                _ if state.auto_scrolling => {
                                    state.stale_ticks += 1;
                                    // 连续约 1.2 秒未产生新内容，自动停止滚动避免空跑
                                    if state.stale_ticks >= 12 {
                                        state.auto_scrolling = false;
                                        let _ = KillTimer(state.bar_hwnd, TIMER_AUTO_SCROLL);
                                        let _ = InvalidateRect(state.bar_hwnd, None, false);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                });
                if should_close {
                    close_active_stitch();
                }
            } else if timer_id == TIMER_AUTO_SCROLL {
                let scroll_target = ACTIVE_STITCH.with(|slot| {
                    let mut guard = slot.borrow_mut();
                    let state = guard.as_mut()?;
                    if !state.auto_scrolling {
                        return None;
                    }
                    state.scroll_anim_phase = (state.scroll_anim_phase + 0.085) % 1.0;
                    let _ = InvalidateRect(state.bar_hwnd, None, false);
                    Some((
                        state.rect,
                        state.frame.hwnd(),
                        state.bar_hwnd,
                        state.preview_hwnd,
                    ))
                });
                if let Some((rect, fh, bh, ph)) = scroll_target {
                    post_smooth_wheel_scroll(rect, fh, bh, ph);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
