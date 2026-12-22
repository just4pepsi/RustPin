//! Slint 桌面贴图窗口与右键菜单宿主模块。

use super::*;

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

fn render_pin_window(win: &PinWindow, st: &crate::pin::PinState, pos: Option<(i32, i32)>) {
    let (img_w, img_h) = st.display_image_size();
    let m = st.metrics();
    let (win_w, win_h, premul) = crate::pin::compose_pin_card_premul(
        &st.frame,
        img_w,
        img_h,
        st.elevated_card,
        st.topmost,
        st.hovered,
    );
    let scale = win.window().scale_factor().max(1.0);
    win.set_card_image(premul_bgra_to_slint_image(
        win_w as u32,
        win_h as u32,
        &premul,
    ));
    win.set_card_opacity(st.effective_opacity());
    win.set_topmost(st.topmost);
    win.set_card_x(m.shadow_x as f32 / scale);
    win.set_card_y(m.shadow_top as f32 / scale);
    win.set_card_w((img_w + m.mat_pad * 2) as f32 / scale);
    win.set_card_h((img_h + m.mat_pad * 2) as f32 / scale);
    win.window()
        .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
            win_w.max(1) as u32,
            win_h.max(1) as u32,
        )));
    if let Some((px, py)) = pos {
        win.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(px, py),
        ));
    }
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

#[cfg(target_os = "windows")]
pub(super) fn find_pin_hwnd(title: &str) -> Option<isize> {
    use windows::core::HSTRING;
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    let h = unsafe { FindWindowW(None, &HSTRING::from(title)).ok()? };
    (!h.0.is_null()).then_some(h.0 as isize)
}

#[cfg(target_os = "windows")]
pub(super) fn apply_pin_win32_styles(hwnd_raw: isize, click_through: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowLongW, GWL_EXSTYLE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next = if click_through {
            ex | WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0
        } else {
            (ex | WS_EX_TOOLWINDOW.0) & !WS_EX_TRANSPARENT.0
        };
        if next != ex {
            SetWindowLongW(hwnd, GWL_EXSTYLE, next as i32);
        }
    }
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
                    "save" => crate::pin::save_pin(&st),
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
                    }
                    "collapse" => {
                        st.collapsed = !st.collapsed;
                        render_pin_window(&win, &st, None);
                    }
                    "click_through" => {
                        st.click_through = true;
                        st.hovered = false;
                        #[cfg(target_os = "windows")]
                        if let Some(h) = entry.hwnd {
                            apply_pin_win32_styles(h, true);
                        }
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
    menu.set_is_topmost(is_topmost);
    menu.set_is_collapsed(is_collapsed);
    menu.set_opacity_percent(i32::from(opacity_pct));
    menu.set_has_history(crate::pin::has_closed_history());
    menu.window().set_position(slint::WindowPosition::Physical(
        slint::PhysicalPosition::new(screen_x, screen_y),
    ));
    let _ = menu.show();
}

pub(super) fn spawn_pin_on_slint_thread(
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

    let m = crate::pin::PinChromeMetrics::for_style(prefs.elevated_card);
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
        match (k, ctrl, shift) {
            ("Escape", _, _) => execute_pin_action(id, "close"),
            ("c" | "C", true, _) => execute_pin_action(id, "copy"),
            ("s" | "S", true, _) => execute_pin_action(id, "save"),
            ("t" | "T", false, _) => execute_pin_action(id, "ocr"),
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
    #[cfg(target_os = "windows")]
    let hwnd = find_pin_hwnd(&title).inspect(|&h| apply_pin_win32_styles(h, false));

    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.pin_wins.insert(
                id,
                PinSlot {
                    win: weak,
                    state: state_rc,
                    #[cfg(target_os = "windows")]
                    hwnd,
                },
            );
        }
    });
}

pub(super) fn replace_pin_frame_on_slint_thread(id: u64, frame: rustpin_core::CapturedFrame) {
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

pub(super) fn refresh_pin_styles_on_slint_thread(elevated_card: bool) {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        for entry in ctx.pin_wins.values() {
            let mut st = entry.state.borrow_mut();
            let old_m = crate::pin::PinChromeMetrics::for_style(st.elevated_card);
            let new_m = crate::pin::PinChromeMetrics::for_style(elevated_card);
            st.elevated_card = elevated_card;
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

pub(super) fn disable_all_pin_click_through_on_slint_thread() {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        for entry in ctx.pin_wins.values() {
            let mut st = entry.state.borrow_mut();
            if st.click_through {
                st.click_through = false;
                #[cfg(target_os = "windows")]
                if let Some(h) = entry.hwnd {
                    apply_pin_win32_styles(h, false);
                }
                if let Some(win) = entry.win.upgrade() {
                    win.set_card_opacity(st.effective_opacity());
                }
            }
        }
    });
}

pub(super) fn set_all_pins_hidden_on_slint_thread(hidden: bool) {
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
