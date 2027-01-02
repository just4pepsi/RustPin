//! 标注选中、水印、折线与图形编辑辅助。

mod tools;

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use super::draw::{dist_to_segment, snap_45_degrees};
use super::types::{Annotation, PolylineDraft, ShapeKind, ToolKind};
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

    /// 移除画布上所有水印标注并保留撤销历史（支持 `Ctrl+Z` 恢复）。
    pub fn remove_watermark(&mut self) -> bool {
        self.editing_watermark = false;
        let has_wm = self
            .items
            .iter()
            .any(|item| matches!(item, Annotation::Watermark { .. }));
        if !has_wm {
            return false;
        }
        self.history_undo.push(super::types::UndoOp::ReplaceItems {
            items: self.items.clone(),
            next_step: self.next_step,
        });
        self.history_redo.clear();
        self.redo_stack.clear();
        self.items
            .retain(|item| !matches!(item, Annotation::Watermark { .. }));
        self.last_drawn_index = None;
        true
    }

    pub fn active_display_color(&self) -> Rgba {
        match self.active_tool {
            Some(ToolKind::Watermark) => self.watermark_color,
            Some(ToolKind::Highlighter) => self.highlighter_color,
            _ => self.color,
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

    /// 查找光标命中的最上层已有折线/直线索引（供悬浮高亮与点击选中复用同一套判定）。
    pub fn find_polyline_at(&self, pt: PhysicalPoint) -> Option<usize> {
        self.items.iter().rposition(|item| match item {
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

    /// 判断点是否命中画布上任意已有折线/直线（供悬浮指针反馈）。
    pub fn has_polyline_at(&self, pt: PhysicalPoint) -> bool {
        self.find_polyline_at(pt).is_some()
    }

    /// 返回当前已选中的折线/直线图元索引。
    pub fn active_polyline_index(&self) -> Option<usize> {
        if self.active_tool != Some(ToolKind::Polyline) || self.polyline_draft.is_some() {
            return None;
        }
        let idx = self.last_drawn_index?;
        matches!(self.items.get(idx), Some(Annotation::Polyline { points, .. }) if points.len() >= 2)
            .then_some(idx)
    }

    /// 点击画布上任意已有折线/直线时将其重新选中，并同步样式条颜色、粗细与线型。
    pub fn select_polyline_at(&mut self, pt: PhysicalPoint) -> bool {
        let Some(idx) = self.find_polyline_at(pt) else {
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
            Some(ToolKind::Highlighter) => self.highlighter_thickness,
            _ => self.thickness.round() as u32,
        }
    }

    pub fn set_shape_kind(&mut self, kind: ShapeKind) {
        self.shape_kind = kind;
        if let Some(Annotation::Shape { kind: k, .. } | Annotation::Spotlight { kind: k, .. }) =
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

    /// 设置聚光灯外部压暗遮罩不透明度（`10..=95`，同步更新所有现有聚光灯以保持统一暗度）。
    pub fn set_spotlight_opacity(&mut self, value: u32) {
        let next = value.clamp(10, 95) as u8;
        self.spotlight_opacity = next;
        for item in &mut self.items {
            if let Annotation::Spotlight { opacity, .. } = item {
                *opacity = next;
            }
        }
    }

    /// 切换聚光灯可选描边开关。
    pub fn toggle_spotlight_outlined(&mut self) {
        self.spotlight_outlined = !self.spotlight_outlined;
        if let Some(Annotation::Spotlight { outlined, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *outlined = self.spotlight_outlined;
        }
    }

    /// 切换荧光笔绘制模式（矩形高亮块 / 自由画笔）。
    pub fn set_highlighter_mode(&mut self, mode: super::StrokeMode) {
        self.highlighter_mode = mode;
    }

    /// 切换荧光笔混合模式（正片叠底 / 常规半透明）。
    pub fn set_highlighter_blend(&mut self, blend: super::BlendMode) {
        self.highlighter_blend = blend;
        if let Some(Annotation::Highlighter { blend: b, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *b = blend;
        }
    }

    /// 设置图形圆角档位（0-100 档，对应矩形实际渲染的 0-200px 物理像素圆角）。
    pub fn set_corner_radius(&mut self, value: u32) {
        let next = value.min(100);
        self.shape_corner_radius = next;
        if let Some(
            Annotation::Shape { corner_radius, .. } | Annotation::Spotlight { corner_radius, .. },
        ) = self.last_drawn_index.and_then(|i| self.items.get_mut(i))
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

    /// 返回当前工具为图形/聚光灯且刚刚绘制的活动图形（用于叠加 8 点缩放控点与画布内圆角拖拽控点）。
    pub fn active_shape(&self) -> Option<(ShapeKind, PhysicalRect, f32)> {
        if !matches!(
            self.active_tool,
            Some(ToolKind::Shape | ToolKind::Spotlight)
        ) || self.draft.is_some()
        {
            return None;
        }
        match self.last_drawn_index.and_then(|i| self.items.get(i)) {
            Some(
                Annotation::Shape {
                    kind,
                    rect,
                    corner_radius,
                    ..
                }
                | Annotation::Spotlight {
                    kind,
                    rect,
                    corner_radius,
                    ..
                },
            ) => Some((*kind, *rect, *corner_radius)),
            _ => None,
        }
    }

    /// 更新当前活动图形/聚光灯的外接矩形（供画布拖拽移动或 8 点控点缩放）。
    pub fn update_active_shape_rect(&mut self, next_rect: PhysicalRect) {
        if let Some(Annotation::Shape { rect, .. } | Annotation::Spotlight { rect, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *rect = next_rect;
        }
    }

    /// 查找光标命中的最上层已有图形/聚光灯索引（供悬浮轮廓提示与点击选中复用同一套判定）。
    pub fn find_shape_at(&self, pt: PhysicalPoint) -> Option<usize> {
        let is_spotlight_mode = self.active_tool == Some(ToolKind::Spotlight);
        self.items.iter().rposition(|item| match item {
            Annotation::Shape {
                kind,
                rect,
                thickness,
                filled,
                ..
            } if !is_spotlight_mode => shape_hit_for_select(*kind, *rect, *thickness, *filled, pt),
            Annotation::Spotlight {
                kind,
                rect,
                thickness,
                ..
            } if is_spotlight_mode => shape_hit_for_select(*kind, *rect, *thickness, true, pt),
            _ => false,
        })
    }

    /// 判断点是否命中画布上任意已有图形/聚光灯（供悬浮指针反馈）。
    pub fn has_shape_at(&self, pt: PhysicalPoint) -> bool {
        self.find_shape_at(pt).is_some()
    }

    /// 返回当前已选中的图形/聚光灯图元索引。
    pub fn active_shape_index(&self) -> Option<usize> {
        if !matches!(
            self.active_tool,
            Some(ToolKind::Shape | ToolKind::Spotlight)
        ) || self.draft.is_some()
        {
            return None;
        }
        let idx = self.last_drawn_index?;
        matches!(
            self.items.get(idx),
            Some(Annotation::Shape { .. } | Annotation::Spotlight { .. })
        )
        .then_some(idx)
    }

    /// 点击画布上任意已有形状或聚光灯将其重新选中并同步样式。
    pub fn select_shape_at(&mut self, pt: PhysicalPoint) -> Option<PhysicalRect> {
        let idx = self.find_shape_at(pt)?;
        self.last_drawn_index = Some(idx);
        match &self.items[idx] {
            Annotation::Shape {
                kind,
                rect,
                color,
                thickness,
                line_style,
                filled,
                corner_radius,
            } => {
                self.shape_kind = *kind;
                self.color = *color;
                self.thickness = *thickness;
                self.line_style = *line_style;
                self.shape_filled = *filled;
                self.shape_corner_radius = (corner_radius * 0.5).round().clamp(0.0, 100.0) as u32;
                Some(*rect)
            }
            Annotation::Spotlight {
                kind,
                rect,
                opacity,
                outlined,
                thickness,
                color,
                corner_radius,
            } => {
                self.shape_kind = *kind;
                self.spotlight_opacity = *opacity;
                self.spotlight_outlined = *outlined;
                self.thickness = *thickness;
                self.color = *color;
                self.shape_corner_radius = (corner_radius * 0.5).round().clamp(0.0, 100.0) as u32;
                Some(*rect)
            }
            _ => None,
        }
    }
}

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
