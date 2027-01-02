//! 截图会话指针命中测试、滚轮响应与选区缩放辅助。

mod down;
mod move_up;

use rustpin_core::{PhysicalPoint, PhysicalRect};

use crate::canvas::{Annotation, ShapeKind, ToolKind};
use crate::size_editor::SizeEditorHit;

use super::types::{
    ArrowHit, DragMode, HitTarget, HoveredLine, PolylineHit, ResizeHandle, ShapeHit, SliderTarget,
    StylePopover, StyleWidget, TextHit, HANDLE_HIT_RADIUS,
};
use super::CaptureSession;

impl CaptureSession {
    pub fn hit_test(&self, pt: PhysicalPoint) -> HitTarget {
        let Some(sel) = self.selection else {
            return HitTarget::Outside;
        };

        if self.pin_image_bounds.is_none() && !self.record_annot_mode {
            for handle in ResizeHandle::ALL {
                let hp = handle.position_on(sel);
                if (pt.x - hp.x).abs() <= HANDLE_HIT_RADIUS
                    && (pt.y - hp.y).abs() <= HANDLE_HIT_RADIUS
                {
                    return HitTarget::Handle(handle);
                }
            }
        }

        if sel.contains(pt) {
            HitTarget::Inside
        } else {
            HitTarget::Outside
        }
    }

    /// 统一处理滚轮交互：未框选时切换吸附层级；悬停圆角滑块时调圆角；其余情况调画笔/边框粗细。
    pub fn handle_wheel(&mut self, delta: i32) -> bool {
        if self.color_picker.is_some() {
            return self.color_picker_wheel(delta);
        }
        if let Some(ed) = self.size_editor.as_mut() {
            let target_field = match ed.hovered {
                Some(SizeEditorHit::Field(field)) => Some(field),
                _ => Some(ed.focus),
            };
            if let Some(field) = target_field {
                ed.focus = field;
                if ed.step_focused(delta) {
                    self.sync_size_editor_preview();
                    return true;
                }
            }
            return false;
        }
        if self.selection.is_none() {
            return self.cycle_snap_level(delta);
        }
        if self.style_popover == StylePopover::Slider(SliderTarget::CornerRadius)
            || self.hovered_style == Some(StyleWidget::CornerRadiusBtn)
        {
            return self.canvas.adjust_corner_radius(delta);
        }
        if self.style_popover == StylePopover::Slider(SliderTarget::WatermarkOpacity)
            || self.hovered_style == Some(StyleWidget::WatermarkOpacityBtn)
        {
            let next = (self.canvas.watermark_opacity as i32 + delta * 5).clamp(5, 100) as u32;
            let changed = next as u8 != self.canvas.watermark_opacity;
            if changed {
                self.canvas.set_watermark_opacity(next);
            }
            return changed;
        }
        if self.style_popover == StylePopover::Slider(SliderTarget::WatermarkSpacing)
            || self.hovered_style == Some(StyleWidget::WatermarkSpacingBtn)
        {
            let next = (self.canvas.watermark_spacing as i32 + delta * 12).clamp(36, 240) as u32;
            let changed = next != self.canvas.watermark_spacing;
            if changed {
                self.canvas.set_watermark_spacing(next);
            }
            return changed;
        }
        self.canvas.adjust_thickness(delta)
    }

    /// 返回当前截图选区右上角内侧的可拖动圆角控点坐标（与矩形标注圆角控点视觉一致）。
    pub fn selection_corner_handle(&self) -> Option<PhysicalPoint> {
        if self.quick_copy_mode
            || self.record_select_mode
            || self.demo_canvas_mode
            || self.record_annot_mode
            || self.pin_image_bounds.is_some()
            || self.canvas.active_tool.is_some()
            || self.size_editor.is_some()
            || self.color_picker.is_some()
            || self.ocr_overlay.is_active()
        {
            return None;
        }
        let sel = self.selection?;
        if sel.width < 32 || sel.height < 32 {
            return None;
        }
        let scale = self
            .monitor_for(PhysicalPoint::new(sel.x, sel.y))
            .map(|m| m.scale_factor().clamp(1.0, 3.0))
            .unwrap_or(1.0);
        let max_r = (sel.width.min(sel.height) as f32 * 0.5).max(1.0);
        let eff_r = (self.capture_corner_radius as f32 * 2.0).min(max_r);
        let min_inset = (13.0 * scale).min(sel.width as f32 * 0.35);
        let hx = (sel.right() as f32 - eff_r.max(min_inset))
            .max(sel.x as f32 + sel.width as f32 * 0.5)
            .round() as i32;
        let hy = (sel.y as f32 + (13.0 * scale).min(sel.height as f32 * 0.35)).round() as i32;
        Some(PhysicalPoint::new(hx, hy))
    }

    /// 判断光标是否位于截图选区右上角区域（或已左移后的圆角控点附近），用于按需显示圆角标识。
    pub fn in_selection_corner_zone(&self, pt: PhysicalPoint) -> bool {
        let (Some(cp), Some(sel)) = (self.selection_corner_handle(), self.selection) else {
            return false;
        };
        let scale = self
            .monitor_for(PhysicalPoint::new(sel.x, sel.y))
            .map(|m| m.scale_factor().clamp(1.0, 3.0))
            .unwrap_or(1.0);
        let zone_w = ((56.0 * scale).round() as i32).min((sel.width / 2) as i32);
        let zone_h = ((56.0 * scale).round() as i32).min((sel.height / 2) as i32);
        let outer_pad = (12.0 * scale).round() as i32;
        let in_top_right = pt.x >= sel.right() - zone_w
            && pt.x <= sel.right() + outer_pad
            && pt.y >= sel.y - outer_pad
            && pt.y <= sel.y + zone_h;
        if in_top_right {
            return true;
        }
        // 已设置较大圆角导致控点向左移出固定右上角区域时，移到控点附近同样唤出标识。
        let near_r = (20.0 * scale).round() as i32;
        let dx = pt.x - cp.x;
        let dy = pt.y - cp.y;
        dx * dx + dy * dy <= near_r * near_r
    }

    /// 命中检测截图选区右上角的圆角拖拽控点。
    pub fn hit_selection_corner_handle(&self, pt: PhysicalPoint) -> bool {
        let Some(cp) = self.selection_corner_handle() else {
            return false;
        };
        let dx = pt.x - cp.x;
        let dy = pt.y - cp.y;
        dx * dx + dy * dy <= 10 * 10
    }

    /// 返回当前活动矩形右上角内侧的画布圆角拖拽控点坐标（矩形过小时不显示）。
    pub fn active_shape_corner_handle(&self) -> Option<PhysicalPoint> {
        let (kind, rect, corner_radius) = self.canvas.active_shape()?;
        if kind != ShapeKind::Rect || rect.width < 32 || rect.height < 32 {
            return None;
        }
        let scale = self
            .monitor_for(PhysicalPoint::new(rect.x, rect.y))
            .map(|m| m.scale_factor().clamp(1.0, 3.0))
            .unwrap_or(1.0);
        let max_r = (rect.width.min(rect.height) as f32 * 0.5).max(1.0);
        let eff_r = corner_radius.min(max_r);
        let min_inset = (13.0 * scale).min(rect.width as f32 * 0.35);
        let hx = (rect.right() as f32 - eff_r.max(min_inset))
            .max(rect.x as f32 + rect.width as f32 * 0.5)
            .round() as i32;
        let hy = (rect.y as f32 + (13.0 * scale).min(rect.height as f32 * 0.35)).round() as i32;
        Some(PhysicalPoint::new(hx, hy))
    }

    /// 命中检测当前活动图形的圆角控点、8 方向缩放控点或图形内部移动区域。
    pub fn hit_active_shape(&self, pt: PhysicalPoint) -> Option<ShapeHit> {
        if self.pin_image_bounds.is_some() && self.hit_test(pt) == HitTarget::Outside {
            return None;
        }
        let (_, rect, _) = self.canvas.active_shape()?;
        if let Some(cp) = self.active_shape_corner_handle() {
            let dx = pt.x - cp.x;
            let dy = pt.y - cp.y;
            if dx * dx + dy * dy <= 10 * 10 {
                return Some(ShapeHit::CornerRadius);
            }
        }
        for handle in ResizeHandle::ALL {
            let hp = handle.position_on(rect);
            if (pt.x - hp.x).abs() <= HANDLE_HIT_RADIUS && (pt.y - hp.y).abs() <= HANDLE_HIT_RADIUS
            {
                return Some(ShapeHit::Handle(handle));
            }
        }
        rect.contains(pt).then_some(ShapeHit::Inside)
    }

    /// 命中检测当前活动框选马赛克的 8 方向缩放控点或矩形内部移动区域。
    pub fn hit_active_mosaic_rect(&self, pt: PhysicalPoint) -> Option<ShapeHit> {
        if self.pin_image_bounds.is_some() && self.hit_test(pt) == HitTarget::Outside {
            return None;
        }
        let rect = self.canvas.active_mosaic_rect()?;
        for handle in ResizeHandle::ALL {
            let hp = handle.position_on(rect);
            if (pt.x - hp.x).abs() <= HANDLE_HIT_RADIUS && (pt.y - hp.y).abs() <= HANDLE_HIT_RADIUS
            {
                return Some(ShapeHit::Handle(handle));
            }
        }
        rect.contains(pt).then_some(ShapeHit::Inside)
    }

    /// 命中检测当前活动箭头的起点、终点、中点曲线控点或箭身主体。
    pub fn hit_active_arrow(&self, pt: PhysicalPoint) -> Option<ArrowHit> {
        if self.pin_image_bounds.is_some() && self.hit_test(pt) == HitTarget::Outside {
            return None;
        }
        let (start, end, control) = self.canvas.active_arrow()?;
        if (pt.x - start.x).abs() <= HANDLE_HIT_RADIUS
            && (pt.y - start.y).abs() <= HANDLE_HIT_RADIUS
        {
            return Some(ArrowHit::Start);
        }
        if (pt.x - end.x).abs() <= HANDLE_HIT_RADIUS && (pt.y - end.y).abs() <= HANDLE_HIT_RADIUS {
            return Some(ArrowHit::End);
        }
        let mid = crate::canvas::quad_bezier_midpoint(start, control, end);
        let dx = pt.x - mid.x;
        let dy = pt.y - mid.y;
        if dx * dx + dy * dy <= 10 * 10 {
            return Some(ArrowHit::CurveControl);
        }
        let tol = (self.canvas.thickness * 0.5 + 8.0).max(10.0);
        if crate::canvas::dist_to_quad_bezier(pt, start, control, end) <= tol {
            return Some(ArrowHit::Shaft);
        }
        None
    }

    /// 返回当前鼠标悬浮命中的可编辑线条（箭头或折线/直线）轮廓信息，用于实时绘制轮廓高亮提示。
    pub fn hovered_line_outline(&self) -> Option<HoveredLine> {
        if self.drag != DragMode::Idle
            || self.selection.is_none()
            || self.color_picker.is_some()
            || self.size_editor.is_some()
            || self.ocr_overlay.is_active()
            || self.hit_toolbar(self.cursor).is_some()
            || self.hit_style_bar(self.cursor).is_some()
            || self.hit_top_badge(self.cursor).is_some()
            || self.point_in_toolbar_menu(self.cursor)
        {
            return None;
        }
        if self.pin_image_bounds.is_some() && self.hit_test(self.cursor) == HitTarget::Outside {
            return None;
        }

        match self.canvas.active_tool {
            Some(ToolKind::Arrow) if self.canvas.draft.is_none() => {
                // 悬停在当前已选中箭头的控点上时交由控点自身高亮，不重复铺整线轮廓。
                if matches!(
                    self.hit_active_arrow(self.cursor),
                    Some(ArrowHit::Start | ArrowHit::End | ArrowHit::CurveControl)
                ) {
                    return None;
                }
                let active_idx = self.canvas.active_arrow_index();
                let idx = self.canvas.find_arrow_at(self.cursor)?;
                let Annotation::Arrow {
                    start,
                    end,
                    control,
                    thickness,
                    ..
                } = &self.canvas.items[idx]
                else {
                    return None;
                };
                Some(HoveredLine::Arrow {
                    start: *start,
                    end: *end,
                    control: *control,
                    thickness_bits: thickness.to_bits(),
                    is_active: active_idx == Some(idx),
                })
            }
            Some(ToolKind::Polyline) if !self.canvas.is_drawing_polyline() => {
                if matches!(
                    self.hit_active_polyline(self.cursor),
                    Some(PolylineHit::Vertex(_) | PolylineHit::CurveControl(_))
                ) {
                    return None;
                }
                let active_idx = self.canvas.active_polyline_index();
                let idx = self.canvas.find_polyline_at(self.cursor)?;
                let Annotation::Polyline {
                    points,
                    controls,
                    thickness,
                    ..
                } = &self.canvas.items[idx]
                else {
                    return None;
                };
                Some(HoveredLine::Polyline {
                    points: points.clone(),
                    controls: controls.clone(),
                    thickness_bits: thickness.to_bits(),
                    is_active: active_idx == Some(idx),
                })
            }
            Some(ToolKind::Shape | ToolKind::Spotlight) if self.canvas.draft.is_none() => {
                // 悬停在当前已选中图形/聚光灯的 8 向缩放控点或圆角控点上时交由控点自身高亮，不重复铺整框轮廓。
                if matches!(
                    self.hit_active_shape(self.cursor),
                    Some(ShapeHit::CornerRadius | ShapeHit::Handle(_))
                ) {
                    return None;
                }
                let active_idx = self.canvas.active_shape_index();
                let idx = self.canvas.find_shape_at(self.cursor)?;
                let (kind, rect, thickness, corner_radius) = match &self.canvas.items[idx] {
                    Annotation::Shape {
                        kind,
                        rect,
                        thickness,
                        corner_radius,
                        ..
                    }
                    | Annotation::Spotlight {
                        kind,
                        rect,
                        thickness,
                        corner_radius,
                        ..
                    } => (*kind, *rect, *thickness, *corner_radius),
                    _ => return None,
                };
                Some(HoveredLine::Shape {
                    kind,
                    rect,
                    thickness_bits: thickness.to_bits(),
                    corner_radius_bits: corner_radius.to_bits(),
                    is_active: active_idx == Some(idx),
                })
            }
            _ => None,
        }
    }

    /// 命中检测当前活动折线的顶点控点、线段中点弯曲控点或线段主体（供二次拖拽微调折点/拉弯/整体移动）。
    pub fn hit_active_polyline(&self, pt: PhysicalPoint) -> Option<PolylineHit> {
        if self.pin_image_bounds.is_some() && self.hit_test(pt) == HitTarget::Outside {
            return None;
        }
        let (pts, controls) = self.canvas.active_polyline_with_controls()?;
        for (i, &v) in pts.iter().enumerate() {
            if (pt.x - v.x).abs() <= HANDLE_HIT_RADIUS && (pt.y - v.y).abs() <= HANDLE_HIT_RADIUS {
                return Some(PolylineHit::Vertex(i));
            }
        }
        for (seg_idx, w) in pts.windows(2).enumerate() {
            let ctrl = controls.get(seg_idx).copied().flatten();
            let mid = crate::canvas::quad_bezier_midpoint(w[0], ctrl, w[1]);
            let dx = pt.x - mid.x;
            let dy = pt.y - mid.y;
            if dx * dx + dy * dy <= 10 * 10 {
                return Some(PolylineHit::CurveControl(seg_idx));
            }
        }
        let tol = (self.canvas.thickness * 0.5 + 6.0).max(9.0);
        for (seg_idx, w) in pts.windows(2).enumerate() {
            let ctrl = controls.get(seg_idx).copied().flatten();
            if crate::canvas::dist_to_quad_bezier(pt, w[0], ctrl, w[1]) <= tol {
                return Some(PolylineHit::Segment);
            }
        }
        None
    }

    /// 命中检测当前编辑中的文本框左右宽度缩放控点、虚线边框带或框内文本区域（仅在文本模式下生效）。
    pub fn hit_active_text(&self, pt: PhysicalPoint) -> Option<TextHit> {
        if self.pin_image_bounds.is_some() && self.hit_test(pt) == HitTarget::Outside {
            return None;
        }
        let rect = self.canvas.editing_text_box()?;
        let mid_y = rect.y + (rect.height as i32) / 2;
        if (pt.x - rect.x).abs() <= HANDLE_HIT_RADIUS && (pt.y - mid_y).abs() <= HANDLE_HIT_RADIUS {
            return Some(TextHit::LeftHandle);
        }
        if (pt.x - rect.right()).abs() <= HANDLE_HIT_RADIUS
            && (pt.y - mid_y).abs() <= HANDLE_HIT_RADIUS
        {
            return Some(TextHit::RightHandle);
        }
        const BORDER_BAND: i32 = 6;
        let in_outer = pt.x >= rect.x - BORDER_BAND
            && pt.x <= rect.right() + BORDER_BAND
            && pt.y >= rect.y - BORDER_BAND
            && pt.y <= rect.bottom() + BORDER_BAND;
        if !in_outer {
            return None;
        }
        let in_inner = pt.x >= rect.x + BORDER_BAND
            && pt.x <= rect.right() - BORDER_BAND
            && pt.y >= rect.y + BORDER_BAND
            && pt.y <= rect.bottom() - BORDER_BAND;
        if in_inner {
            Some(TextHit::Inside)
        } else {
            Some(TextHit::Border)
        }
    }
}

pub(in crate::session) fn resize_rect(
    origin: PhysicalRect,
    handle: ResizeHandle,
    pt: PhysicalPoint,
) -> PhysicalRect {
    let mut left = origin.x;
    let mut top = origin.y;
    let mut right = origin.right();
    let mut bottom = origin.bottom();

    match handle {
        ResizeHandle::TopLeft => {
            left = pt.x;
            top = pt.y;
        }
        ResizeHandle::Top => top = pt.y,
        ResizeHandle::TopRight => {
            right = pt.x;
            top = pt.y;
        }
        ResizeHandle::Right => right = pt.x,
        ResizeHandle::BottomRight => {
            right = pt.x;
            bottom = pt.y;
        }
        ResizeHandle::Bottom => bottom = pt.y,
        ResizeHandle::BottomLeft => {
            left = pt.x;
            bottom = pt.y;
        }
        ResizeHandle::Left => left = pt.x,
    }

    PhysicalRect::from_points(
        PhysicalPoint::new(left, top),
        PhysicalPoint::new(right, bottom),
    )
}
