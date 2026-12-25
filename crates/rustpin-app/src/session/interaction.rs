//! 截图会话指针命中测试、滚轮响应、选区/图形拖拽与圆角调整状态推进。

use rustpin_core::{PhysicalPoint, PhysicalRect};

use crate::canvas::{ShapeKind, StrokeMode, ToolKind, TEXT_BOX_MIN_WIDTH, TEXT_BOX_PAD_Y};
use crate::size_editor::SizeEditorHit;

use super::types::{
    ArrowHit, DragMode, HitTarget, PolylineHit, ResizeHandle, ShapeHit, SliderTarget, StylePopover,
    StyleWidget, TextHit, ToolbarMenu, TopBadgeButton, HANDLE_HIT_RADIUS, MIN_SELECTION_PX,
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

    pub fn on_left_down(&mut self, pt: PhysicalPoint) {
        self.cursor = pt;
        self.toolbar_menu = ToolbarMenu::None;
        if self.pin_image_bounds.is_some() && self.hit_test(pt) == HitTarget::Outside {
            return;
        }
        if self.hit_selection_corner_handle(pt) {
            self.drag = DragMode::AdjustingSelectionCornerRadius;
            return;
        }
        if self.canvas.active_tool == Some(ToolKind::Shape) {
            if let Some((_, shape_rect, _)) = self.canvas.active_shape() {
                if let Some(hit) = self.hit_active_shape(pt) {
                    match hit {
                        ShapeHit::CornerRadius => {
                            self.drag = DragMode::AdjustingCornerRadius;
                        }
                        ShapeHit::Handle(handle) => {
                            self.drag = DragMode::ResizingShape {
                                handle,
                                origin: shape_rect,
                            };
                        }
                        ShapeHit::Inside => {
                            self.drag = DragMode::MovingShape {
                                origin: shape_rect,
                                grab: pt,
                            };
                        }
                    }
                    return;
                }
            }
            if let Some(shape_rect) = self.canvas.select_shape_at(pt) {
                self.drag = DragMode::MovingShape {
                    origin: shape_rect,
                    grab: pt,
                };
                return;
            }
        }
        if self.canvas.active_tool == Some(ToolKind::Arrow) {
            if let Some((start, end, control)) = self.canvas.active_arrow() {
                if let Some(hit) = self.hit_active_arrow(pt) {
                    match hit {
                        ArrowHit::Start => {
                            self.drag = DragMode::MovingArrowEndpoint {
                                is_end: false,
                                origin_start: start,
                                origin_end: end,
                                origin_control: control,
                            };
                        }
                        ArrowHit::End => {
                            self.drag = DragMode::MovingArrowEndpoint {
                                is_end: true,
                                origin_start: start,
                                origin_end: end,
                                origin_control: control,
                            };
                        }
                        ArrowHit::CurveControl => {
                            self.drag = DragMode::BendingArrow;
                        }
                        ArrowHit::Shaft => {
                            self.drag = DragMode::MovingArrow {
                                origin_start: start,
                                origin_end: end,
                                origin_control: control,
                                grab: pt,
                            };
                        }
                    }
                    return;
                }
            }
            if let Some((start, end, control)) = self.canvas.select_arrow_at(pt) {
                self.drag = DragMode::MovingArrow {
                    origin_start: start,
                    origin_end: end,
                    origin_control: control,
                    grab: pt,
                };
                return;
            }
        }
        if self.canvas.active_tool == Some(ToolKind::Mosaic)
            && self.canvas.mosaic_mode == StrokeMode::Rect
        {
            if let Some(mosaic_rect) = self.canvas.active_mosaic_rect() {
                if let Some(hit) = self.hit_active_mosaic_rect(pt) {
                    match hit {
                        ShapeHit::Handle(handle) => {
                            self.drag = DragMode::ResizingMosaicRect {
                                handle,
                                origin: mosaic_rect,
                            };
                        }
                        ShapeHit::Inside | ShapeHit::CornerRadius => {
                            self.drag = DragMode::MovingMosaicRect {
                                origin: mosaic_rect,
                                grab: pt,
                            };
                        }
                    }
                    return;
                }
            }
            if let Some(mosaic_rect) = self.canvas.select_mosaic_rect_at(pt) {
                self.drag = DragMode::MovingMosaicRect {
                    origin: mosaic_rect,
                    grab: pt,
                };
                return;
            }
        }
        if self.canvas.active_tool == Some(ToolKind::Text) {
            // 文本模式严格仅识别与二次编辑文本框（不选中其他形状/箭头/折线）。
            if let Some(hit) = self.hit_active_text(pt) {
                if let Some(rect) = self.canvas.editing_text_box() {
                    match hit {
                        TextHit::LeftHandle => {
                            self.drag = DragMode::ResizingText {
                                is_left: true,
                                origin_rect: rect,
                            };
                        }
                        TextHit::RightHandle => {
                            self.drag = DragMode::ResizingText {
                                is_left: false,
                                origin_rect: rect,
                            };
                        }
                        TextHit::Border | TextHit::Inside => {
                            let origin_pos = PhysicalPoint::new(rect.x, rect.y);
                            self.drag = DragMode::MovingText {
                                origin_pos,
                                grab: pt,
                            };
                        }
                    }
                    return;
                }
            }
            if let Some(rect) = self.canvas.select_text_at(pt) {
                self.drag = DragMode::MovingText {
                    origin_pos: PhysicalPoint::new(rect.x, rect.y),
                    grab: pt,
                };
                return;
            }
            // 正在编辑文本框时点击框外（无论空白区或其他非文本图元）仅提交并结束当前输入。
            if self.canvas.editing_text.is_some() {
                self.canvas.commit_text();
                return;
            }
            if self.hit_test(pt) == HitTarget::Inside {
                self.drag = DragMode::CreatingTextBox { anchor: pt };
                return;
            }
        }
        if self.canvas.active_tool == Some(ToolKind::Step) {
            if let Some(center) = self.canvas.select_step_at(pt) {
                self.drag = DragMode::MovingStep {
                    origin_center: center,
                    grab: pt,
                };
                return;
            }
        }
        if self.canvas.active_tool == Some(ToolKind::Polyline) && !self.canvas.is_drawing_polyline()
        {
            if let Some(hit) = self.hit_active_polyline(pt) {
                match hit {
                    PolylineHit::Vertex(index) => {
                        self.drag = DragMode::MovingPolylineVertex { index };
                    }
                    PolylineHit::CurveControl(seg_index) => {
                        self.drag = DragMode::BendingPolylineSegment { seg_index };
                    }
                    PolylineHit::Segment => {
                        if let Some((pts, ctrls)) = self.canvas.active_polyline_with_controls() {
                            self.polyline_drag_origin = pts.to_vec();
                            self.polyline_drag_controls = ctrls.to_vec();
                            self.drag = DragMode::MovingPolyline { grab: pt };
                        }
                    }
                }
                return;
            }
            if self.canvas.select_polyline_at(pt) {
                if let Some((pts, ctrls)) = self.canvas.active_polyline_with_controls() {
                    self.polyline_drag_origin = pts.to_vec();
                    self.polyline_drag_controls = ctrls.to_vec();
                    self.drag = DragMode::MovingPolyline { grab: pt };
                }
                return;
            }
        }

        match self.hit_test(pt) {
            HitTarget::Handle(handle) => {
                if let Some(origin) = self.selection {
                    self.clear_qr();
                    self.drag = DragMode::Resizing { handle, origin };
                }
            }
            HitTarget::Inside => {
                if self.canvas.active_tool == Some(ToolKind::Watermark) {
                    self.canvas.commit_text();
                    self.canvas.ensure_watermark();
                    self.drag = DragMode::MovingWatermark {
                        origin_offset: self.canvas.current_watermark_offset(),
                        grab: pt,
                    };
                } else if self.canvas.active_tool == Some(ToolKind::Polyline) {
                    self.canvas.click_polyline_point(pt, self.shift_down);
                    self.drag = DragMode::Drawing { anchor: pt };
                } else if self.canvas.active_tool.is_some() {
                    self.canvas.begin_draw(pt);
                    self.drag = DragMode::Drawing { anchor: pt };
                } else if self.pin_image_bounds.is_none()
                    && !self.demo_canvas_mode
                    && !self.record_annot_mode
                {
                    if let Some(origin) = self.selection {
                        self.clear_qr();
                        self.drag = DragMode::Moving { origin, grab: pt };
                    }
                }
            }
            HitTarget::Outside => {
                if self.canvas.is_drawing_polyline() {
                    self.canvas.commit_polyline();
                    return;
                }
                if self.demo_canvas_mode || self.record_annot_mode {
                    return;
                }
                let snap_candidate = if self.selection.is_none() {
                    self.hovered_snap.or_else(|| self.find_snap_rect(pt))
                } else {
                    None
                };
                self.clear_qr();
                self.selection = None;
                self.hovered_snap = snap_candidate;
                self.drag = DragMode::Creating {
                    anchor: pt,
                    snap_candidate,
                };
            }
        }
    }

    pub fn on_mouse_move(&mut self, pt: PhysicalPoint) {
        self.cursor = pt;
        let bounds = self.desktop_bounds();

        match self.drag {
            DragMode::Idle => {
                if let Some(picker) = self.color_picker.as_mut() {
                    if !picker.eyedropper_active {
                        picker.hovered = picker.hit_test(pt);
                    }
                    return;
                }
                if let Some(ed) = self.size_editor.as_mut() {
                    if ed.dragging_text {
                        let _ = ed.on_mouse_drag(pt);
                    } else {
                        ed.hovered = ed.hit_test(pt);
                    }
                    return;
                }
                if self.selection.is_none() {
                    self.snap_level = 0;
                    self.hovered_snap = self.find_snap_rect(pt);
                    self.hovered_action = None;
                    self.hovered_style = None;
                    self.hovered_top_badge = None;
                    self.hovered_selection_corner = false;
                    self.refresh_tooltip_visible = false;
                    self.hovered_size_badge = false;
                } else {
                    self.hovered_snap = None;
                    self.hovered_action = self.hit_toolbar(pt);
                    self.hovered_top_badge = self.hit_top_badge(pt).map(|(b, _)| b);
                    self.hovered_selection_corner = self.hit_selection_corner_handle(pt);
                    if self.hovered_top_badge != Some(TopBadgeButton::Refresh) {
                        self.refresh_tooltip_visible = false;
                    }
                    self.hovered_size_badge = self.hovered_top_badge == Some(TopBadgeButton::Size);
                    self.update_style_hover(pt);
                    if self.canvas.is_drawing_polyline() {
                        let clamp = self.selection.unwrap_or(bounds);
                        let clamped = PhysicalPoint::new(
                            pt.x.clamp(clamp.x, clamp.right() - 1),
                            pt.y.clamp(clamp.y, clamp.bottom() - 1),
                        );
                        self.canvas
                            .update_polyline_preview(clamped, self.shift_down);
                    }
                }
            }
            DragMode::Creating { anchor, .. } => {
                if (pt.x - anchor.x).abs() >= 3 || (pt.y - anchor.y).abs() >= 3 {
                    self.hovered_snap = None;
                    let raw = PhysicalRect::from_points(anchor, pt);
                    self.selection = raw.intersect(&bounds);
                }
            }
            DragMode::Moving { origin, grab } => {
                let moved = origin.translated(pt.x - grab.x, pt.y - grab.y);
                self.selection = Some(moved.clamp_within(&bounds));
            }
            DragMode::Resizing { handle, origin } => {
                let resized = resize_rect(origin, handle, pt);
                self.selection = resized.intersect(&bounds);
            }
            DragMode::Drawing { anchor } => {
                if self.canvas.active_tool == Some(ToolKind::Polyline) {
                    let clamp = self.selection.unwrap_or(bounds);
                    let clamped = PhysicalPoint::new(
                        pt.x.clamp(clamp.x, clamp.right() - 1),
                        pt.y.clamp(clamp.y, clamp.bottom() - 1),
                    );
                    self.canvas
                        .update_polyline_preview(clamped, self.shift_down);
                } else {
                    let target = if let Some(view) =
                        self.selection.filter(|_| self.pin_image_bounds.is_some())
                    {
                        PhysicalPoint::new(
                            pt.x.clamp(view.x, view.right() - 1),
                            pt.y.clamp(view.y, view.bottom() - 1),
                        )
                    } else {
                        pt
                    };
                    self.canvas.update_draw(anchor, target);
                }
            }
            DragMode::MovingShape { origin, grab } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                let moved = origin
                    .translated(pt.x - grab.x, pt.y - grab.y)
                    .clamp_within(&clamp_bounds);
                self.canvas.update_active_shape_rect(moved);
            }
            DragMode::ResizingShape { handle, origin } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                if let Some(resized) = resize_rect(origin, handle, pt).intersect(&clamp_bounds) {
                    if resized.width >= 8 && resized.height >= 8 {
                        self.canvas.update_active_shape_rect(resized);
                    }
                }
            }
            DragMode::MovingMosaicRect { origin, grab } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                let moved = origin
                    .translated(pt.x - grab.x, pt.y - grab.y)
                    .clamp_within(&clamp_bounds);
                self.canvas.update_active_mosaic_rect(moved);
            }
            DragMode::ResizingMosaicRect { handle, origin } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                if let Some(resized) = resize_rect(origin, handle, pt).intersect(&clamp_bounds) {
                    if resized.width >= 8 && resized.height >= 8 {
                        self.canvas.update_active_mosaic_rect(resized);
                    }
                }
            }
            DragMode::MovingArrow {
                origin_start,
                origin_end,
                origin_control,
                grab,
            } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                let min_x = origin_start.x.min(origin_end.x);
                let max_x = origin_start.x.max(origin_end.x);
                let min_y = origin_start.y.min(origin_end.y);
                let max_y = origin_start.y.max(origin_end.y);
                let dx = (pt.x - grab.x)
                    .clamp(clamp_bounds.x - min_x, (clamp_bounds.right() - 1) - max_x);
                let dy = (pt.y - grab.y)
                    .clamp(clamp_bounds.y - min_y, (clamp_bounds.bottom() - 1) - max_y);
                let next_start = PhysicalPoint::new(origin_start.x + dx, origin_start.y + dy);
                let next_end = PhysicalPoint::new(origin_end.x + dx, origin_end.y + dy);
                let next_ctrl = origin_control.map(|c| PhysicalPoint::new(c.x + dx, c.y + dy));
                self.canvas
                    .update_active_arrow(next_start, next_end, next_ctrl);
            }
            DragMode::MovingArrowEndpoint {
                is_end,
                origin_start,
                origin_end,
                origin_control,
            } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                let mut target = PhysicalPoint::new(
                    pt.x.clamp(clamp_bounds.x, clamp_bounds.right() - 1),
                    pt.y.clamp(clamp_bounds.y, clamp_bounds.bottom() - 1),
                );
                let fixed = if is_end { origin_start } else { origin_end };
                if self.shift_down {
                    let snapped = crate::canvas::snap_45_degrees(fixed, target);
                    target = PhysicalPoint::new(
                        snapped.x.clamp(clamp_bounds.x, clamp_bounds.right() - 1),
                        snapped.y.clamp(clamp_bounds.y, clamp_bounds.bottom() - 1),
                    );
                }
                let (next_start, next_end, dx, dy) = if is_end {
                    (
                        origin_start,
                        target,
                        target.x - origin_end.x,
                        target.y - origin_end.y,
                    )
                } else {
                    (
                        target,
                        origin_end,
                        target.x - origin_start.x,
                        target.y - origin_start.y,
                    )
                };
                let next_ctrl =
                    origin_control.map(|c| PhysicalPoint::new(c.x + dx / 2, c.y + dy / 2));
                self.canvas
                    .update_active_arrow(next_start, next_end, next_ctrl);
            }
            DragMode::BendingArrow => {
                if let Some((start, end, _)) = self.canvas.active_arrow() {
                    let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                    let target = PhysicalPoint::new(
                        pt.x.clamp(clamp_bounds.x, clamp_bounds.right() - 1),
                        pt.y.clamp(clamp_bounds.y, clamp_bounds.bottom() - 1),
                    );
                    let next_ctrl = crate::canvas::quad_control_from_midpoint(start, target, end);
                    self.canvas.update_active_arrow(start, end, next_ctrl);
                }
            }
            DragMode::MovingPolylineVertex { index } => {
                let clamp = self.selection.unwrap_or(bounds);
                let mut target = PhysicalPoint::new(
                    pt.x.clamp(clamp.x, clamp.right() - 1),
                    pt.y.clamp(clamp.y, clamp.bottom() - 1),
                );
                if self.shift_down {
                    if let Some(pts) = self.canvas.active_polyline() {
                        let neighbor = if index > 0 {
                            pts.get(index - 1).copied()
                        } else {
                            pts.get(1).copied()
                        };
                        if let Some(anchor) = neighbor {
                            let snapped = crate::canvas::snap_45_degrees(anchor, target);
                            target = PhysicalPoint::new(
                                snapped.x.clamp(clamp.x, clamp.right() - 1),
                                snapped.y.clamp(clamp.y, clamp.bottom() - 1),
                            );
                        }
                    }
                }
                self.canvas.update_active_polyline_vertex(index, target);
            }
            DragMode::BendingPolylineSegment { seg_index } => {
                if let Some(pts) = self.canvas.active_polyline() {
                    if let (Some(&a), Some(&b)) = (pts.get(seg_index), pts.get(seg_index + 1)) {
                        let clamp_bounds =
                            self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                        let target = PhysicalPoint::new(
                            pt.x.clamp(clamp_bounds.x, clamp_bounds.right() - 1),
                            pt.y.clamp(clamp_bounds.y, clamp_bounds.bottom() - 1),
                        );
                        let next_ctrl = crate::canvas::quad_control_from_midpoint(a, target, b);
                        self.canvas
                            .update_active_polyline_curve(seg_index, next_ctrl);
                    }
                }
            }
            DragMode::MovingPolyline { grab } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                self.canvas.translate_active_polyline(
                    &self.polyline_drag_origin,
                    &self.polyline_drag_controls,
                    pt.x - grab.x,
                    pt.y - grab.y,
                    clamp_bounds,
                );
            }
            DragMode::CreatingTextBox { anchor } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                if (pt.x - anchor.x).abs() >= 12 || (pt.y - anchor.y).abs() >= 12 {
                    self.canvas.text_draft_rect =
                        PhysicalRect::from_points(anchor, pt).intersect(&clamp_bounds);
                } else {
                    self.canvas.text_draft_rect = None;
                }
            }
            DragMode::MovingText { origin_pos, grab } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                let next_pos = PhysicalPoint::new(
                    origin_pos.x + (pt.x - grab.x),
                    origin_pos.y + (pt.y - grab.y),
                );
                self.canvas.move_editing_text(next_pos, clamp_bounds);
            }
            DragMode::ResizingText {
                is_left,
                origin_rect,
            } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                let min_w = TEXT_BOX_MIN_WIDTH as i32;
                if is_left {
                    let right = origin_rect.right().min(clamp_bounds.right());
                    let max_left = (right - min_w).max(clamp_bounds.x);
                    let left = pt.x.clamp(clamp_bounds.x, max_left);
                    self.canvas
                        .resize_editing_text_width(left, (right - left).max(min_w) as u32);
                } else {
                    let left = origin_rect.x;
                    let min_right = (left + min_w).min(clamp_bounds.right());
                    let right = pt.x.clamp(min_right, clamp_bounds.right());
                    self.canvas
                        .resize_editing_text_width(left, (right - left).max(min_w) as u32);
                }
            }
            DragMode::MovingStep {
                origin_center,
                grab,
            } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                let next = PhysicalPoint::new(
                    (origin_center.x + pt.x - grab.x)
                        .clamp(clamp_bounds.x, clamp_bounds.right() - 1),
                    (origin_center.y + pt.y - grab.y)
                        .clamp(clamp_bounds.y, clamp_bounds.bottom() - 1),
                );
                self.canvas.update_active_step_center(next);
            }
            DragMode::MovingWatermark {
                origin_offset,
                grab,
            } => {
                self.canvas
                    .shift_watermark_offset(origin_offset, pt.x - grab.x, pt.y - grab.y);
            }
            DragMode::AdjustingCornerRadius => {
                if let Some((ShapeKind::Rect, rect, _)) = self.canvas.active_shape() {
                    let max_box_r = (rect.width.min(rect.height) as f32 * 0.5).max(1.0);
                    let max_drag_px = max_box_r.min(200.0);
                    let px = (rect.right() - pt.x) as f32;
                    let level = if px >= max_drag_px - 0.5 {
                        100
                    } else {
                        ((px.max(0.0) * 0.5).round() as u32).min(100)
                    };
                    self.canvas.set_corner_radius(level);
                }
            }
            DragMode::AdjustingSelectionCornerRadius => {
                if let Some(sel) = self.selection {
                    let max_box_r = (sel.width.min(sel.height) as f32 * 0.5).max(1.0);
                    let max_drag_px = max_box_r.min(200.0);
                    let px = (sel.right() - pt.x) as f32;
                    let level = if px >= max_drag_px - 0.5 {
                        100
                    } else {
                        ((px.max(0.0) * 0.5).round() as u32).min(100)
                    };
                    self.capture_corner_radius = level;
                }
            }
            DragMode::Sliding(target) => {
                self.update_slider_from_x(target, pt.x);
            }
            DragMode::MovingColorPicker { origin, grab } => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.move_to(
                        PhysicalPoint::new(origin.x + pt.x - grab.x, origin.y + pt.y - grab.y),
                        bounds,
                    );
                }
            }
            DragMode::ColorPickerSv => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.update_sv_from_point(pt);
                }
                self.sync_color_picker_preview();
            }
            DragMode::ColorPickerHue => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.update_hue_from_x(pt.x);
                }
                self.sync_color_picker_preview();
            }
            DragMode::ColorPickerAlpha => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.update_alpha_from_x(pt.x);
                }
                self.sync_color_picker_preview();
            }
        }
    }

    pub fn on_left_up(&mut self, pt: PhysicalPoint) {
        let drag = self.drag;
        self.on_mouse_move(pt);
        self.drag = DragMode::Idle;

        if let DragMode::CreatingTextBox { anchor } = drag {
            let draft_rect = self.canvas.text_draft_rect.take();
            let clamp_bounds = self
                .pin_image_bounds
                .or(self.selection)
                .unwrap_or_else(|| self.desktop_bounds());
            let min_w = TEXT_BOX_MIN_WIDTH as i32;
            if let Some(rc) = draft_rect.filter(|r| r.width >= 24) {
                let bx = rc.x.clamp(
                    clamp_bounds.x,
                    (clamp_bounds.right() - min_w).max(clamp_bounds.x),
                );
                let avail_w = (clamp_bounds.right() - bx).max(min_w) as u32;
                let max_w = rc.width.clamp(TEXT_BOX_MIN_WIDTH, avail_w);
                let by = rc.y.clamp(
                    clamp_bounds.y,
                    (clamp_bounds.bottom() - 24).max(clamp_bounds.y),
                );
                self.canvas
                    .begin_text_box(PhysicalPoint::new(bx, by), max_w, true);
            } else {
                let bx = anchor.x.clamp(
                    clamp_bounds.x,
                    (clamp_bounds.right() - min_w).max(clamp_bounds.x),
                );
                let est_h =
                    (self.canvas.text_size as f32 * 1.32).ceil() as i32 + TEXT_BOX_PAD_Y * 2;
                let by = (anchor.y - est_h / 2).clamp(
                    clamp_bounds.y,
                    (clamp_bounds.bottom() - est_h).max(clamp_bounds.y),
                );
                let avail_w = (clamp_bounds.right() - bx).max(min_w) as u32;
                self.canvas
                    .begin_text_box(PhysicalPoint::new(bx, by), avail_w, false);
            }
            return;
        }

        if matches!(
            drag,
            DragMode::Sliding(_)
                | DragMode::MovingShape { .. }
                | DragMode::ResizingShape { .. }
                | DragMode::MovingMosaicRect { .. }
                | DragMode::ResizingMosaicRect { .. }
                | DragMode::MovingArrow { .. }
                | DragMode::MovingArrowEndpoint { .. }
                | DragMode::BendingArrow
                | DragMode::MovingPolylineVertex { .. }
                | DragMode::BendingPolylineSegment { .. }
                | DragMode::MovingPolyline { .. }
                | DragMode::MovingText { .. }
                | DragMode::ResizingText { .. }
                | DragMode::MovingStep { .. }
                | DragMode::MovingWatermark { .. }
                | DragMode::AdjustingCornerRadius
                | DragMode::AdjustingSelectionCornerRadius
                | DragMode::MovingColorPicker { .. }
                | DragMode::ColorPickerSv
                | DragMode::ColorPickerHue
                | DragMode::ColorPickerAlpha
        ) {
            return;
        }
        if matches!(drag, DragMode::Drawing { .. }) {
            if self.canvas.active_tool == Some(ToolKind::Polyline) {
                let clamp = self.selection.unwrap_or_else(|| self.desktop_bounds());
                let clamped = PhysicalPoint::new(
                    pt.x.clamp(clamp.x, clamp.right() - 1),
                    pt.y.clamp(clamp.y, clamp.bottom() - 1),
                );
                self.canvas.release_polyline_drag(clamped, self.shift_down);
            } else {
                self.canvas.finish_draw();
            }
            return;
        }

        if let DragMode::Creating {
            anchor,
            snap_candidate,
        } = drag
        {
            if (pt.x - anchor.x).abs() < 3 && (pt.y - anchor.y).abs() < 3 {
                if let Some(snapped) = snap_candidate {
                    self.selection = Some(snapped);
                    self.hovered_snap = None;
                    self.hovered_action = self.hit_toolbar(pt);
                    return;
                }
            }
        }

        if let Some(sel) = self.selection.filter(|_| self.pin_image_bounds.is_none()) {
            if sel.width < MIN_SELECTION_PX || sel.height < MIN_SELECTION_PX {
                self.selection = None;
                self.hovered_snap = self.find_snap_rect(pt);
            }
        }
    }

    // 激活标注工具时右键先结束折线/文字或退出工具；已有选区时清空选区；无选区时直接取消本次截图。
}

pub(super) fn resize_rect(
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
