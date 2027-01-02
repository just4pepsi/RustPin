//! 桌面贴图顶部居中多色停靠栏（图片贴边）宿主模块。
//!
//! 职责：
//! - 按显示器管理透明置顶的 `PinDockWindow`（仅在有贴边贴图或顶边吸附提示时显示）；
//! - 悬停顶边色块时复原并定位原贴图窗口做临时预览，配合 170ms 防抖避免移入预览图时闪退；
//! - 拖拽预览贴图超过阈值自动脱离贴边恢复正常置顶贴图；单击色块直接还原到收起前原位；
//! - 拖动悬浮贴图靠近显示器顶边时展示吸附提示，松手自动收起。

use std::time::{Duration, Instant};

use rustpin_core::{MonitorInfo, PhysicalRect};
#[cfg(not(target_os = "windows"))]
use slint::{Color, ComponentHandle, ModelRc, VecModel};

use crate::pin::{
    current_prefs, pick_dock_color_index, PinDockState, PinTopEdgeBehavior, DOCK_TAB_PALETTE,
};
use crate::settings_ui::bridge::*;

use super::display::apply_rect;
#[cfg(target_os = "windows")]
use super::dock_win::WinPinDockBar;
use super::menu::{hide_pin_menu_on_slint_thread, show_pin_menu_at_screen_pos};

pub(super) const TAB_LOGICAL_W: f32 = 52.0;
pub(super) const TAB_LOGICAL_GAP: f32 = 5.0;
pub(super) const BAR_PAD_X: f32 = 6.0;
const BAR_LOGICAL_H: f32 = 12.0;
const SNAP_ONLY_LOGICAL_W: f32 = 112.0;
/// 鼠标指针进入顶部居中胶囊吸附热区的水平外扩与垂直深度（逻辑像素）。
const SNAP_CAPSULE_PAD_X_LOGICAL: f32 = 12.0;
const SNAP_CAPSULE_HIT_H_LOGICAL: f32 = 24.0;
const PREVIEW_GAP_LOGICAL: f32 = 6.0;
/// 顶边悬停预览缩略图的最长边逻辑像素上限（保持小巧紧凑，避免遮挡半个屏幕导致移出困难）。
const PREVIEW_MAX_EDGE_LOGICAL: f32 = 300.0;
const HIDE_DEBOUNCE_MS: u64 = 100;
/// 贴图刚收起到顶边后的悬停抑制窗口：避免拖拽松手时鼠标恰好停留在新出现的色块上导致贴图瞬间弹回。
const POST_DOCK_HOVER_SUPPRESS_MS: u64 = 450;
pub(super) const DETACH_DRAG_THRESHOLD_PX: i32 = 6;

thread_local! {
    /// 拖拽期间缓存的显示器列表，避免每次 `WM_MOUSEMOVE` 重复调用 Win32 `EnumDisplayMonitors` 导致卡顿。
    static DRAG_MONITORS_CACHE: RefCell<Option<Vec<MonitorInfo>>> = const { RefCell::new(None) };
    /// 刚完成贴边收起后的悬停抑制截止时间。
    static SUPPRESS_HOVER_UNTIL: RefCell<Option<Instant>> = const { RefCell::new(None) };
}

/// 拖拽开始时缓存当前多屏拓扑，并在顶边吸附开启时确保目标停靠栏窗口已预热。
pub(super) fn begin_drag_monitor_cache() {
    if current_prefs().top_edge_behavior != PinTopEdgeBehavior::Snap {
        return;
    }
    let monitors = rustpin_platform::enumerate_monitors().unwrap_or_default();
    DRAG_MONITORS_CACHE.with(|slot| *slot.borrow_mut() = Some(monitors));
}

/// 拖拽结束时清空临时显示器缓存。
pub(super) fn end_drag_monitor_cache() {
    DRAG_MONITORS_CACHE.with(|slot| *slot.borrow_mut() = None);
}

/// 主题或强调色切换后重绘所有可见的停靠栏。
pub(in crate::settings_ui) fn refresh_all_dock_bars_theme_on_slint_thread() {
    let monitors: Vec<PhysicalRect> = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|ctx| {
                ctx.pin_dock_bars
                    .iter()
                    .filter(|(_, bar)| bar.shown)
                    .map(|(&m, _)| m)
                    .collect()
            })
            .unwrap_or_default()
    });
    for monitor in monitors {
        refresh_dock_bar_for_monitor(monitor, None);
    }
}

/// 根据点坐标查找所属显示器及其缩放倍率；找不到时回退主屏或首屏。
pub(super) fn find_monitor_for_point(
    x: i32,
    y: i32,
    monitors: &[MonitorInfo],
) -> (PhysicalRect, f32) {
    let found = monitors
        .iter()
        .find(|m| {
            x >= m.bounds.x && x < m.bounds.right() && y >= m.bounds.y && y < m.bounds.bottom()
        })
        .or_else(|| monitors.iter().find(|m| m.is_primary))
        .or_else(|| monitors.first());
    match found {
        Some(m) => (m.bounds, m.scale_factor().clamp(1.0, 4.0)),
        None => (PhysicalRect::new(0, 0, 1920, 1080), 1.0),
    }
}

fn query_monitor_for_point(x: i32, y: i32) -> (PhysicalRect, f32) {
    let monitors = rustpin_platform::enumerate_monitors().unwrap_or_default();
    find_monitor_for_point(x, y, &monitors)
}

fn query_monitor_scale(monitor_bounds: PhysicalRect) -> f32 {
    let monitors = rustpin_platform::enumerate_monitors().unwrap_or_default();
    monitors
        .iter()
        .find(|m| m.bounds == monitor_bounds)
        .map(|m| m.scale_factor().clamp(1.0, 4.0))
        .unwrap_or(1.0)
}

/// 计算顶部居中停靠栏的物理矩形。
pub(super) fn compute_dock_bar_rect(
    monitor: PhysicalRect,
    scale: f32,
    tab_count: usize,
    _snap_hint: bool,
) -> PhysicalRect {
    let s = scale.clamp(1.0, 4.0);
    let logical_w = if tab_count > 0 {
        BAR_PAD_X * 2.0
            + tab_count as f32 * TAB_LOGICAL_W
            + tab_count.saturating_sub(1) as f32 * TAB_LOGICAL_GAP
    } else {
        SNAP_ONLY_LOGICAL_W
    };
    let max_w = (monitor.width as i32 - (24.0 * s).round() as i32).max(64);
    let pw = ((logical_w * s).round() as i32).clamp(64, max_w);
    let ph = ((BAR_LOGICAL_H * s).round() as i32).max(12);
    let px = monitor.x + (monitor.width as i32 - pw) / 2;
    PhysicalRect::new(px, monitor.y, pw as u32, ph as u32)
}

/// 计算某个色块中心在屏幕上的物理 X 坐标。
pub(super) fn compute_tab_center_x(bar_rect: PhysicalRect, scale: f32, tab_idx: usize) -> i32 {
    let s = scale.clamp(1.0, 4.0);
    let offset_logical =
        BAR_PAD_X + tab_idx as f32 * (TAB_LOGICAL_W + TAB_LOGICAL_GAP) + TAB_LOGICAL_W * 0.5;
    bar_rect.x + (offset_logical * s).round() as i32
}

/// 计算悬停预览贴图窗口的左上角物理坐标（对齐色块中心下方并防越界夹紧到显示器内）。
pub(super) fn compute_dock_preview_pos(
    monitor: PhysicalRect,
    scale: f32,
    tab_center_x: i32,
    dock_bar_bottom: i32,
    win_w: u32,
    win_h: u32,
    shadow_top: i32,
) -> (i32, i32) {
    let s = scale.clamp(1.0, 4.0);
    let margin = (6.0 * s).round() as i32;
    let w = win_w as i32;
    let h = win_h as i32;
    let min_x = monitor.x + margin;
    let max_x = (monitor.right() - w - margin).max(min_x);
    let x = (tab_center_x - w / 2).clamp(min_x, max_x);

    let desired_y = dock_bar_bottom + (PREVIEW_GAP_LOGICAL * s).round() as i32 - shadow_top;
    let min_y = monitor.y;
    let max_y = (monitor.bottom() - h).max(min_y);
    let y = desired_y.clamp(min_y, max_y);
    (x, y)
}

/// 判断鼠标指针是否进入当前显示器顶部居中的胶囊吸附热区。
pub(super) fn is_cursor_in_top_capsule_zone(
    cursor_x: i32,
    cursor_y: i32,
    bar_rect: PhysicalRect,
    scale: f32,
) -> bool {
    let s = scale.clamp(1.0, 4.0);
    let pad_x = (SNAP_CAPSULE_PAD_X_LOGICAL * s).round() as i32;
    let hit_bottom = bar_rect.y + (SNAP_CAPSULE_HIT_H_LOGICAL * s).round() as i32;
    cursor_x >= bar_rect.x - pad_x
        && cursor_x <= bar_rect.right() + pad_x
        && cursor_y >= bar_rect.y
        && cursor_y <= hit_bottom
}

fn clone_pin_handle(handle: &PinWindowHandle) -> PinWindowHandle {
    match handle {
        #[cfg(target_os = "windows")]
        PinWindowHandle::DComp(w) => PinWindowHandle::DComp(w.clone()),
        PinWindowHandle::Slint(w) => PinWindowHandle::Slint(w.clone()),
    }
}

fn hide_pin_handle(handle: &PinWindowHandle) {
    match handle {
        #[cfg(target_os = "windows")]
        PinWindowHandle::DComp(win) => win.hide(),
        PinWindowHandle::Slint(weak) => {
            if let Some(win) = weak.upgrade() {
                let _ = win.hide();
            }
        }
    }
}

fn show_pin_handle(handle: &PinWindowHandle, focus: bool) {
    match handle {
        #[cfg(target_os = "windows")]
        PinWindowHandle::DComp(win) => {
            if focus {
                win.show_and_focus();
            } else {
                win.show();
            }
        }
        PinWindowHandle::Slint(weak) => {
            if let Some(win) = weak.upgrade() {
                let _ = win.show();
            }
        }
    }
}

fn apply_pin_geometry(handle: &PinWindowHandle, st: &crate::pin::PinState, refine: bool) {
    match handle {
        #[cfg(target_os = "windows")]
        PinWindowHandle::DComp(win) => win.apply_rect_fast(st, refine),
        PinWindowHandle::Slint(weak) => {
            if let Some(win) = weak.upgrade() {
                apply_rect(&win, st.window_rect());
            }
        }
    }
}

/// 将指定贴图收起到其所在显示器的顶部居中多色停靠栏。
pub(super) fn dock_pin_on_slint_thread(id: u64, restore_center_override: Option<(i32, i32)>) {
    dock_pin_to_monitor(id, restore_center_override, None);
}

fn dock_pin_to_monitor(
    id: u64,
    restore_center_override: Option<(i32, i32)>,
    target_monitor: Option<PhysicalRect>,
) {
    hide_pin_menu_on_slint_thread();
    set_top_edge_snap_hint(None, None);
    SUPPRESS_HOVER_UNTIL.with(|slot| {
        *slot.borrow_mut() =
            Some(Instant::now() + Duration::from_millis(POST_DOCK_HOVER_SUPPRESS_MS));
    });

    let prep = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        let (handle, st_rc) = {
            let entry = ctx.pin_wins.get(&id)?;
            (clone_pin_handle(&entry.win), entry.state.clone())
        };
        if st_rc.borrow().is_docked() {
            return None;
        }
        let current_center = st_rc.borrow().center_point();
        let restore_center = restore_center_override.unwrap_or(current_center);
        let (monitor_bounds, scale) = match target_monitor {
            Some(mb) => (mb, query_monitor_scale(mb)),
            None => query_monitor_for_point(current_center.0, current_center.1),
        };

        let used_colors: Vec<usize> = ctx
            .pin_wins
            .iter()
            .filter(|(&other_id, _)| other_id != id)
            .filter_map(|(_, slot)| match slot.state.borrow().dock_state {
                PinDockState::Docked {
                    monitor_bounds: mb,
                    color_index,
                    ..
                } if mb == monitor_bounds => Some(color_index),
                _ => None,
            })
            .collect();
        let color_index = pick_dock_color_index(&used_colors);

        {
            let mut st = st_rc.borrow_mut();
            st.dock_preview_max_px = None;
            st.dock_state = PinDockState::Docked {
                monitor_bounds,
                color_index,
                restore_center,
            };
        }
        ctx.pin_dock_bar_hovered = false;
        ctx.pin_dock_preview_hovered = false;
        ctx.pin_dock_hide_timer.stop();
        if ctx.pin_dock_preview == Some(id) {
            ctx.pin_dock_preview = None;
        }
        Some((handle, monitor_bounds, scale))
    });

    let Some((handle, monitor_bounds, scale)) = prep else {
        return;
    };

    hide_pin_handle(&handle);
    refresh_dock_bar_for_monitor(monitor_bounds, Some(scale));
}

/// 将贴边贴图恢复为正常置顶悬浮贴图；`restore_to_saved_pos` 为 true 时回到收起前原坐标。
pub(super) fn undock_pin_on_slint_thread(id: u64, restore_to_saved_pos: bool) {
    hide_pin_menu_on_slint_thread();

    let prep = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        let (handle, st_rc) = {
            let entry = ctx.pin_wins.get(&id)?;
            (clone_pin_handle(&entry.win), entry.state.clone())
        };
        let PinDockState::Docked {
            monitor_bounds,
            restore_center,
            ..
        } = st_rc.borrow().dock_state
        else {
            return None;
        };
        {
            let mut st = st_rc.borrow_mut();
            st.dock_state = PinDockState::Floating;
            st.dock_preview_max_px = None;
            if restore_to_saved_pos {
                st.set_center(restore_center.0, restore_center.1);
            }
        }
        if ctx.pin_dock_preview == Some(id) {
            ctx.pin_dock_preview = None;
            ctx.pin_dock_preview_hovered = false;
            ctx.pin_dock_hide_timer.stop();
        }
        Some((handle, st_rc, monitor_bounds))
    });

    let Some((handle, st_rc, monitor_bounds)) = prep else {
        return;
    };

    apply_pin_geometry(&handle, &st_rc.borrow(), true);
    show_pin_handle(&handle, restore_to_saved_pos);
    refresh_dock_bar_for_monitor(monitor_bounds, None);
}

/// 切换贴图的贴边/悬浮状态。
pub(super) fn toggle_pin_dock_on_slint_thread(id: u64) {
    let docked = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.pin_wins.get(&id))
            .is_some_and(|entry| entry.state.borrow().is_docked())
    });
    if docked {
        undock_pin_on_slint_thread(id, true);
    } else {
        dock_pin_on_slint_thread(id, None);
    }
}

/// 贴图被关闭后清理其所属显示器的停靠栏状态。
pub(super) fn cleanup_dock_after_pin_closed(id: u64, docked_monitor: Option<PhysicalRect>) {
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            if ctx.pin_dock_preview == Some(id) {
                ctx.pin_dock_preview = None;
                ctx.pin_dock_preview_hovered = false;
                ctx.pin_dock_hide_timer.stop();
            }
        }
    });
    if let Some(monitor_bounds) = docked_monitor {
        refresh_dock_bar_for_monitor(monitor_bounds, None);
    }
}

/// 预览态贴图鼠标悬停变化通知（用于配合 170ms 防抖隐藏）。
pub(super) fn notify_preview_pin_hover_changed(id: u64, hovered: bool) {
    let should_schedule_hide = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return false;
        };
        if ctx.pin_dock_preview != Some(id) {
            return false;
        }
        ctx.pin_dock_preview_hovered = hovered;
        if hovered {
            ctx.pin_dock_hide_timer.stop();
            false
        } else {
            !ctx.pin_dock_bar_hovered && !ctx.pin_menu_shown
        }
    });
    if should_schedule_hide {
        schedule_hide_preview_timer();
    }
}

/// 预览态贴图开始拖拽后若位移达到阈值，立刻脱离贴边转为正常置顶贴图。
pub(super) fn maybe_detach_preview_on_drag(id: u64, dx: i32, dy: i32) {
    if dx.abs() < DETACH_DRAG_THRESHOLD_PX && dy.abs() < DETACH_DRAG_THRESHOLD_PX {
        return;
    }
    let is_docked = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.pin_wins.get(&id))
            .is_some_and(|entry| entry.state.borrow().is_docked())
    });
    if is_docked {
        undock_pin_on_slint_thread(id, false);
    }
}

/// 拖动悬浮贴图过程中实时检测鼠标指针是否进入当前显示器顶部居中胶囊热区（纯内存查表，零每帧系统调用）。
pub(super) fn update_drag_top_edge_snap(id: u64, cursor_x: i32, cursor_y: i32) {
    if current_prefs().top_edge_behavior != PinTopEdgeBehavior::Snap {
        set_top_edge_snap_hint(None, None);
        return;
    }
    let is_floating = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.pin_wins.get(&id))
            .is_some_and(|entry| !entry.state.borrow().is_docked())
    });
    if !is_floating {
        set_top_edge_snap_hint(None, None);
        return;
    }
    let (monitor, scale) = DRAG_MONITORS_CACHE.with(|slot| {
        if let Some(monitors) = slot.borrow().as_ref() {
            find_monitor_for_point(cursor_x, cursor_y, monitors)
        } else {
            query_monitor_for_point(cursor_x, cursor_y)
        }
    });
    let tab_count = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.pin_dock_bars.get(&monitor))
            .map_or(0, |bar| bar.pin_ids.len())
    });
    let bar_rect = compute_dock_bar_rect(monitor, scale, tab_count, true);
    if is_cursor_in_top_capsule_zone(cursor_x, cursor_y, bar_rect, scale) {
        set_top_edge_snap_hint(Some(monitor), Some(scale));
    } else {
        set_top_edge_snap_hint(None, None);
    }
}

/// 拖拽结束时若仍处于顶边吸附状态，自动将贴图收起到顶边（并保留拖拽前的原坐标用于恢复）。
pub(super) fn finish_drag_top_edge_snap(id: u64, pre_drag_center: (i32, i32)) -> bool {
    end_drag_monitor_cache();
    let snap_monitor = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.pin_dock_snap_monitor)
    });
    let Some(target_monitor) = snap_monitor else {
        return false;
    };
    set_top_edge_snap_hint(None, None);
    if current_prefs().top_edge_behavior != PinTopEdgeBehavior::Snap {
        return false;
    }
    let is_floating = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.pin_wins.get(&id))
            .is_some_and(|entry| !entry.state.borrow().is_docked())
    });
    if !is_floating {
        return false;
    }
    dock_pin_to_monitor(id, Some(pre_drag_center), Some(target_monitor));
    true
}

fn set_top_edge_snap_hint(next_monitor: Option<PhysicalRect>, next_scale: Option<f32>) {
    let prev = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        if ctx.pin_dock_snap_monitor == next_monitor {
            return None;
        }
        let old = ctx.pin_dock_snap_monitor;
        ctx.pin_dock_snap_monitor = next_monitor;
        Some(old)
    });
    let Some(old_monitor) = prev else {
        return;
    };
    if let Some(old) = old_monitor {
        refresh_dock_bar_for_monitor(old, None);
    }
    if let Some(next) = next_monitor {
        refresh_dock_bar_for_monitor(next, next_scale);
    }
}

/// 响应「隐藏全部贴图」开关，同步隐藏或恢复各显示器停靠栏。
pub(super) fn set_all_dock_bars_hidden(hidden: bool) {
    if hidden {
        hide_current_preview_now();
    }
    let monitors: Vec<PhysicalRect> = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|ctx| ctx.pin_dock_bars.keys().copied().collect())
            .unwrap_or_default()
    });
    for monitor in monitors {
        if hidden {
            hide_dock_bar_window(monitor);
        } else {
            refresh_dock_bar_for_monitor(monitor, None);
        }
    }
}

pub(super) fn on_dock_tab_hovered(monitor: PhysicalRect, tab_idx: usize) {
    let suppressed =
        SUPPRESS_HOVER_UNTIL.with(|slot| slot.borrow().is_some_and(|until| Instant::now() < until));
    if suppressed {
        return;
    }
    let action = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        ctx.pin_dock_bar_hovered = true;
        ctx.pin_dock_hide_timer.stop();

        let bar = ctx.pin_dock_bars.get(&monitor)?;
        let pin_id = *bar.pin_ids.get(tab_idx)?;
        // 同一张贴图已经在预览中时直接返回，避免重复定位、重绘与窗口置顶导致的卡顿闪烁。
        if ctx.pin_dock_preview == Some(pin_id) {
            return None;
        }
        let scale = bar.scale;
        let tab_count = bar.pin_ids.len();
        let snap_hint = ctx.pin_dock_snap_monitor == Some(monitor);
        let prev_entry = ctx.pin_dock_preview.and_then(|p| {
            let e = ctx.pin_wins.get(&p)?;
            Some((clone_pin_handle(&e.win), e.state.clone()))
        });

        let entry = ctx.pin_wins.get(&pin_id)?;
        let handle = clone_pin_handle(&entry.win);
        let st_rc = entry.state.clone();
        ctx.pin_dock_preview = Some(pin_id);

        Some((prev_entry, handle, st_rc, scale, tab_count, snap_hint))
    });

    let Some((prev_entry, handle, st_rc, scale, tab_count, snap_hint)) = action else {
        return;
    };

    if let Some((prev_handle, prev_st)) = prev_entry {
        prev_st.borrow_mut().dock_preview_max_px = None;
        hide_pin_handle(&prev_handle);
    }

    let bar_rect = compute_dock_bar_rect(monitor, scale, tab_count, snap_hint);
    let tab_cx = compute_tab_center_x(bar_rect, scale, tab_idx);
    let max_edge_px = (PREVIEW_MAX_EDGE_LOGICAL * scale.clamp(1.0, 4.0)).round() as u32;
    {
        let mut st = st_rc.borrow_mut();
        st.dock_preview_max_px = Some(max_edge_px);
        let rect = st.window_rect();
        let m = st.metrics();
        let (px, py) = compute_dock_preview_pos(
            monitor,
            scale,
            tab_cx,
            bar_rect.bottom(),
            rect.width,
            rect.height,
            m.shadow_top,
        );
        let mut placed = rect;
        placed.x = px;
        placed.y = py;
        st.moved_to(placed);
    }
    apply_pin_geometry(&handle, &st_rc.borrow(), false);
    show_pin_handle(&handle, false);
    refresh_dock_bar_for_monitor(monitor, Some(scale));
}

pub(super) fn on_dock_tab_unhovered() {
    let should_schedule = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return false;
        };
        ctx.pin_dock_bar_hovered = false;
        ctx.pin_dock_preview.is_some() && !ctx.pin_dock_preview_hovered && !ctx.pin_menu_shown
    });
    if should_schedule {
        schedule_hide_preview_timer();
    }
}

pub(super) fn on_dock_tab_clicked(monitor: PhysicalRect, tab_idx: usize) {
    let pin_id = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.pin_dock_bars.get(&monitor))
            .and_then(|bar| bar.pin_ids.get(tab_idx).copied())
    });
    if let Some(id) = pin_id {
        undock_pin_on_slint_thread(id, true);
    }
}

#[cfg(target_os = "windows")]
pub(super) fn on_dock_tab_right_clicked_screen(
    monitor: PhysicalRect,
    tab_idx: usize,
    sx: i32,
    sy: i32,
) {
    let pin_id = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.pin_dock_bars.get(&monitor))
            .and_then(|bar| bar.pin_ids.get(tab_idx).copied())
    });
    if let Some(id) = pin_id {
        show_pin_menu_at_screen_pos(id, sx, sy);
    }
}

#[cfg(not(target_os = "windows"))]
fn on_dock_tab_right_clicked(monitor: PhysicalRect, tab_idx: usize, lx: f32, ly: f32) {
    let info = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let ctx = borrow.as_ref()?;
        let bar = ctx.pin_dock_bars.get(&monitor)?;
        let pin_id = *bar.pin_ids.get(tab_idx)?;
        let snap_hint = ctx.pin_dock_snap_monitor == Some(monitor);
        let bar_rect = compute_dock_bar_rect(monitor, bar.scale, bar.pin_ids.len(), snap_hint);
        let sx = bar_rect.x + (lx * bar.scale).round() as i32;
        let sy = bar_rect.y + (ly * bar.scale).round() as i32;
        Some((pin_id, sx, sy))
    });
    if let Some((pin_id, sx, sy)) = info {
        show_pin_menu_at_screen_pos(pin_id, sx, sy);
    }
}

fn schedule_hide_preview_timer() {
    SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return;
        };
        ctx.pin_dock_hide_timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(HIDE_DEBOUNCE_MS),
            move || {
                hide_preview_if_idle();
            },
        );
    });
}

fn hide_preview_if_idle() {
    let idle = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return false;
        };
        if ctx.pin_dock_bar_hovered || ctx.pin_dock_preview_hovered || ctx.pin_menu_shown {
            return false;
        }
        let Some(preview_id) = ctx.pin_dock_preview else {
            return false;
        };
        // 若正在拖拽预览图，绝不触发自动隐藏。
        #[cfg(target_os = "windows")]
        if let Some(entry) = ctx.pin_wins.get(&preview_id) {
            if let PinWindowHandle::DComp(win) = &entry.win {
                if win.drag_origin.borrow().is_some() {
                    return false;
                }
            }
        }
        let _ = preview_id;
        true
    });
    if idle {
        hide_current_preview_now();
    }
}

fn hide_current_preview_now() {
    let target = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        ctx.pin_dock_hide_timer.stop();
        let preview_id = ctx.pin_dock_preview.take()?;
        ctx.pin_dock_preview_hovered = false;
        let entry = ctx.pin_wins.get(&preview_id)?;
        let monitor = match entry.state.borrow().dock_state {
            PinDockState::Docked { monitor_bounds, .. } => Some(monitor_bounds),
            PinDockState::Floating => None,
        };
        entry.state.borrow_mut().dock_preview_max_px = None;
        Some((clone_pin_handle(&entry.win), monitor))
    });
    if let Some((handle, monitor)) = target {
        hide_pin_handle(&handle);
        if let Some(mb) = monitor {
            refresh_dock_bar_for_monitor(mb, None);
        }
    }
}

#[cfg(target_os = "windows")]
fn ensure_win_dock_bar(monitor: PhysicalRect, scale: f32) -> Option<std::rc::Rc<WinPinDockBar>> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.pin_dock_bars.get(&monitor).map(|b| b.win.clone()))
    });
    if let Some(bar) = existing {
        return Some(bar);
    }
    let bar = std::rc::Rc::new(WinPinDockBar::create(monitor, scale)?);
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.pin_dock_bars.insert(
                monitor,
                PinDockBarSlot {
                    win: bar.clone(),
                    shown: false,
                    pin_ids: Vec::new(),
                    scale,
                },
            );
        }
    });
    Some(bar)
}

#[cfg(not(target_os = "windows"))]
fn ensure_dock_bar_window(monitor: PhysicalRect, scale: f32) -> Option<PinDockWindow> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.pin_dock_bars.get(&monitor)?.win.upgrade())
    });
    if let Some(w) = existing {
        return Some(w);
    }

    let win = match PinDockWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 PinDockWindow 失败: {err}");
            return None;
        }
    };
    win.on_tab_hovered(move |idx| {
        if idx >= 0 {
            on_dock_tab_hovered(monitor, idx as usize);
        }
    });
    win.on_tab_unhovered(move || {
        on_dock_tab_unhovered();
    });
    win.on_tab_clicked(move |idx| {
        if idx >= 0 {
            on_dock_tab_clicked(monitor, idx as usize);
        }
    });
    win.on_tab_right_clicked(move |idx, lx, ly| {
        if idx >= 0 {
            on_dock_tab_right_clicked(monitor, idx as usize, lx, ly);
        }
    });
    win.window().on_close_requested(move || {
        hide_dock_bar_window(monitor);
        slint::CloseRequestResponse::HideWindow
    });

    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.pin_dock_bars.insert(
                monitor,
                PinDockBarSlot {
                    win: weak,
                    shown: false,
                    pin_ids: Vec::new(),
                    scale,
                },
            );
        }
    });
    Some(win)
}

fn hide_dock_bar_window(monitor: PhysicalRect) {
    #[cfg(target_os = "windows")]
    {
        let bar = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let entry = borrow.as_mut()?.pin_dock_bars.get_mut(&monitor)?;
            if !entry.shown {
                return None;
            }
            entry.shown = false;
            Some(entry.win.clone())
        });
        if let Some(win) = bar {
            win.hide();
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let win = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let bar = borrow.as_mut()?.pin_dock_bars.get_mut(&monitor)?;
            bar.shown = false;
            bar.win.upgrade()
        });
        if let Some(w) = win {
            let _ = w.hide();
        }
    }
}

fn refresh_dock_bar_for_monitor(monitor: PhysicalRect, scale_override: Option<f32>) {
    let all_hidden = crate::pin::are_pins_hidden();
    let (mut entries, snap_hint, preview_id) = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return (Vec::new(), false, None);
        };
        let list: Vec<(u64, usize)> = ctx
            .pin_wins
            .iter()
            .filter_map(|(&id, s)| match s.state.borrow().dock_state {
                PinDockState::Docked {
                    monitor_bounds,
                    color_index,
                    ..
                } if monitor_bounds == monitor => Some((id, color_index)),
                _ => None,
            })
            .collect();
        (
            list,
            ctx.pin_dock_snap_monitor == Some(monitor),
            ctx.pin_dock_preview,
        )
    });
    entries.sort_by_key(|&(id, _)| id);

    if all_hidden || (entries.is_empty() && !snap_hint) {
        hide_dock_bar_window(monitor);
        if entries.is_empty() {
            crate::memory::reclaim_after_transient_close();
        }
        return;
    }

    let scale = scale_override
        .or_else(|| {
            SLINT_CTX.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .and_then(|ctx| ctx.pin_dock_bars.get(&monitor))
                    .map(|bar| bar.scale)
            })
        })
        .unwrap_or_else(|| query_monitor_scale(monitor));

    let pin_ids: Vec<u64> = entries.iter().map(|&(id, _)| id).collect();
    let rect = compute_dock_bar_rect(monitor, scale, pin_ids.len(), snap_hint);

    #[cfg(target_os = "windows")]
    {
        let Some(bar) = ensure_win_dock_bar(monitor, scale) else {
            return;
        };
        let colors: Vec<rustpin_core::Rgba> = entries
            .iter()
            .map(|&(_, color_idx)| DOCK_TAB_PALETTE[color_idx % DOCK_TAB_PALETTE.len()])
            .collect();
        let active_idx = preview_id.and_then(|pid| entries.iter().position(|&(id, _)| id == pid));
        SLINT_CTX.with(|slot| {
            if let Some(entry) = slot
                .borrow_mut()
                .as_mut()
                .and_then(|ctx| ctx.pin_dock_bars.get_mut(&monitor))
            {
                entry.pin_ids = pin_ids;
                entry.scale = scale;
                entry.shown = true;
            }
        });
        bar.update_and_show(
            rect,
            scale,
            &colors,
            active_idx,
            snap_hint,
            theme::is_dark(),
            theme::accent(),
        );
    }

    #[cfg(not(target_os = "windows"))]
    {
        let Some(win) = ensure_dock_bar_window(monitor, scale) else {
            return;
        };
        let any_active = entries.iter().any(|&(id, _)| preview_id == Some(id));
        let tab_items: Vec<PinDockTabItem> = entries
            .iter()
            .map(|&(id, color_idx)| {
                let c = DOCK_TAB_PALETTE[color_idx % DOCK_TAB_PALETTE.len()];
                PinDockTabItem {
                    color: Color::from_argb_u8(255, c.r, c.g, c.b),
                    active: preview_id == Some(id),
                }
            })
            .collect();
        win.set_dark_mode(theme::is_dark());
        sync_palette(&win.global::<Palette>());
        win.set_tabs(ModelRc::new(VecModel::from(tab_items)));
        win.set_snap_hint(snap_hint);
        win.set_any_active(any_active);

        SLINT_CTX.with(|slot| {
            if let Some(bar) = slot
                .borrow_mut()
                .as_mut()
                .and_then(|ctx| ctx.pin_dock_bars.get_mut(&monitor))
            {
                bar.pin_ids = pin_ids;
                bar.scale = scale;
                bar.shown = true;
            }
        });
        win.window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                rect.width.max(1),
                rect.height.max(1),
            )));
        win.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(rect.x, rect.y),
        ));
        let _ = win.show();
    }
}
