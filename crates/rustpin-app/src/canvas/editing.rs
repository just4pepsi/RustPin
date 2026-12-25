//! 标注图元选中、移动、缩放、圆角调节、样式同步与工具切换逻辑。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use super::draw::{dist_to_segment, snap_45_degrees};
use super::types::{
    compute_text_box_rect, Annotation, ArrowStyle, LineStyle, MosaicEffect, PolylineDraft,
    ShapeKind, StepFormat, StrokeMode, TextEdit, ToolKind, TEXT_BOX_MIN_WIDTH,
};
use super::{dist_to_quad_bezier, AnnotationCanvas};

impl AnnotationCanvas {
    /// 激活水印工具时若尚无水印则立即创建一条全选区斜铺水印，做到即点即见。
    pub fn ensure_watermark(&mut self) {
        if self
            .items
            .iter()
            .any(|item| matches!(item, Annotation::Watermark { .. }))
        {
            return;
        }
        self.push_item(Annotation::Watermark {
            text: self.watermark_text.clone(),
            color: self.watermark_color,
            font_size: self.watermark_size,
            opacity: self.watermark_opacity,
            angle_deg: self.watermark_angle,
            spacing: self.watermark_spacing,
            offset_x: 0,
            offset_y: 0,
        });
    }

    pub(super) fn sync_active_watermark(&mut self) {
        if let Some(Annotation::Watermark {
            text,
            color,
            font_size,
            opacity,
            angle_deg,
            spacing,
            ..
        }) = self
            .items
            .iter_mut()
            .rev()
            .find(|item| matches!(item, Annotation::Watermark { .. }))
        {
            *text = self.watermark_text.clone();
            *color = self.watermark_color;
            *font_size = self.watermark_size;
            *opacity = self.watermark_opacity;
            *angle_deg = self.watermark_angle;
            *spacing = self.watermark_spacing;
        }
    }

    pub fn set_watermark_opacity(&mut self, value: u32) {
        self.watermark_opacity = value.clamp(5, 100) as u8;
        self.ensure_watermark();
        self.sync_active_watermark();
    }

    pub fn set_watermark_spacing(&mut self, value: u32) {
        self.watermark_spacing = value.clamp(36, 240);
        self.ensure_watermark();
        self.sync_active_watermark();
    }

    pub fn cycle_watermark_angle(&mut self) {
        self.watermark_angle = match self.watermark_angle {
            -30 => -45,
            -45 => 0,
            0 => 30,
            _ => -30,
        };
        self.ensure_watermark();
        self.sync_active_watermark();
    }

    pub fn current_watermark_offset(&self) -> (i32, i32) {
        self.items
            .iter()
            .rev()
            .find_map(|item| match item {
                Annotation::Watermark {
                    offset_x, offset_y, ..
                } => Some((*offset_x, *offset_y)),
                _ => None,
            })
            .unwrap_or((0, 0))
    }

    pub fn shift_watermark_offset(&mut self, origin: (i32, i32), dx: i32, dy: i32) {
        self.ensure_watermark();
        if let Some(Annotation::Watermark {
            offset_x, offset_y, ..
        }) = self
            .items
            .iter_mut()
            .rev()
            .find(|item| matches!(item, Annotation::Watermark { .. }))
        {
            *offset_x = origin.0 + dx;
            *offset_y = origin.1 + dy;
        }
    }

    pub fn active_display_color(&self) -> Rgba {
        if self.active_tool == Some(ToolKind::Watermark) {
            self.watermark_color
        } else {
            self.color
        }
    }

    pub fn is_drawing_polyline(&self) -> bool {
        self.polyline_draft.is_some()
    }

    /// 返回当前工具为折线且刚刚提交的活动折线顶点列表（供画布拖拽微调顶点或整体平移）。
    pub fn active_polyline(&self) -> Option<&[PhysicalPoint]> {
        self.active_polyline_with_controls().map(|(pts, _)| pts)
    }

    /// 返回当前活动折线的顶点与每段可选二次贝塞尔控制点列表。
    pub fn active_polyline_with_controls(
        &self,
    ) -> Option<(&[PhysicalPoint], &[Option<PhysicalPoint>])> {
        if self.active_tool != Some(ToolKind::Polyline) || self.polyline_draft.is_some() {
            return None;
        }
        match self.last_drawn_index.and_then(|i| self.items.get(i)) {
            Some(Annotation::Polyline {
                points, controls, ..
            }) if points.len() >= 2 => Some((points.as_slice(), controls.as_slice())),
            _ => None,
        }
    }

    /// 判断点是否命中画布上任意已有折线/直线（供悬浮指针反馈）。
    pub fn has_polyline_at(&self, pt: PhysicalPoint) -> bool {
        self.items.iter().any(|item| match item {
            Annotation::Polyline {
                points,
                controls,
                thickness,
                ..
            } => {
                let tol = (*thickness * 0.5 + 8.0).max(11.0);
                points.windows(2).enumerate().any(|(seg_idx, w)| {
                    let ctrl = controls.get(seg_idx).copied().flatten();
                    dist_to_quad_bezier(pt, w[0], ctrl, w[1]) <= tol
                })
            }
            _ => false,
        })
    }

    /// 点击画布上任意已有折线/直线时将其重新选中，并同步样式条颜色、粗细与线型。
    pub fn select_polyline_at(&mut self, pt: PhysicalPoint) -> bool {
        let Some(idx) = self.items.iter().rposition(|item| match item {
            Annotation::Polyline {
                points,
                controls,
                thickness,
                ..
            } => {
                let tol = (*thickness * 0.5 + 8.0).max(11.0);
                points.windows(2).enumerate().any(|(seg_idx, w)| {
                    let ctrl = controls.get(seg_idx).copied().flatten();
                    dist_to_quad_bezier(pt, w[0], ctrl, w[1]) <= tol
                })
            }
            _ => false,
        }) else {
            return false;
        };
        self.last_drawn_index = Some(idx);
        if let Annotation::Polyline {
            color,
            thickness,
            line_style,
            ..
        } = &self.items[idx]
        {
            self.color = *color;
            self.thickness = *thickness;
            self.line_style = *line_style;
        }
        true
    }

    pub fn update_active_polyline_vertex(&mut self, index: usize, pt: PhysicalPoint) {
        if let Some(Annotation::Polyline {
            points, controls, ..
        }) = self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            if let Some(&old) = points.get(index) {
                let dx = pt.x - old.x;
                let dy = pt.y - old.y;
                points[index] = pt;
                // 移动弯曲折线的端点时同步半幅平移相邻段控制点，保持曲率平滑自然。
                if index > 0 {
                    if let Some(Some(c)) = controls.get_mut(index - 1) {
                        *c = PhysicalPoint::new(c.x + dx / 2, c.y + dy / 2);
                    }
                }
                if let Some(Some(c)) = controls.get_mut(index) {
                    *c = PhysicalPoint::new(c.x + dx / 2, c.y + dy / 2);
                }
            }
        }
    }

    /// 更新当前活动折线第 `seg_index` 段的二次贝塞尔控制点（支持把直线拖拽变为平滑曲线）。
    pub fn update_active_polyline_curve(
        &mut self,
        seg_index: usize,
        control: Option<PhysicalPoint>,
    ) {
        if let Some(Annotation::Polyline {
            points, controls, ..
        }) = self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            let seg_count = points.len().saturating_sub(1);
            if controls.len() < seg_count {
                controls.resize(seg_count, None);
            }
            if let Some(slot) = controls.get_mut(seg_index) {
                *slot = control;
            }
        }
    }

    pub fn translate_active_polyline(
        &mut self,
        origin_pts: &[PhysicalPoint],
        origin_controls: &[Option<PhysicalPoint>],
        dx: i32,
        dy: i32,
        bounds: PhysicalRect,
    ) {
        if let Some(Annotation::Polyline {
            points, controls, ..
        }) = self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            if points.len() != origin_pts.len() || origin_pts.is_empty() {
                return;
            }
            let min_x = origin_pts.iter().map(|p| p.x).min().unwrap_or(0);
            let max_x = origin_pts.iter().map(|p| p.x).max().unwrap_or(0);
            let min_y = origin_pts.iter().map(|p| p.y).min().unwrap_or(0);
            let max_y = origin_pts.iter().map(|p| p.y).max().unwrap_or(0);
            let clamped_dx = dx.clamp(bounds.x - min_x, (bounds.right() - 1) - max_x);
            let clamped_dy = dy.clamp(bounds.y - min_y, (bounds.bottom() - 1) - max_y);
            for (dst, &orig) in points.iter_mut().zip(origin_pts) {
                *dst = PhysicalPoint::new(orig.x + clamped_dx, orig.y + clamped_dy);
            }
            let seg_count = points.len().saturating_sub(1);
            if controls.len() < seg_count {
                controls.resize(seg_count, None);
            }
            for (dst, &orig_c) in controls.iter_mut().zip(origin_controls) {
                *dst = orig_c.map(|c| PhysicalPoint::new(c.x + clamped_dx, c.y + clamped_dy));
            }
        }
    }

    /// 开始或追加折线顶点（连续左键定点，支持按住 Shift 45°/正交吸附）。
    pub fn click_polyline_point(&mut self, pt: PhysicalPoint, snap_angle: bool) {
        self.commit_text();
        if let Some(d) = self.polyline_draft.as_mut() {
            let anchor = *d.points.last().unwrap_or(&pt);
            let target = if snap_angle {
                snap_45_degrees(anchor, pt)
            } else {
                pt
            };
            let dx = target.x - anchor.x;
            let dy = target.y - anchor.y;
            if dx * dx + dy * dy >= 9 {
                d.points.push(target);
            }
            d.preview = target;
            d.dragging_segment = true;
            d.drag_start = pt;
        } else {
            self.polyline_draft = Some(PolylineDraft {
                points: vec![pt],
                preview: pt,
                color: self.color,
                thickness: self.thickness,
                line_style: self.line_style,
                dragging_segment: true,
                drag_start: pt,
            });
            self.last_drawn_index = None;
        }
    }

    pub fn update_polyline_preview(&mut self, pt: PhysicalPoint, snap_angle: bool) {
        if let Some(d) = self.polyline_draft.as_mut() {
            if let Some(&anchor) = d.points.last() {
                d.preview = if snap_angle {
                    snap_45_degrees(anchor, pt)
                } else {
                    pt
                };
            }
        }
    }

    /// 松开左键时的分流交互：
    /// - 按压并拖动超过 10px 后松开：落定终点并立即结束提交（不再停留在连续折线预览态）；
    /// - 原地单击松开：保留实时橡皮筋预览，可继续点击无限折角，直至右键/双击/Enter 结束。
    pub fn release_polyline_drag(&mut self, pt: PhysicalPoint, snap_angle: bool) {
        let mut should_commit = false;
        if let Some(d) = self.polyline_draft.as_mut() {
            if let Some(&anchor) = d.points.last() {
                let target = if snap_angle {
                    snap_45_degrees(anchor, pt)
                } else {
                    pt
                };
                d.preview = target;
                if d.dragging_segment {
                    d.dragging_segment = false;
                    let mdx = pt.x - d.drag_start.x;
                    let mdy = pt.y - d.drag_start.y;
                    let adx = target.x - anchor.x;
                    let ady = target.y - anchor.y;
                    if mdx * mdx + mdy * mdy >= 100 && adx * adx + ady * ady >= 16 {
                        d.points.push(target);
                        should_commit = true;
                    }
                }
            }
        }
        if should_commit {
            self.commit_polyline();
        }
    }

    /// 撤回折线绘制中的上一个折点（若仅剩起点则取消草稿）。
    pub fn pop_polyline_vertex(&mut self) -> bool {
        let Some(d) = self.polyline_draft.as_mut() else {
            return false;
        };
        if d.points.len() > 1 {
            d.points.pop();
        } else {
            self.polyline_draft = None;
        }
        true
    }

    /// 结束当前折线绘制并提交为正式标注（不足 2 个顶点时直接丢弃）。
    pub fn commit_polyline(&mut self) -> bool {
        let Some(d) = self.polyline_draft.take() else {
            return false;
        };
        if d.points.len() >= 2 {
            let seg_count = d.points.len() - 1;
            self.push_item(Annotation::Polyline {
                points: d.points,
                controls: vec![None; seg_count],
                color: d.color,
                thickness: d.thickness,
                line_style: d.line_style,
            });
            true
        } else {
            false
        }
    }

    pub fn cancel_polyline(&mut self) -> bool {
        self.polyline_draft.take().is_some()
    }

    pub fn current_size_value(&self) -> u32 {
        match self.active_tool {
            Some(ToolKind::Text) => self.text_size,
            Some(ToolKind::Watermark) => self.watermark_size,
            Some(ToolKind::Step) => self.step_size,
            Some(ToolKind::Mosaic) => self.mosaic_brush_size,
            Some(ToolKind::Eraser) => self.eraser_size,
            _ => self.thickness.round() as u32,
        }
    }

    pub fn set_shape_kind(&mut self, kind: ShapeKind) {
        self.shape_kind = kind;
        if let Some(Annotation::Shape { kind: k, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *k = kind;
        }
    }

    pub fn toggle_shape_filled(&mut self) {
        self.shape_filled = !self.shape_filled;
        if let Some(Annotation::Shape { filled, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *filled = self.shape_filled;
        }
    }

    /// 设置图形圆角档位（0-100 档，对应矩形实际渲染的 0-200px 物理像素圆角）。
    pub fn set_corner_radius(&mut self, value: u32) {
        let next = value.min(100);
        self.shape_corner_radius = next;
        if let Some(Annotation::Shape { corner_radius, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *corner_radius = (next * 2) as f32;
        }
    }

    /// 将圆角调整为最大档位 100（对应 200px，渲染时自动受矩形短边一半约束成胶囊/圆形）。
    pub fn set_corner_radius_full(&mut self) {
        self.set_corner_radius(100);
    }

    /// 滚轮平滑调整圆角半径，并同步更新刚刚绘制的矩形。
    pub fn adjust_corner_radius(&mut self, delta: i32) -> bool {
        let cur = self.shape_corner_radius as i32;
        let step = if cur < 16 {
            2
        } else if cur < 48 {
            4
        } else {
            6
        };
        let next = (cur + delta * step).clamp(0, 100) as u32;
        let changed = next != self.shape_corner_radius;
        if changed {
            self.set_corner_radius(next);
        }
        changed
    }

    /// 返回当前工具为图形且刚刚绘制的活动图形（用于叠加 8 点缩放控点与画布内圆角拖拽控点）。
    pub fn active_shape(&self) -> Option<(ShapeKind, PhysicalRect, f32)> {
        if self.active_tool != Some(ToolKind::Shape) || self.draft.is_some() {
            return None;
        }
        match self.last_drawn_index.and_then(|i| self.items.get(i)) {
            Some(Annotation::Shape {
                kind,
                rect,
                corner_radius,
                ..
            }) => Some((*kind, *rect, *corner_radius)),
            _ => None,
        }
    }

    /// 更新当前活动图形的外接矩形（供画布拖拽移动或 8 点控点缩放）。
    pub fn update_active_shape_rect(&mut self, next_rect: PhysicalRect) {
        if let Some(Annotation::Shape { rect, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *rect = next_rect;
        }
    }

    /// 判断点是否命中画布上任意已有图形（供图形模式下悬浮指针反馈）。
    pub fn has_shape_at(&self, pt: PhysicalPoint) -> bool {
        self.items.iter().any(|item| match item {
            Annotation::Shape {
                kind,
                rect,
                thickness,
                filled,
                ..
            } => shape_hit_for_select(*kind, *rect, *thickness, *filled, pt),
            _ => false,
        })
    }

    /// 点击画布上任意已有形状（实心/紧凑图形命中内部，大型空心框命中边框附近）将其重新选中并同步样式。
    pub fn select_shape_at(&mut self, pt: PhysicalPoint) -> Option<PhysicalRect> {
        let idx = self.items.iter().rposition(|item| match item {
            Annotation::Shape {
                kind,
                rect,
                thickness,
                filled,
                ..
            } => shape_hit_for_select(*kind, *rect, *thickness, *filled, pt),
            _ => false,
        })?;
        self.last_drawn_index = Some(idx);
        if let Annotation::Shape {
            kind,
            rect,
            color,
            thickness,
            line_style,
            filled,
            corner_radius,
        } = &self.items[idx]
        {
            self.shape_kind = *kind;
            self.color = *color;
            self.thickness = *thickness;
            self.line_style = *line_style;
            self.shape_filled = *filled;
            self.shape_corner_radius = (corner_radius * 0.5).round().clamp(0.0, 100.0) as u32;
            return Some(*rect);
        }
        None
    }

    /// 返回当前活动箭头的起点、终点与可选二次贝塞尔曲线控制点（供画布拖拽端点/拉弯/平移）。
    pub fn active_arrow(&self) -> Option<(PhysicalPoint, PhysicalPoint, Option<PhysicalPoint>)> {
        if self.active_tool != Some(ToolKind::Arrow) || self.draft.is_some() {
            return None;
        }
        match self.last_drawn_index.and_then(|i| self.items.get(i)) {
            Some(Annotation::Arrow {
                start,
                end,
                control,
                ..
            }) => Some((*start, *end, *control)),
            _ => None,
        }
    }

    /// 判断点是否命中指定箭头图元（箭身或箭头端翼附近均可可靠命中）。
    fn arrow_hit_for_select(
        start: PhysicalPoint,
        end: PhysicalPoint,
        control: Option<PhysicalPoint>,
        thickness: f32,
        pt: PhysicalPoint,
    ) -> bool {
        let tol = (thickness * 0.65 + 10.0).max(14.0);
        if dist_to_quad_bezier(pt, start, control, end) <= tol {
            return true;
        }
        let head_r = (thickness * 2.2).clamp(14.0, 36.0);
        let d_end = ((pt.x - end.x) as f32).hypot((pt.y - end.y) as f32);
        let d_start = ((pt.x - start.x) as f32).hypot((pt.y - start.y) as f32);
        d_end <= head_r || d_start <= head_r
    }

    /// 判断点是否命中画布上任意已有箭头（供箭头模式下悬浮指针反馈）。
    pub fn has_arrow_at(&self, pt: PhysicalPoint) -> bool {
        self.items.iter().any(|item| match item {
            Annotation::Arrow {
                start,
                end,
                control,
                thickness,
                ..
            } => Self::arrow_hit_for_select(*start, *end, *control, *thickness, pt),
            _ => false,
        })
    }

    /// 点击画布上任意已有箭头时将其重新选中，并同步样式条参数（箭头样式、颜色、粗细）。
    pub fn select_arrow_at(
        &mut self,
        pt: PhysicalPoint,
    ) -> Option<(PhysicalPoint, PhysicalPoint, Option<PhysicalPoint>)> {
        let idx = self.items.iter().rposition(|item| match item {
            Annotation::Arrow {
                start,
                end,
                control,
                thickness,
                ..
            } => Self::arrow_hit_for_select(*start, *end, *control, *thickness, pt),
            _ => false,
        })?;
        self.last_drawn_index = Some(idx);
        if let Annotation::Arrow {
            start,
            end,
            control,
            color,
            thickness,
            style,
        } = &self.items[idx]
        {
            self.color = *color;
            self.thickness = *thickness;
            self.arrow_style = *style;
            return Some((*start, *end, *control));
        }
        None
    }

    /// 更新当前活动箭头的起点、终点与可选曲线控制点。
    pub fn update_active_arrow(
        &mut self,
        next_start: PhysicalPoint,
        next_end: PhysicalPoint,
        next_control: Option<PhysicalPoint>,
    ) {
        if let Some(Annotation::Arrow {
            start,
            end,
            control,
            ..
        }) = self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *start = next_start;
            *end = next_end;
            *control = next_control;
        }
    }

    /// 返回当前活动矩形马赛克区域（用于绘制虚线框线与 8 点缩放控点）。
    pub fn active_mosaic_rect(&self) -> Option<PhysicalRect> {
        if self.active_tool != Some(ToolKind::Mosaic)
            || self.mosaic_mode != StrokeMode::Rect
            || self.draft.is_some()
        {
            return None;
        }
        match self.last_drawn_index.and_then(|i| self.items.get(i)) {
            Some(Annotation::Mosaic {
                mode: StrokeMode::Rect,
                rect,
                ..
            }) => Some(*rect),
            _ => None,
        }
    }

    /// 判断点是否命中画布上任意已有框选马赛克（供马赛克模式下悬浮指针反馈）。
    pub fn has_mosaic_rect_at(&self, pt: PhysicalPoint) -> bool {
        self.items.iter().any(|item| match item {
            Annotation::Mosaic {
                mode: StrokeMode::Rect,
                rect,
                ..
            } => rect.contains(pt),
            _ => false,
        })
    }

    /// 点击已有框选马赛克区域时将其重新选中并同步样式条参数，便于二次移动或缩放打码区。
    pub fn select_mosaic_rect_at(&mut self, pt: PhysicalPoint) -> Option<PhysicalRect> {
        let idx = self.items.iter().rposition(|item| match item {
            Annotation::Mosaic {
                mode: StrokeMode::Rect,
                rect,
                ..
            } => rect.contains(pt),
            _ => false,
        })?;
        self.last_drawn_index = Some(idx);
        if let Annotation::Mosaic {
            rect,
            effect,
            strength,
            ..
        } = &self.items[idx]
        {
            self.mosaic_effect = *effect;
            self.mosaic_strength = *strength;
            return Some(*rect);
        }
        None
    }

    /// 更新当前活动框选马赛克的矩形范围（平移时同步移动局部擦除挖空区域）。
    pub fn update_active_mosaic_rect(&mut self, next_rect: PhysicalRect) {
        if let Some(Annotation::Mosaic {
            mode: StrokeMode::Rect,
            rect,
            cutouts,
            ..
        }) = self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            if next_rect.width == rect.width && next_rect.height == rect.height {
                let dx = next_rect.x - rect.x;
                let dy = next_rect.y - rect.y;
                if dx != 0 || dy != 0 {
                    for c in cutouts.iter_mut() {
                        c.translate(dx, dy);
                    }
                }
            }
            *rect = next_rect;
        }
    }

    pub fn set_line_style(&mut self, style: LineStyle) {
        self.line_style = style;
        if let Some(d) = self.polyline_draft.as_mut() {
            d.line_style = style;
        }
        if let Some(
            Annotation::Shape { line_style, .. }
            | Annotation::Pen { line_style, .. }
            | Annotation::Polyline { line_style, .. },
        ) = self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *line_style = style;
        }
    }

    pub fn set_arrow_style(&mut self, style: ArrowStyle) {
        self.arrow_style = style;
        if let Some(Annotation::Arrow { style: s, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *s = style;
        }
    }

    pub fn set_step_format(&mut self, fmt: StepFormat) {
        self.step_format = fmt;
        if let Some(Annotation::Step { format, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *format = fmt;
        }
    }

    pub fn adjust_next_step(&mut self, delta: i32) {
        self.next_step = (self.next_step as i32 + delta).clamp(1, 99) as u32;
    }

    pub fn set_mosaic_effect(&mut self, effect: MosaicEffect) {
        self.mosaic_effect = effect;
        if let Some(Annotation::Mosaic { effect: e, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *e = effect;
        }
    }

    pub fn set_mosaic_strength(&mut self, value: u32) {
        let next = value.clamp(4, 48);
        self.mosaic_strength = next;
        if let Some(Annotation::Mosaic { strength, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *strength = next;
        }
    }

    /// 返回当前正在编辑或正在框选创建的文本框外框矩形（供绘制虚线边框与左右宽度缩放控点）。
    pub fn active_text_box(&self) -> Option<PhysicalRect> {
        if self.active_tool != Some(ToolKind::Text) {
            return None;
        }
        if let Some(draft_rc) = self.text_draft_rect {
            return Some(draft_rc);
        }
        self.editing_text.as_ref().map(TextEdit::box_rect)
    }

    /// 返回当前正在编辑中的文本框外框矩形（不含新建框选预览态）。
    pub fn editing_text_box(&self) -> Option<PhysicalRect> {
        if self.active_tool != Some(ToolKind::Text) {
            return None;
        }
        self.editing_text.as_ref().map(TextEdit::box_rect)
    }

    fn find_text_at(&self, pt: PhysicalPoint, skip_idx: Option<usize>) -> Option<usize> {
        const PAD: i32 = 4;
        self.items.iter().enumerate().rposition(|(idx, item)| {
            if Some(idx) == skip_idx {
                return false;
            }
            match item {
                Annotation::Text {
                    pos,
                    max_width,
                    fixed_width,
                    text,
                    font_size,
                    bold,
                    italic,
                    ..
                } => {
                    let r = compute_text_box_rect(
                        *pos,
                        *max_width,
                        *fixed_width,
                        text,
                        *font_size,
                        *bold,
                        *italic,
                        false,
                    );
                    pt.x >= r.x - PAD
                        && pt.x <= r.right() + PAD
                        && pt.y >= r.y - PAD
                        && pt.y <= r.bottom() + PAD
                }
                _ => false,
            }
        })
    }

    /// 判断点是否命中画布上任意已有未编辑文字标注（仅匹配 Text，供文本模式下悬浮指针反馈）。
    pub fn has_text_at(&self, pt: PhysicalPoint) -> bool {
        let editing_idx = self.editing_text.as_ref().and_then(|e| e.editing_index);
        self.find_text_at(pt, editing_idx).is_some()
    }

    /// 在文本模式下点击画布上任意已有文字标注时将其重新打开进入二次编辑态，并同步样式条参数。
    /// 严格只匹配 `Annotation::Text`，不会选中矩形/箭头/折线等其他图元。
    pub fn select_text_at(&mut self, pt: PhysicalPoint) -> Option<PhysicalRect> {
        let current_idx = self.editing_text.as_ref().and_then(|e| e.editing_index);
        self.find_text_at(pt, current_idx)?;
        self.commit_text();
        let idx = self.find_text_at(pt, None)?;
        let Annotation::Text {
            pos,
            max_width,
            fixed_width,
            text,
            color,
            font_size,
            bold,
            italic,
            outline,
        } = self.items[idx].clone()
        else {
            return None;
        };
        self.color = color;
        self.text_size = font_size;
        self.text_bold = bold;
        self.text_italic = italic;
        self.text_outline = outline;
        let edit = TextEdit {
            pos,
            max_width,
            fixed_width,
            text,
            color,
            font_size,
            bold,
            italic,
            outline,
            editing_index: Some(idx),
        };
        let rect = edit.box_rect();
        self.editing_text = Some(edit);
        self.last_drawn_index = None;
        Some(rect)
    }

    /// 拖动当前编辑中的文本框位置（自动限制在选区范围内并同步调整最大换行宽度）。
    pub fn move_editing_text(&mut self, next_pos: PhysicalPoint, clamp_bounds: PhysicalRect) {
        let Some(edit) = self.editing_text.as_mut() else {
            return;
        };
        let cur_rect = edit.box_rect();
        let max_x = (clamp_bounds.right() - cur_rect.width.min(clamp_bounds.width) as i32)
            .max(clamp_bounds.x);
        let max_y = (clamp_bounds.bottom() - cur_rect.height.min(clamp_bounds.height) as i32)
            .max(clamp_bounds.y);
        let nx = next_pos.x.clamp(clamp_bounds.x, max_x);
        let ny = next_pos.y.clamp(clamp_bounds.y, max_y);
        edit.pos = PhysicalPoint::new(nx, ny);
        let avail_w = (clamp_bounds.right() - nx).max(TEXT_BOX_MIN_WIDTH as i32) as u32;
        if edit.fixed_width {
            edit.max_width = edit.max_width.clamp(TEXT_BOX_MIN_WIDTH, avail_w);
        } else {
            edit.max_width = avail_w;
        }
    }

    /// 拖拽文本框左右控点调节自动换行宽度（同时锁定为固定宽度模式）。
    pub fn resize_editing_text_width(&mut self, next_x: i32, next_width: u32) {
        let Some(edit) = self.editing_text.as_mut() else {
            return;
        };
        edit.pos.x = next_x;
        edit.max_width = next_width.max(TEXT_BOX_MIN_WIDTH);
        edit.fixed_width = true;
    }

    /// 返回当前活动序号标注 `(center, size)`（供序号模式悬浮与二次移动）。
    pub fn active_step(&self) -> Option<(PhysicalPoint, u32)> {
        if self.active_tool != Some(ToolKind::Step) || self.draft.is_some() {
            return None;
        }
        match self.last_drawn_index.and_then(|i| self.items.get(i)) {
            Some(Annotation::Step { center, size, .. }) => Some((*center, *size)),
            _ => None,
        }
    }

    /// 判断点是否命中画布上任意已有序号标注（供序号模式下悬浮指针反馈）。
    pub fn has_step_at(&self, pt: PhysicalPoint) -> bool {
        self.items.iter().any(|item| match item {
            Annotation::Step { center, size, .. } => {
                let r = (*size as f32 * 0.5 + 4.0).max(12.0);
                let dx = (pt.x - center.x) as f32;
                let dy = (pt.y - center.y) as f32;
                dx * dx + dy * dy <= r * r
            }
            _ => false,
        })
    }

    /// 在序号模式下点击已有序号标注时重新选中并同步样式条参数，便于拖拽二次微调位置。
    pub fn select_step_at(&mut self, pt: PhysicalPoint) -> Option<PhysicalPoint> {
        let idx = self.items.iter().rposition(|item| match item {
            Annotation::Step { center, size, .. } => {
                let r = (*size as f32 * 0.5 + 4.0).max(12.0);
                let dx = (pt.x - center.x) as f32;
                let dy = (pt.y - center.y) as f32;
                dx * dx + dy * dy <= r * r
            }
            _ => false,
        })?;
        self.last_drawn_index = Some(idx);
        if let Annotation::Step {
            center,
            format,
            color,
            size,
            ..
        } = &self.items[idx]
        {
            self.step_format = *format;
            self.color = *color;
            self.step_size = *size;
            return Some(*center);
        }
        None
    }

    /// 更新当前活动序号标注的中心位置。
    pub fn update_active_step_center(&mut self, next_center: PhysicalPoint) {
        if let Some(Annotation::Step { center, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *center = next_center;
        }
    }

    pub fn toggle_text_bold(&mut self) {
        self.text_bold = !self.text_bold;
        self.sync_active_text();
    }

    pub fn toggle_text_italic(&mut self) {
        self.text_italic = !self.text_italic;
        self.sync_active_text();
    }

    pub fn toggle_text_outline(&mut self) {
        self.text_outline = !self.text_outline;
        self.sync_active_text();
    }

    /// 将当前样式条的加粗/斜体/描边/字号/颜色同步应用到整个活动文本框的所有内容（不偏移文本框左上角位置）。
    fn sync_active_text(&mut self) {
        if let Some(edit) = self.editing_text.as_mut() {
            edit.bold = self.text_bold;
            edit.italic = self.text_italic;
            edit.outline = self.text_outline;
            edit.font_size = self.text_size;
            edit.color = self.color;
        } else if let Some(Annotation::Text {
            bold,
            italic,
            outline,
            font_size,
            color,
            ..
        }) = self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *bold = self.text_bold;
            *italic = self.text_italic;
            *outline = self.text_outline;
            *font_size = self.text_size;
            *color = self.color;
        }
    }

    pub fn set_thickness_value(&mut self, value: f32) {
        match self.active_tool {
            Some(ToolKind::Text) => {
                self.text_size = (value.round() as u32).clamp(12, 80);
                self.sync_active_text();
            }
            Some(ToolKind::Watermark) => {
                self.watermark_size = (value.round() as u32).clamp(12, 64);
                self.ensure_watermark();
                self.sync_active_watermark();
            }
            Some(ToolKind::Step) => {
                let next = (value.round() as u32).clamp(18, 90);
                self.step_size = next;
                if let Some(Annotation::Step { size, .. }) =
                    self.last_drawn_index.and_then(|i| self.items.get_mut(i))
                {
                    *size = next;
                }
            }
            Some(ToolKind::Mosaic) => {
                let next = (value.round() as u32).clamp(6, 100);
                self.mosaic_brush_size = next;
                if let Some(Annotation::Mosaic { brush_radius, .. }) =
                    self.last_drawn_index.and_then(|i| self.items.get_mut(i))
                {
                    *brush_radius = next as f32 * 0.5;
                }
            }
            Some(ToolKind::Eraser) => {
                self.eraser_size = (value.round() as u32).clamp(6, 100);
            }
            Some(ToolKind::Shape | ToolKind::Pen | ToolKind::Arrow | ToolKind::Polyline) => {
                let next = value.round().clamp(1.0, 100.0);
                self.thickness = next;
                self.sync_last_thickness(next);
            }
            None => {}
        }
    }

    pub fn set_color(&mut self, color: Rgba) {
        if self.active_tool == Some(ToolKind::Watermark) {
            self.watermark_color = color;
            self.ensure_watermark();
            self.sync_active_watermark();
            return;
        }
        self.color = color;
        if let Some(d) = self.polyline_draft.as_mut() {
            d.color = color;
        }
        if self.editing_text.is_some() {
            self.sync_active_text();
            return;
        }
        if let Some(item) = self.last_drawn_index.and_then(|i| self.items.get_mut(i)) {
            match item {
                Annotation::Shape { color: c, .. }
                | Annotation::Arrow { color: c, .. }
                | Annotation::Polyline { color: c, .. }
                | Annotation::Pen { color: c, .. }
                | Annotation::Text { color: c, .. }
                | Annotation::Step { color: c, .. } => *c = color,
                Annotation::Mosaic { .. } | Annotation::Watermark { .. } => {}
            }
        }
    }

    pub fn adjust_thickness(&mut self, delta: i32) -> bool {
        match self.active_tool {
            Some(ToolKind::Text) => {
                let next = (self.text_size as i32 + delta * 2).clamp(12, 80) as u32;
                let changed = next != self.text_size;
                self.text_size = next;
                if changed {
                    self.sync_active_text();
                }
                changed
            }
            Some(ToolKind::Watermark) => {
                let next = (self.watermark_size as i32 + delta * 2).clamp(12, 64) as u32;
                let changed = next != self.watermark_size;
                self.watermark_size = next;
                if changed {
                    self.ensure_watermark();
                    self.sync_active_watermark();
                }
                changed
            }
            Some(ToolKind::Step) => {
                let next = (self.step_size as i32 + delta * 2).clamp(18, 90) as u32;
                let changed = next != self.step_size;
                self.step_size = next;
                if changed {
                    if let Some(Annotation::Step { size, .. }) =
                        self.last_drawn_index.and_then(|i| self.items.get_mut(i))
                    {
                        *size = next;
                    }
                }
                changed
            }
            Some(ToolKind::Mosaic) => {
                let next = (self.mosaic_strength as i32 + delta * 2).clamp(4, 48) as u32;
                let changed = next != self.mosaic_strength;
                self.set_mosaic_strength(next);
                changed
            }
            Some(ToolKind::Eraser) => {
                let step = if self.eraser_size < 12 {
                    1
                } else if self.eraser_size < 30 {
                    2
                } else {
                    4
                };
                let next = (self.eraser_size as i32 + delta * step).clamp(6, 100) as u32;
                let changed = next != self.eraser_size;
                self.eraser_size = next;
                changed
            }
            Some(ToolKind::Shape | ToolKind::Pen | ToolKind::Arrow | ToolKind::Polyline) => {
                let step = if self.thickness < 12.0 {
                    1.0
                } else if self.thickness < 30.0 {
                    2.0
                } else {
                    4.0
                };
                let next = (self.thickness + delta as f32 * step)
                    .round()
                    .clamp(1.0, 100.0);
                let changed = (next - self.thickness).abs() > f32::EPSILON;
                self.thickness = next;
                if changed {
                    self.sync_last_thickness(next);
                }
                changed
            }
            None => false,
        }
    }

    fn sync_last_thickness(&mut self, next: f32) {
        if let Some(d) = self.polyline_draft.as_mut() {
            d.thickness = next;
        }
        if let Some(
            Annotation::Shape { thickness, .. }
            | Annotation::Arrow { thickness, .. }
            | Annotation::Polyline { thickness, .. }
            | Annotation::Pen { thickness, .. },
        ) = self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *thickness = next;
        }
    }

    pub fn toggle_tool(&mut self, tool: ToolKind) {
        self.commit_text();
        self.commit_polyline();
        self.commit_eraser_stroke();
        self.draft = None;
        self.text_draft_rect = None;
        self.eraser_rect = None;
        self.last_drawn_index = None;
        if self.active_tool == Some(tool) {
            self.active_tool = None;
        } else {
            self.active_tool = Some(tool);
            if tool == ToolKind::Watermark {
                self.ensure_watermark();
            }
        }
    }

    /// 显式切换并激活指定标注工具（不会在已激活时关闭，供工具栏下拉菜单使用）。
    pub fn select_tool(&mut self, tool: ToolKind) {
        if self.active_tool == Some(tool) {
            if tool == ToolKind::Watermark {
                self.ensure_watermark();
            }
            return;
        }
        self.commit_text();
        self.commit_polyline();
        self.commit_eraser_stroke();
        self.draft = None;
        self.text_draft_rect = None;
        self.eraser_rect = None;
        self.last_drawn_index = None;
        self.active_tool = Some(tool);
        if tool == ToolKind::Watermark {
            self.ensure_watermark();
        }
    }
}

/// 判断点击是否命中已有图形以触发二次选中编辑：
/// 实心图形与紧凑图形命中内部即可选中，大型空心框仅命中边框附近（保留在其内部嵌套画新图形的能力）。
fn shape_hit_for_select(
    kind: ShapeKind,
    rect: PhysicalRect,
    thickness: f32,
    filled: bool,
    pt: PhysicalPoint,
) -> bool {
    let tol = (thickness * 0.5 + 10.0).max(12.0);
    let pad = tol.ceil() as i32;
    if pt.x < rect.x - pad
        || pt.x > rect.right() + pad
        || pt.y < rect.y - pad
        || pt.y > rect.bottom() + pad
    {
        return false;
    }
    let compact = rect.width <= 120 && rect.height <= 120;
    match kind {
        ShapeKind::Rect => {
            if filled || compact {
                return rect.contains(pt);
            }
            let tl = PhysicalPoint::new(rect.x, rect.y);
            let tr = PhysicalPoint::new(rect.right(), rect.y);
            let br = PhysicalPoint::new(rect.right(), rect.bottom());
            let bl = PhysicalPoint::new(rect.x, rect.bottom());
            dist_to_segment(pt, tl, tr) <= tol
                || dist_to_segment(pt, tr, br) <= tol
                || dist_to_segment(pt, br, bl) <= tol
                || dist_to_segment(pt, bl, tl) <= tol
        }
        ShapeKind::Ellipse => {
            let rx = (rect.width as f32 * 0.5).max(1.0);
            let ry = (rect.height as f32 * 0.5).max(1.0);
            let cx = rect.x as f32 + rx;
            let cy = rect.y as f32 + ry;
            let nx = (pt.x as f32 - cx) / rx;
            let ny = (pt.y as f32 - cy) / ry;
            let norm = nx.hypot(ny);
            if filled || compact {
                return norm <= 1.05;
            }
            if norm < 1e-4 {
                return false;
            }
            let gx = nx / rx;
            let gy = ny / ry;
            let dist = ((norm - 1.0) / gx.hypot(gy)).abs();
            dist <= tol
        }
    }
}
