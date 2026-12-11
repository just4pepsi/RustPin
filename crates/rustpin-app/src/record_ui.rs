use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rustpin_capture::gdi::capture_gdi;
use rustpin_core::{PhysicalPoint, PhysicalRect};
use rustpin_platform::PlatformError;
use rustpin_recorder::{GifRecorder, RecordConfig};
use tracing::{error, info};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, HDC, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, KillTimer, MessageBoxW, RegisterClassW,
    SetTimer, ShowWindow, CS_HREDRAW, CS_VREDRAW, MB_ICONINFORMATION, MB_OK, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_DESTROY, WM_ERASEBKGND, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_MOVE, WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::floating_ui::{
    apply_cursor, apply_rounded_window_region, begin_window_drag, blit_surface_with_texts,
    compute_floating_bar_pos, compute_popover_placement, draw_toolbar_button_bg,
    draw_toolbar_divider, draw_toolbar_shell, mouse_point, render_popover_menu_layered,
    toolbar_icon_color, track_mouse_leave, window_scale_factor, CursorKind, FloatingTooltip,
    GlobalEscGuard, HollowFrameWindow, PopoverMenuSpec, PopoverPlacement, WM_MOUSELEAVE,
};
use crate::render::{draw_toolbar_icon, Surface};
use crate::session::ToolbarAction;
use crate::text::{FontSet, TextAlign, TextRun, TextStyle};
use crate::theme::{ToolbarTheme, ACCENT, DANGER, DANGER_SOFT, TEXT_HINT, TOOLBAR_ICON};

const RECORD_BAR_CLASS: windows::core::PCWSTR = w!("RustPin.RecordBarWindow");
const RECORD_POPUP_CLASS: windows::core::PCWSTR = w!("RustPin.RecordMenuPopupWindow");

const TIMER_FRAME: usize = 1;
const TIMER_TICK: usize = 2;
const TIMER_ESC_FALLBACK: usize = 3;
const HOTKEY_ESC_RECORD: i32 = 0x5102;

const DELAY_PRESETS: [u32; 6] = [0, 1, 2, 3, 5, 10];
const DELAY_LABELS: [&str; 6] = ["无延迟", "-1s", "-2s", "-3s", "-5s", "-10s"];
const FPS_PRESETS: [u32; 4] = [15, 24, 30, 60];
const FPS_LABELS: [&str; 4] = ["15FPS", "24FPS", "30FPS", "60FPS"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordPopupKind {
    Delay,
    Fps,
}

impl RecordPopupKind {
    const fn title(self) -> &'static str {
        match self {
            Self::Delay => "录制延迟",
            Self::Fps => "录制帧率",
        }
    }

    const fn items(self) -> &'static [&'static str] {
        match self {
            Self::Delay => &DELAY_LABELS,
            Self::Fps => &FPS_LABELS,
        }
    }

    const fn trigger_button(self) -> RecordBtn {
        match self {
            Self::Delay => RecordBtn::TimerDelay,
            Self::Fps => RecordBtn::Fps,
        }
    }
}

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

    fn button_rect(&self, kind: RecordBtn) -> PhysicalRect {
        self.buttons
            .iter()
            .find(|b| b.kind == kind)
            .map(|b| b.rect)
            .unwrap_or_default()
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
    fonts: FontSet,
    bar_bgra: Vec<u8>,
    phase: RecordPhase,
    delay_idx: usize,
    fps_idx: usize,
    elapsed_secs: u32,
    last_frame_at: Option<Instant>,
    recorder: Option<GifRecorder>,
    hovered: Option<RecordBtn>,
    hovering_grip: bool,
    tracking_bar: bool,
    active_popup: Option<RecordPopupKind>,
    popup_placement: Option<PopoverPlacement>,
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
        lpfnWndProc: Some(record_popup_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: RECORD_POPUP_CLASS,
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
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            RECORD_POPUP_CLASS,
            w!(""),
            WS_POPUP,
            bar_x,
            bar_y,
            1,
            1,
            None,
            None,
            hinstance,
            None,
        )?
    };

    let esc_guard = GlobalEscGuard::register(bar_hwnd, HOTKEY_ESC_RECORD);
    if !esc_guard.is_hotkey_registered() {
        unsafe {
            SetTimer(bar_hwnd, TIMER_ESC_FALLBACK, 80, None);
        }
    }

    let tooltip = FloatingTooltip::new(scale)?;
    let bar_bgra = vec![0u8; (layout.width as usize) * (layout.m.bar_h as usize) * 4];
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
            fonts,
            bar_bgra,
            phase: RecordPhase::Idle,
            delay_idx: 0,
            fps_idx: 0,
            elapsed_secs: 0,
            last_frame_at: None,
            recorder: None,
            hovered: None,
            hovering_grip: false,
            tracking_bar: false,
            active_popup: None,
            popup_placement: None,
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

fn render_active_popup(state: &RecordSessionState) {
    let (Some(kind), Some(placement)) = (state.active_popup, state.popup_placement.as_ref()) else {
        return;
    };
    let selected = match kind {
        RecordPopupKind::Delay => state.delay_idx,
        RecordPopupKind::Fps => state.fps_idx,
    };
    let spec = PopoverMenuSpec {
        title: kind.title(),
        items: kind.items(),
        selected,
        hovered: state.popup_hovered,
    };
    render_popover_menu_layered(
        state.popup_hwnd,
        placement,
        &spec,
        &state.fonts,
        state.layout.m.scale,
    );
}

fn update_active_popup_placement(state: &mut RecordSessionState) -> bool {
    let Some(kind) = state.active_popup else {
        state.popup_placement = None;
        return false;
    };
    let scale = state.layout.m.scale;
    let card_w = (108.0 * scale).round() as i32;
    let anchor = state.layout.button_rect(kind.trigger_button());
    state.popup_placement =
        compute_popover_placement(state.bar_hwnd, anchor, card_w, kind.items().len(), scale);
    state.popup_placement.is_some()
}

fn set_active_popup(state: &mut RecordSessionState, next: Option<RecordPopupKind>) {
    if state.active_popup == next {
        return;
    }
    state.active_popup = next;
    state.popup_hovered = None;
    if next.is_some() {
        state.tooltip.hide();
        if update_active_popup_placement(state) {
            render_active_popup(state);
            unsafe {
                let _ = ShowWindow(state.popup_hwnd, SW_SHOWNOACTIVATE);
            }
        }
    } else {
        state.popup_placement = None;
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
    set_active_popup(state, None);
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
                    let popup_open = state.active_popup == Some(RecordPopupKind::Delay);
                    draw_toolbar_button_bg(
                        &mut surface,
                        btn.rect,
                        popup_open,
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
                    } else if popup_open {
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
                    let popup_open = state.active_popup == Some(RecordPopupKind::Fps);
                    draw_toolbar_button_bg(
                        &mut surface,
                        btn.rect,
                        popup_open,
                        hovered,
                        state.phase != RecordPhase::Idle,
                        m,
                    );
                    let fps = FPS_PRESETS[state.fps_idx];
                    let color = if state.phase != RecordPhase::Idle {
                        TEXT_HINT
                    } else if popup_open {
                        ACCENT
                    } else {
                        TOOLBAR_ICON
                    };
                    texts.push(TextRun {
                        x: btn.rect.x,
                        y: btn.rect.y,
                        width: btn.rect.width as i32,
                        height: btn.rect.height as i32,
                        text: format!("{fps}FPS"),
                        style: TextStyle::UiValue,
                        align: TextAlign::Center,
                        color,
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

unsafe extern "system" fn record_popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            let pt = mouse_point(lparam);
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !state.tracking_popup {
                        track_mouse_leave(hwnd);
                        state.tracking_popup = true;
                    }
                    let next = state.popup_placement.as_ref().and_then(|p| p.hit_item(pt));
                    if next != state.popup_hovered {
                        state.popup_hovered = next;
                        render_active_popup(state);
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
                        render_active_popup(state);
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
                    let hit = state.popup_placement.as_ref().and_then(|p| p.hit_item(pt));
                    if let (Some(kind), Some(idx)) = (state.active_popup, hit) {
                        match kind {
                            RecordPopupKind::Delay => state.delay_idx = idx,
                            RecordPopupKind::Fps => state.fps_idx = idx,
                        }
                        set_active_popup(state, None);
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
                    if state.active_popup.is_some() && update_active_popup_placement(state) {
                        render_active_popup(state);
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
                            let popup_matches = state
                                .active_popup
                                .is_some_and(|k| k.trigger_button() == btn.kind);
                            if popup_matches {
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
                            set_active_popup(state, None);
                        }
                    });
                    begin_window_drag(hwnd);
                }
                Some(Ok(RecordBtn::TimerDelay)) => {
                    ACTIVE_RECORD.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            if state.phase == RecordPhase::Idle {
                                let next = if state.active_popup == Some(RecordPopupKind::Delay) {
                                    None
                                } else {
                                    Some(RecordPopupKind::Delay)
                                };
                                set_active_popup(state, next);
                            }
                        }
                    });
                }
                Some(Ok(RecordBtn::Fps)) => {
                    ACTIVE_RECORD.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            if state.phase == RecordPhase::Idle {
                                let next = if state.active_popup == Some(RecordPopupKind::Fps) {
                                    None
                                } else {
                                    Some(RecordPopupKind::Fps)
                                };
                                set_active_popup(state, next);
                            }
                        }
                    });
                }
                Some(Ok(RecordBtn::RecordToggle)) => {
                    let mut finished_recorder: Option<GifRecorder> = None;
                    ACTIVE_RECORD.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            set_active_popup(state, None);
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
