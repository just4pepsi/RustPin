//! 右下角通知卡片（`ToastCard`）与录屏结果卡片（`RecordResultWindow`）宿主模块。

use slint::ComponentHandle;
use tracing::error;
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::HWND;

use crate::controller_bus::{self, ControllerMsg};
use crate::theme;

#[cfg(target_os = "windows")]
use crate::settings_ui::bridge::native_hwnd;
use crate::settings_ui::bridge::{
    bgra_to_slint_image, sync_palette, Palette, RecordResultWindow, ToastAction, ToastCard,
    ToastRequest, SLINT_CTX,
};

fn ensure_toast_window() -> Option<ToastCard> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.toast.as_ref()?.upgrade())
    });
    if let Some(win) = existing {
        return Some(win);
    }
    let win = match ToastCard::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 ToastCard 失败: {err}");
            return None;
        }
    };
    let action_rc = SLINT_CTX.with(|slot| slot.borrow().as_ref().map(|c| c.toast_action.clone()));
    if let Some(action_rc) = action_rc {
        win.on_card_clicked(move || {
            let act = action_rc.borrow().clone();
            match act {
                ToastAction::RevealFile(path) => {
                    let _ = rustpin_platform::reveal_in_file_manager(&path);
                }
                ToastAction::OpenUpdateSettings => {
                    controller_bus::send(ControllerMsg::OpenUpdateSettings);
                }
                ToastAction::None => {}
            }
            hide_toast_on_slint_thread();
        });
    }
    win.on_update_clicked(|| {
        controller_bus::send(ControllerMsg::OpenUpdateAndStart);
        hide_toast_on_slint_thread();
    });
    win.on_details_clicked(|| {
        controller_bus::send(ControllerMsg::OpenUpdateDetails);
        hide_toast_on_slint_thread();
    });
    win.on_skip_clicked(|| {
        controller_bus::send(ControllerMsg::SkipAvailableUpdate);
        hide_toast_on_slint_thread();
    });
    let action_rc_dismiss =
        SLINT_CTX.with(|slot| slot.borrow().as_ref().map(|c| c.toast_action.clone()));
    if let Some(action_rc_dismiss) = action_rc_dismiss {
        win.on_dismiss_clicked(move || {
            if matches!(*action_rc_dismiss.borrow(), ToastAction::OpenUpdateSettings) {
                controller_bus::send(ControllerMsg::SnoozeAvailableUpdate);
            }
            hide_toast_on_slint_thread();
        });
    } else {
        win.on_dismiss_clicked(hide_toast_on_slint_thread);
    }
    win.on_hover_changed(|hovered| {
        if hovered {
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow().as_ref() {
                    ctx.toast_timer.stop();
                }
            });
        } else {
            restart_toast_timer_on_slint_thread();
        }
    });
    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.toast = Some(weak);
        }
    });
    Some(win)
}

#[cfg(target_os = "windows")]
fn style_toast_hwnd(win: &slint::Window) -> Option<HWND> {
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST,
    };
    let hwnd = HWND(native_hwnd(win)? as *mut _);
    let mut frame_changed = crate::settings_ui::hosts::pin::strip_win32_frame_styles(hwnd);
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let want = ex | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST).0 as isize;
        if want != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
            frame_changed = true;
        }
        if frame_changed {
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
        let no_round: u32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(33),
            (&no_round as *const u32).cast::<c_void>(),
            size_of::<u32>() as u32,
        );
    }
    Some(hwnd)
}

fn restart_toast_timer_on_slint_thread() {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        let ms = ctx.toast_dismiss_ms;
        if ms > 0 {
            ctx.toast_timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(ms as u64),
                hide_toast_on_slint_thread,
            );
        }
    });
}

pub(in crate::settings_ui) fn show_toast_on_slint_thread(req: ToastRequest) {
    let Some(win) = ensure_toast_window() else {
        return;
    };
    let clickable = !matches!(req.action, ToastAction::None);
    let is_update = req.version_tag.is_some();
    win.set_dark_mode(theme::is_dark());
    sync_palette(&win.global::<Palette>());
    win.set_card_title(req.title.into());
    win.set_subtitle(req.subtitle.into());
    win.set_clickable(clickable);
    win.set_is_update(is_update);
    win.set_version_tag(req.version_tag.unwrap_or_default().into());
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            *ctx.toast_action.borrow_mut() = req.action;
            ctx.toast_dismiss_ms = req.dismiss_ms;
        }
    });

    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::HiDpi::GetDpiForSystem;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SetWindowPos, SystemParametersInfoW, HWND_TOPMOST, SM_CXSCREEN,
            SM_CYSCREEN, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_SHOWWINDOW,
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
        };
        let cached = SLINT_CTX.with(|slot| slot.borrow().as_ref().and_then(|c| c.toast_hwnd));
        let scale = if let Some(raw) = cached {
            crate::floating_ui::window_scale_factor(HWND(raw as *mut _)).clamp(1.0, 3.0)
        } else {
            (unsafe { GetDpiForSystem() } as f32 / 96.0).clamp(1.0, 3.0)
        };
        let (lw, lh) = if is_update {
            (368.0, 132.0)
        } else {
            (344.0, 78.0)
        };
        let pw = (lw * scale).round() as i32;
        let ph = (lh * scale).round() as i32;
        let margin = (18.0 * scale).round() as i32;
        let mut work = RECT::default();
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut work as *mut RECT).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
        };
        if !ok {
            work = RECT {
                left: 0,
                top: 0,
                right: unsafe { GetSystemMetrics(SM_CXSCREEN) },
                bottom: unsafe { GetSystemMetrics(SM_CYSCREEN) },
            };
        }
        let x = (work.right - pw - margin).max(work.left);
        let y = (work.bottom - ph - margin).max(work.top);

        // 在首次 show 前就写入物理尺寸与右下角坐标，杜绝窗口闪现或停留在左上角 (0, 0)。
        win.window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                pw.max(1) as u32,
                ph.max(1) as u32,
            )));
        win.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(x, y),
        ));

        let hwnd = if let Some(raw) = cached {
            HWND(raw as *mut _)
        } else {
            let _ = win.show();
            let Some(h) = style_toast_hwnd(win.window()) else {
                return;
            };
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow_mut().as_mut() {
                    ctx.toast_hwnd = Some(h.0 as isize);
                }
            });
            h
        };
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                pw,
                ph,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(monitors) = rustpin_platform::enumerate_monitors() {
            if let Some(m) = monitors
                .iter()
                .find(|m| m.is_primary)
                .or_else(|| monitors.first())
            {
                let lw = if is_update { 368 } else { 344 };
                let lh = if is_update { 132 } else { 78 };
                let x = m.bounds.right() - lw - 18;
                let y = m.bounds.bottom() - lh - 18;
                win.window().set_position(slint::WindowPosition::Physical(
                    slint::PhysicalPosition::new(x, y),
                ));
            }
        }
        let _ = win.show();
    }

    restart_toast_timer_on_slint_thread();
}

pub(in crate::settings_ui) fn hide_toast_on_slint_thread() {
    #[cfg(target_os = "windows")]
    let target = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let ctx = borrow.as_ref()?;
        ctx.toast_timer.stop();
        let win = ctx.toast.as_ref()?.upgrade()?;
        Some((ctx.toast_hwnd, win))
    });
    #[cfg(target_os = "windows")]
    if let Some((hwnd_opt, win)) = target {
        if let Some(r) = hwnd_opt {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    HWND(r as *mut _),
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
            return;
        }
        let _ = win.hide();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let win = SLINT_CTX.with(|slot| {
            let borrow = slot.borrow();
            let ctx = borrow.as_ref()?;
            ctx.toast_timer.stop();
            ctx.toast.as_ref()?.upgrade()
        });
        if let Some(win) = win {
            let _ = win.hide();
        }
    }
}

pub(in crate::settings_ui) fn show_record_result_on_slint_thread(
    result: crate::record_result::RecordResult,
) {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.record_result_win.as_ref()?.upgrade())
    });

    let win = if let Some(w) = existing {
        w
    } else {
        let w = match RecordResultWindow::new() {
            Ok(w) => w,
            Err(err) => {
                error!("创建 RecordResultWindow 失败: {err}");
                return;
            }
        };
        let path_rc = SLINT_CTX.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|ctx| ctx.record_result_path.clone())
        });
        let Some(path_rc) = path_rc else {
            return;
        };

        {
            let p_rc = path_rc.clone();
            w.on_play_clicked(move || {
                if let Some(path) = p_rc.borrow().as_ref() {
                    crate::record_result::play_external(path);
                }
            });
        }
        {
            let weak = w.as_weak();
            let p_rc = path_rc.clone();
            w.on_save_as_clicked(move || {
                let src_opt = p_rc.borrow().clone();
                let Some(src_path) = src_opt else {
                    return;
                };
                let owner = {
                    #[cfg(target_os = "windows")]
                    {
                        weak.upgrade()
                            .and_then(|win| native_hwnd(win.window()))
                            .map_or(
                                rustpin_platform::WindowHandle::NONE,
                                rustpin_platform::WindowHandle::new,
                            )
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        rustpin_platform::WindowHandle::NONE
                    }
                };
                match crate::record_result::prompt_move_recording_as(owner, &src_path) {
                    Ok(Some(new_path)) => {
                        let name = new_path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| new_path.display().to_string());
                        *p_rc.borrow_mut() = Some(new_path);
                        if let Some(win) = weak.upgrade() {
                            win.set_meta_text(format!("已另存为：{name}").into());
                            win.set_meta_is_error(false);
                        }
                        crate::toast::show_pill_success("录屏已另存为".into());
                    }
                    Ok(None) => {}
                    Err(err) => {
                        if let Some(win) = weak.upgrade() {
                            win.set_meta_text(format!("另存为失败：{err}").into());
                            win.set_meta_is_error(true);
                        }
                    }
                }
            });
        }
        {
            let p_rc = path_rc.clone();
            w.on_reveal_clicked(move || {
                if let Some(path) = p_rc.borrow().as_ref() {
                    crate::record_result::reveal_in_explorer(path);
                }
            });
        }
        {
            let weak = w.as_weak();
            let p_rc = path_rc.clone();
            w.on_copy_clicked(move || {
                let path_opt = p_rc.borrow().clone();
                let Some(path) = path_opt else {
                    return;
                };
                if crate::record_result::copy_file_to_clipboard(&path) {
                    if let Some(win) = weak.upgrade() {
                        win.set_thumbnail(slint::Image::default());
                        win.set_has_thumbnail(false);
                        let _ = win.hide();
                    }
                    crate::memory::reclaim_after_transient_close();
                    crate::toast::show_pill_success("已复制到剪贴板".into());
                } else if let Some(win) = weak.upgrade() {
                    win.set_meta_text("复制失败，请用「打开文件夹」".into());
                    win.set_meta_is_error(true);
                }
            });
        }
        {
            let weak = w.as_weak();
            w.on_escape_pressed(move || {
                if let Some(win) = weak.upgrade() {
                    win.set_thumbnail(slint::Image::default());
                    win.set_has_thumbnail(false);
                    let _ = win.hide();
                }
                crate::memory::reclaim_after_transient_close();
            });
        }
        {
            let weak = w.as_weak();
            w.window().on_close_requested(move || {
                if let Some(win) = weak.upgrade() {
                    win.set_thumbnail(slint::Image::default());
                    win.set_has_thumbnail(false);
                }
                crate::memory::reclaim_after_transient_close();
                slint::CloseRequestResponse::HideWindow
            });
        }

        let weak = w.as_weak();
        SLINT_CTX.with(|slot| {
            if let Some(ctx) = slot.borrow_mut().as_mut() {
                ctx.record_result_win = Some(weak);
            }
        });
        w
    };

    let meta = crate::record_result::format_meta(&result);
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            *ctx.record_result_path.borrow_mut() = Some(result.path);
        }
    });
    match result.thumbnail {
        Some((tw, th, bgra)) => {
            win.set_thumbnail(bgra_to_slint_image(tw, th, &bgra));
            win.set_has_thumbnail(true);
        }
        None => {
            win.set_thumbnail(slint::Image::default());
            win.set_has_thumbnail(false);
        }
    }
    let dark = theme::is_dark();
    win.set_dark_mode(dark);
    sync_palette(&win.global::<Palette>());
    win.set_meta_text(meta.into());
    win.set_meta_is_error(false);
    let _ = win.show();
    crate::settings_ui::bridge::apply_window_dark_titlebar(win.window(), dark);
}
