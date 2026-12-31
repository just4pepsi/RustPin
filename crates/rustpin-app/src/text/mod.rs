//! 文本样式、对齐与运行描述类型，以及 Windows 矢量标注画布复用的 Direct2D/DirectWrite 上下文。
//!
//! 跨平台文本测量、灰度抗锯齿掩码光栅化与 BGRA 批量绘制已统一迁移至 [`crate::text_engine`]（`parley + swash`）。

pub(crate) mod engine;
pub mod fonts;

pub use fonts::{list_system_fonts, resolve_font_display, SystemFont};

#[cfg(target_os = "windows")]
use std::cell::RefCell;

use rustpin_core::Rgba;
#[cfg(target_os = "windows")]
use windows::core::{w, PCWSTR};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteRenderingParams, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_PIXEL_GEOMETRY_FLAT, DWRITE_RENDERING_MODE_NATURAL,
    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_WORD_WRAPPING_EMERGENCY_BREAK, DWRITE_WORD_WRAPPING_NO_WRAP,
};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

#[cfg(target_os = "windows")]
use crate::theme::FONT_UI_FAMILY;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextStyle {
    UiBodySemibold,
    UiRegular,
    UiSemibold,
    UiValue,
    UiCaption,
    MonoSemibold,
    MonoRegular,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    LeftEllipsis,
    Center,
}

#[derive(Debug, Clone)]
pub struct TextRun {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub text: String,
    pub style: TextStyle,
    pub align: TextAlign,
    pub color: Rgba,
}

/// 在纯 BGRA 表面上使用指定系统字体族渲染单行预览文本（供字体下拉框逐项预览真实字形）。
#[allow(clippy::too_many_arguments)]
pub fn draw_font_preview_bgra(
    bgra: &mut [u8],
    buf_w: usize,
    buf_h: usize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    text: &str,
    font_family: &str,
    style: TextStyle,
    scale: f32,
    color: Rgba,
) {
    crate::text_engine::draw_font_preview_bgra(
        bgra,
        buf_w,
        buf_h,
        x,
        y,
        width,
        height,
        text,
        font_family,
        style,
        scale,
        color,
    );
}

#[cfg(target_os = "windows")]
struct DwriteEngine {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    dc_rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    /// 导出画布文字（中小字号）专用的无彩边灰度清晰参数（纵向网格对齐，适合任意底色与缩放）。
    canvas_text_crisp: Option<IDWriteRenderingParams>,
    /// 导出画布文字（大字号）专用的二维对称平滑灰度参数。
    canvas_text_smooth: Option<IDWriteRenderingParams>,
}

#[cfg(target_os = "windows")]
impl DwriteEngine {
    fn create() -> Option<Self> {
        unsafe {
            let d2d: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let dc_rt = d2d.CreateDCRenderTarget(&props).ok()?;
            let canvas_text_crisp = dwrite
                .CreateCustomRenderingParams(
                    1.8,
                    0.35,
                    0.0,
                    DWRITE_PIXEL_GEOMETRY_FLAT,
                    DWRITE_RENDERING_MODE_NATURAL,
                )
                .ok();
            let canvas_text_smooth = dwrite
                .CreateCustomRenderingParams(
                    1.8,
                    0.25,
                    0.0,
                    DWRITE_PIXEL_GEOMETRY_FLAT,
                    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                )
                .ok();
            let brush = dc_rt
                .CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 1.0,
                    },
                    None,
                )
                .ok()?;

            Some(Self {
                d2d,
                dwrite,
                dc_rt,
                brush,
                canvas_text_crisp,
                canvas_text_smooth,
            })
        }
    }

    unsafe fn apply_canvas_text_mode(&self, font_px: f32) {
        self.dc_rt
            .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let chosen = if font_px < 28.0 {
            &self.canvas_text_crisp
        } else {
            &self.canvas_text_smooth
        };
        if let Some(params) = chosen {
            self.dc_rt.SetTextRenderingParams(params);
        }
    }
}

#[cfg(target_os = "windows")]
thread_local! {
    static DWRITE_ENGINE: RefCell<Option<Option<DwriteEngine>>> = const { RefCell::new(None) };
}

/// 在应用进入托盘空闲状态时释放线程级文本引擎与 Direct2D / DirectWrite 缓存，
/// 下次打开任意 UI 时自动按需重建。
pub fn release_dwrite_cache() {
    crate::text_engine::release_cache();
    #[cfg(target_os = "windows")]
    DWRITE_ENGINE.with(|cell| {
        *cell.borrow_mut() = None;
    });
    crate::canvas::release_d2d_cache();
}

/// 供矢量标注画布复用的线程级 Direct2D / DirectWrite 上下文入口。
#[cfg(target_os = "windows")]
pub(crate) fn with_canvas_d2d<R>(
    f: impl FnOnce(
        &ID2D1Factory,
        &IDWriteFactory,
        &ID2D1DCRenderTarget,
        &ID2D1SolidColorBrush,
        &dyn Fn(f32),
    ) -> R,
) -> Option<R> {
    with_dwrite(|eng| {
        let set_text_mode = |font_px: f32| unsafe {
            eng.apply_canvas_text_mode(font_px);
        };
        f(
            &eng.d2d,
            &eng.dwrite,
            &eng.dc_rt,
            &eng.brush,
            &set_text_mode,
        )
    })
}

/// 为画布标注文字（文本/序号）创建 DirectWrite 文本布局及准确排版度量（支持自定义字体族与按最大宽度自动换行）。
#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_canvas_text_layout(
    dwrite: &IDWriteFactory,
    text: &str,
    font_px: f32,
    font_family: &str,
    bold: bool,
    italic: bool,
    max_width: Option<f32>,
) -> Option<(IDWriteTextLayout, f32, f32, f32, f32)> {
    let wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return None;
    }
    let trimmed_family = font_family.trim();
    let eff_family = if trimmed_family.is_empty() {
        FONT_UI_FAMILY
    } else {
        trimmed_family
    };
    let wide_family: Vec<u16> = eff_family
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let fmt = dwrite
            .CreateTextFormat(
                PCWSTR(wide_family.as_ptr()),
                None,
                if bold {
                    DWRITE_FONT_WEIGHT_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                },
                if italic {
                    DWRITE_FONT_STYLE_ITALIC
                } else {
                    DWRITE_FONT_STYLE_NORMAL
                },
                DWRITE_FONT_STRETCH_NORMAL,
                font_px.max(10.0),
                w!("zh-CN"),
            )
            .ok()?;
        let (wrapping, layout_w, layout_h) = match max_width {
            Some(mw) => (DWRITE_WORD_WRAPPING_EMERGENCY_BREAK, mw.max(16.0), 8192.0),
            None => (DWRITE_WORD_WRAPPING_NO_WRAP, 4096.0, 1024.0),
        };
        let _ = fmt.SetWordWrapping(wrapping);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
        let layout = dwrite
            .CreateTextLayout(&wide, &fmt, layout_w, layout_h)
            .ok()?;
        let mut metrics = Default::default();
        layout.GetMetrics(&mut metrics).ok()?;
        let text_w = metrics.widthIncludingTrailingWhitespace.max(metrics.width);
        let text_h = metrics.height;
        Some((layout, metrics.left, metrics.top, text_w, text_h))
    }
}

/// 精确测量画布标注文字的排版尺寸 `(width, height)`；Windows 优先走 DirectWrite 以与 D2D 绘制严格对齐。
pub fn measure_canvas_text(
    text: &str,
    font_px: f32,
    font_family: &str,
    bold: bool,
    italic: bool,
    max_width: Option<f32>,
) -> (f32, f32) {
    let px = font_px.max(10.0);
    if text.is_empty() {
        return (0.0, (px * 1.32).ceil());
    }
    #[cfg(target_os = "windows")]
    if let Some((_, _, _, tw, th)) = with_dwrite(|eng| {
        create_canvas_text_layout(&eng.dwrite, text, px, font_family, bold, italic, max_width)
    })
    .flatten()
    {
        return (tw, th.max(px * 1.2));
    }
    crate::text_engine::measure_canvas_text_parley(text, px, font_family, bold, italic, max_width)
}

#[cfg(target_os = "windows")]
fn with_dwrite<R>(f: impl FnOnce(&mut DwriteEngine) -> R) -> Option<R> {
    DWRITE_ENGINE.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = Some(DwriteEngine::create());
        }
        slot.as_mut().and_then(|opt| opt.as_mut().map(f))
    })
}

/// 跨平台精确测量单行 UI 文本的物理像素宽度（统一走 `parley + swash`）。
pub fn measure_text_width(text: &str, style: TextStyle, scale: f32) -> f32 {
    crate::text_engine::measure_text_width(text, style, scale)
}

/// 跨平台离屏灰度抗锯齿渲染支持自动换行的多行文字遮罩，返回 `(mask, w, h, offset_x, offset_y)`。
#[allow(clippy::too_many_arguments)]
pub fn rasterize_text_mask_wrapped(
    text: &str,
    font_px: i32,
    font_family: &str,
    bold: bool,
    italic: bool,
    max_width: Option<f32>,
    centered: bool,
) -> Option<(Vec<u8>, usize, usize, i32, i32)> {
    crate::text_engine::rasterize_text_mask_wrapped(
        text,
        font_px,
        font_family,
        bold,
        italic,
        max_width,
        centered,
    )
}

/// 跨平台离屏灰度抗锯齿渲染中文/英文/序号遮罩（统一走 `parley + swash`）。
pub fn rasterize_text_mask(
    text: &str,
    font_px: i32,
    bold: bool,
    italic: bool,
    centered: bool,
) -> Option<(Vec<u8>, usize, usize)> {
    crate::text_engine::rasterize_text_mask(text, font_px, bold, italic, centered)
}
