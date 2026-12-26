//! 全局统一外观、语义色板与工具栏尺寸规范。
//!
//! 职责：
//! - 维护进程级单一外观状态（明暗模式、主强调色、表面中性色调、工具栏缩放与圆角/透明度）；
//! - 从单个主强调色与中性色预设自动派生协调的浅/深色语义色板，同时驱动原生绘制层（[`ThemePalette`]）
//!   与 Slint 全套窗口（[`SlintPaletteTokens`]）；
//! - 将用户配置的工具栏缩放倍率与圆角档位统一注入 [`ToolbarTheme`]，确保所有工具栏修改一处全局联动。

use std::sync::{OnceLock, RwLock};

use rustpin_core::Rgba;

/// 界面主题模式：`light` 浅色、`dark` 深色、`system` 跟随系统。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    Light,
    Dark,
    System,
}

impl ThemeMode {
    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "dark" => Self::Dark,
            "system" => Self::System,
            _ => Self::Light,
        }
    }
}

/// 界面表面中性色调预设。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SurfacePreset {
    /// 默认清灰：柔和中性灰白 / 炭灰。
    #[default]
    Neutral,
    /// 冷调蓝灰：微带科技感的蓝灰层次。
    Cool,
    /// 暖调纸感：偏暖米白 / 温润暖褐灰，长看更护眼。
    Warm,
    /// 极黑高对比：深色下采用 OLED 级纯黑底与更强边框对比，浅色保持纯净高亮白。
    Oled,
}

impl SurfacePreset {
    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "cool" => Self::Cool,
            "warm" => Self::Warm,
            "oled" => Self::Oled,
            _ => Self::Neutral,
        }
    }
}

/// 工具栏圆角风格档位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RadiusStyle {
    /// 硬朗（偏方正）。
    Sharp,
    /// 标准（默认 9px / 6px）。
    #[default]
    Standard,
    /// 圆润（柔和胶囊感）。
    Round,
}

impl RadiusStyle {
    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "sharp" => Self::Sharp,
            "round" => Self::Round,
            _ => Self::Standard,
        }
    }

    pub const fn as_key(self) -> &'static str {
        match self {
            Self::Sharp => "sharp",
            Self::Standard => "standard",
            Self::Round => "round",
        }
    }

    pub const fn to_index(self) -> i32 {
        match self {
            Self::Sharp => 0,
            Self::Standard => 1,
            Self::Round => 2,
        }
    }

    pub const fn from_index(idx: i32) -> Self {
        match idx {
            0 => Self::Sharp,
            2 => Self::Round,
            _ => Self::Standard,
        }
    }

    pub const fn bar_radius(self) -> f32 {
        match self {
            Self::Sharp => 0.0,
            Self::Standard => TOOLBAR_BAR_RADIUS,
            Self::Round => 13.0,
        }
    }

    pub const fn btn_radius(self) -> f32 {
        match self {
            Self::Sharp => 0.0,
            Self::Standard => TOOLBAR_BTN_RADIUS,
            Self::Round => 9.0,
        }
    }
}

pub const DEFAULT_ACCENT_HEX: &str = "#2589FF";
pub const MIN_TOOLBAR_SCALE: u16 = 80;
pub const MAX_TOOLBAR_SCALE: u16 = 135;
pub const DEFAULT_TOOLBAR_SCALE: u16 = 100;
pub const MIN_TOOLBAR_OPACITY: u8 = 80;
pub const MAX_TOOLBAR_OPACITY: u8 = 100;
pub const DEFAULT_TOOLBAR_OPACITY: u8 = 98;

/// 运行时生效的外观快照。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppearanceState {
    pub is_dark: bool,
    pub accent: Rgba,
    pub surface: SurfacePreset,
    pub toolbar_scale: u16,
    pub radius_style: RadiusStyle,
    pub toolbar_opacity: u8,
}

impl Default for AppearanceState {
    fn default() -> Self {
        Self {
            is_dark: false,
            accent: ACCENT,
            surface: SurfacePreset::Neutral,
            toolbar_scale: DEFAULT_TOOLBAR_SCALE,
            radius_style: RadiusStyle::Standard,
            toolbar_opacity: DEFAULT_TOOLBAR_OPACITY,
        }
    }
}

/// 面向面板、工具栏、弹窗、通知与输入框的语义化主题色板（由明暗基调 + 主强调色 + 中性色预设动态派生）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub is_dark: bool,
    /// 卡片、侧边栏、顶底栏、弹层主底色。
    pub surface: Rgba,
    /// 窗口内容画布底色。
    pub canvas: Rgba,
    /// 悬浮工具栏与提示气泡底色。
    pub toolbar_bg: Rgba,
    /// 悬停态浅底色。
    pub hover: Rgba,
    /// 激活/选中态柔和底色。
    pub active: Rgba,
    /// 卡片、分隔线、弹层外框色。
    pub border: Rgba,
    /// 控件（按钮/输入框/复选框）边界色。
    pub control_border: Rgba,
    /// 卡片内部行分隔线色。
    pub divider: Rgba,
    /// 主文本与主图标前景色。
    pub text: Rgba,
    /// 次级正文色。
    pub text_muted: Rgba,
    /// 辅助说明与占位文字色。
    pub text_hint: Rgba,
    /// 禁用态文字与图标色。
    pub text_disabled: Rgba,
    /// 提示气泡内快捷键胶囊底色。
    pub key_bg: Rgba,
    /// 工具栏抓手点阵色。
    pub grip: Rgba,
    /// 单行/多行输入控件底色。
    pub input_bg: Rgba,
    /// 只读路径预览槽底色。
    pub well_bg: Rgba,
    /// 聚焦输入框柔和外环光晕色。
    pub focus_ring: Rgba,
    /// 滚动条轨道悬停底色。
    pub scrollbar_track: Rgba,
    /// 滚动条滑块常态色。
    pub scrollbar_thumb: Rgba,
    /// 滚动条滑块悬停色。
    pub scrollbar_thumb_hover: Rgba,
    /// 滚动条滑块拖拽色。
    pub scrollbar_thumb_drag: Rgba,
    /// 成功提示胶囊底色。
    pub success_soft: Rgba,
    /// 成功提示文字色。
    pub success_text: Rgba,
    /// 警示提示胶囊底色。
    pub danger_soft: Rgba,
    /// 系统主强调色。
    pub accent: Rgba,
    /// 系统主强调色悬停态。
    pub accent_hover: Rgba,
    /// 系统主强调色半透明柔光。
    pub accent_soft: Rgba,
    /// 在当前底色上清晰可读的强调色文字（深色模式自动提亮、浅色高亮度色自动压深）。
    pub accent_text: Rgba,
    /// 阴影峰透明度（深色模式需更深以拉开层次）。
    pub shadow_peak_percent: u8,
}

/// 同步至 Slint 全局 `Palette` 的完整配色令牌。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlintPaletteTokens {
    pub is_dark: bool,
    pub bg_window: Rgba,
    pub bg_sidebar: Rgba,
    pub bg_card: Rgba,
    pub bg_toolbar: Rgba,
    pub bg_row_subtle: Rgba,
    pub bg_tag: Rgba,
    pub bg_tag_blue: Rgba,
    pub bg_nav_active: Rgba,
    pub bg_nav_hover: Rgba,
    pub bg_btn: Rgba,
    pub bg_btn_hover: Rgba,
    pub bg_plain_hover: Rgba,
    pub bg_tooltip: Rgba,
    pub bg_input: Rgba,
    pub border: Rgba,
    pub border_control: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub text_accent: Rgba,
    pub accent: Rgba,
    pub accent_hover: Rgba,
}

pub const LIGHT_PALETTE: ThemePalette = ThemePalette {
    is_dark: false,
    surface: Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
    canvas: Rgba::new(0xF5, 0xF6, 0xF8, 0xFF),
    toolbar_bg: Rgba::new(0xFF, 0xFF, 0xFF, 0xFA),
    hover: Rgba::new(0xEE, 0xF1, 0xF6, 0xFF),
    active: Rgba::new(0xE6, 0xF0, 0xFF, 0xFF),
    border: Rgba::new(0xE2, 0xE6, 0xED, 0xFF),
    control_border: Rgba::new(0xD8, 0xDE, 0xE8, 0xFF),
    divider: Rgba::new(0xEE, 0xF0, 0xF4, 0xFF),
    text: Rgba::new(0x1F, 0x23, 0x29, 0xFF),
    text_muted: Rgba::new(0x52, 0x5B, 0x6A, 0xFF),
    text_hint: Rgba::new(0x78, 0x82, 0x94, 0xFF),
    text_disabled: Rgba::new(0xC5, 0xCB, 0xD6, 0xFF),
    key_bg: Rgba::new(0xE2, 0xE4, 0xE9, 0xFF),
    grip: Rgba::new(0xC2, 0xC8, 0xD4, 0xFF),
    input_bg: Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
    well_bg: Rgba::new(0xF5, 0xF6, 0xF8, 0xFF),
    focus_ring: Rgba::new(0x25, 0x89, 0xFF, 0x33),
    scrollbar_track: Rgba::new(0xCB, 0xD5, 0xE1, 0x5C),
    scrollbar_thumb: Rgba::new(0x94, 0xA3, 0xB8, 0x8A),
    scrollbar_thumb_hover: Rgba::new(0x64, 0x74, 0x8B, 0xC8),
    scrollbar_thumb_drag: Rgba::new(0x47, 0x55, 0x69, 0xE0),
    success_soft: Rgba::new(0xE8, 0xF8, 0xEC, 0xFF),
    success_text: Rgba::new(0x1E, 0x8E, 0x3E, 0xFF),
    danger_soft: Rgba::new(0xFD, 0xEC, 0xEC, 0xFF),
    accent: Rgba::new(0x25, 0x89, 0xFF, 0xFF),
    accent_hover: Rgba::new(0x19, 0x76, 0xEB, 0xFF),
    accent_soft: Rgba::new(0x25, 0x89, 0xFF, 0x66),
    accent_text: Rgba::new(0x25, 0x89, 0xFF, 0xFF),
    shadow_peak_percent: 16,
};

pub const DARK_PALETTE: ThemePalette = ThemePalette {
    is_dark: true,
    surface: Rgba::new(0x22, 0x25, 0x2C, 0xFF),
    canvas: Rgba::new(0x18, 0x1A, 0x20, 0xFF),
    toolbar_bg: Rgba::new(0x24, 0x27, 0x2F, 0xF8),
    hover: Rgba::new(0x2E, 0x33, 0x3D, 0xFF),
    active: Rgba::new(0x23, 0x39, 0x5C, 0xFF),
    border: Rgba::new(0x34, 0x39, 0x45, 0xFF),
    control_border: Rgba::new(0x42, 0x48, 0x56, 0xFF),
    divider: Rgba::new(0x2C, 0x31, 0x3B, 0xFF),
    text: Rgba::new(0xED, 0xF0, 0xF5, 0xFF),
    text_muted: Rgba::new(0xA6, 0xAF, 0xBE, 0xFF),
    text_hint: Rgba::new(0x7E, 0x87, 0x98, 0xFF),
    text_disabled: Rgba::new(0x56, 0x5E, 0x6D, 0xFF),
    key_bg: Rgba::new(0x35, 0x3A, 0x46, 0xFF),
    grip: Rgba::new(0x5A, 0x62, 0x72, 0xFF),
    input_bg: Rgba::new(0x1B, 0x1E, 0x24, 0xFF),
    well_bg: Rgba::new(0x1B, 0x1E, 0x24, 0xFF),
    focus_ring: Rgba::new(0x4D, 0x9E, 0xFF, 0x48),
    scrollbar_track: Rgba::new(0xFF, 0xFF, 0xFF, 0x14),
    scrollbar_thumb: Rgba::new(0x9A, 0xA4, 0xB8, 0x6E),
    scrollbar_thumb_hover: Rgba::new(0xC2, 0xCA, 0xD8, 0xA8),
    scrollbar_thumb_drag: Rgba::new(0xE2, 0xE7, 0xF0, 0xCC),
    success_soft: Rgba::new(0x1A, 0x36, 0x25, 0xFF),
    success_text: Rgba::new(0x5E, 0xD2, 0x7E, 0xFF),
    danger_soft: Rgba::new(0x3B, 0x20, 0x22, 0xFF),
    accent: Rgba::new(0x25, 0x89, 0xFF, 0xFF),
    accent_hover: Rgba::new(0x3E, 0x97, 0xFF, 0xFF),
    accent_soft: Rgba::new(0x25, 0x89, 0xFF, 0x66),
    accent_text: Rgba::new(0x66, 0xA8, 0xFF, 0xFF),
    shadow_peak_percent: 38,
};

struct SurfaceBase {
    window: Rgba,
    sidebar: Rgba,
    card: Rgba,
    toolbar: Rgba,
    row_subtle: Rgba,
    hover: Rgba,
    tag: Rgba,
    btn: Rgba,
    btn_hover: Rgba,
    input: Rgba,
    border: Rgba,
    control_border: Rgba,
    divider: Rgba,
    text: Rgba,
    text_muted: Rgba,
    text_hint: Rgba,
    text_disabled: Rgba,
    key_bg: Rgba,
    grip: Rgba,
    tooltip: Rgba,
    shadow_peak_percent: u8,
}

fn surface_base(is_dark: bool, preset: SurfacePreset) -> SurfaceBase {
    match (is_dark, preset) {
        // 默认清灰
        (false, SurfacePreset::Neutral) => SurfaceBase {
            window: Rgba::new(0xF3, 0xF6, 0xFB, 0xFF),
            sidebar: Rgba::new(0xEE, 0xF3, 0xFA, 0xFF),
            card: Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
            toolbar: Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
            row_subtle: Rgba::new(0xF6, 0xF8, 0xFC, 0xFF),
            hover: Rgba::new(0xEE, 0xF1, 0xF6, 0xFF),
            tag: Rgba::new(0xED, 0xF1, 0xF7, 0xFF),
            btn: Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
            btn_hover: Rgba::new(0xF2, 0xF6, 0xFC, 0xFF),
            input: Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
            border: Rgba::new(0xE4, 0xE9, 0xF2, 0xFF),
            control_border: Rgba::new(0xD5, 0xDD, 0xE9, 0xFF),
            divider: Rgba::new(0xEE, 0xF0, 0xF4, 0xFF),
            text: Rgba::new(0x1B, 0x24, 0x30, 0xFF),
            text_muted: Rgba::new(0x52, 0x5D, 0x6E, 0xFF),
            text_hint: Rgba::new(0x64, 0x74, 0x8B, 0xFF),
            text_disabled: Rgba::new(0xC5, 0xCB, 0xD6, 0xFF),
            key_bg: Rgba::new(0xE2, 0xE4, 0xE9, 0xFF),
            grip: Rgba::new(0xC2, 0xC8, 0xD4, 0xFF),
            tooltip: Rgba::new(0x1F, 0x29, 0x37, 0xFF),
            shadow_peak_percent: 16,
        },
        (true, SurfacePreset::Neutral) => SurfaceBase {
            window: Rgba::new(0x14, 0x17, 0x1C, 0xFF),
            sidebar: Rgba::new(0x18, 0x1C, 0x22, 0xFF),
            card: Rgba::new(0x1E, 0x23, 0x2B, 0xFF),
            toolbar: Rgba::new(0x24, 0x27, 0x2F, 0xFF),
            row_subtle: Rgba::new(0x25, 0x2B, 0x35, 0xFF),
            hover: Rgba::new(0x2E, 0x33, 0x3D, 0xFF),
            tag: Rgba::new(0x2A, 0x31, 0x3D, 0xFF),
            btn: Rgba::new(0x25, 0x2C, 0x36, 0xFF),
            btn_hover: Rgba::new(0x2E, 0x36, 0x42, 0xFF),
            input: Rgba::new(0x16, 0x1A, 0x20, 0xFF),
            border: Rgba::new(0x2F, 0x37, 0x44, 0xFF),
            control_border: Rgba::new(0x3A, 0x44, 0x54, 0xFF),
            divider: Rgba::new(0x2C, 0x31, 0x3B, 0xFF),
            text: Rgba::new(0xEE, 0xF2, 0xF7, 0xFF),
            text_muted: Rgba::new(0xB0, 0xBA, 0xC9, 0xFF),
            text_hint: Rgba::new(0x8D, 0x99, 0xAA, 0xFF),
            text_disabled: Rgba::new(0x56, 0x5E, 0x6D, 0xFF),
            key_bg: Rgba::new(0x35, 0x3A, 0x46, 0xFF),
            grip: Rgba::new(0x5A, 0x62, 0x72, 0xFF),
            tooltip: Rgba::new(0x0E, 0x11, 0x16, 0xFF),
            shadow_peak_percent: 38,
        },
        // 冷调蓝灰
        (false, SurfacePreset::Cool) => SurfaceBase {
            window: Rgba::new(0xEC, 0xF2, 0xFA, 0xFF),
            sidebar: Rgba::new(0xE4, 0xEC, 0xF7, 0xFF),
            card: Rgba::new(0xFA, 0xFC, 0xFF, 0xFF),
            toolbar: Rgba::new(0xF8, 0xFB, 0xFF, 0xFF),
            row_subtle: Rgba::new(0xF0, 0xF5, 0xFC, 0xFF),
            hover: Rgba::new(0xE5, 0xEE, 0xFA, 0xFF),
            tag: Rgba::new(0xE2, 0xEB, 0xF7, 0xFF),
            btn: Rgba::new(0xFA, 0xFC, 0xFF, 0xFF),
            btn_hover: Rgba::new(0xE9, 0xF1, 0xFC, 0xFF),
            input: Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
            border: Rgba::new(0xD6, 0xE2, 0xF2, 0xFF),
            control_border: Rgba::new(0xC2, 0xD2, 0xE8, 0xFF),
            divider: Rgba::new(0xE4, 0xEC, 0xF6, 0xFF),
            text: Rgba::new(0x16, 0x22, 0x35, 0xFF),
            text_muted: Rgba::new(0x47, 0x59, 0x73, 0xFF),
            text_hint: Rgba::new(0x5F, 0x73, 0x8F, 0xFF),
            text_disabled: Rgba::new(0xB8, 0xC5, 0xD8, 0xFF),
            key_bg: Rgba::new(0xDA, 0xE4, 0xF2, 0xFF),
            grip: Rgba::new(0xB2, 0xC1, 0xD6, 0xFF),
            tooltip: Rgba::new(0x14, 0x20, 0x33, 0xFF),
            shadow_peak_percent: 16,
        },
        (true, SurfacePreset::Cool) => SurfaceBase {
            window: Rgba::new(0x0F, 0x17, 0x24, 0xFF),
            sidebar: Rgba::new(0x13, 0x1D, 0x2E, 0xFF),
            card: Rgba::new(0x19, 0x25, 0x38, 0xFF),
            toolbar: Rgba::new(0x1D, 0x2A, 0x3F, 0xFF),
            row_subtle: Rgba::new(0x20, 0x2E, 0x45, 0xFF),
            hover: Rgba::new(0x26, 0x36, 0x50, 0xFF),
            tag: Rgba::new(0x24, 0x34, 0x4E, 0xFF),
            btn: Rgba::new(0x21, 0x30, 0x48, 0xFF),
            btn_hover: Rgba::new(0x2B, 0x3D, 0x5B, 0xFF),
            input: Rgba::new(0x12, 0x1B, 0x2A, 0xFF),
            border: Rgba::new(0x2A, 0x3B, 0x57, 0xFF),
            control_border: Rgba::new(0x36, 0x4A, 0x6B, 0xFF),
            divider: Rgba::new(0x24, 0x33, 0x4C, 0xFF),
            text: Rgba::new(0xEC, 0xF3, 0xFC, 0xFF),
            text_muted: Rgba::new(0xA6, 0xB8, 0xD4, 0xFF),
            text_hint: Rgba::new(0x7F, 0x95, 0xB5, 0xFF),
            text_disabled: Rgba::new(0x4E, 0x61, 0x7D, 0xFF),
            key_bg: Rgba::new(0x2D, 0x3E, 0x5B, 0xFF),
            grip: Rgba::new(0x52, 0x67, 0x87, 0xFF),
            tooltip: Rgba::new(0x0A, 0x10, 0x1B, 0xFF),
            shadow_peak_percent: 40,
        },
        // 暖调纸感
        (false, SurfacePreset::Warm) => SurfaceBase {
            window: Rgba::new(0xF7, 0xF4, 0xEE, 0xFF),
            sidebar: Rgba::new(0xF1, 0xED, 0xE5, 0xFF),
            card: Rgba::new(0xFF, 0xFD, 0xF9, 0xFF),
            toolbar: Rgba::new(0xFF, 0xFD, 0xF8, 0xFF),
            row_subtle: Rgba::new(0xF9, 0xF6, 0xF0, 0xFF),
            hover: Rgba::new(0xF0, 0xEB, 0xE2, 0xFF),
            tag: Rgba::new(0xEF, 0xEA, 0xE1, 0xFF),
            btn: Rgba::new(0xFF, 0xFD, 0xF9, 0xFF),
            btn_hover: Rgba::new(0xF5, 0xF0, 0xE7, 0xFF),
            input: Rgba::new(0xFF, 0xFE, 0xFB, 0xFF),
            border: Rgba::new(0xE6, 0xDF, 0xD3, 0xFF),
            control_border: Rgba::new(0xD8, 0xCF, 0xC0, 0xFF),
            divider: Rgba::new(0xEE, 0xE8, 0xDE, 0xFF),
            text: Rgba::new(0x29, 0x24, 0x1E, 0xFF),
            text_muted: Rgba::new(0x63, 0x5A, 0x4F, 0xFF),
            text_hint: Rgba::new(0x82, 0x78, 0x6B, 0xFF),
            text_disabled: Rgba::new(0xCA, 0xC2, 0xB6, 0xFF),
            key_bg: Rgba::new(0xE8, 0xE2, 0xD7, 0xFF),
            grip: Rgba::new(0xC5, 0xBC, 0xAE, 0xFF),
            tooltip: Rgba::new(0x2B, 0x26, 0x21, 0xFF),
            shadow_peak_percent: 16,
        },
        (true, SurfacePreset::Warm) => SurfaceBase {
            window: Rgba::new(0x1B, 0x18, 0x15, 0xFF),
            sidebar: Rgba::new(0x20, 0x1D, 0x19, 0xFF),
            card: Rgba::new(0x27, 0x23, 0x1F, 0xFF),
            toolbar: Rgba::new(0x2B, 0x27, 0x22, 0xFF),
            row_subtle: Rgba::new(0x30, 0x2B, 0x26, 0xFF),
            hover: Rgba::new(0x38, 0x32, 0x2C, 0xFF),
            tag: Rgba::new(0x34, 0x2F, 0x29, 0xFF),
            btn: Rgba::new(0x2F, 0x2A, 0x25, 0xFF),
            btn_hover: Rgba::new(0x3A, 0x34, 0x2E, 0xFF),
            input: Rgba::new(0x1E, 0x1B, 0x17, 0xFF),
            border: Rgba::new(0x3D, 0x37, 0x30, 0xFF),
            control_border: Rgba::new(0x4D, 0x45, 0x3D, 0xFF),
            divider: Rgba::new(0x35, 0x30, 0x2A, 0xFF),
            text: Rgba::new(0xF5, 0xF0, 0xE8, 0xFF),
            text_muted: Rgba::new(0xC2, 0xB8, 0xAB, 0xFF),
            text_hint: Rgba::new(0x9A, 0x90, 0x83, 0xFF),
            text_disabled: Rgba::new(0x63, 0x5B, 0x52, 0xFF),
            key_bg: Rgba::new(0x3F, 0x39, 0x32, 0xFF),
            grip: Rgba::new(0x6B, 0x62, 0x58, 0xFF),
            tooltip: Rgba::new(0x12, 0x10, 0x0E, 0xFF),
            shadow_peak_percent: 38,
        },
        // 极黑高对比（浅色高对比纯白 / 深色 OLED 极黑）
        (false, SurfacePreset::Oled) => SurfaceBase {
            window: Rgba::new(0xF8, 0xFA, 0xFC, 0xFF),
            sidebar: Rgba::new(0xF1, 0xF5, 0xF9, 0xFF),
            card: Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
            toolbar: Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
            row_subtle: Rgba::new(0xF4, 0xF7, 0xFA, 0xFF),
            hover: Rgba::new(0xE8, 0xEE, 0xF5, 0xFF),
            tag: Rgba::new(0xE8, 0xEE, 0xF5, 0xFF),
            btn: Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
            btn_hover: Rgba::new(0xEC, 0xF1, 0xF7, 0xFF),
            input: Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
            border: Rgba::new(0xCB, 0xD5, 0xE1, 0xFF),
            control_border: Rgba::new(0xB6, 0xC3, 0xD3, 0xFF),
            divider: Rgba::new(0xE2, 0xE8, 0xF0, 0xFF),
            text: Rgba::new(0x0F, 0x17, 0x2A, 0xFF),
            text_muted: Rgba::new(0x47, 0x55, 0x69, 0xFF),
            text_hint: Rgba::new(0x64, 0x74, 0x8B, 0xFF),
            text_disabled: Rgba::new(0xB8, 0xC2, 0xCE, 0xFF),
            key_bg: Rgba::new(0xDC, 0xE3, 0xEC, 0xFF),
            grip: Rgba::new(0x94, 0xA3, 0xB8, 0xFF),
            tooltip: Rgba::new(0x0F, 0x17, 0x2A, 0xFF),
            shadow_peak_percent: 20,
        },
        (true, SurfacePreset::Oled) => SurfaceBase {
            window: Rgba::new(0x05, 0x06, 0x08, 0xFF),
            sidebar: Rgba::new(0x0A, 0x0C, 0x10, 0xFF),
            card: Rgba::new(0x10, 0x12, 0x17, 0xFF),
            toolbar: Rgba::new(0x12, 0x15, 0x1B, 0xFF),
            row_subtle: Rgba::new(0x17, 0x1A, 0x22, 0xFF),
            hover: Rgba::new(0x1E, 0x22, 0x2C, 0xFF),
            tag: Rgba::new(0x1B, 0x1F, 0x28, 0xFF),
            btn: Rgba::new(0x16, 0x19, 0x20, 0xFF),
            btn_hover: Rgba::new(0x22, 0x27, 0x32, 0xFF),
            input: Rgba::new(0x08, 0x0A, 0x0E, 0xFF),
            border: Rgba::new(0x28, 0x2E, 0x3A, 0xFF),
            control_border: Rgba::new(0x36, 0x3E, 0x4E, 0xFF),
            divider: Rgba::new(0x1D, 0x22, 0x2C, 0xFF),
            text: Rgba::new(0xF8, 0xFA, 0xFC, 0xFF),
            text_muted: Rgba::new(0xB8, 0xC2, 0xD1, 0xFF),
            text_hint: Rgba::new(0x88, 0x94, 0xA6, 0xFF),
            text_disabled: Rgba::new(0x4E, 0x56, 0x64, 0xFF),
            key_bg: Rgba::new(0x24, 0x29, 0x34, 0xFF),
            grip: Rgba::new(0x5A, 0x64, 0x76, 0xFF),
            tooltip: Rgba::new(0x00, 0x00, 0x00, 0xFF),
            shadow_peak_percent: 48,
        },
    }
}

/// 按百分比混合两种 RGB 颜色（`overlay_pct` 为 0..=100），输出不透明色。
#[inline]
pub fn mix_rgb(base: Rgba, overlay: Rgba, overlay_pct: u8) -> Rgba {
    let p = u32::from(overlay_pct.min(100));
    let inv = 100 - p;
    let ch = |a: u8, b: u8| -> u8 { ((u32::from(a) * inv + u32::from(b) * p + 50) / 100) as u8 };
    Rgba::new(
        ch(base.r, overlay.r),
        ch(base.g, overlay.g),
        ch(base.b, overlay.b),
        0xFF,
    )
}

/// 估算 sRGB 相对亮度（0.0 = 黑，1.0 = 白），用于自动校正强调文字在浅/深底色上的可读性。
#[inline]
fn perceived_luminance(c: Rgba) -> f32 {
    (0.2126 * f32::from(c.r) + 0.7152 * f32::from(c.g) + 0.0722 * f32::from(c.b)) / 255.0
}

/// 从单一主强调色派生协调的悬停色与可读文字色。
fn derive_accent_variants(is_dark: bool, accent: Rgba) -> (Rgba, Rgba) {
    let opaque = Rgba::new(accent.r, accent.g, accent.b, 0xFF);
    let lum = perceived_luminance(opaque);
    let hover = if is_dark {
        mix_rgb(opaque, WHITE, 14)
    } else {
        mix_rgb(opaque, Rgba::new(0, 0, 0, 0xFF), 14)
    };
    let text = if is_dark {
        // 深色模式下偏暗强调色（如石墨灰、靛青）需要明显提亮，防止在深底上发闷看不清
        let lift = if lum < 0.35 {
            42
        } else if lum < 0.55 {
            28
        } else {
            12
        };
        mix_rgb(opaque, WHITE, lift)
    } else {
        // 浅色模式下高亮色（如琥珀橙、青碧）略微压深以提升文字与图标对比度
        let darken = if lum > 0.62 {
            26
        } else if lum > 0.48 {
            14
        } else {
            0
        };
        mix_rgb(opaque, Rgba::new(0, 0, 0, 0xFF), darken)
    };
    (hover, text)
}

/// 由 [`AppearanceState`] 派生原生绘制层 [`ThemePalette`]。
pub fn derive_palette(state: AppearanceState) -> ThemePalette {
    let base = surface_base(state.is_dark, state.surface);
    let accent = Rgba::new(state.accent.r, state.accent.g, state.accent.b, 0xFF);
    let (accent_hover, accent_text) = derive_accent_variants(state.is_dark, accent);
    let toolbar_alpha = ((f32::from(
        state
            .toolbar_opacity
            .clamp(MIN_TOOLBAR_OPACITY, MAX_TOOLBAR_OPACITY),
    ) / 100.0)
        * 255.0)
        .round() as u8;
    let active = if state.is_dark {
        mix_rgb(base.card, accent, 24)
    } else {
        mix_rgb(base.card, accent, 12)
    };
    let focus_ring = Rgba::new(
        accent_text.r,
        accent_text.g,
        accent_text.b,
        if state.is_dark { 0x48 } else { 0x33 },
    );
    let template = if state.is_dark {
        DARK_PALETTE
    } else {
        LIGHT_PALETTE
    };
    ThemePalette {
        is_dark: state.is_dark,
        surface: base.card,
        canvas: base.window,
        toolbar_bg: Rgba::new(
            base.toolbar.r,
            base.toolbar.g,
            base.toolbar.b,
            toolbar_alpha,
        ),
        hover: base.hover,
        active,
        border: base.border,
        control_border: base.control_border,
        divider: base.divider,
        text: base.text,
        text_muted: base.text_muted,
        text_hint: base.text_hint,
        text_disabled: base.text_disabled,
        key_bg: base.key_bg,
        grip: base.grip,
        input_bg: base.input,
        well_bg: base.row_subtle,
        focus_ring,
        scrollbar_track: template.scrollbar_track,
        scrollbar_thumb: template.scrollbar_thumb,
        scrollbar_thumb_hover: template.scrollbar_thumb_hover,
        scrollbar_thumb_drag: template.scrollbar_thumb_drag,
        success_soft: template.success_soft,
        success_text: template.success_text,
        danger_soft: template.danger_soft,
        accent,
        accent_hover,
        accent_soft: Rgba::new(accent.r, accent.g, accent.b, 0x66),
        accent_text,
        shadow_peak_percent: base.shadow_peak_percent,
    }
}

/// 由 [`AppearanceState`] 派生 Slint 全局 `Palette` 所需全部颜色令牌。
pub fn derive_slint_palette(state: AppearanceState) -> SlintPaletteTokens {
    let base = surface_base(state.is_dark, state.surface);
    let accent = Rgba::new(state.accent.r, state.accent.g, state.accent.b, 0xFF);
    let (accent_hover, text_accent) = derive_accent_variants(state.is_dark, accent);
    let toolbar_alpha = ((f32::from(
        state
            .toolbar_opacity
            .clamp(MIN_TOOLBAR_OPACITY, MAX_TOOLBAR_OPACITY),
    ) / 100.0)
        * 255.0)
        .round() as u8;
    let (bg_tag_blue, bg_nav_active, bg_plain_hover) = if state.is_dark {
        (
            mix_rgb(base.card, accent, 22),
            mix_rgb(base.sidebar, accent, 26),
            mix_rgb(base.card, accent, 16),
        )
    } else {
        (
            mix_rgb(base.card, accent, 11),
            mix_rgb(base.sidebar, accent, 15),
            mix_rgb(base.card, accent, 9),
        )
    };
    SlintPaletteTokens {
        is_dark: state.is_dark,
        bg_window: base.window,
        bg_sidebar: base.sidebar,
        bg_card: base.card,
        bg_toolbar: Rgba::new(
            base.toolbar.r,
            base.toolbar.g,
            base.toolbar.b,
            toolbar_alpha,
        ),
        bg_row_subtle: base.row_subtle,
        bg_tag: base.tag,
        bg_tag_blue,
        bg_nav_active,
        bg_nav_hover: base.hover,
        bg_btn: base.btn,
        bg_btn_hover: base.btn_hover,
        bg_plain_hover,
        bg_tooltip: base.tooltip,
        bg_input: base.input,
        border: base.border,
        border_control: base.control_border,
        text_primary: base.text,
        text_secondary: base.text_muted,
        text_muted: base.text_hint,
        text_accent,
        accent,
        accent_hover,
    }
}

struct RuntimeAppearance {
    state: AppearanceState,
    palette: ThemePalette,
    slint: SlintPaletteTokens,
}

impl RuntimeAppearance {
    fn from_state(state: AppearanceState) -> Self {
        Self {
            state,
            palette: derive_palette(state),
            slint: derive_slint_palette(state),
        }
    }
}

static ACTIVE_APPEARANCE: OnceLock<RwLock<RuntimeAppearance>> = OnceLock::new();

fn appearance_lock() -> &'static RwLock<RuntimeAppearance> {
    ACTIVE_APPEARANCE
        .get_or_init(|| RwLock::new(RuntimeAppearance::from_state(AppearanceState::default())))
}

/// 读取当前全局生效的语义化主题色板。
#[inline]
pub fn palette() -> ThemePalette {
    appearance_lock()
        .read()
        .map(|g| g.palette)
        .unwrap_or(LIGHT_PALETTE)
}

/// 读取当前全局生效的 Slint 色板令牌。
#[inline]
pub fn slint_palette() -> SlintPaletteTokens {
    appearance_lock()
        .read()
        .map(|g| g.slint)
        .unwrap_or_else(|_| derive_slint_palette(AppearanceState::default()))
}

/// 读取当前全局生效的外观状态快照。
#[inline]
pub fn appearance_state() -> AppearanceState {
    appearance_lock()
        .read()
        .map(|g| g.state)
        .unwrap_or_default()
}

/// 当前全局是否处于深色模式。
#[inline]
pub fn is_dark() -> bool {
    appearance_state().is_dark
}

/// 当前生效的系统主强调色。
#[inline]
pub fn accent() -> Rgba {
    palette().accent
}

/// 当前生效的系统主强调色悬停态。
#[inline]
pub fn accent_hover() -> Rgba {
    palette().accent_hover
}

/// 当前生效的系统主强调色半透明柔光。
#[inline]
pub fn accent_soft() -> Rgba {
    palette().accent_soft
}

/// 应用完整外观配置，返回外观状态是否发生实质变化。
pub fn apply_appearance(
    mode_key: &str,
    accent_hex: &str,
    surface_key: &str,
    toolbar_scale: u16,
    radius_key: &str,
    toolbar_opacity: u8,
) -> bool {
    let dark = match ThemeMode::from_key(mode_key) {
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
        ThemeMode::System => system_prefers_dark(),
    };
    let parsed_accent = crate::config::parse_theme_color(accent_hex)
        .map(|c| Rgba::new(c.r, c.g, c.b, 0xFF))
        .unwrap_or(ACCENT);
    let next = AppearanceState {
        is_dark: dark,
        accent: parsed_accent,
        surface: SurfacePreset::from_key(surface_key),
        toolbar_scale: toolbar_scale.clamp(MIN_TOOLBAR_SCALE, MAX_TOOLBAR_SCALE),
        radius_style: RadiusStyle::from_key(radius_key),
        toolbar_opacity: toolbar_opacity.clamp(MIN_TOOLBAR_OPACITY, MAX_TOOLBAR_OPACITY),
    };
    let Ok(mut guard) = appearance_lock().write() else {
        return false;
    };
    if guard.state == next {
        return false;
    }
    *guard = RuntimeAppearance::from_state(next);
    true
}

/// 仅刷新明暗模式（例如系统深浅色切换事件），保留其余外观设置；返回状态是否发生变化。
pub fn apply_theme_mode(mode_key: &str) -> bool {
    let dark = match ThemeMode::from_key(mode_key) {
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
        ThemeMode::System => system_prefers_dark(),
    };
    let Ok(mut guard) = appearance_lock().write() else {
        return false;
    };
    if guard.state.is_dark == dark {
        return false;
    }
    let mut next = guard.state;
    next.is_dark = dark;
    *guard = RuntimeAppearance::from_state(next);
    true
}

/// 读取当前操作系统默认深浅色偏好（由 `rustpin-platform` 按目标平台实现）。
pub fn system_prefers_dark() -> bool {
    rustpin_platform::system_prefers_dark()
}

/// 全局默认常量色板（运行时动态配色请优先使用 [`palette()`] / [`accent()`]）。
pub const ACCENT: Rgba = Rgba::new(0x25, 0x89, 0xFF, 0xFF);
pub const CONTRAST_OUTLINE: Rgba = Rgba::new(0x00, 0x00, 0x00, 0x8C);
pub const WHITE: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0xFF);

pub const FLOATING_BG: Rgba = Rgba::new(0x18, 0x1A, 0x20, 0xE8);
pub const GLASS_BG: Rgba = Rgba {
    a: 0xE8,
    ..FLOATING_BG
};
pub const GLASS_BORDER: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0x26);
pub const GLASS_DIVIDER: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0x16);

pub const TOOLBAR_BG: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0xFA);
pub const TOOLBAR_BORDER: Rgba = Rgba::new(0xE2, 0xE6, 0xED, 0xFF);
pub const TOOLBAR_HOVER: Rgba = Rgba::new(0xEE, 0xF1, 0xF6, 0xFF);
pub const TOOLBAR_ACTIVE: Rgba = Rgba::new(0xE6, 0xF0, 0xFF, 0xFF);
pub const TOOLBAR_ICON: Rgba = Rgba::new(0x1F, 0x23, 0x29, 0xFF);
pub const TOOLBAR_ICON_DISABLED: Rgba = Rgba::new(0xC5, 0xCB, 0xD6, 0xFF);

pub const DANGER: Rgba = Rgba::new(0xE0, 0x3A, 0x3A, 0xFF);
pub const DANGER_BTN_HOVER: Rgba = Rgba::new(0xE0, 0x3A, 0x3A, 0xFF);
pub const SUCCESS_GREEN: Rgba = Rgba::new(0x63, 0xD4, 0x4A, 0xFF);
pub const SUCCESS_SOFT: Rgba = Rgba::new(0xE8, 0xF8, 0xEC, 0xFF);

pub const PANEL_CANVAS_BG: Rgba = Rgba::new(0xF5, 0xF6, 0xF8, 0xFF);
pub const CONTROL_BORDER: Rgba = Rgba::new(0xD8, 0xDE, 0xE8, 0xFF);

pub const TEXT_PRIMARY: Rgba = Rgba::new(0xF5, 0xF7, 0xFA, 0xFF);
pub const TEXT_SECONDARY: Rgba = Rgba::new(0x9A, 0xA3, 0xB2, 0xFF);
pub const TEXT_HINT: Rgba = Rgba::new(0x78, 0x82, 0x94, 0xFF);
pub const TEXT_MUTED: Rgba = Rgba::new(0x52, 0x5B, 0x6A, 0xFF);

/// 全局字体族与基准字号（按显示器 DPI 缩放；优先 Microsoft YaHei UI 保证中英混排基线与字重统一）
pub const FONT_UI_FAMILY: &str = "Microsoft YaHei UI";
pub const FONT_MONO_FAMILY: &str = "Consolas";
pub const FONT_SIZE_UI_BODY: f32 = 14.0;
pub const FONT_SIZE_UI_REGULAR: f32 = 13.0;
pub const FONT_SIZE_UI_SEMIBOLD: f32 = 13.0;
pub const FONT_SIZE_UI_VALUE: f32 = 15.0;
pub const FONT_SIZE_UI_CAPTION: f32 = 11.5;
pub const FONT_SIZE_MONO_SEMIBOLD: f32 = 13.0;
pub const FONT_SIZE_MONO_REGULAR: f32 = 12.0;

/// 全局工具栏统一基准尺寸（1x 逻辑像素、100% 缩放）。
/// 运行时会叠加用户的 `toolbar_scale` 百分比与 `radius_style` 档位，同步驱动全部工具栏。
pub const TOOLBAR_ICON_SIZE: f32 = 18.0;
pub const TOOLBAR_UI_ICON_SIZE: f32 = TOOLBAR_ICON_SIZE * 0.94;
pub const TOOLBAR_BTN_SIZE: f32 = 32.0;
pub const TOOLBAR_PAD_X: f32 = 9.0;
pub const TOOLBAR_PAD_Y: f32 = 5.0;
pub const TOOLBAR_GAP: f32 = 3.0;
pub const TOOLBAR_GRIP_W: f32 = 16.0;
pub const TOOLBAR_DIVIDER_W: f32 = 10.0;
pub const TOOLBAR_CHEVRON_W: f32 = 15.0;
pub const TOOLBAR_CHIP_H: f32 = 28.0;
pub const TOOLBAR_BAR_RADIUS: f32 = 9.0;
pub const TOOLBAR_BTN_RADIUS: f32 = 6.0;
pub const TOOLBAR_SHADOW_PAD_X: f32 = 6.0;
pub const TOOLBAR_SHADOW_PAD_Y: f32 = 5.0;

/// 所有工具栏（主截图 / 长截图 / 录屏 / 图像编辑器）共享的布局、圆角、线宽与图标尺寸规范。
/// 数值由显示器 DPI 缩放乘以用户外观倍率共同决定，确保全应用修改一处即全局生效。
#[derive(Debug, Clone, Copy)]
pub struct ToolbarTheme {
    pub scale: f32,
    pub pad_x: i32,
    pub pad_y: i32,
    pub grip_w: i32,
    pub btn_size: i32,
    pub gap: i32,
    pub divider_w: i32,
    pub chevron_w: i32,
    pub chip_h: i32,
    pub bar_h: i32,
    pub margin: i32,
    pub bar_radius: f32,
    pub btn_radius: f32,
    pub border_width: f32,
    /// 工具栏图标盒边长（物理像素），等于 `TOOLBAR_ICON_SIZE * scale`。
    pub icon_size: f32,
    /// 传入 [`crate::icons::draw_toolbar_icon`] 的缩放倍率，换算后等于 `icon_size`。
    pub icon_scale: f32,
    pub tooltip_h: i32,
    pub tooltip_radius: f32,
    pub tooltip_gap: i32,
    pub tooltip_pad_x: i32,
    pub tooltip_key_h: i32,
    pub tooltip_key_radius: f32,
}

impl ToolbarTheme {
    /// 按给定显示器 DPI 缩放与当前全局用户外观倍率计算工具栏几何规格。
    pub fn for_scale(dpi_scale: f32) -> Self {
        let state = appearance_state();
        let user_scale = f32::from(
            state
                .toolbar_scale
                .clamp(MIN_TOOLBAR_SCALE, MAX_TOOLBAR_SCALE),
        ) / 100.0;
        Self::from_effective_scale(dpi_scale.clamp(1.0, 3.0) * user_scale, state.radius_style)
    }

    /// 计算 1x 逻辑像素下的工具栏规格（供 Slint `ToolbarSpec` 使用，Slint 自行按窗口 DPI 缩放）。
    pub fn for_logical_ui() -> Self {
        let state = appearance_state();
        let user_scale = f32::from(
            state
                .toolbar_scale
                .clamp(MIN_TOOLBAR_SCALE, MAX_TOOLBAR_SCALE),
        ) / 100.0;
        Self::from_effective_scale(user_scale, state.radius_style)
    }

    pub fn from_effective_scale(effective_scale: f32, radius_style: RadiusStyle) -> Self {
        let s = effective_scale.clamp(0.75, 4.05);
        let pad_x = (TOOLBAR_PAD_X * s).round() as i32;
        let pad_y = (TOOLBAR_PAD_Y * s).round() as i32;
        let grip_w = (TOOLBAR_GRIP_W * s).round() as i32;
        let btn_size = (TOOLBAR_BTN_SIZE * s).round() as i32;
        let gap = (TOOLBAR_GAP * s).round() as i32;
        let divider_w = (TOOLBAR_DIVIDER_W * s).round() as i32;
        let chevron_w = (TOOLBAR_CHEVRON_W * s).round() as i32;
        let chip_h = (TOOLBAR_CHIP_H * s).round() as i32;
        Self {
            scale: s,
            pad_x,
            pad_y,
            grip_w,
            btn_size,
            gap,
            divider_w,
            chevron_w,
            chip_h,
            bar_h: pad_y * 2 + btn_size,
            margin: (10.0 * s).round() as i32,
            bar_radius: radius_style.bar_radius() * s,
            btn_radius: radius_style.btn_radius() * s,
            border_width: 1.0,
            icon_size: TOOLBAR_ICON_SIZE * s,
            icon_scale: s,
            tooltip_h: (28.0 * s).round() as i32,
            tooltip_radius: 8.0 * s,
            tooltip_gap: (7.0 * s).round() as i32,
            tooltip_pad_x: (9.0 * s).round() as i32,
            tooltip_key_h: (19.0 * s).round() as i32,
            tooltip_key_radius: 5.0 * s,
        }
    }

    /// 计算录屏一体双排浮动控制条外框窗口物理尺寸，与 `record_bar.slint` 保持一致。
    pub fn record_bar_initial_size(&self) -> (i32, i32) {
        let s = self.scale;
        // 第二排标注排包含：指针 + 8 个标注工具 + 样式/撤销/清空（共 12 枚按钮与 2 条竖分隔线）
        let annot_row_w = self.btn_size * 12 + self.gap * 13 + 2;
        let chips_w = (168.0 * s).round() as i32;
        let ctrl_row_w = chips_w + self.btn_size * 5 + 1 + self.gap * 8;
        let content_w = self.pad_x * 2 + self.grip_w + self.gap + annot_row_w.max(ctrl_row_w);
        let win_w = content_w + (TOOLBAR_SHADOW_PAD_X * 2.0 * s).round() as i32;
        let win_h = self.bar_h * 2 + 1 + (TOOLBAR_SHADOW_PAD_Y * 2.0 * s).round() as i32;
        (win_w, win_h)
    }

    /// 计算长截图浮动控制条外框窗口物理尺寸，与 `stitch_bar.slint` 保持一致。
    pub fn stitch_bar_initial_size(&self) -> (i32, i32) {
        let s = self.scale;
        let dir_chip_w = (118.0 * s).round() as i32;
        let content_w =
            self.pad_x * 2 + self.grip_w + dir_chip_w + 1 + self.btn_size * 6 + self.gap * 8;
        let win_w = content_w + (TOOLBAR_SHADOW_PAD_X * 2.0 * s).round() as i32;
        let win_h = self.bar_h + (TOOLBAR_SHADOW_PAD_Y * 2.0 * s).round() as i32;
        (win_w, win_h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_palette_adapts_accent_and_surface_presets() {
        let light = derive_palette(AppearanceState {
            is_dark: false,
            accent: Rgba::new(0x10, 0xB9, 0x81, 0xFF),
            surface: SurfacePreset::Warm,
            toolbar_scale: 115,
            radius_style: RadiusStyle::Round,
            toolbar_opacity: 90,
        });
        assert!(!light.is_dark);
        assert_eq!(light.accent, Rgba::new(0x10, 0xB9, 0x81, 0xFF));
        assert!(light.toolbar_bg.a < 235 && light.toolbar_bg.a > 220);
        // 暖调底色 R > B
        assert!(light.canvas.r > light.canvas.b);

        let oled = derive_palette(AppearanceState {
            is_dark: true,
            accent: Rgba::new(0x47, 0x55, 0x69, 0xFF),
            surface: SurfacePreset::Oled,
            toolbar_scale: 85,
            radius_style: RadiusStyle::Sharp,
            toolbar_opacity: 100,
        });
        assert!(oled.is_dark);
        assert!(oled.canvas.r <= 0x0A && oled.canvas.g <= 0x0A);
        // 深色下暗色调强调色应被自动提亮以保证文字可读
        assert!(oled.accent_text.r > oled.accent.r);
        assert_eq!(oled.toolbar_bg.a, 255);
    }

    #[test]
    fn toolbar_theme_scales_geometry_and_radius_styles() {
        let compact = ToolbarTheme::from_effective_scale(0.85, RadiusStyle::Sharp);
        let standard = ToolbarTheme::from_effective_scale(1.0, RadiusStyle::Standard);
        let comfy = ToolbarTheme::from_effective_scale(1.25, RadiusStyle::Round);
        assert!(compact.btn_size < standard.btn_size);
        assert!(standard.btn_size < comfy.btn_size);
        assert!(compact.bar_radius < standard.bar_radius);
        assert!(standard.bar_radius < comfy.bar_radius);
    }
}
