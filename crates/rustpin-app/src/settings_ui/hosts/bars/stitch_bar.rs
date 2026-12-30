//! Slint 长截图浮动控制条与实时缩略图宿主。

use crate::settings_ui::bridge::*;
#[cfg(target_os = "windows")]
use crate::settings_ui::hosts::pin::{apply_pin_win32_styles, native_hwnd};

use super::record_bar::{
    dismiss_popup_window_fast, ensure_record_popup_window, present_popup_window,
    sync_floating_bar_size,
};
#[cfg(target_os = "windows")]
use super::record_bar::{
    reveal_synced_session_visuals, schedule_cold_bar_reveal, schedule_deferred_popup_prewarm,
};
#[cfg(target_os = "windows")]
use super::stitch_preview::WinStitchPreview;

pub(super) fn report_stitch_bar_hwnds() {
    let bar_rc = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|c| c.stitch_bar_shown)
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
            c.stitch_bar_hwnd
                .or_else(|| {
                    c.stitch_bar_win
                        .as_ref()
                        .and_then(|w| w.upgrade())
                        .and_then(|w| native_hwnd(w.window()))
                })
                .unwrap_or(0),
            c.record_popup_hwnd
                .or_else(|| {
                    c.record_popup_win
                        .as_ref()
                        .and_then(|w| w.upgrade())
                        .and_then(|w| native_hwnd(w.window()))
                })
                .unwrap_or(0),
            c.win_stitch_preview
                .as_ref()
                .map_or(0, WinStitchPreview::hwnd_raw),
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
        let ev = crate::stitch_ui::StitchBarEvent::Button {
            kind: kind.to_string(),
            anchor_x,
        };
        if kind.as_str() == "direction" {
            crate::stitch_ui::handle_bar_event(ev);
        } else {
            crate::stitch_ui::post_bar_event(ev);
        }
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

pub(in crate::settings_ui) fn show_stitch_bar_on_slint_thread(
    snap: crate::stitch_ui::StitchBarSnapshot,
) {
    let (was_shown, _cached_hwnd) = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        if let Some(ctx) = borrow.as_mut() {
            ctx.popup_owner_stitch = true;
            (ctx.stitch_bar_shown, ctx.stitch_bar_hwnd)
        } else {
            (false, None)
        }
    });
    let Some(bar) = ensure_stitch_bar_window() else {
        return;
    };
    bar.set_dark_mode(theme::is_dark());
    sync_palette(&bar.global::<Palette>());
    sync_toolbar_spec(&bar.global::<ToolbarSpec>());
    bar.set_size_label(snap.size_label.into());
    bar.set_is_horizontal(snap.is_horizontal);
    bar.set_auto_scrolling(snap.auto_scrolling);
    bar.set_popup_open(snap.popup_open);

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
                ctx.stitch_bar_shown = true;
            }
        });
        #[cfg(target_os = "windows")]
        {
            let hwnd_opt = _cached_hwnd.or_else(|| native_hwnd(bar.window()));
            if let Some(h_raw) = hwnd_opt {
                SLINT_CTX.with(|slot| {
                    if let Some(ctx) = slot.borrow_mut().as_mut() {
                        ctx.stitch_bar_hwnd = Some(h_raw);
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
                schedule_cold_bar_reveal(false, 0);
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

    if snap.popup_open {
        if let Some(popup) = ensure_record_popup_window() {
            let items: Vec<slint::SharedString> = crate::stitch_ui::DIRECTION_MENU_ITEMS
                .iter()
                .map(|s| (*s).into())
                .collect();
            present_popup_window(
                &popup,
                bar.window(),
                136.0,
                snap.popup_anchor_x,
                "拼接方向",
                items,
                snap.selected_direction,
            );
        }
    } else {
        dismiss_popup_window_fast();
    }
    report_stitch_bar_hwnds();
}

pub(in crate::settings_ui) fn show_stitch_preview_on_slint_thread(
    snap: crate::stitch_ui::StitchPreviewSnapshot,
) {
    let bounds = snap.bounds;
    #[cfg(target_os = "windows")]
    {
        let paint_target = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let ctx = borrow.as_mut()?;
            if ctx.win_stitch_preview.is_none() {
                ctx.win_stitch_preview = WinStitchPreview::create();
            }
            let preview = ctx.win_stitch_preview.as_mut()?;
            if !snap.can_show(preview.excluded_from_capture)
                || !preview.update_pixels(bounds.width, bounds.height, &snap.bgra)
            {
                return None;
            }
            let bar_warm = ctx.stitch_bar_hwnd.is_some();
            let should_reveal = bar_warm || ctx.stitch_bar_shown;
            let just_shown = !preview.visible;
            preview.visible = true;
            if !should_reveal {
                preview.cloaked = true;
            }
            Some((preview.hwnd, just_shown, should_reveal))
        });

        if let Some((hwnd, just_shown, should_reveal)) = paint_target {
            unsafe {
                use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
                use windows::Win32::UI::WindowsAndMessaging::{
                    SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOCOPYBITS,
                    SW_SHOWNOACTIVATE,
                };
                if just_shown {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    bounds.x,
                    bounds.y,
                    bounds.width as i32,
                    bounds.height as i32,
                    SWP_NOACTIVATE | SWP_NOCOPYBITS,
                );
                let _ = InvalidateRect(hwnd, None, false);
                let _ = UpdateWindow(hwnd);
            }
            if should_reveal {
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
            report_stitch_bar_hwnds();
        } else {
            // 切换拼接方向后可能从选区外移到选区内，不能只跳过绘制而留下旧窗口。
            hide_stitch_preview_on_slint_thread();
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        if !snap.can_show(false) {
            hide_stitch_preview_on_slint_thread();
            return;
        }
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
        let preview_was_visible = win.window().is_visible();
        win.set_preview_image(bgra_to_slint_image(bounds.width, bounds.height, &snap.bgra));
        win.window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                bounds.width,
                bounds.height,
            )));
        win.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(bounds.x, bounds.y),
        ));
        if !preview_was_visible {
            let _ = win.show();
            win.window().request_redraw();
        }
        report_stitch_bar_hwnds();
    }
}

fn hide_stitch_preview_on_slint_thread() {
    #[cfg(target_os = "windows")]
    {
        let hwnd = SLINT_CTX.with(|slot| {
            slot.borrow_mut()
                .as_mut()?
                .win_stitch_preview
                .as_mut()?
                .take_hide_hwnd()
        });
        if let Some(hwnd) = hwnd {
            hollow_frame::set_window_cloaked(hwnd, true);
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
        }
    }
    let preview = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()?
            .stitch_preview_win
            .as_ref()?
            .upgrade()
    });
    if let Some(preview) = preview {
        preview.set_preview_image(slint::Image::default());
        let _ = preview.hide();
    }
}

pub(in crate::settings_ui) fn hide_stitch_bar_on_slint_thread() {
    let owner_is_stitch =
        SLINT_CTX.with(|slot| slot.borrow().as_ref().is_some_and(|c| c.popup_owner_stitch));
    if owner_is_stitch {
        dismiss_popup_window_fast();
    }
    hide_stitch_preview_on_slint_thread();
    #[cfg(target_os = "windows")]
    let target = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return (None, None);
        };
        ctx.stitch_bar_shown = false;
        let bar = ctx.stitch_bar_win.as_ref().and_then(|w| w.upgrade());
        let hwnd_raw = ctx
            .stitch_bar_hwnd
            .or_else(|| bar.as_ref().and_then(|w| native_hwnd(w.window())));
        if let Some(raw) = hwnd_raw {
            ctx.stitch_bar_hwnd = Some(raw);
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
            ctx.stitch_bar_shown = false;
            ctx.stitch_bar_win.as_ref()?.upgrade()
        });
        if let Some(bar) = bar {
            let _ = bar.hide();
        }
    }
}
