//! 截图会话鼠标移动拖拽推进与左键抬起提交。

use rustpin_core::{PhysicalPoint, PhysicalRect};

use crate::canvas::{ShapeKind, ToolKind, TEXT_BOX_MIN_WIDTH, TEXT_BOX_PAD_Y};

use super::super::types::{DragMode, TopBadgeButton, MIN_SELECTION_PX};
use super::super::CaptureSession;
use super::resize_rect;

impl CaptureSession {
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
            DragMode::ScrollingFontList { grab_offset_y } => {
                self.update_font_scroll_from_y(pt.y, grab_offset_y);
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
                | DragMode::ScrollingFontList { .. }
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
