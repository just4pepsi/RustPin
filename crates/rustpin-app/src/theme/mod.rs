//! 全局统一外观、语义色板与工具栏尺寸规范。

pub(crate) mod app_icon;
mod palette;
mod toolbar;

pub use palette::*;
pub use toolbar::*;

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
