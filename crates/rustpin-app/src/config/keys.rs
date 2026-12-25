//! 配置 TOML 字符串转义、主题色校验与标注枚举 key 互转辅助函数。

use rustpin_core::Rgba;

use crate::canvas::{ArrowStyle, LineStyle, MosaicEffect, ShapeKind, StepFormat, StrokeMode};
pub(super) fn escape_toml(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

pub(super) fn unescape_toml(raw: &str) -> String {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed);
    inner.replace("\\\"", "\"").replace("\\\\", "\\")
}

/// 校验配置中的主题色，坏值回退默认蓝或浅灰，避免手改配置后界面丢失颜色。
pub fn normalize_theme_color(raw: &str, fallback: &str) -> String {
    parse_theme_color(&unescape_toml(raw))
        .map(format_hex_rgb)
        .unwrap_or_else(|| fallback.into())
}
pub(super) fn format_hex_rgb(c: Rgba) -> String {
    if c.a == 255 {
        format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
    } else {
        format!("#{:02X}{:02X}{:02X}{:02X}", c.r, c.g, c.b, c.a)
    }
}

pub fn parse_theme_color(s: &str) -> Option<Rgba> {
    let hex = s.trim().strip_prefix('#')?;
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Rgba::new(r, g, b, 255))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some(Rgba::new(r, g, b, a))
        }
        _ => None,
    }
}

pub(super) const fn shape_kind_key(k: ShapeKind) -> &'static str {
    match k {
        ShapeKind::Rect => "rect",
        ShapeKind::Ellipse => "ellipse",
    }
}

pub(super) fn parse_shape_kind(s: &str) -> ShapeKind {
    match s {
        "ellipse" => ShapeKind::Ellipse,
        _ => ShapeKind::Rect,
    }
}

pub(super) const fn line_style_key(s: LineStyle) -> &'static str {
    match s {
        LineStyle::Solid => "solid",
        LineStyle::Dash => "dash",
        LineStyle::Dot => "dot",
        LineStyle::DashDot => "dash_dot",
        LineStyle::DashDotDot => "dash_dot_dot",
    }
}

pub(super) fn parse_line_style(s: &str) -> LineStyle {
    match s {
        "dash" => LineStyle::Dash,
        "dot" => LineStyle::Dot,
        "dash_dot" => LineStyle::DashDot,
        "dash_dot_dot" => LineStyle::DashDotDot,
        _ => LineStyle::Solid,
    }
}

pub(super) const fn arrow_style_key(s: ArrowStyle) -> &'static str {
    match s {
        ArrowStyle::OpenSingle => "open_single",
        ArrowStyle::OpenDouble => "open_double",
        ArrowStyle::FilledSingle => "filled_single",
        ArrowStyle::FilledDouble => "filled_double",
        ArrowStyle::Tapered => "tapered",
        ArrowStyle::TaperedHollow => "tapered_hollow",
        ArrowStyle::Dimension => "dimension",
        ArrowStyle::DimensionArrow => "dimension_arrow",
    }
}

pub(super) fn parse_arrow_style(s: &str) -> ArrowStyle {
    match s {
        "open_double" => ArrowStyle::OpenDouble,
        "filled_single" => ArrowStyle::FilledSingle,
        "filled_double" => ArrowStyle::FilledDouble,
        "tapered" => ArrowStyle::Tapered,
        "tapered_hollow" => ArrowStyle::TaperedHollow,
        "dimension" => ArrowStyle::Dimension,
        "dimension_arrow" => ArrowStyle::DimensionArrow,
        _ => ArrowStyle::OpenSingle,
    }
}

pub(super) const fn step_format_key(f: StepFormat) -> &'static str {
    match f {
        StepFormat::Arabic => "arabic",
        StepFormat::Roman => "roman",
        StepFormat::LowerAlpha => "lower_alpha",
        StepFormat::UpperAlpha => "upper_alpha",
        StepFormat::Chinese => "chinese",
    }
}

pub(super) fn parse_step_format(s: &str) -> StepFormat {
    match s {
        "roman" => StepFormat::Roman,
        "lower_alpha" => StepFormat::LowerAlpha,
        "upper_alpha" => StepFormat::UpperAlpha,
        "chinese" => StepFormat::Chinese,
        _ => StepFormat::Arabic,
    }
}

pub(super) const fn stroke_mode_key(m: StrokeMode) -> &'static str {
    match m {
        StrokeMode::Rect => "rect",
        StrokeMode::Brush => "brush",
    }
}

pub(super) fn parse_stroke_mode(s: &str) -> StrokeMode {
    match s {
        "rect" => StrokeMode::Rect,
        _ => StrokeMode::Brush,
    }
}

pub(super) const fn mosaic_effect_key(e: MosaicEffect) -> &'static str {
    match e {
        MosaicEffect::Pixelate => "pixelate",
        MosaicEffect::Blur => "blur",
    }
}

pub(super) fn parse_mosaic_effect(s: &str) -> MosaicEffect {
    match s {
        "blur" => MosaicEffect::Blur,
        _ => MosaicEffect::Pixelate,
    }
}
