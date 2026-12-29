//! Slint 桌面贴图窗口与右键菜单宿主模块。

use crate::settings_ui::bridge::*;

fn premul_bgra_to_slint_image(w: u32, h: u32, premul_bgra: &[u8]) -> slint::Image {
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w == 0 || h == 0 || premul_bgra.len() < expected {
        return slint::Image::default();
    }
    let mut rgba = vec![0u8; expected];
    for (src, dst) in premul_bgra[..expected]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
    {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = src[3];
    }
    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&rgba, w, h);
    slint::Image::from_rgba8_premultiplied(buf)
}

fn resolve_pin_scale(win: &slint::Window, frame_bounds: rustpin_core::PhysicalRect) -> f32 {
    #[cfg(target_os = "windows")]
    if let Some(raw) = native_hwnd(win) {
        return crate::floating_ui::window_scale_factor(HWND(raw as *mut _)).clamp(1.0, 3.0);
    }
    let slint_scale = win.scale_factor();
    if slint_scale > 1.01 {
        slint_scale.clamp(1.0, 3.0)
    } else {
        crate::floating_ui::scale_factor_for_rect(frame_bounds).clamp(1.0, 3.0)
    }
}

fn render_pin_window(win: &PinWindow, st: &crate::pin::PinState, pos: Option<(i32, i32)>) {
    let (img_w, img_h) = st.display_image_size();
    let m = st.metrics();
    let (win_w, win_h, premul) = crate::pin::compose_pin_card_premul(
        &st.frame, img_w, img_h, st.prefs, st.topmost, st.hovered,
    );
    let scale = resolve_pin_scale(win.window(), st.frame.bounds);
    let lw = win_w.max(1) as f32 / scale;
    let lh = win_h.max(1) as f32 / scale;
    win.set_card_image(premul_bgra_to_slint_image(
        win_w as u32,
        win_h as u32,
        &premul,
    ));
    win.set_card_opacity(st.effective_opacity());
    win.set_topmost(st.topmost);
    win.set_win_width(lw);
    win.set_win_height(lh);
    win.set_card_x(m.shadow_x as f32 / scale);
    win.set_card_y(m.shadow_top as f32 / scale);
    win.set_card_w((img_w + m.mat_pad * 2) as f32 / scale);
    win.set_card_h((img_h + m.mat_pad * 2) as f32 / scale);
    if let Some((px, py)) = pos {
        win.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(px, py),
        ));
    }
    #[cfg(target_os = "windows")]
    if let Some(raw) = native_hwnd(win.window()) {
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
        };
        apply_pin_win32_styles(raw);
        let hwnd = HWND(raw as *mut _);
        let mut flags = SWP_NOACTIVATE | SWP_NOZORDER;
        let (x, y) = match pos {
            Some((px, py)) => (px, py),
            None => {
                flags |= SWP_NOMOVE;
                (0, 0)
            }
        };
        win.window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                win_w.max(1) as u32,
                win_h.max(1) as u32,
            )));
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                x,
                y,
                win_w.max(1),
                win_h.max(1),
                flags,
            );
        }
        win.window().request_redraw();
        return;
    }
    win.window()
        .set_size(slint::WindowSize::Logical(slint::LogicalSize::new(lw, lh)));
}

fn resize_pin_centered(win: &PinWindow, st: &crate::pin::PinState) {
    let cur_pos = win.window().position();
    let cur_sz = win.window().size();
    let (img_w, img_h) = st.display_image_size();
    let m = st.metrics();
    let new_w = m.total_w(img_w);
    let new_h = m.total_h(img_h);
    let cx = cur_pos.x + cur_sz.width as i32 / 2;
    let cy = cur_pos.y + cur_sz.height as i32 / 2;
    render_pin_window(win, st, Some((cx - new_w / 2, cy - new_h / 2)));
}

/// 从 Slint `Window` 直接读取底层 Win32 `HWND`（替代脆弱的 `FindWindowW` 按标题查窗）。
#[cfg(target_os = "windows")]
pub(in crate::settings_ui) fn native_hwnd(win: &slint::Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let wh = win.window_handle();
    let handle = wh.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

/// 移除 `winit` 默认保留的标题栏/边框样式并切换为纯 `WS_POPUP`，
/// 避免 Windows 10（尤其 150% 缩放）下 DWM/WGL 按非客户区高度裁切无边框透明窗口底边。
#[cfg(target_os = "windows")]
pub(in crate::settings_ui) fn strip_win32_frame_styles(hwnd: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowLongW, GWL_EXSTYLE, GWL_STYLE, WS_BORDER, WS_CAPTION,
        WS_CLIPSIBLINGS, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
        WS_THICKFRAME,
    };
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let strip_style = WS_CAPTION.0
            | WS_THICKFRAME.0
            | WS_BORDER.0
            | WS_SYSMENU.0
            | WS_MAXIMIZEBOX.0
            | WS_MINIMIZEBOX.0;
        let next_style = (style & !strip_style) | WS_POPUP.0 | WS_CLIPSIBLINGS.0;
        let mut changed = false;
        if next_style != style {
            SetWindowLongW(hwnd, GWL_STYLE, next_style as i32);
            changed = true;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next_ex = ex & !WS_EX_WINDOWEDGE.0;
        if next_ex != ex {
            SetWindowLongW(hwnd, GWL_EXSTYLE, next_ex as i32);
            changed = true;
        }
        changed
    }
}

#[cfg(target_os = "windows")]
pub(in crate::settings_ui) fn apply_pin_win32_styles(hwnd_raw: isize) {
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowLongW, SetWindowPos, GWL_EXSTYLE, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };
    let hwnd = HWND(hwnd_raw as *mut _);
    let mut frame_changed = strip_win32_frame_styles(hwnd);
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next = (ex | WS_EX_TOOLWINDOW.0) & !WS_EX_TRANSPARENT.0;
        if next != ex {
            SetWindowLongW(hwnd, GWL_EXSTYLE, next as i32);
            frame_changed = true;
        }
        if frame_changed {
            // 仅在样式确实变更时刷新非客户区缓存，防止稳态交互闪烁。
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        // 禁用 Windows 11 DWM 默认圆角裁切（DWMWCP_DONOTROUND = 1），避免与贴图/浮条自绘圆角与投影冲突。
        let no_round: u32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(33),
            (&no_round as *const u32).cast::<c_void>(),
            size_of::<u32>() as u32,
        );
    }
}

/// 等待 Slint/winit 创建贴图真实 HWND 后，补齐 Win32 样式并按真实显示器 DPI 锁定 1:1 物理尺寸，
/// 彻底消除 150%/200% 缩放下底部被裁切导致下两角变直角或热区偏移的问题。
#[cfg(target_os = "windows")]
fn schedule_finalize_pin_window(id: u64, init_pos: (i32, i32), attempt: u8) {
    let delay_ms = if attempt == 0 { 1 } else { 16 };
    slint::Timer::single_shot(std::time::Duration::from_millis(delay_ms), move || {
        let done = SLINT_CTX.with(|slot| {
            let borrow = slot.borrow();
            let Some(entry) = borrow.as_ref().and_then(|c| c.pin_wins.get(&id)) else {
                return true;
            };
            let Some(win) = entry.win.upgrade() else {
                return true;
            };
            let Some(h) = native_hwnd(win.window()) else {
                return false;
            };
            apply_pin_win32_styles(h);
            render_pin_window(&win, &entry.state.borrow(), Some(init_pos));
            true
        });
        if !done && attempt < 15 {
            schedule_finalize_pin_window(id, init_pos, attempt + 1);
        }
    });
}

fn hide_pin_menu_on_slint_thread() {
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            *ctx.pin_menu_target.borrow_mut() = None;
            if let Some(menu) = ctx.pin_menu_win.as_ref().and_then(|w| w.upgrade()) {
                let _ = menu.hide();
            }
        }
    });
}

fn close_pin_on_slint_thread(id: u64) {
    let target_matches = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| *ctx.pin_menu_target.borrow())
            == Some(id)
    });
    if target_matches {
        hide_pin_menu_on_slint_thread();
    }
    let removed = SLINT_CTX.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.pin_wins.remove(&id))
    });
    if let Some(entry) = removed {
        let st = entry.state.borrow();
        let m = st.metrics();
        let origin = if let Some(win) = entry.win.upgrade() {
            let pos = win.window().position();
            let _ = win.hide();
            rustpin_core::PhysicalPoint::new(pos.x + m.img_offset_x(), pos.y + m.img_offset_y())
        } else {
            rustpin_core::PhysicalPoint::new(st.frame.bounds.x, st.frame.bounds.y)
        };
        crate::pin::archive_closed_pin(&st.frame, origin);
        crate::pin::unregister_active_pin(id);
        crate::memory::reclaim_after_transient_close();
    }
}

fn request_pin_annotate(id: u64) {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(entry) = borrow.as_ref().and_then(|c| c.pin_wins.get(&id)) else {
            return;
        };
        let st = entry.state.borrow();
        let m = st.metrics();
        let mut frame = st.frame.clone();
        if let Some(win) = entry.win.upgrade() {
            let pos = win.window().position();
            frame.bounds.x = pos.x + m.img_offset_x();
            frame.bounds.y = pos.y + m.img_offset_y();
        }
        if let Err(err) = crate::pin::post_annotation_request(id, frame) {
            error!("failed to request pin annotation: {err}");
        }
    });
}

fn execute_pin_action(id: u64, action: &str) {
    match action {
        "dismiss" => hide_pin_menu_on_slint_thread(),
        "close" => close_pin_on_slint_thread(id),
        "restore_last" => {
            hide_pin_menu_on_slint_thread();
            let _ = crate::pin::restore_last_pin();
        }
        "hide_all" => {
            hide_pin_menu_on_slint_thread();
            let _ = crate::pin::toggle_all_pins_visibility();
        }
        "annotate" => {
            hide_pin_menu_on_slint_thread();
            request_pin_annotate(id);
        }
        "save" => {
            hide_pin_menu_on_slint_thread();
            // 先拷贝帧与圆角参数并立即释放 SLINT_CTX / PinState 借用，避免保存对话框阻塞拖拽、悬停或快捷键。
            let snapshot = SLINT_CTX.with(|slot| {
                let borrow = slot.borrow();
                let entry = borrow.as_ref()?.pin_wins.get(&id)?;
                let st = entry.state.borrow();
                let radius_px = u32::from(st.prefs.corner_radius.min(100)) * 2;
                Some((st.frame.clone(), radius_px))
            });
            if let Some((frame, radius_px)) = snapshot {
                crate::pin::save_pin_async(id, frame, radius_px);
            }
        }
        other => {
            hide_pin_menu_on_slint_thread();
            SLINT_CTX.with(|slot| {
                let mut borrow = slot.borrow_mut();
                let Some(entry) = borrow.as_mut().and_then(|c| c.pin_wins.get_mut(&id)) else {
                    return;
                };
                let Some(win) = entry.win.upgrade() else {
                    return;
                };
                let mut st = entry.state.borrow_mut();
                match other {
                    "copy" => crate::pin::copy_pin(&st),
                    "ocr" => crate::pin::ocr_pin(&st),
                    "qr" => crate::pin::scan_pin_qr(&st),
                    "rotate_cw" => {
                        if let Some(f) = crate::pin::rotate_frame_cw(&st.frame) {
                            st.frame = f;
                            if !st.collapsed {
                                resize_pin_centered(&win, &st);
                            } else {
                                render_pin_window(&win, &st, None);
                            }
                        }
                    }
                    "rotate_ccw" => {
                        if let Some(f) = crate::pin::rotate_frame_ccw(&st.frame) {
                            st.frame = f;
                            if !st.collapsed {
                                resize_pin_centered(&win, &st);
                            } else {
                                render_pin_window(&win, &st, None);
                            }
                        }
                    }
                    "flip_h" => {
                        crate::pin::flip_frame_horizontal(&mut st.frame);
                        render_pin_window(&win, &st, None);
                    }
                    "flip_v" => {
                        crate::pin::flip_frame_vertical(&mut st.frame);
                        render_pin_window(&win, &st, None);
                    }
                    "reset" => {
                        st.scale = 1.0;
                        st.opacity = crate::pin::MAX_PIN_OPACITY;
                        st.collapsed = false;
                        resize_pin_centered(&win, &st);
                    }
                    "topmost" => {
                        st.topmost = !st.topmost;
                        render_pin_window(&win, &st, None);
                        #[cfg(target_os = "windows")]
                        {
                            // Slint 在下一次渲染帧才会把 always-on-top 变化提交给 winit，
                            // 需在其重写 GWL_STYLE 后重新移除默认标题栏/边框样式。
                            let weak = win.as_weak();
                            slint::Timer::single_shot(
                                std::time::Duration::from_millis(16),
                                move || {
                                    if let Some(w) = weak.upgrade() {
                                        if let Some(h) = native_hwnd(w.window()) {
                                            apply_pin_win32_styles(h);
                                        }
                                    }
                                },
                            );
                        }
                    }
                    "collapse" => {
                        st.collapsed = !st.collapsed;
                        render_pin_window(&win, &st, None);
                    }
                    _ => {}
                }
            });
        }
    }
}

fn set_pin_opacity_on_slint_thread(id: u64, pct: u8) {
    let clamped = pct.clamp(crate::pin::MIN_PIN_OPACITY, crate::pin::MAX_PIN_OPACITY);
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(entry) = borrow.as_ref().and_then(|c| c.pin_wins.get(&id)) else {
            return;
        };
        let mut st = entry.state.borrow_mut();
        st.opacity = clamped;
        if let Some(win) = entry.win.upgrade() {
            win.set_card_opacity(st.effective_opacity());
        }
        if let Some(menu) = borrow
            .as_ref()
            .and_then(|c| c.pin_menu_win.as_ref()?.upgrade())
        {
            menu.set_opacity_percent(i32::from(clamped));
        }
    });
}

fn show_pin_menu_on_slint_thread(id: u64, lx: f32, ly: f32) {
    let (screen_x, screen_y, is_topmost, is_collapsed, opacity_pct) = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(entry) = borrow.as_ref().and_then(|c| c.pin_wins.get(&id)) else {
            return (0, 0, true, false, 100);
        };
        let st = entry.state.borrow();
        let (sx, sy) = if let Some(win) = entry.win.upgrade() {
            let pos = win.window().position();
            let scale = win.window().scale_factor().max(1.0);
            (
                pos.x + (lx * scale).round() as i32,
                pos.y + (ly * scale).round() as i32,
            )
        } else {
            (0, 0)
        };
        (sx, sy, st.topmost, st.collapsed, st.opacity)
    });

    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.pin_menu_win.as_ref()?.upgrade())
    });

    let menu = if let Some(m) = existing {
        m
    } else {
        let m = match PinMenuWindow::new() {
            Ok(w) => w,
            Err(err) => {
                error!("创建 PinMenuWindow 失败: {err}");
                return;
            }
        };
        let target_rc = SLINT_CTX.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|ctx| ctx.pin_menu_target.clone())
        });
        let Some(target_rc) = target_rc else {
            return;
        };

        {
            let t_rc = target_rc.clone();
            m.on_action(move |act| {
                let target = *t_rc.borrow();
                if let Some(pin_id) = target {
                    execute_pin_action(pin_id, act.as_str());
                } else {
                    hide_pin_menu_on_slint_thread();
                }
            });
        }
        {
            let t_rc = target_rc.clone();
            m.on_set_opacity(move |pct| {
                if let Some(pin_id) = *t_rc.borrow() {
                    set_pin_opacity_on_slint_thread(pin_id, pct as u8);
                }
            });
        }
        m.window().on_close_requested(|| {
            hide_pin_menu_on_slint_thread();
            slint::CloseRequestResponse::HideWindow
        });

        let weak = m.as_weak();
        SLINT_CTX.with(|slot| {
            if let Some(ctx) = slot.borrow_mut().as_mut() {
                ctx.pin_menu_win = Some(weak);
            }
        });
        m
    };

    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            *ctx.pin_menu_target.borrow_mut() = Some(id);
        }
    });
    menu.set_dark_mode(theme::is_dark());
    sync_palette(&menu.global::<Palette>());
    menu.set_is_topmost(is_topmost);
    menu.set_is_collapsed(is_collapsed);
    menu.set_opacity_percent(i32::from(opacity_pct));
    menu.set_has_history(crate::pin::has_closed_history());
    menu.set_image_tools_open(false);
    menu.window().set_position(slint::WindowPosition::Physical(
        slint::PhysicalPosition::new(screen_x, screen_y),
    ));
    let _ = menu.show();
}

pub(in crate::settings_ui) fn spawn_pin_on_slint_thread(
    id: u64,
    frame: rustpin_core::CapturedFrame,
    prefs: crate::pin::PinPrefs,
) {
    let win = match PinWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 PinWindow 失败: {err}");
            crate::pin::unregister_active_pin(id);
            return;
        }
    };
    let title = format!("RustPin.Pin.{id}");
    win.set_win_title(title.clone().into());

    let m = crate::pin::PinChromeMetrics::for_prefs(prefs);
    let init_x = frame.bounds.x - m.img_offset_x();
    let init_y = frame.bounds.y - m.img_offset_y();
    let state_rc = std::rc::Rc::new(RefCell::new(crate::pin::PinState::new(frame, prefs)));

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_hover_changed(move |hov| {
            let mut st = st_rc.borrow_mut();
            if st.hovered != hov {
                st.hovered = hov;
                if let Some(w) = weak.upgrade() {
                    render_pin_window(&w, &st, None);
                }
            }
        });
    }
    win.on_drag_started(|| {
        hide_pin_menu_on_slint_thread();
    });
    {
        let weak = win.as_weak();
        win.on_drag_moved(move |dx_l, dy_l| {
            if let Some(w) = weak.upgrade() {
                let scale = w.window().scale_factor().max(1.0);
                let dx = (dx_l * scale).round() as i32;
                let dy = (dy_l * scale).round() as i32;
                if dx != 0 || dy != 0 {
                    let cur = w.window().position();
                    w.window().set_position(slint::WindowPosition::Physical(
                        slint::PhysicalPosition::new(cur.x + dx, cur.y + dy),
                    ));
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_double_clicked(move || {
            hide_pin_menu_on_slint_thread();
            match crate::pin::current_prefs().double_click {
                crate::pin::PinDoubleClick::Close => close_pin_on_slint_thread(id),
                crate::pin::PinDoubleClick::Reset => {
                    let mut st = st_rc.borrow_mut();
                    st.scale = 1.0;
                    st.opacity = crate::pin::MAX_PIN_OPACITY;
                    st.collapsed = false;
                    if let Some(w) = weak.upgrade() {
                        resize_pin_centered(&w, &st);
                    }
                }
                crate::pin::PinDoubleClick::None => {}
            }
        });
    }
    win.on_right_clicked(move |lx, ly| {
        show_pin_menu_on_slint_thread(id, lx, ly);
    });
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_wheel_zoom(move |delta_y| {
            if delta_y.abs() < 0.01 {
                return;
            }
            let mut st = st_rc.borrow_mut();
            #[cfg(target_os = "windows")]
            let ctrl = st.ctrl_held
                || unsafe {
                    windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(
                        windows::Win32::UI::Input::KeyboardAndMouse::VK_CONTROL.0 as i32,
                    ) < 0
                };
            #[cfg(not(target_os = "windows"))]
            let ctrl = st.ctrl_held;

            if ctrl {
                let next = if delta_y > 0.0 {
                    st.opacity
                        .saturating_add(crate::pin::PIN_OPACITY_STEP)
                        .min(crate::pin::MAX_PIN_OPACITY)
                } else {
                    st.opacity
                        .saturating_sub(crate::pin::PIN_OPACITY_STEP)
                        .max(crate::pin::MIN_PIN_OPACITY)
                };
                st.opacity = next;
                if let Some(w) = weak.upgrade() {
                    w.set_card_opacity(st.effective_opacity());
                }
            } else if !st.collapsed {
                let factor = if delta_y > 0.0 { 1.1 } else { 1.0 / 1.1 };
                st.scale = (st.scale * factor).clamp(0.2, 5.0);
                if let Some(w) = weak.upgrade() {
                    resize_pin_centered(&w, &st);
                }
            }
        });
    }
    {
        let st_rc = state_rc.clone();
        win.on_modifier_ctrl_changed(move |down| {
            st_rc.borrow_mut().ctrl_held = down;
        });
    }
    win.on_shortcut_pressed(move |key, ctrl, shift| {
        let k = key.as_str();
        if k == "Escape" {
            execute_pin_action(id, "close");
            return;
        }
        if let Some(vk) = crate::settings_ui::settings::settings_helpers::slint_key_to_vk(k) {
            let sc = crate::config::current_system_shortcuts();
            if crate::config::matches_system_key(&sc.copy, vk, ctrl, false, shift) {
                execute_pin_action(id, "copy");
                return;
            }
            if crate::config::matches_system_key(&sc.save, vk, ctrl, false, shift) {
                execute_pin_action(id, "save");
                return;
            }
            if crate::config::matches_system_key(&sc.translate, vk, ctrl, false, shift) {
                execute_pin_action(id, "ocr");
                return;
            }
        }
        match (k, ctrl, shift) {
            ("q" | "Q", false, _) => execute_pin_action(id, "qr"),
            ("e" | "E", false, _) => execute_pin_action(id, "annotate"),
            ("r" | "R", false, true) => execute_pin_action(id, "rotate_ccw"),
            ("r" | "R", false, false) => execute_pin_action(id, "rotate_cw"),
            ("h" | "H", false, _) => execute_pin_action(id, "flip_h"),
            ("v" | "V", false, _) => execute_pin_action(id, "flip_v"),
            ("0", false, _) => execute_pin_action(id, "reset"),
            _ => {}
        }
    });
    win.window().on_close_requested(move || {
        close_pin_on_slint_thread(id);
        slint::CloseRequestResponse::HideWindow
    });

    render_pin_window(&win, &state_rc.borrow(), Some((init_x, init_y)));
    let _ = win.show();
    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.pin_wins.insert(
                id,
                PinSlot {
                    win: weak,
                    state: state_rc,
                },
            );
        }
    });

    #[cfg(target_os = "windows")]
    if let Some(h) = native_hwnd(win.window()) {
        apply_pin_win32_styles(h);
        SLINT_CTX.with(|slot| {
            if let Some(entry) = slot.borrow().as_ref().and_then(|c| c.pin_wins.get(&id)) {
                render_pin_window(&win, &entry.state.borrow(), Some((init_x, init_y)));
            }
        });
    } else {
        schedule_finalize_pin_window(id, (init_x, init_y), 0);
    }
}

pub(in crate::settings_ui) fn replace_pin_frame_on_slint_thread(
    id: u64,
    frame: rustpin_core::CapturedFrame,
) {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(entry) = borrow.as_ref().and_then(|c| c.pin_wins.get(&id)) else {
            return;
        };
        let mut st = entry.state.borrow_mut();
        st.frame = frame;
        if let Some(win) = entry.win.upgrade() {
            if !st.collapsed {
                resize_pin_centered(&win, &st);
            } else {
                render_pin_window(&win, &st, None);
            }
            let _ = win.show();
        }
    });
}

pub(in crate::settings_ui) fn refresh_pin_styles_on_slint_thread(prefs: crate::pin::PinPrefs) {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        for entry in ctx.pin_wins.values() {
            let mut st = entry.state.borrow_mut();
            let old_m = crate::pin::PinChromeMetrics::for_prefs(st.prefs);
            let new_m = crate::pin::PinChromeMetrics::for_prefs(prefs);
            st.prefs = prefs;
            if let Some(win) = entry.win.upgrade() {
                let pos = win.window().position();
                let next_pos = (
                    pos.x + old_m.img_offset_x() - new_m.img_offset_x(),
                    pos.y + old_m.img_offset_y() - new_m.img_offset_y(),
                );
                render_pin_window(&win, &st, Some(next_pos));
            }
        }
    });
}

pub(in crate::settings_ui) fn set_all_pins_hidden_on_slint_thread(hidden: bool) {
    if hidden {
        hide_pin_menu_on_slint_thread();
    }
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        for entry in ctx.pin_wins.values() {
            if let Some(win) = entry.win.upgrade() {
                if hidden {
                    let _ = win.hide();
                } else {
                    let _ = win.show();
                }
            }
        }
    });
}

/// 在系统保存对话框打开期间临时将置顶贴图降至普通窗口层（`HWND_NOTOPMOST`），
/// 避免贴图遮挡保存对话框；对话框关闭后按各贴图当前 `topmost` 状态恢复。
pub(in crate::settings_ui) fn set_pins_topmost_suspended_on_slint_thread(suspend: bool) {
    #[cfg(target_os = "windows")]
    {
        if !suspend && crate::pin::save_dialog_suspend_active() {
            return;
        }
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        };
        let insert_after = if suspend {
            HWND_NOTOPMOST
        } else {
            HWND_TOPMOST
        };
        SLINT_CTX.with(|slot| {
            let borrow = slot.borrow();
            let Some(ctx) = borrow.as_ref() else {
                return;
            };
            for entry in ctx.pin_wins.values() {
                if !entry.state.borrow().topmost {
                    continue;
                }
                if let Some(win) = entry.win.upgrade() {
                    if let Some(raw) = native_hwnd(win.window()) {
                        unsafe {
                            let _ = SetWindowPos(
                                HWND(raw as *mut _),
                                insert_after,
                                0,
                                0,
                                0,
                                0,
                                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                            );
                        }
                    }
                }
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    let _ = suspend;
}
