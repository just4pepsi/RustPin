//! 基于 `parley 0.12` + `swash 0.2`（复用 Slint 已有依赖栈）的全平台统一文本测量与灰度抗锯齿光栅化引擎。
//!
//! 职责：
//! - 全平台（Windows / macOS / Linux）共享一致的字体回退、整形、断行与灰度字形渲染；
//! - 提供单行测量、离屏文字 Alpha 遮罩、输入光标偏移测量以及 BGRA 表面多行绘制。

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontFamilyName, FontStyle, FontWeight,
    GenericFamily, Layout, LayoutContext, OverflowWrap, PositionedLayoutItem, StyleProperty,
};
use rustpin_core::{PhysicalRect, Rgba};
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::Format;
use swash::FontRef;

use crate::text::{TextAlign, TextRun, TextStyle};
use crate::theme::{
    FONT_MONO_FAMILY, FONT_SIZE_MONO_REGULAR, FONT_SIZE_MONO_SEMIBOLD, FONT_SIZE_UI_BODY,
    FONT_SIZE_UI_CAPTION, FONT_SIZE_UI_REGULAR, FONT_SIZE_UI_SEMIBOLD, FONT_SIZE_UI_VALUE,
    FONT_UI_FAMILY,
};

struct CachedGlyph {
    left: i32,
    top: i32,
    w: usize,
    h: usize,
    data: std::sync::Arc<[u8]>,
}

type GlyphCacheKey = (u64, usize, u32, u16, u32, i32);

struct ParleyEngine {
    font_cx: FontContext,
    layout_cx: LayoutContext<()>,
    scale_cx: ScaleContext,
    width_cache: HashMap<(TextStyle, u32, String), f32>,
    glyph_cache: HashMap<GlyphCacheKey, Option<CachedGlyph>>,
}

struct GlyphStyle<'a> {
    font_data: &'a [u8],
    font_id: u64,
    font_index: usize,
    font_size: f32,
    norm_coords: &'a [i16],
    embolden: f32,
    skew: Option<f32>,
}

impl ParleyEngine {
    fn new() -> Self {
        Self {
            font_cx: FontContext::new(),
            layout_cx: LayoutContext::new(),
            scale_cx: ScaleContext::new(),
            width_cache: HashMap::new(),
            glyph_cache: HashMap::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_layout(
        &mut self,
        text: &str,
        font_px: f32,
        font_family: Option<&str>,
        weight: FontWeight,
        italic: bool,
        mono: bool,
        max_width: Option<f32>,
    ) -> Layout<()> {
        let mut builder = self
            .layout_cx
            .ranged_builder(&mut self.font_cx, text, 1.0, false);
        let custom = font_family.map(str::trim).filter(|s| !s.is_empty());
        let family_list: Vec<FontFamilyName<'_>> = if let Some(name) = custom {
            vec![
                FontFamilyName::Named(Cow::Borrowed(name)),
                FontFamilyName::Named(Cow::Borrowed(FONT_UI_FAMILY)),
                FontFamilyName::Generic(GenericFamily::SansSerif),
            ]
        } else if mono {
            vec![
                FontFamilyName::Named(Cow::Borrowed(FONT_MONO_FAMILY)),
                FontFamilyName::Generic(GenericFamily::Monospace),
            ]
        } else {
            vec![
                FontFamilyName::Named(Cow::Borrowed(FONT_UI_FAMILY)),
                FontFamilyName::Generic(GenericFamily::SansSerif),
            ]
        };
        builder.push_default(StyleProperty::FontFamily(FontFamily::List(Cow::Owned(
            family_list,
        ))));
        builder.push_default(StyleProperty::FontSize(font_px.max(8.0)));
        builder.push_default(StyleProperty::FontWeight(weight));
        builder.push_default(StyleProperty::FontStyle(if italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        }));
        if max_width.is_some() {
            // 开启应急断词，确保长英文单词或 URL 超出文本框宽度时同样可靠自动换行。
            builder.push_default(StyleProperty::OverflowWrap(OverflowWrap::Anywhere));
        }
        let mut layout = builder.build(text);
        layout.break_all_lines(max_width);
        layout.align(Alignment::Start, AlignmentOptions::default());
        layout
    }

    fn rasterize_glyph_cached(
        scale_cx: &mut ScaleContext,
        glyph_cache: &mut HashMap<GlyphCacheKey, Option<CachedGlyph>>,
        style: &GlyphStyle<'_>,
        glyph_id: u16,
    ) -> Option<CachedGlyph> {
        let skew_bits = style.skew.map_or(i32::MIN, |v| (v * 100.0).round() as i32);
        let key: GlyphCacheKey = (
            style.font_id,
            style.font_index,
            style.font_size.to_bits(),
            glyph_id,
            style.embolden.to_bits(),
            skew_bits,
        );
        // 仅在无变体轴参数时命中字形缓存，避免不同字重轴混用同一位图。
        if style.norm_coords.is_empty() {
            if let Some(hit) = glyph_cache.get(&key) {
                return hit.as_ref().map(|g| CachedGlyph {
                    left: g.left,
                    top: g.top,
                    w: g.w,
                    h: g.h,
                    data: std::sync::Arc::clone(&g.data),
                });
            }
        }
        let font_ref = FontRef::from_index(style.font_data, style.font_index)?;
        let mut scaler = scale_cx
            .builder(font_ref)
            .size(style.font_size)
            .hint(true)
            .normalized_coords(style.norm_coords)
            .build();
        let mut renderer = Render::new(&[Source::Outline, Source::Bitmap(StrikeWith::BestFit)]);
        renderer.format(Format::Alpha);
        if style.embolden > 0.0 {
            renderer.embolden(style.embolden);
        }
        if let Some(angle_deg) = style.skew {
            // zeno::Transform::skew 内部会对传入角度取 tan()，此处直接传入角度避免双重 tan 扭曲。
            renderer.transform(Some(swash::zeno::Transform::skew(
                swash::zeno::Angle::from_degrees(angle_deg),
                swash::zeno::Angle::ZERO,
            )));
        }
        let result = renderer
            .render(&mut scaler, glyph_id)
            .map(|img| CachedGlyph {
                left: img.placement.left,
                top: img.placement.top,
                w: img.placement.width as usize,
                h: img.placement.height as usize,
                data: std::sync::Arc::from(img.data),
            });
        if style.norm_coords.is_empty() {
            if glyph_cache.len() >= 2048 {
                glyph_cache.clear();
            }
            glyph_cache.insert(
                key,
                result.as_ref().map(|g| CachedGlyph {
                    left: g.left,
                    top: g.top,
                    w: g.w,
                    h: g.h,
                    data: std::sync::Arc::clone(&g.data),
                }),
            );
        }
        result
    }
}

/// 进程级常驻文本排版引擎：主线程、Slint 线程与后台线程共享同一份系统字体目录索引，
/// 彻底避免每次按 F1 重复扫描系统字体库造成的数百毫秒冷启动卡顿。
static ENGINE: OnceLock<Mutex<ParleyEngine>> = OnceLock::new();

fn with_engine<R>(f: impl FnOnce(&mut ParleyEngine) -> R) -> R {
    let lock = ENGINE.get_or_init(|| Mutex::new(ParleyEngine::new()));
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

/// 启动期在后台线程预热系统字体索引，确保首次按 F1 截图即刻响应。
pub fn prewarm() {
    let _ = ENGINE.get_or_init(|| Mutex::new(ParleyEngine::new()));
}

/// 空闲时仅修剪可快速重建的字形位图缓存，**保留 `FontContext` 与宽度缓存**以维持 F1 毫秒级响应。
pub fn release_cache() {
    if let Some(lock) = ENGINE.get() {
        if let Ok(mut guard) = lock.try_lock() {
            guard.glyph_cache.clear();
            guard.glyph_cache.shrink_to_fit();
        }
    }
}

fn style_spec(style: TextStyle, scale: f32) -> (f32, FontWeight, bool) {
    let s = scale.clamp(1.0, 3.0);
    match style {
        TextStyle::UiBodySemibold => (
            (FONT_SIZE_UI_BODY * s).round().max(11.0),
            FontWeight::SEMI_BOLD,
            false,
        ),
        TextStyle::UiRegular => (
            (FONT_SIZE_UI_REGULAR * s).round().max(10.0),
            FontWeight::NORMAL,
            false,
        ),
        TextStyle::UiSemibold => (
            (FONT_SIZE_UI_SEMIBOLD * s).round().max(10.0),
            FontWeight::SEMI_BOLD,
            false,
        ),
        TextStyle::UiValue => (
            (FONT_SIZE_UI_VALUE * s).round().max(11.0),
            FontWeight::SEMI_BOLD,
            false,
        ),
        TextStyle::UiCaption => (
            (FONT_SIZE_UI_CAPTION * s).round().max(10.0),
            FontWeight::NORMAL,
            false,
        ),
        TextStyle::MonoSemibold => (
            (FONT_SIZE_MONO_SEMIBOLD * s).round().max(10.0),
            FontWeight::SEMI_BOLD,
            true,
        ),
        TextStyle::MonoRegular => (
            (FONT_SIZE_MONO_REGULAR * s).round().max(10.0),
            FontWeight::NORMAL,
            true,
        ),
    }
}

/// 跨平台精确测量单行 UI 文本像素宽度（带线程级缓存）。
pub fn measure_text_width(text: &str, style: TextStyle, scale: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let scale_key = (scale.clamp(1.0, 3.0) * 100.0).round() as u32;
    with_engine(|eng| {
        if let Some(&cached) = eng.width_cache.get(&(style, scale_key, text.to_string())) {
            return cached;
        }
        let (font_px, weight, mono) = style_spec(style, scale);
        let layout = eng.build_layout(text, font_px, None, weight, false, mono, None);
        let w = layout.full_width().max(layout.width());
        if eng.width_cache.len() >= 512 {
            eng.width_cache.clear();
        }
        eng.width_cache
            .insert((style, scale_key, text.to_string()), w);
        w
    })
}

/// 多行自动换行排版后单条视觉行的精确边界与文本片段（供译文逐字划选复用）。
#[derive(Debug, Clone)]
pub struct WrappedTextLine {
    pub text: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// 当前视觉行是否由软换行衔接至下一视觉行（复制跨行译文时避免凭空插入硬换行）。
    pub soft_wrapped: bool,
}

/// 按与 [`draw_multiline_text_bgra`] 相同的 `parley` 排版参数，提取每条视觉行的局部像素框与文本。
pub fn layout_multiline_lines(
    text: &str,
    max_width: f32,
    font_px: f32,
    semibold: bool,
) -> Vec<WrappedTextLine> {
    if text.is_empty() {
        return Vec::new();
    }
    with_engine(|eng| {
        let weight = if semibold {
            FontWeight::SEMI_BOLD
        } else {
            FontWeight::NORMAL
        };
        let layout = eng.build_layout(
            text,
            font_px,
            None,
            weight,
            false,
            false,
            Some(max_width.max(32.0)),
        );
        let mut out = Vec::new();
        let mut cur_y = 0.0f32;
        for line in layout.lines() {
            let m = line.metrics();
            let y0 = cur_y.floor() as i32;
            let h = m.line_height.ceil().max(font_px.ceil()) as i32;
            cur_y += m.line_height;
            let range = line.text_range();
            let raw = text.get(range.clone()).unwrap_or("");
            let ends_hard_break = raw.ends_with('\n') || raw.ends_with('\r');
            let clean = raw.trim_end_matches(['\r', '\n']);
            if clean.is_empty() {
                continue;
            }
            let w = m.advance.ceil().max(1.0) as i32;
            out.push(WrappedTextLine {
                text: clean.to_string(),
                x: m.offset.floor() as i32,
                y: y0,
                width: w,
                height: h,
                soft_wrapped: !ends_hard_break && range.end < text.len(),
            });
        }
        out
    })
}

/// 跨平台测量多行自动换行文本边界尺寸。
pub fn measure_multiline_text(
    text: &str,
    max_width: f32,
    font_px: f32,
    semibold: bool,
) -> (i32, i32) {
    if text.is_empty() {
        return (0, font_px.ceil() as i32);
    }
    with_engine(|eng| {
        let weight = if semibold {
            FontWeight::SEMI_BOLD
        } else {
            FontWeight::NORMAL
        };
        let layout = eng.build_layout(
            text,
            font_px,
            None,
            weight,
            false,
            false,
            Some(max_width.max(32.0)),
        );
        (
            layout.full_width().max(layout.width()).ceil() as i32,
            layout.height().ceil() as i32,
        )
    })
}

struct PlacedGlyph {
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    data: std::sync::Arc<[u8]>,
}

fn collect_placed_glyphs(
    scale_cx: &mut ScaleContext,
    glyph_cache: &mut HashMap<GlyphCacheKey, Option<CachedGlyph>>,
    layout: &Layout<()>,
) -> Vec<PlacedGlyph> {
    let mut out = Vec::new();
    for line in layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            let run = glyph_run.run();
            // 零拷贝借用字体字节切片，避免每帧重复拷贝约 20MB 的中文字体文件。
            let font_blob = run.font().data.data();
            let font_id = run.font().data.id();
            let font_index = run.font().index as usize;
            let font_size = run.font_size();
            let norm_coords: Vec<i16> = run
                .normalized_coords()
                .iter()
                .map(|c| c.to_bits())
                .collect();
            let syn = run.synthesis();
            let embolden = if syn.embolden() {
                font_size * 0.04
            } else {
                0.0
            };
            let skew = syn.skew();
            let glyph_style = GlyphStyle {
                font_data: font_blob,
                font_id,
                font_index,
                font_size,
                norm_coords: &norm_coords,
                embolden,
                skew,
            };
            for glyph in glyph_run.positioned_glyphs() {
                if let Some(img) = ParleyEngine::rasterize_glyph_cached(
                    scale_cx,
                    glyph_cache,
                    &glyph_style,
                    glyph.id as u16,
                ) {
                    if img.w > 0 && img.h > 0 {
                        let gx = glyph.x.round() as i32 + img.left;
                        let gy = glyph.y.round() as i32 - img.top;
                        out.push(PlacedGlyph {
                            x: gx,
                            y: gy,
                            w: img.w,
                            h: img.h,
                            data: img.data,
                        });
                    }
                }
            }
        }
    }
    out
}

/// 跨平台测量画布标注文字（支持自定义字体族、粗斜体与按宽度自动换行）的排版尺寸 `(width, height)`。
pub fn measure_canvas_text_parley(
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
    with_engine(|eng| {
        let weight = if bold {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        };
        let layout = eng.build_layout(
            text,
            px,
            Some(font_family),
            weight,
            italic,
            false,
            max_width.map(|w| w.max(16.0)),
        );
        let w = layout.full_width().max(layout.width());
        let h = layout.height().max(px * 1.2);
        (w, h)
    })
}

/// 跨平台生成灰度抗锯齿文字 Alpha 掩码（`R=G=B` 无彩边），支持单行或按最大宽度自动换行。
/// 返回 `(mask, width, height, offset_x, offset_y)`，其中 `offset_x/offset_y` 为布局原点在掩码中的像素偏移。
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
    if text.is_empty() {
        return None;
    }
    with_engine(|eng| {
        let weight = if bold {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        };
        let layout = eng.build_layout(
            text,
            font_px.max(10) as f32,
            Some(font_family),
            weight,
            italic,
            false,
            max_width.map(|w| w.max(16.0)),
        );
        let text_w = layout.full_width().max(layout.width()).ceil() as i32;
        let text_h = layout.height().ceil() as i32;
        let glyphs = collect_placed_glyphs(&mut eng.scale_cx, &mut eng.glyph_cache, &layout);

        let mut min_x = 0i32;
        let mut min_y = 0i32;
        let mut max_x = text_w.max(1);
        let mut max_y = text_h.max(1);
        for g in &glyphs {
            min_x = min_x.min(g.x);
            min_y = min_y.min(g.y);
            max_x = max_x.max(g.x + g.w as i32);
            max_y = max_y.max(g.y + g.h as i32);
        }

        let pad_x = if italic { (font_px / 6).max(3) } else { 2 };
        let pad_y = 2i32;
        let w = (max_x - min_x + pad_x * 2).clamp(4, 4096);
        let h = (max_y - min_y + pad_y * 2).clamp(4, 4096);
        let off_x = if centered {
            (w - text_w) / 2
        } else {
            pad_x - min_x
        };
        let off_y = if centered {
            (h - text_h) / 2
        } else {
            pad_y - min_y
        };

        let mut mask = vec![0u8; (w as usize) * (h as usize)];
        for g in glyphs {
            for sy in 0..g.h {
                let dy = g.y + off_y + sy as i32;
                if dy < 0 || dy >= h {
                    continue;
                }
                let dst_row = dy as usize * w as usize;
                let src_row = sy * g.w;
                for sx in 0..g.w {
                    let dx = g.x + off_x + sx as i32;
                    if dx < 0 || dx >= w {
                        continue;
                    }
                    let a = g.data[src_row + sx];
                    let dst = &mut mask[dst_row + dx as usize];
                    *dst = (*dst).max(a);
                }
            }
        }
        Some((mask, w as usize, h as usize, off_x, off_y))
    })
}

/// 跨平台生成灰度抗锯齿文字 Alpha 掩码（`R=G=B` 无彩边），供标注文字/水印/序号与键鼠 HUD 共用。
pub fn rasterize_text_mask(
    text: &str,
    font_px: i32,
    bold: bool,
    italic: bool,
    centered: bool,
) -> Option<(Vec<u8>, usize, usize)> {
    rasterize_text_mask_wrapped(text, font_px, "", bold, italic, None, centered)
        .map(|(mask, w, h, _, _)| (mask, w, h))
}

/// 在纯 BGRA 像素缓冲上绘制多行自动换行文本（供全平台剪贴板贴图卡片等使用）。
#[allow(clippy::too_many_arguments)]
pub fn draw_multiline_text_bgra(
    bgra: &mut [u8],
    buf_w: usize,
    buf_h: usize,
    rect: PhysicalRect,
    text: &str,
    font_px: f32,
    semibold: bool,
    color: Rgba,
) {
    draw_multiline_text_bgra_clipped(
        bgra, buf_w, buf_h, rect, rect, text, font_px, semibold, color,
    );
}

/// 在纯 BGRA 像素缓冲上绘制带独立裁剪框的多行自动换行文本（供滚动译文视图严格裁剪使用）。
#[allow(clippy::too_many_arguments)]
pub fn draw_multiline_text_bgra_clipped(
    bgra: &mut [u8],
    buf_w: usize,
    buf_h: usize,
    layout_rect: PhysicalRect,
    clip_rect: PhysicalRect,
    text: &str,
    font_px: f32,
    semibold: bool,
    color: Rgba,
) {
    if text.is_empty()
        || buf_w == 0
        || buf_h == 0
        || layout_rect.width == 0
        || clip_rect.width == 0
        || clip_rect.height == 0
    {
        return;
    }
    let glyphs = with_engine(|eng| {
        let weight = if semibold {
            FontWeight::SEMI_BOLD
        } else {
            FontWeight::NORMAL
        };
        let layout = eng.build_layout(
            text,
            font_px,
            None,
            weight,
            false,
            false,
            Some(layout_rect.width as f32),
        );
        collect_placed_glyphs(&mut eng.scale_cx, &mut eng.glyph_cache, &layout)
    });
    blend_glyphs_bgra(
        bgra,
        buf_w,
        buf_h,
        layout_rect.x,
        layout_rect.y,
        (
            clip_rect.x,
            clip_rect.y,
            clip_rect.right(),
            clip_rect.bottom(),
        ),
        &glyphs,
        color,
    );
}

#[allow(clippy::too_many_arguments)]
fn blend_glyphs_bgra(
    bgra: &mut [u8],
    buf_w: usize,
    buf_h: usize,
    origin_x: i32,
    origin_y: i32,
    clip: (i32, i32, i32, i32),
    glyphs: &[PlacedGlyph],
    color: Rgba,
) {
    let clip_x0 = clip.0.max(0);
    let clip_y0 = clip.1.max(0);
    let clip_x1 = clip.2.min(buf_w as i32);
    let clip_y1 = clip.3.min(buf_h as i32);
    if clip_x1 <= clip_x0 || clip_y1 <= clip_y0 {
        return;
    }
    let fg_a = f32::from(color.a) / 255.0;
    for g in glyphs {
        for sy in 0..g.h {
            let dy = origin_y + g.y + sy as i32;
            if dy < clip_y0 || dy >= clip_y1 {
                continue;
            }
            let row_off = dy as usize * buf_w;
            let src_row = sy * g.w;
            for sx in 0..g.w {
                let dx = origin_x + g.x + sx as i32;
                if dx < clip_x0 || dx >= clip_x1 {
                    continue;
                }
                let cov = (f32::from(g.data[src_row + sx]) / 255.0) * fg_a;
                if cov <= 0.002 {
                    continue;
                }
                let inv = 1.0 - cov;
                let idx = (row_off + dx as usize) * 4;
                bgra[idx] = (f32::from(color.b) * cov + f32::from(bgra[idx]) * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                bgra[idx + 1] = (f32::from(color.g) * cov + f32::from(bgra[idx + 1]) * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                bgra[idx + 2] = (f32::from(color.r) * cov + f32::from(bgra[idx + 2]) * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let da = f32::from(bgra[idx + 3]) / 255.0;
                bgra[idx + 3] = ((cov + da * inv) * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// 截断超出 `max_width` 的单行文本并追加省略号 `…`（用于 `TextAlign::LeftEllipsis`）。
fn ellipsize_to_width(
    eng: &mut ParleyEngine,
    text: &str,
    font_family: Option<&str>,
    style: TextStyle,
    scale: f32,
    max_w: f32,
) -> String {
    let (font_px, weight, mono) = style_spec(style, scale);
    let full = eng.build_layout(text, font_px, font_family, weight, false, mono, None);
    if full.full_width().max(full.width()) <= max_w {
        return text.to_string();
    }
    let ellipsis = "…";
    let ell_w = {
        let l = eng.build_layout(ellipsis, font_px, font_family, weight, false, mono, None);
        l.full_width().max(l.width())
    };
    let budget = (max_w - ell_w).max(0.0);
    let mut out = String::new();
    for ch in text.chars() {
        let prev_len = out.len();
        out.push(ch);
        let l = eng.build_layout(&out, font_px, font_family, weight, false, mono, None);
        if l.full_width().max(l.width()) > budget {
            out.truncate(prev_len);
            break;
        }
    }
    out.push_str(ellipsis);
    out
}

/// 使用指定字体族在 BGRA 缓冲上绘制单行左对齐省略文本（用于字体下拉框自身字体预览）。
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
    if text.is_empty() || width <= 0 || height <= 0 || buf_w == 0 || buf_h == 0 {
        return;
    }
    with_engine(|eng| {
        let custom = (!font_family.trim().is_empty()).then_some(font_family.trim());
        let clipped = ellipsize_to_width(eng, text, custom, style, scale, width as f32);
        let (font_px, weight, mono) = style_spec(style, scale);
        let layout = eng.build_layout(&clipped, font_px, custom, weight, false, mono, None);
        let text_h = layout.height();
        let origin_y = y + ((height as f32 - text_h) * 0.5).round() as i32;
        let clip = (x, y - 4, x + width, y + height + 4);
        let glyphs = collect_placed_glyphs(&mut eng.scale_cx, &mut eng.glyph_cache, &layout);
        blend_glyphs_bgra(bgra, buf_w, buf_h, x, origin_y, clip, &glyphs, color);
    });
}

/// 在纯 BGRA 像素缓冲上批量绘制 `TextRun`（全平台替代 Win32 `FontSet::draw_runs`）。
pub fn draw_runs_bgra(bgra: &mut [u8], buf_w: usize, buf_h: usize, scale: f32, runs: &[TextRun]) {
    if runs.is_empty() || buf_w == 0 || buf_h == 0 {
        return;
    }
    with_engine(|eng| {
        for run in runs {
            if run.text.is_empty() || run.width <= 0 || run.height <= 0 {
                continue;
            }
            let text = if run.align == TextAlign::LeftEllipsis {
                Cow::Owned(ellipsize_to_width(
                    eng,
                    &run.text,
                    None,
                    run.style,
                    scale,
                    run.width as f32,
                ))
            } else {
                Cow::Borrowed(run.text.as_str())
            };
            let (font_px, weight, mono) = style_spec(run.style, scale);
            let layout = eng.build_layout(&text, font_px, None, weight, false, mono, None);
            let text_w = layout.full_width().max(layout.width());
            let text_h = layout.height();
            let origin_x = match run.align {
                TextAlign::Left | TextAlign::LeftEllipsis => run.x,
                TextAlign::Center => run.x + ((run.width as f32 - text_w) * 0.5).round() as i32,
            };
            let origin_y = run.y + ((run.height as f32 - text_h) * 0.5).round() as i32;
            let clip = match run.align {
                TextAlign::LeftEllipsis => {
                    (run.x, run.y - 6, run.x + run.width, run.y + run.height + 6)
                }
                TextAlign::Left => (
                    run.x - 4,
                    run.y - 6,
                    run.x + run.width + 24,
                    run.y + run.height + 6,
                ),
                TextAlign::Center => (
                    run.x - 20,
                    run.y - 6,
                    run.x + run.width + 20,
                    run.y + run.height + 6,
                ),
            };
            let glyphs = collect_placed_glyphs(&mut eng.scale_cx, &mut eng.glyph_cache, &layout);
            blend_glyphs_bgra(
                bgra, buf_w, buf_h, origin_x, origin_y, clip, &glyphs, run.color,
            );
        }
    });
}
