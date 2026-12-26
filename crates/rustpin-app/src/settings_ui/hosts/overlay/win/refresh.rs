//! Windows 蒙层实时刷新后台抓帧与预压暗模块。

use super::*;
/// 消费后台抓帧线程产出的最新桌面帧与预压暗底图，并将旧帧移至后台线程释放以免阻塞 UI。
pub(in crate::settings_ui) fn apply_pending_refreshed_frame(id: u64) {
    let taken = SLINT_CTX.with(|ctx_slot| {
        let borrow = ctx_slot.borrow();
        let ctx = borrow.as_ref()?;
        let slot = ctx.overlay_slot.as_ref()?;
        if !slot
            .shared
            .lock()
            .is_ok_and(|g| g.id == id && !g.is_finished())
        {
            return None;
        }
        let worker = slot.refresh_worker.as_ref()?;
        let payload = worker.latest.lock().ok()?.take()?;
        Some((Arc::clone(&slot.shared), payload))
    });
    let Some((shared, (frame, veiled))) = taken else {
        return;
    };
    let old_frame = shared
        .lock()
        .ok()
        .and_then(|mut g| g.apply_refreshed_frame_with_veiled(frame, veiled));
    if let Some(old) = old_frame {
        let _ = std::thread::Builder::new()
            .name("rustpin-drop-refresh".into())
            .spawn(move || drop(old));
    }
    SLINT_CTX.with(|ctx_slot| {
        if let Some(slot) = ctx_slot
            .borrow_mut()
            .as_mut()
            .and_then(|c| c.overlay_slot.as_mut())
        {
            if slot.shared.lock().is_ok_and(|g| g.id == id) {
                for entry in &mut slot.entries {
                    entry.win.force_full_blit = true;
                }
            }
        }
    });
    invalidate_overlay_windows(id);
}

/// 采集一帧实时桌面并回填到当前截图蒙层（旧版 Win10 无 WDA_EXCLUDEFROMCAPTURE 时的兼容回退）。
pub(in crate::settings_ui) fn refresh_overlay_desktop_once(id: u64) {
    let info = SLINT_CTX.with(|ctx_slot| {
        let borrow = ctx_slot.borrow();
        let ctx = borrow.as_ref()?;
        let slot = ctx.overlay_slot.as_ref()?;
        let guard = slot.shared.lock().ok()?;
        if guard.id != id || guard.is_finished() {
            return None;
        }
        let monitors = guard.monitors_snapshot()?;
        let hwnds: Vec<HWND> = slot.entries.iter().map(|e| e.win.hwnd).collect();
        Some((Arc::clone(&slot.shared), monitors, hwnds))
    });
    let Some((shared, monitors, hwnds)) = info else {
        return;
    };

    for &h in &hwnds {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
    rustpin_platform::wait_compositor_frame();
    rustpin_platform::wait_compositor_frame();
    let captured = rustpin_capture::capture_desktop(&monitors).ok();
    for &h in &hwnds {
        unsafe {
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
    }

    if let Some(frame) = captured {
        if let Ok(mut guard) = shared.lock() {
            if guard.id == id && !guard.is_finished() {
                guard.apply_refreshed_snapshot(frame);
            }
        }
        SLINT_CTX.with(|ctx_slot| {
            if let Some(slot) = ctx_slot
                .borrow_mut()
                .as_mut()
                .and_then(|c| c.overlay_slot.as_mut())
            {
                if slot.shared.lock().is_ok_and(|g| g.id == id) {
                    for entry in &mut slot.entries {
                        entry.win.force_full_blit = true;
                    }
                }
            }
        });
        invalidate_overlay_windows(id);
    }
}

pub(in crate::settings_ui) fn start_live_refresh(id: u64) {
    let use_affinity = crate::floating_ui::supports_exclude_from_capture();
    if !use_affinity {
        let started = SLINT_CTX.with(|ctx_slot| {
            let mut borrow = ctx_slot.borrow_mut();
            let Some(slot) = borrow.as_mut().and_then(|c| c.overlay_slot.as_mut()) else {
                return false;
            };
            if !slot.shared.lock().is_ok_and(|g| g.id == id) {
                return false;
            }
            slot.refresh_active = true;
            slot.refresh_timer.start(
                slint::TimerMode::Repeated,
                Duration::from_millis(120),
                move || {
                    let spun = SLINT_CTX.with(|c| {
                        c.borrow()
                            .as_ref()
                            .and_then(|ctx| ctx.overlay_slot.as_ref())
                            .and_then(|s| s.shared.lock().ok().map(|mut g| g.bump_refresh_spin(28)))
                            .unwrap_or(false)
                    });
                    if spun {
                        refresh_overlay_desktop_once(id);
                    }
                },
            );
            true
        });
        if started {
            refresh_overlay_desktop_once(id);
        }
        return;
    }

    let setup = SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.borrow_mut();
        let slot = borrow.as_mut()?.overlay_slot.as_mut()?;
        let monitors = {
            let guard = slot.shared.lock().ok()?;
            if guard.id != id || guard.is_finished() {
                return None;
            }
            guard.monitors_snapshot()?
        };
        for entry in &slot.entries {
            unsafe {
                let _ = SetWindowDisplayAffinity(entry.win.hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
        }
        if let Some(prev) = slot.refresh_worker.take() {
            prev.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let latest = Arc::new(Mutex::new(None));
        slot.refresh_worker = Some(RefreshWorkerState {
            stop: Arc::clone(&stop),
            latest: Arc::clone(&latest),
        });
        slot.refresh_active = true;
        // 仅驱动刷新图标旋转动画（只脏重绘极小图标区），桌面抓帧与压暗计算全在后台线程完成。
        slot.refresh_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(33),
            move || {
                let spun = SLINT_CTX.with(|c| {
                    c.borrow()
                        .as_ref()
                        .and_then(|ctx| ctx.overlay_slot.as_ref())
                        .and_then(|s| {
                            let g = s.shared.lock().ok();
                            g.map(|mut g| g.id == id && g.bump_refresh_spin(14))
                        })
                        .unwrap_or(false)
                });
                if spun {
                    invalidate_overlay_windows(id);
                }
            },
        );
        Some((monitors, stop, latest))
    });

    let Some((monitors, stop, latest)) = setup else {
        return;
    };

    let _ = std::thread::Builder::new()
        .name("rustpin-live-refresh".into())
        .spawn(move || {
            // 等待 DWM 至少提交一帧 WDA_EXCLUDEFROMCAPTURE，避免首帧拍到蒙层自身。
            rustpin_platform::wait_compositor_frame();
            let Some(vbounds) = rustpin_core::virtual_bounds(&monitors) else {
                return;
            };
            let Ok(mut capturer) = rustpin_capture::RecordingCapturer::new(vbounds) else {
                return;
            };
            let byte_len = (vbounds.width as usize)
                .saturating_mul(vbounds.height as usize)
                .saturating_mul(4);
            let mut frame = rustpin_core::CapturedFrame {
                bounds: vbounds,
                bgra: Vec::with_capacity(byte_len),
            };

            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let tick_start = Instant::now();
                if capturer.capture_into(&mut frame, false).is_ok() {
                    let mut veiled_list = Vec::with_capacity(monitors.len());
                    for m in &monitors {
                        let mb = m.bounds;
                        let mw = mb.width as usize;
                        let mh = mb.height as usize;
                        let src_x0 = (mb.x - frame.bounds.x).max(0) as usize;
                        let src_y0 = (mb.y - frame.bounds.y).max(0) as usize;
                        let mut veiled = vec![0u8; mw * mh * 4];
                        rustpin_core::darken_bgra_region(
                            &frame,
                            src_x0,
                            src_y0,
                            mw,
                            mh,
                            &mut veiled,
                        );
                        veiled_list.push(veiled);
                    }
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(mut slot) = latest.lock() {
                        *slot = Some((frame.clone(), veiled_list));
                    }
                    let _ = slint::invoke_from_event_loop(move || {
                        apply_pending_refreshed_frame(id);
                    });
                }
                let elapsed = tick_start.elapsed();
                let target = Duration::from_millis(33);
                if elapsed < target {
                    std::thread::sleep(target - elapsed);
                }
            }
        });
}

pub(in crate::settings_ui) fn stop_live_refresh(id: u64) {
    let was_active = SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.borrow_mut();
        let Some(slot) = borrow.as_mut().and_then(|c| c.overlay_slot.as_mut()) else {
            return false;
        };
        if !slot.shared.lock().is_ok_and(|g| g.id == id) {
            return false;
        }
        slot.refresh_timer.stop();
        let used_worker = slot.refresh_worker.is_some();
        if let Some(worker) = slot.refresh_worker.take() {
            worker
                .stop
                .store(true, std::sync::atomic::Ordering::Relaxed);
            if let Ok(Some((frame, veiled))) = worker.latest.lock().map(|mut g| g.take()) {
                let _ = slot
                    .shared
                    .lock()
                    .ok()
                    .and_then(|mut g| g.apply_refreshed_frame_with_veiled(frame, veiled));
                for entry in &mut slot.entries {
                    entry.win.force_full_blit = true;
                }
            }
        }
        let active = slot.refresh_active;
        slot.refresh_active = false;
        if active && used_worker {
            for entry in &slot.entries {
                unsafe {
                    let _ = SetWindowDisplayAffinity(entry.win.hwnd, WDA_NONE);
                }
            }
            return false;
        }
        active
    });
    if was_active {
        refresh_overlay_desktop_once(id);
    }
}
