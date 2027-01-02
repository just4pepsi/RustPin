//! 跨平台全屏截图选择与标注蒙层会话模块。

mod actions;
mod input;
mod monitor;
mod shared;

#[cfg(target_os = "windows")]
pub(crate) use monitor::MonitorDirtyBlit;
pub(crate) use monitor::MonitorFrame;
pub use monitor::PinViewport;
use shared::{current_cursor_pos, set_cursor_pos, OverlayCore};
pub(crate) use shared::{notify_controller_done, OverlayShared};

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalRect};
use rustpin_platform::{collect_window_elements, SnapWindow};

use crate::config::AnnotationPrefs;
use crate::session::{CaptureOutcome, CaptureSession};

static NEXT_OVERLAY_ID: AtomicU64 = AtomicU64::new(1);

type PendingElements = Arc<Mutex<Option<Vec<Vec<PhysicalRect>>>>>;
type PendingQrResult = Arc<Mutex<Option<(u64, Vec<rustpin_ocr::QrDetection>)>>>;
type PendingOcrResult = Arc<Mutex<Option<(u64, Result<rustpin_ocr::OcrResult, String>)>>>;
type PendingTransResult =
    Arc<Mutex<Option<(u64, Result<crate::translate_ui::TranslationOutput, String>)>>>;

/// 与 `ui/overlay_window.slint` `cursor-kind` 一一对应的跨平台光标枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum OverlayCursor {
    Arrow = 0,
    Hand = 1,
    Cross = 2,
    SizeAll = 3,
    IBeam = 4,
    SizeNs = 5,
    SizeEw = 6,
    SizeNwSe = 7,
    SizeNeSw = 8,
    Hidden = 9,
}

/// 跨平台键盘事件抽象，由 `overlay_host` 从 Slint `KeyEvent` 映射。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKey {
    Escape,
    Return,
    Backspace,
    Delete,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F2,
    Shift,
    Char(char),
}

/// 单次截图蒙层结束时的完整输出结果。
pub struct OverlayResult {
    pub snapshot: CapturedFrame,
    pub outcome: Option<CaptureOutcome>,
    pub annotation_prefs: AnnotationPrefs,
    pub corner_level: u32,
    /// 本轮通过快捷键切换后的下次截图 `capture_cursor` 状态（未切换时为 `None`）。
    pub next_capture_cursor: Option<bool>,
    /// 本轮结束后工具栏「保存」组合按钮记住的快速保存模式状态。
    pub save_quick_mode: bool,
}

/// 单次事件处理后需要宿主窗口层执行的副作用。
#[derive(Debug, Clone, Default)]
pub struct OverlayEffects {
    pub finish: bool,
    pub open_url: Option<String>,
    pub pin_frame: Option<CapturedFrame>,
    pub start_refresh: bool,
    pub stop_refresh: bool,
}

/// 截图蒙层启动偏好与初始状态配置。
pub struct OverlayOptions {
    pub show_shortcut_guide: bool,
    pub default_window_snap: bool,
    pub quick_copy_mode: bool,
    pub record_select_mode: bool,
    pub demo_canvas_mode: bool,
    pub captured_cursor: Option<rustpin_core::CapturedCursor>,
    pub show_cursor: bool,
    pub last_selection: Option<PhysicalRect>,
    pub initial_selection: Option<PhysicalRect>,
    pub initial_corner_radius: u32,
    pub save_quick_mode: bool,
    pub annotation_prefs: AnnotationPrefs,
    pub pin_viewport: Option<PinViewport>,
    pub ocr_config: rustpin_ocr::OcrConfig,
    pub translate_config: rustpin_ocr::TranslationConfig,
}

/// 为每块显示器独立创建物理像素 1:1 贴合的全屏无边框 Slint `OverlayWindow`。
pub struct ActiveOverlay {
    id: u64,
    shared: Arc<Mutex<OverlayShared>>,
    closed: bool,
}

impl ActiveOverlay {
    pub fn start(
        monitors: Vec<MonitorInfo>,
        snapshot: CapturedFrame,
        snap_windows: Vec<SnapWindow>,
        options: OverlayOptions,
    ) -> Result<Self, rustpin_platform::PlatformError> {
        let id = NEXT_OVERLAY_ID.fetch_add(1, Ordering::Relaxed);
        let cursor = current_cursor_pos(&monitors);
        let uia_targets: Vec<(isize, PhysicalRect)> =
            snap_windows.iter().map(|w| (w.handle, w.bounds)).collect();
        let snap_cancel = Arc::new(AtomicBool::new(false));
        let pending_elements = Arc::new(Mutex::new(None));

        let mut session = CaptureSession::new(snapshot, monitors.clone(), snap_windows, cursor);
        session.apply_preferences(
            options.show_shortcut_guide,
            options.default_window_snap,
            options.last_selection,
        );
        session.quick_copy_mode = options.quick_copy_mode;
        session.record_select_mode = options.record_select_mode;
        if options.pin_viewport.is_none()
            && !options.demo_canvas_mode
            && !options.record_select_mode
        {
            session.captured_cursor = options.captured_cursor;
            session.show_cursor = options.show_cursor && session.captured_cursor.is_some();
        }
        session.apply_annotation_prefs(&options.annotation_prefs);
        session.save_mode = if options.save_quick_mode {
            crate::session::SaveMode::QuickSave
        } else {
            crate::session::SaveMode::SaveAs
        };
        if !options.demo_canvas_mode
            && !options.record_select_mode
            && options.pin_viewport.is_none()
        {
            session.capture_corner_radius = options
                .initial_corner_radius
                .min(session.max_capture_corner_radius());
        }
        if options.demo_canvas_mode {
            let mon_bounds = monitors
                .iter()
                .find(|m| m.bounds.contains(cursor))
                .or_else(|| monitors.iter().find(|m| m.is_primary))
                .or_else(|| monitors.first())
                .map(|m| m.bounds);
            session.demo_canvas_mode = true;
            session.selection = mon_bounds;
            session.hovered_snap = None;
            session.show_guide_enabled = false;
            session.canvas.active_tool = Some(crate::canvas::ToolKind::Pen);
        }
        if let Some(sel) = options.initial_selection {
            session.selection = Some(sel);
            session.hovered_snap = None;
        }
        if let Some(viewport) = &options.pin_viewport {
            session.pin_image_bounds = Some(viewport.frame.bounds);
            session.selection = Some(viewport.screen_rect);
            viewport.copy_visible_pixels(&mut session.snapshot, viewport.screen_rect);
        }

        let initial_focus_monitor = monitors
            .iter()
            .position(|m| m.bounds.contains(cursor))
            .unwrap_or(0);

        let mut monitor_frames = Vec::with_capacity(monitors.len());
        for idx in 0..monitors.len() {
            monitor_frames.push(MonitorFrame::new(&session, idx));
        }

        let mut shared_state = OverlayShared {
            id,
            core: Some(OverlayCore {
                session,
                pin_viewport: options.pin_viewport,
                monitors: monitor_frames,
            }),
            ocr_config: options.ocr_config,
            translate_config: options.translate_config,
            render_epoch: 0,
            outcome: None,
            notified_done: false,
            snap_cancel: Arc::clone(&snap_cancel),
            pending_elements: Arc::clone(&pending_elements),
            qr_epoch: 0,
            pending_qr: Arc::new(Mutex::new(None)),
            ocr_epoch: 0,
            pending_ocr: Arc::new(Mutex::new(None)),
            pending_trans: Arc::new(Mutex::new(None)),
            initial_focus_monitor,
            open_url_request: None,
            pin_frame_request: None,
            start_refresh_request: false,
            stop_refresh_request: false,
        };

        if shared_state
            .session()
            .is_some_and(|s| s.selection.is_some())
            && shared_state
                .core
                .as_ref()
                .is_some_and(|c| c.pin_viewport.is_none())
        {
            shared_state.schedule_qr_scan();
        }

        let shared = Arc::new(Mutex::new(shared_state));
        crate::settings_ui::open_overlay(Arc::clone(&shared))?;

        // 后台异步扫描可见窗口的 UIA 控件树，完成后唤醒 Slint 线程刷新最小单元吸附。
        if !uia_targets.is_empty() {
            std::thread::spawn(move || {
                let elements = collect_window_elements(&uia_targets, &snap_cancel);
                if snap_cancel.load(Ordering::Relaxed) {
                    return;
                }
                if let Ok(mut guard) = pending_elements.lock() {
                    *guard = Some(elements);
                }
                crate::settings_ui::wake_overlay(id);
            });
        }

        Ok(Self {
            id,
            shared,
            closed: false,
        })
    }

    /// 确认复制当前选区（或当前悬停吸附区域 / 全屏）到剪贴板并结束蒙层。
    pub fn confirm_copy(&self) -> bool {
        let (ok, should_notify) = if let Ok(mut guard) = self.shared.lock() {
            let outcome = guard.session().and_then(CaptureSession::confirm_copy);
            if let Some(outcome) = outcome {
                guard.finish(outcome);
                (true, guard.take_done_notification())
            } else {
                (false, false)
            }
        } else {
            (false, false)
        };
        if ok {
            crate::settings_ui::close_overlay(self.id);
            if should_notify {
                notify_controller_done();
            }
        }
        ok
    }

    /// 若当前截图会话存在有效选区（或翻译态选区），提交未完成文字并直接贴图选区；
    /// 无选区时返回 `false`，交由调用方回退为贴图剪贴板内容。
    pub fn confirm_pin_if_selected(&self) -> bool {
        let (ok, should_notify) = if let Ok(mut guard) = self.shared.lock() {
            let outcome = guard.core.as_mut().and_then(|core| {
                let outcome = if core.session.ocr_overlay.mode
                    == crate::session::OcrOverlayMode::Translated
                    && !core.session.ocr_overlay.selection.is_empty()
                {
                    Some(CaptureOutcome::PinTranslatedImage(
                        core.session.ocr_overlay.selection,
                    ))
                } else {
                    core.session
                        .selection
                        .filter(|r| !r.is_empty())
                        .map(CaptureOutcome::PinImage)
                };
                if outcome.is_some() && core.session.canvas.is_editing_text() {
                    core.session.canvas.commit_text();
                }
                outcome
            });
            if let Some(outcome) = outcome {
                guard.finish(outcome);
                (true, guard.take_done_notification())
            } else {
                (false, false)
            }
        } else {
            (false, false)
        };
        if ok {
            crate::settings_ui::close_overlay(self.id);
            if should_notify {
                notify_controller_done();
            }
        }
        ok
    }

    pub fn take_result(mut self) -> OverlayResult {
        self.closed = true;
        crate::settings_ui::close_overlay(self.id);
        let mut guard = self.shared.lock().expect("overlay mutex poisoned");
        guard
            .take_result()
            .expect("active overlay already consumed")
    }
}

impl Drop for ActiveOverlay {
    fn drop(&mut self) {
        if !self.closed {
            self.closed = true;
            if let Ok(guard) = self.shared.lock() {
                guard.snap_cancel.store(true, Ordering::Relaxed);
            }
            crate::settings_ui::close_overlay(self.id);
        }
    }
}
