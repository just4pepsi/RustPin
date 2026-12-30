//! 长截图（滚动截屏）会话控制、工具栏事件与自动采集调度。

mod auto_scroll;
mod preview;

use std::cell::RefCell;
use std::time::{Duration, Instant};

use rustpin_capture::capture_region;
use rustpin_core::{CapturedFrame, PhysicalRect};
use rustpin_platform::{
    save_png_with_dialog, wait_compositor_frame, write_image_to_clipboard, PlatformError,
    WindowHandle,
};
use rustpin_stitch::{ScrollStitcher, StitchDirection, StitchUpdate};
use tracing::{error, info, warn};

use crate::controller_bus::{self, ControllerMsg};
use crate::floating_ui::{
    compute_floating_bar_pos, monitor_work_area_for_rect, scale_factor_for_rect, GlobalEscGuard,
    HollowFrameWindow,
};
use crate::image_editor;
use crate::pin;
use auto_scroll::{AutoScrollController, AutoScrollTarget};
use preview::{build_preview_snapshot, sync_preview_window, PreviewMetrics};

const DIRECTION_OPTIONS: [StitchDirection; 2] =
    [StitchDirection::Vertical, StitchDirection::Horizontal];
pub(crate) const DIRECTION_MENU_ITEMS: [&str; 2] = ["纵向（向下）", "横向（向右）"];

/// 注册在主控制器窗口上的长截图 Esc 热键 ID。
pub const HOTKEY_ESC_STITCH: i32 = 0x5101;

const CAPTURE_TICK_MS: u64 = 80;
const AUTO_SCROLL_TICK_MS: u64 = 16;
const AUTO_SCROLL_IDLE: Duration = Duration::from_millis(1400);
const AUTO_SCROLL_INITIAL_IDLE: Duration = Duration::from_millis(2800);
const SMOOTH_WHEEL_DELTA: i16 = 10;
const COARSE_FULL_DELTA: i16 = 120;
const COARSE_POST_DELAY: Duration = Duration::from_millis(550);
const SEND_INPUT_FALLBACK_DELAY: Duration = Duration::from_millis(1050);
/// `SYNCHRONIZE | TIMER_MODIFY_STATE`，满足高精度等待计时器设置与等待的最小权限。
#[cfg(target_os = "windows")]
const WAITABLE_TIMER_ACCESS: u32 = 0x0010_0002;

/// 发送给 Slint 长截图工具栏的轻量视图快照。
#[derive(Debug, Clone)]
pub(crate) struct StitchBarSnapshot {
    pub size_label: String,
    pub is_horizontal: bool,
    pub auto_scrolling: bool,
    pub popup_open: bool,
    pub selected_direction: i32,
    pub popup_anchor_x: f32,
    pub pos: Option<(i32, i32)>,
}

/// 长截图实时预览帧，窗口和采集区均使用虚拟桌面物理坐标。
#[derive(Debug, Clone)]
pub(crate) struct StitchPreviewSnapshot {
    pub bounds: PhysicalRect,
    capture_rect: PhysicalRect,
    pub bgra: Vec<u8>,
}

impl StitchPreviewSnapshot {
    /// 只有系统确实排除了预览窗，才允许它覆盖采集区。
    pub(crate) fn can_show(&self, excluded_from_capture: bool) -> bool {
        excluded_from_capture || self.bounds.intersect(&self.capture_rect).is_none()
    }
}

/// 由 Slint 长截图工具栏发回主线程的事件。
#[derive(Debug, Clone)]
pub(crate) enum StitchBarEvent {
    Button {
        kind: String,
        anchor_x: f32,
    },
    SelectDirection(usize),
    DismissPopup,
    DragStarted,
    DragEnded,
    Escape,
    HwndsChanged {
        bar: PhysicalRect,
        bar_hwnd: isize,
        popup_hwnd: isize,
        preview_hwnd: isize,
    },
}

pub(crate) fn post_bar_event(event: StitchBarEvent) {
    controller_bus::send(ControllerMsg::StitchBarEvent(event));
}

pub(super) struct StitchSessionState {
    pub(super) rect: PhysicalRect,
    scale: f32,
    _frame: HollowFrameWindow,
    preview_hwnd_raw: isize,
    bar_hwnd_raw: isize,
    popup_hwnd_raw: isize,
    bar_rect: PhysicalRect,
    esc_guard: GlobalEscGuard,
    preview: PreviewMetrics,
    preview_bgra: Vec<u8>,
    direction: StitchDirection,
    pub(super) stitcher: ScrollStitcher,
    auto_scroll: AutoScrollController,
    capture_err_logged: bool,
    dragging_bar: bool,
    popup_open: bool,
    popup_anchor_x: f32,
    capture_timer: slint::Timer,
}

impl StitchSessionState {
    fn bar_snapshot(&self, pos: Option<(i32, i32)>) -> StitchBarSnapshot {
        StitchBarSnapshot {
            size_label: format!(
                "{}×{}",
                self.stitcher.total_width(),
                self.stitcher.total_height()
            ),
            is_horizontal: self.direction == StitchDirection::Horizontal,
            auto_scrolling: self.auto_scroll.is_active(),
            popup_open: self.popup_open,
            selected_direction: direction_index(self.direction) as i32,
            popup_anchor_x: self.popup_anchor_x,
            pos,
        }
    }
}

fn sync_stitch_bar(state: &StitchSessionState) {
    crate::settings_ui::show_stitch_bar(state.bar_snapshot(None));
}

thread_local! {
    static ACTIVE_STITCH: RefCell<Option<StitchSessionState>> = const { RefCell::new(None) };
}

/// 当前是否存在正在运行的长截图会话。
pub fn is_active() -> bool {
    ACTIVE_STITCH.with(|slot| slot.borrow().is_some())
}

/// 启动长截图悬浮框、侧边实时缩略图预览窗与 Slint 控制工具栏。
pub fn spawn_stitch_session(owner: WindowHandle, rect: PhysicalRect) -> Result<(), PlatformError> {
    close_active_stitch();

    // 等待桌面合成器完成帧提交，确保刚关闭的全屏截图蒙层已从桌面表面移除，避免首帧误抓暗色蒙层残影。
    wait_compositor_frame();
    wait_compositor_frame();

    let first_frame = capture_region(rect)
        .map_err(|err| PlatformError::Native(format!("initial capture failed: {err}")))?;
    let direction = StitchDirection::Vertical;
    let stitcher = ScrollStitcher::with_direction(&first_frame, direction);

    let scale = scale_factor_for_rect(rect);
    let (bar_w, bar_h) = crate::theme::ToolbarTheme::for_scale(scale).stitch_bar_initial_size();
    let (bar_x, bar_y) = compute_floating_bar_pos(rect, bar_w, bar_h, scale);
    let bar_rect = PhysicalRect::new(bar_x, bar_y, bar_w as u32, bar_h as u32);

    let bounds = monitor_work_area_for_rect(rect);
    let preview = PreviewMetrics::compute(rect, direction, scale, bar_rect, bounds);

    let esc_guard = GlobalEscGuard::register(owner, HOTKEY_ESC_STITCH);
    let preview_bgra = vec![0u8; preview.max_buffer_bytes()];
    let capture_timer = slint::Timer::default();
    capture_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(CAPTURE_TICK_MS),
        on_capture_timer,
    );

    // 先完成全部状态与缩略图首帧采样，再在同一批次显示工具栏、缩略图与蓝框，避免逐窗弹出。
    let mut state = StitchSessionState {
        rect,
        scale,
        _frame: HollowFrameWindow::empty(),
        preview_hwnd_raw: 0,
        bar_hwnd_raw: 0,
        popup_hwnd_raw: 0,
        bar_rect,
        esc_guard,
        preview,
        preview_bgra,
        direction,
        stitcher,
        auto_scroll: AutoScrollController::new(Instant::now()),
        capture_err_logged: false,
        dragging_bar: false,
        popup_open: false,
        popup_anchor_x: 0.0,
        capture_timer,
    };
    // 蓝框、原生缩略图与 Slint 工具栏按冷/热态协同呈现：
    // 若工具栏已缓存热 HWND，三者在 2ms 内同步显现；首次冷启动时先将蓝框与缩略图保持 DWM 遮蔽，
    // 待工具栏首帧就绪后在同一 DWM 帧瞬间齐现，消除“先出蓝框、第二秒再出工具栏与缩略图”的割裂感。
    let wait_for_bar = !crate::settings_ui::is_stitch_bar_warm();
    let init_snap = state.bar_snapshot(Some((bar_x, bar_y)));
    let preview_snap = build_preview_snapshot(&mut state);
    state._frame = HollowFrameWindow::new_synced(rect, crate::theme::accent(), wait_for_bar);
    crate::settings_ui::show_stitch_preview(preview_snap);
    crate::settings_ui::show_stitch_bar(init_snap);
    ACTIVE_STITCH.with(|slot| *slot.borrow_mut() = Some(state));

    info!(
        width = rect.width,
        height = rect.height,
        "started long screenshot session"
    );
    Ok(())
}

fn close_active_stitch() {
    crate::settings_ui::hide_stitch_bar();
    let old = ACTIVE_STITCH.with(|slot| slot.borrow_mut().take());
    if let Some(mut state) = old {
        state.capture_timer.stop();
        state.auto_scroll.stop();
        drop(state);
        crate::memory::reclaim_after_transient_close();
    }
}

fn direction_index(direction: StitchDirection) -> usize {
    match direction {
        StitchDirection::Vertical => 0,
        StitchDirection::Horizontal => 1,
    }
}

fn switch_stitch_direction(state: &mut StitchSessionState, new_dir: StitchDirection) {
    state.popup_open = false;
    if new_dir == state.direction {
        sync_stitch_bar(state);
        return;
    }

    if state.auto_scroll.is_active() {
        state.auto_scroll.stop();
    }
    state.direction = new_dir;

    if let Ok(fresh) = capture_region(state.rect) {
        state.stitcher = ScrollStitcher::with_direction(&fresh, new_dir);
    }

    let bounds = monitor_work_area_for_rect(state.rect);
    state.preview =
        PreviewMetrics::compute(state.rect, new_dir, state.scale, state.bar_rect, bounds);
    let min_bytes = state.preview.max_buffer_bytes();
    if state.preview_bgra.len() < min_bytes {
        state.preview_bgra.resize(min_bytes, 0);
    }
    sync_preview_window(state);
    sync_stitch_bar(state);
    info!(
        direction = new_dir.label(),
        "switched long screenshot direction"
    );
}

fn export_snapshot() -> Option<CapturedFrame> {
    ACTIVE_STITCH.with(|slot| slot.borrow().as_ref().map(|s| s.stitcher.snapshot()))
}

/// 直接向选区中心下的目标窗口投递平滑滚轮消息（纵向 `WM_MOUSEWHEEL` / 横向 `WM_MOUSEHWHEEL`），
pub fn handle_esc_hotkey() {
    if is_active() {
        close_active_stitch();
    }
}

/// 处理来自 Slint 长截图工具栏的交互事件（由主控制器消息总线转发）。
pub(crate) fn handle_bar_event(event: StitchBarEvent) {
    match event {
        StitchBarEvent::Escape => close_active_stitch(),
        StitchBarEvent::DragStarted => {
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.popup_open = false;
                    state.dragging_bar = true;
                    sync_stitch_bar(state);
                }
            });
        }
        StitchBarEvent::DragEnded => {
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.dragging_bar = false;
                }
            });
        }
        StitchBarEvent::DismissPopup => {
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if state.popup_open {
                        state.popup_open = false;
                        sync_stitch_bar(state);
                    }
                }
            });
        }
        StitchBarEvent::HwndsChanged {
            bar,
            bar_hwnd,
            popup_hwnd,
            preview_hwnd,
        } => {
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.bar_rect = bar;
                    state.bar_hwnd_raw = bar_hwnd;
                    state.popup_hwnd_raw = popup_hwnd;
                    state.preview_hwnd_raw = preview_hwnd;
                }
            });
        }
        StitchBarEvent::SelectDirection(idx) => {
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if let Some(&dir) = DIRECTION_OPTIONS.get(idx) {
                        switch_stitch_direction(state, dir);
                    }
                }
            });
        }
        StitchBarEvent::Button { kind, anchor_x } => match kind.as_str() {
            "direction" => {
                ACTIVE_STITCH.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut() {
                        state.popup_open = !state.popup_open;
                        state.popup_anchor_x = anchor_x;
                        sync_stitch_bar(state);
                    }
                });
            }
            "auto_scroll" => {
                ACTIVE_STITCH.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut() {
                        state.popup_open = false;
                        if !state.auto_scroll.is_active() {
                            let target = AutoScrollTarget {
                                rect: state.rect,
                                direction: state.direction,
                                excluded: [
                                    state.bar_hwnd_raw,
                                    state.preview_hwnd_raw,
                                    state.popup_hwnd_raw,
                                    0,
                                    0,
                                ],
                            };
                            state.auto_scroll.start(target, Instant::now());
                        } else {
                            state.auto_scroll.stop();
                        }
                        sync_stitch_bar(state);
                    }
                });
            }
            "annotate" => {
                let frame = ACTIVE_STITCH.with(|slot| {
                    let slot = slot.borrow();
                    let state = slot.as_ref()?;
                    let mut frame = state.stitcher.snapshot();
                    frame.bounds.x = state.rect.x;
                    frame.bounds.y = state.rect.y;
                    Some(frame)
                });
                if let Some(frame) = frame {
                    close_active_stitch();
                    if let Err(err) = image_editor::open_image_editor(frame) {
                        error!("failed to open long screenshot image editor: {err}");
                    }
                }
            }
            "pin" => {
                if let Some(frame) = export_snapshot() {
                    close_active_stitch();
                    crate::controller_bus::send(
                        crate::controller_bus::ControllerMsg::ArchiveHistory {
                            frame: frame.clone(),
                            category: crate::history::HistoryCategory::Pin,
                            kind: "长截图 · 贴图",
                        },
                    );
                    if let Err(err) = pin::spawn_pin_window(frame) {
                        error!("failed to pin stitched image: {err}");
                    }
                }
            }
            "save" => {
                if let Some(frame) = export_snapshot() {
                    close_active_stitch();
                    crate::controller_bus::send(
                        crate::controller_bus::ControllerMsg::ArchiveHistory {
                            frame: frame.clone(),
                            category: crate::history::HistoryCategory::Screenshot,
                            kind: "长截图 · 保存",
                        },
                    );
                    match save_png_with_dialog(WindowHandle::NONE, &frame) {
                        Ok(Some(path)) => info!(?path, "saved stitched PNG"),
                        Ok(None) => {}
                        Err(err) => error!("failed to save stitched PNG: {err}"),
                    }
                }
            }
            "copy" => {
                if let Some(frame) = export_snapshot() {
                    close_active_stitch();
                    crate::controller_bus::send(
                        crate::controller_bus::ControllerMsg::ArchiveHistory {
                            frame: frame.clone(),
                            category: crate::history::HistoryCategory::Screenshot,
                            kind: "长截图 · 复制",
                        },
                    );
                    if let Err(err) = write_image_to_clipboard(&frame) {
                        error!("failed to copy stitched image: {err}");
                    }
                }
            }
            "cancel" => close_active_stitch(),
            _ => {}
        },
    }
}

fn on_capture_timer() {
    let mut should_close = false;
    ACTIVE_STITCH.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            if state.esc_guard.poll_fallback_pressed() {
                should_close = true;
                return;
            }
            if state.dragging_bar {
                return;
            }
            match capture_region(state.rect) {
                Ok(frame) => {
                    let now = Instant::now();
                    match state.stitcher.add_frame(&frame) {
                        StitchUpdate::Appended { .. } => {
                            state.auto_scroll.note_appended(now);
                            sync_stitch_bar(state);
                            sync_preview_window(state);
                        }
                        _ if state.auto_scroll.is_idle_timeout(now) => {
                            state.auto_scroll.stop();
                            sync_stitch_bar(state);
                        }
                        _ => {}
                    }
                }
                Err(err) => {
                    if !state.capture_err_logged {
                        state.capture_err_logged = true;
                        warn!("long screenshot capture_region failed: {err}");
                    }
                }
            }
        }
    });
    if should_close {
        close_active_stitch();
    }
}
