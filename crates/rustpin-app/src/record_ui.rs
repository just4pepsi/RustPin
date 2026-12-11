use std::cell::RefCell;
use std::mem::size_of;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustpin_capture::gdi::capture_gdi;
use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect, Rgba};
use rustpin_platform::PlatformError;
use rustpin_recorder::{AudioSource, GifRecorder, Mp4Recorder, RecordConfig, RecordFormat};
use tracing::{error, info};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EndPaint,
    InvalidateRect, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC,
    PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_LBUTTON, VK_MENU, VK_RBUTTON, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, KillTimer, MessageBoxW,
    RegisterClassW, SetTimer, ShowWindow, CS_HREDRAW, CS_VREDRAW, MB_ICONINFORMATION, MB_OK,
    SW_HIDE, SW_SHOWNOACTIVATE, WM_DESTROY, WM_ERASEBKGND, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDOWN,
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
use crate::theme::{ToolbarTheme, ACCENT, DANGER, DANGER_SOFT, TEXT_HINT, TOOLBAR_ICON, WHITE};

const RECORD_BAR_CLASS: windows::core::PCWSTR = w!("RustPin.RecordBarWindow");
const RECORD_POPUP_CLASS: windows::core::PCWSTR = w!("RustPin.RecordMenuPopupWindow");

const TIMER_FRAME: usize = 1;
const TIMER_TICK: usize = 2;
const TIMER_ESC_FALLBACK: usize = 3;
const HOTKEY_ESC_RECORD: i32 = 0x5102;

const DELAY_PRESETS: [u32; 6] = [0, 1, 2, 3, 5, 10];
const DELAY_LABELS: [&str; 6] = ["无延迟", "-1s", "-2s", "-3s", "-5s", "-10s"];
const FORMAT_LABELS: [&str; 2] = ["MP4 (H.264)", "GIF 动图"];
const FPS_PRESETS: [u32; 4] = [15, 24, 30, 60];
const FPS_LABELS: [&str; 4] = ["15FPS", "24FPS", "30FPS", "60FPS"];
const AUDIO_LABELS: [&str; 4] = ["不录制声音", "系统声音", "麦克风", "系统 + 麦克风"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordPopupKind {
    Delay,
    Format,
    Fps,
    Audio,
}

impl RecordPopupKind {
    const fn title(self) -> &'static str {
        match self {
            Self::Delay => "录制延迟",
            Self::Format => "导出格式",
            Self::Fps => "录制帧率",
            Self::Audio => "声音采集",
        }
    }

    const fn items(self) -> &'static [&'static str] {
        match self {
            Self::Delay => &DELAY_LABELS,
            Self::Format => &FORMAT_LABELS,
            Self::Fps => &FPS_LABELS,
            Self::Audio => &AUDIO_LABELS,
        }
    }

    const fn card_width_base(self) -> f32 {
        match self {
            Self::Delay | Self::Fps => 108.0,
            Self::Format => 126.0,
            Self::Audio => 136.0,
        }
    }

    const fn trigger_button(self) -> RecordBtn {
        match self {
            Self::Delay => RecordBtn::TimerDelay,
            Self::Format => RecordBtn::Format,
            Self::Fps => RecordBtn::Fps,
            Self::Audio => RecordBtn::Audio,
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
    Format,
    Fps,
    Audio,
    KeyMouseHud,
    RecordToggle,
    PauseToggle,
    Cancel,
}

impl RecordBtn {
    fn tooltip_parts(
        self,
        phase: RecordPhase,
        format: RecordFormat,
        audio: AudioSource,
        show_input_hud: bool,
    ) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::TimerDelay => ("录制延迟", &[]),
            Self::Format => ("导出格式 (MP4 / GIF)", &[]),
            Self::Fps => ("切换帧率", &[]),
            Self::Audio => {
                if format == RecordFormat::Gif {
                    ("声音仅支持 MP4 格式", &[])
                } else {
                    (audio.label(), &[])
                }
            }
            Self::KeyMouseHud => {
                if show_input_hud {
                    ("键鼠提示：已开启", &[])
                } else {
                    ("键鼠提示：已关闭", &[])
                }
            }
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
    buttons: [RecordBtnRect; 8],
}

impl RecordBarLayout {
    fn compute(scale: f32) -> Self {
        let m = ToolbarTheme::for_scale(scale);
        let s = m.scale;
        let div_w = m.divider_w;
        let timer_w = (68.0 * s).round() as i32;
        let fmt_w = (52.0 * s).round() as i32;
        let fps_w = (62.0 * s).round() as i32;
        let by = m.pad_y;

        let mut cx = m.pad_x;
        let grip_rect = PhysicalRect::new(cx, by, m.grip_w as u32, m.btn_size as u32);
        cx += m.grip_w + m.gap;

        let timer_rect = PhysicalRect::new(cx, by, timer_w as u32, m.btn_size as u32);
        cx += timer_w + m.gap;

        let fmt_rect = PhysicalRect::new(cx, by, fmt_w as u32, m.btn_size as u32);
        cx += fmt_w + m.gap;

        let fps_rect = PhysicalRect::new(cx, by, fps_w as u32, m.btn_size as u32);
        cx += fps_w + m.gap;

        let audio_rect = PhysicalRect::new(cx, by, m.btn_size as u32, m.btn_size as u32);
        cx += m.btn_size + m.gap;

        let hud_rect = PhysicalRect::new(cx, by, m.btn_size as u32, m.btn_size as u32);
        cx += m.btn_size + m.gap;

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
                    kind: RecordBtn::Format,
                    rect: fmt_rect,
                },
                RecordBtnRect {
                    kind: RecordBtn::Fps,
                    rect: fps_rect,
                },
                RecordBtnRect {
                    kind: RecordBtn::Audio,
                    rect: audio_rect,
                },
                RecordBtnRect {
                    kind: RecordBtn::KeyMouseHud,
                    rect: hud_rect,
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

enum ActiveRecorder {
    Mp4 {
        recorder: Mp4Recorder,
        path: PathBuf,
    },
    Gif(GifRecorder),
}

impl ActiveRecorder {
    fn frame_count(&self) -> usize {
        match self {
            Self::Mp4 { recorder, .. } => recorder.frame_count(),
            Self::Gif(g) => g.frame_count(),
        }
    }

    fn set_paused(&self, paused: bool) {
        if let Self::Mp4 { recorder, .. } = self {
            recorder.set_paused(paused);
        }
    }

    fn push_frame(&mut self, frame: &CapturedFrame, delay_ms: u32) {
        match self {
            Self::Mp4 { recorder, .. } => {
                if let Err(err) = recorder.push_frame(frame, delay_ms) {
                    error!("MP4 push_frame error: {err}");
                }
            }
            Self::Gif(g) => {
                g.push_frame(frame, delay_ms);
            }
        }
    }
}

struct ClickRipple {
    x: f32,
    y: f32,
    is_right: bool,
    created: Instant,
}

struct InputHudTracker {
    prev_lbtn: bool,
    prev_rbtn: bool,
    prev_keys: [bool; 256],
    ripples: Vec<ClickRipple>,
    last_key: Option<(String, Instant)>,
}

impl Default for InputHudTracker {
    fn default() -> Self {
        Self {
            prev_lbtn: false,
            prev_rbtn: false,
            prev_keys: [false; 256],
            ripples: Vec::new(),
            last_key: None,
        }
    }
}

impl InputHudTracker {
    fn reset(&mut self) {
        self.prev_lbtn = false;
        self.prev_rbtn = false;
        self.prev_keys = [false; 256];
        self.ripples.clear();
        self.last_key = None;
    }

    fn sample_and_draw(
        &mut self,
        rect: PhysicalRect,
        frame: &mut CapturedFrame,
        fonts: &FontSet,
        scale: f32,
    ) {
        let now = Instant::now();
        unsafe {
            let lbtn = GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0;
            let rbtn = GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0;
            if (lbtn && !self.prev_lbtn) || (rbtn && !self.prev_rbtn) {
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_ok() {
                    let gp = PhysicalPoint::new(pt.x, pt.y);
                    if rect.contains(gp) {
                        self.ripples.push(ClickRipple {
                            x: (pt.x - rect.x) as f32,
                            y: (pt.y - rect.y) as f32,
                            is_right: rbtn && !self.prev_rbtn,
                            created: now,
                        });
                    }
                }
            }
            self.prev_lbtn = lbtn;
            self.prev_rbtn = rbtn;

            let ctrl = GetAsyncKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetAsyncKeyState(VK_MENU.0 as i32) < 0;
            let shift = GetAsyncKeyState(VK_SHIFT.0 as i32) < 0;

            for vk in 0x08u16..=0xDFu16 {
                if matches!(vk, 0x10..=0x12 | 0xA0..=0xA5 | 0x5B | 0x5C) {
                    continue;
                }
                let down = GetAsyncKeyState(vk as i32) < 0;
                let was = self.prev_keys[vk as usize];
                self.prev_keys[vk as usize] = down;
                if down && !was {
                    if let Some(label) = format_hud_key(ctrl, alt, shift, vk) {
                        self.last_key = Some((label, now));
                    }
                }
            }
        }

        // 清理过期波纹与按键气泡
        self.ripples
            .retain(|r| now.duration_since(r.created) < Duration::from_millis(450));
        if let Some((_, t)) = &self.last_key {
            if now.duration_since(*t) > Duration::from_millis(1200) {
                self.last_key = None;
            }
        }

        let fw = frame.width() as usize;
        let fh = frame.height() as usize;
        if fw < 16 || fh < 16 {
            return;
        }

        // 1. 绘制鼠标点击波纹
        if !self.ripples.is_empty() {
            let mut surface = Surface::new(fw, fh, &mut frame.bgra);
            for r in &self.ripples {
                let p = (now.duration_since(r.created).as_secs_f32() / 0.45).clamp(0.0, 1.0);
                let alpha = ((1.0 - p) * 220.0).round() as u8;
                let base = if r.is_right {
                    Rgba::new(245, 158, 11, alpha)
                } else {
                    Rgba::new(37, 137, 255, alpha)
                };
                let radius = (8.0 + p * 22.0) * scale;
                let inner_r = (4.5 * (1.0 - p * 0.5)) * scale;
                surface.stroke_circle(r.x, r.y, radius, (2.4 * scale).max(1.8), base);
                surface.fill_circle(
                    r.x,
                    r.y,
                    inner_r,
                    Rgba::new(base.r, base.g, base.b, alpha / 2),
                );
            }
        }

        // 2. 绘制底部居中键盘按键气泡
        if let Some((text, t)) = &self.last_key {
            let age = now.duration_since(*t).as_secs_f32();
            let fade = if age > 0.9 {
                ((1.2 - age) / 0.3).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let bg_alpha = (218.0 * fade).round() as u8;
            let pill_h = (32.0 * scale).round() as i32;
            let char_w = (9.5 * scale).round() as i32;
            let pill_w = ((text.chars().count() as i32 * char_w) + (28.0 * scale).round() as i32)
                .clamp((56.0 * scale).round() as i32, (fw as i32 - 24).max(56));
            if pill_w < fw as i32 && pill_h + 16 < fh as i32 {
                let px = (fw as i32 - pill_w) / 2;
                let py = fh as i32 - pill_h - (16.0 * scale).round() as i32;
                let pill_rc = PhysicalRect::new(px, py, pill_w as u32, pill_h as u32);
                {
                    let mut surface = Surface::new(fw, fh, &mut frame.bgra);
                    surface.fill_rounded_rect(
                        pill_rc,
                        pill_h as f32 * 0.5,
                        Rgba::new(15, 23, 42, bg_alpha),
                    );
                    surface.stroke_rounded_rect(
                        pill_rc,
                        pill_h as f32 * 0.5,
                        1.0,
                        Rgba::new(255, 255, 255, (72.0 * fade).round() as u8),
                    );
                }
                draw_text_onto_frame(frame, pill_rc, text, fonts);
            }
        }
    }
}

fn format_hud_key(ctrl: bool, alt: bool, shift: bool, vk: u16) -> Option<String> {
    let key = match vk {
        0x08 => "Backspace".to_string(),
        0x09 => "Tab".to_string(),
        0x0D => "Enter".to_string(),
        0x1B => "Esc".to_string(),
        0x20 => "Space".to_string(),
        0x25 => "←".to_string(),
        0x26 => "↑".to_string(),
        0x27 => "→".to_string(),
        0x28 => "↓".to_string(),
        0x2E => "Del".to_string(),
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x70..=0x7B => format!("F{}", vk - 0x70 + 1),
        _ => return None,
    };
    let mut parts = Vec::with_capacity(4);
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    parts.push(&key);
    Some(parts.join(" + "))
}

fn draw_text_onto_frame(frame: &mut CapturedFrame, rc: PhysicalRect, text: &str, fonts: &FontSet) {
    let tw = rc.width as i32;
    let th = rc.height as i32;
    let fw = frame.width() as i32;
    let fh = frame.height() as i32;
    if tw <= 0 || th <= 0 || rc.x < 0 || rc.y < 0 || rc.right() > fw || rc.bottom() > fh {
        return;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: tw,
            biHeight: -th,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let dc = CreateCompatibleDC(HDC::default());
        let mut bits = null_mut();
        if let Ok(bmp) = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let prev = SelectObject(dc, bmp);
            let dst_slice = std::slice::from_raw_parts_mut(bits as *mut u8, (tw * th * 4) as usize);
            for y in 0..th {
                let src_off = ((rc.y + y) as usize * fw as usize + rc.x as usize) * 4;
                let dst_off = y as usize * tw as usize * 4;
                dst_slice[dst_off..dst_off + tw as usize * 4]
                    .copy_from_slice(&frame.bgra[src_off..src_off + tw as usize * 4]);
            }
            let run = TextRun {
                x: 0,
                y: 0,
                width: tw,
                height: th,
                text: text.to_string(),
                style: TextStyle::UiSemibold,
                align: TextAlign::Center,
                color: WHITE,
            };
            fonts.draw_runs(dc, &[run]);
            for y in 0..th {
                let dst_off = ((rc.y + y) as usize * fw as usize + rc.x as usize) * 4;
                let src_off = y as usize * tw as usize * 4;
                let row = &mut frame.bgra[dst_off..dst_off + tw as usize * 4];
                row.copy_from_slice(&dst_slice[src_off..src_off + tw as usize * 4]);
                for px in row.as_chunks_mut::<4>().0 {
                    px[3] = 255;
                }
            }
            SelectObject(dc, prev);
            let _ = DeleteObject(bmp);
        }
        let _ = DeleteDC(dc);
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
    format_idx: usize,
    fps_idx: usize,
    audio_idx: usize,
    show_input_hud: bool,
    input_hud: InputHudTracker,
    elapsed_secs: u32,
    last_frame_at: Option<Instant>,
    recorder: Option<ActiveRecorder>,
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
            format_idx: 0,
            fps_idx: 2,   // 默认 30FPS（MP4 流畅帧率）
            audio_idx: 1, // 默认采集系统声音
            show_input_hud: true,
            input_hud: InputHudTracker::default(),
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
    if let Some(mut state) = old {
        // 若用户取消正在进行的 MP4 录制，清理未完成的临时视频文件
        if let Some(ActiveRecorder::Mp4 { recorder, path }) = state.recorder.take() {
            drop(recorder);
            let _ = std::fs::remove_file(path);
        }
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
        RecordPopupKind::Format => state.format_idx,
        RecordPopupKind::Fps => state.fps_idx,
        RecordPopupKind::Audio => state.audio_idx,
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
    let card_w = (kind.card_width_base() * scale).round() as i32;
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

fn default_record_path(format: RecordFormat) -> PathBuf {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let filename = format!("RustPin_{secs}.{}", format.extension());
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
    state.input_hud.reset();
    let fps = FPS_PRESETS[state.fps_idx];
    let format = RecordFormat::ALL[state.format_idx];
    let audio = AudioSource::ALL[state.audio_idx];

    let active = match format {
        RecordFormat::Mp4 => {
            let path = default_record_path(RecordFormat::Mp4);
            match Mp4Recorder::create(&path, state.rect.width, state.rect.height, fps, audio) {
                Ok(recorder) => ActiveRecorder::Mp4 { recorder, path },
                Err(err) => {
                    error!("MP4 recorder init failed, falling back to GIF: {err}");
                    let config = RecordConfig {
                        fps: fps.min(24),
                        delay_secs: DELAY_PRESETS[state.delay_idx],
                        max_frames: (fps.min(24) as usize) * 60,
                    };
                    ActiveRecorder::Gif(GifRecorder::new(
                        state.rect.width,
                        state.rect.height,
                        config,
                    ))
                }
            }
        }
        RecordFormat::Gif => {
            let config = RecordConfig {
                fps,
                delay_secs: DELAY_PRESETS[state.delay_idx],
                max_frames: (fps as usize) * 60,
            };
            ActiveRecorder::Gif(GifRecorder::new(
                state.rect.width,
                state.rect.height,
                config,
            ))
        }
    };

    state.recorder = Some(active);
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
                RecordBtn::Format => {
                    let popup_open = state.active_popup == Some(RecordPopupKind::Format);
                    draw_toolbar_button_bg(
                        &mut surface,
                        btn.rect,
                        popup_open,
                        hovered,
                        state.phase != RecordPhase::Idle,
                        m,
                    );
                    let fmt = RecordFormat::ALL[state.format_idx];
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
                        text: fmt.label().into(),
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
                RecordBtn::Audio => {
                    let fmt = RecordFormat::ALL[state.format_idx];
                    let disabled = state.phase != RecordPhase::Idle || fmt == RecordFormat::Gif;
                    let audio = AudioSource::ALL[state.audio_idx];
                    let active = !disabled && audio != AudioSource::None;
                    let popup_open = state.active_popup == Some(RecordPopupKind::Audio);
                    draw_toolbar_button_bg(
                        &mut surface,
                        btn.rect,
                        active || popup_open,
                        hovered,
                        disabled,
                        m,
                    );
                    let ic = toolbar_icon_color(active || popup_open, disabled);
                    // 扬声器轮廓
                    surface.draw_line_aa(
                        bcx - 6.0 * is,
                        bcy - 2.4 * is,
                        bcx - 3.2 * is,
                        bcy - 2.4 * is,
                        iw,
                        ic,
                    );
                    surface.draw_line_aa(
                        bcx - 6.0 * is,
                        bcy + 2.4 * is,
                        bcx - 3.2 * is,
                        bcy + 2.4 * is,
                        iw,
                        ic,
                    );
                    surface.draw_line_aa(
                        bcx - 6.0 * is,
                        bcy - 2.4 * is,
                        bcx - 6.0 * is,
                        bcy + 2.4 * is,
                        iw,
                        ic,
                    );
                    surface.draw_line_aa(
                        bcx - 3.2 * is,
                        bcy - 2.4 * is,
                        bcx + 0.6 * is,
                        bcy - 5.6 * is,
                        iw,
                        ic,
                    );
                    surface.draw_line_aa(
                        bcx - 3.2 * is,
                        bcy + 2.4 * is,
                        bcx + 0.6 * is,
                        bcy + 5.6 * is,
                        iw,
                        ic,
                    );
                    surface.draw_line_aa(
                        bcx + 0.6 * is,
                        bcy - 5.6 * is,
                        bcx + 0.6 * is,
                        bcy + 5.6 * is,
                        iw,
                        ic,
                    );
                    if active {
                        surface.draw_line_aa(
                            bcx + 3.4 * is,
                            bcy - 2.6 * is,
                            bcx + 4.4 * is,
                            bcy,
                            iw * 0.9,
                            ic,
                        );
                        surface.draw_line_aa(
                            bcx + 4.4 * is,
                            bcy,
                            bcx + 3.4 * is,
                            bcy + 2.6 * is,
                            iw * 0.9,
                            ic,
                        );
                        surface.draw_line_aa(
                            bcx + 5.6 * is,
                            bcy - 4.4 * is,
                            bcx + 7.0 * is,
                            bcy,
                            iw * 0.9,
                            ic,
                        );
                        surface.draw_line_aa(
                            bcx + 7.0 * is,
                            bcy,
                            bcx + 5.6 * is,
                            bcy + 4.4 * is,
                            iw * 0.9,
                            ic,
                        );
                    } else {
                        // 静音斜杠
                        surface.draw_line_aa(
                            bcx + 3.0 * is,
                            bcy - 2.8 * is,
                            bcx + 7.0 * is,
                            bcy + 2.8 * is,
                            iw * 0.9,
                            ic,
                        );
                        surface.draw_line_aa(
                            bcx + 7.0 * is,
                            bcy - 2.8 * is,
                            bcx + 3.0 * is,
                            bcy + 2.8 * is,
                            iw * 0.9,
                            ic,
                        );
                    }
                }
                RecordBtn::KeyMouseHud => {
                    let active = state.show_input_hud;
                    draw_toolbar_button_bg(&mut surface, btn.rect, active, hovered, false, m);
                    let ic = toolbar_icon_color(active, false);
                    let kb_rc = PhysicalRect::new(
                        (bcx - 7.0 * is).round() as i32,
                        (bcy - 5.0 * is).round() as i32,
                        (14.0 * is).round() as u32,
                        (10.0 * is).round() as u32,
                    );
                    surface.stroke_rounded_rect(kb_rc, 2.2 * is, iw, ic);
                    for dx in [-3.4, 0.0, 3.4] {
                        surface.fill_circle(bcx + dx * is, bcy - 1.3 * is, 1.0 * is, ic);
                    }
                    surface.draw_line_aa(
                        bcx - 3.6 * is,
                        bcy + 2.0 * is,
                        bcx + 3.6 * is,
                        bcy + 2.0 * is,
                        iw * 0.9,
                        ic,
                    );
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
                            RecordPopupKind::Format => {
                                state.format_idx = idx;
                                if RecordFormat::ALL[idx] == RecordFormat::Gif && state.fps_idx > 1
                                {
                                    state.fps_idx = 0; // GIF 默认回落至 15FPS 控体积
                                }
                            }
                            RecordPopupKind::Fps => state.fps_idx = idx,
                            RecordPopupKind::Audio => state.audio_idx = idx,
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
                                let (label, keys) = btn.kind.tooltip_parts(
                                    state.phase,
                                    RecordFormat::ALL[state.format_idx],
                                    AudioSource::ALL[state.audio_idx],
                                    state.show_input_hud,
                                );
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
                        Some(RecordBtn::TimerDelay | RecordBtn::Format | RecordBtn::Fps) => {
                            s.phase == RecordPhase::Idle
                        }
                        Some(RecordBtn::Audio) => {
                            s.phase == RecordPhase::Idle
                                && RecordFormat::ALL[s.format_idx] == RecordFormat::Mp4
                        }
                        Some(RecordBtn::KeyMouseHud) => true,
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
                Some(Ok(RecordBtn::Format)) => {
                    ACTIVE_RECORD.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            if state.phase == RecordPhase::Idle {
                                let next = if state.active_popup == Some(RecordPopupKind::Format) {
                                    None
                                } else {
                                    Some(RecordPopupKind::Format)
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
                Some(Ok(RecordBtn::Audio)) => {
                    ACTIVE_RECORD.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            if state.phase == RecordPhase::Idle
                                && RecordFormat::ALL[state.format_idx] == RecordFormat::Mp4
                            {
                                let next = if state.active_popup == Some(RecordPopupKind::Audio) {
                                    None
                                } else {
                                    Some(RecordPopupKind::Audio)
                                };
                                set_active_popup(state, next);
                            }
                        }
                    });
                }
                Some(Ok(RecordBtn::KeyMouseHud)) => {
                    ACTIVE_RECORD.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            state.show_input_hud = !state.show_input_hud;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    });
                }
                Some(Ok(RecordBtn::RecordToggle)) => {
                    let mut finished_recorder: Option<ActiveRecorder> = None;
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
                        let frames = rec.frame_count();
                        close_active_record();
                        if frames > 0 {
                            match rec {
                                ActiveRecorder::Mp4 { recorder, path } => {
                                    let has_audio = recorder.has_audio();
                                    match recorder.finish() {
                                        Ok(()) => {
                                            info!(?path, frames, has_audio, "saved MP4 recording");
                                            let audio_hint =
                                                if has_audio { "（含音频）" } else { "" };
                                            let msg = format!(
                                                "录屏 MP4{audio_hint} 已保存（共 {frames} 帧）：\n{}",
                                                path.display()
                                            );
                                            MessageBoxW(
                                                None,
                                                &HSTRING::from(msg),
                                                w!("RustPin 录屏完成"),
                                                MB_OK | MB_ICONINFORMATION,
                                            );
                                        }
                                        Err(err) => error!("failed to finalize MP4: {err}"),
                                    }
                                }
                                ActiveRecorder::Gif(gif) => {
                                    let path = default_record_path(RecordFormat::Gif);
                                    match gif.save_gif(&path) {
                                        Ok(()) => {
                                            info!(?path, frames, "saved GIF recording");
                                            let msg = format!(
                                                "录屏 GIF 已保存（共 {frames} 帧）：\n{}",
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
                        } else if let ActiveRecorder::Mp4 { recorder, path } = rec {
                            drop(recorder);
                            let _ = std::fs::remove_file(path);
                        }
                    }
                }
                Some(Ok(RecordBtn::PauseToggle)) => {
                    ACTIVE_RECORD.with(|slot| {
                        if let Some(state) = slot.borrow_mut().as_mut() {
                            match state.phase {
                                RecordPhase::Recording => {
                                    state.phase = RecordPhase::Paused;
                                    if let Some(rec) = &state.recorder {
                                        rec.set_paused(true);
                                    }
                                    state.frame.set_color(ACCENT);
                                    let _ = InvalidateRect(state.bar_hwnd, None, false);
                                }
                                RecordPhase::Paused => {
                                    state.phase = RecordPhase::Recording;
                                    state.last_frame_at = Some(Instant::now());
                                    if let Some(rec) = &state.recorder {
                                        rec.set_paused(false);
                                    }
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
                        if let Ok(mut frame) = capture_gdi(state.rect) {
                            let now = Instant::now();
                            let delay_ms = state
                                .last_frame_at
                                .map(|t| now.duration_since(t).as_millis() as u32)
                                .unwrap_or(1000 / FPS_PRESETS[state.fps_idx]);
                            state.last_frame_at = Some(now);
                            if state.show_input_hud {
                                state.input_hud.sample_and_draw(
                                    state.rect,
                                    &mut frame,
                                    &state.fonts,
                                    state.layout.m.scale,
                                );
                            }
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
