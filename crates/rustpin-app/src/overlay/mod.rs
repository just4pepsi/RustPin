//! 跨平台全屏截图选择与标注蒙层会话模块。
//!
//! 职责划分：
//! - mod.rs：[OverlayShared] 核心状态、多显示器帧缓存、增量渲染、IME、实时刷新与 [ActiveOverlay] 生命周期；
//! - input：指针、滚轮与键盘事件分发；
//! - ctions：工具栏动作、内联 OCR/翻译、二维码扫描、贴图滚动与结果回收。

mod actions;
mod input;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalPoint, PhysicalRect};
use rustpin_platform::{collect_window_elements, SnapWindow};

use crate::canvas::ToolKind;
use crate::color_picker::PickerHit;
use crate::config::AnnotationPrefs;
use crate::controller_bus::{self, ControllerMsg};
use crate::render::{render_monitor_incremental, MonitorCache, MonitorRenderState};
use crate::session::{
    ArrowHit, CaptureOutcome, CaptureSession, DragMode, HitTarget, PolylineHit, ResizeHandle,
    ShapeHit, TextHit, TopBadgeButton,
};
use crate::size_editor::SizeEditorHit;
use crate::text_engine::draw_runs_bgra;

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

/// 单次事件处理后需要宿主窗口层执行的副作用。
#[derive(Debug, Clone, Default)]
pub struct OverlayEffects {
    pub finish: bool,
    pub open_url: Option<String>,
    pub start_refresh: bool,
    pub stop_refresh: bool,
}

/// 贴图二次标注（尤其是超长图/超屏图）时的滚动视口状态。
pub struct PinViewport {
    frame: CapturedFrame,
    screen_rect: PhysicalRect,
}

impl PinViewport {
    pub fn new(mut frame: CapturedFrame, monitor: &MonitorInfo) -> Self {
        let mb = monitor.bounds;
        let scale = monitor.scale_factor().clamp(1.0, 3.0);
        let side = ((16.0 * scale).round() as u32).min(mb.width / 8);
        let top = ((34.0 * scale).round() as u32).min(mb.height / 8);
        let bottom = ((124.0 * scale).round() as u32).min(mb.height / 3);
        let available_w = mb.width - side * 2;
        let available_h = mb.height - top - bottom;
        let width = frame.width().min(available_w);
        let height = frame.height().min(available_h);
        let x = mb.x + (side + (available_w - width) / 2) as i32;
        let y = mb.y + (top + (available_h - height) / 2) as i32;
        frame.bounds.x = x;
        frame.bounds.y = y;
        Self {
            frame,
            screen_rect: PhysicalRect::new(x, y, width, height),
        }
    }

    fn copy_visible_pixels(&self, snapshot: &mut CapturedFrame, visible: PhysicalRect) {
        let source_x = (visible.x - self.frame.bounds.x) as usize * 4;
        let source_y = (visible.y - self.frame.bounds.y) as usize;
        let dest_x = (visible.x - snapshot.bounds.x) as usize * 4;
        let dest_y = (visible.y - snapshot.bounds.y) as usize;
        let source_stride = self.frame.width() as usize * 4;
        let dest_stride = snapshot.width() as usize * 4;
        let row_bytes = visible.width as usize * 4;
        for row in 0..visible.height as usize {
            let src = (source_y + row) * source_stride + source_x;
            let dst = (dest_y + row) * dest_stride + dest_x;
            snapshot.bgra[dst..dst + row_bytes]
                .copy_from_slice(&self.frame.bgra[src..src + row_bytes]);
        }
    }
}

/// 单次增量渲染返回给宿主窗口的脏区位图更新说明。
#[cfg(target_os = "windows")]
pub(crate) struct MonitorDirtyBlit {
    pub dirty_rects: Vec<PhysicalRect>,
    pub full_redraw: bool,
}

/// 单块显示器的纯 Rust 增量渲染缓存与帧状态。
///
/// - Windows 宿主直接把像素渲染进 `CreateDIBSection` 后备缓冲，零额外 `bgra`/`rgba_buf` 拷贝；
/// - 非 Windows（macOS/Linux）宿主通过 `SharedPixelBuffer<Rgba8Pixel>` 驱动 Slint `OverlayWindow`。
pub(crate) struct MonitorFrame {
    pub monitor_index: usize,
    pub bounds: PhysicalRect,
    pub scale: f32,
    width: usize,
    height: usize,
    #[cfg(not(target_os = "windows"))]
    bgra: Vec<u8>,
    #[cfg(not(target_os = "windows"))]
    rgba_buf: slint::SharedPixelBuffer<slint::Rgba8Pixel>,
    cache: MonitorCache,
    render_state: MonitorRenderState,
    last_monitor_bounds: PhysicalRect,
    last_rendered_epoch: u64,
    last_bg_epoch: u64,
    presented_once: bool,
}

impl MonitorFrame {
    fn new(session: &CaptureSession, monitor_index: usize) -> Self {
        let monitor = &session.monitors[monitor_index];
        let bounds = monitor.bounds;
        let scale = monitor.scale_factor().clamp(1.0, 3.0);
        let width = bounds.width as usize;
        let height = bounds.height as usize;
        let cache = MonitorCache::build(&session.snapshot, monitor);
        #[cfg(not(target_os = "windows"))]
        let mut frame = {
            let byte_len = width.saturating_mul(height).saturating_mul(4);
            Self {
                monitor_index,
                bounds,
                scale,
                width,
                height,
                bgra: vec![0u8; byte_len],
                rgba_buf: slint::SharedPixelBuffer::new(width as u32, height as u32),
                cache,
                render_state: MonitorRenderState::default(),
                last_monitor_bounds: bounds,
                last_rendered_epoch: u64::MAX,
                last_bg_epoch: session.demo_bg_epoch,
                presented_once: false,
            }
        };
        #[cfg(not(target_os = "windows"))]
        {
            let _ = frame.render_if_dirty(session, 0);
            frame
        }
        #[cfg(target_os = "windows")]
        {
            Self {
                monitor_index,
                bounds,
                scale,
                width,
                height,
                cache,
                render_state: MonitorRenderState::default(),
                last_monitor_bounds: bounds,
                last_rendered_epoch: u64::MAX,
                last_bg_epoch: session.demo_bg_epoch,
                presented_once: false,
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn render_into_bgra(
        &mut self,
        session: &CaptureSession,
        epoch: u64,
        dst_bgra: &mut [u8],
    ) -> Option<MonitorDirtyBlit> {
        let expected = self.width.saturating_mul(self.height).saturating_mul(4);
        if expected == 0 || dst_bgra.len() < expected {
            return None;
        }
        if self.presented_once && self.last_rendered_epoch == epoch {
            return None;
        }
        let monitor = &session.monitors[self.monitor_index];
        if self.last_monitor_bounds != monitor.bounds || self.last_bg_epoch != session.demo_bg_epoch
        {
            self.cache = MonitorCache::build(&session.snapshot, monitor);
            self.render_state = MonitorRenderState::default();
            self.last_monitor_bounds = monitor.bounds;
            self.last_bg_epoch = session.demo_bg_epoch;
            self.presented_once = false;
        }
        let buf = &mut dst_bgra[..expected];
        let output =
            render_monitor_incremental(session, monitor, &self.cache, buf, &mut self.render_state);
        draw_runs_bgra(buf, self.width, self.height, self.scale, &output.texts);
        let full_redraw = !self.presented_once || output.full_redraw;
        self.last_rendered_epoch = epoch;
        self.presented_once = true;
        Some(MonitorDirtyBlit {
            dirty_rects: output.dirty_rects,
            full_redraw,
        })
    }

    #[cfg(not(target_os = "windows"))]
    fn render_if_dirty(&mut self, session: &CaptureSession, epoch: u64) -> bool {
        if self.presented_once && self.last_rendered_epoch == epoch {
            return false;
        }
        let monitor = &session.monitors[self.monitor_index];
        if self.last_monitor_bounds != monitor.bounds || self.last_bg_epoch != session.demo_bg_epoch
        {
            self.cache = MonitorCache::build(&session.snapshot, monitor);
            self.render_state = MonitorRenderState::default();
            self.last_monitor_bounds = monitor.bounds;
            self.last_bg_epoch = session.demo_bg_epoch;
            self.presented_once = false;
        }
        let output = render_monitor_incremental(
            session,
            monitor,
            &self.cache,
            &mut self.bgra,
            &mut self.render_state,
        );
        draw_runs_bgra(
            &mut self.bgra,
            self.width,
            self.height,
            self.scale,
            &output.texts,
        );
        self.last_rendered_epoch = epoch;

        if !self.presented_once || output.full_redraw {
            rustpin_core::copy_bgra_to_rgba_opaque(&self.bgra, self.rgba_buf.make_mut_bytes());
            self.presented_once = true;
            return true;
        }
        if output.dirty_rects.is_empty() {
            return false;
        }
        let dst = self.rgba_buf.make_mut_bytes();
        for rect in &output.dirty_rects {
            rustpin_core::copy_bgra_to_rgba_opaque_rect(
                &self.bgra,
                dst,
                self.width,
                self.height,
                *rect,
            );
        }
        true
    }

    /// 零拷贝构造供 Slint `Image` 直接上传的帧句柄（O(1) 引用计数克隆）。
    #[cfg(not(target_os = "windows"))]
    pub fn slint_image(&self) -> slint::Image {
        if self.width == 0 || self.height == 0 {
            return slint::Image::default();
        }
        slint::Image::from_rgba8(self.rgba_buf.clone())
    }
}

struct OverlayCore {
    session: CaptureSession,
    pin_viewport: Option<PinViewport>,
    monitors: Vec<MonitorFrame>,
}

/// 跨线程共享的截图蒙层状态（由主控制器 [`ActiveOverlay`] 与 Slint `overlay_host` 共同持有）。
pub(crate) struct OverlayShared {
    pub id: u64,
    core: Option<OverlayCore>,
    ocr_config: rustpin_ocr::OcrConfig,
    translate_config: rustpin_ocr::TranslationConfig,
    render_epoch: u64,
    outcome: Option<CaptureOutcome>,
    notified_done: bool,
    pub snap_cancel: Arc<AtomicBool>,
    pending_elements: PendingElements,
    qr_epoch: u64,
    pending_qr: PendingQrResult,
    ocr_epoch: u64,
    pending_ocr: PendingOcrResult,
    pending_trans: PendingTransResult,
    pub initial_focus_monitor: usize,
    open_url_request: Option<String>,
    start_refresh_request: bool,
    stop_refresh_request: bool,
}

impl OverlayShared {
    fn session(&self) -> Option<&CaptureSession> {
        self.core.as_ref().map(|c| &c.session)
    }

    fn session_mut(&mut self) -> Option<&mut CaptureSession> {
        self.core.as_mut().map(|c| &mut c.session)
    }

    fn mark_dirty(&mut self) {
        self.render_epoch = self.render_epoch.wrapping_add(1);
    }

    fn finish(&mut self, outcome: CaptureOutcome) {
        if self.outcome.is_none() {
            self.outcome = Some(outcome);
            self.snap_cancel.store(true, Ordering::Relaxed);
        }
    }

    /// 宿主窗口全部显示失败时中止会话，确保主控制器收到完成通知并释放 `ActiveOverlay`。
    pub fn cancel_for_host_error(&mut self) {
        self.finish(CaptureOutcome::Cancelled);
    }

    /// 保证每场会话最多向主控制器发送一次完成通知。
    pub fn take_done_notification(&mut self) -> bool {
        if self.outcome.is_some() && !self.notified_done {
            self.notified_done = true;
            true
        } else {
            false
        }
    }

    pub fn is_finished(&self) -> bool {
        self.outcome.is_some() || self.core.is_none()
    }

    pub fn monitor_count(&self) -> usize {
        self.core.as_ref().map_or(0, |c| c.monitors.len())
    }

    pub fn monitor_geometry(&self, idx: usize) -> Option<(PhysicalRect, f32)> {
        self.core
            .as_ref()
            .and_then(|c| c.monitors.get(idx))
            .map(|m| (m.bounds, m.scale))
    }

    #[cfg(not(target_os = "windows"))]
    pub fn global_from_local(
        &self,
        monitor_index: usize,
        lx: f32,
        ly: f32,
        win_scale: f32,
    ) -> PhysicalPoint {
        let Some(core) = &self.core else {
            return PhysicalPoint::default();
        };
        let mb = core.session.monitors[monitor_index].bounds;
        let s = win_scale.max(1.0);
        PhysicalPoint::new(
            mb.x + (lx * s).round() as i32,
            mb.y + (ly * s).round() as i32,
        )
    }

    pub fn is_ocr_anim_active(&self) -> bool {
        self.session().is_some_and(|s| s.ocr_overlay.is_loading())
    }

    /// 是否正在悬停顶部「实时刷新」按钮（尚未按下且提示尚未显示），用于驱动延迟提示定时器。
    pub fn wants_refresh_tooltip_delay(&self) -> bool {
        self.session().is_some_and(|s| {
            !s.refresh_held
                && !s.refresh_tooltip_visible
                && s.hovered_top_badge == Some(TopBadgeButton::Refresh)
        })
    }

    /// 延迟定时器触发时展示「实时刷新」悬浮提示（仅在光标仍停留在刷新按钮上且未按下时生效）。
    pub fn show_refresh_tooltip_if_hovered(&mut self) -> bool {
        let Some(core) = &mut self.core else {
            return false;
        };
        let s = &mut core.session;
        if s.refresh_held
            || s.refresh_tooltip_visible
            || s.hovered_top_badge != Some(TopBadgeButton::Refresh)
        {
            return false;
        }
        s.refresh_tooltip_visible = true;
        self.mark_dirty();
        true
    }

    pub fn take_effects(&mut self) -> OverlayEffects {
        OverlayEffects {
            finish: self.outcome.is_some(),
            open_url: self.open_url_request.take(),
            start_refresh: std::mem::take(&mut self.start_refresh_request),
            stop_refresh: std::mem::take(&mut self.stop_refresh_request),
        }
    }

    /// 返回当前会话关联的显示器清单（供按住持续刷新时重新抓取桌面）。
    pub fn monitors_snapshot(&self) -> Option<Vec<MonitorInfo>> {
        self.session().map(|s| s.monitors.clone())
    }

    /// 应用后台线程预计算好的最新桌面帧与各显示器压暗底图，并返回旧缓冲供后台复用或释放。
    pub fn apply_refreshed_frame_with_veiled(
        &mut self,
        snapshot: CapturedFrame,
        veiled_list: Vec<Vec<u8>>,
    ) -> Option<CapturedFrame> {
        let core = self.core.as_mut()?;
        if snapshot.bounds != core.session.snapshot.bounds {
            return Some(snapshot);
        }
        let prev = std::mem::replace(&mut core.session.snapshot, snapshot);
        for (mon, veiled) in core.monitors.iter_mut().zip(veiled_list) {
            mon.cache.replace_veiled(veiled);
            mon.render_state = MonitorRenderState::default();
            mon.presented_once = false;
        }
        self.mark_dirty();
        Some(prev)
    }

    /// 独立推进刷新按钮旋转角度（与后台抓帧解耦，保证 30fps+ 丝滑旋转）。
    pub fn bump_refresh_spin(&mut self, step_deg: u16) -> bool {
        let Some(core) = &mut self.core else {
            return false;
        };
        if !core.session.refresh_held {
            return false;
        }
        core.session.refresh_spin_deg = (core.session.refresh_spin_deg + step_deg) % 360;
        self.mark_dirty();
        true
    }

    /// 应用一次按住刷新抓取到的最新虚拟桌面帧，重建各显示器压暗底图缓存并保持选区/圆角/标注不变。
    pub fn apply_refreshed_snapshot(&mut self, snapshot: CapturedFrame) {
        let Some(core) = &mut self.core else {
            return;
        };
        if snapshot.bounds != core.session.snapshot.bounds {
            return;
        }
        core.session.refresh_snapshot(snapshot);
        for mon in &mut core.monitors {
            let monitor_info = &core.session.monitors[mon.monitor_index];
            mon.cache = MonitorCache::build(&core.session.snapshot, monitor_info);
            mon.render_state = MonitorRenderState::default();
            mon.presented_once = false;
        }
        self.mark_dirty();
    }

    /// 松开刷新按钮（或失焦/取消捕获）时重置刷新状态并重新触发二维码扫描。
    pub fn finish_refresh_hold(&mut self) -> bool {
        let Some(core) = &mut self.core else {
            return false;
        };
        if !core.session.refresh_held {
            return false;
        }
        core.session.refresh_held = false;
        core.session.refresh_spin_deg = 0;
        self.schedule_qr_scan();
        self.mark_dirty();
        true
    }

    /// 同步所有异步后台任务回传的数据（UIA 元素树、二维码、内联 OCR 与翻译结果）。
    pub fn drain_async_results(&mut self) -> bool {
        let mut changed = false;
        let elements = self.pending_elements.lock().ok().and_then(|mut g| g.take());
        if let Some(elements) = elements {
            if let Some(session) = self.session_mut() {
                session.attach_snap_elements(elements);
                changed = true;
            }
        }
        let qr = self.pending_qr.lock().ok().and_then(|mut g| g.take());
        if let Some((epoch, results)) = qr {
            if epoch == self.qr_epoch {
                if let Some(session) = self.session_mut() {
                    if session.selection.is_some() {
                        session.set_qr_results(results);
                        changed = true;
                    }
                }
            }
        }
        let ocr = self.pending_ocr.lock().ok().and_then(|mut g| g.take());
        if let Some((epoch, result)) = ocr {
            if epoch == self.ocr_epoch {
                match result {
                    Ok(res) => {
                        let applied = self
                            .session_mut()
                            .is_some_and(|s| s.ocr_overlay.apply_ocr_result(res));
                        if !applied {
                            crate::toast::show_pill_error("未识别到文字".into());
                        }
                    }
                    Err(err) => {
                        tracing::warn!("inline OCR failed: {err}");
                        if let Some(s) = self.session_mut() {
                            s.ocr_overlay.reset();
                        }
                        crate::toast::show_pill_error("识别文字失败".into());
                    }
                }
                changed = true;
            }
        }
        let trans = self.pending_trans.lock().ok().and_then(|mut g| g.take());
        if let Some((epoch, result)) = trans {
            if epoch == self.ocr_epoch {
                match result {
                    Ok(output) => {
                        if let Some(s) = self.session_mut() {
                            s.ocr_overlay.apply_translation(
                                output.full_translated,
                                output.line_translations,
                            );
                        }
                    }
                    Err(err) => {
                        tracing::warn!("inline translation failed: {err}");
                        if let Some(s) = self.session_mut() {
                            s.ocr_overlay.switch_to_source();
                        }
                        crate::toast::show_pill_error(err);
                    }
                }
                changed = true;
            }
        }
        if changed {
            self.mark_dirty();
        }
        changed
    }

    pub fn tick_ocr_anim(&mut self) -> bool {
        let Some(session) = self.session_mut() else {
            return false;
        };
        if session.ocr_overlay.is_loading() {
            session.ocr_overlay.sync_anim();
            self.mark_dirty();
            true
        } else {
            false
        }
    }

    /// 按当前 `render_epoch` 直接将指定显示器增量渲染至外部 32bpp BGRA 缓冲（Windows GDI 零拷贝路径）。
    #[cfg(target_os = "windows")]
    pub fn render_monitor_into_bgra(
        &mut self,
        idx: usize,
        dst_bgra: &mut [u8],
    ) -> Option<MonitorDirtyBlit> {
        let epoch = self.render_epoch;
        let core = self.core.as_mut()?;
        let mon = core.monitors.get_mut(idx)?;
        mon.render_into_bgra(&core.session, epoch, dst_bgra)
    }

    /// 判断指定显示器在当前 `render_epoch` 下是否需要重绘（供非 Windows 宿主在原地复用像素缓冲前解绑旧图）。
    #[cfg(not(target_os = "windows"))]
    pub fn monitor_needs_render(&self, idx: usize) -> bool {
        let Some(core) = &self.core else {
            return false;
        };
        let Some(mon) = core.monitors.get(idx) else {
            return false;
        };
        !mon.presented_once || mon.last_rendered_epoch != self.render_epoch
    }

    /// 按当前 `render_epoch` 增量渲染指定显示器，返回像素是否有更新。
    #[cfg(not(target_os = "windows"))]
    pub fn render_monitor(&mut self, idx: usize) -> bool {
        let epoch = self.render_epoch;
        let Some(core) = &mut self.core else {
            return false;
        };
        let Some(mon) = core.monitors.get_mut(idx) else {
            return false;
        };
        mon.render_if_dirty(&core.session, epoch)
    }

    #[cfg(not(target_os = "windows"))]
    pub fn monitor_slint_image(&self, idx: usize) -> Option<slint::Image> {
        self.core
            .as_ref()
            .and_then(|c| c.monitors.get(idx))
            .map(MonitorFrame::slint_image)
    }

    /// 当前是否处于需要接收可打印字符输入的状态（文字标注、水印编辑、尺寸输入条或调色板输入框）。
    #[cfg(target_os = "windows")]
    pub fn is_text_input_active(&self) -> bool {
        self.session().is_some_and(|s| {
            s.canvas.is_editing_text()
                || s.size_editor.is_some()
                || s.color_picker
                    .as_ref()
                    .is_some_and(|p| !p.eyedropper_active)
        })
    }

    /// 返回当前文字标注或水印文字编辑位置在指定显示器局部物理坐标下的 `(x, y, height)`（供 IME 候选框定位）。
    pub fn ime_target(&self, monitor_index: usize) -> Option<(i32, i32, u32)> {
        let core = self.core.as_ref()?;
        let mb = core.session.monitors.get(monitor_index)?.bounds;
        if let Some(edit) = &core.session.canvas.editing_text {
            let rect = edit.box_rect();
            let anchor = PhysicalPoint::new(rect.x, rect.bottom());
            if mb.contains(edit.pos) || mb.contains(anchor) {
                return Some((rect.x - mb.x, rect.bottom() - mb.y, edit.font_size.max(14)));
            }
        }
        if core.session.canvas.editing_watermark {
            if let Some(bar) = core.session.style_bar_layout() {
                if let Some(item) = bar
                    .items
                    .iter()
                    .find(|it| it.widget == crate::session::StyleWidget::WatermarkTextPill)
                {
                    let anchor = PhysicalPoint::new(item.rect.x, item.rect.y);
                    if mb.contains(anchor) {
                        return Some((item.rect.x - mb.x, item.rect.y - mb.y, item.rect.height));
                    }
                }
            }
        }
        None
    }

    /// 提交来自隐藏 Slint `TextInput` 的输入法上屏文本（如中文词组）。
    #[cfg(not(target_os = "windows"))]
    pub fn commit_ime_text(&mut self, text: &str) -> bool {
        let Some(core) = &mut self.core else {
            return false;
        };
        if !core.session.canvas.is_editing_text() {
            return false;
        }
        let mut changed = false;
        for ch in text.chars() {
            if core.session.canvas.push_text_char(ch) {
                changed = true;
            }
        }
        if changed {
            self.mark_dirty();
        }
        changed
    }

    pub fn cursor_for_current(&self) -> OverlayCursor {
        let Some(core) = &self.core else {
            return OverlayCursor::Cross;
        };
        let s = &core.session;
        let gp = s.cursor;
        if let Some(picker) = &s.color_picker {
            if picker.eyedropper_active {
                OverlayCursor::Cross
            } else {
                match picker.hit_test(gp) {
                    Some(PickerHit::TitleBar) => OverlayCursor::SizeAll,
                    Some(PickerHit::SvBox) => OverlayCursor::Cross,
                    Some(PickerHit::ColorInput | PickerHit::AlphaInput) => OverlayCursor::IBeam,
                    Some(
                        PickerHit::CloseBtn
                        | PickerHit::EyedropperBtn
                        | PickerHit::HueTrack
                        | PickerHit::AlphaTrack
                        | PickerHit::FormatBtn
                        | PickerHit::FormatMenuItem(_)
                        | PickerHit::ConfirmBtn
                        | PickerHit::CancelBtn,
                    ) => OverlayCursor::Hand,
                    _ => OverlayCursor::Arrow,
                }
            }
        } else if let Some(ed) = &s.size_editor {
            match ed.hit_test(gp) {
                Some(SizeEditorHit::Field(_)) => OverlayCursor::IBeam,
                Some(SizeEditorHit::ConfirmBtn) => OverlayCursor::Hand,
                _ => OverlayCursor::Arrow,
            }
        } else if s.hit_toolbar(gp).is_some()
            || s.hit_style_bar(gp).is_some()
            || s.hit_top_badge(gp).is_some()
            || s.hit_selection_corner_handle(gp)
            || s.hit_corner_radius_popover(gp)
            || s.dragging_corner_slider
            || s.drag == DragMode::AdjustingSelectionCornerRadius
        {
            OverlayCursor::Hand
        } else if s.point_in_toolbar_menu(gp) {
            OverlayCursor::Arrow
        } else if let Some(hit) = s.hit_active_text(gp) {
            match hit {
                TextHit::LeftHandle | TextHit::RightHandle => OverlayCursor::SizeEw,
                TextHit::Border => OverlayCursor::SizeAll,
                TextHit::Inside => OverlayCursor::IBeam,
            }
        } else if matches!(
            s.drag,
            DragMode::MovingText { .. } | DragMode::MovingStep { .. }
        ) {
            OverlayCursor::SizeAll
        } else if matches!(s.drag, DragMode::ResizingText { .. }) {
            OverlayCursor::SizeEw
        } else if let Some(hit) = s
            .hit_active_shape(gp)
            .or_else(|| s.hit_active_mosaic_rect(gp))
        {
            match hit {
                ShapeHit::CornerRadius => OverlayCursor::Hand,
                ShapeHit::Handle(h) => cursor_for_hit(HitTarget::Handle(h)),
                ShapeHit::Inside => OverlayCursor::SizeAll,
            }
        } else if let Some(hit) = s.hit_active_arrow(gp) {
            match hit {
                ArrowHit::Start | ArrowHit::End | ArrowHit::CurveControl => OverlayCursor::Hand,
                ArrowHit::Shaft => OverlayCursor::SizeAll,
            }
        } else if let Some(hit) = s.hit_active_polyline(gp) {
            match hit {
                PolylineHit::Vertex(_) | PolylineHit::CurveControl(_) => OverlayCursor::Hand,
                PolylineHit::Segment => OverlayCursor::SizeAll,
            }
        } else if s.hit_test(gp) == HitTarget::Inside
            && match s.canvas.active_tool {
                Some(ToolKind::Text) => s.canvas.has_text_at(gp),
                Some(ToolKind::Arrow) => s.canvas.has_arrow_at(gp),
                Some(ToolKind::Shape) => s.canvas.has_shape_at(gp),
                Some(ToolKind::Polyline) => {
                    !s.canvas.is_drawing_polyline() && s.canvas.has_polyline_at(gp)
                }
                Some(ToolKind::Mosaic) => {
                    s.canvas.mosaic_mode == crate::canvas::StrokeMode::Rect
                        && s.canvas.has_mosaic_rect_at(gp)
                }
                Some(ToolKind::Step) => s.canvas.has_step_at(gp),
                _ => false,
            }
        {
            OverlayCursor::SizeAll
        } else if s.ocr_overlay.is_ready() && s.ocr_overlay.hovered_chip.is_some() {
            OverlayCursor::Hand
        } else if (s.ocr_overlay.is_ready()
            && (s.ocr_overlay.drag_anchor.is_some()
                || s.ocr_overlay.hovered_word.is_some()
                || s.ocr_overlay.hovered_trans.is_some()))
            || (s.canvas.active_tool == Some(ToolKind::Text) && s.hit_test(gp) == HitTarget::Inside)
        {
            OverlayCursor::IBeam
        } else if s.canvas.active_tool == Some(ToolKind::Watermark)
            && s.hit_test(gp) == HitTarget::Inside
        {
            OverlayCursor::SizeAll
        } else if s.eraser_brush_cursor().is_some() {
            OverlayCursor::Hidden
        } else if s.canvas.active_tool.is_some() && s.hit_test(gp) == HitTarget::Inside {
            OverlayCursor::Cross
        } else {
            cursor_for_hit(s.hit_test(gp))
        }
    }
}

fn cursor_for_hit(hit: HitTarget) -> OverlayCursor {
    match hit {
        HitTarget::Outside => OverlayCursor::Cross,
        HitTarget::Inside => OverlayCursor::SizeAll,
        HitTarget::Handle(ResizeHandle::TopLeft | ResizeHandle::BottomRight) => {
            OverlayCursor::SizeNwSe
        }
        HitTarget::Handle(ResizeHandle::TopRight | ResizeHandle::BottomLeft) => {
            OverlayCursor::SizeNeSw
        }
        HitTarget::Handle(ResizeHandle::Top | ResizeHandle::Bottom) => OverlayCursor::SizeNs,
        HitTarget::Handle(ResizeHandle::Left | ResizeHandle::Right) => OverlayCursor::SizeEw,
    }
}

#[cfg(target_os = "windows")]
fn current_cursor_pos(monitors: &[MonitorInfo]) -> PhysicalPoint {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut cursor = POINT::default();
    unsafe {
        if GetCursorPos(&mut cursor).is_ok() {
            return PhysicalPoint::new(cursor.x, cursor.y);
        }
    }
    monitors
        .first()
        .map(|m| {
            let b = m.bounds;
            PhysicalPoint::new(b.x + b.width as i32 / 2, b.y + b.height as i32 / 2)
        })
        .unwrap_or_default()
}

#[cfg(not(target_os = "windows"))]
fn current_cursor_pos(monitors: &[MonitorInfo]) -> PhysicalPoint {
    monitors
        .first()
        .map(|m| {
            let b = m.bounds;
            PhysicalPoint::new(b.x + b.width as i32 / 2, b.y + b.height as i32 / 2)
        })
        .unwrap_or_default()
}

#[cfg(target_os = "windows")]
fn set_cursor_pos(x: i32, y: i32) {
    use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;
    unsafe {
        let _ = SetCursorPos(x, y);
    }
}

#[cfg(not(target_os = "windows"))]
fn set_cursor_pos(_x: i32, _y: i32) {}

pub(crate) fn notify_controller_done() {
    controller_bus::send(ControllerMsg::CaptureDone);
}

/// 截图蒙层启动偏好与初始状态配置。
pub struct OverlayOptions {
    pub show_shortcut_guide: bool,
    pub default_window_snap: bool,
    pub quick_copy_mode: bool,
    pub record_select_mode: bool,
    pub demo_canvas_mode: bool,
    pub last_selection: Option<PhysicalRect>,
    pub initial_selection: Option<PhysicalRect>,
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
        session.apply_annotation_prefs(&options.annotation_prefs);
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

    pub fn take_result(mut self) -> (CapturedFrame, Option<CaptureOutcome>, AnnotationPrefs, u32) {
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
