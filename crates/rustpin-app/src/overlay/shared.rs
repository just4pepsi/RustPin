//! 全屏截屏共享状态（OverlayShared）、异步结果汇总与光标/IME 处理。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalPoint, PhysicalRect};

use super::*;
use crate::canvas::ToolKind;
use crate::color_picker::PickerHit;
use crate::controller_bus::{self, ControllerMsg};
use crate::render::{MonitorCache, MonitorRenderState};
use crate::session::{
    ArrowHit, CaptureOutcome, CaptureSession, DragMode, HitTarget, PolylineHit, ResizeHandle,
    ShapeHit, TextHit, TopBadgeButton,
};
use crate::size_editor::SizeEditorHit;

pub(super) struct OverlayCore {
    pub(super) session: CaptureSession,
    pub(super) pin_viewport: Option<PinViewport>,
    pub(super) monitors: Vec<MonitorFrame>,
}

/// 跨线程共享的截图蒙层状态（由主控制器 [`ActiveOverlay`] 与 Slint `overlay_host` 共同持有）。
pub(crate) struct OverlayShared {
    pub id: u64,
    pub(super) core: Option<OverlayCore>,
    pub(super) ocr_config: rustpin_ocr::OcrConfig,
    pub(super) translate_config: rustpin_ocr::TranslationConfig,
    pub(super) render_epoch: u64,
    pub(super) outcome: Option<CaptureOutcome>,
    pub(super) notified_done: bool,
    pub snap_cancel: Arc<AtomicBool>,
    pub(super) pending_elements: PendingElements,
    pub(super) qr_epoch: u64,
    pub(super) pending_qr: PendingQrResult,
    pub(super) ocr_epoch: u64,
    pub(super) pending_ocr: PendingOcrResult,
    pub(super) pending_trans: PendingTransResult,
    pub initial_focus_monitor: usize,
    pub(super) open_url_request: Option<String>,
    pub(super) pin_frame_request: Option<CapturedFrame>,
    pub(super) start_refresh_request: bool,
    pub(super) stop_refresh_request: bool,
}

impl OverlayShared {
    pub(super) fn session(&self) -> Option<&CaptureSession> {
        self.core.as_ref().map(|c| &c.session)
    }

    pub(super) fn session_mut(&mut self) -> Option<&mut CaptureSession> {
        self.core.as_mut().map(|c| &mut c.session)
    }

    pub(super) fn mark_dirty(&mut self) {
        self.render_epoch = self.render_epoch.wrapping_add(1);
    }

    pub(super) fn finish(&mut self, outcome: CaptureOutcome) {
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
            pin_frame: self.pin_frame_request.take(),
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
                        let applied = self.session_mut().map(|s| {
                            let auto_translate = std::mem::take(&mut s.ocr_overlay.auto_translate);
                            (s.ocr_overlay.apply_ocr_result(res), auto_translate)
                        });
                        match applied {
                            Some((true, true)) => {
                                // 从「翻译」入口触发时无缝接续翻译，免去在原文视图多点一次。
                                self.start_inline_translation();
                            }
                            Some((true, false)) => {}
                            _ => {
                                crate::toast::show_pill_error("未识别到文字".into());
                            }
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
                        if let Some(core) = &mut self.core {
                            let s = &mut core.session;
                            let sel = s.ocr_overlay.selection;
                            let center = PhysicalPoint::new(
                                sel.x + sel.width as i32 / 2,
                                sel.y + sel.height as i32 / 2,
                            );
                            let scale = s
                                .monitors
                                .iter()
                                .find(|m| m.bounds.contains(center))
                                .or_else(|| s.monitors.first())
                                .map(|m| m.scale_factor())
                                .unwrap_or(1.0);
                            s.ocr_overlay.apply_translation(
                                output.full_translated,
                                output.line_translations,
                                Some(&s.snapshot),
                                scale,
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

    /// 当前是否处于需要接收可打印字符输入的状态（文字标注、字体搜索框、水印编辑、尺寸输入条或调色板输入框）。
    #[cfg(target_os = "windows")]
    pub fn is_text_input_active(&self) -> bool {
        self.session().is_some_and(|s| {
            s.canvas.is_editing_text()
                || s.is_font_picker_open()
                || s.size_editor.is_some()
                || s.color_picker
                    .as_ref()
                    .is_some_and(|p| !p.eyedropper_active)
        })
    }

    /// 返回当前字体搜索框、文字标注或水印文字编辑位置在指定显示器局部物理坐标下的 `(x, y, box_h, font_px)`（供 Windows IME 定位与字体缩放）。
    #[cfg(target_os = "windows")]
    pub fn ime_target_with_font(&self, monitor_index: usize) -> Option<(i32, i32, u32, u32)> {
        let core = self.core.as_ref()?;
        let mon = core.session.monitors.get(monitor_index)?;
        let mb = mon.bounds;
        let scale = mon.scale_factor().clamp(1.0, 3.0);
        let ui_font_px = (13.0 * scale).round().clamp(12.0, 36.0) as u32;
        if core.session.is_font_picker_open() {
            if let Some(bar) = core.session.style_bar_layout() {
                if let Some(item) = bar
                    .items
                    .iter()
                    .find(|it| it.widget == crate::session::StyleWidget::FontFamilyBtn)
                {
                    let anchor = PhysicalPoint::new(item.rect.x, item.rect.y);
                    if mb.contains(anchor) {
                        return Some((
                            item.rect.x - mb.x + (6.0 * scale).round() as i32,
                            item.rect.y - mb.y,
                            item.rect.height,
                            ui_font_px,
                        ));
                    }
                }
            }
        }
        if let Some(edit) = &core.session.canvas.editing_text {
            let rect = edit.box_rect();
            let anchor = PhysicalPoint::new(rect.x, rect.bottom());
            if mb.contains(edit.pos) || mb.contains(anchor) {
                return Some((
                    rect.x - mb.x + crate::canvas::TEXT_BOX_PAD_X,
                    rect.y - mb.y,
                    rect.height,
                    edit.font_size.clamp(14, 48),
                ));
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
                        return Some((
                            item.rect.x - mb.x + (6.0 * scale).round() as i32,
                            item.rect.y - mb.y,
                            item.rect.height,
                            ui_font_px,
                        ));
                    }
                }
            }
        }
        None
    }

    /// 返回当前字体搜索框、文字标注或水印文字编辑位置在指定显示器局部物理坐标下的 `(x, y, height)`（供非 Windows 宿主定位）。
    #[cfg(not(target_os = "windows"))]
    pub fn ime_target(&self, monitor_index: usize) -> Option<(i32, i32, u32)> {
        let core = self.core.as_ref()?;
        let mb = core.session.monitors.get(monitor_index)?.bounds;
        if core.session.is_font_picker_open() {
            if let Some(bar) = core.session.style_bar_layout() {
                if let Some(item) = bar
                    .items
                    .iter()
                    .find(|it| it.widget == crate::session::StyleWidget::FontFamilyBtn)
                {
                    let anchor = PhysicalPoint::new(item.rect.x, item.rect.y);
                    if mb.contains(anchor) {
                        return Some((item.rect.x - mb.x, item.rect.y - mb.y, item.rect.height));
                    }
                }
            }
        }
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
        } else if s.is_font_picker_open()
            && s.hovered_style == Some(crate::session::StyleWidget::FontFamilyBtn)
        {
            OverlayCursor::IBeam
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
            && (s.ocr_overlay.is_dragging()
                || s.ocr_overlay.selection.contains(gp)
                || s.ocr_overlay.flow.hovered_line.is_some()
                || s.ocr_overlay.trans_flow.hovered_line.is_some()))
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
pub(super) fn current_cursor_pos(monitors: &[MonitorInfo]) -> PhysicalPoint {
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
pub(super) fn current_cursor_pos(monitors: &[MonitorInfo]) -> PhysicalPoint {
    monitors
        .first()
        .map(|m| {
            let b = m.bounds;
            PhysicalPoint::new(b.x + b.width as i32 / 2, b.y + b.height as i32 / 2)
        })
        .unwrap_or_default()
}

#[cfg(target_os = "windows")]
pub(super) fn set_cursor_pos(x: i32, y: i32) {
    use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;
    unsafe {
        let _ = SetCursorPos(x, y);
    }
}

#[cfg(not(target_os = "windows"))]
pub(super) fn set_cursor_pos(_x: i32, _y: i32) {}

pub(crate) fn notify_controller_done() {
    controller_bus::send(ControllerMsg::CaptureDone);
}
