//! 轻量级非阻塞桌面完成提示浮窗（Toast）。
//!
//! 替代阻塞式系统 `MessageBoxW`，在主屏右下角弹出与 RustPin 统一风格的白底圆角通知卡片：
//! - 支持自动定时消失（4.5 秒）、鼠标悬停暂停倒计时以及右上角显式关闭按钮；
//! - 关联保存路径或动作时，左键单击卡片触发对应操作，点击关闭按钮、右键或超时即可关闭。

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
use std::time::{Duration, Instant};

use rustpin_core::PhysicalRect;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, HDC, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, KillTimer, PostMessageW,
    RegisterClassW, SetLayeredWindowAttributes, SetTimer, ShowWindow, SystemParametersInfoW,
    CS_HREDRAW, CS_VREDRAW, LWA_ALPHA, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA,
    SW_SHOWNOACTIVATE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WM_DESTROY, WM_ERASEBKGND,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::floating_ui::{
    apply_cursor, apply_rounded_window_region, blit_surface_with_texts, mouse_point,
    track_mouse_leave, window_scale_factor, CursorKind, WM_MOUSELEAVE,
};
use crate::icons::{draw_checkmark_icon, draw_toolbar_icon_sized};
use crate::render::Surface;
use crate::session::ToolbarAction;
use crate::text::{FontSet, TextAlign, TextRun, TextStyle};
use crate::theme::{self, ACCENT, SUCCESS_GREEN};

const TOAST_CLASS: windows::core::PCWSTR = w!("RustPin.FloatingToastWindow");
const TIMER_DISMISS: usize = 1;
const DISMISS_MS: u32 = 4500;
static REGISTER_TOAST: Once = Once::new();

#[derive(Clone)]
enum ToastAction {
    None,
    RevealFile(PathBuf),
    PostMessage { hwnd: isize, msg: u32 },
}

impl ToastAction {
    fn is_clickable(&self) -> bool {
        !matches!(self, Self::None)
    }
}

struct ToastState {
    hwnd: HWND,
    width: i32,
    height: i32,
    scale: f32,
    title: String,
    subtitle: String,
    action: ToastAction,
    fonts: FontSet,
    bgra: Vec<u8>,
    hovered: bool,
    close_hovered: bool,
    tracking: bool,
}

/// 计算通知卡片右上角关闭按钮区域（位于标题行右侧、副标题行上方，互不遮挡）。
fn close_button_rect(width: i32, scale: f32) -> PhysicalRect {
    let sz = (22.0 * scale).round() as i32;
    let margin = (8.0 * scale).round() as i32;
    PhysicalRect::new((width - sz - margin).max(0), margin, sz as u32, sz as u32)
}

thread_local! {
    static ACTIVE_TOAST: RefCell<Option<ToastState>> = const { RefCell::new(None) };
}

/// 关闭当前正在显示的桌面提示卡片（如有）。
pub fn close_toast() {
    let old = ACTIVE_TOAST.with(|slot| slot.borrow_mut().take());
    if let Some(st) = old {
        unsafe {
            let _ = KillTimer(st.hwnd, TIMER_DISMISS);
            let _ = DestroyWindow(st.hwnd);
        }
    }
}

/// 在主屏右下角弹出非阻塞通知卡片；若提供 `reveal_path`，点击卡片可在资源管理器中选中文件。
pub fn show_toast(title: String, subtitle: String, reveal_path: Option<PathBuf>) {
    let action = match reveal_path {
        Some(p) => ToastAction::RevealFile(p),
        None => ToastAction::None,
    };
    show_toast_with_action(title, subtitle, action, DISMISS_MS);
}

/// 在主屏右下角弹出可点击触发主控制器消息的提示卡片（例如发现新版本，点击直达设置更新页）。
pub fn show_action_toast(title: String, subtitle: String, target_hwnd: HWND, msg: u32) {
    show_toast_with_action(
        title,
        subtitle,
        ToastAction::PostMessage {
            hwnd: target_hwnd.0 as isize,
            msg,
        },
        6500,
    );
}

fn show_toast_with_action(title: String, subtitle: String, action: ToastAction, dismiss_ms: u32) {
    show_toast_positioned(title, subtitle, action, dismiss_ms, false);
}

fn show_toast_positioned(
    title: String,
    subtitle: String,
    action: ToastAction,
    dismiss_ms: u32,
    centered: bool,
) {
    close_toast();

    let Ok(hinstance) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };
    REGISTER_TOAST.call_once(|| {
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(toast_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: TOAST_CLASS,
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }
    });

    let work = primary_work_area();
    let scale = window_scale_factor(HWND::default());
    let width = (340.0 * scale).round() as i32;
    let height = (68.0 * scale).round() as i32;
    let margin = (18.0 * scale).round() as i32;
    let (x, y) = if centered {
        (
            work.left + ((work.right - work.left) - width) / 2,
            work.top + ((work.bottom - work.top) - height) / 2,
        )
    } else {
        (work.right - width - margin, work.bottom - height - margin)
    };

    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            TOAST_CLASS,
            w!("RustPin 通知"),
            WS_POPUP,
            x,
            y,
            width,
            height,
            None,
            None,
            hinstance,
            None,
        )
    }) else {
        return;
    };

    let radius = (11.0 * scale).round() as i32;
    apply_rounded_window_region(hwnd, width, height, radius);

    let state = ToastState {
        hwnd,
        width,
        height,
        scale,
        title,
        subtitle,
        action,
        fonts: FontSet::new(scale),
        bgra: vec![0u8; (width as usize) * (height as usize) * 4],
        hovered: false,
        close_hovered: false,
        tracking: false,
    };
    ACTIVE_TOAST.with(|slot| *slot.borrow_mut() = Some(state));

    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = InvalidateRect(hwnd, None, false);
        SetTimer(hwnd, TIMER_DISMISS, dismiss_ms, None);
    }
}

fn primary_work_area() -> RECT {
    let mut rc = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut rc as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    };
    if ok && rc.right > rc.left && rc.bottom > rc.top {
        rc
    } else {
        RECT {
            left: 0,
            top: 0,
            right: unsafe { GetSystemMetrics(SM_CXSCREEN) },
            bottom: unsafe { GetSystemMetrics(SM_CYSCREEN) },
        }
    }
}

fn reveal_in_explorer(path: &Path) {
    let mut arg = String::from("/select,");
    arg.push_str(&path.to_string_lossy());
    let _ = Command::new("explorer.exe").arg(arg).spawn();
}

fn render_toast(st: &mut ToastState, hdc: HDC) {
    let pal = theme::palette();
    let w = st.width;
    let h = st.height;
    let s = st.scale;
    let radius = 11.0 * s;
    let full = PhysicalRect::new(0, 0, w as u32, h as u32);
    let clickable = st.action.is_clickable();
    let action_hovered = st.hovered && !st.close_hovered && clickable;
    let border_color = if action_hovered { ACCENT } else { pal.border };
    let close_rect = close_button_rect(w, s);

    {
        let mut surface = Surface::new(w as usize, h as usize, &mut st.bgra);
        surface.fill_rect(0, 0, w, h, pal.surface);
        surface.fill_rounded_rect(full, radius, pal.surface);
        surface.stroke_rounded_rect(full, radius, (1.2 * s).max(1.0), border_color);

        let badge_d = 32.0 * s;
        let bx = 14.0 * s + badge_d * 0.5;
        let by = h as f32 * 0.5;
        match st.action {
            ToastAction::PostMessage { .. } => {
                // 新版本提醒：强调色柔底圆 + 向上升级箭头 + 右上小红点
                surface.fill_circle(bx, by, badge_d * 0.5, pal.active);
                let aw = 1.8 * s;
                let top_y = by - 6.0 * s;
                let bot_y = by + 6.0 * s;
                surface.draw_line_aa(bx, bot_y, bx, top_y, aw, pal.accent_text);
                surface.draw_line_aa(
                    bx,
                    top_y,
                    bx - 4.8 * s,
                    top_y + 4.8 * s,
                    aw,
                    pal.accent_text,
                );
                surface.draw_line_aa(
                    bx,
                    top_y,
                    bx + 4.8 * s,
                    top_y + 4.8 * s,
                    aw,
                    pal.accent_text,
                );
                surface.fill_circle(
                    bx + badge_d * 0.34,
                    by - badge_d * 0.34,
                    4.2 * s,
                    rustpin_core::Rgba::new(0xEF, 0x44, 0x44, 0xFF),
                );
            }
            _ => {
                surface.fill_circle(bx, by, badge_d * 0.5, pal.success_soft);
                draw_checkmark_icon(&mut surface, bx, by, 14.0 * s, SUCCESS_GREEN);
            }
        }

        if st.close_hovered {
            surface.fill_rounded_rect(close_rect, 6.0 * s, pal.hover);
        }
        let close_cx = close_rect.x as f32 + close_rect.width as f32 * 0.5;
        let close_cy = close_rect.y as f32 + close_rect.height as f32 * 0.5;
        let close_fg = if st.close_hovered {
            pal.text
        } else {
            pal.text_hint
        };
        draw_toolbar_icon_sized(
            &mut surface,
            ToolbarAction::Cancel,
            close_cx,
            close_cy,
            13.5 * s,
            close_fg,
        );
    }

    let text_x = (56.0 * s).round() as i32;
    let title_w = (close_rect.x - text_x - (6.0 * s).round() as i32).max(40);
    let sub_w = (w - text_x - (14.0 * s).round() as i32).max(40);
    let has_subtitle = !st.subtitle.is_empty();
    let title_y = if has_subtitle {
        (11.0 * s).round() as i32
    } else {
        ((h as f32 - 22.0 * s) * 0.5).round() as i32
    };
    let title_h = (22.0 * s).round() as i32;
    let sub_y = (35.0 * s).round() as i32;
    let sub_h = (20.0 * s).round() as i32;

    let sub_color = if action_hovered {
        pal.accent_text
    } else {
        pal.text_muted
    };

    let mut texts = vec![TextRun {
        x: text_x,
        y: title_y,
        width: title_w,
        height: title_h,
        text: st.title.clone(),
        style: TextStyle::UiBodySemibold,
        align: TextAlign::LeftEllipsis,
        color: pal.text,
    }];
    if has_subtitle {
        texts.push(TextRun {
            x: text_x,
            y: sub_y,
            width: sub_w,
            height: sub_h,
            text: st.subtitle.clone(),
            style: TextStyle::UiCaption,
            align: TextAlign::LeftEllipsis,
            color: sub_color,
        });
    }
    blit_surface_with_texts(hdc, w, h, &st.bgra, &st.fonts, &texts);
}

unsafe extern "system" fn toast_wnd_proc(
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
            ACTIVE_TOAST.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    render_toast(st, hdc);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = mouse_point(lparam);
            ACTIVE_TOAST.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    if !st.tracking {
                        track_mouse_leave(hwnd);
                        st.tracking = true;
                    }
                    let over_close = close_button_rect(st.width, st.scale).contains(pt);
                    let mut dirty = false;
                    if !st.hovered {
                        st.hovered = true;
                        let _ = KillTimer(hwnd, TIMER_DISMISS);
                        dirty = true;
                    }
                    if st.close_hovered != over_close {
                        st.close_hovered = over_close;
                        dirty = true;
                    }
                    if dirty {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            ACTIVE_TOAST.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.tracking = false;
                    if st.hovered || st.close_hovered {
                        st.hovered = false;
                        st.close_hovered = false;
                        SetTimer(hwnd, TIMER_DISMISS, 2200, None);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let hand = ACTIVE_TOAST.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .is_some_and(|st| st.close_hovered || st.action.is_clickable())
            });
            if apply_cursor(if hand {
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
            let hit_close = ACTIVE_TOAST.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .is_some_and(|st| close_button_rect(st.width, st.scale).contains(pt))
            });
            if hit_close {
                close_toast();
                return LRESULT(0);
            }
            let action = ACTIVE_TOAST
                .with(|slot| slot.borrow().as_ref().map(|st| st.action.clone()))
                .unwrap_or(ToastAction::None);
            close_toast();
            match action {
                ToastAction::RevealFile(p) => reveal_in_explorer(&p),
                ToastAction::PostMessage { hwnd: target, msg } if target != 0 => {
                    let _ = PostMessageW(HWND(target as *mut _), msg, WPARAM(0), LPARAM(0));
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            close_toast();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_DISMISS => {
            close_toast();
            LRESULT(0)
        }
        WM_DESTROY => {
            crate::memory::reclaim_after_transient_close();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

const PILL_MS: u32 = 2000;
const COPY_FEEDBACK_MS: u32 = 1000;

/// 在屏幕中上方弹出单行紧凑 Slint 提示胶囊，默认 2 秒自动消失。
pub fn show_pill_toast(text: String) {
    show_pill_toast_ms(text, PILL_MS);
}

/// 同 [`show_pill_toast`]，但可指定停留时长（毫秒）。
pub fn show_pill_toast_ms(text: String, ms: u32) {
    crate::settings_ui::show_banner(crate::settings_ui::BannerRequest::Text {
        text,
        ms,
        loading: false,
        is_success: false,
        is_error: false,
    });
}

/// 在屏幕中上方弹出带旋转加载动画的 Slint 提示胶囊（直到后续提示或隐藏替换）。
pub fn show_pill_loading(text: String) {
    crate::settings_ui::show_banner(crate::settings_ui::BannerRequest::Text {
        text,
        ms: 0,
        loading: true,
        is_success: false,
        is_error: false,
    });
}

/// 在屏幕中上方弹出带成功勾选图标的 Slint 提示胶囊。
pub fn show_pill_success(text: String) {
    crate::settings_ui::show_banner(crate::settings_ui::BannerRequest::Text {
        text,
        ms: PILL_MS,
        loading: false,
        is_success: true,
        is_error: false,
    });
}

/// 在屏幕中上方弹出带错误图标的 Slint 提示胶囊。
pub fn show_pill_error(text: String) {
    crate::settings_ui::show_banner(crate::settings_ui::BannerRequest::Text {
        text,
        ms: PILL_MS,
        loading: false,
        is_success: false,
        is_error: true,
    });
}

/// 截图成功后在屏幕中上方显示短暂的 Slint 勾选胶囊，并让鼠标继续操作底下的窗口。
pub fn show_capture_copied() {
    crate::settings_ui::show_banner(crate::settings_ui::BannerRequest::Copied {
        text: "已复制到剪贴板".into(),
        ms: COPY_FEEDBACK_MS,
    });
}

/// 在鼠标所在屏幕的中上方显示 Slint 延迟截图进度胶囊。
pub fn show_capture_delay(deadline: Instant, duration: Duration) {
    crate::settings_ui::show_banner(crate::settings_ui::BannerRequest::CaptureDelay {
        deadline,
        duration,
    });
}

pub fn refresh_capture_delay() {
    crate::settings_ui::refresh_banner_delay();
}

pub fn hide_pill() {
    crate::settings_ui::hide_banner();
}

pub fn hide_capture_feedback() -> bool {
    crate::settings_ui::hide_banner()
}
