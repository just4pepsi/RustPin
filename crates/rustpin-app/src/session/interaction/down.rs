//! 截图会话鼠标左键按下交互状态切换。

use rustpin_core::PhysicalPoint;

use crate::canvas::{StrokeMode, ToolKind};

use super::super::types::{
    ArrowHit, DragMode, HitTarget, PolylineHit, ShapeHit, TextHit, ToolbarMenu,
};
use super::super::CaptureSession;

impl CaptureSession {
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
        if matches!(
            self.canvas.active_tool,
            Some(ToolKind::Shape | ToolKind::Spotlight)
        ) {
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
}
