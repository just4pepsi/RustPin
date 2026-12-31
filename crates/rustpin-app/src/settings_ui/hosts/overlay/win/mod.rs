//! Windows 专属无边框置顶 GDI 蒙层宿主（CreateDIBSection + 脏区 BitBlt 窗口池）。

mod refresh;
mod types;
mod wndproc;

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tracing::{error, info};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetUpdateRect, InvalidateRect, UpdateWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, RegisterHotKey, ReleaseCapture, SetFocus, UnregisterHotKey, HOT_KEY_MODIFIERS,
    VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, SetForegroundWindow, SetWindowDisplayAffinity, SetWindowPos, ShowWindow,
    HWND_TOPMOST, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOW,
    SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
};

use self::refresh::{start_live_refresh, stop_live_refresh};
use self::types::*;
pub(in crate::settings_ui) use self::types::{OverlaySlot, PooledOverlayWindow};
use crate::overlay::{notify_controller_done, OverlayEffects, OverlayShared};
use crate::settings_ui::bridge::*;

/// 隐藏当前 GDI 蒙层窗口并归还复用池（零黑屏、零闪烁、不销毁窗口与 DIB）。
fn recycle_overlay_slot(mut slot: OverlaySlot) {
    slot.ocr_anim_timer.stop();
    slot.refresh_timer.stop();
    slot.refresh_tip_timer.stop();
    if let Some(worker) = slot.refresh_worker.take() {
        worker
            .stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if slot.refresh_active {
        for entry in &slot.entries {
            unsafe {
                let _ = SetWindowDisplayAffinity(entry.win.hwnd, WDA_NONE);
            }
        }
        slot.refresh_active = false;
    }
    if let Some(hwnd) = slot.esc_hotkey_hwnd.take() {
        unsafe {
            let _ = UnregisterHotKey(hwnd, HOTKEY_ESC_OVERLAY);
        }
    }
    let captured = unsafe { GetCapture() };
    let mut recycled = Vec::with_capacity(slot.entries.len());
    for mut entry in std::mem::take(&mut slot.entries) {
        if !captured.0.is_null() && captured == entry.win.hwnd {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        let restore_mode = entry.win.saved_ime_mode;
        unsafe {
            let _ = ShowWindow(entry.win.hwnd, SW_HIDE);
        }
        entry.win.set_ime_enabled(false);
        if let Some(mode) = restore_mode {
            restore_hwnd_ime_mode(entry.win.hwnd, mode);
        }
        entry.win.self_invalidated = false;
        entry.win.force_full_blit = false;
        recycled.push(entry.win);
    }
    SLINT_CTX.with(|ctx_slot| {
        if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
            ctx.overlay_pool.extend(recycled);
        }
    });
}

/// 为当前会话的所有显示器标记异步脏区重绘（由 Windows 自动合并至显示器刷新率）。
pub(super) fn invalidate_overlay_windows(id: u64) {
    let flags = SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        let slot = ctx.overlay_slot.as_mut()?;
        let (anim, want_tip) = {
            let guard = slot.shared.lock().ok()?;
            if guard.id != id || guard.is_finished() {
                return None;
            }
            (
                guard.is_ocr_anim_active(),
                guard.wants_refresh_tooltip_delay(),
            )
        };
        for entry in &mut slot.entries {
            if !entry.win.self_invalidated {
                unsafe {
                    let mut existing = RECT::default();
                    if GetUpdateRect(entry.win.hwnd, Some(&mut existing), false).as_bool() {
                        entry.win.force_full_blit = true;
                    }
                    let _ = InvalidateRect(entry.win.hwnd, None, false);
                }
                entry.win.self_invalidated = true;
            }
        }
        Some((anim, want_tip))
    });
    if let Some((active, want_tip)) = flags {
        update_ocr_anim_timer(id, active);
        update_refresh_tip_timer(id, want_tip);
    }
}

fn update_refresh_tip_timer(id: u64, want_delay: bool) {
    SLINT_CTX.with(|ctx_slot| {
        let borrow = ctx_slot.borrow();
        let Some(slot) = borrow.as_ref().and_then(|ctx| ctx.overlay_slot.as_ref()) else {
            return;
        };
        if !slot.shared.lock().is_ok_and(|g| g.id == id) {
            return;
        }
        if want_delay {
            if !slot.refresh_tip_timer.running() {
                slot.refresh_tip_timer.start(
                    slint::TimerMode::SingleShot,
                    Duration::from_millis(450),
                    move || {
                        let shown = SLINT_CTX.with(|c| {
                            c.borrow()
                                .as_ref()
                                .and_then(|ctx| ctx.overlay_slot.as_ref())
                                .and_then(|s| {
                                    s.shared.lock().ok().map(|mut g| {
                                        g.id == id && g.show_refresh_tooltip_if_hovered()
                                    })
                                })
                                .unwrap_or(false)
                        });
                        if shown {
                            invalidate_overlay_windows(id);
                        }
                    },
                );
            }
        } else if slot.refresh_tip_timer.running() {
            slot.refresh_tip_timer.stop();
        }
    });
}

fn update_ocr_anim_timer(id: u64, active: bool) {
    SLINT_CTX.with(|ctx_slot| {
        let borrow = ctx_slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        let Some(slot) = ctx.overlay_slot.as_ref() else {
            return;
        };
        if !slot.shared.lock().is_ok_and(|g| g.id == id) {
            return;
        }
        if active {
            if !slot.ocr_anim_timer.running() {
                slot.ocr_anim_timer.start(
                    slint::TimerMode::Repeated,
                    Duration::from_millis(16),
                    move || {
                        let ticked = SLINT_CTX.with(|c| {
                            c.borrow()
                                .as_ref()
                                .and_then(|ctx| ctx.overlay_slot.as_ref())
                                .and_then(|s| {
                                    s.shared
                                        .lock()
                                        .ok()
                                        .map(|mut g| (g.id == id, g.tick_ocr_anim()))
                                })
                                .is_some_and(|(same, t)| same && t)
                        });
                        if ticked {
                            invalidate_overlay_windows(id);
                        } else {
                            update_ocr_anim_timer(id, false);
                        }
                    },
                );
            }
        } else if slot.ocr_anim_timer.running() {
            slot.ocr_anim_timer.stop();
        }
    });
}

/// 将本次翻译蒙层期间贴出的原图窗口保持在蒙层之上（不抢占键盘焦点），便于对照查看。
fn raise_overlay_pins_above(id: u64) {
    let hwnds: Vec<HWND> = SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return Vec::new();
        };
        let Some(slot) = ctx.overlay_slot.as_mut() else {
            return Vec::new();
        };
        if !slot.shared.lock().is_ok_and(|g| g.id == id) {
            return Vec::new();
        }
        slot.overlay_pinned_ids
            .retain(|pid| ctx.pin_wins.contains_key(pid));
        slot.overlay_pinned_ids
            .iter()
            .filter_map(|pid| {
                ctx.pin_wins
                    .get(pid)
                    .and_then(|p| match &p.win {
                        PinWindowHandle::DComp(win) => Some(win.hwnd_raw()),
                        PinWindowHandle::Slint(weak) => {
                            let w = weak.upgrade()?;
                            crate::settings_ui::hosts::pin::native_hwnd(w.window())
                        }
                    })
                    .map(|raw| HWND(raw as *mut _))
            })
            .collect()
    });
    for hwnd in hwnds {
        unsafe {
            let _ = SetWindowPos(
                hwnd,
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

/// 根据当前是否处于文字输入态，在释放 `SLINT_CTX` 借用后同步所有蒙层窗口的 IME 挂载状态。
fn sync_overlay_ime_enabled(id: u64) {
    let plan = SLINT_CTX.with(|ctx_slot| {
        let borrow = ctx_slot.borrow();
        let ctx = borrow.as_ref()?;
        let slot = ctx.overlay_slot.as_ref()?;
        let want_ime = {
            let guard = slot.shared.lock().ok()?;
            if guard.id != id || guard.is_finished() {
                return None;
            }
            guard.is_text_input_active()
        };
        let ops: Vec<(
            HWND,
            windows::Win32::UI::Input::Ime::HIMC,
            Option<ImeModeSnapshot>,
        )> = slot
            .entries
            .iter()
            .filter(|e| e.win.ime_enabled != want_ime && !e.win.hwnd.0.is_null())
            .map(|e| (e.win.hwnd, e.win.saved_himc, e.win.saved_ime_mode))
            .collect();
        (!ops.is_empty()).then_some((want_ime, ops))
    });
    let Some((want_ime, ops)) = plan else {
        return;
    };
    let mut updates = Vec::with_capacity(ops.len());
    for (hwnd, saved, mode) in ops {
        let (next_saved, next_mode) = apply_hwnd_ime_state(hwnd, saved, mode, want_ime);
        updates.push((hwnd, next_saved, next_mode));
    }
    let ime_targets = SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.borrow_mut();
        let Some(slot) = borrow.as_mut().and_then(|c| c.overlay_slot.as_mut()) else {
            return Vec::new();
        };
        let Ok(guard) = slot.shared.lock() else {
            return Vec::new();
        };
        if guard.id != id {
            return Vec::new();
        }
        let mut list = Vec::with_capacity(updates.len());
        for (hwnd, next_saved, next_mode) in updates {
            if let Some(entry) = slot.entries.iter_mut().find(|e| e.win.hwnd == hwnd) {
                entry.win.saved_himc = next_saved;
                entry.win.saved_ime_mode = next_mode;
                entry.win.ime_enabled = want_ime;
                let target = want_ime
                    .then(|| guard.ime_target_with_font(entry.monitor_index))
                    .flatten();
                list.push((hwnd, target));
            }
        }
        list
    });
    // 必须在更新 `ime_enabled` 并释放 `SLINT_CTX` 借用后再通知系统恢复/隐藏 IME UI，
    // 否则先前 WM_SETFOCUS 时被清空的 `ISC_SHOWUIALL` 标志不会被 Windows 重新下发，导致候选框与拼音串完全不显示。
    for (hwnd, target) in ime_targets {
        notify_hwnd_ime_context(hwnd, want_ime, target);
    }
}

pub(super) fn apply_overlay_effects(id: u64, effects: OverlayEffects) {
    if let Some(url) = effects.open_url {
        open_url(&url);
    }
    if let Some(frame) = effects.pin_frame {
        if let Ok(pin_id) = crate::pin::spawn_pin_window_with_id(frame) {
            SLINT_CTX.with(|ctx_slot| {
                if let Some(slot) = ctx_slot
                    .borrow_mut()
                    .as_mut()
                    .and_then(|c| c.overlay_slot.as_mut())
                {
                    if slot.shared.lock().is_ok_and(|g| g.id == id) {
                        slot.overlay_pinned_ids.push(pin_id);
                    }
                }
            });
            slint::Timer::single_shot(Duration::from_millis(30), move || {
                raise_overlay_pins_above(id);
            });
        }
    }
    if effects.finish {
        finish_overlay_on_slint_thread(id);
        return;
    }
    if effects.start_refresh {
        start_live_refresh(id);
    } else if effects.stop_refresh {
        stop_live_refresh(id);
    }
    sync_overlay_ime_enabled(id);
    invalidate_overlay_windows(id);
    raise_overlay_pins_above(id);
}

pub(super) fn finish_overlay_on_slint_thread(id: u64) {
    let removed = SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        let matches = ctx
            .overlay_slot
            .as_ref()
            .is_some_and(|s| s.shared.lock().is_ok_and(|g| g.id == id));
        if matches {
            ctx.overlay_slot.take()
        } else {
            None
        }
    });
    let Some(slot) = removed else {
        return;
    };
    let should_notify = slot
        .shared
        .lock()
        .ok()
        .is_some_and(|mut g| g.take_done_notification());
    recycle_overlay_slot(slot);
    if should_notify {
        notify_controller_done();
    }
}

pub(in crate::settings_ui) fn close_overlay_on_slint_thread(id: u64) {
    let removed = SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        let matches = ctx
            .overlay_slot
            .as_ref()
            .is_some_and(|s| s.shared.lock().is_ok_and(|g| g.id == id));
        if matches {
            ctx.overlay_slot.take()
        } else {
            None
        }
    });
    if let Some(slot) = removed {
        recycle_overlay_slot(slot);
    }
}

pub(in crate::settings_ui) fn wake_overlay_on_slint_thread(id: u64) {
    let changed = SLINT_CTX.with(|ctx_slot| {
        let borrow = ctx_slot.borrow();
        let ctx = borrow.as_ref()?;
        let slot = ctx.overlay_slot.as_ref()?;
        let mut guard = slot.shared.lock().ok()?;
        if guard.id != id || guard.is_finished() {
            return None;
        }
        Some(guard.drain_async_results())
    });
    if changed == Some(true) {
        invalidate_overlay_windows(id);
    }
}

/// 60s 完全空闲巡检调用：释放池中隐藏窗口的 DIB 像素缓冲以降低常驻内存。
pub(in crate::settings_ui) fn release_idle_overlay_buffers_on_slint_thread() {
    SLINT_CTX.with(|ctx_slot| {
        if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
            if ctx.overlay_slot.is_none() {
                for entry in &mut ctx.overlay_pool {
                    entry.release_idle_buffer();
                }
            }
        }
    });
}

pub(in crate::settings_ui) fn open_overlay_on_slint_thread(shared: Arc<Mutex<OverlayShared>>) {
    let t0 = Instant::now();
    let (count, focus_idx) = match shared.lock() {
        Ok(g) => {
            if g.is_finished() {
                return;
            }
            (g.monitor_count(), g.initial_focus_monitor)
        }
        Err(_) => return,
    };

    // 在激活蒙层前先读取前景窗口的键盘布局与输入法中英文模式，防止英文状态下截图被切回中文。
    let prev_fg = unsafe { GetForegroundWindow() };
    sync_thread_layout_from_hwnd(prev_fg);
    let prev_ime_mode = read_hwnd_ime_mode(prev_fg);

    // 先归还可能残留的旧会话窗口。
    let prev = SLINT_CTX.with(|ctx_slot| {
        ctx_slot
            .borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.overlay_slot.take())
    });
    if let Some(old) = prev {
        recycle_overlay_slot(old);
    }

    let mut pooled = SLINT_CTX.with(|ctx_slot| {
        ctx_slot
            .borrow_mut()
            .as_mut()
            .map(|ctx| std::mem::take(&mut ctx.overlay_pool))
            .unwrap_or_default()
    });
    let reused_count = pooled.len().min(count);

    let mut active_entries = Vec::with_capacity(count);
    for idx in 0..count {
        let Some((bounds, _)) = shared.lock().ok().and_then(|g| g.monitor_geometry(idx)) else {
            continue;
        };
        let mut win = match pooled.pop() {
            Some(w) => w,
            None => match PooledOverlayWindow::create_prewarmed() {
                Some(w) => w,
                None => {
                    error!("创建 Win32 GDI 截图蒙层窗口失败 (monitor {idx})");
                    continue;
                }
            },
        };
        let want_w = bounds.width.max(1);
        let want_h = bounds.height.max(1);
        let Some(dib) = win.ensure_dib(want_w, want_h) else {
            error!("分配 GDI DIB 后备缓冲失败 (monitor {idx}, {want_w}x{want_h})");
            pooled.push(win);
            continue;
        };

        // 窗口仍隐藏时即直接渲染首帧到 DIB，后续 ShowWindow + UpdateWindow 原子贴出完整画面，零黑屏/灰闪。
        if let Ok(mut guard) = shared.lock() {
            let _ = guard.render_monitor_into_bgra(idx, dib.as_bytes_mut());
        }

        unsafe {
            let _ = SetWindowPos(
                win.hwnd,
                HWND_TOPMOST,
                bounds.x,
                bounds.y,
                want_w as i32,
                want_h as i32,
                SWP_NOACTIVATE | SWP_HIDEWINDOW,
            );
        }
        // 新建或复用的蒙层在显示并获取焦点前强制切至英文并断开 IME，同时覆盖为本次截图前的前景输入法状态。
        win.saved_ime_mode = prev_ime_mode;
        win.set_ime_enabled(false);
        force_hwnd_ime_english(win.hwnd);
        win.self_invalidated = false;
        win.force_full_blit = true;

        active_entries.push(ActiveOverlayEntry {
            monitor_index: idx,
            bounds,
            win,
        });
    }

    if !pooled.is_empty() {
        SLINT_CTX.with(|ctx_slot| {
            if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
                ctx.overlay_pool.extend(pooled);
            }
        });
    }

    if active_entries.is_empty() {
        error!("没有任何 Win32 GDI 蒙层窗口创建成功，已中止本次截图会话");
        let should_notify = shared.lock().ok().is_some_and(|mut g| {
            g.cancel_for_host_error();
            g.take_done_notification()
        });
        if should_notify {
            notify_controller_done();
        }
        return;
    }

    let show_list: Vec<(HWND, bool)> = active_entries
        .iter()
        .map(|e| (e.win.hwnd, e.monitor_index == focus_idx))
        .collect();
    let focus_hwnd = show_list
        .iter()
        .find_map(|&(h, is_focus)| is_focus.then_some(h))
        .or_else(|| show_list.first().map(|&(h, _)| h));

    let esc_hotkey_hwnd = focus_hwnd.filter(|&hwnd| unsafe {
        RegisterHotKey(
            hwnd,
            HOTKEY_ESC_OVERLAY,
            HOT_KEY_MODIFIERS(0),
            VK_ESCAPE.0 as u32,
        )
        .is_ok()
    });

    let shown = active_entries.len();
    SLINT_CTX.with(|ctx_slot| {
        if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
            ctx.overlay_slot = Some(OverlaySlot {
                shared: Arc::clone(&shared),
                entries: active_entries,
                esc_hotkey_hwnd,
                ocr_anim_timer: slint::Timer::default(),
                refresh_timer: slint::Timer::default(),
                refresh_tip_timer: slint::Timer::default(),
                refresh_worker: None,
                refresh_active: false,
                pending_high_surrogate: None,
                suppress_next_ime_history_char: false,
                overlay_pinned_ids: Vec::new(),
            });
        }
    });

    // 释放 SLINT_CTX 借用后再显窗并同步刷出首帧，避免 WM_PAINT 重入借用冲突。
    for &(hwnd, is_focus) in &show_list {
        unsafe {
            let _ = ShowWindow(hwnd, if is_focus { SW_SHOW } else { SW_SHOWNOACTIVATE });
            let _ = InvalidateRect(hwnd, None, false);
            let _ = UpdateWindow(hwnd);
        }
    }
    if let Some(hwnd) = focus_hwnd {
        unsafe {
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(hwnd);
        }
        force_hwnd_ime_english(hwnd);
    }

    info!(
        monitors = shown,
        reused = reused_count,
        host_show_ms = t0.elapsed().as_millis(),
        "overlay windows presented (gdi)"
    );
}
