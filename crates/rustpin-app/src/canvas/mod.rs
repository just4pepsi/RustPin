//! 矢量标注画布状态机模块。
//!
//! 职责划分：
//! - mod.rs：[AnnotationCanvas] 核心状态、撤销/重做栈、自由绘制/擦除、文本输入与渲染指纹；
//! - [`types`]：标注图元、工具与样式枚举定义（统一重导出）；
//! - editing：选中、移动、缩放、圆角、样式同步与工具切换；
//! - [draw]：全平台软件光栅化绘制；
//! - d2d：Windows Direct2D 加速快路径，非 Windows 自动回退至 [draw]。

#[cfg(target_os = "windows")]
mod d2d;
mod draw;
mod editing;
mod types;

#[cfg(target_os = "windows")]
pub use d2d::release_d2d_cache;
#[cfg(not(target_os = "windows"))]
pub fn release_d2d_cache() {}
pub use draw::{
    dist_to_quad_bezier, quad_bezier_midpoint, quad_control_from_midpoint, snap_45_degrees,
};
pub use types::*;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect, Rgba};

use self::draw::{
    draw_annotation, draw_mosaic_transparent_preview, draw_styled_segment, draw_text_label,
};
pub struct AnnotationCanvas {
    pub items: Vec<Annotation>,
    pub redo_stack: Vec<Annotation>,
    pub active_tool: Option<ToolKind>,
    pub draft: Option<Annotation>,
    pub polyline_draft: Option<PolylineDraft>,
    pub editing_text: Option<TextEdit>,
    /// 文字工具按住拖拽新建自定义宽度文本框时的实时虚线预览矩形。
    pub text_draft_rect: Option<PhysicalRect>,
    pub editing_watermark: bool,
    pub eraser_rect: Option<PhysicalRect>,
    pub palette: [Rgba; 6],
    pub color: Rgba,
    pub thickness: f32,
    pub shape_kind: ShapeKind,
    pub shape_filled: bool,
    pub shape_corner_radius: u32,
    pub line_style: LineStyle,
    pub arrow_style: ArrowStyle,
    pub text_size: u32,
    pub text_bold: bool,
    pub text_italic: bool,
    pub text_outline: bool,
    pub watermark_text: String,
    pub watermark_color: Rgba,
    pub watermark_size: u32,
    pub watermark_opacity: u8,
    pub watermark_angle: i32,
    pub watermark_spacing: u32,
    pub step_format: StepFormat,
    pub step_size: u32,
    pub next_step: u32,
    pub mosaic_mode: StrokeMode,
    pub mosaic_effect: MosaicEffect,
    pub mosaic_strength: u32,
    pub mosaic_brush_size: u32,
    pub eraser_mode: StrokeMode,
    pub eraser_size: u32,
    last_drawn_index: Option<usize>,
    history_undo: Vec<UndoOp>,
    history_redo: Vec<UndoOp>,
    eraser_stroke: Option<EraserStroke>,
}

impl Default for AnnotationCanvas {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            redo_stack: Vec::new(),
            active_tool: None,
            draft: None,
            polyline_draft: None,
            editing_text: None,
            text_draft_rect: None,
            editing_watermark: false,
            eraser_rect: None,
            palette: COLOR_PALETTE,
            color: DEFAULT_COLOR,
            thickness: 6.0,
            shape_kind: ShapeKind::Rect,
            shape_filled: false,
            shape_corner_radius: 0,
            line_style: LineStyle::Solid,
            arrow_style: ArrowStyle::OpenSingle,
            text_size: 50,
            text_bold: true,
            text_italic: false,
            text_outline: true,
            watermark_text: "仅供内部使用".into(),
            watermark_color: DEFAULT_WATERMARK_COLOR,
            watermark_size: 24,
            watermark_opacity: 28,
            watermark_angle: -30,
            watermark_spacing: 90,
            step_format: StepFormat::Arabic,
            step_size: 36,
            next_step: 1,
            mosaic_mode: StrokeMode::Rect,
            mosaic_effect: MosaicEffect::Pixelate,
            mosaic_strength: 14,
            mosaic_brush_size: 24,
            eraser_mode: StrokeMode::Brush,
            eraser_size: 16,
            last_drawn_index: None,
            history_undo: Vec::new(),
            history_redo: Vec::new(),
            eraser_stroke: None,
        }
    }
}

impl AnnotationCanvas {
    pub fn is_editing_text(&self) -> bool {
        self.editing_text.is_some() || self.editing_watermark
    }

    /// 复制仅用于画面光栅化的轻量只读快照（跳过撤销/重做历史栈），供录屏后台编码线程低开销烧录。
    pub fn clone_renderables(&self) -> Self {
        Self {
            items: self.items.clone(),
            draft: self.draft.clone(),
            polyline_draft: self.polyline_draft.clone(),
            editing_text: self.editing_text.clone(),
            text_draft_rect: self.text_draft_rect,
            eraser_rect: self.eraser_rect,
            ..Self::default()
        }
    }

    fn push_item(&mut self, item: Annotation) {
        self.redo_stack.clear();
        self.history_redo.clear();
        self.items.push(item);
        self.history_undo.push(UndoOp::AddItem);
        self.last_drawn_index = Some(self.items.len() - 1);
    }

    fn commit_eraser_stroke(&mut self) {
        if let Some(stroke) = self.eraser_stroke.take() {
            if stroke.modified {
                self.redo_stack.clear();
                self.history_redo.clear();
                self.history_undo.push(UndoOp::ReplaceItems {
                    items: stroke.prev_items,
                    next_step: stroke.prev_next_step,
                });
            }
        }
    }
}

impl AnnotationCanvas {
    pub fn can_undo(&self) -> bool {
        !self.items.is_empty() || !self.history_undo.is_empty() || self.polyline_draft.is_some()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty() || !self.history_redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        if self.pop_polyline_vertex() {
            return true;
        }
        self.commit_text();
        self.commit_eraser_stroke();
        self.draft = None;
        self.last_drawn_index = None;
        if let Some(op) = self.history_undo.pop() {
            match op {
                UndoOp::AddItem => {
                    let Some(item) = self.items.pop() else {
                        return false;
                    };
                    if matches!(item, Annotation::Step { .. }) {
                        self.next_step = self.next_step.saturating_sub(1).max(1);
                    }
                    self.redo_stack.push(item);
                    self.history_redo.push(UndoOp::AddItem);
                    return true;
                }
                UndoOp::ReplaceItems { items, next_step } => {
                    let cur_items = std::mem::replace(&mut self.items, items);
                    let cur_step = std::mem::replace(&mut self.next_step, next_step);
                    self.history_redo.push(UndoOp::ReplaceItems {
                        items: cur_items,
                        next_step: cur_step,
                    });
                    return true;
                }
            }
        }
        let Some(item) = self.items.pop() else {
            return false;
        };
        if matches!(item, Annotation::Step { .. }) {
            self.next_step = self.next_step.saturating_sub(1).max(1);
        }
        self.redo_stack.push(item);
        true
    }

    pub fn redo(&mut self) -> bool {
        self.commit_eraser_stroke();
        self.last_drawn_index = None;
        if let Some(op) = self.history_redo.pop() {
            match op {
                UndoOp::AddItem => {
                    let Some(item) = self.redo_stack.pop() else {
                        return false;
                    };
                    if matches!(item, Annotation::Step { .. }) {
                        self.next_step += 1;
                    }
                    self.items.push(item);
                    self.history_undo.push(UndoOp::AddItem);
                    return true;
                }
                UndoOp::ReplaceItems { items, next_step } => {
                    let cur_items = std::mem::replace(&mut self.items, items);
                    let cur_step = std::mem::replace(&mut self.next_step, next_step);
                    self.history_undo.push(UndoOp::ReplaceItems {
                        items: cur_items,
                        next_step: cur_step,
                    });
                    return true;
                }
            }
        }
        let Some(item) = self.redo_stack.pop() else {
            return false;
        };
        if matches!(item, Annotation::Step { .. }) {
            self.next_step += 1;
        }
        self.items.push(item);
        true
    }

    pub fn clear_annotations(&mut self) {
        self.editing_text = None;
        self.text_draft_rect = None;
        self.editing_watermark = false;
        self.draft = None;
        self.polyline_draft = None;
        self.eraser_rect = None;
        self.eraser_stroke = None;
        self.items.clear();
        self.redo_stack.clear();
        self.history_undo.clear();
        self.history_redo.clear();
        self.last_drawn_index = None;
        self.next_step = 1;
    }

    pub fn clear(&mut self) {
        self.clear_annotations();
        self.active_tool = None;
    }

    pub fn push_text_char(&mut self, ch: char) -> bool {
        if self.editing_watermark {
            if ch == '\x08' {
                self.watermark_text.pop();
                self.ensure_watermark();
                self.sync_active_watermark();
                return true;
            }
            if ch == '\r' || ch == '\n' {
                self.commit_text();
                return true;
            }
            if !ch.is_control() && self.watermark_text.chars().count() < 32 {
                self.watermark_text.push(ch);
                self.ensure_watermark();
                self.sync_active_watermark();
                return true;
            }
            return true;
        }
        let Some(edit) = self.editing_text.as_mut() else {
            return false;
        };
        if ch == '\x08' {
            edit.text.pop();
            return true;
        }
        if ch == '\r' || ch == '\n' {
            edit.text.push('\n');
            return true;
        }
        if !ch.is_control() {
            edit.text.push(ch);
            return true;
        }
        false
    }

    /// 向当前正在编辑的文本框或水印输入栏粘贴剪贴板文字。
    pub fn paste_text(&mut self, raw: &str) -> bool {
        if raw.is_empty() {
            return false;
        }
        if self.editing_watermark {
            let mut changed = false;
            for ch in raw.chars() {
                if !ch.is_control() && self.watermark_text.chars().count() < 32 {
                    self.watermark_text.push(ch);
                    changed = true;
                }
            }
            if changed {
                self.ensure_watermark();
                self.sync_active_watermark();
            }
            return changed;
        }
        let Some(edit) = self.editing_text.as_mut() else {
            return false;
        };
        let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
        let mut changed = false;
        for ch in normalized.chars() {
            if ch == '\n' || !ch.is_control() {
                edit.text.push(ch);
                changed = true;
            }
        }
        changed
    }

    /// 在指定位置与自动换行宽度上限处打开一个新的文本输入框（自动提交前一个未保存文本框）。
    pub fn begin_text_box(&mut self, pos: PhysicalPoint, max_width: u32, fixed_width: bool) {
        self.commit_text();
        self.text_draft_rect = None;
        self.last_drawn_index = None;
        self.editing_text = Some(TextEdit {
            pos,
            max_width: max_width.max(TEXT_BOX_MIN_WIDTH),
            fixed_width,
            text: String::new(),
            color: self.color,
            font_size: self.text_size,
            bold: self.text_bold,
            italic: self.text_italic,
            outline: self.text_outline,
            editing_index: None,
        });
    }

    pub fn commit_text(&mut self) {
        if self.editing_watermark {
            self.editing_watermark = false;
            if self.watermark_text.trim().is_empty() {
                self.watermark_text = "仅供内部使用".into();
                self.sync_active_watermark();
            }
        }
        let Some(edit) = self.editing_text.take() else {
            return;
        };
        if let Some(idx) = edit.editing_index {
            if idx < self.items.len() {
                let prev_items = self.items.clone();
                let prev_next_step = self.next_step;
                if edit.text.trim().is_empty() {
                    self.items.remove(idx);
                    self.redo_stack.clear();
                    self.history_redo.clear();
                    self.history_undo.push(UndoOp::ReplaceItems {
                        items: prev_items,
                        next_step: prev_next_step,
                    });
                } else {
                    let changed = !matches!(
                        &self.items[idx],
                        Annotation::Text {
                            pos,
                            max_width,
                            fixed_width,
                            text,
                            color,
                            font_size,
                            bold,
                            italic,
                            outline,
                        } if *pos == edit.pos
                            && *max_width == edit.max_width
                            && *fixed_width == edit.fixed_width
                            && *text == edit.text
                            && *color == edit.color
                            && *font_size == edit.font_size
                            && *bold == edit.bold
                            && *italic == edit.italic
                            && *outline == edit.outline
                    );
                    if changed {
                        self.items[idx] = Annotation::Text {
                            pos: edit.pos,
                            max_width: edit.max_width,
                            fixed_width: edit.fixed_width,
                            text: edit.text,
                            color: edit.color,
                            font_size: edit.font_size,
                            bold: edit.bold,
                            italic: edit.italic,
                            outline: edit.outline,
                        };
                        self.redo_stack.clear();
                        self.history_redo.clear();
                        self.history_undo.push(UndoOp::ReplaceItems {
                            items: prev_items,
                            next_step: prev_next_step,
                        });
                    }
                }
            }
            self.last_drawn_index = None;
            return;
        }
        if !edit.text.trim().is_empty() {
            self.push_item(Annotation::Text {
                pos: edit.pos,
                max_width: edit.max_width,
                fixed_width: edit.fixed_width,
                text: edit.text,
                color: edit.color,
                font_size: edit.font_size,
                bold: edit.bold,
                italic: edit.italic,
                outline: edit.outline,
            });
        }
        // 提交后取消选中态，隐藏虚线编辑框；再次点击文本框可重新选中并二次编辑。
        self.last_drawn_index = None;
    }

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
            Annotation::Shape { rect, .. } => {
                *rect = PhysicalRect::from_points(anchor, pt);
            }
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
            Annotation::Shape { rect, .. } => rect.width >= 4 && rect.height >= 4,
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

    /// 当前画布是否存在任意需要渲染的已提交/草稿/编辑中标注。
    pub fn has_renderables(&self) -> bool {
        !self.items.is_empty()
            || self.draft.is_some()
            || self.polyline_draft.is_some()
            || self.editing_text.is_some()
            || self.text_draft_rect.is_some()
            || self.eraser_rect.is_some()
    }

    /// 计算当前可见标注内容的轻量指纹，供增量渲染器判断标注层是否发生变化。
    pub fn render_fingerprint(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.items.len().hash(&mut h);
        for item in &self.items {
            hash_annotation(item, &mut h);
        }
        self.draft.is_some().hash(&mut h);
        if let Some(d) = &self.draft {
            hash_annotation(d, &mut h);
        }
        self.polyline_draft.is_some().hash(&mut h);
        if let Some(pd) = &self.polyline_draft {
            pd.points.len().hash(&mut h);
            for p in &pd.points {
                (p.x, p.y).hash(&mut h);
            }
            (pd.preview.x, pd.preview.y).hash(&mut h);
            (pd.color.r, pd.color.g, pd.color.b, pd.color.a).hash(&mut h);
            pd.thickness.to_bits().hash(&mut h);
            (pd.line_style as u8).hash(&mut h);
        }
        self.editing_text.is_some().hash(&mut h);
        if let Some(e) = &self.editing_text {
            (
                e.pos.x,
                e.pos.y,
                e.max_width,
                e.fixed_width,
                e.font_size,
                e.bold,
                e.italic,
                e.outline,
                e.editing_index,
            )
                .hash(&mut h);
            (e.color.r, e.color.g, e.color.b, e.color.a).hash(&mut h);
            e.text.hash(&mut h);
        }
        if let Some(r) = self.text_draft_rect {
            (1u8, r.x, r.y, r.width, r.height).hash(&mut h);
        } else {
            0u8.hash(&mut h);
        }
        if let Some(r) = self.eraser_rect {
            (1u8, r.x, r.y, r.width, r.height).hash(&mut h);
        } else {
            0u8.hash(&mut h);
        }
        h.finish()
    }

    /// 将全部已提交与正在绘制的标注渲染到透明预乘 BGRA 分层缓冲（供录屏实时标注浮窗使用）。
    ///
    /// 保留逐像素预乘 alpha（透明背景不被写为 255），马赛克/高斯模糊在屏幕浮窗上渲染半透明磨砂预览，
    /// 实际录制视频帧仍通过 [`Self::render_onto`] 基于实时桌面画面执行真实像素打码。
    pub fn render_onto_transparent(
        &self,
        bgra: &mut [u8],
        width: usize,
        height: usize,
        origin: PhysicalPoint,
        clip: Option<PhysicalRect>,
        watermark_origin: Option<PhysicalPoint>,
    ) {
        let editing_idx = self.editing_text.as_ref().and_then(|e| e.editing_index);
        for (idx, item) in self.items.iter().enumerate() {
            if Some(idx) == editing_idx {
                continue;
            }
            match item {
                Annotation::Mosaic {
                    mode,
                    rect,
                    points,
                    brush_radius,
                    effect,
                    strength,
                    cutouts,
                } => {
                    draw_mosaic_transparent_preview(
                        *mode,
                        *rect,
                        points,
                        *brush_radius,
                        *effect,
                        *strength,
                        cutouts,
                        bgra,
                        width,
                        height,
                        origin,
                        clip,
                    );
                }
                _ => draw_annotation(item, bgra, width, height, origin, clip, watermark_origin),
            }
        }
        if let Some(item) = &self.draft {
            match item {
                Annotation::Mosaic {
                    mode,
                    rect,
                    points,
                    brush_radius,
                    effect,
                    strength,
                    cutouts,
                } => {
                    draw_mosaic_transparent_preview(
                        *mode,
                        *rect,
                        points,
                        *brush_radius,
                        *effect,
                        *strength,
                        cutouts,
                        bgra,
                        width,
                        height,
                        origin,
                        clip,
                    );
                }
                _ => draw_annotation(item, bgra, width, height, origin, clip, watermark_origin),
            }
        }
        self.render_draft_overlays(bgra, width, height, origin, clip);
    }

    /// 将全部已提交与正在绘制的标注渲染到目标 BGRA 像素缓冲区。
    /// 优先使用 Direct2D 高精度解析抗锯齿与 DirectWrite 原生矢量文字合成，极端环境自动回退软件渲染。
    pub fn render_onto(
        &self,
        bgra: &mut [u8],
        width: usize,
        height: usize,
        origin: PhysicalPoint,
        clip: Option<PhysicalRect>,
        watermark_origin: Option<PhysicalPoint>,
    ) {
        #[cfg(target_os = "windows")]
        if d2d::render_canvas_d2d(self, bgra, width, height, origin, clip, watermark_origin) {
            return;
        }
        let editing_idx = self.editing_text.as_ref().and_then(|e| e.editing_index);
        for (idx, item) in self.items.iter().enumerate() {
            if Some(idx) == editing_idx {
                continue;
            }
            draw_annotation(item, bgra, width, height, origin, clip, watermark_origin);
        }
        if let Some(item) = &self.draft {
            draw_annotation(item, bgra, width, height, origin, clip, watermark_origin);
        }
        self.render_draft_overlays(bgra, width, height, origin, clip);
    }

    fn render_draft_overlays(
        &self,
        bgra: &mut [u8],
        width: usize,
        height: usize,
        origin: PhysicalPoint,
        clip: Option<PhysicalRect>,
    ) {
        // 框选拖拽打码过程中实时绘制高对比度虚线引导框线（导出合成时 draft 为 None，不会写入成图）。
        if let Some(Annotation::Mosaic {
            mode: StrokeMode::Rect,
            rect,
            ..
        }) = &self.draft
        {
            if rect.width >= 2 && rect.height >= 2 {
                let tl = PhysicalPoint::new(rect.x, rect.y);
                let tr = PhysicalPoint::new(rect.right(), rect.y);
                let br = PhysicalPoint::new(rect.right(), rect.bottom());
                let bl = PhysicalPoint::new(rect.x, rect.bottom());
                let guide = Rgba {
                    a: 0xE6,
                    ..crate::theme::ACCENT
                };
                let p = draw_styled_segment(
                    tl,
                    tr,
                    guide,
                    1.6,
                    LineStyle::Dash,
                    0.0,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
                let p = draw_styled_segment(
                    tr,
                    br,
                    guide,
                    1.6,
                    LineStyle::Dash,
                    p,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
                let p = draw_styled_segment(
                    br,
                    bl,
                    guide,
                    1.6,
                    LineStyle::Dash,
                    p,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
                let _ = draw_styled_segment(
                    bl,
                    tl,
                    guide,
                    1.6,
                    LineStyle::Dash,
                    p,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
            }
        }
        if let Some(pd) = &self.polyline_draft {
            let mut phase = 0.0f32;
            for w in pd.points.windows(2) {
                phase = draw_styled_segment(
                    w[0],
                    w[1],
                    pd.color,
                    pd.thickness,
                    pd.line_style,
                    phase,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
            }
            if let Some(&last) = pd.points.last() {
                if (pd.preview.x - last.x).abs() >= 2 || (pd.preview.y - last.y).abs() >= 2 {
                    let preview_color = Rgba::new(pd.color.r, pd.color.g, pd.color.b, 200);
                    let _ = draw_styled_segment(
                        last,
                        pd.preview,
                        preview_color,
                        pd.thickness,
                        pd.line_style,
                        phase,
                        bgra,
                        width,
                        height,
                        origin,
                        clip,
                    );
                }
            }
        }
        if let Some(edit) = &self.editing_text {
            let display = format!("{}|", edit.text);
            draw_text_label(
                edit.pos,
                edit.max_width,
                &display,
                edit.color,
                edit.font_size,
                edit.bold,
                edit.italic,
                edit.outline,
                bgra,
                width,
                height,
                origin,
                clip,
            );
        }
        if let Some(area) = self.eraser_rect {
            let tl = PhysicalPoint::new(area.x, area.y);
            let tr = PhysicalPoint::new(area.right(), area.y);
            let br = PhysicalPoint::new(area.right(), area.bottom());
            let bl = PhysicalPoint::new(area.x, area.bottom());
            let c = Rgba::new(0xFF, 0x3B, 0x30, 0xCC);
            draw_styled_segment(
                tl,
                tr,
                c,
                1.5,
                LineStyle::Dash,
                0.0,
                bgra,
                width,
                height,
                origin,
                clip,
            );
            draw_styled_segment(
                tr,
                br,
                c,
                1.5,
                LineStyle::Dash,
                0.0,
                bgra,
                width,
                height,
                origin,
                clip,
            );
            draw_styled_segment(
                br,
                bl,
                c,
                1.5,
                LineStyle::Dash,
                0.0,
                bgra,
                width,
                height,
                origin,
                clip,
            );
            draw_styled_segment(
                bl,
                tl,
                c,
                1.5,
                LineStyle::Dash,
                0.0,
                bgra,
                width,
                height,
                origin,
                clip,
            );
        }
    }

    /// 将标注合成到裁剪后的导出帧中。
    pub fn composite_onto_frame(&mut self, frame: &mut CapturedFrame) {
        self.commit_text();
        self.commit_polyline();
        if self.items.is_empty() {
            return;
        }
        let origin = PhysicalPoint::new(frame.bounds.x, frame.bounds.y);
        let w = frame.width() as usize;
        let h = frame.height() as usize;
        self.render_onto(&mut frame.bgra, w, h, origin, None, None);
    }
}

fn hash_annotation(item: &Annotation, h: &mut DefaultHasher) {
    match item {
        Annotation::Shape {
            kind,
            rect,
            color,
            thickness,
            line_style,
            filled,
            corner_radius,
        } => {
            0u8.hash(h);
            (*kind as u8).hash(h);
            (rect.x, rect.y, rect.width, rect.height).hash(h);
            (color.r, color.g, color.b, color.a).hash(h);
            thickness.to_bits().hash(h);
            (*line_style as u8).hash(h);
            filled.hash(h);
            corner_radius.to_bits().hash(h);
        }
        Annotation::Arrow {
            start,
            end,
            control,
            color,
            thickness,
            style,
        } => {
            1u8.hash(h);
            (start.x, start.y, end.x, end.y).hash(h);
            control.map(|c| (c.x, c.y)).hash(h);
            (color.r, color.g, color.b, color.a).hash(h);
            thickness.to_bits().hash(h);
            (*style as u8).hash(h);
        }
        Annotation::Polyline {
            points,
            controls,
            color,
            thickness,
            line_style,
        } => {
            6u8.hash(h);
            points.len().hash(h);
            for p in points {
                (p.x, p.y).hash(h);
            }
            controls.len().hash(h);
            for c in controls {
                c.map(|pt| (pt.x, pt.y)).hash(h);
            }
            (color.r, color.g, color.b, color.a).hash(h);
            thickness.to_bits().hash(h);
            (*line_style as u8).hash(h);
        }
        Annotation::Pen {
            points,
            color,
            thickness,
            line_style,
        } => {
            2u8.hash(h);
            points.len().hash(h);
            for p in points {
                (p.x, p.y).hash(h);
            }
            (color.r, color.g, color.b, color.a).hash(h);
            thickness.to_bits().hash(h);
            (*line_style as u8).hash(h);
        }
        Annotation::Text {
            pos,
            max_width,
            fixed_width,
            text,
            color,
            font_size,
            bold,
            italic,
            outline,
        } => {
            3u8.hash(h);
            (
                pos.x,
                pos.y,
                max_width,
                fixed_width,
                font_size,
                bold,
                italic,
                outline,
            )
                .hash(h);
            (color.r, color.g, color.b, color.a).hash(h);
            text.hash(h);
        }
        Annotation::Step {
            center,
            number,
            format,
            color,
            size,
        } => {
            4u8.hash(h);
            (center.x, center.y, number, *format as u8, size).hash(h);
            (color.r, color.g, color.b, color.a).hash(h);
        }
        Annotation::Mosaic {
            mode,
            rect,
            points,
            brush_radius,
            effect,
            strength,
            cutouts,
        } => {
            5u8.hash(h);
            (*mode as u8, *effect as u8, strength).hash(h);
            (rect.x, rect.y, rect.width, rect.height).hash(h);
            brush_radius.to_bits().hash(h);
            points.len().hash(h);
            for p in points {
                (p.x, p.y).hash(h);
            }
            cutouts.len().hash(h);
            for c in cutouts {
                match c {
                    MosaicCutout::Rect(r) => {
                        0u8.hash(h);
                        (r.x, r.y, r.width, r.height).hash(h);
                    }
                    MosaicCutout::Brush { points, radius } => {
                        1u8.hash(h);
                        radius.to_bits().hash(h);
                        points.len().hash(h);
                        for p in points {
                            (p.x, p.y).hash(h);
                        }
                    }
                }
            }
        }
        Annotation::Watermark {
            text,
            color,
            font_size,
            opacity,
            angle_deg,
            spacing,
            offset_x,
            offset_y,
        } => {
            7u8.hash(h);
            text.hash(h);
            (color.r, color.g, color.b, color.a).hash(h);
            (font_size, opacity, angle_deg, spacing, offset_x, offset_y).hash(h);
        }
    }
}
