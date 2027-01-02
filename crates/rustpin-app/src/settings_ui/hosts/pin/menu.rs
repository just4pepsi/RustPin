//! 桌面贴图右键菜单宿主模块。
//!
//! - Windows 下复用常驻 `PinMenuWindow` 的底层 `HWND` 与 OpenGL 上下文，并在首个贴图出现后错峰预热；
//! - 隐藏时仅调用 `ShowWindow(SW_HIDE)` 而非销毁 winit 窗口，消除反复右键重建上下文导致的卡顿与延迟；
//! - 统一切换为纯 `WS_POPUP` + `WS_EX_TOOLWINDOW` 样式、按目标显示器 DPI 计算物理尺寸并钳位在工作区内，
//!   彻底解决高分屏底边裁切与屏幕边缘显示不全的问题。

use rustpin_core::PhysicalRect;

use crate::settings_ui::bridge::*;
use crate::settings_ui::settings::settings_helpers::{query_work_areas, ScreenWorkArea};

#[cfg(target_os = "windows")]
use super::{apply_pin_win32_styles, native_hwnd};
use super::{execute_pin_action, set_pin_opacity_on_slint_thread};

pub(super) const MENU_LOGICAL_W: f32 = 260.0;

/// 计算贴图右键菜单的保底逻辑高度（与 `pin_menu.slint` 排版严格对齐）。
pub(super) fn compute_pin_menu_logical_height(has_history: bool, image_tools_open: bool) -> f32 {
    // 外层窗口上下阴影留白 16 + menu-layout 上下内边距 12
    // + 11 行固定菜单(330) + 3 条分隔线(27) + 13 处行间距(26) = 411，额外留 2px 抗舍入裁切。
    let mut h = 413.0_f32;
    if has_history {
        h += 32.0;
    }
    if image_tools_open {
        // 4 行(120) + 分隔线(5) + 不透明度区块(54) + 还原行(30) + 6 处间距(12) + 内边距(8) + 边框(2) + 主列表间距(2)
        h += 233.0;
    }
    h
}

/// 根据右键锚点、逻辑尺寸与当前多屏工作区计算菜单物理矩形（自动翻转并钳位在工作区内）。
pub(super) fn compute_pin_menu_rect(
    anchor_x: i32,
    anchor_y: i32,
    logical_w: f32,
    logical_h: f32,
    areas: &[ScreenWorkArea],
) -> PhysicalRect {
    let Some(area) = areas
        .iter()
        .find(|a| {
            anchor_x >= a.rect.x
                && anchor_x < a.rect.right()
                && anchor_y >= a.rect.y
                && anchor_y < a.rect.bottom()
        })
        .or_else(|| areas.iter().find(|a| a.is_primary))
        .or_else(|| areas.first())
    else {
        return PhysicalRect::new(
            anchor_x,
            anchor_y,
            logical_w.round().max(1.0) as u32,
            logical_h.round().max(1.0) as u32,
        );
    };

    let scale = area.scale.clamp(1.0, 4.0);
    let margin = (8.0 * scale).round() as i32;
    let max_w = (area.rect.width as i32 - margin * 2).max(1);
    let max_h = (area.rect.height as i32 - margin * 2).max(1);
    let pw = ((logical_w * scale).round() as i32).clamp(1, max_w);
    let ph = ((logical_h * scale).round() as i32).clamp(1, max_h);

    let min_x = area.rect.x + margin;
    let max_x = (area.rect.right() - pw - margin).max(min_x);
    let raw_x = if anchor_x + pw <= area.rect.right() - margin {
        anchor_x
    } else if anchor_x - pw >= min_x {
        anchor_x - pw
    } else {
        anchor_x
    };

    let min_y = area.rect.y + margin;
    let max_y = (area.rect.bottom() - ph - margin).max(min_y);
    let raw_y = if anchor_y + ph <= area.rect.bottom() - margin {
        anchor_y
    } else if anchor_y - ph >= min_y {
        anchor_y - ph
    } else {
        anchor_y
    };

    PhysicalRect::new(
        raw_x.clamp(min_x, max_x),
        raw_y.clamp(min_y, max_y),
        pw as u32,
        ph as u32,
    )
}

fn ensure_pin_menu_window() -> Option<PinMenuWindow> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.pin_menu_win.as_ref()?.upgrade())
    });
    if let Some(m) = existing {
        return Some(m);
    }

    let m = match PinMenuWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 PinMenuWindow 失败: {err}");
            return None;
        }
    };
    let target_rc = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|ctx| ctx.pin_menu_target.clone())
    })?;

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
        let t_rc = target_rc;
        m.on_set_opacity(move |pct| {
            if let Some(pin_id) = *t_rc.borrow() {
                set_pin_opacity_on_slint_thread(pin_id, pct as u8);
            }
        });
    }
    m.on_image_tools_toggled(move |_| {
        relayout_pin_menu_on_slint_thread();
    });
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
    Some(m)
}

fn current_menu_logical_height(menu: &PinMenuWindow) -> f32 {
    let fallback =
        compute_pin_menu_logical_height(menu.get_has_history(), menu.get_image_tools_open());
    let measured = menu.get_content_logical_height();
    if measured.is_finite() && measured > 100.0 {
        measured.ceil().max(fallback)
    } else {
        fallback
    }
}

fn compute_current_menu_rect(menu: &PinMenuWindow, anchor_x: i32, anchor_y: i32) -> PhysicalRect {
    let logical_h = current_menu_logical_height(menu);
    let areas = query_work_areas();
    compute_pin_menu_rect(anchor_x, anchor_y, MENU_LOGICAL_W, logical_h, &areas)
}

/// 错峰预热贴图右键菜单的底层 Win32 HWND 与 OpenGL 上下文，消除首次右键时的冷启动卡顿。
#[cfg(target_os = "windows")]
pub(super) fn schedule_deferred_pin_menu_prewarm() {
    let already_warm = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|ctx| ctx.pin_menu_hwnd.is_some() || ctx.pin_menu_shown)
    });
    if already_warm {
        return;
    }
    slint::Timer::single_shot(std::time::Duration::from_millis(250), || {
        let should_prewarm = SLINT_CTX.with(|slot| {
            slot.borrow().as_ref().is_some_and(|ctx| {
                !ctx.pin_wins.is_empty() && ctx.pin_menu_hwnd.is_none() && !ctx.pin_menu_shown
            })
        });
        if should_prewarm {
            prewarm_pin_menu_window();
        }
    });
}

#[cfg(target_os = "windows")]
fn prewarm_pin_menu_window() {
    let already_warm = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|ctx| ctx.pin_menu_hwnd.is_some() || ctx.pin_menu_shown)
    });
    if already_warm {
        return;
    }
    let Some(menu) = ensure_pin_menu_window() else {
        return;
    };
    menu.set_dark_mode(theme::is_dark());
    sync_palette(&menu.global::<Palette>());
    menu.window().set_position(slint::WindowPosition::Physical(
        slint::PhysicalPosition::new(-32000, -32000),
    ));
    let _ = menu.show();
    schedule_finish_pin_menu_init(0);
}

#[cfg(target_os = "windows")]
fn schedule_finish_pin_menu_init(attempt: u8) {
    let delay_ms = if attempt == 0 { 1 } else { 16 };
    slint::Timer::single_shot(std::time::Duration::from_millis(delay_ms), move || {
        // 先提取句柄并释放 `SLINT_CTX` 借用，再执行 Win32 窗口调用，防止同步消息重入 panic。
        let outcome = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let ctx = borrow.as_mut()?;
            let menu = ctx.pin_menu_win.as_ref().and_then(|w| w.upgrade())?;
            let Some(h_raw) = native_hwnd(menu.window()) else {
                return Some((false, None, false, (0, 0), menu));
            };
            ctx.pin_menu_hwnd = Some(h_raw);
            Some((
                true,
                Some(h_raw),
                ctx.pin_menu_shown,
                ctx.pin_menu_anchor,
                menu,
            ))
        });

        let Some((done, hwnd_opt, shown, anchor, menu)) = outcome else {
            return;
        };
        if let Some(h_raw) = hwnd_opt {
            let hwnd = HWND(h_raw as *mut _);
            hollow_frame::disable_window_transitions(hwnd);
            apply_pin_win32_styles(h_raw);
            if shown {
                let rect = compute_current_menu_rect(&menu, anchor.0, anchor.1);
                present_pin_menu_hwnd(&menu, hwnd, rect, true);
            } else {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                        hwnd,
                        windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                    );
                }
            }
            return;
        }
        if !done && attempt < 15 {
            schedule_finish_pin_menu_init(attempt + 1);
        }
    });
}

#[cfg(target_os = "windows")]
fn present_pin_menu_hwnd(menu: &PinMenuWindow, hwnd: HWND, rect: PhysicalRect, focus: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetForegroundWindow, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };
    menu.window()
        .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
            rect.width.max(1),
            rect.height.max(1),
        )));
    menu.window().set_position(slint::WindowPosition::Physical(
        slint::PhysicalPosition::new(rect.x, rect.y),
    ));
    let flags = if focus {
        SWP_SHOWWINDOW
    } else {
        SWP_NOACTIVATE | SWP_SHOWWINDOW
    };
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            rect.x,
            rect.y,
            rect.width.max(1) as i32,
            rect.height.max(1) as i32,
            flags,
        );
        if focus {
            let _ = SetForegroundWindow(hwnd);
        }
    }
    menu.window().request_redraw();
}

/// 展开或收起「图像处理」分组后，按同一锚点重新计算物理尺寸并钳位在工作区内。
fn relayout_pin_menu_on_slint_thread() {
    let info = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let ctx = borrow.as_ref()?;
        if !ctx.pin_menu_shown {
            return None;
        }
        let menu = ctx.pin_menu_win.as_ref()?.upgrade()?;
        Some((menu, ctx.pin_menu_hwnd, ctx.pin_menu_anchor))
    });
    let Some((menu, hwnd_opt, anchor)) = info else {
        return;
    };
    let rect = compute_current_menu_rect(&menu, anchor.0, anchor.1);
    #[cfg(target_os = "windows")]
    if let Some(h_raw) = hwnd_opt.or_else(|| native_hwnd(menu.window())) {
        present_pin_menu_hwnd(&menu, HWND(h_raw as *mut _), rect, false);
        return;
    }
    #[cfg(not(target_os = "windows"))]
    let _ = hwnd_opt;
    menu.window()
        .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
            rect.width.max(1),
            rect.height.max(1),
        )));
    menu.window().set_position(slint::WindowPosition::Physical(
        slint::PhysicalPosition::new(rect.x, rect.y),
    ));
    menu.window().request_redraw();
}

/// 轻量隐藏贴图右键菜单：Windows 上仅 `SW_HIDE` 保留已初始化的 HWND / OpenGL 上下文。
pub(super) fn hide_pin_menu_on_slint_thread() {
    #[cfg(target_os = "windows")]
    let target = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        *ctx.pin_menu_target.borrow_mut() = None;
        if !ctx.pin_menu_shown {
            return None;
        }
        ctx.pin_menu_shown = false;
        let menu = ctx.pin_menu_win.as_ref()?.upgrade()?;
        let hwnd_raw = ctx.pin_menu_hwnd.or_else(|| native_hwnd(menu.window()));
        if let Some(raw) = hwnd_raw {
            ctx.pin_menu_hwnd = Some(raw);
        }
        Some((hwnd_raw, menu))
    });
    #[cfg(target_os = "windows")]
    if let Some((hwnd_raw, menu)) = target {
        if let Some(raw) = hwnd_raw {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    HWND(raw as *mut _),
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
            return;
        }
        let _ = menu.hide();
    }

    #[cfg(not(target_os = "windows"))]
    {
        let menu = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let ctx = borrow.as_mut()?;
            *ctx.pin_menu_target.borrow_mut() = None;
            ctx.pin_menu_shown = false;
            ctx.pin_menu_win.as_ref()?.upgrade()
        });
        if let Some(menu) = menu {
            let _ = menu.hide();
        }
    }
}

pub(super) fn show_pin_menu_at_screen_pos(id: u64, screen_x: i32, screen_y: i32) {
    let Some((is_topmost, is_collapsed, is_docked, opacity_pct)) = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let entry = borrow.as_ref()?.pin_wins.get(&id)?;
        let st = entry.state.borrow();
        Some((st.topmost, st.collapsed, st.is_docked(), st.opacity))
    }) else {
        return;
    };

    let Some(menu) = ensure_pin_menu_window() else {
        return;
    };

    menu.set_dark_mode(theme::is_dark());
    sync_palette(&menu.global::<Palette>());
    menu.set_is_topmost(is_topmost);
    menu.set_is_collapsed(is_collapsed);
    menu.set_is_docked(is_docked);
    let dock_key = crate::config::current_system_shortcuts().pin_dock;
    menu.set_dock_shortcut(rustpin_platform::format_hotkey_display(&dock_key).into());
    menu.set_opacity_percent(i32::from(opacity_pct));
    menu.set_has_history(crate::pin::has_closed_history());
    menu.set_image_tools_open(false);

    let rect = compute_current_menu_rect(&menu, screen_x, screen_y);

    #[cfg(target_os = "windows")]
    let cached_hwnd = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        *ctx.pin_menu_target.borrow_mut() = Some(id);
        ctx.pin_menu_shown = true;
        ctx.pin_menu_anchor = (screen_x, screen_y);
        let raw = ctx.pin_menu_hwnd.or_else(|| native_hwnd(menu.window()));
        if let Some(h) = raw {
            ctx.pin_menu_hwnd = Some(h);
        }
        raw
    });

    #[cfg(target_os = "windows")]
    {
        if let Some(h_raw) = cached_hwnd {
            present_pin_menu_hwnd(&menu, HWND(h_raw as *mut _), rect, true);
            return;
        }
        menu.window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                rect.width.max(1),
                rect.height.max(1),
            )));
        menu.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(rect.x, rect.y),
        ));
        let _ = menu.show();
        schedule_finish_pin_menu_init(0);
    }

    #[cfg(not(target_os = "windows"))]
    {
        SLINT_CTX.with(|slot| {
            if let Some(ctx) = slot.borrow_mut().as_mut() {
                *ctx.pin_menu_target.borrow_mut() = Some(id);
                ctx.pin_menu_shown = true;
                ctx.pin_menu_anchor = (screen_x, screen_y);
            }
        });
        menu.window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                rect.width.max(1),
                rect.height.max(1),
            )));
        menu.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(rect.x, rect.y),
        ));
        let _ = menu.show();
    }
}

pub(super) fn show_pin_menu_on_slint_thread(id: u64, lx: f32, ly: f32) {
    let pos = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let entry = borrow.as_ref()?.pin_wins.get(&id)?;
        let PinWindowHandle::Slint(weak) = &entry.win else {
            return None;
        };
        let win = weak.upgrade()?;
        let rect = super::display::window_physical_rect(win.window());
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
