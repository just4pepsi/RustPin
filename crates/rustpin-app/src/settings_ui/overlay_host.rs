//! Slint 全屏截图选择与标注蒙层宿主模块。
//!
//! 职责：
//! - 为每块显示器复用或创建一扇 1:1 物理像素贴合的无边框置顶 [`OverlayWindow`]（支持负坐标副屏与混合 DPI）；
//! - 窗口隐藏后归还至 `SlintUiCtx::overlay_pool`（保留 OpenGL/femtovg 上下文与已编译着色器），
//!   同时立即清空 `frame-image` 释放显存与像素缓冲，使后续 F1 截屏降至毫秒级响应；
//! - 复用 [`crate::overlay::OverlayShared`] 中的增量 BGRA / `SharedPixelBuffer` 缓冲零拷贝上传；
//! - 统一处理跨平台鼠标、滚轮、键盘（含 `Shift` 释放与 `Key::*` 特殊键）及 OCR 扫描动画定时器。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;
use crate::overlay::{notify_controller_done, OverlayEffects, OverlayKey, OverlayShared};

/// 鼠标高频移动时的帧上传最小间隔（~60Hz），防止高回报率鼠标连续触发全屏纹理上传。
const MOVE_SYNC_INTERVAL: Duration = Duration::from_millis(16);

pub(super) struct OverlaySlot {
    shared: Arc<Mutex<OverlayShared>>,
    wins: Vec<OverlayWindow>,
    ocr_anim_timer: slint::Timer,
    sync_timer: slint::Timer,
    last_sync_at: Instant,
    sync_pending: bool,
}

/// 隐藏当前截图蒙层并将窗口归还复用池（同时解除旧闭包引用并清空帧缓冲以即时归还内存）。
fn recycle_overlay_slot(slot: OverlaySlot) {
    slot.ocr_anim_timer.stop();
    slot.sync_timer.stop();
    let mut recycled = Vec::with_capacity(slot.wins.len());
    for win in slot.wins {
        win.on_pointer_moved(|_, _, _| {});
        win.on_pointer_down(|_, _, _, _| {});
        win.on_pointer_up(|_, _, _, _| {});
        win.on_pointer_double_clicked(|_, _| {});
        win.on_wheel_scrolled(|_, _, _, _, _, _| {});
        win.on_key_pressed_event(|_, _, _| {});
        win.on_key_released_event(|_, _, _| {});
        win.set_frame_image(slint::Image::default());
        let _ = win.hide();
        recycled.push(win);
    }
    SLINT_CTX.with(|ctx_slot| {
        if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
            ctx.overlay_pool.extend(recycled);
        }
    });
}

fn map_slint_key(text: &str) -> Option<OverlayKey> {
    let mut chars = text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if ch == char::from(slint::platform::Key::Escape) {
        Some(OverlayKey::Escape)
    } else if ch == char::from(slint::platform::Key::Return) || ch == '\r' || ch == '\n' {
        Some(OverlayKey::Return)
    } else if ch == char::from(slint::platform::Key::Backspace) || ch == '\x08' {
        Some(OverlayKey::Backspace)
    } else if ch == char::from(slint::platform::Key::Delete) {
        Some(OverlayKey::Delete)
    } else if ch == char::from(slint::platform::Key::Tab) || ch == '\t' {
        Some(OverlayKey::Tab)
    } else if ch == char::from(slint::platform::Key::LeftArrow) {
        Some(OverlayKey::Left)
    } else if ch == char::from(slint::platform::Key::RightArrow) {
        Some(OverlayKey::Right)
    } else if ch == char::from(slint::platform::Key::UpArrow) {
        Some(OverlayKey::Up)
    } else if ch == char::from(slint::platform::Key::DownArrow) {
        Some(OverlayKey::Down)
    } else if ch == char::from(slint::platform::Key::Home) {
        Some(OverlayKey::Home)
    } else if ch == char::from(slint::platform::Key::End) {
        Some(OverlayKey::End)
    } else if ch == char::from(slint::platform::Key::PageUp) {
        Some(OverlayKey::PageUp)
    } else if ch == char::from(slint::platform::Key::PageDown) {
        Some(OverlayKey::PageDown)
    } else if ch == char::from(slint::platform::Key::F2) {
        Some(OverlayKey::F2)
    } else if ch == char::from(slint::platform::Key::Shift)
        || ch == char::from(slint::platform::Key::ShiftR)
    {
        Some(OverlayKey::Shift)
    } else {
        Some(OverlayKey::Char(ch))
    }
}

#[cfg(target_os = "windows")]
fn apply_overlay_win32_styles(title: &str, focus: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetForegroundWindow, SetWindowLongW, GWL_EXSTYLE, WS_EX_APPWINDOW,
        WS_EX_TOOLWINDOW,
    };
    let Some(hwnd_raw) = pin_host::find_pin_hwnd(title) else {
        return;
    };
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next = (ex | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0;
        if next != ex {
            SetWindowLongW(hwnd, GWL_EXSTYLE, next as i32);
        }
        if focus {
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn apply_overlay_win32_styles(_title: &str, _focus: bool) {}

fn sync_overlay_windows(id: u64) {
    let slot_info = SLINT_CTX.with(|ctx_slot| {
        let borrow = ctx_slot.borrow();
        let ctx = borrow.as_ref()?;
        let slot = ctx.overlay_slot.as_ref()?;
        let ok = slot.shared.lock().is_ok_and(|g| g.id == id);
        if ok {
            let weaks: Vec<slint::Weak<OverlayWindow>> =
                slot.wins.iter().map(ComponentHandle::as_weak).collect();
            Some((Arc::clone(&slot.shared), weaks))
        } else {
            None
        }
    });
    let Some((shared, wins)) = slot_info else {
        return;
    };

    let (updates, cursor_kind, anim_active) = {
        let Ok(mut guard) = shared.lock() else {
            return;
        };
        if guard.is_finished() {
            return;
        }
        let mut updates = Vec::with_capacity(wins.len());
        for idx in 0..wins.len() {
            if guard.render_monitor(idx) {
                if let Some(img) = guard.monitor_slint_image(idx) {
                    updates.push((idx, img));
                }
            }
        }
        (
            updates,
            guard.cursor_for_current() as i32,
            guard.is_ocr_anim_active(),
        )
    };

    for (idx, weak) in wins.iter().enumerate() {
        if let Some(w) = weak.upgrade() {
            w.set_cursor_kind(cursor_kind);
            if let Some((_, img)) = updates.iter().find(|(i, _)| *i == idx) {
                w.set_frame_image(img.clone());
            }
        }
    }

    update_ocr_anim_timer(id, anim_active);
    SLINT_CTX.with(|ctx_slot| {
        if let Some(slot) = ctx_slot
            .borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.overlay_slot.as_mut())
        {
            if slot.shared.lock().is_ok_and(|g| g.id == id) {
                slot.last_sync_at = Instant::now();
                slot.sync_pending = false;
            }
        }
    });
}

/// 合并高频 `pointer_moved` 触发的帧上传：距离上次上传不足 16ms 时延迟到尾部定时器统一刷新，避免丢帧或卡顿。
fn schedule_move_sync(id: u64) {
    let delay = SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        let slot = ctx.overlay_slot.as_mut()?;
        if !slot.shared.lock().is_ok_and(|g| g.id == id) {
            return None;
        }
        let elapsed = slot.last_sync_at.elapsed();
        if elapsed >= MOVE_SYNC_INTERVAL {
            slot.sync_pending = false;
            slot.sync_timer.stop();
            Some(Duration::ZERO)
        } else if !slot.sync_pending {
            slot.sync_pending = true;
            let remain = MOVE_SYNC_INTERVAL.saturating_sub(elapsed);
            slot.sync_timer
                .start(slint::TimerMode::SingleShot, remain, move || {
                    sync_overlay_windows(id);
                });
            Some(remain)
        } else {
            Some(Duration::MAX)
        }
    });
    if delay == Some(Duration::ZERO) {
        sync_overlay_windows(id);
    }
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
                            sync_overlay_windows(id);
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

fn apply_overlay_effects(id: u64, effects: OverlayEffects) {
    if let Some(url) = effects.open_url {
        open_url(&url);
    }
    if effects.finish {
        finish_overlay_on_slint_thread(id);
        return;
    }
    sync_overlay_windows(id);
}

fn finish_overlay_on_slint_thread(id: u64) {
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

pub(super) fn close_overlay_on_slint_thread(id: u64) {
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

pub(super) fn wake_overlay_on_slint_thread(id: u64) {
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
        sync_overlay_windows(id);
    }
}

pub(super) fn open_overlay_on_slint_thread(shared: Arc<Mutex<OverlayShared>>) {
    let t0 = Instant::now();
    let (id, count, focus_idx) = match shared.lock() {
        Ok(g) => {
            if g.is_finished() {
                return;
            }
            (g.id, g.monitor_count(), g.initial_focus_monitor)
        }
        Err(_) => return,
    };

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

    // 优先从复用池取出已预热的 OverlayWindow（避免重复初始化 OpenGL/femtovg 上下文）。
    let mut pooled = SLINT_CTX.with(|ctx_slot| {
        ctx_slot
            .borrow_mut()
            .as_mut()
            .map(|ctx| std::mem::take(&mut ctx.overlay_pool))
            .unwrap_or_default()
    });
    let reused_count = pooled.len().min(count);

    let mut prepared = Vec::with_capacity(count);
    for idx in 0..count {
        let (bounds, initial_img, cursor_kind) = match shared.lock() {
            Ok(g) => {
                let Some((b, _)) = g.monitor_geometry(idx) else {
                    continue;
                };
                let img = g.monitor_slint_image(idx).unwrap_or_default();
                (b, img, g.cursor_for_current() as i32)
            }
            Err(_) => continue,
        };

        let win = match pooled.pop() {
            Some(w) => w,
            None => match OverlayWindow::new() {
                Ok(w) => w,
                Err(err) => {
                    error!("创建 OverlayWindow 失败 (monitor {idx}): {err}");
                    continue;
                }
            },
        };

        let title = format!("RustPin Overlay #{idx}");
        win.set_win_title(title.clone().into());
        win.set_frame_image(initial_img);
        win.set_cursor_kind(cursor_kind);
        win.window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                bounds.width.max(1),
                bounds.height.max(1),
            )));
        win.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(bounds.x, bounds.y),
        ));

        {
            let weak = win.as_weak();
            let sh = Arc::clone(&shared);
            win.on_pointer_moved(move |lx, ly, shift| {
                let Some(w) = weak.upgrade() else { return };
                let s = w.window().scale_factor().max(1.0);
                let effects = match sh.lock() {
                    Ok(mut g) if !g.is_finished() => {
                        let pt = g.global_from_local(idx, lx, ly, s);
                        g.pointer_move(idx, pt, shift)
                    }
                    _ => return,
                };
                if effects.finish || effects.open_url.is_some() {
                    apply_overlay_effects(id, effects);
                } else {
                    schedule_move_sync(id);
                }
            });
        }
        {
            let weak = win.as_weak();
            let sh = Arc::clone(&shared);
            win.on_pointer_down(move |lx, ly, button, shift| {
                let Some(w) = weak.upgrade() else { return };
                let s = w.window().scale_factor().max(1.0);
                let effects = match sh.lock() {
                    Ok(mut g) if !g.is_finished() => {
                        let pt = g.global_from_local(idx, lx, ly, s);
                        g.pointer_down(idx, pt, button, shift)
                    }
                    _ => return,
                };
                apply_overlay_effects(id, effects);
            });
        }
        {
            let weak = win.as_weak();
            let sh = Arc::clone(&shared);
            win.on_pointer_up(move |lx, ly, button, shift| {
                let Some(w) = weak.upgrade() else { return };
                let s = w.window().scale_factor().max(1.0);
                let effects = match sh.lock() {
                    Ok(mut g) if !g.is_finished() => {
                        let pt = g.global_from_local(idx, lx, ly, s);
                        g.pointer_up(pt, button, shift)
                    }
                    _ => return,
                };
                apply_overlay_effects(id, effects);
            });
        }
        {
            let weak = win.as_weak();
            let sh = Arc::clone(&shared);
            win.on_pointer_double_clicked(move |lx, ly| {
                let Some(w) = weak.upgrade() else { return };
                let s = w.window().scale_factor().max(1.0);
                let effects = match sh.lock() {
                    Ok(mut g) if !g.is_finished() => {
                        let pt = g.global_from_local(idx, lx, ly, s);
                        g.double_click(pt)
                    }
                    _ => return,
                };
                apply_overlay_effects(id, effects);
            });
        }
        {
            let sh = Arc::clone(&shared);
            win.on_wheel_scrolled(move |_lx, _ly, dx, dy, ctrl, shift| {
                let effects = match sh.lock() {
                    Ok(mut g) if !g.is_finished() => g.wheel_scroll(dx, dy, ctrl, shift),
                    _ => return,
                };
                apply_overlay_effects(id, effects);
            });
        }
        {
            let sh = Arc::clone(&shared);
            win.on_key_pressed_event(move |text, ctrl, shift| {
                let Some(key) = map_slint_key(text.as_str()) else {
                    return;
                };
                let effects = match sh.lock() {
                    Ok(mut g) if !g.is_finished() => g.key_down(key, ctrl, shift),
                    _ => return,
                };
                apply_overlay_effects(id, effects);
            });
        }
        {
            let sh = Arc::clone(&shared);
            win.on_key_released_event(move |text, _ctrl, _shift| {
                let Some(key) = map_slint_key(text.as_str()) else {
                    return;
                };
                let changed = match sh.lock() {
                    Ok(mut g) if !g.is_finished() => g.key_up(key),
                    _ => return,
                };
                if changed {
                    sync_overlay_windows(id);
                }
            });
        }

        prepared.push((idx, title, win));
    }

    // 多余的复用池窗口退回池中（例如显示器数量减少）。
    if !pooled.is_empty() {
        SLINT_CTX.with(|ctx_slot| {
            if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
                ctx.overlay_pool.extend(pooled);
            }
        });
    }

    let mut active_wins = Vec::with_capacity(prepared.len());
    for (idx, title, win) in prepared {
        if let Err(err) = win.show() {
            error!("显示 OverlayWindow 失败 (monitor {idx}): {err}");
            continue;
        }
        let is_focus = idx == focus_idx;
        apply_overlay_win32_styles(&title, is_focus);
        if is_focus {
            win.invoke_focus_input();
        }
        active_wins.push(win);
    }

    // 若没有任何显示器窗口成功显示，立即结束会话并通知主控制器释放 `self.overlay`，避免后续 F1 被永久阻塞。
    if active_wins.is_empty() {
        error!("没有任何 OverlayWindow 成功显示，已中止本次截图会话");
        let should_notify = shared.lock().ok().is_some_and(|mut g| {
            g.cancel_for_host_error();
            g.take_done_notification()
        });
        if should_notify {
            notify_controller_done();
        }
        return;
    }

    let shown = active_wins.len();
    SLINT_CTX.with(|ctx_slot| {
        if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
            ctx.overlay_slot = Some(OverlaySlot {
                shared: Arc::clone(&shared),
                wins: active_wins,
                ocr_anim_timer: slint::Timer::default(),
                sync_timer: slint::Timer::default(),
                last_sync_at: Instant::now(),
                sync_pending: false,
            });
        }
    });

    info!(
        monitors = shown,
        reused = reused_count,
        host_show_ms = t0.elapsed().as_millis(),
        "overlay windows presented"
    );
}
