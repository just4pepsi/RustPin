//! 统一 SVG 图标渲染模块：全部工具栏、样式条、长截图、录屏与编辑器图标均来自
//! `assets/icons/` 下的官方 Lucide v1.94.0 SVG（ISC），应用图标使用 `assets/icon.svg`。

mod svg;

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;

use rustpin_core::{PhysicalRect, Rgba};

use crate::canvas::ToolKind;
use crate::render::Surface;
use crate::session::ToolbarAction;

/// 工具栏图标尺寸换算：Lucide 图标内容占 24×24 视口比例高于旧版手绘 SDF，按光学尺寸缩小至一致。
#[inline]
pub(crate) fn toolbar_icon_box_px(icon_scale: f32) -> f32 {
    16.5 * icon_scale
}

/// 二级样式条与设置侧边栏图标尺寸换算（基于 `scale` 映射到 24×24 图标盒）。
#[inline]
pub(crate) fn ui_icon_box_px(scale: f32) -> f32 {
    16.5 * scale
}

/// 统一收录全部运行时光栅化的 Lucide SVG 图标标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum LucideIcon {
    ArrowUpRight,
    Bold,
    Brush,
    Check,
    ChevronDown,
    ChevronUp,
    Circle,
    CircleArrowRight,
    CircleChevronsDown,
    CircleChevronsRight,
    CircleDot,
    CircleStop,
    Contrast,
    Copy,
    Crop,
    Download,
    Droplet,
    Eraser,
    ExternalLink,
    Grid3x3,
    ImagePlus,
    Italic,
    Keyboard,
    Languages,
    LayoutGrid,
    LineStyle,
    Minus,
    Mouse,
    MoveHorizontal,
    MoveVertical,
    Numbers,
    Pencil,
    Pin,
    QrCode,
    Redo2,
    ScanText,
    Spline,
    Square,
    SquareArrowDownExit,
    SquareDashed,
    SquarePause,
    SquarePlay,
    SquareRoundCorner,
    SquareSplitHorizontal,
    Type,
    TypeOutline,
    Undo2,
    Video,
    Volume2,
    VolumeX,
    X,
}

impl LucideIcon {
    const fn svg_bytes(self) -> &'static [u8] {
        match self {
            Self::ArrowUpRight => include_bytes!("../../../assets/icons/arrow-up-right.svg"),
            Self::Bold => include_bytes!("../../../assets/icons/bold.svg"),
            Self::Brush => include_bytes!("../../../assets/icons/brush.svg"),
            Self::Check => include_bytes!("../../../assets/icons/check.svg"),
            Self::ChevronDown => include_bytes!("../../../assets/icons/chevron-down.svg"),
            Self::ChevronUp => include_bytes!("../../../assets/icons/chevron-up.svg"),
            Self::Circle => include_bytes!("../../../assets/icons/circle.svg"),
            Self::CircleArrowRight => {
                include_bytes!("../../../assets/icons/circle-arrow-right.svg")
            }
            Self::CircleChevronsDown => {
                include_bytes!("../../../assets/icons/circle-chevrons-down.svg")
            }
            Self::CircleChevronsRight => {
                include_bytes!("../../../assets/icons/circle-chevrons-right.svg")
            }
            Self::CircleDot => include_bytes!("../../../assets/icons/circle-dot.svg"),
            Self::CircleStop => include_bytes!("../../../assets/icons/circle-stop.svg"),
            Self::Contrast => include_bytes!("../../../assets/icons/contrast.svg"),
            Self::Copy => include_bytes!("../../../assets/icons/copy.svg"),
            Self::Crop => include_bytes!("../../../assets/icons/crop.svg"),
            Self::Download => include_bytes!("../../../assets/icons/download.svg"),
            Self::Droplet => include_bytes!("../../../assets/icons/droplet.svg"),
            Self::Eraser => include_bytes!("../../../assets/icons/eraser.svg"),
            Self::ExternalLink => include_bytes!("../../../assets/icons/external-link.svg"),
            Self::Grid3x3 => include_bytes!("../../../assets/icons/grid-3x3.svg"),
            Self::ImagePlus => include_bytes!("../../../assets/icons/image-plus.svg"),
            Self::Italic => include_bytes!("../../../assets/icons/italic.svg"),
            Self::Keyboard => include_bytes!("../../../assets/icons/keyboard.svg"),
            Self::Languages => include_bytes!("../../../assets/icons/languages.svg"),
            Self::LayoutGrid => include_bytes!("../../../assets/icons/layout-grid.svg"),
            Self::LineStyle => include_bytes!("../../../assets/icons/line-style.svg"),
            Self::Minus => include_bytes!("../../../assets/icons/minus.svg"),
            Self::Mouse => include_bytes!("../../../assets/icons/mouse.svg"),
            Self::MoveHorizontal => include_bytes!("../../../assets/icons/move-horizontal.svg"),
            Self::MoveVertical => include_bytes!("../../../assets/icons/move-vertical.svg"),
            Self::Numbers => include_bytes!("../../../assets/icons/numbers.svg"),
            Self::Pencil => include_bytes!("../../../assets/icons/pencil.svg"),
            Self::Pin => include_bytes!("../../../assets/icons/pin.svg"),
            Self::QrCode => include_bytes!("../../../assets/icons/qr-code.svg"),
            Self::Redo2 => include_bytes!("../../../assets/icons/redo-2.svg"),
            Self::ScanText => include_bytes!("../../../assets/icons/scan-text.svg"),
            Self::Spline => include_bytes!("../../../assets/icons/spline.svg"),
            Self::Square => include_bytes!("../../../assets/icons/square.svg"),
            Self::SquareArrowDownExit => {
                include_bytes!("../../../assets/icons/square-arrow-down-exit.svg")
            }
            Self::SquareDashed => include_bytes!("../../../assets/icons/square-dashed.svg"),
            Self::SquarePause => include_bytes!("../../../assets/icons/square-pause.svg"),
            Self::SquarePlay => include_bytes!("../../../assets/icons/square-play.svg"),
            Self::SquareRoundCorner => {
                include_bytes!("../../../assets/icons/square-round-corner.svg")
            }
            Self::SquareSplitHorizontal => {
                include_bytes!("../../../assets/icons/square-split-horizontal.svg")
            }
            Self::Type => include_bytes!("../../../assets/icons/type.svg"),
            Self::TypeOutline => include_bytes!("../../../assets/icons/type-outline.svg"),
            Self::Undo2 => include_bytes!("../../../assets/icons/undo-2.svg"),
            Self::Video => include_bytes!("../../../assets/icons/video.svg"),
            Self::Volume2 => include_bytes!("../../../assets/icons/volume-2.svg"),
            Self::VolumeX => include_bytes!("../../../assets/icons/volume-x.svg"),
            Self::X => include_bytes!("../../../assets/icons/x.svg"),
        }
    }

    /// 少数留白过大的 Lucide 图标（如箭头、叉号）需要轻微光学补偿，使整排视觉体量一致。
    const fn optical_scale(self) -> f32 {
        match self {
            Self::ArrowUpRight => 1.25,
            Self::X => 1.12,
            _ => 1.0,
        }
    }
}

thread_local! {
    static ICON_MASK_CACHE: RefCell<HashMap<(LucideIcon, u32), Vec<u8>>> =
        RefCell::new(HashMap::new());
    static SCALED_APP_ICONS: RefCell<Vec<(u32, u32, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
}

/// 释放当前线程缓存的 SVG Alpha 掩码、应用图标与 Direct2D 渲染器上下文。
pub(crate) fn release_svg_cache() {
    ICON_MASK_CACHE.with(|cache| cache.borrow_mut().clear());
    SCALED_APP_ICONS.with(|cache| cache.borrow_mut().clear());
    svg::release_renderer();
}

/// 从线程级缓存获取（或首次光栅化）指定像素尺寸的 Lucide 图标 Alpha 掩码并按 `color` 着色合成。
fn draw_lucide(
    surface: &mut Surface<'_>,
    icon: LucideIcon,
    cx: f32,
    cy: f32,
    box_px: f32,
    color: Rgba,
) {
    let size = (box_px * icon.optical_scale()).round().clamp(8.0, 256.0) as u32;
    let x0 = (cx - size as f32 * 0.5).round() as i32;
    let y0 = (cy - size as f32 * 0.5).round() as i32;

    ICON_MASK_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        let mask = match map.get(&(icon, size)) {
            Some(existing) => existing,
            None => {
                let Some(rasterized) = svg::rasterize_icon_mask(icon.svg_bytes(), size) else {
                    return;
                };
                map.entry((icon, size)).or_insert(rasterized)
            }
        };

        let size_i = size as i32;
        for dy in 0..size_i {
            let row = (dy as usize) * (size as usize);
            for dx in 0..size_i {
                let alpha = mask[row + dx as usize];
                if alpha == 0 {
                    continue;
                }
                surface.blend_pixel(x0 + dx, y0 + dy, color, alpha as f32 / 255.0);
            }
        }
    });
}

// ============================================================================
// 主工具栏图标（全部使用 Lucide 官方 SVG）
// ============================================================================

pub(crate) fn draw_toolbar_icon(
    surface: &mut Surface<'_>,
    action: ToolbarAction,
    cx: f32,
    cy: f32,
    icon_scale: f32,
    color: Rgba,
) {
    let box_px = toolbar_icon_box_px(icon_scale);
    draw_toolbar_icon_sized(surface, action, cx, cy, box_px, color);
}

pub(crate) fn draw_toolbar_icon_sized(
    surface: &mut Surface<'_>,
    action: ToolbarAction,
    cx: f32,
    cy: f32,
    box_px: f32,
    color: Rgba,
) {
    let icon = match action {
        ToolbarAction::Tool(ToolKind::Shape) => LucideIcon::Square,
        ToolbarAction::Tool(ToolKind::Pen) => LucideIcon::Pencil,
        ToolbarAction::Tool(ToolKind::Arrow) => LucideIcon::ArrowUpRight,
        ToolbarAction::Tool(ToolKind::Polyline) => LucideIcon::Spline,
        ToolbarAction::Tool(ToolKind::Text) => LucideIcon::Type,
        ToolbarAction::Tool(ToolKind::Watermark) => LucideIcon::Droplet,
        ToolbarAction::Tool(ToolKind::Step) => LucideIcon::Numbers,
        ToolbarAction::Tool(ToolKind::Mosaic) => LucideIcon::Grid3x3,
        ToolbarAction::Tool(ToolKind::Eraser) => LucideIcon::Eraser,
        ToolbarAction::Undo => LucideIcon::Undo2,
        ToolbarAction::LongScreenshot => LucideIcon::SquareArrowDownExit,
        ToolbarAction::RecordScreen => LucideIcon::Video,
        ToolbarAction::CopyText => LucideIcon::ScanText,
        ToolbarAction::Translate => LucideIcon::Languages,
        ToolbarAction::Pin => LucideIcon::Pin,
        ToolbarAction::Save => LucideIcon::Download,
        ToolbarAction::Cancel => LucideIcon::X,
        ToolbarAction::Copy => LucideIcon::Copy,
        ToolbarAction::QrCode => LucideIcon::QrCode,
        ToolbarAction::ToggleArrowMenu
        | ToolbarAction::ToggleTextMenu
        | ToolbarAction::SelectArrowGroupTool(_)
        | ToolbarAction::SelectTextGroupTool(_)
        | ToolbarAction::QrCopy
        | ToolbarAction::QrOpenUrl
        | ToolbarAction::QrPrev
        | ToolbarAction::QrNext => return,
    };
    draw_lucide(surface, icon, cx, cy, box_px, color);
}

// ============================================================================
// 二级样式条、长截图栏、录屏栏与图像编辑器图标
// ============================================================================

/// 二级样式条：圆角矩形图标。
pub(crate) fn draw_shape_rect_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::Square,
        cx,
        cy,
        ui_icon_box_px(scale),
        color,
    );
}

/// 二级样式条：圆形/椭圆图标。
pub(crate) fn draw_shape_ellipse_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::Circle,
        cx,
        cy,
        ui_icon_box_px(scale),
        color,
    );
}

/// 二级样式条：圆角调整图标。
pub(crate) fn draw_corner_radius_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::SquareRoundCorner,
        cx,
        cy,
        ui_icon_box_px(scale),
        color,
    );
}

/// 二级样式条：粗细 / 大小图标。
pub(crate) fn draw_thickness_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::LineStyle,
        cx,
        cy,
        ui_icon_box_px(scale),
        color,
    );
}

/// 二级样式条：加粗图标。
pub(crate) fn draw_text_bold_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::Bold,
        cx,
        cy,
        ui_icon_box_px(scale),
        color,
    );
}

/// 二级样式条：斜体图标。
pub(crate) fn draw_text_italic_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::Italic,
        cx,
        cy,
        ui_icon_box_px(scale),
        color,
    );
}

/// 二级样式条：文字描边图标。
pub(crate) fn draw_text_outline_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::TypeOutline,
        cx,
        cy,
        ui_icon_box_px(scale),
        color,
    );
}

/// 二级样式条：透明度图标。
pub(crate) fn draw_opacity_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::Contrast,
        cx,
        cy,
        ui_icon_box_px(scale),
        color,
    );
}

/// 二级样式条：水印平铺间距图标。
pub(crate) fn draw_spacing_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::LayoutGrid,
        cx,
        cy,
        ui_icon_box_px(scale),
        color,
    );
}

/// 二级样式条：矩形框选模式图标。
pub(crate) fn draw_mode_rect_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::SquareDashed,
        cx,
        cy,
        ui_icon_box_px(scale),
        color,
    );
}

/// 二级样式条：自由笔刷涂抹模式图标。
pub(crate) fn draw_mode_brush_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::Brush,
        cx,
        cy,
        ui_icon_box_px(scale),
        color,
    );
}

/// 统一勾选图标。
pub(crate) fn draw_checkmark_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    box_px: f32,
    color: Rgba,
) {
    draw_lucide(surface, LucideIcon::Check, cx, cy, box_px, color);
}

/// 统一下拉 / 收起小箭头图标。
pub(crate) fn draw_chevron_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    up: bool,
    color: Rgba,
) {
    let icon = if up {
        LucideIcon::ChevronUp
    } else {
        LucideIcon::ChevronDown
    };
    draw_lucide(surface, icon, cx, cy, 11.0 * scale, color);
}

/// 长截图工具栏：纵向双箭头尺寸指示图标。
pub(crate) fn draw_vertical_resize_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::MoveVertical,
        cx,
        cy,
        ui_icon_box_px(scale),
        color,
    );
}

/// 长截图工具栏：横向双箭头尺寸指示图标。
pub(crate) fn draw_horizontal_resize_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::MoveHorizontal,
        cx,
        cy,
        ui_icon_box_px(scale),
        color,
    );
}

/// 长截图工具栏：自动滚动图标（支持纵向 / 横向及运行态切换）。
pub(crate) fn draw_autoscroll_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    icon_scale: f32,
    horizontal: bool,
    anim_phase: Option<f32>,
    color: Rgba,
) {
    let icon = match (horizontal, anim_phase.is_some()) {
        (false, false) => LucideIcon::Mouse,
        (true, false) => LucideIcon::CircleArrowRight,
        (false, true) => LucideIcon::CircleChevronsDown,
        (true, true) => LucideIcon::CircleChevronsRight,
    };
    draw_lucide(
        surface,
        icon,
        cx,
        cy,
        toolbar_icon_box_px(icon_scale),
        color,
    );
}

/// 录屏工具栏：扬声器声音图标。
pub(crate) fn draw_audio_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    icon_scale: f32,
    active: bool,
    color: Rgba,
) {
    let icon = if active {
        LucideIcon::Volume2
    } else {
        LucideIcon::VolumeX
    };
    draw_lucide(
        surface,
        icon,
        cx,
        cy,
        toolbar_icon_box_px(icon_scale),
        color,
    );
}

/// 录屏工具栏：键盘图标。
pub(crate) fn draw_keyboard_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    box_px: f32,
    color: Rgba,
) {
    draw_lucide(surface, LucideIcon::Keyboard, cx, cy, box_px, color);
}

/// 录屏工具栏：开始 / 停止录制图标。
pub(crate) fn draw_record_toggle_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    icon_scale: f32,
    recording: bool,
    color: Rgba,
) {
    let icon = if recording {
        LucideIcon::CircleStop
    } else {
        LucideIcon::CircleDot
    };
    draw_lucide(
        surface,
        icon,
        cx,
        cy,
        toolbar_icon_box_px(icon_scale),
        color,
    );
}

/// 录屏工具栏：暂停 / 继续录制图标。
pub(crate) fn draw_pause_toggle_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    icon_scale: f32,
    paused: bool,
    color: Rgba,
) {
    let icon = if paused {
        LucideIcon::SquarePlay
    } else {
        LucideIcon::SquarePause
    };
    draw_lucide(
        surface,
        icon,
        cx,
        cy,
        toolbar_icon_box_px(icon_scale),
        color,
    );
}

/// 长截图工具栏：编辑图片图标。
pub(crate) fn draw_image_edit_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    icon_scale: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::ImagePlus,
        cx,
        cy,
        toolbar_icon_box_px(icon_scale),
        color,
    );
}

/// 图像编辑器：条带裁切图标。
pub(crate) fn draw_strip_cut_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    box_px: f32,
    color: Rgba,
) {
    draw_lucide(
        surface,
        LucideIcon::SquareSplitHorizontal,
        cx,
        cy,
        box_px,
        color,
    );
}

/// 图像编辑器：框选裁剪图标。
pub(crate) fn draw_crop_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    box_px: f32,
    color: Rgba,
) {
    draw_lucide(surface, LucideIcon::Crop, cx, cy, box_px, color);
}

/// 图像编辑器：重做图标。
pub(crate) fn draw_redo_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    box_px: f32,
    color: Rgba,
) {
    draw_lucide(surface, LucideIcon::Redo2, cx, cy, box_px, color);
}

/// 图像编辑器标题栏：最小化图标。
pub(crate) fn draw_minimize_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    box_px: f32,
    color: Rgba,
) {
    draw_lucide(surface, LucideIcon::Minus, cx, cy, box_px, color);
}

/// 外部链接跳转图标。
pub(crate) fn draw_external_link_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    box_px: f32,
    color: Rgba,
) {
    draw_lucide(surface, LucideIcon::ExternalLink, cx, cy, box_px, color);
}

/// 优先按目标尺寸渲染内嵌 SVG，系统不支持时回退 PNG；缓存像素避免反复初始化渲染器。
pub(crate) fn draw_app_icon(surface: &mut Surface<'_>, rect: PhysicalRect) {
    let dw = rect.width as i32;
    let dh = rect.height as i32;
    if dw <= 0 || dh <= 0 {
        return;
    }

    SCALED_APP_ICONS.with(|cache| {
        let mut list = cache.borrow_mut();
        let idx = if let Some(pos) = list
            .iter()
            .position(|(w, h, _)| *w == rect.width && *h == rect.height)
        {
            pos
        } else {
            let Some(scaled) = svg::rasterize(
                include_bytes!("../../../assets/icon.svg"),
                rect.width,
                rect.height,
            )
            .or_else(|| decode_and_scale_app_icon(rect.width, rect.height)) else {
                return;
            };
            if list.len() >= 4 {
                list.remove(0);
            }
            list.push((rect.width, rect.height, scaled));
            list.len() - 1
        };

        let (_, _, rgba) = &list[idx];
        for dy in 0..dh {
            let row = (dy as usize) * (dw as usize);
            for dx in 0..dw {
                let off = (row + dx as usize) * 4;
                let a = rgba[off + 3];
                if a == 0 {
                    continue;
                }
                let c = Rgba::new(rgba[off], rgba[off + 1], rgba[off + 2], a);
                surface.blend_pixel(rect.x + dx, rect.y + dy, c, 1.0);
            }
        }
    });
}

fn decode_and_scale_app_icon(target_w: u32, target_h: u32) -> Option<Vec<u8>> {
    const ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");
    let mut decoder = png::Decoder::new(Cursor::new(ICON_PNG));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];
    let src_w = info.width;
    let src_h = info.height;
    if src_w == 0 || src_h == 0 || target_w == 0 || target_h == 0 {
        return None;
    }

    let rgba_owned: Vec<u8>;
    let rgba: &[u8] = match info.color_type {
        png::ColorType::Rgba => bytes,
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((src_w * src_h * 4) as usize);
            for px in bytes.as_chunks::<3>().0 {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            rgba_owned = out;
            &rgba_owned
        }
        _ => return None,
    };

    // 使用预乘 Alpha 区域盒式下采样，将 256×256 系统应用图标无锯齿缩放至标题栏尺寸。
    let mut dst = vec![0u8; (target_w as usize) * (target_h as usize) * 4];
    let scale_x = src_w as f32 / target_w as f32;
    let scale_y = src_h as f32 / target_h as f32;
    for dy in 0..target_h {
        let sy0 = ((dy as f32 * scale_y).floor() as u32).min(src_h - 1);
        let sy1 = (((dy + 1) as f32 * scale_y).ceil() as u32).clamp(sy0 + 1, src_h);
        for dx in 0..target_w {
            let sx0 = ((dx as f32 * scale_x).floor() as u32).min(src_w - 1);
            let sx1 = (((dx + 1) as f32 * scale_x).ceil() as u32).clamp(sx0 + 1, src_w);
            let (mut sr, mut sg, mut sb, mut sa) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            let mut cnt = 0.0f32;
            for sy in sy0..sy1 {
                let row = (sy * src_w) as usize;
                for sx in sx0..sx1 {
                    let idx = (row + sx as usize) * 4;
                    let a = rgba[idx + 3] as f32 / 255.0;
                    sr += rgba[idx] as f32 * a;
                    sg += rgba[idx + 1] as f32 * a;
                    sb += rgba[idx + 2] as f32 * a;
                    sa += a;
                    cnt += 1.0;
                }
            }
            let avg_a = (sa / cnt).clamp(0.0, 1.0);
            if avg_a <= 0.002 {
                continue;
            }
            let inv_sa = 1.0 / sa.max(1e-6);
            let out_off = ((dy * target_w + dx) as usize) * 4;
            dst[out_off] = (sr * inv_sa).round().clamp(0.0, 255.0) as u8;
            dst[out_off + 1] = (sg * inv_sa).round().clamp(0.0, 255.0) as u8;
            dst[out_off + 2] = (sb * inv_sa).round().clamp(0.0, 255.0) as u8;
            dst[out_off + 3] = (avg_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    Some(dst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ACCENT, DANGER, TOOLBAR_HOVER, TOOLBAR_ICON, WHITE};

    #[test]
    fn all_toolbar_icons_render_visible_pixels_and_centered_balance() {
        for &action in &ToolbarAction::ALL {
            let mut buf = vec![0u8; 48 * 48 * 4];
            let mut surface = Surface::new(48, 48, &mut buf);
            surface.fill_rect(0, 0, 48, 48, WHITE);
            draw_toolbar_icon(&mut surface, action, 24.0, 24.0, 1.24, TOOLBAR_ICON);

            let mut count = 0usize;
            let mut min_x = 48usize;
            let mut max_x = 0usize;
            let mut min_y = 48usize;
            let mut max_y = 0usize;
            for y in 0..48 {
                for x in 0..48 {
                    let idx = (y * 48 + x) * 4;
                    if buf[idx] < 245 || buf[idx + 1] < 245 || buf[idx + 2] < 245 {
                        count += 1;
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
            assert!(count > 20, "{action:?} rendered too few pixels: {count}");
            let w = max_x - min_x + 1;
            let h = max_y - min_y + 1;
            assert!(
                (12..=26).contains(&w) && (12..=26).contains(&h),
                "{action:?} optical bbox out of unified range: {w}x{h} ({min_x}..={max_x}, {min_y}..={max_y})"
            );
        }
    }

    #[test]
    fn copy_icon_stays_transparent_on_hover_background() {
        let mut buf = vec![0u8; 48 * 48 * 4];
        let mut surface = Surface::new(48, 48, &mut buf);
        surface.fill_rect(0, 0, 48, 48, TOOLBAR_HOVER);
        draw_toolbar_icon(
            &mut surface,
            ToolbarAction::Copy,
            24.0,
            24.0,
            1.24,
            TOOLBAR_ICON,
        );
        // 前卡片内部中心 (26, 26) 必须保持 TOOLBAR_HOVER，而不能被硬编码白底污染。
        let idx = (26 * 48 + 26) * 4;
        assert_eq!(
            [buf[idx + 2], buf[idx + 1], buf[idx]],
            [TOOLBAR_HOVER.r, TOOLBAR_HOVER.g, TOOLBAR_HOVER.b]
        );
    }

    #[test]
    fn secondary_and_utility_icons_render_cleanly() {
        type IconDrawFn = fn(&mut Surface<'_>);
        let mut buf = vec![0u8; 48 * 48 * 4];
        let draw_fns: &[(&str, IconDrawFn)] = &[
            ("polyline", |s| {
                draw_toolbar_icon(
                    s,
                    ToolbarAction::Tool(ToolKind::Polyline),
                    24.0,
                    24.0,
                    1.24,
                    TOOLBAR_ICON,
                )
            }),
            ("watermark", |s| {
                draw_toolbar_icon(
                    s,
                    ToolbarAction::Tool(ToolKind::Watermark),
                    24.0,
                    24.0,
                    1.24,
                    TOOLBAR_ICON,
                )
            }),
            ("opacity", |s| {
                draw_opacity_icon(s, 24.0, 24.0, 1.5, TOOLBAR_ICON)
            }),
            ("spacing", |s| {
                draw_spacing_icon(s, 24.0, 24.0, 1.5, TOOLBAR_ICON)
            }),
            ("shape_rect", |s| {
                draw_shape_rect_icon(s, 24.0, 24.0, 1.5, TOOLBAR_ICON)
            }),
            ("shape_ellipse", |s| {
                draw_shape_ellipse_icon(s, 24.0, 24.0, 1.5, TOOLBAR_ICON)
            }),
            ("corner_radius", |s| {
                draw_corner_radius_icon(s, 24.0, 24.0, 1.5, TOOLBAR_ICON)
            }),
            ("thickness", |s| {
                draw_thickness_icon(s, 24.0, 24.0, 1.5, TOOLBAR_ICON)
            }),
            ("text_bold", |s| {
                draw_text_bold_icon(s, 24.0, 24.0, 1.5, TOOLBAR_ICON)
            }),
            ("text_italic", |s| {
                draw_text_italic_icon(s, 24.0, 24.0, 1.5, TOOLBAR_ICON)
            }),
            ("text_outline", |s| {
                draw_text_outline_icon(s, 24.0, 24.0, 1.5, ACCENT)
            }),
            ("mode_rect", |s| {
                draw_mode_rect_icon(s, 24.0, 24.0, 1.5, TOOLBAR_ICON)
            }),
            ("mode_brush", |s| {
                draw_mode_brush_icon(s, 24.0, 24.0, 1.5, ACCENT)
            }),
            ("vertical_resize", |s| {
                draw_vertical_resize_icon(s, 24.0, 24.0, 1.5, TOOLBAR_ICON)
            }),
            ("horizontal_resize", |s| {
                draw_horizontal_resize_icon(s, 24.0, 24.0, 1.5, TOOLBAR_ICON)
            }),
            ("autoscroll_v", |s| {
                draw_autoscroll_icon(s, 24.0, 24.0, 1.24, false, None, TOOLBAR_ICON)
            }),
            ("autoscroll_h", |s| {
                draw_autoscroll_icon(s, 24.0, 24.0, 1.24, true, Some(0.25), ACCENT)
            }),
            ("audio_on", |s| {
                draw_audio_icon(s, 24.0, 24.0, 1.24, true, ACCENT)
            }),
            ("audio_off", |s| {
                draw_audio_icon(s, 24.0, 24.0, 1.24, false, TOOLBAR_ICON)
            }),
            ("keyboard", |s| {
                draw_keyboard_icon(s, 24.0, 24.0, 22.0, TOOLBAR_ICON)
            }),
            ("record_toggle", |s| {
                draw_record_toggle_icon(s, 24.0, 24.0, 1.24, false, DANGER)
            }),
            ("record_stop", |s| {
                draw_record_toggle_icon(s, 24.0, 24.0, 1.24, true, DANGER)
            }),
            ("pause_toggle", |s| {
                draw_pause_toggle_icon(s, 24.0, 24.0, 1.24, true, ACCENT)
            }),
            ("pause_active", |s| {
                draw_pause_toggle_icon(s, 24.0, 24.0, 1.24, false, TOOLBAR_ICON)
            }),
            ("image_edit", |s| {
                draw_image_edit_icon(s, 24.0, 24.0, 1.24, TOOLBAR_ICON)
            }),
            ("strip_cut", |s| {
                draw_strip_cut_icon(s, 24.0, 24.0, 22.0, TOOLBAR_ICON)
            }),
            ("crop", |s| {
                draw_crop_icon(s, 24.0, 24.0, 22.0, TOOLBAR_ICON)
            }),
            ("redo", |s| {
                draw_redo_icon(s, 24.0, 24.0, 22.0, TOOLBAR_ICON)
            }),
            ("minimize", |s| {
                draw_minimize_icon(s, 24.0, 24.0, 22.0, TOOLBAR_ICON)
            }),
            ("app_icon", |s| {
                draw_app_icon(s, PhysicalRect::new(13, 13, 22, 22))
            }),
            ("external_link", |s| {
                draw_external_link_icon(s, 24.0, 24.0, 20.0, ACCENT)
            }),
        ];

        for (name, draw_fn) in draw_fns {
            buf.fill(255);
            let mut surface = Surface::new(48, 48, &mut buf);
            draw_fn(&mut surface);
            let painted = buf
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[0] < 245 || px[1] < 245 || px[2] < 245)
                .count();
            assert!(
                painted > 15,
                "icon {name} rendered too few pixels: {painted}"
            );
        }
    }
}
