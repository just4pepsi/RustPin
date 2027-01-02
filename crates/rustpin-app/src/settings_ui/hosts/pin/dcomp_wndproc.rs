//! Windows 原生 DirectComposition 贴图窗口消息过程（拖拽、滚轮缩放、透明度、右键菜单与快捷键）。

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE,
    TRACKMOUSEEVENT, VK_CONTROL, VK_ESCAPE, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetCursorPos, KillTimer, LoadCursorW, SetCursor, HTCLIENT, HTTRANSPARENT,
    IDC_SIZEALL, WM_CLOSE, WM_ERASEBKGND, WM_IME_SETCONTEXT, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_RBUTTONUP,
    WM_SETCURSOR, WM_TIMER,
};

const WM_MOUSELEAVE: u32 = 0x02A3;

use super::dcomp::{TIMER_REFINE_CHROME, WIN_PIN_IDS};
use super::{
    close_pin_on_slint_thread, dock, execute_pin_action, hide_pin_menu_on_slint_thread,
    show_pin_menu_at_screen_pos,
};
use crate::settings_ui::bridge::{PinWindowHandle, SLINT_CTX};

fn lookup_pin_id(hwnd: HWND) -> Option<u64> {
    let raw = hwnd.0 as isize;
    WIN_PIN_IDS.with(|slot| slot.try_borrow().ok()?.get(&raw).copied())
}

fn with_dcomp_pin<R>(
    id: u64,
    f: impl FnOnce(
        &std::rc::Rc<super::dcomp::DCompPinWindow>,
        &std::rc::Rc<std::cell::RefCell<crate::pin::PinState>>,
    ) -> R,
) -> Option<R> {
    let pair = SLINT_CTX.with(|slot| {
        let borrow = slot.try_borrow().ok()?;
        let entry = borrow.as_ref()?.pin_wins.get(&id)?;
        let PinWindowHandle::DComp(win) = &entry.win else {
            return None;
        };
        Some((win.clone(), entry.state.clone()))
    })?;
    // 提前释放 `SLINT_CTX` 借用，防止 Win32 同步消息重入引发 RefCell panic。
    Some(f(&pair.0, &pair.1))
}

pub(super) unsafe extern "system" fn pin_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(id) = lookup_pin_id(hwnd) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_IME_SETCONTEXT => DefWindowProcW(hwnd, msg, wparam, LPARAM(0)),
        WM_NCHITTEST => {
            let sx = (lparam.0 & 0xFFFF) as i16 as i32;
            let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let hit = with_dcomp_pin(id, |win, st| {
                let r = win.physical_rect();
                let m = st.borrow().metrics();
                let in_x = sx >= r.x + m.shadow_x && sx < r.right() - m.shadow_x;
                let in_y = sy >= r.y + m.shadow_top && sy < r.bottom() - m.shadow_bottom;
                in_x && in_y
            })
            .unwrap_or(false);
            LRESULT(if hit {
                HTCLIENT as isize
            } else {
                HTTRANSPARENT as isize
            })
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                if let Ok(h) = LoadCursorW(None, IDC_SIZEALL) {
                    SetCursor(h);
                }
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            hide_pin_menu_on_slint_thread();
            dock::begin_drag_monitor_cache();
            let _ = SetFocus(hwnd);
            SetCapture(hwnd);
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            with_dcomp_pin(id, |win, st| {
                let r = win.physical_rect();
                *win.drag_origin.borrow_mut() = Some((pt, POINT { x: r.x, y: r.y }));
                *win.drag_start_center.borrow_mut() = st.borrow().center_point();
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut hover_entered = false;
            let mut drag_moved: Option<(i32, i32, i32, i32)> = None;
            with_dcomp_pin(id, |win, st| {
                if !*win.hovered.borrow() {
                    *win.hovered.borrow_mut() = true;
                    hover_entered = true;
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    win.commit_chrome_refine(&st.borrow());
                }
                let drag = *win.drag_origin.borrow();
                if let Some((start_cursor, start_pos)) = drag {
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() {
                        let dx = pt.x - start_cursor.x;
                        let dy = pt.y - start_cursor.y;
                        let nx = start_pos.x + dx;
                        let ny = start_pos.y + dy;
                        win.move_to_pos(nx, ny);
                        let mut rect = win.physical_rect();
                        rect.x = nx;
                        rect.y = ny;
                        st.borrow_mut().moved_to(rect);
                        drag_moved = Some((dx, dy, pt.x, pt.y));
                    }
                }
            });
            if hover_entered {
                dock::notify_preview_pin_hover_changed(id, true);
            }
            if let Some((dx, dy, cx, cy)) = drag_moved {
                dock::maybe_detach_preview_on_drag(id, dx, dy);
                dock::update_drag_top_edge_snap(id, cx, cy);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let mut left = false;
            with_dcomp_pin(id, |win, st| {
                if *win.hovered.borrow() {
                    *win.hovered.borrow_mut() = false;
                    left = true;
                    win.commit_chrome_refine(&st.borrow());
                }
            });
            if left {
                dock::notify_preview_pin_hover_changed(id, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
            let pre_drag_center = with_dcomp_pin(id, |win, _| {
                let had_drag = win.drag_origin.borrow_mut().take().is_some();
                had_drag.then(|| *win.drag_start_center.borrow())
            })
            .flatten();
            if let Some(center) = pre_drag_center {
                let _ = dock::finish_drag_top_edge_snap(id, center);
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            hide_pin_menu_on_slint_thread();
            match crate::pin::current_prefs().double_click {
                crate::pin::PinDoubleClick::Copy => execute_pin_action(id, "copy"),
                crate::pin::PinDoubleClick::CopyAndClose => {
                    execute_pin_action(id, "copy");
                    close_pin_on_slint_thread(id);
                }
                crate::pin::PinDoubleClick::Close => close_pin_on_slint_thread(id),
                crate::pin::PinDoubleClick::Dock => execute_pin_action(id, "dock"),
                crate::pin::PinDoubleClick::None => {}
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            show_pin_menu_at_screen_pos(id, pt.x, pt.y);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let wheel_delta = ((wparam.0 >> 16) as u16) as i16;
            if wheel_delta == 0 {
                return LRESULT(0);
            }
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            with_dcomp_pin(id, |win, st| {
                let mut s = st.borrow_mut();
                if ctrl {
                    let next = if wheel_delta > 0 {
                        s.opacity
                            .saturating_add(crate::pin::PIN_OPACITY_STEP)
                            .min(crate::pin::MAX_PIN_OPACITY)
                    } else {
                        s.opacity
                            .saturating_sub(crate::pin::PIN_OPACITY_STEP)
                            .max(crate::pin::MIN_PIN_OPACITY)
                    };
                    s.opacity = next;
                    win.set_opacity(s.effective_opacity());
                } else {
                    // winit 后端每 120 滚轮刻度对应 60 逻辑像素，保持相同缩放手感。
                    let delta_y = (f32::from(wheel_delta) / 120.0) * 60.0;
                    if s.zoom_by(delta_y) {
                        win.apply_rect_fast(&s, true);
                    }
                }
            });
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_REFINE_CHROME {
                let _ = KillTimer(hwnd, TIMER_REFINE_CHROME);
                with_dcomp_pin(id, |win, st| {
                    win.commit_zoom_refine(&st.borrow());
                });
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            if vk == u32::from(VK_ESCAPE.0) {
                execute_pin_action(id, "close");
                return LRESULT(0);
            }
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let sc = crate::config::current_system_shortcuts();
            if crate::config::matches_system_key(&sc.copy, vk, ctrl, false, shift) {
                execute_pin_action(id, "copy");
                return LRESULT(0);
            }
            if crate::config::matches_system_key(&sc.save, vk, ctrl, false, shift) {
                execute_pin_action(id, "save");
                return LRESULT(0);
            }
            if crate::config::matches_system_key(&sc.ocr, vk, ctrl, false, shift) {
                execute_pin_action(id, "ocr");
                return LRESULT(0);
            }
            if crate::config::matches_system_key(&sc.translate, vk, ctrl, false, shift) {
                execute_pin_action(id, "translate");
                return LRESULT(0);
            }
            if crate::config::matches_system_key(&sc.pin_dock, vk, ctrl, false, shift) {
                execute_pin_action(id, "dock");
                return LRESULT(0);
            }
            match (vk as u8, ctrl, shift) {
                (b'Q', false, _) => execute_pin_action(id, "qr"),
                (b'E', false, _) => execute_pin_action(id, "annotate"),
                (b'R', false, true) => execute_pin_action(id, "rotate_ccw"),
                (b'R', false, false) => execute_pin_action(id, "rotate_cw"),
                (b'H', false, _) => execute_pin_action(id, "flip_h"),
                (b'V', false, _) => execute_pin_action(id, "flip_v"),
                (b'0', false, _) => execute_pin_action(id, "reset"),
                _ => {}
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            close_pin_on_slint_thread(id);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
