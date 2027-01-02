//! 录屏标注透明分层浮窗 Win32 窗口过程与鼠键/IME 事件派发。

use rustpin_core::{MonitorInfo, PhysicalPoint, PhysicalRect};
use rustpin_platform::enumerate_monitors;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Input::Ime::{
    ImmGetContext, ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionWindow,
    CANDIDATEFORM, CFS_CANDIDATEPOS, CFS_POINT, COMPOSITIONFORM,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_BACK, VK_CONTROL, VK_DOWN,
    VK_ESCAPE, VK_MENU, VK_OEM_MINUS, VK_RETURN, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, LoadCursorW, SetCursor, HTCLIENT, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE,
    IDC_SIZEWE, WM_ACTIVATE, WM_CHAR, WM_ERASEBKGND, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_RBUTTONUP, WM_SETCURSOR, WM_SYSKEYDOWN, WM_XBUTTONDOWN,
};

use super::win::{ActiveAnnotState, ACTIVE_ANNOT};
use crate::canvas::ToolKind;
use crate::record_ui::{post_bar_event, RecordBarEvent};
use crate::session::{DragMode, ResizeHandle, StylePopover};

pub(super) fn find_monitor_for_rect(rect: PhysicalRect) -> MonitorInfo {
    let center = PhysicalPoint::new(
        rect.x + rect.width as i32 / 2,
        rect.y + rect.height as i32 / 2,
    );
    if let Ok(monitors) = enumerate_monitors() {
        if let Some(m) = monitors
            .iter()
            .find(|m| m.bounds.contains(center))
            .or_else(|| {
                monitors.iter().max_by_key(|m| {
                    m.bounds
                        .intersect(&rect)
                        .map_or(0u64, |i| u64::from(i.width) * u64::from(i.height))
                })
            })
            .or_else(|| monitors.iter().find(|m| m.is_primary))
            .or_else(|| monitors.first())
        {
            return m.clone();
        }
    }
    MonitorInfo {
        id: 0,
        name: "RECORD".into(),
        bounds: rect,
        dpi: 96,
        is_primary: true,
    }
}

pub(super) fn resize_cursor(handle: ResizeHandle) -> PCWSTR {
    match handle {
        ResizeHandle::TopLeft | ResizeHandle::BottomRight => IDC_SIZENWSE,
        ResizeHandle::TopRight | ResizeHandle::BottomLeft => IDC_SIZENESW,
        ResizeHandle::Top | ResizeHandle::Bottom => IDC_SIZENS,
        ResizeHandle::Left | ResizeHandle::Right => IDC_SIZEWE,
    }
}

fn point_from_lparam(bounds: PhysicalRect, lparam: LPARAM) -> PhysicalPoint {
    let lx = (lparam.0 & 0xFFFF) as i16 as i32;
    let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    PhysicalPoint::new(bounds.x + lx, bounds.y + ly)
}

fn exit_interactive_mode(st: &mut ActiveAnnotState) {
    st.set_interactive(false);
    post_bar_event(RecordBarEvent::AnnotationExited);
}

/// 录屏持续绘画态下的右键/Esc 消解：先关闭调色板/样式弹层或提交文本/折线，
/// 否则直接切换至指针穿透态并保留当前工具，避免工具被意外清空。
fn dismiss_or_exit_interactive(st: &mut ActiveAnnotState) {
    if st.session.color_picker.is_some() {
        st.session.color_picker = None;
        st.present();
        return;
    }
    if st.session.style_popover != StylePopover::None {
        st.session.close_font_picker();
        st.session.style_popover = StylePopover::None;
        st.present();
        return;
    }
    if st.session.canvas.is_editing_text() {
        st.session.canvas.commit_text();
        st.session.drag = DragMode::Idle;
        st.present();
        return;
    }
    if st.session.canvas.is_drawing_polyline() {
        st.session.canvas.commit_polyline();
        st.session.drag = DragMode::Idle;
        st.present();
        return;
    }
    exit_interactive_mode(st);
}

fn decode_char(st: &mut ActiveAnnotState, code_unit: u16) -> Option<char> {
    if (0xD800..=0xDBFF).contains(&code_unit) {
        st.pending_high_surrogate = Some(code_unit);
        return None;
    }
    if (0xDC00..=0xDFFF).contains(&code_unit) {
        let hi = st.pending_high_surrogate.take()? as u32;
        let lo = code_unit as u32;
        let cp = 0x10000 + (((hi - 0xD800) << 10) | (lo - 0xDC00));
        return char::from_u32(cp);
    }
    st.pending_high_surrogate = None;
    char::from_u32(u32::from(code_unit))
}

pub(super) unsafe extern "system" fn annot_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE => {
            // 点击画布绘制激活标注浮层时，同步将一体录屏控制条保持在最顶层（不抢焦点）。
            if (wparam.0 & 0xFFFF) != 0 {
                crate::settings_ui::raise_record_bar_topmost();
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                let res = ACTIVE_ANNOT.with(|slot| {
                    let b = slot.try_borrow().ok()?;
                    let st = b.as_ref()?;
                    (st.hwnd == hwnd).then(|| st.cursor_resource())
                });
                if let Some(cur) = res {
                    if let Ok(h) = LoadCursorW(None, cur) {
                        SetCursor(h);
                    }
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            ACTIVE_ANNOT.with(|slot| {
                let Ok(mut b) = slot.try_borrow_mut() else {
                    return;
                };
                let Some(st) = b.as_mut() else { return };
                if st.hwnd != hwnd || !st.interactive {
                    return;
                }
                let pt = point_from_lparam(st.bounds, lparam);
                if pt == st.session.cursor && shift == st.session.shift_down {
                    return;
                }
                st.session.shift_down = shift;
                st.session.on_mouse_move(pt);
                st.present();
                if let Ok(h) = LoadCursorW(None, st.cursor_resource()) {
                    SetCursor(h);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let _ = SetFocus(hwnd);
            SetCapture(hwnd);
            ACTIVE_ANNOT.with(|slot| {
                let Ok(mut b) = slot.try_borrow_mut() else {
                    return;
                };
                let Some(st) = b.as_mut() else { return };
                if st.hwnd != hwnd || !st.interactive {
                    return;
                }
                let pt = point_from_lparam(st.bounds, lparam);
                st.session.shift_down = shift;
                if st.session.color_picker.is_some() {
                    let _ = st.session.color_picker_left_down(pt);
                    st.present();
                    return;
                }
                if let Some(action) = st.session.hit_style_bar(pt) {
                    st.session.trigger_style_action(action, pt);
                    st.present();
                    return;
                }
                if st.session.is_font_picker_open() {
                    st.session.close_font_picker();
                    st.present();
                    return;
                }
                st.session.style_popover = StylePopover::None;
                st.session.on_left_down(pt);
                st.present();
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            ACTIVE_ANNOT.with(|slot| {
                let Ok(mut b) = slot.try_borrow_mut() else {
                    return;
                };
                let Some(st) = b.as_mut() else { return };
                if st.hwnd != hwnd || !st.interactive {
                    return;
                }
                let pt = point_from_lparam(st.bounds, lparam);
                st.session.shift_down = shift;
                st.session.on_left_up(pt);
                st.present();
            });
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            ACTIVE_ANNOT.with(|slot| {
                let Ok(mut b) = slot.try_borrow_mut() else {
                    return;
                };
                let Some(st) = b.as_mut() else { return };
                if st.hwnd != hwnd || !st.interactive {
                    return;
                }
                dismiss_or_exit_interactive(st);
            });
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            ACTIVE_ANNOT.with(|slot| {
                let Ok(mut b) = slot.try_borrow_mut() else {
                    return;
                };
                let Some(st) = b.as_mut() else { return };
                if st.hwnd != hwnd || !st.interactive {
                    return;
                }
                let pt = point_from_lparam(st.bounds, lparam);
                if st.session.color_picker.is_some() {
                    let _ = st.session.color_picker_left_down(pt);
                    st.present();
                    return;
                }
                if st.session.canvas.is_drawing_polyline() {
                    st.session.canvas.commit_polyline();
                    st.session.drag = DragMode::Idle;
                    st.present();
                }
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16;
            if delta != 0 {
                let step = if delta > 0 { 1 } else { -1 };
                ACTIVE_ANNOT.with(|slot| {
                    let Ok(mut b) = slot.try_borrow_mut() else {
                        return;
                    };
                    let Some(st) = b.as_mut() else { return };
                    if st.hwnd != hwnd || !st.interactive {
                        return;
                    }
                    if st.session.is_font_picker_open() {
                        let total = st
                            .session
                            .font_picker
                            .as_ref()
                            .map_or(0, |p| p.items().len());
                        if st
                            .session
                            .font_picker
                            .as_mut()
                            .is_some_and(|p| p.scroll_by(-step * 2, total))
                        {
                            st.present();
                        }
                        return;
                    }
                    if st.session.handle_wheel(step) {
                        st.present();
                    }
                });
            }
            LRESULT(0)
        }
        WM_IME_STARTCOMPOSITION => {
            let target = ACTIVE_ANNOT.with(|slot| {
                let b = slot.try_borrow().ok()?;
                let st = b.as_ref()?;
                (st.hwnd == hwnd).then(|| st.ime_target()).flatten()
            });
            if let Some((px, py, ph)) = target {
                let himc = ImmGetContext(hwnd);
                if !himc.0.is_null() {
                    let anchor = POINT {
                        x: px,
                        y: py + ph as i32 + 4,
                    };
                    let cf = COMPOSITIONFORM {
                        dwStyle: CFS_POINT,
                        ptCurrentPos: anchor,
                        ..Default::default()
                    };
                    let cand = CANDIDATEFORM {
                        dwIndex: 0,
                        dwStyle: CFS_CANDIDATEPOS,
                        ptCurrentPos: anchor,
                        ..Default::default()
                    };
                    let _ = ImmSetCompositionWindow(himc, &cf);
                    let _ = ImmSetCandidateWindow(himc, &cand);
                    let _ = ImmReleaseContext(hwnd, himc);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CHAR => {
            let code_unit = (wparam.0 & 0xFFFF) as u16;
            ACTIVE_ANNOT.with(|slot| {
                let Ok(mut b) = slot.try_borrow_mut() else {
                    return;
                };
                let Some(st) = b.as_mut() else { return };
                if st.hwnd != hwnd || !st.interactive {
                    return;
                }
                let Some(ch) = decode_char(st, code_unit) else {
                    return;
                };
                if ch < ' ' {
                    return;
                }
                if st.session.color_picker.is_some() {
                    if st
                        .session
                        .color_picker
                        .as_mut()
                        .is_some_and(|p| p.push_char(ch))
                    {
                        st.session.sync_color_picker_preview();
                        st.present();
                    }
                    return;
                }
                if st.session.is_font_picker_open() {
                    if st
                        .session
                        .font_picker
                        .as_mut()
                        .is_some_and(|p| p.push_char(ch))
                    {
                        st.present();
                    }
                    return;
                }
                if st.session.canvas.is_editing_text() && st.session.canvas.push_text_char(ch) {
                    st.present();
                }
            });
            LRESULT(0)
        }
        WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
            let mouse_btn = if msg == WM_MBUTTONDOWN {
                Some(rustpin_platform::MouseButtonKey::Middle)
            } else {
                match ((wparam.0 >> 16) & 0xFFFF) as u16 {
                    1 => Some(rustpin_platform::MouseButtonKey::X1),
                    2 => Some(rustpin_platform::MouseButtonKey::X2),
                    _ => None,
                }
            };
            if let Some(btn) = mouse_btn {
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let sc = crate::config::current_system_shortcuts();
                ACTIVE_ANNOT.with(|slot| {
                    let Ok(mut b) = slot.try_borrow_mut() else {
                        return;
                    };
                    let Some(st) = b.as_mut() else { return };
                    if st.hwnd != hwnd
                        || !st.interactive
                        || st.session.color_picker.is_some()
                        || st.session.canvas.is_editing_text()
                    {
                        return;
                    }
                    if crate::config::matches_system_mouse(&sc.undo, btn, ctrl, alt, shift) {
                        if st.session.canvas.undo() {
                            st.present();
                        }
                    } else if crate::config::matches_system_mouse(&sc.redo, btn, ctrl, alt, shift)
                        && st.session.canvas.redo()
                    {
                        st.present();
                    }
                });
            }
            LRESULT(if msg == WM_XBUTTONDOWN { 1 } else { 0 })
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let vk = wparam.0 as u16;
            ACTIVE_ANNOT.with(|slot| {
                let Ok(mut b) = slot.try_borrow_mut() else {
                    return;
                };
                let Some(st) = b.as_mut() else { return };
                if st.hwnd != hwnd || !st.interactive {
                    return;
                }
                if vk == VK_ESCAPE.0 {
                    dismiss_or_exit_interactive(st);
                    return;
                }
                if st.session.color_picker.is_some() {
                    let changed = match vk {
                        x if x == VK_BACK.0 => {
                            let ok = st
                                .session
                                .color_picker
                                .as_mut()
                                .is_some_and(|p| p.backspace());
                            if ok {
                                st.session.sync_color_picker_preview();
                            }
                            ok
                        }
                        x if x == VK_RETURN.0 => {
                            st.session.confirm_color_picker();
                            true
                        }
                        x if ctrl && x == b'A' as u16 => {
                            if let Some(picker) = st.session.color_picker.as_mut() {
                                picker.select_all_focused();
                                true
                            } else {
                                false
                            }
                        }
                        x if ctrl && x == b'V' as u16 => {
                            if let Ok(Some(rustpin_platform::ClipboardContent::Text(text))) =
                                rustpin_platform::read_clipboard_content()
                            {
                                let ok = st
                                    .session
                                    .color_picker
                                    .as_mut()
                                    .is_some_and(|p| p.paste_text(&text));
                                if ok {
                                    st.session.sync_color_picker_preview();
                                }
                                ok
                            } else {
                                false
                            }
                        }
                        _ => false,
                    };
                    if changed {
                        st.present();
                    }
                    return;
                }
                if st.session.is_font_picker_open() {
                    let total = st
                        .session
                        .font_picker
                        .as_ref()
                        .map_or(0, |p| p.items().len());
                    let changed = match vk {
                        x if x == VK_BACK.0 => st
                            .session
                            .font_picker
                            .as_mut()
                            .is_some_and(|p| p.backspace()),
                        x if x == VK_RETURN.0 => {
                            if let Some(fam) = st
                                .session
                                .font_picker
                                .as_ref()
                                .and_then(|p| p.confirm_highlighted())
                            {
                                st.session.canvas.set_text_font(fam);
                            }
                            st.session.close_font_picker();
                            true
                        }
                        x if x == VK_UP.0 => st
                            .session
                            .font_picker
                            .as_mut()
                            .is_some_and(|p| p.move_highlight(-1, total)),
                        x if x == VK_DOWN.0 => st
                            .session
                            .font_picker
                            .as_mut()
                            .is_some_and(|p| p.move_highlight(1, total)),
                        x if ctrl && x == b'A' as u16 => {
                            if let Some(p) = st.session.font_picker.as_mut() {
                                p.select_all_query();
                                true
                            } else {
                                false
                            }
                        }
                        x if ctrl && x == b'V' as u16 => {
                            if let Ok(Some(rustpin_platform::ClipboardContent::Text(text))) =
                                rustpin_platform::read_clipboard_content()
                            {
                                st.session
                                    .font_picker
                                    .as_mut()
                                    .is_some_and(|p| p.paste_text(&text))
                            } else {
                                false
                            }
                        }
                        _ => false,
                    };
                    if changed {
                        st.present();
                    }
                    return;
                }
                if st.session.canvas.is_editing_text() {
                    match vk {
                        x if x == VK_BACK.0 => {
                            if st.session.canvas.push_text_char('\x08') {
                                st.present();
                            }
                        }
                        x if x == VK_RETURN.0 => {
                            if ctrl {
                                st.session.canvas.commit_text();
                                st.present();
                            } else if st.session.canvas.push_text_char('\n') {
                                st.present();
                            }
                        }
                        x if ctrl && x == b'V' as u16 => {
                            if let Ok(Some(rustpin_platform::ClipboardContent::Text(text))) =
                                rustpin_platform::read_clipboard_content()
                            {
                                if st.session.canvas.paste_text(&text) {
                                    st.present();
                                }
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                let sc = crate::config::current_system_shortcuts();
                if crate::config::matches_system_key(&sc.undo, u32::from(vk), ctrl, alt, shift) {
                    if st.session.canvas.undo() {
                        st.present();
                    }
                    return;
                }
                if crate::config::matches_system_key(&sc.redo, u32::from(vk), ctrl, alt, shift)
                    || (ctrl && shift && !alt && vk == b'Z' as u16)
                {
                    if st.session.canvas.redo() {
                        st.present();
                    }
                    return;
                }
                if msg == WM_SYSKEYDOWN {
                    return;
                }
                if vk == VK_RETURN.0 && st.session.canvas.is_drawing_polyline() {
                    st.session.canvas.commit_polyline();
                    st.session.drag = DragMode::Idle;
                    st.present();
                    return;
                }
                if shift {
                    match vk {
                        x if x == b'1' as u16 => {
                            st.session.select_shape_group_tool(ToolKind::Shape);
                            st.present();
                        }
                        x if x == b'0' as u16 => {
                            st.session.select_shape_group_tool(ToolKind::Spotlight);
                            st.present();
                        }
                        x if x == b'5' as u16 => {
                            st.session.select_pen_group_tool(ToolKind::Pen);
                            st.present();
                        }
                        x if x == b'6' as u16 => {
                            st.session.select_pen_group_tool(ToolKind::Highlighter);
                            st.present();
                        }
                        x if x == b'2' as u16 => {
                            st.session.select_arrow_group_tool(ToolKind::Polyline);
                            st.present();
                        }
                        x if x == b'3' as u16 => {
                            st.session.select_arrow_group_tool(ToolKind::Arrow);
                            st.present();
                        }
                        x if x == b'8' as u16 => {
                            st.session.select_text_group_tool(ToolKind::Text);
                            st.present();
                        }
                        x if x == VK_OEM_MINUS.0 => {
                            st.session.select_text_group_tool(ToolKind::Watermark);
                            st.present();
                        }
                        _ => {}
                    }
                } else if vk == VK_UP.0 || vk == VK_DOWN.0 {
                    let delta = if vk == VK_UP.0 { 1 } else { -1 };
                    if st.session.canvas.adjust_thickness(delta) {
                        st.present();
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYUP if wparam.0 as u16 == VK_SHIFT.0 => {
            ACTIVE_ANNOT.with(|slot| {
                let Ok(mut b) = slot.try_borrow_mut() else {
                    return;
                };
                if let Some(st) = b.as_mut() {
                    if st.hwnd == hwnd && st.session.shift_down {
                        st.session.shift_down = false;
                    }
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
