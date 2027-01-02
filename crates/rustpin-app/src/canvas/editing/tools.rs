//! 箭头、马赛克、文字、序号编辑与画笔样式/工具切换。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use super::super::types::{
    compute_text_box_rect, Annotation, ArrowStyle, LineStyle, MosaicEffect, StepFormat, StrokeMode,
    TextEdit, ToolKind, TEXT_BOX_MIN_WIDTH,
};
use super::super::{dist_to_quad_bezier, AnnotationCanvas};

impl AnnotationCanvas {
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

    /// 查找光标命中的最上层已有箭头索引（供悬浮高亮与点击选中复用同一套判定）。
    pub fn find_arrow_at(&self, pt: PhysicalPoint) -> Option<usize> {
        self.items.iter().rposition(|item| match item {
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

    /// 判断点是否命中画布上任意已有箭头（供箭头模式下悬浮指针反馈）。
    pub fn has_arrow_at(&self, pt: PhysicalPoint) -> bool {
        self.find_arrow_at(pt).is_some()
    }

    /// 返回当前已选中的箭头图元索引。
    pub fn active_arrow_index(&self) -> Option<usize> {
        if self.active_tool != Some(ToolKind::Arrow) || self.draft.is_some() {
            return None;
        }
        let idx = self.last_drawn_index?;
        matches!(self.items.get(idx), Some(Annotation::Arrow { .. })).then_some(idx)
    }

    /// 点击画布上任意已有箭头时将其重新选中，并同步样式条参数（箭头样式、颜色、粗细）。
    pub fn select_arrow_at(
        &mut self,
        pt: PhysicalPoint,
    ) -> Option<(PhysicalPoint, PhysicalPoint, Option<PhysicalPoint>)> {
        let idx = self.find_arrow_at(pt)?;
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
                    font_family,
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
                        font_family,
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
            font_family,
            bold,
            italic,
            outline,
        } = self.items[idx].clone()
        else {
            return None;
        };
        self.color = color;
        self.text_size = font_size;
        self.text_font = font_family.clone();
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
            font_family,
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

    pub fn set_text_font(&mut self, family: String) {
        self.text_font = family;
        self.sync_active_text();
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

    /// 将当前样式条的字体/加粗/斜体/描边/字号/颜色同步应用到整个活动文本框的所有内容（不偏移文本框左上角位置）。
    fn sync_active_text(&mut self) {
        if let Some(edit) = self.editing_text.as_mut() {
            edit.font_family = self.text_font.clone();
            edit.bold = self.text_bold;
            edit.italic = self.text_italic;
            edit.outline = self.text_outline;
            edit.font_size = self.text_size;
            edit.color = self.color;
        } else if let Some(Annotation::Text {
            font_family,
            bold,
            italic,
            outline,
            font_size,
            color,
            ..
        }) = self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *font_family = self.text_font.clone();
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
            Some(ToolKind::Highlighter) => {
                let next = (value.round() as u32).clamp(4, 100);
                self.highlighter_thickness = next;
                if let Some(Annotation::Highlighter { thickness, .. }) =
                    self.last_drawn_index.and_then(|i| self.items.get_mut(i))
                {
                    *thickness = next as f32;
                }
            }
            Some(
                ToolKind::Shape
                | ToolKind::Spotlight
                | ToolKind::Pen
                | ToolKind::Arrow
                | ToolKind::Polyline,
            ) => {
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
        if self.active_tool == Some(ToolKind::Highlighter) {
            self.highlighter_color = color;
            if let Some(Annotation::Highlighter { color: c, .. }) =
                self.last_drawn_index.and_then(|i| self.items.get_mut(i))
            {
                *c = color;
            }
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
                | Annotation::Spotlight { color: c, .. }
                | Annotation::Arrow { color: c, .. }
                | Annotation::Polyline { color: c, .. }
                | Annotation::Pen { color: c, .. }
                | Annotation::Highlighter { color: c, .. }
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
            Some(ToolKind::Highlighter) => {
                let step = if self.highlighter_thickness < 12 {
                    1
                } else if self.highlighter_thickness < 30 {
                    2
                } else {
                    4
                };
                let next = (self.highlighter_thickness as i32 + delta * step).clamp(4, 100) as u32;
                let changed = next != self.highlighter_thickness;
                self.highlighter_thickness = next;
                if changed {
                    if let Some(Annotation::Highlighter { thickness, .. }) =
                        self.last_drawn_index.and_then(|i| self.items.get_mut(i))
                    {
                        *thickness = next as f32;
                    }
                }
                changed
            }
            Some(
                ToolKind::Shape
                | ToolKind::Spotlight
                | ToolKind::Pen
                | ToolKind::Arrow
                | ToolKind::Polyline,
            ) => {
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
            | Annotation::Spotlight { thickness, .. }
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
