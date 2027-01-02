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

/// 荧光笔默认亮黄配色及 6 枚预设荧光色（参考 PixPin 高亮色盘）。
pub const DEFAULT_HIGHLIGHTER_COLOR: Rgba = Rgba::new(0xFF, 0xF2, 0x00, 0xFF);
pub const DEFAULT_SPOTLIGHT_OPACITY: u8 = 70;
pub const HIGHLIGHTER_PALETTE: [Rgba; 6] = [
    Rgba::new(0xFF, 0xF2, 0x00, 0xFF),
    Rgba::new(0x52, 0xF0, 0x72, 0xFF),
    Rgba::new(0xFF, 0xA7, 0x26, 0xFF),
    Rgba::new(0x40, 0xF0, 0xF5, 0xFF),
    Rgba::new(0x95, 0xA5, 0xFF, 0xFF),
    Rgba::new(0xFF, 0x96, 0xD6, 0xFF),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Shape,
    Spotlight,
    Pen,
    Highlighter,
    Arrow,
    Polyline,
    Text,
    Watermark,
    Step,
    Mosaic,
    Eraser,
}

/// 荧光笔混合模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendMode {
    /// 正片叠底（白底高亮、黑字保持纯黑锐利）。
    Multiply,
    /// 常规半透明叠加。
    Normal,
}

impl BlendMode {
    pub const ALL: [Self; 2] = [Self::Multiply, Self::Normal];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Multiply => "正片叠底",
            Self::Normal => "常规",
        }
    }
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
    TaperedHollow,
    Dimension,
    DimensionArrow,
}

impl ArrowStyle {
    pub const ALL: [Self; 8] = [
        Self::OpenSingle,
        Self::OpenDouble,
        Self::FilledSingle,
        Self::FilledDouble,
        Self::Tapered,
        Self::TaperedHollow,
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

/// 文本框内边距（文字排版区域相对虚线外框的留白，物理像素）。
pub const TEXT_BOX_PAD_X: i32 = 8;
pub const TEXT_BOX_PAD_Y: i32 = 6;
/// 文本框最小外框宽度（物理像素）。
pub const TEXT_BOX_MIN_WIDTH: u32 = 72;
/// 未显式传入选区边界时的默认文本最大换行宽度（物理像素）。
pub const TEXT_BOX_DEFAULT_MAX_WIDTH: u32 = 420;

/// 计算文本框内部可用于排版的物理像素宽度。
#[inline]
pub fn text_inner_wrap_width(max_width: u32) -> f32 {
    (max_width.max(TEXT_BOX_MIN_WIDTH) as i32 - TEXT_BOX_PAD_X * 2).max(24) as f32
}

/// 根据文字内容、字号、粗斜体与自动换行上限计算文本框外接矩形（与 Direct2D / Parley 渲染严格一致）。
#[allow(clippy::too_many_arguments)]
pub fn compute_text_box_rect(
    pos: PhysicalPoint,
    max_width: u32,
    fixed_width: bool,
    text: &str,
    font_size: u32,
    font_family: &str,
    bold: bool,
    italic: bool,
    with_caret: bool,
) -> PhysicalRect {
    let font_px = font_size.max(10) as f32;
    let eff_max = max_width.max(TEXT_BOX_MIN_WIDTH);
    let inner_max = text_inner_wrap_width(eff_max);
    let sample = if with_caret {
        format!("{text}|")
    } else if text.is_empty() {
        " ".to_string()
    } else if text.ends_with('\n') {
        format!("{text} ")
    } else {
        text.to_string()
    };
    let (tw, th) = crate::text::measure_canvas_text(
        &sample,
        font_px,
        font_family,
        bold,
        italic,
        Some(inner_max),
    );
    let min_h = (font_px * 1.32).ceil() as u32 + (TEXT_BOX_PAD_Y * 2) as u32;
    let box_h = (th.ceil() as u32 + (TEXT_BOX_PAD_Y * 2) as u32).max(min_h);
    let extra_italic = if italic {
        (font_px * 0.16).ceil() as u32
    } else {
        0
    };
    let box_w = if fixed_width {
        eff_max
    } else {
        let content_w = tw.ceil() as u32 + (TEXT_BOX_PAD_X * 2) as u32 + extra_italic + 4;
        content_w.clamp(TEXT_BOX_MIN_WIDTH, eff_max)
    };
    PhysicalRect::new(pos.x, pos.y, box_w, box_h)
}

#[derive(Debug, Clone)]
pub struct TextEdit {
    /// 文本框外框左上角（全局物理像素，与提交后坐标一致）。
    pub pos: PhysicalPoint,
    /// 当前允许的最大外框宽度（超出即自动换行，物理像素）。
    pub max_width: u32,
    /// 是否由用户拖拽框选或调节控点锁定固定宽度。
    pub fixed_width: bool,
    pub text: String,
    pub color: Rgba,
    pub font_size: u32,
    pub font_family: String,
    pub bold: bool,
    pub italic: bool,
    pub outline: bool,
    /// 二次编辑已有文字标注时记录其在 `items` 中的索引；新建时为 `None`。
    pub editing_index: Option<usize>,
}

impl TextEdit {
    pub fn box_rect(&self) -> PhysicalRect {
        compute_text_box_rect(
            self.pos,
            self.max_width,
            self.fixed_width,
            &self.text,
            self.font_size,
            &self.font_family,
            self.bold,
            self.italic,
            true,
        )
    }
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
    Spotlight {
        kind: ShapeKind,
        rect: PhysicalRect,
        opacity: u8,
        outlined: bool,
        thickness: f32,
        color: Rgba,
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
    Highlighter {
        mode: StrokeMode,
        rect: PhysicalRect,
        points: Vec<PhysicalPoint>,
        color: Rgba,
        thickness: f32,
        blend: BlendMode,
    },
    Text {
        pos: PhysicalPoint,
        max_width: u32,
        fixed_width: bool,
        text: String,
        color: Rgba,
        font_size: u32,
        font_family: String,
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
            Self::Shape { rect, .. } | Self::Spotlight { rect, .. } => {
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
            Self::Highlighter {
                mode,
                rect,
                points,
                thickness,
                ..
            } => match mode {
                StrokeMode::Rect => {
                    pt.x >= rect.x - pad
                        && pt.x <= rect.right() + pad
                        && pt.y >= rect.y - pad
                        && pt.y <= rect.bottom() + pad
                }
                StrokeMode::Brush => {
                    let r = (*thickness * 0.5).max(radius);
                    points
                        .windows(2)
                        .any(|w| dist_to_segment(pt, w[0], w[1]) <= r.max(10.0))
                        || points.first().is_some_and(|p| {
                            ((pt.x - p.x) as f32).hypot((pt.y - p.y) as f32) <= r.max(10.0)
                        })
                }
            },
            Self::Text {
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
                let rect = compute_text_box_rect(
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
                pt.x >= rect.x - pad
                    && pt.x <= rect.right() + pad
                    && pt.y >= rect.y - pad
                    && pt.y <= rect.bottom() + pad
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
            Self::Shape { rect, .. } | Self::Spotlight { rect, .. } => {
                rect.intersect(&area).is_some()
            }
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
            Self::Highlighter {
                mode, rect, points, ..
            } => match mode {
                StrokeMode::Rect => rect.intersect(&area).is_some(),
                StrokeMode::Brush => points.iter().any(|&p| area.contains(p)),
            },
            Self::Text {
                pos,
                max_width,
                fixed_width,
                text,
                font_size,
                font_family,
                bold,
                italic,
                ..
            } => compute_text_box_rect(
                *pos,
                *max_width,
                *fixed_width,
                text,
                *font_size,
                font_family,
                *bold,
                *italic,
                false,
            )
            .intersect(&area)
            .is_some(),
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
