//! Slint 录屏单排悬浮控制条与选项弹层宿主（含错峰预热与跨窗口同步揭示）。

#[cfg(target_os = "windows")]
use super::stitch_bar::report_stitch_bar_hwnds;
use crate::settings_ui::bridge::*;
#[cfg(target_os = "windows")]
use crate::settings_ui::hosts::pin::{apply_pin_win32_styles, native_hwnd};

// `sync_toolbar_spec` 已统一提升至 `slint_bridge` 以便全套 Slint 窗口共享。

fn report_record_bar_rects() {
    let (bar_rc, popup_rc) = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return (
                rustpin_core::PhysicalRect::default(),
                rustpin_core::PhysicalRect::default(),
            );
        };
        let bar = if ctx.record_bar_shown {
            ctx.record_bar_win
                .as_ref()
                .and_then(|w| w.upgrade())
                .map(|w| {
                    let p = w.window().position();
                    let s = w.window().size();
                    rustpin_core::PhysicalRect::new(p.x, p.y, s.width, s.height)
                })
                .unwrap_or_default()
        } else {
            rustpin_core::PhysicalRect::default()
        };
        let popup = if ctx.record_popup_shown {
            ctx.record_popup_win
                .as_ref()
                .and_then(|w| w.upgrade())
                .map(|w| {
                    let p = w.window().position();
                    let s = w.window().size();
                    rustpin_core::PhysicalRect::new(p.x, p.y, s.width, s.height)
                })
                .unwrap_or_default()
        } else {
            rustpin_core::PhysicalRect::default()
        };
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
        let ev = crate::record_ui::RecordBarEvent::Button {
            kind: kind.to_string(),
            anchor_x,
        };
        if matches!(
            kind.as_str(),
            "delay" | "format" | "fps" | "audio_system" | "audio_mic"
        ) {
            // 选项弹层与双音频开关直接同步分发，消除往返事件循环的延迟。
            crate::record_ui::handle_bar_event(ev);
        } else {
            crate::record_ui::post_bar_event(ev);
        }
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

pub(super) fn ensure_record_popup_window() -> Option<RecordPopupWindow> {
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
                crate::stitch_ui::handle_bar_event(
                    crate::stitch_ui::StitchBarEvent::SelectDirection(idx as usize),
                );
            } else {
                crate::record_ui::handle_bar_event(
                    crate::record_ui::RecordBarEvent::SelectOption {
                        index: idx as usize,
                    },
                );
            }
        }
    });
    win.on_dismiss(|| {
        let is_stitch =
            SLINT_CTX.with(|slot| slot.borrow().as_ref().is_some_and(|c| c.popup_owner_stitch));
        if is_stitch {
            crate::stitch_ui::handle_bar_event(crate::stitch_ui::StitchBarEvent::DismissPopup);
        } else {
            crate::record_ui::handle_bar_event(crate::record_ui::RecordBarEvent::DismissPopup);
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

/// 错峰预热选项弹层窗口的底层 Win32 HWND 与 OpenGL 上下文，待工具栏稳定显现 300ms 后再执行，
/// 既保证首帧零竞争掉帧，又消除首次点击延迟/格式/帧率按钮时的初始化卡顿。
#[cfg(target_os = "windows")]
pub(super) fn schedule_deferred_popup_prewarm() {
    let already_warm = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|ctx| ctx.record_popup_hwnd.is_some() || ctx.record_popup_shown)
    });
    if already_warm {
        return;
    }
    slint::Timer::single_shot(std::time::Duration::from_millis(300), || {
        let should_prewarm = SLINT_CTX.with(|slot| {
            slot.borrow().as_ref().is_some_and(|ctx| {
                (ctx.record_bar_shown || ctx.stitch_bar_shown)
                    && ctx.record_popup_hwnd.is_none()
                    && !ctx.record_popup_shown
            })
        });
        if should_prewarm {
            prewarm_record_popup_window();
        }
    });
}

#[cfg(target_os = "windows")]
fn prewarm_record_popup_window() {
    let already_warm = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|ctx| ctx.record_popup_hwnd.is_some() || ctx.record_popup_shown)
    });
    if already_warm {
        return;
    }
    let Some(popup) = ensure_record_popup_window() else {
        return;
    };
    popup.window().set_position(slint::WindowPosition::Physical(
        slint::PhysicalPosition::new(-32000, -32000),
    ));
    let _ = popup.show();
    schedule_finish_popup_prewarm(0);
}

#[cfg(target_os = "windows")]
fn schedule_finish_popup_prewarm(attempt: u8) {
    let delay_ms = if attempt == 0 { 1 } else { 16 };
    slint::Timer::single_shot(std::time::Duration::from_millis(delay_ms), move || {
        // 先提取句柄并释放 `SLINT_CTX` 借用再调用 `ShowWindow`，防止同步 Win32 消息重入引发 RefCell panic。
        let (done, hide_hwnd) = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let Some(ctx) = borrow.as_mut() else {
                return (true, None);
            };
            let Some(popup) = ctx.record_popup_win.as_ref().and_then(|w| w.upgrade()) else {
                return (true, None);
            };
            let Some(h_raw) = native_hwnd(popup.window()) else {
                return (false, None);
            };
            let hwnd = HWND(h_raw as *mut _);
            hollow_frame::disable_window_transitions(hwnd);
            apply_pin_win32_styles(h_raw);
            ctx.record_popup_hwnd = Some(h_raw);
            let hide = (!ctx.record_popup_shown).then_some(hwnd);
            (true, hide)
        });
        if let Some(hwnd) = hide_hwnd {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
        }
        if !done && attempt < 10 {
            schedule_finish_popup_prewarm(attempt + 1);
        }
    });
}

/// 轻量隐藏选项弹层：Windows 上仅 `SW_HIDE` 保留已初始化的 HWND / OpenGL 上下文。
pub(super) fn dismiss_popup_window_fast() {
    #[cfg(target_os = "windows")]
    let target: Option<(Option<isize>, RecordPopupWindow)> = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        if !ctx.record_popup_shown {
            return None;
        }
        ctx.record_popup_shown = false;
        let popup = ctx.record_popup_win.as_ref()?.upgrade()?;
        let hwnd_raw = ctx
            .record_popup_hwnd
            .or_else(|| native_hwnd(popup.window()));
        if let Some(raw) = hwnd_raw {
            ctx.record_popup_hwnd = Some(raw);
        }
        Some((hwnd_raw, popup))
    });
    #[cfg(target_os = "windows")]
    if let Some((hwnd_raw, popup)) = target {
        if let Some(raw) = hwnd_raw {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    HWND(raw as *mut _),
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
            return;
        }
        let _ = popup.hide();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let popup = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let ctx = borrow.as_mut()?;
            if !ctx.record_popup_shown {
                return None;
            }
            ctx.record_popup_shown = false;
            ctx.record_popup_win.as_ref()?.upgrade()
        });
        if let Some(popup) = popup {
            let _ = popup.hide();
        }
    }
}

/// 一次性解除所有等待同步的镂空边框与原生缩略图遮蔽。
#[cfg(target_os = "windows")]
pub(super) fn reveal_synced_session_visuals() {
    hollow_frame::reveal_all_cloaked_hollow_frames_on_slint_thread();
    SLINT_CTX.with(|slot| {
        if let Some(p) = slot
            .borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.win_stitch_preview.as_mut())
        {
            p.reveal();
        }
    });
}

/// 将无边框悬浮工具栏窗口同步到精确的逻辑/物理尺寸，避免 150%/200% DPI 下底部或右侧被裁切。
pub(super) fn sync_floating_bar_size(
    win: &slint::Window,
    logical_w: f32,
    logical_h: f32,
    #[cfg_attr(not(target_os = "windows"), allow(unused_variables))] hwnd_opt: Option<isize>,
    pos: Option<(i32, i32)>,
    show: bool,
) {
    let lw = logical_w.max(64.0);
    let lh = logical_h.max(36.0);
    #[cfg(target_os = "windows")]
    if let Some(h_raw) = hwnd_opt {
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_SHOWWINDOW,
        };
        let hwnd = HWND(h_raw as *mut _);
        let scale = crate::floating_ui::window_scale_factor(hwnd).clamp(1.0, 3.0);
        let pw = (lw * scale).ceil().max(1.0) as i32;
        let ph = (lh * scale).ceil().max(1.0) as i32;
        // 统一使用物理像素同步 winit 与 Win32 HWND，避免高分屏异步 Logical 缩放引发竞态裁切。
        win.set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
            pw as u32, ph as u32,
        )));
        let mut flags = SWP_NOACTIVATE;
        if show {
            flags |= SWP_SHOWWINDOW;
        }
        let (x, y) = match pos {
            Some((px, py)) => (px, py),
            None => {
                flags |= SWP_NOMOVE;
                (0, 0)
            }
        };
        unsafe {
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, pw, ph, flags);
        }
        return;
    }
    win.set_size(slint::WindowSize::Logical(slint::LogicalSize::new(lw, lh)));
    #[cfg(not(target_os = "windows"))]
    let _ = (pos, show);
}

/// 冷启动路径：等待 Slint/winit 创建真实 HWND 并提交首帧后，缓存句柄、补齐样式并同帧解除蓝框与缩略图遮蔽。
#[cfg(target_os = "windows")]
pub(super) fn schedule_cold_bar_reveal(is_record: bool, attempt: u8) {
    enum ColdBarAction {
        Pending,
        Skip,
        Record(RecordBarWindow, isize),
        Stitch(StitchBarWindow, isize),
    }

    let delay_ms = if attempt == 0 { 1 } else { 16 };
    slint::Timer::single_shot(std::time::Duration::from_millis(delay_ms), move || {
        let action = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let Some(ctx) = borrow.as_mut() else {
                return ColdBarAction::Skip;
            };
            if is_record {
                if !ctx.record_bar_shown {
                    return ColdBarAction::Skip;
                }
                let Some(bar) = ctx.record_bar_win.as_ref().and_then(|w| w.upgrade()) else {
                    return ColdBarAction::Skip;
                };
                let Some(raw) = native_hwnd(bar.window()) else {
                    return ColdBarAction::Pending;
                };
                ctx.record_bar_hwnd = Some(raw);
                ColdBarAction::Record(bar, raw)
            } else {
                if !ctx.stitch_bar_shown {
                    return ColdBarAction::Skip;
                }
                let Some(bar) = ctx.stitch_bar_win.as_ref().and_then(|w| w.upgrade()) else {
                    return ColdBarAction::Skip;
                };
                let Some(raw) = native_hwnd(bar.window()) else {
                    return ColdBarAction::Pending;
                };
                ctx.stitch_bar_hwnd = Some(raw);
                ColdBarAction::Stitch(bar, raw)
            }
        });

        let ready = match action {
            ColdBarAction::Pending => false,
            ColdBarAction::Skip => true,
            ColdBarAction::Record(bar, raw) => {
                let hwnd = HWND(raw as *mut _);
                hollow_frame::disable_window_transitions(hwnd);
                apply_pin_win32_styles(raw);
                sync_floating_bar_size(
                    bar.window(),
                    bar.get_total_w(),
                    bar.get_total_h(),
                    Some(raw),
                    None,
                    false,
                );
                bar.window().request_redraw();
                true
            }
            ColdBarAction::Stitch(bar, raw) => {
                let hwnd = HWND(raw as *mut _);
                hollow_frame::disable_window_transitions(hwnd);
                apply_pin_win32_styles(raw);
                sync_floating_bar_size(
                    bar.window(),
                    bar.get_total_w(),
                    bar.get_total_h(),
                    Some(raw),
                    None,
                    false,
                );
                bar.window().request_redraw();
                true
            }
        };

        if ready || attempt >= 30 {
            reveal_synced_session_visuals();
            if is_record {
                report_record_bar_rects();
            } else {
                report_stitch_bar_hwnds();
            }
            schedule_deferred_popup_prewarm();
        } else {
            schedule_cold_bar_reveal(is_record, attempt + 1);
        }
    });
}

/// 统一呈现录屏/长截图选项弹层：复用常驻预热 HWND，单次 `SetWindowPos` 瞬时定位显现。
pub(super) fn present_popup_window(
    popup: &RecordPopupWindow,
    bar: &slint::Window,
    card_w: f32,
    anchor_x: f32,
    title: &str,
    items: Vec<slint::SharedString>,
    selected_index: i32,
) {
    let scale = bar.scale_factor().max(1.0);
    let bar_pos = bar.position();
    let popup_w_px = ((card_w + 12.0) * scale).round() as i32;
    let popup_h_px = ((items.len() as f32 * 30.0 + 42.0) * scale).round() as i32;
    let px = bar_pos.x + (anchor_x * scale).round() as i32 - popup_w_px / 2;
    let py = (bar_pos.y - popup_h_px - 4).max(8);
    popup.set_dark_mode(theme::is_dark());
    sync_palette(&popup.global::<Palette>());
    popup.set_card_w(card_w);
    popup.set_popup_title(title.into());
    popup.set_items(slint::ModelRc::new(slint::VecModel::from(items)));
    popup.set_selected_index(selected_index);

    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.record_popup_shown = true;
        }
    });

    #[cfg(target_os = "windows")]
    {
        let cached_hwnd = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let ctx = borrow.as_mut()?;
            let raw = ctx
                .record_popup_hwnd
                .or_else(|| native_hwnd(popup.window()));
            if let Some(h) = raw {
                ctx.record_popup_hwnd = Some(h);
            }
            raw
        });
        if let Some(h_raw) = cached_hwnd {
            let hwnd = HWND(h_raw as *mut _);
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                    px,
                    py,
                    popup_w_px.max(1),
                    popup_h_px.max(1),
                    windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE
                        | windows::Win32::UI::WindowsAndMessaging::SWP_SHOWWINDOW,
                );
            }
            popup.window().request_redraw();
            return;
        }
        popup.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(px, py),
        ));
        popup
            .window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                popup_w_px.max(1) as u32,
                popup_h_px.max(1) as u32,
            )));
        let _ = popup.show();
        schedule_finish_popup_prewarm(0);
    }
    #[cfg(not(target_os = "windows"))]
    {
        popup.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(px, py),
        ));
        popup
            .window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                popup_w_px.max(1) as u32,
                popup_h_px.max(1) as u32,
            )));
        let _ = popup.show();
    }
}

pub(in crate::settings_ui) fn show_record_bar_on_slint_thread(
    snap: crate::record_ui::RecordBarSnapshot,
) {
    let (was_shown, _cached_hwnd) = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        if let Some(ctx) = borrow.as_mut() {
            ctx.popup_owner_stitch = false;
            (ctx.record_bar_shown, ctx.record_bar_hwnd)
        } else {
            (false, None)
        }
    });
    let Some(bar) = ensure_record_bar_window() else {
        return;
    };
    bar.set_dark_mode(theme::is_dark());
    sync_palette(&bar.global::<Palette>());
    sync_toolbar_spec(&bar.global::<ToolbarSpec>());
    bar.set_phase(snap.phase);
    bar.set_delay_label(snap.delay_label.into());
    bar.set_format_label(snap.format_label.into());
    bar.set_fps_label(snap.fps_label.into());
    bar.set_system_audio_enabled(snap.system_audio_enabled);
    bar.set_mic_audio_enabled(snap.mic_audio_enabled);
    bar.set_audio_is_gif(snap.audio_is_gif);
    bar.set_show_input_hud(snap.show_input_hud);
    bar.set_annotating(snap.annotating);
    bar.set_active_tool(snap.active_tool.into());
    bar.set_style_bar_open(snap.style_bar_open);
    bar.set_can_undo(snap.can_undo);
    bar.set_has_annotations(snap.has_annotations);
    let visible_slots = crate::config::current_record_toolbar_visible_slots();
    let mut slot_items = Vec::with_capacity(visible_slots.len());
    for (idx, meta) in visible_slots.iter().enumerate() {
        let divider_before = idx > 0 && visible_slots[idx - 1].group != meta.group;
        let action = match meta.key {
            "undo" => "annot_undo",
            "clear" => "annot_clear",
            "pointer" => "tool_pointer",
            "pen" => "tool_pen",
            "shape" => "tool_shape",
            "arrow" => "tool_arrow",
            "polyline" => "tool_polyline",
            "text" => "tool_text",
            "step" => "tool_step",
            "mosaic" => "tool_mosaic",
            "eraser" => "tool_eraser",
            _ => "",
        };
        slot_items.push(RecordBarSlot {
            key: meta.key.into(),
            action: action.into(),
            icon_id: meta.icon_id,
            divider_before,
        });
    }
    bar.set_annot_slots(slint::ModelRc::new(slint::VecModel::from(slot_items)));
    bar.set_timer_text(snap.timer_text.into());
    bar.set_active_popup(snap.active_popup);

    let total_w = bar.get_total_w();
    let total_h = bar.get_total_h();

    if let Some((px, py)) = snap.pos {
        bar.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(px, py),
        ));
    }

    let need_present = !was_shown || snap.pos.is_some();
    if need_present {
        SLINT_CTX.with(|slot| {
            if let Some(ctx) = slot.borrow_mut().as_mut() {
                ctx.record_bar_shown = true;
            }
        });
        #[cfg(target_os = "windows")]
        {
            let hwnd_opt = _cached_hwnd.or_else(|| native_hwnd(bar.window()));
            if let Some(h_raw) = hwnd_opt {
                SLINT_CTX.with(|slot| {
                    if let Some(ctx) = slot.borrow_mut().as_mut() {
                        ctx.record_bar_hwnd = Some(h_raw);
                    }
                });
                let hwnd = HWND(h_raw as *mut _);
                hollow_frame::disable_window_transitions(hwnd);
                apply_pin_win32_styles(h_raw);
                sync_floating_bar_size(bar.window(), total_w, total_h, Some(h_raw), snap.pos, true);
                bar.window().request_redraw();
                reveal_synced_session_visuals();
                schedule_deferred_popup_prewarm();
            } else {
                sync_floating_bar_size(bar.window(), total_w, total_h, None, snap.pos, false);
                let _ = bar.show();
                bar.window().request_redraw();
                schedule_cold_bar_reveal(true, 0);
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            sync_floating_bar_size(bar.window(), total_w, total_h, None, snap.pos, false);
            let _ = bar.show();
            bar.window().request_redraw();
            let _ = ensure_record_popup_window();
        }
    } else {
        #[cfg(target_os = "windows")]
        let hwnd_opt = _cached_hwnd.or_else(|| native_hwnd(bar.window()));
        #[cfg(not(target_os = "windows"))]
        let hwnd_opt = None;
        sync_floating_bar_size(bar.window(), total_w, total_h, hwnd_opt, None, false);
    }

    if !need_present && snap.annotating {
        raise_record_bar_topmost_on_slint_thread();
    }

    if snap.active_popup >= 0 && !snap.popup_items.is_empty() {
        if let Some(popup) = ensure_record_popup_window() {
            let items: Vec<slint::SharedString> =
                snap.popup_items.into_iter().map(Into::into).collect();
            present_popup_window(
                &popup,
                bar.window(),
                snap.popup_card_w,
                snap.popup_anchor_x,
                &snap.popup_title,
                items,
                snap.popup_selected,
            );
        }
    } else {
        dismiss_popup_window_fast();
    }
    report_record_bar_rects();
}

/// 将录屏一体控制条及已展开的选项弹层重新压到 `HWND_TOPMOST` 最顶层（不抢占焦点），
/// 确保在持续绘画态下即使控制条位于录制区域上方，也能随时无缝点击操作。
pub(in crate::settings_ui) fn raise_record_bar_topmost_on_slint_thread() {
    #[cfg(target_os = "windows")]
    {
        let (bar_hwnd, popup_hwnd) = SLINT_CTX.with(|slot| {
            let borrow = slot.borrow();
            let Some(ctx) = borrow.as_ref() else {
                return (None, None);
            };
            let bar = if ctx.record_bar_shown {
                ctx.record_bar_hwnd.or_else(|| {
                    ctx.record_bar_win
                        .as_ref()
                        .and_then(|w| w.upgrade())
                        .and_then(|w| native_hwnd(w.window()))
                })
            } else {
                None
            };
            let popup = if ctx.record_popup_shown && !ctx.popup_owner_stitch {
                ctx.record_popup_hwnd.or_else(|| {
                    ctx.record_popup_win
                        .as_ref()
                        .and_then(|w| w.upgrade())
                        .and_then(|w| native_hwnd(w.window()))
                })
            } else {
                None
            };
            (bar, popup)
        });
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            };
            if let Some(raw) = bar_hwnd {
                let _ = SetWindowPos(
                    HWND(raw as *mut _),
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            if let Some(raw) = popup_hwnd {
                let _ = SetWindowPos(
                    HWND(raw as *mut _),
                    HWND_TOPMOST,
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

pub(in crate::settings_ui) fn hide_record_bar_on_slint_thread() {
    dismiss_popup_window_fast();
    // 必须先释放 `SLINT_CTX` 可变借用再调用 `ShowWindow(SW_HIDE)` / `bar.hide()`：
    // Windows 隐藏当前焦点控制条时会同步向底层标注浮窗派发 `WM_ACTIVATE`，
    // 后者会立即回调 `raise_record_bar_topmost()`，若此时仍持有 `SLINT_CTX` 借用将直接触发 RefCell panic 闪退。
    #[cfg(target_os = "windows")]
    let target: (Option<isize>, Option<RecordBarWindow>) = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return (None, None);
        };
        ctx.record_bar_shown = false;
        let bar = ctx.record_bar_win.as_ref().and_then(|w| w.upgrade());
        let hwnd_raw = ctx
            .record_bar_hwnd
            .or_else(|| bar.as_ref().and_then(|w| native_hwnd(w.window())));
        if let Some(raw) = hwnd_raw {
            ctx.record_bar_hwnd = Some(raw);
        }
        (hwnd_raw, bar)
    });
    #[cfg(target_os = "windows")]
    {
        if let Some(raw) = target.0 {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    HWND(raw as *mut _),
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
            return;
        }
        if let Some(bar) = target.1 {
            let _ = bar.hide();
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let bar = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let ctx = borrow.as_mut()?;
            ctx.record_bar_shown = false;
            ctx.record_bar_win.as_ref()?.upgrade()
        });
        if let Some(bar) = bar {
            let _ = bar.hide();
        }
    }
}
