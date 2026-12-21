use std::sync::atomic::{AtomicBool, Ordering};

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

/// 面向面板、工具栏、弹窗、通知与输入框的语义化主题色板（Light / Dark 双套）。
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
    /// 在当前底色上清晰可读的强调蓝（深色模式下适当提亮）。
    pub accent_text: Rgba,
    /// 阴影峰透明度（深色模式需更深以拉开层次）。
    pub shadow_peak_percent: u8,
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
    accent_text: Rgba::new(0x66, 0xA8, 0xFF, 0xFF),
    shadow_peak_percent: 38,
};

static ACTIVE_DARK: AtomicBool = AtomicBool::new(false);

/// 读取当前全局生效的语义化主题色板（单次原子读，零锁零分配）。
#[inline]
pub fn palette() -> &'static ThemePalette {
    if ACTIVE_DARK.load(Ordering::Relaxed) {
        &DARK_PALETTE
    } else {
        &LIGHT_PALETTE
    }
}

/// 当前全局是否处于深色模式。
#[inline]
pub fn is_dark() -> bool {
    ACTIVE_DARK.load(Ordering::Relaxed)
}

/// 应用配置的主题模式（支持 `light` / `dark` / `system`），返回深浅色状态是否发生变化。
pub fn apply_theme_mode(mode_key: &str) -> bool {
    let dark = match ThemeMode::from_key(mode_key) {
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
        ThemeMode::System => system_prefers_dark(),
    };
    ACTIVE_DARK.swap(dark, Ordering::Relaxed) != dark
}

/// 从 Windows 注册表读取系统应用默认深浅色偏好（`AppsUseLightTheme == 0` 表示深色）。
pub fn system_prefers_dark() -> bool {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

    let mut value: u32 = 1;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    status.is_ok() && value == 0
}

/// 全局统一主题色板。按钮与边框的默认值会由设置中心配置覆盖。
pub const ACCENT: Rgba = Rgba::new(0x25, 0x89, 0xFF, 0xFF);
pub const ACCENT_SOFT: Rgba = Rgba::new(0x25, 0x89, 0xFF, 0x66);
pub const CONTRAST_OUTLINE: Rgba = Rgba::new(0x00, 0x00, 0x00, 0x8C);
pub const WHITE: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0xFF);

pub const FLOATING_BG: Rgba = Rgba::new(0x18, 0x1A, 0x20, 0xE8);
pub const FEEDBACK_BG: Rgba = Rgba::new(0x18, 0x1A, 0x20, 0xE8);
pub const ACCENT_ON_DARK: Rgba = Rgba::new(0x66, 0x9C, 0xFF, 0xFF);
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
pub const DANGER_SOFT: Rgba = Rgba::new(0xFD, 0xEC, 0xEC, 0xFF);
pub const DANGER_BTN_BG: Rgba = Rgba::new(0xF0, 0x5B, 0x5B, 0xFF);
pub const DANGER_BTN_HOVER: Rgba = Rgba::new(0xE0, 0x3A, 0x3A, 0xFF);
pub const ACCENT_HOVER: Rgba = Rgba::new(0x19, 0x76, 0xEB, 0xFF);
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
pub const FONT_SIZE_UI_TITLE: f32 = 20.5;
pub const FONT_SIZE_UI_BODY: f32 = 14.0;
pub const FONT_SIZE_UI_REGULAR: f32 = 13.0;
pub const FONT_SIZE_UI_SEMIBOLD: f32 = 13.0;
pub const FONT_SIZE_UI_VALUE: f32 = 15.0;
pub const FONT_SIZE_UI_CAPTION: f32 = 11.5;
pub const FONT_SIZE_MONO_SEMIBOLD: f32 = 13.0;
pub const FONT_SIZE_MONO_REGULAR: f32 = 12.0;

/// 所有工具栏（主截图 / 长截图 / 录屏）共享的布局、圆角、线宽与图标缩放规范。
/// 后续调整工具栏外观风格，只需修改此配置即可全局同步生效。
#[derive(Debug, Clone, Copy)]
pub struct ToolbarTheme {
    pub scale: f32,
    pub pad_x: i32,
    pub pad_y: i32,
    pub grip_w: i32,
    pub btn_size: i32,
    pub gap: i32,
    pub divider_w: i32,
    pub bar_h: i32,
    pub margin: i32,
    pub bar_radius: f32,
    pub btn_radius: f32,
    pub border_width: f32,
    /// 与主工具栏完全一致的图标绘制倍率（1.24x）
    pub icon_scale: f32,
    pub tooltip_h: i32,
    pub tooltip_radius: f32,
    pub tooltip_gap: i32,
    pub tooltip_pad_x: i32,
    pub tooltip_key_h: i32,
    pub tooltip_key_radius: f32,
    pub popover_radius: f32,
    pub popover_pad: i32,
    pub popover_title_h: i32,
    pub popover_row_h: i32,
    pub popover_row_gap: i32,
    pub popover_arrow_h: f32,
    pub popover_arrow_half_w: f32,
    pub popover_shadow_pad: i32,
    pub popover_gap: i32,
}

impl ToolbarTheme {
    pub fn for_scale(scale: f32) -> Self {
        let s = scale.clamp(1.0, 3.0);
        let pad_x = (10.0 * s).round() as i32;
        let pad_y = (6.0 * s).round() as i32;
        let grip_w = (18.0 * s).round() as i32;
        let btn_size = (38.0 * s).round() as i32;
        let gap = (4.0 * s).round() as i32;
        let divider_w = (12.0 * s).round() as i32;
        Self {
            scale: s,
            pad_x,
            pad_y,
            grip_w,
            btn_size,
            gap,
            divider_w,
            bar_h: pad_y * 2 + btn_size,
            margin: (10.0 * s).round() as i32,
            bar_radius: 10.0 * s,
            btn_radius: 6.0 * s,
            border_width: 1.0,
            icon_scale: s * 1.24,
            tooltip_h: (30.0 * s).round() as i32,
            tooltip_radius: 9.0 * s,
            tooltip_gap: (8.0 * s).round() as i32,
            tooltip_pad_x: (10.0 * s).round() as i32,
            tooltip_key_h: (20.0 * s).round() as i32,
            tooltip_key_radius: 5.0 * s,
            popover_radius: 10.0 * s,
            popover_pad: (7.0 * s).round() as i32,
            popover_title_h: (26.0 * s).round() as i32,
            popover_row_h: (32.0 * s).round() as i32,
            popover_row_gap: (2.0 * s).round() as i32,
            popover_arrow_h: 6.5 * s,
            popover_arrow_half_w: 6.5 * s,
            popover_shadow_pad: (11.0 * s).round() as i32,
            popover_gap: (4.0 * s).round() as i32,
        }
    }
}

/// 设置中心、截图历史等独立面板窗口共享的布局与圆角规范（与主工具栏共享全局色板）。
#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub struct PanelTheme {
    pub scale: f32,
    pub sidebar_w: i32,
    pub content_pad: i32,
    pub card_radius: f32,
    pub card_pad_x: i32,
    pub card_pad_y: i32,
    pub row_h: i32,
    pub ctrl_radius: f32,
    pub btn_h: i32,
    pub dropdown_w: i32,
    pub dropdown_h: i32,
    pub checkbox_sz: i32,
    /// 主按钮和选中态颜色。
    pub accent: Rgba,
    /// 主按钮悬停色。
    pub accent_hover: Rgba,
    /// 卡片、弹层和下拉菜单边框色。
    pub border: Rgba,
    /// 输入框、次级按钮和复选框边界色。
    pub control_border: Rgba,
}

impl PanelTheme {
    pub fn for_scale(scale: f32) -> Self {
        let s = scale.clamp(1.0, 3.0);
        Self {
            scale: s,
            sidebar_w: (206.0 * s).round() as i32,
            content_pad: (26.0 * s).round() as i32,
            card_radius: 12.0 * s,
            card_pad_x: (22.0 * s).round() as i32,
            card_pad_y: (14.0 * s).round() as i32,
            row_h: (54.0 * s).round() as i32,
            ctrl_radius: 7.0 * s,
            btn_h: (36.0 * s).round() as i32,
            dropdown_w: (236.0 * s).round() as i32,
            dropdown_h: (36.0 * s).round() as i32,
            checkbox_sz: (18.0 * s).round() as i32,
            accent: ACCENT,
            accent_hover: ACCENT_HOVER,
            border: TOOLBAR_BORDER,
            control_border: CONTROL_BORDER,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_mode_roundtrip_and_fallback() {
        assert_eq!(ThemeMode::from_key("light"), ThemeMode::Light);
        assert_eq!(ThemeMode::from_key("dark"), ThemeMode::Dark);
        assert_eq!(ThemeMode::from_key("SYSTEM"), ThemeMode::System);
        assert_eq!(ThemeMode::from_key("unknown"), ThemeMode::Light);
    }

    #[test]
    fn palettes_have_distinct_luminance() {
        const {
            assert!(!LIGHT_PALETTE.is_dark);
            assert!(DARK_PALETTE.is_dark);
            assert!(LIGHT_PALETTE.surface.r > DARK_PALETTE.surface.r);
            assert!(LIGHT_PALETTE.text.r < DARK_PALETTE.text.r);
        }
    }
}
