//! 配置 TOML 字符串转义、主题色校验与标注枚举 key 互转辅助函数。

use rustpin_core::Rgba;

use crate::canvas::{ArrowStyle, LineStyle, MosaicEffect, ShapeKind, StepFormat, StrokeMode};

/// 常规成功/完成通知方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum NotificationMode {
    /// 静默通知：不展示常规成功/完成提示。
    Silent = 0,
    /// 轻量通知：临时将系统托盘图标替换为居中翠绿对勾。
    IconCheck = 1,
    /// 弹窗通知：保留原有顶部胶囊、右下角卡片与启动托盘气泡（默认，兼容旧版本）。
    #[default]
    Popup = 2,
}

impl NotificationMode {
    pub const fn as_key(self) -> &'static str {
        match self {
            Self::Silent => "silent",
            Self::IconCheck => "icon_check",
            Self::Popup => "popup",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s.trim() {
            "silent" => Self::Silent,
            "icon_check" => Self::IconCheck,
            _ => Self::Popup,
        }
    }

    pub const fn to_index(self) -> i32 {
        self as i32
    }

    pub const fn from_index(idx: i32) -> Self {
        match idx {
            0 => Self::Silent,
            1 => Self::IconCheck,
            _ => Self::Popup,
        }
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Silent,
            1 => Self::IconCheck,
            _ => Self::Popup,
        }
    }

    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

/// 历史记录自动保留时长。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum HistoryRetention {
    /// 保留最近 7 天。
    Days7 = 0,
    /// 保留最近 30 天。
    Days30 = 1,
    /// 永久保留（不按时间自动清理，默认兼容旧版本）。
    #[default]
    Forever = 2,
}

impl HistoryRetention {
    pub const fn as_key(self) -> &'static str {
        match self {
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::Forever => "forever",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s.trim() {
            "7d" => Self::Days7,
            "30d" => Self::Days30,
            _ => Self::Forever,
        }
    }

    pub const fn to_index(self) -> i32 {
        self as i32
    }

    pub const fn from_index(idx: i32) -> Self {
        match idx {
            0 => Self::Days7,
            1 => Self::Days30,
            _ => Self::Forever,
        }
    }

    /// 返回保留天数；`Forever` 返回 `None`。
    pub const fn days(self) -> Option<u64> {
        match self {
            Self::Days7 => Some(7),
            Self::Days30 => Some(30),
            Self::Forever => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Days7 => "7天",
            Self::Days30 => "30天",
            Self::Forever => "永久",
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_mode_key_and_index_roundtrip() {
        assert_eq!(NotificationMode::default(), NotificationMode::Popup);
        assert_eq!(
            NotificationMode::from_key("silent"),
            NotificationMode::Silent
        );
        assert_eq!(
            NotificationMode::from_key("icon_check"),
            NotificationMode::IconCheck
        );
        assert_eq!(NotificationMode::from_key("popup"), NotificationMode::Popup);
        assert_eq!(
            NotificationMode::from_key("unknown"),
            NotificationMode::Popup
        );

        for mode in [
            NotificationMode::Silent,
            NotificationMode::IconCheck,
            NotificationMode::Popup,
        ] {
            assert_eq!(NotificationMode::from_key(mode.as_key()), mode);
            assert_eq!(NotificationMode::from_index(mode.to_index()), mode);
            assert_eq!(NotificationMode::from_u8(mode.as_u8()), mode);
        }
    }
}
