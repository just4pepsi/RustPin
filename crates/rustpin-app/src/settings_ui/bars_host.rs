//! Slint 录屏与长截图浮动控制条宿主模块。

#[cfg(target_os = "windows")]
use super::pin_host::{apply_pin_win32_styles, native_hwnd};
use super::*;

/// 将 Rust `theme::ToolbarTheme` 单一配置源同步到 Slint 全局 `ToolbarSpec`（1x 逻辑像素，由 Slint 按窗口 DPI 自动缩放）。
fn sync_toolbar_spec(spec: &ToolbarSpec<'_>) {
    let t = theme::ToolbarTheme::for_scale(1.0);
    spec.set_icon_size(t.icon_size);
    spec.set_btn_size(t.btn_size as f32);
    spec.set_pad_x(t.pad_x as f32);
    spec.set_pad_y(t.pad_y as f32);
    spec.set_gap(t.gap as f32);
    spec.set_grip_w(t.grip_w as f32);
    spec.set_bar_h(t.bar_h as f32);
    spec.set_bar_radius(t.bar_radius);
    spec.set_btn_radius(t.btn_radius);
    spec.set_chip_h(t.chip_h as f32);
}

fn report_record_bar_rects() {
    let (bar_rc, popup_rc) = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return (
                rustpin_core::PhysicalRect::default(),
                rustpin_core::PhysicalRect::default(),
            );
        };
        let bar = ctx
            .record_bar_win
            .as_ref()
            .and_then(|w| w.upgrade())
            .map(|w| {
                let p = w.window().position();
                let s = w.window().size();
                rustpin_core::PhysicalRect::new(p.x, p.y, s.width, s.height)
            })
            .unwrap_or_default();
        let popup = ctx
            .record_popup_win
            .as_ref()
            .and_then(|w| w.upgrade())
            .filter(|w| w.window().is_visible())
            .map(|w| {
                let p = w.window().position();
                let s = w.window().size();
                rustpin_core::PhysicalRect::new(p.x, p.y, s.width, s.height)
            })
            .unwrap_or_default();
        (bar, popup)
    });
    crate::record_ui::post_bar_event(crate::record_ui::RecordBarEvent::BarRectChanged {
        bar: bar_rc,
        popup: popup_rc,
    });
}

fn ensure_record_bar_window() -> Option<RecordBarWindow> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.record_bar_win.as_ref()?.upgrade())
    });
    if let Some(w) = existing {
        return Some(w);
    }
    let win = match RecordBarWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 RecordBarWindow 失败: {err}");
            return None;
        }
    };
    sync_toolbar_spec(&win.global::<ToolbarSpec>());
    win.on_btn_clicked(|kind, anchor_x| {
        crate::record_ui::post_bar_event(crate::record_ui::RecordBarEvent::Button {
            kind: kind.to_string(),
            anchor_x,
        });
    });
    win.on_drag_started(|| {
        crate::record_ui::post_bar_event(crate::record_ui::RecordBarEvent::DismissPopup);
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
                    report_record_bar_rects();
                }
            }
        });
    }
    win.on_escape_pressed(|| {
        crate::record_ui::post_bar_event(crate::record_ui::RecordBarEvent::Escape);
    });
    win.window().on_close_requested(|| {
        crate::record_ui::post_bar_event(crate::record_ui::RecordBarEvent::Escape);
        slint::CloseRequestResponse::HideWindow
    });

    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.record_bar_win = Some(weak);
        }
    });
    Some(win)
}

fn ensure_record_popup_window() -> Option<RecordPopupWindow> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.record_popup_win.as_ref()?.upgrade())
    });
    if let Some(w) = existing {
        return Some(w);
    }
    let win = match RecordPopupWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 RecordPopupWindow 失败: {err}");
            return None;
        }
    };
    win.on_select_item(|idx| {
        if idx >= 0 {
            let is_stitch =
                SLINT_CTX.with(|slot| slot.borrow().as_ref().is_some_and(|c| c.popup_owner_stitch));
            if is_stitch {
                crate::stitch_ui::post_bar_event(
                    crate::stitch_ui::StitchBarEvent::SelectDirection(idx as usize),
                );
            } else {
                crate::record_ui::post_bar_event(crate::record_ui::RecordBarEvent::SelectOption {
                    index: idx as usize,
                });
            }
        }
    });
    win.on_dismiss(|| {
        let is_stitch =
            SLINT_CTX.with(|slot| slot.borrow().as_ref().is_some_and(|c| c.popup_owner_stitch));
        if is_stitch {
            crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::DismissPopup);
        } else {
            crate::record_ui::post_bar_event(crate::record_ui::RecordBarEvent::DismissPopup);
        }
    });
    win.window().on_close_requested(|| {
        let is_stitch =
            SLINT_CTX.with(|slot| slot.borrow().as_ref().is_some_and(|c| c.popup_owner_stitch));
        if is_stitch {
            crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::DismissPopup);
        } else {
            crate::record_ui::post_bar_event(crate::record_ui::RecordBarEvent::DismissPopup);
        }
        slint::CloseRequestResponse::HideWindow
    });

    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.record_popup_win = Some(weak);
        }
    });
    Some(win)
}

pub(super) fn show_record_bar_on_slint_thread(snap: crate::record_ui::RecordBarSnapshot) {
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.popup_owner_stitch = false;
        }
    });
    let Some(bar) = ensure_record_bar_window() else {
        return;
    };
    bar.set_dark_mode(theme::is_dark());
    bar.set_phase(snap.phase);
    bar.set_delay_label(snap.delay_label.into());
    bar.set_format_label(snap.format_label.into());
    bar.set_fps_label(snap.fps_label.into());
    bar.set_audio_enabled(snap.audio_enabled);
    bar.set_audio_is_gif(snap.audio_is_gif);
    bar.set_show_input_hud(snap.show_input_hud);
    bar.set_timer_text(snap.timer_text.into());
    bar.set_active_popup(snap.active_popup);
    let bar_already_visible = bar.window().is_visible();
    if let Some((px, py)) = snap.pos {
        bar.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(px, py),
        ));
    }
    // 仅在工具栏首次/重新显示时调用 show 与 Win32 样式设置，避免切换选项弹层时反复触发重绘卡顿。
    if !bar_already_visible || snap.pos.is_some() {
        #[cfg(target_os = "windows")]
        if let Some(h) = native_hwnd(bar.window()) {
            hollow_frame_host::disable_window_transitions(HWND(h as *mut _));
        }
        let _ = bar.show();
        #[cfg(target_os = "windows")]
        if let Some(h) = native_hwnd(bar.window()) {
            hollow_frame_host::disable_window_transitions(HWND(h as *mut _));
            apply_pin_win32_styles(h);
        }
        // 预热选项弹层窗口，消除首次点击延迟/格式/帧率时的上下文初始化卡顿。
        let _ = ensure_record_popup_window();
    }

    if snap.active_popup >= 0 && !snap.popup_items.is_empty() {
        if let Some(popup) = ensure_record_popup_window() {
            let items: Vec<slint::SharedString> =
                snap.popup_items.into_iter().map(Into::into).collect();
            let scale = bar.window().scale_factor().max(1.0);
            let bar_pos = bar.window().position();
            let popup_w_px = ((snap.popup_card_w + 12.0) * scale).round() as i32;
            let popup_h_px = ((items.len() as f32 * 30.0 + 42.0) * scale).round() as i32;
            let px = bar_pos.x + (snap.popup_anchor_x * scale).round() as i32 - popup_w_px / 2;
            let py = (bar_pos.y - popup_h_px - 4).max(8);
            let popup_was_visible = popup.window().is_visible();
            popup.set_dark_mode(theme::is_dark());
            popup.set_card_w(snap.popup_card_w);
            popup.set_popup_title(snap.popup_title.into());
            popup.set_items(slint::ModelRc::new(slint::VecModel::from(items)));
            popup.set_selected_index(snap.popup_selected);
            #[cfg(target_os = "windows")]
            if popup_was_visible {
                if let Some(h) = native_hwnd(popup.window()) {
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                            HWND(h as *mut _),
                            windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                            px,
                            py,
                            popup_w_px,
                            popup_h_px,
                            windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE
                                | windows::Win32::UI::WindowsAndMessaging::SWP_SHOWWINDOW,
                        );
                    }
                }
            } else {
                popup.window().set_position(slint::WindowPosition::Physical(
                    slint::PhysicalPosition::new(px, py),
                ));
                if let Some(h) = native_hwnd(popup.window()) {
                    hollow_frame_host::disable_window_transitions(HWND(h as *mut _));
                }
                let _ = popup.show();
                if let Some(h) = native_hwnd(popup.window()) {
                    hollow_frame_host::disable_window_transitions(HWND(h as *mut _));
                    apply_pin_win32_styles(h);
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = popup_was_visible;
                popup.window().set_position(slint::WindowPosition::Physical(
                    slint::PhysicalPosition::new(px, py),
                ));
                let _ = popup.show();
            }
        }
    } else {
        SLINT_CTX.with(|slot| {
            if let Some(popup) = slot
                .borrow()
                .as_ref()
                .and_then(|c| c.record_popup_win.as_ref()?.upgrade())
            {
                let _ = popup.hide();
            }
        });
    }
    report_record_bar_rects();
}

pub(super) fn hide_record_bar_on_slint_thread() {
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            if let Some(popup) = ctx.record_popup_win.as_ref().and_then(|w| w.upgrade()) {
                let _ = popup.hide();
            }
            if let Some(bar) = ctx.record_bar_win.as_ref().and_then(|w| w.upgrade()) {
                let _ = bar.hide();
            }
        }
    });
}

fn report_stitch_bar_hwnds() {
    let bar_rc = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|c| c.stitch_bar_win.as_ref()?.upgrade())
            .map(|w| {
                let p = w.window().position();
                let s = w.window().size();
                rustpin_core::PhysicalRect::new(p.x, p.y, s.width, s.height)
            })
            .unwrap_or_default()
    });
    #[cfg(target_os = "windows")]
    let (bar_hwnd, popup_hwnd, preview_hwnd) = SLINT_CTX.with(|slot| {
        let b = slot.borrow();
        let Some(c) = b.as_ref() else {
            return (0, 0, 0);
        };
        (
            c.stitch_bar_win
                .as_ref()
                .and_then(|w| w.upgrade())
                .and_then(|w| native_hwnd(w.window()))
                .unwrap_or(0),
            c.record_popup_win
                .as_ref()
                .and_then(|w| w.upgrade())
                .and_then(|w| native_hwnd(w.window()))
                .unwrap_or(0),
            c.stitch_preview_win
                .as_ref()
                .and_then(|w| w.upgrade())
                .and_then(|w| native_hwnd(w.window()))
                .unwrap_or(0),
        )
    });
    #[cfg(not(target_os = "windows"))]
    let (bar_hwnd, popup_hwnd, preview_hwnd) = (0, 0, 0);
    crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::HwndsChanged {
        bar: bar_rc,
        bar_hwnd,
        popup_hwnd,
        preview_hwnd,
    });
}

fn ensure_stitch_bar_window() -> Option<StitchBarWindow> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.stitch_bar_win.as_ref()?.upgrade())
    });
    if let Some(w) = existing {
        return Some(w);
    }
    let win = match StitchBarWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 StitchBarWindow 失败: {err}");
            return None;
        }
    };
    sync_toolbar_spec(&win.global::<ToolbarSpec>());
    win.on_btn_clicked(|kind, anchor_x| {
        crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::Button {
            kind: kind.to_string(),
            anchor_x,
        });
    });
    win.on_drag_started(|| {
        crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::DragStarted);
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
                    report_stitch_bar_hwnds();
                }
            }
        });
    }
    win.on_drag_ended(|| {
        crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::DragEnded);
    });
    win.on_escape_pressed(|| {
        crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::Escape);
    });
    win.window().on_close_requested(|| {
        crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::Escape);
        slint::CloseRequestResponse::HideWindow
    });

    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.stitch_bar_win = Some(weak);
        }
    });
    Some(win)
}

pub(super) fn show_stitch_bar_on_slint_thread(snap: crate::stitch_ui::StitchBarSnapshot) {
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.popup_owner_stitch = true;
        }
    });
    let Some(bar) = ensure_stitch_bar_window() else {
        return;
    };
    bar.set_dark_mode(theme::is_dark());
    bar.set_size_label(snap.size_label.into());
    bar.set_is_horizontal(snap.is_horizontal);
    bar.set_auto_scrolling(snap.auto_scrolling);
    bar.set_popup_open(snap.popup_open);
    if let Some((px, py)) = snap.pos {
        bar.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(px, py),
        ));
    }
    #[cfg(target_os = "windows")]
    if let Some(h) = native_hwnd(bar.window()) {
        hollow_frame_host::disable_window_transitions(HWND(h as *mut _));
    }
    let _ = bar.show();
    #[cfg(target_os = "windows")]
    if let Some(h) = native_hwnd(bar.window()) {
        hollow_frame_host::disable_window_transitions(HWND(h as *mut _));
        apply_pin_win32_styles(h);
    }

    if snap.popup_open {
        if let Some(popup) = ensure_record_popup_window() {
            let items: Vec<slint::SharedString> = crate::stitch_ui::DIRECTION_MENU_ITEMS
                .iter()
                .map(|s| (*s).into())
                .collect();
            let scale = bar.window().scale_factor().max(1.0);
            let bar_pos = bar.window().position();
            let card_w = 136.0f32;
            let popup_w_px = ((card_w + 12.0) * scale).round() as i32;
            let popup_h_px = ((items.len() as f32 * 30.0 + 42.0) * scale).round() as i32;
            let px = bar_pos.x + (snap.popup_anchor_x * scale).round() as i32 - popup_w_px / 2;
            let py = (bar_pos.y - popup_h_px - 4).max(8);
            popup.set_dark_mode(theme::is_dark());
            popup.set_card_w(card_w);
            popup.set_popup_title("拼接方向".into());
            popup.set_items(slint::ModelRc::new(slint::VecModel::from(items)));
            popup.set_selected_index(snap.selected_direction);
            popup.window().set_position(slint::WindowPosition::Physical(
                slint::PhysicalPosition::new(px, py),
            ));
            #[cfg(target_os = "windows")]
            if let Some(h) = native_hwnd(popup.window()) {
                hollow_frame_host::disable_window_transitions(HWND(h as *mut _));
            }
            let _ = popup.show();
            #[cfg(target_os = "windows")]
            if let Some(h) = native_hwnd(popup.window()) {
                hollow_frame_host::disable_window_transitions(HWND(h as *mut _));
                apply_pin_win32_styles(h);
            }
        }
    } else {
        SLINT_CTX.with(|slot| {
            if let Some(popup) = slot
                .borrow()
                .as_ref()
                .and_then(|c| c.record_popup_win.as_ref()?.upgrade())
            {
                let _ = popup.hide();
            }
        });
    }
    report_stitch_bar_hwnds();
}

pub(super) fn show_stitch_preview_on_slint_thread(snap: crate::stitch_ui::StitchPreviewSnapshot) {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.stitch_preview_win.as_ref()?.upgrade())
    });
    let win = if let Some(w) = existing {
        w
    } else {
        let w = match StitchPreviewWindow::new() {
            Ok(w) => w,
            Err(err) => {
                error!("创建 StitchPreviewWindow 失败: {err}");
                return;
            }
        };
        let weak = w.as_weak();
        SLINT_CTX.with(|slot| {
            if let Some(ctx) = slot.borrow_mut().as_mut() {
                ctx.stitch_preview_win = Some(weak);
            }
        });
        w
    };
    win.set_preview_image(bgra_to_slint_image(snap.width, snap.height, &snap.bgra));
    win.window()
        .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
            snap.width.max(1),
            snap.height.max(1),
        )));
    win.window().set_position(slint::WindowPosition::Physical(
        slint::PhysicalPosition::new(snap.x, snap.y),
    ));
    #[cfg(target_os = "windows")]
    if let Some(h) = native_hwnd(win.window()) {
        hollow_frame_host::disable_window_transitions(HWND(h as *mut _));
    }
    let _ = win.show();
    #[cfg(target_os = "windows")]
    if let Some(h) = native_hwnd(win.window()) {
        hollow_frame_host::disable_window_transitions(HWND(h as *mut _));
        apply_pin_win32_styles(h);
    }
    report_stitch_bar_hwnds();
}

pub(super) fn hide_stitch_bar_on_slint_thread() {
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            if ctx.popup_owner_stitch {
                if let Some(popup) = ctx.record_popup_win.as_ref().and_then(|w| w.upgrade()) {
                    let _ = popup.hide();
                }
            }
            if let Some(bar) = ctx.stitch_bar_win.as_ref().and_then(|w| w.upgrade()) {
                let _ = bar.hide();
            }
            if let Some(preview) = ctx.stitch_preview_win.as_ref().and_then(|w| w.upgrade()) {
                preview.set_preview_image(slint::Image::default());
                let _ = preview.hide();
            }
        }
    });
}
