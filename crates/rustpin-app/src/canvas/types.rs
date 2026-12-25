//! 标注画布图元数据模型、工具与样式枚举定义。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use super::dist_to_quad_bezier;
use super::draw::{dist_to_segment, quad_bezier_bounds, to_alpha, to_chinese, to_roman};
pub(super) const DEFAULT_COLOR: Rgba = Rgba::new(0xD9, 0x4B, 0x38, 0xFF);
pub(super) const DEFAULT_WATERMARK_COLOR: Rgba = Rgba::new(0x88, 0x90, 0x9E, 0xFF);
pub(super) const WHITE: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0xFF);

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
    Polyline,
    Text,
    Watermark,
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
    pub anchor: PhysicalPoint,
    pub pos: PhysicalPoint,
    pub text: String,
    pub color: Rgba,
    pub font_size: u32,
    pub bold: bool,
    pub italic: bool,
    pub outline: bool,
}

pub(super) fn compute_text_edit_pos(
    anchor: PhysicalPoint,
    font_size: u32,
    bold: bool,
    italic: bool,
) -> PhysicalPoint {
    let (ox, oy) = crate::text::measure_text_caret_offset(font_size as i32, bold, italic);
    PhysicalPoint::new(anchor.x - ox, anchor.y - oy)
}

#[derive(Debug, Clone)]
pub struct PolylineDraft {
    pub points: Vec<PhysicalPoint>,
    pub preview: PhysicalPoint,
    pub color: Rgba,
    pub thickness: f32,
    pub line_style: LineStyle,
    pub dragging_segment: bool,
    pub drag_start: PhysicalPoint,
}

/// 马赛克/模糊标注上的局部擦除挖空区域（支持框选矩形与画笔连续轨迹）。
#[derive(Debug, Clone)]
pub enum MosaicCutout {
    Rect(PhysicalRect),
    Brush {
        points: Vec<PhysicalPoint>,
        radius: f32,
    },
}

impl MosaicCutout {
    pub(super) fn bounds(&self) -> PhysicalRect {
        match self {
            Self::Rect(r) => *r,
            Self::Brush { points, radius } => {
                let Some(&first) = points.first() else {
                    return PhysicalRect::default();
                };
                let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x, first.y);
                for p in &points[1..] {
                    x0 = x0.min(p.x);
                    y0 = y0.min(p.y);
                    x1 = x1.max(p.x);
                    y1 = y1.max(p.y);
                }
                let pad = radius.ceil().max(1.0) as i32 + 1;
                PhysicalRect::new(
                    x0 - pad,
                    y0 - pad,
                    (x1 - x0 + pad * 2 + 1).max(0) as u32,
                    (y1 - y0 + pad * 2 + 1).max(0) as u32,
                )
            }
        }
    }

    pub(super) fn translate(&mut self, dx: i32, dy: i32) {
        match self {
            Self::Rect(r) => *r = r.translated(dx, dy),
            Self::Brush { points, .. } => {
                for p in points {
                    *p = PhysicalPoint::new(p.x + dx, p.y + dy);
                }
            }
        }
    }
}

/// 计算马赛克标注的完整像素包围盒（与光栅化时的方块画笔尺寸保持一致）。
pub(super) fn mosaic_bounds(
    mode: StrokeMode,
    rect: PhysicalRect,
    points: &[PhysicalPoint],
    brush_radius: f32,
) -> Option<PhysicalRect> {
    match mode {
        StrokeMode::Rect => (rect.width > 0 && rect.height > 0).then_some(rect),
        StrokeMode::Brush => {
            let &first = points.first()?;
            let r = brush_radius.round().max(4.0) as i32;
            let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x, first.y);
            for p in &points[1..] {
                x0 = x0.min(p.x);
                y0 = y0.min(p.y);
                x1 = x1.max(p.x);
                y1 = y1.max(p.y);
            }
            Some(PhysicalRect::new(
                x0 - r,
                y0 - r,
                (x1 - x0 + r * 2).max(0) as u32,
                (y1 - y0 + r * 2).max(0) as u32,
            ))
        }
    }
}

#[inline]
pub(super) fn rect_covers(outer: PhysicalRect, inner: PhysicalRect) -> bool {
    outer.width > 0
        && outer.height > 0
        && outer.x <= inner.x
        && outer.y <= inner.y
        && outer.right() >= inner.right()
        && outer.bottom() >= inner.bottom()
}

#[derive(Debug, Clone)]
pub(super) enum UndoOp {
    AddItem,
    ReplaceItems {
        items: Vec<Annotation>,
        next_step: u32,
    },
}

#[derive(Debug, Clone)]
pub(super) struct EraserStroke {
    pub(super) prev_items: Vec<Annotation>,
    pub(super) prev_next_step: u32,
    pub(super) last_pt: PhysicalPoint,
    pub(super) modified: bool,
    /// 当前拖动过程中每个马赛克图元已追加的活跃画笔挖空索引 `(item_idx, cutout_idx)`。
    pub(super) active_cutouts: Vec<(usize, usize)>,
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
        control: Option<PhysicalPoint>,
        color: Rgba,
        thickness: f32,
        style: ArrowStyle,
    },
    Polyline {
        points: Vec<PhysicalPoint>,
        /// 与每条相邻线段一一对应的二次贝塞尔控制点（`None` 表示笔直直线，`Some` 表示拖拽弯曲后的平滑曲线）。
        controls: Vec<Option<PhysicalPoint>>,
        color: Rgba,
        thickness: f32,
        line_style: LineStyle,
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
        cutouts: Vec<MosaicCutout>,
    },
    Watermark {
        text: String,
        color: Rgba,
        font_size: u32,
        opacity: u8,
        angle_deg: i32,
        spacing: u32,
        offset_x: i32,
        offset_y: i32,
    },
}

impl Annotation {
    pub(super) fn hit_test(&self, pt: PhysicalPoint, radius: f32) -> bool {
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
            Self::Arrow {
                start,
                end,
                control,
                ..
            } => dist_to_quad_bezier(pt, *start, *control, *end) <= radius.max(10.0),
            Self::Polyline {
                points, controls, ..
            } => points.windows(2).enumerate().any(|(idx, w)| {
                let ctrl = controls.get(idx).copied().flatten();
                dist_to_quad_bezier(pt, w[0], ctrl, w[1]) <= radius.max(10.0)
            }),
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
            Self::Watermark { .. } => false,
        }
    }

    pub(super) fn intersects_rect(&self, area: PhysicalRect) -> bool {
        match self {
            Self::Shape { rect, .. } => rect.intersect(&area).is_some(),
            Self::Mosaic {
                mode, rect, points, ..
            } => match mode {
                StrokeMode::Rect => rect.intersect(&area).is_some(),
                StrokeMode::Brush => points.iter().any(|&p| area.contains(p)),
            },
            Self::Arrow {
                start,
                end,
                control,
                ..
            } => quad_bezier_bounds(*start, *control, *end)
                .intersect(&area)
                .is_some(),
            Self::Polyline {
                points, controls, ..
            } => {
                points.windows(2).enumerate().any(|(idx, w)| {
                    let ctrl = controls.get(idx).copied().flatten();
                    quad_bezier_bounds(w[0], ctrl, w[1])
                        .intersect(&area)
                        .is_some()
                }) || points.iter().any(|&p| area.contains(p))
            }
            Self::Pen { points, .. } => points.iter().any(|&p| area.contains(p)),
            Self::Text { pos, .. } => area.contains(*pos),
            Self::Step { center, size, .. } => {
                let r = (*size / 2) as i32;
                PhysicalRect::new(center.x - r, center.y - r, *size, *size)
                    .intersect(&area)
                    .is_some()
            }
            Self::Watermark { .. } => false,
        }
    }
}
