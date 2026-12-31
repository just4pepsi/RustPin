//! 桌面贴图窗口与右键菜单宿主模块。
//!
//! - Windows 优先使用原生 Win32 + Direct2D + DirectComposition 宿主（[`dcomp`]），
//!   缩放全程仅更新 GPU Visual 变换矩阵与单次原子 `SetWindowPos`，零 OpenGL/DWM 交换链重建；
//! - 非 Windows 或 DirectComposition 不可用时自动回退至 Slint [`PinWindow`] 宿主。

use crate::settings_ui::bridge::*;

#[cfg(target_os = "windows")]
mod dcomp;
#[cfg(target_os = "windows")]
mod dcomp_wndproc;
mod display;
#[cfg(target_os = "windows")]
mod native;
#[cfg(test)]
mod tests;

#[cfg(target_os = "windows")]
pub(in crate::settings_ui) use dcomp::DCompPinWindow;
use display::*;
#[cfg(target_os = "windows")]
pub(in crate::settings_ui) use native::{
    apply_pin_win32_styles, native_hwnd, strip_win32_frame_styles,
};

pub(super) fn hide_pin_menu_on_slint_thread() {
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            *ctx.pin_menu_target.borrow_mut() = None;
            if let Some(menu) = ctx.pin_menu_win.as_ref().and_then(|w| w.upgrade()) {
                let _ = menu.hide();
            }
        }
    });
}

pub(super) fn close_pin_on_slint_thread(id: u64) {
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
        let origin = {
            let rect = st.window_rect();
            match &entry.win {
                #[cfg(target_os = "windows")]
                PinWindowHandle::DComp(win) => {
                    win.hide();
                    rustpin_core::PhysicalPoint::new(
                        rect.x + m.img_offset_x(),
                        rect.y + m.img_offset_y(),
                    )
                }
                PinWindowHandle::Slint(weak) => {
                    if let Some(win) = weak.upgrade() {
                        let _ = win.hide();
                        rustpin_core::PhysicalPoint::new(
                            rect.x + m.img_offset_x(),
                            rect.y + m.img_offset_y(),
                        )
                    } else {
                        rustpin_core::PhysicalPoint::new(st.frame.bounds.x, st.frame.bounds.y)
                    }
                }
            }
        };
        crate::pin::archive_closed_pin(&st.frame, origin);
        crate::pin::unregister_active_pin(id);
        drop(st);
        // drop `entry` 会在释放 SLINT_CTX 借用后销毁底层 HWND。
        drop(entry);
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
        frame.bounds.x = st.window_rect().x + m.img_offset_x();
        frame.bounds.y = st.window_rect().y + m.img_offset_y();
        if let Err(err) = crate::pin::post_annotation_request(id, frame) {
            error!("failed to request pin annotation: {err}");
        }
    });
}

pub(super) fn execute_pin_action(id: u64, action: &str) {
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
            // 先提取句柄与状态引用并释放 `SLINT_CTX` 借用，再调用 Win32/Slint 操作防止重入 panic。
            let pair = SLINT_CTX.with(|slot| {
                let borrow = slot.borrow();
                let entry = borrow.as_ref()?.pin_wins.get(&id)?;
                Some((
                    match &entry.win {
                        #[cfg(target_os = "windows")]
                        PinWindowHandle::DComp(w) => PinWindowHandle::DComp(w.clone()),
                        PinWindowHandle::Slint(w) => PinWindowHandle::Slint(w.clone()),
                    },
                    entry.state.clone(),
                ))
            });
            let Some((handle, st_rc)) = pair else {
                return;
            };
            let mut st = st_rc.borrow_mut();
            match other {
                "copy" => crate::pin::copy_pin(&st),
                "ocr" => crate::pin::ocr_pin(&st),
                "translate" => crate::pin::translate_pin(&st),
                "qr" => crate::pin::scan_pin_qr(&st),
                "rotate_cw" => {
                    if let Some(f) = crate::pin::rotate_frame_cw(&st.frame) {
                        st.frame = f;
                        match &handle {
                            #[cfg(target_os = "windows")]
                            PinWindowHandle::DComp(win) => win.update_content(&st),
                            PinWindowHandle::Slint(weak) => {
                                if let Some(win) = weak.upgrade() {
                                    update_content(&win, &st);
                                }
                            }
                        }
                    }
                }
                "rotate_ccw" => {
                    if let Some(f) = crate::pin::rotate_frame_ccw(&st.frame) {
                        st.frame = f;
                        match &handle {
                            #[cfg(target_os = "windows")]
                            PinWindowHandle::DComp(win) => win.update_content(&st),
                            PinWindowHandle::Slint(weak) => {
                                if let Some(win) = weak.upgrade() {
                                    update_content(&win, &st);
                                }
                            }
                        }
                    }
                }
                "flip_h" => {
                    crate::pin::flip_frame_horizontal(&mut st.frame);
                    match &handle {
                        #[cfg(target_os = "windows")]
                        PinWindowHandle::DComp(win) => {
                            win.update_image(&st);
                            win.apply_rect_fast(&st, false);
                        }
                        PinWindowHandle::Slint(weak) => {
                            if let Some(win) = weak.upgrade() {
                                update_image(&win, &st);
                            }
                        }
                    }
                }
                "flip_v" => {
                    crate::pin::flip_frame_vertical(&mut st.frame);
                    match &handle {
                        #[cfg(target_os = "windows")]
                        PinWindowHandle::DComp(win) => {
                            win.update_image(&st);
                            win.apply_rect_fast(&st, false);
                        }
                        PinWindowHandle::Slint(weak) => {
                            if let Some(win) = weak.upgrade() {
                                update_image(&win, &st);
                            }
                        }
                    }
                }
                "reset" => {
                    st.scale = 1.0;
                    st.opacity = crate::pin::MAX_PIN_OPACITY;
                    st.collapsed = false;
                    match &handle {
                        #[cfg(target_os = "windows")]
                        PinWindowHandle::DComp(win) => {
                            win.update_chrome(&st);
                            win.apply_rect_fast(&st, false);
                        }
                        PinWindowHandle::Slint(weak) => {
                            if let Some(win) = weak.upgrade() {
                                win.set_card_opacity(st.effective_opacity());
                                apply_rect(&win, st.window_rect());
                            }
                        }
                    }
                }
                "topmost" => {
                    st.topmost = !st.topmost;
                    match &handle {
                        #[cfg(target_os = "windows")]
                        PinWindowHandle::DComp(win) => {
                            win.set_topmost(st.topmost);
                            win.commit_chrome_refine(&st);
                        }
                        PinWindowHandle::Slint(weak) => {
                            if let Some(win) = weak.upgrade() {
                                update_style(&win, &st);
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
                        }
                    }
                }
                "collapse" => {
                    st.collapsed = !st.collapsed;
                    match &handle {
                        #[cfg(target_os = "windows")]
                        PinWindowHandle::DComp(win) => {
                            win.update_chrome(&st);
                            win.apply_rect_fast(&st, false);
                        }
                        PinWindowHandle::Slint(weak) => {
                            if let Some(win) = weak.upgrade() {
                                apply_rect(&win, st.window_rect());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn set_pin_opacity_on_slint_thread(id: u64, pct: u8) {
    let clamped = pct.clamp(crate::pin::MIN_PIN_OPACITY, crate::pin::MAX_PIN_OPACITY);
    let target = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let ctx = borrow.as_ref()?;
        let entry = ctx.pin_wins.get(&id)?;
        let mut st = entry.state.borrow_mut();
        st.opacity = clamped;
        let op = st.effective_opacity();
        let menu = ctx.pin_menu_win.as_ref().and_then(|w| w.upgrade());
        let handle = match &entry.win {
            #[cfg(target_os = "windows")]
            PinWindowHandle::DComp(w) => PinWindowHandle::DComp(w.clone()),
            PinWindowHandle::Slint(w) => PinWindowHandle::Slint(w.clone()),
        };
        Some((handle, op, menu))
    });
    if let Some((handle, op, menu)) = target {
        match handle {
            #[cfg(target_os = "windows")]
            PinWindowHandle::DComp(win) => win.set_opacity(op),
            PinWindowHandle::Slint(weak) => {
                if let Some(win) = weak.upgrade() {
                    win.set_card_opacity(op);
                }
            }
        }
        if let Some(menu) = menu {
            menu.set_opacity_percent(i32::from(clamped));
        }
    }
}

pub(super) fn show_pin_menu_at_screen_pos(id: u64, screen_x: i32, screen_y: i32) {
    let Some((is_topmost, is_collapsed, opacity_pct)) = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let entry = borrow.as_ref()?.pin_wins.get(&id)?;
        let st = entry.state.borrow();
        Some((st.topmost, st.collapsed, st.opacity))
    }) else {
        return;
    };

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

fn show_pin_menu_on_slint_thread(id: u64, lx: f32, ly: f32) {
    let pos = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let entry = borrow.as_ref()?.pin_wins.get(&id)?;
        let PinWindowHandle::Slint(weak) = &entry.win else {
            return None;
        };
        let win = weak.upgrade()?;
        let rect = window_physical_rect(win.window());
        let scale = win.window().scale_factor().max(1.0);
        Some((
            rect.x + (lx * scale).round() as i32,
            rect.y + (ly * scale).round() as i32,
        ))
    });
    if let Some((sx, sy)) = pos {
        show_pin_menu_at_screen_pos(id, sx, sy);
    }
}

pub(in crate::settings_ui) fn spawn_pin_on_slint_thread(
    id: u64,
    frame: rustpin_core::CapturedFrame,
    prefs: crate::pin::PinPrefs,
) {
    let state_rc = std::rc::Rc::new(RefCell::new(crate::pin::PinState::new(frame, prefs)));

    #[cfg(target_os = "windows")]
    {
        let created = DCompPinWindow::create(id, &state_rc.borrow());
        if let Some(dcomp_win) = created {
            let dcomp_rc = std::rc::Rc::new(dcomp_win);
            let overlay_active = SLINT_CTX.with(|slot| {
                let mut borrow = slot.borrow_mut();
                let Some(ctx) = borrow.as_mut() else {
                    return false;
                };
                ctx.pin_wins.insert(
                    id,
                    PinSlot {
                        win: PinWindowHandle::DComp(dcomp_rc.clone()),
                        state: state_rc,
                    },
                );
                ctx.overlay_slot.is_some()
            });
            // 截图翻译浮层期间贴出的对照原图不抢占蒙层焦点；常规 F3 贴图立即获取焦点以支持直按 Esc 关闭。
            if overlay_active {
                dcomp_rc.show();
            } else {
                dcomp_rc.show_and_focus();
            }
            return;
        }
    }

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

    win.on_drag_started(|| {
        hide_pin_menu_on_slint_thread();
    });
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_drag_moved(move |dx_l, dy_l| {
            if let Some(w) = weak.upgrade() {
                let scale = w.window().scale_factor().max(1.0);
                let dx = (dx_l * scale).round() as i32;
                let dy = (dy_l * scale).round() as i32;
                if dx != 0 || dy != 0 {
                    let mut rect = window_physical_rect(w.window());
                    rect.x += dx;
                    rect.y += dy;
                    st_rc.borrow_mut().moved_to(rect);
                    w.window()
                        .set_position(slint::PhysicalPosition::new(rect.x, rect.y));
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
                        w.set_card_opacity(st.effective_opacity());
                        apply_rect(&w, st.window_rect());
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
        let timer = slint::Timer::default();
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
            } else if st.zoom_by(delta_y) && !timer.running() {
                // 同一帧内的滚轮事件只累计目标倍率。定时器不重启，持续滚动时也能及时显示。
                let weak = weak.clone();
                let state = st_rc.clone();
                timer.start(
                    slint::TimerMode::SingleShot,
                    std::time::Duration::from_millis(16),
                    move || {
                        if let Some(win) = weak.upgrade() {
                            let rect = state.borrow().window_rect();
                            if window_physical_rect(win.window()) != rect {
                                apply_rect(&win, rect);
                            }
                        }
                    },
                );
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
            if crate::config::matches_system_key(&sc.ocr, vk, ctrl, false, shift) {
                execute_pin_action(id, "ocr");
                return;
            }
            if crate::config::matches_system_key(&sc.translate, vk, ctrl, false, shift) {
                execute_pin_action(id, "translate");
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

    update_content(&win, &state_rc.borrow());
    let _ = win.show();
    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.pin_wins.insert(
                id,
                PinSlot {
                    win: PinWindowHandle::Slint(weak),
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
                apply_rect(&win, entry.state.borrow().window_rect());
            }
        });
    } else {
        schedule_finalize_pin_window(id, 0);
    }
}

pub(in crate::settings_ui) fn replace_pin_frame_on_slint_thread(
    id: u64,
    frame: rustpin_core::CapturedFrame,
) {
    let pair = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let entry = borrow.as_ref()?.pin_wins.get(&id)?;
        Some((
            match &entry.win {
                #[cfg(target_os = "windows")]
                PinWindowHandle::DComp(w) => PinWindowHandle::DComp(w.clone()),
                PinWindowHandle::Slint(w) => PinWindowHandle::Slint(w.clone()),
            },
            entry.state.clone(),
        ))
    });
    if let Some((handle, st_rc)) = pair {
        let mut st = st_rc.borrow_mut();
        st.frame = frame;
        match handle {
            #[cfg(target_os = "windows")]
            PinWindowHandle::DComp(win) => {
                win.update_content(&st);
                win.show();
            }
            PinWindowHandle::Slint(weak) => {
                if let Some(win) = weak.upgrade() {
                    update_content(&win, &st);
                    let _ = win.show();
                }
            }
        }
    }
}

pub(in crate::settings_ui) fn refresh_pin_styles_on_slint_thread(prefs: crate::pin::PinPrefs) {
    let items: Vec<_> = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return Vec::new();
        };
        ctx.pin_wins
            .values()
            .map(|entry| {
                (
                    match &entry.win {
                        #[cfg(target_os = "windows")]
                        PinWindowHandle::DComp(w) => PinWindowHandle::DComp(w.clone()),
                        PinWindowHandle::Slint(w) => PinWindowHandle::Slint(w.clone()),
                    },
                    entry.state.clone(),
                )
            })
            .collect()
    });
    for (handle, st_rc) in items {
        let mut st = st_rc.borrow_mut();
        let radius_changed = st.prefs.corner_radius != prefs.corner_radius;
        st.prefs = prefs;
        match handle {
            #[cfg(target_os = "windows")]
            PinWindowHandle::DComp(win) => {
                if radius_changed {
                    win.update_image(&st);
                }
                win.update_chrome(&st);
                win.apply_rect_fast(&st, false);
            }
            PinWindowHandle::Slint(weak) => {
                if let Some(win) = weak.upgrade() {
                    if radius_changed {
                        update_image(&win, &st);
                    }
                    update_style(&win, &st);
                    apply_rect(&win, st.window_rect());
                }
            }
        }
    }
}

pub(in crate::settings_ui) fn set_all_pins_hidden_on_slint_thread(hidden: bool) {
    if hidden {
        hide_pin_menu_on_slint_thread();
    }
    let handles: Vec<PinWindowHandle> = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return Vec::new();
        };
        ctx.pin_wins
            .values()
            .map(|entry| match &entry.win {
                #[cfg(target_os = "windows")]
                PinWindowHandle::DComp(w) => PinWindowHandle::DComp(w.clone()),
                PinWindowHandle::Slint(w) => PinWindowHandle::Slint(w.clone()),
            })
            .collect()
    });
    for handle in handles {
        match handle {
            #[cfg(target_os = "windows")]
            PinWindowHandle::DComp(win) => {
                if hidden {
                    win.hide();
                } else {
                    win.show();
                }
            }
            PinWindowHandle::Slint(weak) => {
                if let Some(win) = weak.upgrade() {
                    if hidden {
                        let _ = win.hide();
                    } else {
                        let _ = win.show();
                    }
                }
            }
        }
    }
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
        let hwnds: Vec<isize> = SLINT_CTX.with(|slot| {
            let borrow = slot.borrow();
            let Some(ctx) = borrow.as_ref() else {
                return Vec::new();
            };
            ctx.pin_wins
                .values()
                .filter_map(|entry| {
                    if !entry.state.borrow().topmost {
                        return None;
                    }
                    match &entry.win {
                        PinWindowHandle::DComp(win) => Some(win.hwnd_raw()),
                        PinWindowHandle::Slint(weak) => {
                            let w = weak.upgrade()?;
                            native_hwnd(w.window())
                        }
                    }
                })
                .collect()
        });
        for raw in hwnds {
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
    #[cfg(not(target_os = "windows"))]
    let _ = suspend;
}
