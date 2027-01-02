//! 矢量标注画布状态机模块。

#[cfg(target_os = "windows")]
mod d2d;
mod draw;
mod editing;
mod ops;
mod render_bridge;
mod types;

#[cfg(target_os = "windows")]
pub use d2d::release_d2d_cache;
#[cfg(not(target_os = "windows"))]
pub fn release_d2d_cache() {}
pub use draw::{
    dist_to_quad_bezier, quad_bezier_bounds, quad_bezier_midpoint, quad_control_from_midpoint,
    snap_45_degrees,
};
pub use types::*;

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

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
    pub spotlight_opacity: u8,
    pub spotlight_outlined: bool,
    pub highlighter_palette: [Rgba; 6],
    pub highlighter_color: Rgba,
    pub highlighter_mode: StrokeMode,
    pub highlighter_blend: BlendMode,
    pub highlighter_thickness: u32,
    pub line_style: LineStyle,
    pub arrow_style: ArrowStyle,
    pub text_size: u32,
    /// 当前文字标注字体标准家族名；空串表示跟随系统默认 UI 字体。
    pub text_font: String,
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
            spotlight_opacity: DEFAULT_SPOTLIGHT_OPACITY,
            spotlight_outlined: false,
            highlighter_palette: HIGHLIGHTER_PALETTE,
            highlighter_color: DEFAULT_HIGHLIGHTER_COLOR,
            highlighter_mode: StrokeMode::Brush,
            highlighter_blend: BlendMode::Multiply,
            highlighter_thickness: 12,
            line_style: LineStyle::Solid,
            arrow_style: ArrowStyle::OpenSingle,
            text_size: 50,
            text_font: String::new(),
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
            font_family: self.text_font.clone(),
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
                            font_family,
                            bold,
                            italic,
                            outline,
                        } if *pos == edit.pos
                            && *max_width == edit.max_width
                            && *fixed_width == edit.fixed_width
                            && *text == edit.text
                            && *color == edit.color
                            && *font_size == edit.font_size
                            && *font_family == edit.font_family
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
                            font_family: edit.font_family,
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
                font_family: edit.font_family,
                bold: edit.bold,
                italic: edit.italic,
                outline: edit.outline,
            });
        }
        // 提交后取消选中态，隐藏虚线编辑框；再次点击文本框可重新选中并二次编辑。
        self.last_drawn_index = None;
    }
}
