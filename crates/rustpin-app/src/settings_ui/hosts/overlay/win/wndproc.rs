//! Windows GDI 蒙层窗口过程（WM_PAINT 脏区提交与鼠键/IME 消息派发）与单测。

use std::sync::{Arc, Mutex};

use rustpin_core::{PhysicalPoint, PhysicalRect};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, BitBlt, EndPaint, PAINTSTRUCT, SRCCOPY};
use windows::Win32::UI::Input::Ime::{
    ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow, CFS_POINT, COMPOSITIONFORM,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, HTCLIENT, WM_CAPTURECHANGED, WM_CHAR, WM_ERASEBKGND, WM_HOTKEY,
    WM_IME_SETCONTEXT, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS,
    WM_SYSKEYDOWN, WM_XBUTTONDOWN,
};

use super::refresh::stop_live_refresh;
use super::types::*;
use super::{apply_overlay_effects, invalidate_overlay_windows};
use crate::overlay::{OverlayKey, OverlayShared};
use crate::settings_ui::bridge::*;

fn lookup_hwnd_context(
    hwnd: HWND,
) -> Option<(u64, usize, PhysicalRect, Arc<Mutex<OverlayShared>>)> {
    SLINT_CTX.with(|ctx_slot| {
        let borrow = ctx_slot.try_borrow().ok()?;
        let ctx = borrow.as_ref()?;
        let slot = ctx.overlay_slot.as_ref()?;
        let entry = slot.entries.iter().find(|e| e.win.hwnd == hwnd)?;
        let id = slot.shared.lock().ok()?.id;
        Some((
            id,
            entry.monitor_index,
            entry.bounds,
            Arc::clone(&slot.shared),
        ))
    })
}

fn handle_paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };

    let paint_plan = SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.try_borrow_mut().ok()?;
        let ctx = borrow.as_mut()?;
        let slot = ctx.overlay_slot.as_mut()?;
        let entry = slot.entries.iter_mut().find(|e| e.win.hwnd == hwnd)?;

        let was_self = entry.win.self_invalidated;
        let force_full = entry.win.force_full_blit;
        entry.win.self_invalidated = false;
        entry.win.force_full_blit = false;

        let dib = entry.win.dib.as_mut()?;
        let (mem_dc, dib_w, dib_h) = (dib.mem_dc, dib.width as i32, dib.height as i32);

        let blit =
            slot.shared.lock().ok().and_then(|mut g| {
                g.render_monitor_into_bgra(entry.monitor_index, dib.as_bytes_mut())
            });

        let (full_blit, dirty_rects) = match blit {
            Some(b) => (!was_self || force_full || b.full_redraw, b.dirty_rects),
            None => (true, Vec::new()),
        };
        Some((mem_dc, dib_w, dib_h, full_blit, dirty_rects))
    });

    if let Some((mem_dc, dib_w, dib_h, full_blit, dirty_rects)) = paint_plan {
        unsafe {
            if full_blit {
                let x = ps.rcPaint.left.clamp(0, dib_w);
                let y = ps.rcPaint.top.clamp(0, dib_h);
                let r = ps.rcPaint.right.clamp(x, dib_w);
                let b = ps.rcPaint.bottom.clamp(y, dib_h);
                if r > x && b > y {
                    let _ = BitBlt(hdc, x, y, r - x, b - y, mem_dc, x, y, SRCCOPY);
                }
            } else {
                for rect in &dirty_rects {
                    let x = rect.x.clamp(0, dib_w);
                    let y = rect.y.clamp(0, dib_h);
                    let r = rect.right().clamp(x, dib_w);
                    let b = rect.bottom().clamp(y, dib_h);
                    if r > x && b > y {
                        let _ = BitBlt(hdc, x, y, r - x, b - y, mem_dc, x, y, SRCCOPY);
                    }
                }
            }
        }
    }

    unsafe {
        let _ = EndPaint(hwnd, &ps);
    }
}

fn decode_wm_char(code_unit: u16) -> Option<char> {
    // 支持 UTF-16 代理对（Emoji 与扩展区汉字）。
    SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.try_borrow_mut().ok()?;
        let slot = borrow.as_mut()?.overlay_slot.as_mut()?;
        if (0xD800..=0xDBFF).contains(&code_unit) {
            slot.pending_high_surrogate = Some(code_unit);
            return None;
        }
        if (0xDC00..=0xDFFF).contains(&code_unit) {
            let hi = slot.pending_high_surrogate.take()? as u32;
            let lo = code_unit as u32;
            let cp = 0x10000 + (((hi - 0xD800) << 10) | (lo - 0xDC00));
            return char::from_u32(cp);
        }
        slot.pending_high_surrogate = None;
        char::from_u32(u32::from(code_unit))
    })
}

fn point_from_lparam(bounds: PhysicalRect, lparam: LPARAM) -> PhysicalPoint {
    let lx = (lparam.0 & 0xFFFF) as i16 as i32;
    let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    PhysicalPoint::new(bounds.x + lx, bounds.y + ly)
}

pub(super) unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            handle_paint(hwnd);
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                if let Some((_, _, _, shared)) = lookup_hwnd_context(hwnd) {
                    if let Ok(guard) = shared.lock() {
                        apply_win32_cursor(guard.cursor_for_current());
                        return LRESULT(1);
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let Some((id, monitor_index, bounds, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let pt = point_from_lparam(bounds, lparam);
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let (effects, cursor) = match shared.lock() {
                Ok(mut g) if !g.is_finished() => {
                    let e = g.pointer_move(monitor_index, pt, shift);
                    (e, g.cursor_for_current())
                }
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            apply_win32_cursor(cursor);
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            let Some((id, monitor_index, bounds, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let _ = SetFocus(hwnd);
            if msg == WM_LBUTTONDOWN {
                SetCapture(hwnd);
            }
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            if msg == WM_MBUTTONDOWN {
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                let effects = match shared.lock() {
                    Ok(mut g) if !g.is_finished() => g.dispatch_system_mouse(
                        rustpin_platform::MouseButtonKey::Middle,
                        ctrl,
                        alt,
                        shift,
                    ),
                    _ => return LRESULT(0),
                };
                apply_overlay_effects(id, effects);
                return LRESULT(0);
            }
            let button = if msg == WM_LBUTTONDOWN { 0 } else { 1 };
            let pt = point_from_lparam(bounds, lparam);
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => g.pointer_down(monitor_index, pt, button, shift),
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_XBUTTONDOWN => {
            let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let xbtn = ((wparam.0 >> 16) & 0xFFFF) as u16;
            let mouse_btn = match xbtn {
                1 => rustpin_platform::MouseButtonKey::X1,
                2 => rustpin_platform::MouseButtonKey::X2,
                _ => return LRESULT(0),
            };
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => {
                    g.dispatch_system_mouse(mouse_btn, ctrl, alt, shift)
                }
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(1)
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            if msg == WM_LBUTTONUP && GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
            let Some((id, _, bounds, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let button = match msg {
                WM_LBUTTONUP => 0,
                WM_RBUTTONUP => 1,
                _ => 2,
            };
            let pt = point_from_lparam(bounds, lparam);
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => g.pointer_up(pt, button, shift),
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let Some((id, _, bounds, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let pt = point_from_lparam(bounds, lparam);
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => g.double_click(pt),
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16;
            if delta == 0 {
                return LRESULT(0);
            }
            let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let (dx, dy) = if msg == WM_MOUSEHWHEEL {
                (-(delta as f32), 0.0)
            } else {
                (0.0, delta as f32)
            };
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => g.wheel_scroll(dx, dy, ctrl, shift),
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_IME_SETCONTEXT => {
            // 非文字输入态清空 ISC_SHOWUI* 标志，避免第三方/微软输入法显示状态条或候选框。
            let next_lparam = if is_overlay_ime_enabled(hwnd) {
                lparam
            } else {
                LPARAM(0)
            };
            DefWindowProcW(hwnd, msg, wparam, next_lparam)
        }
        WM_SETFOCUS => {
            if !is_overlay_ime_enabled(hwnd) {
                force_hwnd_ime_english(hwnd);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_IME_STARTCOMPOSITION => {
            // 将中文输入法候选框精确定位至当前文字标注或水印输入框下方。
            if let Some((_, monitor_index, _, shared)) = lookup_hwnd_context(hwnd) {
                let target = shared.lock().ok().and_then(|g| g.ime_target(monitor_index));
                if let Some((px, py, ph)) = target {
                    let himc = ImmGetContext(hwnd);
                    if !himc.0.is_null() {
                        let cf = COMPOSITIONFORM {
                            dwStyle: CFS_POINT,
                            ptCurrentPos: POINT {
                                x: px,
                                y: py + ph as i32 + 4,
                            },
                            ..Default::default()
                        };
                        let _ = ImmSetCompositionWindow(himc, &cf);
                        let _ = ImmReleaseContext(hwnd, himc);
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CHAR => {
            let Some(ch) = decode_wm_char((wparam.0 & 0xFFFF) as u16) else {
                return LRESULT(0);
            };
            // 控制字符（Enter/Backspace/Esc/Tab 等）统一在 WM_KEYDOWN 处理，避免重复触发。
            if ch < ' ' {
                return LRESULT(0);
            }
            let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let suppressed = take_suppress_next_ime_history_char();
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => {
                    if g.is_text_input_active() {
                        g.key_down(OverlayKey::Char(ch), false, shift)
                    } else if !suppressed && !ctrl && !alt {
                        // 兜底处理未携带物理扫描码的虚拟键盘或输入法直出中文逗号/句号。
                        let Some(mapped_vk) = ime_history_char_to_vk(ch) else {
                            return LRESULT(0);
                        };
                        if let Some(sys_eff) =
                            g.dispatch_system_key(u32::from(mapped_vk), false, false, shift)
                        {
                            sys_eff
                        } else {
                            g.key_down(OverlayKey::Char(ch), false, shift)
                        }
                    } else {
                        return LRESULT(0);
                    }
                }
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 == HOTKEY_ESC_OVERLAY as usize => {
            let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => g.key_down(OverlayKey::Escape, ctrl, shift),
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            set_suppress_next_ime_history_char(false);
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let vk = wparam.0 as u16;
            let (effects, resolved_from_ime) = match shared.lock() {
                Ok(mut g) if !g.is_finished() => {
                    let effective_vk = if msg == WM_KEYDOWN && !g.is_text_input_active() {
                        resolve_ime_history_vk(hwnd, vk, lparam)
                    } else {
                        vk
                    };
                    let resolved = effective_vk != vk;
                    if let Some(sys_eff) =
                        g.dispatch_system_key(u32::from(effective_vk), ctrl, alt, shift)
                    {
                        (sys_eff, resolved)
                    } else if msg == WM_SYSKEYDOWN {
                        return LRESULT(0);
                    } else {
                        // 文字输入态下仅在按下 Ctrl 时拦截字母/数字键，其余可打印字符交由 WM_CHAR 上屏（兼容中文输入法与 Shift 符号）。
                        let allow_printable = ctrl || !g.is_text_input_active();
                        let Some(key) = map_vk_key(effective_vk, allow_printable) else {
                            return LRESULT(0);
                        };
                        (g.key_down(key, ctrl, shift), resolved)
                    }
                }
                _ => return LRESULT(0),
            };
            // 若本次由 `VK_PROCESSKEY` 还原触发但未结束会话（如先取消实时刷新或命中改绑系统快捷键），
            // 抑制紧随其后的 `WM_CHAR('，'/'。')`，防止单次按键重复触发。
            if resolved_from_ime && !effects.finish {
                set_suppress_next_ime_history_char(true);
            }
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_KEYUP if wparam.0 as u16 == VK_SHIFT.0 => {
            let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let changed = match shared.lock() {
                Ok(mut g) if !g.is_finished() => g.key_up(OverlayKey::Shift),
                _ => false,
            };
            if changed {
                invalidate_overlay_windows(id);
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED | WM_KILLFOCUS => {
            if let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) {
                let was_held = shared
                    .lock()
                    .ok()
                    .is_some_and(|mut g| g.finish_refresh_hold());
                if was_held {
                    stop_live_refresh(id);
                    invalidate_overlay_windows(id);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::super::types::{ime_history_char_to_vk, resolve_ime_history_vk_from};
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_OEM_COMMA, VK_OEM_PERIOD, VK_PROCESSKEY};

    #[test]
    fn ime_history_char_maps_chinese_comma_and_period() {
        assert_eq!(ime_history_char_to_vk('，'), Some(VK_OEM_COMMA.0));
        assert_eq!(ime_history_char_to_vk('。'), Some(VK_OEM_PERIOD.0));
        assert_eq!(ime_history_char_to_vk('．'), Some(VK_OEM_PERIOD.0));
        assert_eq!(ime_history_char_to_vk(','), None);
        assert_eq!(ime_history_char_to_vk('.'), None);
        assert_eq!(ime_history_char_to_vk('《'), None);
    }

    #[test]
    fn resolve_ime_history_vk_prefers_imm_then_scancode_fallback() {
        let proc_vk = VK_PROCESSKEY.0;
        assert_eq!(
            resolve_ime_history_vk_from(proc_vk, u32::from(VK_OEM_COMMA.0), 0),
            VK_OEM_COMMA.0
        );
        assert_eq!(
            resolve_ime_history_vk_from(proc_vk, u32::from(proc_vk), u32::from(VK_OEM_COMMA.0)),
            VK_OEM_COMMA.0
        );
        assert_eq!(
            resolve_ime_history_vk_from(proc_vk, 0, u32::from(VK_OEM_PERIOD.0)),
            VK_OEM_PERIOD.0
        );
        // 非逗号/句号按键不应被改写，保留 VK_PROCESSKEY。
        assert_eq!(
            resolve_ime_history_vk_from(proc_vk, b'A' as u32, b'A' as u32),
            proc_vk
        );
        // 非 VK_PROCESSKEY 保持原样。
        assert_eq!(resolve_ime_history_vk_from(b'W' as u16, 0, 0), b'W' as u16);
    }
}
