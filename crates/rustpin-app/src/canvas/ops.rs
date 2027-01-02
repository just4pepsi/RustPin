//! 画布实时绘制、自由笔触与橡皮擦擦除操作。

use rustpin_core::{PhysicalPoint, PhysicalRect};

use super::*;

impl AnnotationCanvas {
    pub fn begin_draw(&mut self, pt: PhysicalPoint) {
        let Some(tool) = self.active_tool else {
            return;
        };
        if tool != ToolKind::Text {
            self.commit_text();
        }
        match tool {
            ToolKind::Shape => {
                self.draft = Some(Annotation::Shape {
                    kind: self.shape_kind,
                    rect: PhysicalRect::new(pt.x, pt.y, 1, 1),
                    color: self.color,
                    thickness: self.thickness,
                    line_style: self.line_style,
                    filled: self.shape_filled,
                    corner_radius: (self.shape_corner_radius.min(100) * 2) as f32,
                });
            }
            ToolKind::Spotlight => {
                self.draft = Some(Annotation::Spotlight {
                    kind: self.shape_kind,
                    rect: PhysicalRect::new(pt.x, pt.y, 1, 1),
                    opacity: self.spotlight_opacity,
                    outlined: self.spotlight_outlined,
                    thickness: self.thickness,
                    color: self.color,
                    corner_radius: (self.shape_corner_radius.min(100) * 2) as f32,
                });
            }
            ToolKind::Arrow => {
                self.draft = Some(Annotation::Arrow {
                    start: pt,
                    end: pt,
                    control: None,
                    color: self.color,
                    thickness: self.thickness,
                    style: self.arrow_style,
                });
            }
            ToolKind::Polyline => {
                self.click_polyline_point(pt, false);
            }
            ToolKind::Pen => {
                self.draft = Some(Annotation::Pen {
                    points: vec![pt],
                    color: self.color,
                    thickness: self.thickness,
                    line_style: self.line_style,
                });
            }
            ToolKind::Highlighter => {
                self.draft = Some(Annotation::Highlighter {
                    mode: self.highlighter_mode,
                    rect: PhysicalRect::new(pt.x, pt.y, 1, 1),
                    points: vec![pt],
                    color: self.highlighter_color,
                    thickness: self.highlighter_thickness as f32,
                    blend: self.highlighter_blend,
                });
            }
            ToolKind::Text => {
                let est_h = (self.text_size as f32 * 1.32).ceil() as i32 + TEXT_BOX_PAD_Y * 2;
                let pos = PhysicalPoint::new(pt.x, pt.y - est_h / 2);
                self.begin_text_box(pos, TEXT_BOX_DEFAULT_MAX_WIDTH, false);
            }
            ToolKind::Watermark => {
                self.ensure_watermark();
            }
            ToolKind::Step => {
                let number = self.next_step;
                self.next_step += 1;
                self.push_item(Annotation::Step {
                    center: pt,
                    number,
                    format: self.step_format,
                    color: self.color,
                    size: self.step_size,
                });
            }
            ToolKind::Mosaic => {
                self.draft = Some(Annotation::Mosaic {
                    mode: self.mosaic_mode,
                    rect: PhysicalRect::new(pt.x, pt.y, 1, 1),
                    points: vec![pt],
                    brush_radius: self.mosaic_brush_size as f32 * 0.5,
                    effect: self.mosaic_effect,
                    strength: self.mosaic_strength,
                    cutouts: Vec::new(),
                });
            }
            ToolKind::Eraser => match self.eraser_mode {
                StrokeMode::Brush => {
                    self.eraser_stroke = Some(EraserStroke {
                        prev_items: self.items.clone(),
                        prev_next_step: self.next_step,
                        last_pt: pt,
                        modified: false,
                        active_cutouts: Vec::new(),
                    });
                    self.erase_brush_segment(pt, pt);
                }
                StrokeMode::Rect => {
                    self.eraser_rect = Some(PhysicalRect::new(pt.x, pt.y, 1, 1));
                }
            },
        }
    }

    pub fn update_draw(&mut self, anchor: PhysicalPoint, pt: PhysicalPoint) {
        if self.active_tool == Some(ToolKind::Eraser) {
            match self.eraser_mode {
                StrokeMode::Brush => {
                    let prev = self.eraser_stroke.as_ref().map(|s| s.last_pt).unwrap_or(pt);
                    if let Some(s) = self.eraser_stroke.as_mut() {
                        s.last_pt = pt;
                    }
                    self.erase_brush_segment(prev, pt);
                }
                StrokeMode::Rect => {
                    self.eraser_rect = Some(PhysicalRect::from_points(anchor, pt));
                }
            }
            return;
        }
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        match draft {
            Annotation::Shape { rect, .. } | Annotation::Spotlight { rect, .. } => {
                *rect = PhysicalRect::from_points(anchor, pt);
            }
            Annotation::Highlighter {
                mode, rect, points, ..
            } => match mode {
                StrokeMode::Rect => *rect = PhysicalRect::from_points(anchor, pt),
                StrokeMode::Brush => {
                    if let Some(&last) = points.last() {
                        let dx = pt.x - last.x;
                        let dy = pt.y - last.y;
                        if dx * dx + dy * dy >= 4 {
                            points.push(pt);
                        }
                    }
                }
            },
            Annotation::Arrow { end, .. } => {
                *end = pt;
            }
            Annotation::Pen { points, .. } => {
                if let Some(&last) = points.last() {
                    let dx = pt.x - last.x;
                    let dy = pt.y - last.y;
                    if dx * dx + dy * dy >= 4 {
                        points.push(pt);
                    }
                }
            }
            Annotation::Mosaic {
                mode, rect, points, ..
            } => match mode {
                StrokeMode::Rect => *rect = PhysicalRect::from_points(anchor, pt),
                StrokeMode::Brush => {
                    if let Some(&last) = points.last() {
                        let dx = pt.x - last.x;
                        let dy = pt.y - last.y;
                        if dx * dx + dy * dy >= 9 {
                            points.push(pt);
                        }
                    }
                }
            },
            Annotation::Polyline { .. }
            | Annotation::Text { .. }
            | Annotation::Step { .. }
            | Annotation::Watermark { .. } => {}
        }
    }

    pub fn finish_draw(&mut self) {
        if self.eraser_stroke.is_some() {
            self.commit_eraser_stroke();
            return;
        }
        if let Some(area) = self.eraser_rect.take() {
            if area.width >= 4 && area.height >= 4 {
                self.erase_rect_area(area);
            }
            return;
        }
        let Some(draft) = self.draft.take() else {
            return;
        };
        let valid = match &draft {
            Annotation::Shape { rect, .. } | Annotation::Spotlight { rect, .. } => {
                rect.width >= 4 && rect.height >= 4
            }
            Annotation::Highlighter {
                mode, rect, points, ..
            } => match mode {
                StrokeMode::Rect => rect.width >= 4 && rect.height >= 4,
                StrokeMode::Brush => !points.is_empty(),
            },
            Annotation::Mosaic {
                mode, rect, points, ..
            } => match mode {
                StrokeMode::Rect => rect.width >= 4 && rect.height >= 4,
                StrokeMode::Brush => !points.is_empty(),
            },
            Annotation::Arrow { start, end, .. } => {
                (end.x - start.x).abs() >= 4 || (end.y - start.y).abs() >= 4
            }
            Annotation::Polyline { points, .. } | Annotation::Pen { points, .. } => {
                points.len() >= 2
            }
            Annotation::Text { .. } | Annotation::Step { .. } | Annotation::Watermark { .. } => {
                true
            }
        };
        if valid {
            self.push_item(draft);
        }
    }

    /// 框选橡皮擦：马赛克仅挖空框选重叠部分（完全覆盖时才整体移除），其余矢量标注沿用整项擦除逻辑。
    fn erase_rect_area(&mut self, area: PhysicalRect) {
        let prev_items = self.items.clone();
        let prev_next_step = self.next_step;
        let mut modified = false;

        let mut next_items = Vec::with_capacity(self.items.len());
        for mut item in self.items.drain(..) {
            match &mut item {
                Annotation::Mosaic {
                    mode,
                    rect,
                    points,
                    brush_radius,
                    cutouts,
                    ..
                } => {
                    if let Some(bounds) = mosaic_bounds(*mode, *rect, points, *brush_radius) {
                        if bounds.intersect(&area).is_some() {
                            modified = true;
                            if rect_covers(area, bounds) {
                                continue;
                            }
                            cutouts.push(MosaicCutout::Rect(area));
                        }
                    }
                    next_items.push(item);
                }
                _ => {
                    if item.intersects_rect(area) {
                        modified = true;
                        continue;
                    }
                    next_items.push(item);
                }
            }
        }
        self.items = next_items;
        if modified {
            self.redo_stack.clear();
            self.history_redo.clear();
            self.history_undo.push(UndoOp::ReplaceItems {
                items: prev_items,
                next_step: prev_next_step,
            });
            self.last_drawn_index = None;
        }
    }

    /// 画笔橡皮擦：马赛克仅沿着实际擦拭轨迹局部挖空还原，其余矢量标注触碰时整体移除。
    fn erase_brush_segment(&mut self, prev: PhysicalPoint, cur: PhysicalPoint) {
        let r = (self.eraser_size as f32 * 0.5).max(1.0);
        let pad = r.ceil() as i32 + 1;
        let seg_bbox = PhysicalRect::new(
            prev.x.min(cur.x) - pad,
            prev.y.min(cur.y) - pad,
            (prev.x.max(cur.x) - prev.x.min(cur.x) + pad * 2 + 1).max(0) as u32,
            (prev.y.max(cur.y) - prev.y.min(cur.y) + pad * 2 + 1).max(0) as u32,
        );

        let mut modified = false;
        let mut active_cutouts = self
            .eraser_stroke
            .as_mut()
            .map(|s| std::mem::take(&mut s.active_cutouts))
            .unwrap_or_default();

        for (idx, item) in self.items.iter_mut().enumerate() {
            let Annotation::Mosaic {
                mode,
                rect,
                points,
                brush_radius,
                cutouts,
                ..
            } = item
            else {
                continue;
            };
            let Some(bounds) = mosaic_bounds(*mode, *rect, points, *brush_radius) else {
                continue;
            };
            if bounds.intersect(&seg_bbox).is_none() {
                continue;
            }

            let existing = active_cutouts
                .iter()
                .position(|&(item_idx, _)| item_idx == idx);
            let extended = if let Some(pos) = existing {
                let (_, cutout_idx) = active_cutouts[pos];
                if let Some(MosaicCutout::Brush { points: cpts, .. }) = cutouts.get_mut(cutout_idx)
                {
                    // 仅在上一笔轨迹仍连续连接到 prev 时追加，避免移出再移入时错误连线挖空中间区域。
                    if cpts.last().copied() == Some(prev) {
                        if cur != prev {
                            cpts.push(cur);
                        }
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };

            if !extended {
                let pts = if prev == cur {
                    vec![cur]
                } else {
                    vec![prev, cur]
                };
                let new_idx = cutouts.len();
                cutouts.push(MosaicCutout::Brush {
                    points: pts,
                    radius: r,
                });
                if let Some(pos) = existing {
                    active_cutouts[pos].1 = new_idx;
                } else {
                    active_cutouts.push((idx, new_idx));
                }
            }
            modified = true;
        }

        if let Some(idx) = self
            .items
            .iter()
            .rposition(|item| !matches!(item, Annotation::Mosaic { .. }) && item.hit_test(cur, r))
        {
            let removed = self.items.remove(idx);
            active_cutouts.retain_mut(|(item_idx, _)| {
                if *item_idx == idx {
                    return false;
                }
                if *item_idx > idx {
                    *item_idx -= 1;
                }
                true
            });
            if self.eraser_stroke.is_none() {
                self.redo_stack.push(removed);
            }
            modified = true;
        }

        if let Some(s) = self.eraser_stroke.as_mut() {
            s.active_cutouts = active_cutouts;
            if modified {
                s.modified = true;
            }
        }
        if modified {
            self.last_drawn_index = None;
        }
    }
}
