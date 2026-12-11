use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::mem::size_of;
use std::ptr::null_mut;

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect, Rgba};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CALCRECT, DT_CENTER,
    DT_LEFT, DT_NOCLIP, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_BOLD, FW_NORMAL, HDC,
    OUT_DEFAULT_PRECIS, TRANSPARENT,
};

const DEFAULT_COLOR: Rgba = Rgba::new(0xD9, 0x4B, 0x38, 0xFF);
const WHITE: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0xFF);

pub const COLOR_PALETTE: [Rgba; 6] = [
    Rgba::new(0xD9, 0x4B, 0x38, 0xFF),
    Rgba::new(0xE5, 0xC1, 0x58, 0xFF),
    Rgba::new(0x68, 0xAD, 0x64, 0xFF),
    Rgba::new(0x5D, 0x92, 0xE8, 0xFF),
    Rgba::new(0x1F, 0x23, 0x29, 0xFF),
    Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Shape,
    Pen,
    Arrow,
    Text,
    Step,
    Mosaic,
    Eraser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    Rect,
    Ellipse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrokeMode {
    Rect,
    Brush,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MosaicEffect {
    Pixelate,
    Blur,
}

impl MosaicEffect {
    pub const ALL: [Self; 2] = [Self::Pixelate, Self::Blur];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pixelate => "马赛克",
            Self::Blur => "高斯模糊",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineStyle {
    Solid,
    Dash,
    Dot,
    DashDot,
    DashDotDot,
}

impl LineStyle {
    pub const ALL: [Self; 5] = [
        Self::Solid,
        Self::Dash,
        Self::Dot,
        Self::DashDot,
        Self::DashDotDot,
    ];

    /// 返回按线宽归一化的虚线周期模式（偶数位实、奇数位空）。
    pub fn pattern(self) -> &'static [f32] {
        match self {
            Self::Solid => &[],
            Self::Dash => &[3.6, 2.2],
            Self::Dot => &[1.1, 1.9],
            Self::DashDot => &[3.6, 1.8, 1.1, 1.8],
            Self::DashDotDot => &[3.6, 1.6, 1.1, 1.6, 1.1, 1.6],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrowStyle {
    OpenSingle,
    OpenDouble,
    FilledSingle,
    FilledDouble,
    Tapered,
    Dimension,
    DimensionArrow,
}

impl ArrowStyle {
    pub const ALL: [Self; 7] = [
        Self::OpenSingle,
        Self::OpenDouble,
        Self::FilledSingle,
        Self::FilledDouble,
        Self::Tapered,
        Self::Dimension,
        Self::DimensionArrow,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepFormat {
    Arabic,
    Roman,
    LowerAlpha,
    UpperAlpha,
    Chinese,
}

impl StepFormat {
    pub const ALL: [Self; 5] = [
        Self::Arabic,
        Self::Roman,
        Self::LowerAlpha,
        Self::UpperAlpha,
        Self::Chinese,
    ];

    pub const fn preview_label(self) -> &'static str {
        match self {
            Self::Arabic => "1.2.3",
            Self::Roman => "I.II.III",
            Self::LowerAlpha => "a.b.c",
            Self::UpperAlpha => "A.B.C",
            Self::Chinese => "一.二.",
        }
    }

    pub fn format_value(self, n: u32) -> String {
        let n = n.max(1);
        match self {
            Self::Arabic => n.to_string(),
            Self::Roman => to_roman(n),
            Self::LowerAlpha => to_alpha(n, b'a'),
            Self::UpperAlpha => to_alpha(n, b'A'),
            Self::Chinese => to_chinese(n),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TextEdit {
    pub pos: PhysicalPoint,
    pub text: String,
    pub color: Rgba,
    pub font_size: u32,
    pub bold: bool,
    pub italic: bool,
    pub outline: bool,
}

#[derive(Debug, Clone)]
pub enum Annotation {
    Shape {
        kind: ShapeKind,
        rect: PhysicalRect,
        color: Rgba,
        thickness: f32,
        line_style: LineStyle,
        filled: bool,
        corner_radius: f32,
    },
    Arrow {
        start: PhysicalPoint,
        end: PhysicalPoint,
        color: Rgba,
        thickness: f32,
        style: ArrowStyle,
    },
    Pen {
        points: Vec<PhysicalPoint>,
        color: Rgba,
        thickness: f32,
        line_style: LineStyle,
    },
    Text {
        pos: PhysicalPoint,
        text: String,
        color: Rgba,
        font_size: u32,
        bold: bool,
        italic: bool,
        outline: bool,
    },
    Step {
        center: PhysicalPoint,
        number: u32,
        format: StepFormat,
        color: Rgba,
        size: u32,
    },
    Mosaic {
        mode: StrokeMode,
        rect: PhysicalRect,
        points: Vec<PhysicalPoint>,
        brush_radius: f32,
        effect: MosaicEffect,
        strength: u32,
    },
}

impl Annotation {
    fn hit_test(&self, pt: PhysicalPoint, radius: f32) -> bool {
        let pad = radius.round().max(8.0) as i32;
        match self {
            Self::Shape { rect, .. } => {
                pt.x >= rect.x - pad
                    && pt.x <= rect.right() + pad
                    && pt.y >= rect.y - pad
                    && pt.y <= rect.bottom() + pad
            }
            Self::Mosaic {
                mode,
                rect,
                points,
                brush_radius,
                ..
            } => match mode {
                StrokeMode::Rect => {
                    pt.x >= rect.x - pad
                        && pt.x <= rect.right() + pad
                        && pt.y >= rect.y - pad
                        && pt.y <= rect.bottom() + pad
                }
                StrokeMode::Brush => points.iter().any(|p| {
                    let dx = (pt.x - p.x) as f32;
                    let dy = (pt.y - p.y) as f32;
                    let lim = brush_radius + radius;
                    dx * dx + dy * dy <= lim * lim
                }),
            },
            Self::Arrow { start, end, .. } => dist_to_segment(pt, *start, *end) <= radius.max(10.0),
            Self::Pen { points, .. } => points
                .windows(2)
                .any(|w| dist_to_segment(pt, w[0], w[1]) <= radius.max(10.0)),
            Self::Text {
                pos,
                text,
                font_size,
                ..
            } => {
                let w = ((text.chars().count().max(1) as f32) * (*font_size as f32 * 0.85)) as i32;
                let h = (*font_size as f32 * 1.4) as i32;
                pt.x >= pos.x - pad
                    && pt.x <= pos.x + w + pad
                    && pt.y >= pos.y - pad
                    && pt.y <= pos.y + h + pad
            }
            Self::Step { center, size, .. } => {
                let r = *size as f32 * 0.5 + radius.max(6.0);
                let dx = (pt.x - center.x) as f32;
                let dy = (pt.y - center.y) as f32;
                dx * dx + dy * dy <= r * r
            }
        }
    }

    fn intersects_rect(&self, area: PhysicalRect) -> bool {
        match self {
            Self::Shape { rect, .. } => rect.intersect(&area).is_some(),
            Self::Mosaic {
                mode, rect, points, ..
            } => match mode {
                StrokeMode::Rect => rect.intersect(&area).is_some(),
                StrokeMode::Brush => points.iter().any(|&p| area.contains(p)),
            },
            Self::Arrow { start, end, .. } => PhysicalRect::from_points(*start, *end)
                .intersect(&area)
                .is_some(),
            Self::Pen { points, .. } => points.iter().any(|&p| area.contains(p)),
            Self::Text { pos, .. } => area.contains(*pos),
            Self::Step { center, size, .. } => {
                let r = (*size / 2) as i32;
                PhysicalRect::new(center.x - r, center.y - r, *size, *size)
                    .intersect(&area)
                    .is_some()
            }
        }
    }
}

pub struct AnnotationCanvas {
    pub items: Vec<Annotation>,
    pub redo_stack: Vec<Annotation>,
    pub active_tool: Option<ToolKind>,
    pub draft: Option<Annotation>,
    pub editing_text: Option<TextEdit>,
    pub eraser_rect: Option<PhysicalRect>,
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
}

impl Default for AnnotationCanvas {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            redo_stack: Vec::new(),
            active_tool: None,
            draft: None,
            editing_text: None,
            eraser_rect: None,
            color: DEFAULT_COLOR,
            thickness: 6.0,
            shape_kind: ShapeKind::Rect,
            shape_filled: false,
            shape_corner_radius: 0,
            line_style: LineStyle::Solid,
            arrow_style: ArrowStyle::OpenSingle,
            text_size: 22,
            text_bold: true,
            text_italic: false,
            text_outline: true,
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
        }
    }
}

impl AnnotationCanvas {
    pub fn is_editing_text(&self) -> bool {
        self.editing_text.is_some()
    }

    pub fn current_size_value(&self) -> u32 {
        match self.active_tool {
            Some(ToolKind::Text) => self.text_size,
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

    pub fn set_corner_radius(&mut self, value: u32) {
        let next = value.min(200);
        self.shape_corner_radius = next;
        if let Some(Annotation::Shape { corner_radius, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *corner_radius = next as f32;
        }
    }

    /// 将圆角调整为当前矩形的最大胶囊半径（无活动矩形时取 100）。
    pub fn set_corner_radius_full(&mut self) {
        let full = self
            .active_shape()
            .filter(|(kind, _, _)| *kind == ShapeKind::Rect)
            .map(|(_, rect, _)| (rect.width.min(rect.height) / 2).clamp(1, 200))
            .unwrap_or(100);
        self.set_corner_radius(full);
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

    pub fn set_line_style(&mut self, style: LineStyle) {
        self.line_style = style;
        if let Some(Annotation::Shape { line_style, .. } | Annotation::Pen { line_style, .. }) =
            self.last_drawn_index.and_then(|i| self.items.get_mut(i))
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
            Some(ToolKind::Shape | ToolKind::Pen | ToolKind::Arrow) => {
                let next = value.round().clamp(1.0, 100.0);
                self.thickness = next;
                self.sync_last_thickness(next);
            }
            None => {}
        }
    }

    pub fn set_color(&mut self, color: Rgba) {
        self.color = color;
        if self.editing_text.is_some() {
            self.sync_active_text();
            return;
        }
        if let Some(item) = self.last_drawn_index.and_then(|i| self.items.get_mut(i)) {
            match item {
                Annotation::Shape { color: c, .. }
                | Annotation::Arrow { color: c, .. }
                | Annotation::Pen { color: c, .. }
                | Annotation::Text { color: c, .. }
                | Annotation::Step { color: c, .. } => *c = color,
                Annotation::Mosaic { .. } => {}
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
                let next = (self.eraser_size as i32 + delta * 2).clamp(6, 100) as u32;
                let changed = next != self.eraser_size;
                self.eraser_size = next;
                changed
            }
            Some(ToolKind::Shape | ToolKind::Pen | ToolKind::Arrow) => {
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
        if let Some(
            Annotation::Shape { thickness, .. }
            | Annotation::Arrow { thickness, .. }
            | Annotation::Pen { thickness, .. },
        ) = self.last_drawn_index.and_then(|i| self.items.get_mut(i))
        {
            *thickness = next;
        }
    }

    pub fn toggle_tool(&mut self, tool: ToolKind) {
        self.commit_text();
        self.draft = None;
        self.eraser_rect = None;
        self.last_drawn_index = None;
        if self.active_tool == Some(tool) {
            self.active_tool = None;
        } else {
            self.active_tool = Some(tool);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.items.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        self.commit_text();
        self.draft = None;
        self.last_drawn_index = None;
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
        self.last_drawn_index = None;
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
        self.draft = None;
        self.eraser_rect = None;
        self.items.clear();
        self.redo_stack.clear();
        self.last_drawn_index = None;
        self.next_step = 1;
    }

    pub fn clear(&mut self) {
        self.clear_annotations();
        self.active_tool = None;
    }

    pub fn push_text_char(&mut self, ch: char) -> bool {
        let Some(edit) = self.editing_text.as_mut() else {
            return false;
        };
        if ch == '\x08' {
            edit.text.pop();
            return true;
        }
        if ch == '\r' || ch == '\n' {
            self.commit_text();
            return true;
        }
        if !ch.is_control() {
            edit.text.push(ch);
            return true;
        }
        false
    }

    pub fn commit_text(&mut self) {
        let Some(edit) = self.editing_text.take() else {
            return;
        };
        if !edit.text.trim().is_empty() {
            self.redo_stack.clear();
            self.items.push(Annotation::Text {
                pos: edit.pos,
                text: edit.text,
                color: edit.color,
                font_size: edit.font_size,
                bold: edit.bold,
                italic: edit.italic,
                outline: edit.outline,
            });
            self.last_drawn_index = Some(self.items.len() - 1);
        }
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
                    corner_radius: self.shape_corner_radius as f32,
                });
            }
            ToolKind::Arrow => {
                self.draft = Some(Annotation::Arrow {
                    start: pt,
                    end: pt,
                    color: self.color,
                    thickness: self.thickness,
                    style: self.arrow_style,
                });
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
                self.commit_text();
                self.editing_text = Some(TextEdit {
                    pos: pt,
                    text: String::new(),
                    color: self.color,
                    font_size: self.text_size,
                    bold: self.text_bold,
                    italic: self.text_italic,
                    outline: self.text_outline,
                });
            }
            ToolKind::Step => {
                let number = self.next_step;
                self.next_step += 1;
                self.redo_stack.clear();
                self.items.push(Annotation::Step {
                    center: pt,
                    number,
                    format: self.step_format,
                    color: self.color,
                    size: self.step_size,
                });
                self.last_drawn_index = Some(self.items.len() - 1);
            }
            ToolKind::Mosaic => {
                self.draft = Some(Annotation::Mosaic {
                    mode: self.mosaic_mode,
                    rect: PhysicalRect::new(pt.x, pt.y, 1, 1),
                    points: vec![pt],
                    brush_radius: self.mosaic_brush_size as f32 * 0.5,
                    effect: self.mosaic_effect,
                    strength: self.mosaic_strength,
                });
            }
            ToolKind::Eraser => match self.eraser_mode {
                StrokeMode::Brush => self.erase_at(pt),
                StrokeMode::Rect => {
                    self.eraser_rect = Some(PhysicalRect::new(pt.x, pt.y, 1, 1));
                }
            },
        }
    }

    pub fn update_draw(&mut self, anchor: PhysicalPoint, pt: PhysicalPoint) {
        if self.active_tool == Some(ToolKind::Eraser) {
            match self.eraser_mode {
                StrokeMode::Brush => self.erase_at(pt),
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
            Annotation::Text { .. } | Annotation::Step { .. } => {}
        }
    }

    pub fn finish_draw(&mut self) {
        if let Some(area) = self.eraser_rect.take() {
            if area.width >= 4 && area.height >= 4 {
                self.items.retain(|item| !item.intersects_rect(area));
                self.last_drawn_index = None;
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
            Annotation::Pen { points, .. } => points.len() >= 2,
            Annotation::Text { .. } | Annotation::Step { .. } => true,
        };
        if valid {
            self.redo_stack.clear();
            self.items.push(draft);
            self.last_drawn_index = Some(self.items.len() - 1);
        }
    }

    fn erase_at(&mut self, pt: PhysicalPoint) {
        let r = self.eraser_size as f32 * 0.5;
        if let Some(idx) = self.items.iter().rposition(|item| item.hit_test(pt, r)) {
            let removed = self.items.remove(idx);
            self.redo_stack.push(removed);
            self.last_drawn_index = None;
        }
    }

    /// 当前画布是否存在任意需要渲染的已提交/草稿/编辑中标注。
    pub fn has_renderables(&self) -> bool {
        !self.items.is_empty()
            || self.draft.is_some()
            || self.editing_text.is_some()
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
        self.editing_text.is_some().hash(&mut h);
        if let Some(e) = &self.editing_text {
            (e.pos.x, e.pos.y, e.font_size, e.bold, e.italic, e.outline).hash(&mut h);
            (e.color.r, e.color.g, e.color.b, e.color.a).hash(&mut h);
            e.text.hash(&mut h);
        }
        if let Some(r) = self.eraser_rect {
            (1u8, r.x, r.y, r.width, r.height).hash(&mut h);
        } else {
            0u8.hash(&mut h);
        }
        h.finish()
    }

    /// 将全部已提交与正在绘制的标注渲染到目标 BGRA 像素缓冲区。
    pub fn render_onto(
        &self,
        bgra: &mut [u8],
        width: usize,
        height: usize,
        origin: PhysicalPoint,
        clip: Option<PhysicalRect>,
    ) {
        for item in self.items.iter().chain(self.draft.iter()) {
            draw_annotation(item, bgra, width, height, origin, clip);
        }
        if let Some(edit) = &self.editing_text {
            let display = format!("{}|", edit.text);
            draw_text_label(
                edit.pos,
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
        if self.items.is_empty() {
            return;
        }
        let origin = PhysicalPoint::new(frame.bounds.x, frame.bounds.y);
        let w = frame.width() as usize;
        let h = frame.height() as usize;
        self.render_onto(&mut frame.bgra, w, h, origin, None);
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
            color,
            thickness,
            style,
        } => {
            1u8.hash(h);
            (start.x, start.y, end.x, end.y).hash(h);
            (color.r, color.g, color.b, color.a).hash(h);
            thickness.to_bits().hash(h);
            (*style as u8).hash(h);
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
            text,
            color,
            font_size,
            bold,
            italic,
            outline,
        } => {
            3u8.hash(h);
            (pos.x, pos.y, font_size, bold, italic, outline).hash(h);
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
        } => {
            5u8.hash(h);
            (*mode as u8, *effect as u8, strength).hash(h);
            (rect.x, rect.y, rect.width, rect.height).hash(h);
            brush_radius.to_bits().hash(h);
            points.len().hash(h);
            for p in points {
                (p.x, p.y).hash(h);
            }
        }
    }
}

fn draw_annotation(
    item: &Annotation,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    match item {
        Annotation::Mosaic {
            mode,
            rect,
            points,
            brush_radius,
            effect,
            strength,
        } => {
            draw_mosaic_annotation(
                *mode,
                *rect,
                points,
                *brush_radius,
                *effect,
                *strength,
                bgra,
                width,
                height,
                origin,
                clip,
            );
        }
        Annotation::Shape {
            kind,
            rect,
            color,
            thickness,
            line_style,
            filled,
            corner_radius,
        } => match kind {
            ShapeKind::Rect => draw_shape_rect(
                *rect,
                *color,
                *thickness,
                *line_style,
                *filled,
                *corner_radius,
                bgra,
                width,
                height,
                origin,
                clip,
            ),
            ShapeKind::Ellipse => draw_ellipse(
                *rect,
                *color,
                *thickness,
                *line_style,
                *filled,
                bgra,
                width,
                height,
                origin,
                clip,
            ),
        },
        Annotation::Arrow {
            start,
            end,
            color,
            thickness,
            style,
        } => {
            draw_arrow(
                *start, *end, *color, *thickness, *style, bgra, width, height, origin, clip,
            );
        }
        Annotation::Pen {
            points,
            color,
            thickness,
            line_style,
        } => {
            let mut phase = 0.0f32;
            for seg in points.windows(2) {
                phase = draw_styled_segment(
                    seg[0],
                    seg[1],
                    *color,
                    *thickness,
                    *line_style,
                    phase,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
            }
        }
        Annotation::Text {
            pos,
            text,
            color,
            font_size,
            bold,
            italic,
            outline,
        } => {
            draw_text_label(
                *pos, text, *color, *font_size, *bold, *italic, *outline, bgra, width, height,
                origin, clip,
            );
        }
        Annotation::Step {
            center,
            number,
            format,
            color,
            size,
        } => {
            let radius = *size as f32 * 0.5;
            let cx = (center.x - origin.x) as f32;
            let cy = (center.y - origin.y) as f32;
            let border = (radius * 0.12).clamp(2.0, 4.0);
            fill_circle_clipped(
                bgra,
                width,
                height,
                cx,
                cy,
                radius + border,
                WHITE,
                clip,
                origin,
            );
            fill_circle_clipped(bgra, width, height, cx, cy, radius, *color, clip, origin);
            let label = format.format_value(*number);
            let text_color = if *color == WHITE {
                Rgba::new(0x1F, 0x23, 0x29, 0xFF)
            } else {
                WHITE
            };
            draw_centered_gdi_text(
                *center, &label, *size, text_color, bgra, width, height, origin, clip,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_shape_rect(
    rect: PhysicalRect,
    color: Rgba,
    thickness: f32,
    style: LineStyle,
    filled: bool,
    corner_radius: f32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let r = corner_radius.min(rect.width.min(rect.height) as f32 * 0.5);
    if filled || (r > 0.5 && style == LineStyle::Solid) {
        let half_w = rect.width as f32 * 0.5;
        let half_h = rect.height as f32 * 0.5;
        let cx = (rect.x - origin.x) as f32 + half_w;
        let cy = (rect.y - origin.y) as f32 + half_h;
        let half_t = thickness * 0.5;
        let pad = if filled { 2.0 } else { half_t + 2.0 };
        let x0 = (cx - half_w - pad).floor() as i32;
        let y0 = (cy - half_h - pad).floor() as i32;
        let x1 = (cx + half_w + pad).ceil() as i32;
        let y1 = (cy + half_h + pad).ceil() as i32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let dx = (px as f32 + 0.5 - cx).abs() - (half_w - r);
                let dy = (py as f32 + 0.5 - cy).abs() - (half_h - r);
                let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
                let cov = if filled {
                    (0.5 - d).clamp(0.0, 1.0)
                } else {
                    (half_t + 0.5 - d.abs()).clamp(0.0, 1.0)
                };
                if cov > 0.0 {
                    put_pixel(bgra, width, height, px, py, color, cov, clip, origin);
                }
            }
        }
        return;
    }

    if r > 0.5 {
        // 虚线/点线圆角矩形：按圆角周界折线连续传递虚线相位，保证拐角过渡平滑。
        let pts = rounded_rect_outline_points(rect, r);
        let mut phase = 0.0;
        for pair in pts.windows(2) {
            phase = draw_styled_segment(
                pair[0], pair[1], color, thickness, style, phase, bgra, width, height, origin, clip,
            );
        }
        return;
    }

    let tl = PhysicalPoint::new(rect.x, rect.y);
    let tr = PhysicalPoint::new(rect.right(), rect.y);
    let br = PhysicalPoint::new(rect.right(), rect.bottom());
    let bl = PhysicalPoint::new(rect.x, rect.bottom());
    let p = draw_styled_segment(
        tl, tr, color, thickness, style, 0.0, bgra, width, height, origin, clip,
    );
    let p = draw_styled_segment(
        tr, br, color, thickness, style, p, bgra, width, height, origin, clip,
    );
    let p = draw_styled_segment(
        br, bl, color, thickness, style, p, bgra, width, height, origin, clip,
    );
    let _ = draw_styled_segment(
        bl, tl, color, thickness, style, p, bgra, width, height, origin, clip,
    );
}

fn rounded_rect_outline_points(rect: PhysicalRect, r: f32) -> Vec<PhysicalPoint> {
    let x0 = rect.x as f32;
    let y0 = rect.y as f32;
    let x1 = rect.right() as f32;
    let y1 = rect.bottom() as f32;
    let steps = ((r * 0.5).ceil() as usize).clamp(6, 24);
    let corners = [
        (x1 - r, y0 + r, -std::f32::consts::FRAC_PI_2, 0.0),
        (x1 - r, y1 - r, 0.0, std::f32::consts::FRAC_PI_2),
        (
            x0 + r,
            y1 - r,
            std::f32::consts::FRAC_PI_2,
            std::f32::consts::PI,
        ),
        (
            x0 + r,
            y0 + r,
            std::f32::consts::PI,
            std::f32::consts::PI * 1.5,
        ),
    ];

    let mut pts = Vec::with_capacity(steps * 4 + 5);
    for (cx, cy, a0, a1) in corners {
        for i in 0..=steps {
            let a = a0 + (a1 - a0) * (i as f32 / steps as f32);
            pts.push(PhysicalPoint::new(
                (cx + r * a.cos()).round() as i32,
                (cy + r * a.sin()).round() as i32,
            ));
        }
    }
    if let Some(&first) = pts.first() {
        pts.push(first);
    }
    pts
}

#[allow(clippy::too_many_arguments)]
fn draw_arrow(
    start: PhysicalPoint,
    end: PhysicalPoint,
    color: Rgba,
    thickness: f32,
    style: ArrowStyle,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let dx = (end.x - start.x) as f32;
    let dy = (end.y - start.y) as f32;
    let len = dx.hypot(dy);
    if len < 4.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let head = (thickness * 3.6).clamp(14.0, 56.0);
    let wing = head * 0.56;

    match style {
        ArrowStyle::Tapered => {
            // 锥形渐变箭头：尾部纤细，向箭头处线性加粗，末端接实心三角箭头。
            let shaft_end = PhysicalPoint::new(
                (end.x as f32 - ux * head * 0.75).round() as i32,
                (end.y as f32 - uy * head * 0.75).round() as i32,
            );
            draw_tapered_shaft(
                start,
                shaft_end,
                (thickness * 0.25).max(1.2),
                thickness * 1.15,
                color,
                bgra,
                width,
                height,
                origin,
                clip,
            );
            draw_filled_arrowhead(
                end, ux, uy, head, wing, color, bgra, width, height, origin, clip,
            );
        }
        ArrowStyle::OpenSingle => {
            draw_segment(
                start, end, color, thickness, bgra, width, height, origin, clip,
            );
            draw_open_arrowhead(
                end, ux, uy, head, wing, color, thickness, bgra, width, height, origin, clip,
            );
        }
        ArrowStyle::OpenDouble => {
            draw_segment(
                start, end, color, thickness, bgra, width, height, origin, clip,
            );
            draw_open_arrowhead(
                end, ux, uy, head, wing, color, thickness, bgra, width, height, origin, clip,
            );
            draw_open_arrowhead(
                start, -ux, -uy, head, wing, color, thickness, bgra, width, height, origin, clip,
            );
        }
        ArrowStyle::FilledSingle => {
            let shaft_end = PhysicalPoint::new(
                (end.x as f32 - ux * head * 0.7).round() as i32,
                (end.y as f32 - uy * head * 0.7).round() as i32,
            );
            draw_segment(
                start, shaft_end, color, thickness, bgra, width, height, origin, clip,
            );
            draw_filled_arrowhead(
                end, ux, uy, head, wing, color, bgra, width, height, origin, clip,
            );
        }
        ArrowStyle::FilledDouble => {
            let s0 = PhysicalPoint::new(
                (start.x as f32 + ux * head * 0.7).round() as i32,
                (start.y as f32 + uy * head * 0.7).round() as i32,
            );
            let s1 = PhysicalPoint::new(
                (end.x as f32 - ux * head * 0.7).round() as i32,
                (end.y as f32 - uy * head * 0.7).round() as i32,
            );
            draw_segment(s0, s1, color, thickness, bgra, width, height, origin, clip);
            draw_filled_arrowhead(
                end, ux, uy, head, wing, color, bgra, width, height, origin, clip,
            );
            draw_filled_arrowhead(
                start, -ux, -uy, head, wing, color, bgra, width, height, origin, clip,
            );
        }
        ArrowStyle::Dimension => {
            draw_segment(
                start, end, color, thickness, bgra, width, height, origin, clip,
            );
            draw_end_bar(
                start, ux, uy, wing, color, thickness, bgra, width, height, origin, clip,
            );
            draw_end_bar(
                end, ux, uy, wing, color, thickness, bgra, width, height, origin, clip,
            );
        }
        ArrowStyle::DimensionArrow => {
            draw_segment(
                start, end, color, thickness, bgra, width, height, origin, clip,
            );
            draw_open_arrowhead(
                end,
                ux,
                uy,
                head * 0.85,
                wing * 0.85,
                color,
                thickness,
                bgra,
                width,
                height,
                origin,
                clip,
            );
            draw_open_arrowhead(
                start,
                -ux,
                -uy,
                head * 0.85,
                wing * 0.85,
                color,
                thickness,
                bgra,
                width,
                height,
                origin,
                clip,
            );
            draw_end_bar(
                start, ux, uy, wing, color, thickness, bgra, width, height, origin, clip,
            );
            draw_end_bar(
                end, ux, uy, wing, color, thickness, bgra, width, height, origin, clip,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_open_arrowhead(
    tip: PhysicalPoint,
    ux: f32,
    uy: f32,
    head: f32,
    wing: f32,
    color: Rgba,
    thickness: f32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let bx = tip.x as f32 - ux * head;
    let by = tip.y as f32 - uy * head;
    let left = PhysicalPoint::new(
        (bx - uy * wing).round() as i32,
        (by + ux * wing).round() as i32,
    );
    let right = PhysicalPoint::new(
        (bx + uy * wing).round() as i32,
        (by - ux * wing).round() as i32,
    );
    draw_segment(
        tip, left, color, thickness, bgra, width, height, origin, clip,
    );
    draw_segment(
        tip, right, color, thickness, bgra, width, height, origin, clip,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_end_bar(
    pt: PhysicalPoint,
    ux: f32,
    uy: f32,
    half_len: f32,
    color: Rgba,
    thickness: f32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let a = PhysicalPoint::new(
        (pt.x as f32 - uy * half_len).round() as i32,
        (pt.y as f32 + ux * half_len).round() as i32,
    );
    let b = PhysicalPoint::new(
        (pt.x as f32 + uy * half_len).round() as i32,
        (pt.y as f32 - ux * half_len).round() as i32,
    );
    draw_segment(a, b, color, thickness, bgra, width, height, origin, clip);
}

#[allow(clippy::too_many_arguments)]
fn draw_filled_arrowhead(
    tip: PhysicalPoint,
    ux: f32,
    uy: f32,
    head: f32,
    wing: f32,
    color: Rgba,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let tx = (tip.x - origin.x) as f32;
    let ty = (tip.y - origin.y) as f32;
    let bx = tx - ux * head;
    let by = ty - uy * head;
    let lx = bx - uy * wing;
    let ly = by + ux * wing;
    let rx = bx + uy * wing;
    let ry = by - ux * wing;

    let x0 = tx.min(lx).min(rx).floor() as i32 - 1;
    let y0 = ty.min(ly).min(ry).floor() as i32 - 1;
    let x1 = tx.max(lx).max(rx).ceil() as i32 + 1;
    let y1 = ty.max(ly).max(ry).ceil() as i32 + 1;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let s1 = edge_fn(tx, ty, lx, ly, fx, fy);
            let s2 = edge_fn(lx, ly, rx, ry, fx, fy);
            let s3 = edge_fn(rx, ry, tx, ty, fx, fy);
            let inside =
                (s1 >= 0.0 && s2 >= 0.0 && s3 >= 0.0) || (s1 <= 0.0 && s2 <= 0.0 && s3 <= 0.0);
            if inside {
                put_pixel(bgra, width, height, px, py, color, 1.0, clip, origin);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tapered_shaft(
    a: PhysicalPoint,
    b: PhysicalPoint,
    w_start: f32,
    w_end: f32,
    color: Rgba,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let ax = (a.x - origin.x) as f32;
    let ay = (a.y - origin.y) as f32;
    let bx = (b.x - origin.x) as f32;
    let by = (b.y - origin.y) as f32;
    let max_r = w_start.max(w_end) * 0.5 + 2.0;
    let x0 = (ax.min(bx) - max_r).floor() as i32;
    let y0 = (ay.min(by) - max_r).floor() as i32;
    let x1 = (ax.max(bx) + max_r).ceil() as i32;
    let y1 = (ay.max(by) + max_r).ceil() as i32;
    let vx = bx - ax;
    let vy = by - ay;
    let len_sq = vx * vx + vy * vy;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let t = if len_sq > 0.0001 {
                (((fx - ax) * vx + (fy - ay) * vy) / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let half = (w_start + (w_end - w_start) * t) * 0.5;
            let dist = (fx - (ax + vx * t)).hypot(fy - (ay + vy * t)) - half;
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                put_pixel(bgra, width, height, px, py, color, cov, clip, origin);
            }
        }
    }
}

#[inline]
fn edge_fn(ax: f32, ay: f32, bx: f32, by: f32, px: f32, py: f32) -> f32 {
    (px - ax) * (by - ay) - (py - ay) * (bx - ax)
}

#[allow(clippy::too_many_arguments)]
fn draw_mosaic_annotation(
    mode: StrokeMode,
    rect: PhysicalRect,
    points: &[PhysicalPoint],
    brush_radius: f32,
    effect: MosaicEffect,
    strength: u32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    match mode {
        StrokeMode::Rect => match effect {
            MosaicEffect::Pixelate => {
                draw_mosaic_rect(rect, strength, bgra, width, height, origin, clip)
            }
            MosaicEffect::Blur => draw_blur_rect(rect, strength, bgra, width, height, origin, clip),
        },
        StrokeMode::Brush => {
            let r = brush_radius.round().max(4.0) as i32;
            for &pt in points {
                let area = PhysicalRect::new(pt.x - r, pt.y - r, (r * 2) as u32, (r * 2) as u32);
                match effect {
                    MosaicEffect::Pixelate => {
                        draw_mosaic_rect(area, strength, bgra, width, height, origin, clip)
                    }
                    MosaicEffect::Blur => draw_blur_rect(
                        area,
                        (strength / 2).max(4),
                        bgra,
                        width,
                        height,
                        origin,
                        clip,
                    ),
                }
            }
        }
    }
}

fn draw_mosaic_rect(
    rect: PhysicalRect,
    block_size: u32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let bs = block_size.max(4) as i32;
    let mut r = rect;
    if let Some(cl) = clip {
        let Some(inter) = r.intersect(&cl) else {
            return;
        };
        r = inter;
    }
    let lx0 = (r.x - origin.x).max(0);
    let ly0 = (r.y - origin.y).max(0);
    let lx1 = (r.right() - origin.x).min(width as i32);
    let ly1 = (r.bottom() - origin.y).min(height as i32);
    if lx1 <= lx0 || ly1 <= ly0 {
        return;
    }

    let mut by = ly0;
    while by < ly1 {
        let ey = (by + bs).min(ly1);
        let mut bx = lx0;
        while bx < lx1 {
            let ex = (bx + bs).min(lx1);
            let (mut sb, mut sg, mut sr) = (0u32, 0u32, 0u32);
            for py in by..ey {
                for px in bx..ex {
                    let idx = (py as usize * width + px as usize) * 4;
                    sb += bgra[idx] as u32;
                    sg += bgra[idx + 1] as u32;
                    sr += bgra[idx + 2] as u32;
                }
            }
            let cnt = ((ey - by) * (ex - bx)) as u32;
            let c = [(sb / cnt) as u8, (sg / cnt) as u8, (sr / cnt) as u8, 255];
            for py in by..ey {
                for px in bx..ex {
                    let idx = (py as usize * width + px as usize) * 4;
                    bgra[idx..idx + 4].copy_from_slice(&c);
                }
            }
            bx = ex;
        }
        by = ey;
    }
}

/// 快速可分离二维盒式滤波（近似高斯模糊），用于打码保护敏感内容。
fn draw_blur_rect(
    rect: PhysicalRect,
    strength: u32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let mut r = rect;
    if let Some(cl) = clip {
        let Some(inter) = r.intersect(&cl) else {
            return;
        };
        r = inter;
    }
    let lx0 = (r.x - origin.x).max(0) as usize;
    let ly0 = (r.y - origin.y).max(0) as usize;
    let lx1 = (r.right() - origin.x).min(width as i32).max(0) as usize;
    let ly1 = (r.bottom() - origin.y).min(height as i32).max(0) as usize;
    if lx1 <= lx0 + 1 || ly1 <= ly0 + 1 {
        return;
    }

    let rw = lx1 - lx0;
    let rh = ly1 - ly0;
    let rad = (strength / 2).clamp(2, 18) as usize;
    let mut temp = vec![0u8; rw * rh * 4];

    // 水平方向模糊
    for y in 0..rh {
        let row = (ly0 + y) * width;
        for x in 0..rw {
            let x0 = x.saturating_sub(rad);
            let x1 = (x + rad + 1).min(rw);
            let (mut sb, mut sg, mut sr) = (0u32, 0u32, 0u32);
            for sx in x0..x1 {
                let idx = (row + lx0 + sx) * 4;
                sb += bgra[idx] as u32;
                sg += bgra[idx + 1] as u32;
                sr += bgra[idx + 2] as u32;
            }
            let cnt = (x1 - x0) as u32;
            let dst = (y * rw + x) * 4;
            temp[dst] = (sb / cnt) as u8;
            temp[dst + 1] = (sg / cnt) as u8;
            temp[dst + 2] = (sr / cnt) as u8;
            temp[dst + 3] = 255;
        }
    }

    // 垂直方向模糊并回写
    for y in 0..rh {
        let y0 = y.saturating_sub(rad);
        let y1 = (y + rad + 1).min(rh);
        let cnt = (y1 - y0) as u32;
        for x in 0..rw {
            let (mut sb, mut sg, mut sr) = (0u32, 0u32, 0u32);
            for sy in y0..y1 {
                let idx = (sy * rw + x) * 4;
                sb += temp[idx] as u32;
                sg += temp[idx + 1] as u32;
                sr += temp[idx + 2] as u32;
            }
            let dst = ((ly0 + y) * width + lx0 + x) * 4;
            bgra[dst] = (sb / cnt) as u8;
            bgra[dst + 1] = (sg / cnt) as u8;
            bgra[dst + 2] = (sr / cnt) as u8;
            bgra[dst + 3] = 255;
        }
    }
}

/// 借助 Win32 ClearType 离屏渲染中文/英文/罗马数字文本，再按亮度遮罩合成到 BGRA 缓冲。
#[allow(clippy::too_many_arguments)]
fn draw_text_label(
    pos: PhysicalPoint,
    text: &str,
    color: Rgba,
    font_size: u32,
    bold: bool,
    italic: bool,
    outline: bool,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    if text.is_empty() {
        return;
    }
    let Some((mask, mw, mh)) = rasterize_gdi_text_mask(text, font_size as i32, bold, italic, false)
    else {
        return;
    };
    let lx = pos.x - origin.x;
    let ly = pos.y - origin.y;

    if outline {
        let halo = if color == WHITE {
            Rgba::new(0x18, 0x1A, 0x20, 0xCC)
        } else {
            Rgba::new(0xFF, 0xFF, 0xFF, 0xD8)
        };
        for &(ox, oy) in &[(-1, 0), (1, 0), (0, -1), (0, 1)] {
            blit_mask(
                &mask,
                mw,
                mh,
                lx + ox,
                ly + oy,
                halo,
                bgra,
                width,
                height,
                clip,
                origin,
            );
        }
    }
    blit_mask(
        &mask, mw, mh, lx, ly, color, bgra, width, height, clip, origin,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_centered_gdi_text(
    center: PhysicalPoint,
    text: &str,
    circle_size: u32,
    color: Rgba,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let char_count = text.chars().count().max(1) as f32;
    let font_px = ((circle_size as f32 * 0.56) / (1.0 + (char_count - 1.0) * 0.32))
        .round()
        .clamp(11.0, 48.0) as i32;
    let Some((mask, mw, mh)) = rasterize_gdi_text_mask(text, font_px, true, false, true) else {
        return;
    };
    let lx = center.x - origin.x - mw as i32 / 2;
    let ly = center.y - origin.y - mh as i32 / 2;
    blit_mask(
        &mask, mw, mh, lx, ly, color, bgra, width, height, clip, origin,
    );
}

fn rasterize_gdi_text_mask(
    text: &str,
    font_px: i32,
    bold: bool,
    italic: bool,
    centered: bool,
) -> Option<(Vec<u8>, usize, usize)> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return None;
    }

    unsafe {
        let dc = CreateCompatibleDC(HDC::default());
        if dc.is_invalid() {
            return None;
        }
        let font = CreateFontW(
            -font_px,
            0,
            0,
            0,
            if bold { FW_BOLD.0 } else { FW_NORMAL.0 } as i32,
            u32::from(italic),
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
            w!("Microsoft YaHei UI"),
        );
        let prev_font = SelectObject(dc, font);

        let mut measure = RECT::default();
        let flags = DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP;
        DrawTextW(dc, &mut wide, &mut measure, flags | DT_CALCRECT);
        let w = (measure.right - measure.left + 8).clamp(4, 2048);
        let h = (measure.bottom - measure.top + 4).clamp(4, 512);

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits = null_mut();
        let result = if let Ok(bmp) = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        {
            let prev_bmp = SelectObject(dc, bmp);
            let slice = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
            slice.fill(0);

            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x00FF_FFFF));
            let mut draw_rc = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            let align = if centered {
                DT_CENTER | DT_VCENTER
            } else {
                DT_LEFT
            };
            DrawTextW(dc, &mut wide, &mut draw_rc, flags | align);

            let mut mask = vec![0u8; (w * h) as usize];
            for (dst, &[b, g, r, _]) in mask.iter_mut().zip(slice.as_chunks::<4>().0.iter()) {
                *dst = r.max(g).max(b);
            }

            SelectObject(dc, prev_bmp);
            let _ = DeleteObject(bmp);
            Some((mask, w as usize, h as usize))
        } else {
            None
        };

        SelectObject(dc, prev_font);
        let _ = DeleteObject(font);
        let _ = DeleteDC(dc);
        result
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_mask(
    mask: &[u8],
    mw: usize,
    mh: usize,
    lx: i32,
    ly: i32,
    color: Rgba,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    clip: Option<PhysicalRect>,
    origin: PhysicalPoint,
) {
    for y in 0..mh {
        for x in 0..mw {
            let alpha = mask[y * mw + x];
            if alpha > 0 {
                put_pixel(
                    bgra,
                    width,
                    height,
                    lx + x as i32,
                    ly + y as i32,
                    color,
                    alpha as f32 / 255.0,
                    clip,
                    origin,
                );
            }
        }
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn put_pixel(
    bgra: &mut [u8],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    c: Rgba,
    alpha_scale: f32,
    clip: Option<PhysicalRect>,
    origin: PhysicalPoint,
) {
    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
        return;
    }
    if let Some(cl) = clip {
        if !cl.contains(PhysicalPoint::new(origin.x + x, origin.y + y)) {
            return;
        }
    }
    let a = ((c.a as f32) * alpha_scale).round().clamp(0.0, 255.0) as u32;
    if a == 0 {
        return;
    }
    let idx = (y as usize * width + x as usize) * 4;
    if a == 255 {
        bgra[idx] = c.b;
        bgra[idx + 1] = c.g;
        bgra[idx + 2] = c.r;
        bgra[idx + 3] = 255;
    } else {
        let inv = 255 - a;
        bgra[idx] = ((c.b as u32 * a + bgra[idx] as u32 * inv) / 255) as u8;
        bgra[idx + 1] = ((c.g as u32 * a + bgra[idx + 1] as u32 * inv) / 255) as u8;
        bgra[idx + 2] = ((c.r as u32 * a + bgra[idx + 2] as u32 * inv) / 255) as u8;
        bgra[idx + 3] = 255;
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_circle_clipped(
    bgra: &mut [u8],
    width: usize,
    height: usize,
    cx: f32,
    cy: f32,
    r: f32,
    c: Rgba,
    clip: Option<PhysicalRect>,
    origin: PhysicalPoint,
) {
    let x0 = (cx - r - 1.0).floor() as i32;
    let y0 = (cy - r - 1.0).floor() as i32;
    let x1 = (cx + r + 1.0).ceil() as i32;
    let y1 = (cy + r + 1.0).ceil() as i32;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let d = (px as f32 + 0.5 - cx).hypot(py as f32 + 0.5 - cy) - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                put_pixel(bgra, width, height, px, py, c, cov, clip, origin);
            }
        }
    }
}

/// 按给定虚线模式沿线段切分绘制，返回末端累计相位供折线/矩形连续衔接。
#[allow(clippy::too_many_arguments)]
fn draw_styled_segment(
    a: PhysicalPoint,
    b: PhysicalPoint,
    color: Rgba,
    thickness: f32,
    style: LineStyle,
    start_phase: f32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) -> f32 {
    let pattern = style.pattern();
    let dx = (b.x - a.x) as f32;
    let dy = (b.y - a.y) as f32;
    let seg_len = dx.hypot(dy);
    if seg_len < 0.5 {
        return start_phase;
    }
    if pattern.is_empty() {
        draw_segment(a, b, color, thickness, bgra, width, height, origin, clip);
        return start_phase + seg_len;
    }

    let unit = thickness.max(2.0);
    let period: f32 = pattern.iter().sum::<f32>() * unit;
    let ux = dx / seg_len;
    let uy = dy / seg_len;

    let mut pos = 0.0f32;
    while pos < seg_len {
        let mut p = (start_phase + pos).rem_euclid(period);
        let mut draw = true;
        let mut rem_in_run = period;
        for &mult in pattern {
            let run_len = mult * unit;
            if p < run_len {
                rem_in_run = run_len - p;
                break;
            }
            p -= run_len;
            draw = !draw;
        }

        let step = rem_in_run.min(seg_len - pos).max(0.5);
        if draw {
            let p0 = PhysicalPoint::new(
                (a.x as f32 + ux * pos).round() as i32,
                (a.y as f32 + uy * pos).round() as i32,
            );
            let p1 = PhysicalPoint::new(
                (a.x as f32 + ux * (pos + step)).round() as i32,
                (a.y as f32 + uy * (pos + step)).round() as i32,
            );
            draw_segment(p0, p1, color, thickness, bgra, width, height, origin, clip);
        }
        pos += step;
    }

    start_phase + seg_len
}

#[allow(clippy::too_many_arguments)]
fn draw_segment(
    a: PhysicalPoint,
    b: PhysicalPoint,
    color: Rgba,
    thickness: f32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let ax = (a.x - origin.x) as f32;
    let ay = (a.y - origin.y) as f32;
    let bx = (b.x - origin.x) as f32;
    let by = (b.y - origin.y) as f32;
    let half = thickness * 0.5;
    let x0 = (ax.min(bx) - half - 2.0).floor() as i32;
    let y0 = (ay.min(by) - half - 2.0).floor() as i32;
    let x1 = (ax.max(bx) + half + 2.0).ceil() as i32;
    let y1 = (ay.max(by) + half + 2.0).ceil() as i32;
    let vx = bx - ax;
    let vy = by - ay;
    let len_sq = vx * vx + vy * vy;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let t = if len_sq > 0.0001 {
                (((fx - ax) * vx + (fy - ay) * vy) / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let dist = (fx - (ax + vx * t)).hypot(fy - (ay + vy * t)) - half;
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                put_pixel(bgra, width, height, px, py, color, cov, clip, origin);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_ellipse(
    rect: PhysicalRect,
    color: Rgba,
    thickness: f32,
    style: LineStyle,
    filled: bool,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let rx = (rect.width as f32 * 0.5).max(1.0);
    let ry = (rect.height as f32 * 0.5).max(1.0);
    let cx = rect.x as f32 + rx;
    let cy = rect.y as f32 + ry;

    if filled || style == LineStyle::Solid {
        let lcx = cx - origin.x as f32;
        let lcy = cy - origin.y as f32;
        let half = thickness * 0.5;
        let pad = if filled { 2.0 } else { half + 2.0 };
        let x0 = (lcx - rx - pad).floor() as i32;
        let y0 = (lcy - ry - pad).floor() as i32;
        let x1 = (lcx + rx + pad).ceil() as i32;
        let y1 = (lcy + ry + pad).ceil() as i32;

        for py in y0..=y1 {
            for px in x0..=x1 {
                let nx = (px as f32 + 0.5 - lcx) / rx;
                let ny = (py as f32 + 0.5 - lcy) / ry;
                let norm = nx.hypot(ny);
                if norm < 0.0001 {
                    if filled {
                        put_pixel(bgra, width, height, px, py, color, 1.0, clip, origin);
                    }
                    continue;
                }
                let gx = nx / rx;
                let gy = ny / ry;
                let signed = (norm - 1.0) / gx.hypot(gy);
                let cov = if filled {
                    (0.5 - signed).clamp(0.0, 1.0)
                } else {
                    (half + 0.5 - signed.abs()).clamp(0.0, 1.0)
                };
                if cov > 0.0 {
                    put_pixel(bgra, width, height, px, py, color, cov, clip, origin);
                }
            }
        }
        return;
    }

    let steps = ((rx + ry) * 0.6).clamp(36.0, 180.0) as usize;
    let mut phase = 0.0f32;
    let mut prev = PhysicalPoint::new((cx + rx).round() as i32, cy.round() as i32);
    for i in 1..=steps {
        let theta = std::f32::consts::TAU * (i as f32 / steps as f32);
        let next = PhysicalPoint::new(
            (cx + theta.cos() * rx).round() as i32,
            (cy + theta.sin() * ry).round() as i32,
        );
        phase = draw_styled_segment(
            prev, next, color, thickness, style, phase, bgra, width, height, origin, clip,
        );
        prev = next;
    }
}

fn dist_to_segment(pt: PhysicalPoint, a: PhysicalPoint, b: PhysicalPoint) -> f32 {
    let ax = a.x as f32;
    let ay = a.y as f32;
    let bx = b.x as f32;
    let by = b.y as f32;
    let vx = bx - ax;
    let vy = by - ay;
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq > 0.0001 {
        (((pt.x as f32 - ax) * vx + (pt.y as f32 - ay) * vy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (pt.x as f32 - (ax + vx * t)).hypot(pt.y as f32 - (ay + vy * t))
}

fn to_roman(mut n: u32) -> String {
    const TABLE: &[(u32, &str)] = &[
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for &(v, sym) in TABLE {
        while n >= v {
            out.push_str(sym);
            n -= v;
        }
    }
    out
}

fn to_alpha(n: u32, base: u8) -> String {
    let idx = (n - 1) % 26;
    ((base + idx as u8) as char).to_string()
}

fn to_chinese(n: u32) -> String {
    const DIGITS: &[&str] = &["", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    if n < 10 {
        return DIGITS[n as usize].into();
    }
    if n < 20 {
        return format!("十{}", DIGITS[(n - 10) as usize]);
    }
    if n < 100 {
        return format!(
            "{}十{}",
            DIGITS[(n / 10) as usize],
            DIGITS[(n % 10) as usize]
        );
    }
    n.to_string()
}
