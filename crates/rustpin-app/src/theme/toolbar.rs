//! 通用色彩/字体常量、工具栏缩放与圆角尺寸规范。

use rustpin_core::Rgba;

use super::{appearance_state, RadiusStyle, MAX_TOOLBAR_SCALE, MIN_TOOLBAR_SCALE};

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

    /// 计算录屏一体单排浮动控制条外框窗口物理尺寸，与 `record_bar.slint` 保持一致。
    pub fn record_bar_initial_size(&self) -> (i32, i32) {
        let s = self.scale;
        let annot_count = crate::config::current_record_toolbar_visible_slots().len() as i32;
        let chips_w = (168.0 * s).round() as i32;
        // 左侧参数与音频/键鼠 + 标注常用按钮区 + 右侧开始/取消
        let annot_w = if annot_count > 0 {
            1 + self.gap * 2 + self.btn_size * annot_count + self.gap * annot_count + 2
        } else {
            0
        };
        let ctrl_w = chips_w + self.btn_size * 5 + 1 + self.gap * 8;
        let content_w = self.pad_x * 2 + self.grip_w + self.gap + ctrl_w + annot_w;
        let win_w = content_w + (TOOLBAR_SHADOW_PAD_X * 2.0 * s).round() as i32;
        let win_h = self.bar_h + (TOOLBAR_SHADOW_PAD_Y * 2.0 * s).round() as i32;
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
    use super::super::{derive_palette, AppearanceState, SurfacePreset};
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
