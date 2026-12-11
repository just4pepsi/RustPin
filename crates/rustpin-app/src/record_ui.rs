use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rustpin_capture::gdi::capture_gdi;
use rustpin_core::{PhysicalPoint, PhysicalRect};
use rustpin_platform::PlatformError;
use rustpin_recorder::{GifRecorder, RecordConfig};
use tracing::{error, info};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, HDC, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, GetWindowRect, KillTimer,
    MessageBoxW, RegisterClassW, SetTimer, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW,
    HWND_TOPMOST, MB_ICONINFORMATION, MB_OK, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOSIZE,
    SW_HIDE, SW_SHOWNOACTIVATE, WM_DESTROY, WM_ERASEBKGND, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_MOVE, WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::floating_ui::{
    apply_cursor, apply_rounded_window_region, begin_window_drag, blit_surface_with_texts,
    compute_floating_bar_pos, draw_toolbar_button_bg, draw_toolbar_divider, draw_toolbar_shell,
    mouse_point, toolbar_icon_color, track_mouse_leave, window_scale_factor, CursorKind,
    FloatingTooltip, GlobalEscGuard, HollowFrameWindow, WM_MOUSELEAVE,
};
use crate::render::{draw_toolbar_icon, Surface};
use crate::session::ToolbarAction;
use crate::text::{FontSet, TextAlign, TextRun, TextStyle};
use crate::theme::{
    ToolbarTheme, ACCENT, DANGER, DANGER_SOFT, TEXT_HINT, TOOLBAR_BG, TOOLBAR_BORDER,
    TOOLBAR_HOVER, TOOLBAR_ICON, WHITE,
};

const RECORD_BAR_CLASS: windows::core::PCWSTR = w!("RustPin.RecordBarWindow");
const RECORD_DELAY_POPUP_CLASS: windows::core::PCWSTR = w!("RustPin.RecordDelayPopupWindow");

const TIMER_FRAME: usize = 1;
const TIMER_TICK: usize = 2;
const TIMER_ESC_FALLBACK: usize = 3;
const HOTKEY_ESC_RECORD: i32 = 0x5102;

const DELAY_PRESETS: [u32; 6] = [0, 1, 2, 3, 5, 10];
const FPS_PRESETS: [u32; 4] = [15, 24, 30, 60];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordPhase {
    Idle,
    Countdown(u32),
    Recording,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordBtn {
    TimerDelay,
    Fps,
    RecordToggle,
    PauseToggle,
    Cancel,
}

impl RecordBtn {
    const fn tooltip_parts(self, phase: RecordPhase) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::TimerDelay => ("录制延迟", &[]),
            Self::Fps => ("切换帧率", &[]),
            Self::RecordToggle => match phase {
                RecordPhase::Idle => ("开始录制", &[]),
                RecordPhase::Countdown(_) => ("取消倒计时", &[]),
                RecordPhase::Recording | RecordPhase::Paused => ("停止并保存", &[]),
            },
            Self::PauseToggle => match phase {
                RecordPhase::Paused => ("继续录制", &[]),
                _ => ("暂停录制", &[]),
            },
            Self::Cancel => ("取消", &["Esc"]),
        }
    }
}

#[derive(Clone, Copy)]
struct RecordBtnRect {
    kind: RecordBtn,
    rect: PhysicalRect,
}

struct RecordBarLayout {
    m: ToolbarTheme,
    width: i32,
    grip_rect: PhysicalRect,
    divider_x: i32,
    buttons: [RecordBtnRect; 5],
}

impl RecordBarLayout {
    fn compute(scale: f32) -> Self {
        let m = ToolbarTheme::for_scale(scale);
        let s = m.scale;
        let div_w = m.divider_w;
        let timer_w = (68.0 * s).round() as i32;
        let fps_w = (62.0 * s).round() as i32;
        let by = m.pad_y;

        let mut cx = m.pad_x;
        let grip_rect = PhysicalRect::new(cx, by, m.grip_w as u32, m.btn_size as u32);
        cx += m.grip_w + m.gap;

        let timer_rect = PhysicalRect::new(cx, by, timer_w as u32, m.btn_size as u32);
        cx += timer_w + m.gap;

        let fps_rect = PhysicalRect::new(cx, by, fps_w as u32, m.btn_size as u32);
        cx += fps_w + m.gap;

        let record_rect = PhysicalRect::new(cx, by, m.btn_size as u32, m.btn_size as u32);
        cx += m.btn_size + m.gap;

        let pause_rect = PhysicalRect::new(cx, by, m.btn_size as u32, m.btn_size as u32);
        cx += m.btn_size;

        let divider_x = cx + div_w / 2;
        cx += div_w;

        let cancel_rect = PhysicalRect::new(cx, by, m.btn_size as u32, m.btn_size as u32);
        cx += m.btn_size;

        Self {
            m,
            width: cx + m.pad_x,
            grip_rect,
            divider_x,
            buttons: [
                RecordBtnRect {
                    kind: RecordBtn::TimerDelay,
                    rect: timer_rect,
                },
                RecordBtnRect {
                    kind: RecordBtn::Fps,
                    rect: fps_rect,
                },
                RecordBtnRect {
                    kind: RecordBtn::RecordToggle,
                    rect: record_rect,
                },
                RecordBtnRect {
                    kind: RecordBtn::PauseToggle,
                    rect: pause_rect,
                },
                RecordBtnRect {
                    kind: RecordBtn::Cancel,
                    rect: cancel_rect,
                },
            ],
        }
    }

    fn hit_button(&self, pt: PhysicalPoint) -> Option<RecordBtnRect> {
        self.buttons.iter().copied().find(|b| b.rect.contains(pt))
    }

    fn timer_rect(&self) -> PhysicalRect {
        self.buttons[0].rect
    }
}

struct DelayPopupLayout {
    width: i32,
    height: i32,
    title_rect: PhysicalRect,
    item_rects: [PhysicalRect; 6],
}

impl DelayPopupLayout {
    fn compute(scale: f32) -> Self {
        let pad = (8.0 * scale).round() as i32;
        let width = (104.0 * scale).round() as i32;
        let title_h = (26.0 * scale).round() as i32;
        let row_h = (32.0 * scale).round() as i32;
        let row_gap = (2.0 * scale).round() as i32;
        let inner_w = (width - pad * 2) as u32;

        let title_rect = PhysicalRect::new(pad, pad, inner_w, title_h as u32);
        let mut y = pad + title_h + (2.0 * scale).round() as i32;
        let mut item_rects = [PhysicalRect::default(); 6];
        for r in &mut item_rects {
            *r = PhysicalRect::new(pad, y, inner_w, row_h as u32);
            y += row_h + row_gap;
        }
        Self {
            width,
            height: y - row_gap + pad,
            title_rect,
            item_rects,
        }
    }

    fn hit_item(&self, pt: PhysicalPoint) -> Option<usize> {
        self.item_rects.iter().position(|r| r.contains(pt))
    }
}

struct RecordSessionState {
    rect: PhysicalRect,
    frame: HollowFrameWindow,
    bar_hwnd: HWND,
    popup_hwnd: HWND,
    tooltip: FloatingTooltip,
    esc_guard: GlobalEscGuard,
    layout: RecordBarLayout,
    popup_layout: DelayPopupLayout,
    fonts: FontSet,
    bar_bgra: Vec<u8>,
    popup_bgra: Vec<u8>,
    phase: RecordPhase,
    delay_idx: usize,
    fps_idx: usize,
    elapsed_secs: u32,
    last_frame_at: Option<Instant>,
    recorder: Option<GifRecorder>,
    hovered: Option<RecordBtn>,
    hovering_grip: bool,
    tracking_bar: bool,
    popup_visible: bool,
    popup_hovered: Option<usize>,
    tracking_popup: bool,
}

thread_local! {
    static ACTIVE_RECORD: RefCell<Option<RecordSessionState>> = const { RefCell::new(None) };
}

/// 启动区域录屏（GIF 动图）悬浮框与自绘白底圆角工具栏
pub fn spawn_record_session(rect: PhysicalRect) -> Result<(), PlatformError> {
    close_active_record();

    let frame = HollowFrameWindow::new(rect, ACCENT)?;
    let scale = window_scale_factor(frame.hwnd());
    let layout = RecordBarLayout::compute(scale);
    let popup_layout = DelayPopupLayout::compute(scale);
    let (bar_x, bar_y) = compute_floating_bar_pos(rect, layout.width, layout.m.bar_h, scale);

    let hinstance = unsafe { GetModuleHandleW(None)? };
    let bar_wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(bar_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: RECORD_BAR_CLASS,
        ..Default::default()
    };
    let popup_wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(delay_popup_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: RECORD_DELAY_POPUP_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&bar_wc);
        RegisterClassW(&popup_wc);
    }

    let bar_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            RECORD_BAR_CLASS,
            w!("RustPin 区域录屏"),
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

    let popup_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            RECORD_DELAY_POPUP_CLASS,
            w!(""),
            WS_POPUP,
            bar_x,
            (bar_y - popup_layout.height - 8).max(8),
            popup_layout.width,
            popup_layout.height,
            None,
            None,
            hinstance,
            None,
        )?
    };
    apply_rounded_window_region(
        popup_hwnd,
        popup_layout.width,
        popup_layout.height,
        layout.m.bar_radius.round() as i32,
    );

    let esc_guard = GlobalEscGuard::register(bar_hwnd, HOTKEY_ESC_RECORD);
    if !esc_guard.is_hotkey_registered() {
        unsafe {
            SetTimer(bar_hwnd, TIMER_ESC_FALLBACK, 80, None);
        }
    }

    let tooltip = FloatingTooltip::new(scale)?;
    let bar_bgra = vec![0u8; (layout.width as usize) * (layout.m.bar_h as usize) * 4];
    let popup_bgra = vec![0u8; (popup_layout.width as usize) * (popup_layout.height as usize) * 4];
    let fonts = FontSet::new(scale);

    ACTIVE_RECORD.with(|slot| {
        *slot.borrow_mut() = Some(RecordSessionState {
            rect,
            frame,
            bar_hwnd,
            popup_hwnd,
            tooltip,
            esc_guard,
            layout,
            popup_layout,
            fonts,
            bar_bgra,
            popup_bgra,
            phase: RecordPhase::Idle,
            delay_idx: 0,
            fps_idx: 0,
            elapsed_secs: 0,
            last_frame_at: None,
            recorder: None,
            hovered: None,
            hovering_grip: false,
            tracking_bar: false,
            popup_visible: false,
            popup_hovered: None,
            tracking_popup: false,
        });
    });

    unsafe {
        let _ = InvalidateRect(bar_hwnd, None, false);
    }

    info!(
        width = rect.width,
        height = rect.height,
        "opened screen recorder overlay"
    );
    Ok(())
}

fn close_active_record() {
    let old = ACTIVE_RECORD.with(|slot| slot.borrow_mut().take());
    if let Some(state) = old {
        unsafe {
            let _ = KillTimer(state.bar_hwnd, TIMER_FRAME);
            let _ = KillTimer(state.bar_hwnd, TIMER_TICK);
            let _ = KillTimer(state.bar_hwnd, TIMER_ESC_FALLBACK);
            let _ = DestroyWindow(state.popup_hwnd);
            let _ = DestroyWindow(state.bar_hwnd);
        }
    }
}

fn reposition_delay_popup(state: &RecordSessionState) {
    let mut bar_rc = RECT::default();
    unsafe {
        if GetWindowRect(state.bar_hwnd, &mut bar_rc).is_err() {
            return;
        }
    }
    let timer = state.layout.timer_rect();
    let anchor_cx = bar_rc.left + timer.x + timer.width as i32 / 2;
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let gap = (8.0 * state.layout.m.scale).round() as i32;

    let px = (anchor_cx - state.popup_layout.width / 2)
        .clamp(8, (screen_w - state.popup_layout.width - 8).max(8));
    let py = if bar_rc.top - gap - state.popup_layout.height >= 8 {
        bar_rc.top - gap - state.popup_layout.height
    } else {
        (bar_rc.bottom + gap).min((screen_h - state.popup_layout.height - 8).max(8))
    };

    unsafe {
        let _ = SetWindowPos(
            state.popup_hwnd,
            HWND_TOPMOST,
            px,
            py,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

fn set_delay_popup_visible(state: &mut RecordSessionState, visible: bool) {
    if state.popup_visible == visible {
        return;
    }
    state.popup_visible = visible;
    state.popup_hovered = None;
    if visible {
        state.tooltip.hide();
        reposition_delay_popup(state);
        unsafe {
            let _ = ShowWindow(state.popup_hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(state.popup_hwnd, None, false);
        }
    } else {
        unsafe {
            let _ = ShowWindow(state.popup_hwnd, SW_HIDE);
        }
    }
    unsafe {
        let _ = InvalidateRect(state.bar_hwnd, None, false);
    }
}

fn default_gif_path() -> PathBuf {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let filename = format!("RustPin_{secs}.gif");
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let pics = PathBuf::from(&profile).join("Pictures");
        if pics.is_dir() {
            return pics.join(filename);
        }
        return PathBuf::from(profile).join(filename);
    }
    PathBuf::from(filename)
}

fn begin_recording_now(state: &mut RecordSessionState) {
    set_delay_popup_visible(state, false);
    let fps = FPS_PRESETS[state.fps_idx];
    let config = RecordConfig {
        fps,
        delay_secs: DELAY_PRESETS[state.delay_idx],
        max_frames: (fps as usize) * 60,
    };
    state.recorder = Some(GifRecorder::new(
        state.rect.width,
        state.rect.height,
        config,
    ));
    state.phase = RecordPhase::Recording;
    state.elapsed_secs = 0;
    state.last_frame_at = Some(Instant::now());
    state.frame.set_color(DANGER);
    unsafe {
        let interval_ms = (1000 / fps).max(16);
        SetTimer(state.bar_hwnd, TIMER_FRAME, interval_ms, None);
        SetTimer(state.bar_hwnd, TIMER_TICK, 1000, None);
        let _ = InvalidateRect(state.bar_hwnd, None, false);
    }
}

fn render_record_bar(state: &mut RecordSessionState, hdc: HDC) {
    let m = state.layout.m;
    let w = state.layout.width;
    let h = m.bar_h;
    let s = m.scale;

    let mut texts = Vec::with_capacity(4);
    {
        let mut surface = Surface::new(w as usize, h as usize, &mut state.bar_bgra);
        draw_toolbar_shell(&mut surface, w, h, state.layout.grip_rect, m);
        draw_toolbar_divider(&mut surface, state.layout.divider_x, h, s);

        for btn in state.layout.buttons {
            let hovered = state.hovered == Some(btn.kind);
            let is = m.icon_scale;
            let iw = (1.7 * is).max(1.4);
            let bcx = btn.rect.x as f32 + btn.rect.width as f32 * 0.5;
            let bcy = btn.rect.y as f32 + btn.rect.height as f32 * 0.5;

            match btn.kind {
                RecordBtn::TimerDelay => {
                    draw_toolbar_button_bg(
                        &mut surface,
                        btn.rect,
                        state.popup_visible,
                        hovered,
                        state.phase != RecordPhase::Idle,
                        m,
                    );
                    let label = match state.phase {
                        RecordPhase::Countdown(sec) => format!("-{sec}s"),
                        RecordPhase::Idle if DELAY_PRESETS[state.delay_idx] > 0 => {
                            format!("-{}s", DELAY_PRESETS[state.delay_idx])
                        }
                        _ => format!(
                            "{:02}:{:02}",
                            state.elapsed_secs / 60,
                            state.elapsed_secs % 60
                        ),
                    };
                    let color = if matches!(state.phase, RecordPhase::Countdown(_)) {
                        DANGER
                    } else if state.popup_visible {
                        ACCENT
                    } else {
                        TOOLBAR_ICON
                    };
                    texts.push(TextRun {
                        x: btn.rect.x,
                        y: btn.rect.y,
                        width: btn.rect.width as i32,
                        height: btn.rect.height as i32,
                        text: label,
                        style: TextStyle::UiValue,
                        align: TextAlign::Center,
                        color,
                    });
                }
                RecordBtn::Fps => {
                    draw_toolbar_button_bg(
                        &mut surface,
                        btn.rect,
                        false,
                        hovered,
                        state.phase != RecordPhase::Idle,
                        m,
                    );
                    let fps = FPS_PRESETS[state.fps_idx];
                    texts.push(TextRun {
                        x: btn.rect.x,
                        y: btn.rect.y,
                        width: btn.rect.width as i32,
                        height: btn.rect.height as i32,
                        text: format!("{fps}FPS"),
                        style: TextStyle::UiValue,
                        align: TextAlign::Center,
                        color: if state.phase == RecordPhase::Idle {
                            TOOLBAR_ICON
                        } else {
                            TEXT_HINT
                        },
                    });
                }
                RecordBtn::RecordToggle => {
                    let is_active =
                        matches!(state.phase, RecordPhase::Recording | RecordPhase::Paused);
                    if is_active {
                        surface.fill_rounded_rect(btn.rect, m.btn_radius, DANGER_SOFT);
                    } else {
                        draw_toolbar_button_bg(&mut surface, btn.rect, false, hovered, false, m);
                    }

                    if is_active {
                        let sq = (9.6 * is).round() as u32;
                        let r = PhysicalRect::new(
                            (bcx - sq as f32 * 0.5).round() as i32,
                            (bcy - sq as f32 * 0.5).round() as i32,
                            sq,
                            sq,
                        );
                        surface.fill_rounded_rect(r, 2.2 * is, DANGER);
                    } else {
                        surface.stroke_circle(bcx, bcy, 7.2 * is, iw, DANGER);
                        surface.fill_circle(bcx, bcy, 2.6 * is, DANGER);
                    }
                }
                RecordBtn::PauseToggle => {
                    let enabled =
                        matches!(state.phase, RecordPhase::Recording | RecordPhase::Paused);
                    let paused = state.phase == RecordPhase::Paused;
                    draw_toolbar_button_bg(&mut surface, btn.rect, paused, hovered, !enabled, m);
                    let icon_color = toolbar_icon_color(paused, !enabled);

                    let box_r = PhysicalRect::new(
                        (bcx - 6.6 * is).round() as i32,
                        (bcy - 6.6 * is).round() as i32,
                        (13.2 * is).round() as u32,
                        (13.2 * is).round() as u32,
                    );
                    surface.stroke_rounded_rect(box_r, 2.8 * is, iw, icon_color);
                    if paused {
                        surface.draw_line_aa(
                            bcx - 2.0 * is,
                            bcy - 3.2 * is,
                            bcx - 2.0 * is,
                            bcy + 3.2 * is,
                            iw,
                            icon_color,
                        );
                        surface.draw_line_aa(
                            bcx - 2.0 * is,
                            bcy - 3.2 * is,
                            bcx + 3.4 * is,
                            bcy,
                            iw,
                            icon_color,
                        );
                        surface.draw_line_aa(
                            bcx - 2.0 * is,
                            bcy + 3.2 * is,
                            bcx + 3.4 * is,
                            bcy,
                            iw,
                            icon_color,
                        );
                    } else {
                        surface.draw_line_aa(
                            bcx - 2.1 * is,
                            bcy - 3.1 * is,
                            bcx - 2.1 * is,
                            bcy + 3.1 * is,
                            iw,
                            icon_color,
                        );
                        surface.draw_line_aa(
                            bcx + 2.1 * is,
                            bcy - 3.1 * is,
                            bcx + 2.1 * is,
                            bcy + 3.1 * is,
                            iw,
                            icon_color,
                        );
                    }
                }
                RecordBtn::Cancel => {
                    draw_toolbar_button_bg(&mut surface, btn.rect, false, hovered, false, m);
                    draw_toolbar_icon(
                        &mut surface,
                        ToolbarAction::Cancel,
                        bcx,
                        bcy,
                        is,
                        TOOLBAR_ICON,
                    );
                }
            }
        }
    }

    blit_surface_with_texts(hdc, w, h, &state.bar_bgra, &state.fonts, &texts);
}

fn render_delay_popup(state: &mut RecordSessionState, hdc: HDC) {
    let m = state.layout.m;
    let w = state.popup_layout.width;
    let h = state.popup_layout.height;

    let mut texts = Vec::with_capacity(7);
    {
        let mut surface = Surface::new(w as usize, h as usize, &mut state.popup_bgra);
        let full = PhysicalRect::new(0, 0, w as u32, h as u32);
        surface.fill_rect(0, 0, w, h, WHITE);
        surface.fill_rounded_rect(full, m.bar_radius, TOOLBAR_BG);
        surface.stroke_rounded_rect(full, m.bar_radius, m.border_width, TOOLBAR_BORDER);

        let tr = state.popup_layout.title_rect;
        texts.push(TextRun {
            x: tr.x,
            y: tr.y,
            width: tr.width as i32,
            height: tr.height as i32,
            text: "录制延迟".into(),
            style: TextStyle::UiSemibold,
            align: TextAlign::Center,
            color: TEXT_HINT,
        });

        for (i, &delay) in DELAY_PRESETS.iter().enumerate() {
            let r = state.popup_layout.item_rects[i];
            let selected = state.delay_idx == i;
            let hovered = state.popup_hovered == Some(i);

            if selected {
                surface.fill_rounded_rect(r, m.btn_radius, ACCENT);
            } else if hovered {
                surface.fill_rounded_rect(r, m.btn_radius, TOOLBAR_HOVER);
            }

            let label = if delay == 0 {
                "无延迟".to_string()
            } else {
                format!("-{delay}s")
            };
            texts.push(TextRun {
                x: r.x,
                y: r.y,
                width: r.width as i32,
                height: r.height as i32,
                text: label,
                style: TextStyle::UiSemibold,
                align: TextAlign::Center,
                color: if selected { WHITE } else { TOOLBAR_ICON },
            });
        }
    }

    blit_surface_with_texts(hdc, w, h, &state.popup_bgra, &state.fonts, &texts);
}

unsafe extern "system" fn delay_popup_wnd_proc(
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
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    render_delay_popup(state, hdc);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = mouse_point(lparam);
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !state.tracking_popup {
                        track_mouse_leave(hwnd);
                        state.tracking_popup = true;
                    }
                    let next = state.popup_layout.hit_item(pt);
                    if next != state.popup_hovered {
                        state.popup_hovered = next;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.tracking_popup = false;
                    if state.popup_hovered.take().is_some() {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let over = ACTIVE_RECORD.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .is_some_and(|s| s.popup_hovered.is_some())
            });
            if apply_cursor(if over {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            }) {
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            let pt = mouse_point(lparam);
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if let Some(idx) = state.popup_layout.hit_item(pt) {
                        state.delay_idx = idx;
                        set_delay_popup_visible(state, false);
                    }
                }
            });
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
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    render_record_bar(state, hdc);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOVE => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.tooltip.hide();
                    if state.popup_visible {
                        reposition_delay_popup(state);
                    }
                }
            });
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 == HOTKEY_ESC_RECORD as usize => {
            close_active_record();
            LRESULT(0)
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => {
            close_active_record();
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = mouse_point(lparam);
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !state.tracking_bar {
                        track_mouse_leave(hwnd);
                        state.tracking_bar = true;
                    }
                    let hit = state.layout.hit_button(pt);
                    let next = hit.map(|b| b.kind);
                    state.hovering_grip = state.layout.grip_rect.contains(pt);
                    if next != state.hovered {
                        state.hovered = next;
                        if let Some(btn) = hit {
                            if state.popup_visible && btn.kind == RecordBtn::TimerDelay {
                                state.tooltip.hide();
                            } else {
                                let (label, keys) = btn.kind.tooltip_parts(state.phase);
                                state.tooltip.show_for_button(hwnd, btn.rect, label, keys);
                            }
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
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.tracking_bar = false;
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
            let kind = ACTIVE_RECORD.with(|slot| {
                slot.borrow().as_ref().map(|s| {
                    let clickable = match s.hovered {
                        Some(RecordBtn::TimerDelay | RecordBtn::Fps) => {
                            s.phase == RecordPhase::Idle
                        }
                        Some(RecordBtn::PauseToggle) => {
                            matches!(s.phase, RecordPhase::Recording | RecordPhase::Paused)
                        }
                        Some(RecordBtn::RecordToggle | RecordBtn::Cancel) => true,
                        None => false,
                    };
                    if clickable {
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
            let clicked = ACTIVE_RECORD.with(|slot| {
                let state = slot.borrow();
                let s = state.as_ref()?;
                if s.layout.grip_rect.contains(pt) {
                    return Some(Err(()));
                }
                s.layout.hit_button(pt).map(|b| Ok(b.kind))
            });

            match clicked {
                Some(Err(())) => {
                    ACTIVE_RECORD.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            state.tooltip.hide();
                        }
                    });
                    begin_window_drag(hwnd);
                }
                Some(Ok(RecordBtn::TimerDelay)) => {
                    ACTIVE_RECORD.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            if state.phase == RecordPhase::Idle {
                                let next = !state.popup_visible;
                                set_delay_popup_visible(state, next);
                            }
                        }
                    });
                }
                Some(Ok(RecordBtn::Fps)) => {
                    ACTIVE_RECORD.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            if state.phase == RecordPhase::Idle {
                                state.fps_idx = (state.fps_idx + 1) % FPS_PRESETS.len();
                                let _ = InvalidateRect(state.bar_hwnd, None, false);
                            }
                        }
                    });
                }
                Some(Ok(RecordBtn::RecordToggle)) => {
                    let mut finished_recorder: Option<GifRecorder> = None;
                    ACTIVE_RECORD.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            set_delay_popup_visible(state, false);
                            match state.phase {
                                RecordPhase::Idle => {
                                    let delay = DELAY_PRESETS[state.delay_idx];
                                    if delay == 0 {
                                        begin_recording_now(state);
                                    } else {
                                        state.phase = RecordPhase::Countdown(delay);
                                        SetTimer(state.bar_hwnd, TIMER_TICK, 1000, None);
                                        let _ = InvalidateRect(state.bar_hwnd, None, false);
                                    }
                                }
                                RecordPhase::Countdown(_) => {
                                    let _ = KillTimer(state.bar_hwnd, TIMER_TICK);
                                    state.phase = RecordPhase::Idle;
                                    let _ = InvalidateRect(state.bar_hwnd, None, false);
                                }
                                RecordPhase::Recording | RecordPhase::Paused => {
                                    finished_recorder = state.recorder.take();
                                }
                            }
                        }
                    });

                    if let Some(rec) = finished_recorder {
                        close_active_record();
                        if rec.frame_count() > 0 {
                            let path = default_gif_path();
                            match rec.save_gif(&path) {
                                Ok(()) => {
                                    info!(?path, frames = rec.frame_count(), "saved GIF recording");
                                    let msg = format!(
                                        "录屏 GIF 已保存（共 {} 帧）：\n{}",
                                        rec.frame_count(),
                                        path.display()
                                    );
                                    MessageBoxW(
                                        None,
                                        &HSTRING::from(msg),
                                        w!("RustPin 录屏完成"),
                                        MB_OK | MB_ICONINFORMATION,
                                    );
                                }
                                Err(err) => error!("failed to save GIF: {err}"),
                            }
                        }
                    }
                }
                Some(Ok(RecordBtn::PauseToggle)) => {
                    ACTIVE_RECORD.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            match state.phase {
                                RecordPhase::Recording => {
                                    state.phase = RecordPhase::Paused;
                                    state.frame.set_color(ACCENT);
                                    let _ = InvalidateRect(state.bar_hwnd, None, false);
                                }
                                RecordPhase::Paused => {
                                    state.phase = RecordPhase::Recording;
                                    state.last_frame_at = Some(Instant::now());
                                    state.frame.set_color(DANGER);
                                    let _ = InvalidateRect(state.bar_hwnd, None, false);
                                }
                                _ => {}
                            }
                        }
                    });
                }
                Some(Ok(RecordBtn::Cancel)) => close_active_record(),
                None => {}
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let timer_id = wparam.0;
            let mut should_close = false;
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if timer_id == TIMER_ESC_FALLBACK {
                        if state.esc_guard.poll_fallback_pressed() {
                            should_close = true;
                        }
                    } else if timer_id == TIMER_FRAME && state.phase == RecordPhase::Recording {
                        if let Ok(frame) = capture_gdi(state.rect) {
                            let now = Instant::now();
                            let delay_ms = state
                                .last_frame_at
                                .map(|t| now.duration_since(t).as_millis() as u32)
                                .unwrap_or(1000 / FPS_PRESETS[state.fps_idx]);
                            state.last_frame_at = Some(now);
                            if let Some(rec) = state.recorder.as_mut() {
                                rec.push_frame(&frame, delay_ms);
                            }
                        }
                    } else if timer_id == TIMER_TICK {
                        match state.phase {
                            RecordPhase::Countdown(sec) if sec > 1 => {
                                state.phase = RecordPhase::Countdown(sec - 1);
                                let _ = InvalidateRect(state.bar_hwnd, None, false);
                            }
                            RecordPhase::Countdown(_) => {
                                let _ = KillTimer(state.bar_hwnd, TIMER_TICK);
                                begin_recording_now(state);
                            }
                            RecordPhase::Recording => {
                                state.elapsed_secs += 1;
                                let _ = InvalidateRect(state.bar_hwnd, None, false);
                            }
                            _ => {}
                        }
                    }
                }
            });
            if should_close {
                close_active_record();
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
