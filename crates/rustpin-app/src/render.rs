use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalPoint, PhysicalRect, Rgba};

use crate::canvas::{
    ArrowStyle, LineStyle, MosaicEffect, ShapeKind, StepFormat, StrokeMode, ToolKind, COLOR_PALETTE,
};
use crate::floating_ui::{draw_tooltip_card, measure_tooltip};
pub(crate) use crate::icons::draw_toolbar_icon;
use crate::icons::{
    draw_checkmark_icon, draw_chevron_icon, draw_corner_radius_icon, draw_mode_brush_icon,
    draw_mode_rect_icon, draw_shape_ellipse_icon, draw_shape_rect_icon, draw_text_bold_icon,
    draw_text_italic_icon, draw_text_outline_icon, draw_thickness_icon, fill_triangle_aa,
};
use crate::session::{
    CaptureSession, ColorFormat, DragMode, PopupLayout, ResizeHandle, ShapeHit, SliderTarget,
    StylePopover, StyleWidget, ToolbarAction,
};
use crate::text::{TextAlign, TextRun, TextStyle};
use crate::theme::{
    ToolbarTheme, ACCENT, ACCENT_SOFT, CONTRAST_OUTLINE, DANGER, GLASS_BG, GLASS_BORDER,
    GLASS_DIVIDER, TEXT_HINT, TEXT_PRIMARY, TEXT_SECONDARY, TOOLBAR_ACTIVE, TOOLBAR_BG,
    TOOLBAR_BORDER, TOOLBAR_GRIP, TOOLBAR_HOVER, TOOLBAR_ICON, TOOLBAR_ICON_DISABLED, WHITE,
};

/// 预计算单块显示器的原图与压暗底图，使每帧重绘退化为纯 memcpy，避免高刷屏拖拽掉帧。
pub struct MonitorCache {
    raw_bgra: Vec<u8>,
    veiled_bgra: Vec<u8>,
}

impl MonitorCache {
    pub fn build(snapshot: &CapturedFrame, monitor: &MonitorInfo) -> Self {
        let mb = monitor.bounds;
        let w = mb.width as usize;
        let h = mb.height as usize;
        let src_x0 = (mb.x - snapshot.bounds.x).max(0) as usize;
        let src_y0 = (mb.y - snapshot.bounds.y).max(0) as usize;
        let byte_len = w * h * 4;

        let mut raw_bgra = vec![0u8; byte_len];
        let mut veiled_bgra = vec![0u8; byte_len];

        for y in 0..h {
            let Some(src_row) = snapshot.row_bytes((src_y0 + y) as u32) else {
                continue;
            };
            let src_slice = &src_row[src_x0 * 4..(src_x0 + w) * 4];
            let dst_range = y * w * 4..(y + 1) * w * 4;
            raw_bgra[dst_range.clone()].copy_from_slice(src_slice);
            for (&[b, g, r, _], d) in src_slice
                .as_chunks::<4>()
                .0
                .iter()
                .zip(veiled_bgra[dst_range].as_chunks_mut::<4>().0.iter_mut())
            {
                *d = [
                    ((b as u32 * 138) >> 8) as u8,
                    ((g as u32 * 138) >> 8) as u8,
                    ((r as u32 * 138) >> 8) as u8,
                    255,
                ];
            }
        }

        Self {
            raw_bgra,
            veiled_bgra,
        }
    }
}

pub(crate) struct Surface<'a> {
    width: usize,
    height: usize,
    bgra: &'a mut [u8],
}

impl<'a> Surface<'a> {
    pub(crate) fn new(width: usize, height: usize, bgra: &'a mut [u8]) -> Self {
        Self {
            width,
            height,
            bgra,
        }
    }

    #[inline]
    pub(crate) fn width(&self) -> usize {
        self.width
    }

    #[inline]
    pub(crate) fn height(&self) -> usize {
        self.height
    }

    #[inline]
    pub(crate) fn blend_pixel(&mut self, x: i32, y: i32, c: Rgba, alpha_scale: f32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let a = ((c.a as f32) * alpha_scale).round().clamp(0.0, 255.0) as u32;
        if a == 0 {
            return;
        }
        let idx = (y as usize * self.width + x as usize) * 4;
        if a == 255 {
            self.bgra[idx] = c.b;
            self.bgra[idx + 1] = c.g;
            self.bgra[idx + 2] = c.r;
            self.bgra[idx + 3] = 255;
        } else {
            let inv = 255 - a;
            self.bgra[idx] = ((c.b as u32 * a + self.bgra[idx] as u32 * inv) / 255) as u8;
            self.bgra[idx + 1] = ((c.g as u32 * a + self.bgra[idx + 1] as u32 * inv) / 255) as u8;
            self.bgra[idx + 2] = ((c.r as u32 * a + self.bgra[idx + 2] as u32 * inv) / 255) as u8;
            self.bgra[idx + 3] = 255;
        }
    }

    pub(crate) fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Rgba) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width as i32);
        let y1 = (y + h).min(self.height as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        if c.a == 255 {
            for py in y0..y1 {
                let row_start = (py as usize * self.width + x0 as usize) * 4;
                let row = &mut self.bgra[row_start..row_start + (x1 - x0) as usize * 4];
                for px in row.as_chunks_mut::<4>().0 {
                    *px = [c.b, c.g, c.r, 255];
                }
            }
        } else {
            let a = c.a as u32;
            let inv = 255 - a;
            for py in y0..y1 {
                let row_start = (py as usize * self.width + x0 as usize) * 4;
                let row = &mut self.bgra[row_start..row_start + (x1 - x0) as usize * 4];
                for px in row.as_chunks_mut::<4>().0 {
                    px[0] = ((c.b as u32 * a + px[0] as u32 * inv) / 255) as u8;
                    px[1] = ((c.g as u32 * a + px[1] as u32 * inv) / 255) as u8;
                    px[2] = ((c.r as u32 * a + px[2] as u32 * inv) / 255) as u8;
                    px[3] = 255;
                }
            }
        }
    }

    fn stroke_rect(&mut self, x: i32, y: i32, w: i32, h: i32, thickness: i32, c: Rgba) {
        self.fill_rect(x, y, w, thickness, c);
        self.fill_rect(x, y + h - thickness, w, thickness, c);
        self.fill_rect(x, y + thickness, thickness, (h - thickness * 2).max(0), c);
        self.fill_rect(
            x + w - thickness,
            y + thickness,
            thickness,
            (h - thickness * 2).max(0),
            c,
        );
    }

    /// 仅在四个圆角正方形区域计算 SDF，中间与上下平直段直接走整行填充，兼顾抗锯齿与高帧率。
    pub(crate) fn fill_rounded_rect(&mut self, r: PhysicalRect, radius: f32, c: Rgba) {
        let corner = (radius.ceil() as i32)
            .min(r.width as i32 / 2)
            .min(r.height as i32 / 2);
        if corner <= 0 {
            self.fill_rect(r.x, r.y, r.width as i32, r.height as i32, c);
            return;
        }

        let mid_h = r.height as i32 - corner * 2;
        if mid_h > 0 {
            self.fill_rect(r.x, r.y + corner, r.width as i32, mid_h, c);
        }

        let cx = r.x as f32 + r.width as f32 * 0.5;
        let cy = r.y as f32 + r.height as f32 * 0.5;
        let hx = r.width as f32 * 0.5 - radius;
        let hy = r.height as f32 * 0.5 - radius;
        let mid_w = r.width as i32 - corner * 2;
        let split_horizontal = radius >= 0.5 && mid_w > 0;

        for band in [r.y..r.y + corner, r.bottom() - corner..r.bottom()] {
            let y0 = band.start.max(0);
            let y1 = band.end.min(self.height as i32);
            if y1 <= y0 {
                continue;
            }
            if split_horizontal {
                self.fill_rect(r.x + corner, y0, mid_w, y1 - y0, c);
                let lx0 = r.x.max(0);
                let lx1 = (r.x + corner).min(self.width as i32);
                let rx0 = (r.right() - corner).max(0);
                let rx1 = r.right().min(self.width as i32);
                for py in y0..y1 {
                    let dy = (py as f32 + 0.5 - cy).abs() - hy;
                    for px in lx0..lx1 {
                        let dx = (px as f32 + 0.5 - cx).abs() - hx;
                        let cov = (0.5 - sd_rounded_box(dx, dy, radius)).clamp(0.0, 1.0);
                        if cov > 0.0 {
                            self.blend_pixel(px, py, c, cov);
                        }
                    }
                    for px in rx0..rx1 {
                        let dx = (px as f32 + 0.5 - cx).abs() - hx;
                        let cov = (0.5 - sd_rounded_box(dx, dy, radius)).clamp(0.0, 1.0);
                        if cov > 0.0 {
                            self.blend_pixel(px, py, c, cov);
                        }
                    }
                }
            } else {
                let x0 = r.x.max(0);
                let x1 = r.right().min(self.width as i32);
                for py in y0..y1 {
                    let dy = (py as f32 + 0.5 - cy).abs() - hy;
                    for px in x0..x1 {
                        let dx = (px as f32 + 0.5 - cx).abs() - hx;
                        let cov = (0.5 - sd_rounded_box(dx, dy, radius)).clamp(0.0, 1.0);
                        if cov > 0.0 {
                            self.blend_pixel(px, py, c, cov);
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn stroke_rounded_rect(
        &mut self,
        r: PhysicalRect,
        radius: f32,
        thickness: f32,
        c: Rgba,
    ) {
        let x0 = (r.x - 1).max(0);
        let y0 = (r.y - 1).max(0);
        let x1 = (r.right() + 1).min(self.width as i32);
        let y1 = (r.bottom() + 1).min(self.height as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        let cx = r.x as f32 + r.width as f32 * 0.5;
        let cy = r.y as f32 + r.height as f32 * 0.5;
        let hx = r.width as f32 * 0.5 - radius;
        let hy = r.height as f32 * 0.5 - radius;
        let stroke_inset = (thickness + 2.0).ceil() as i32;
        let corner_inset = (radius.ceil() as i32).max(stroke_inset);

        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - hy;
            let in_top_or_bottom_edge = py < r.y + stroke_inset || py >= r.bottom() - stroke_inset;
            if in_top_or_bottom_edge {
                for px in x0..x1 {
                    let dx = (px as f32 + 0.5 - cx).abs() - hx;
                    let dist = sd_rounded_box(dx, dy, radius);
                    let outer = (0.5 - dist).clamp(0.0, 1.0);
                    let inner = (0.5 - (dist + thickness)).clamp(0.0, 1.0);
                    let cov = (outer - inner).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        self.blend_pixel(px, py, c, cov);
                    }
                }
            } else {
                let side = if py < r.y + corner_inset || py >= r.bottom() - corner_inset {
                    corner_inset
                } else {
                    stroke_inset
                };
                let left_end = (r.x + side).min(x1);
                let right_start = (r.right() - side).max(left_end);
                for px in x0..left_end {
                    let dx = (px as f32 + 0.5 - cx).abs() - hx;
                    let dist = sd_rounded_box(dx, dy, radius);
                    let outer = (0.5 - dist).clamp(0.0, 1.0);
                    let inner = (0.5 - (dist + thickness)).clamp(0.0, 1.0);
                    let cov = (outer - inner).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        self.blend_pixel(px, py, c, cov);
                    }
                }
                for px in right_start..x1 {
                    let dx = (px as f32 + 0.5 - cx).abs() - hx;
                    let dist = sd_rounded_box(dx, dy, radius);
                    let outer = (0.5 - dist).clamp(0.0, 1.0);
                    let inner = (0.5 - (dist + thickness)).clamp(0.0, 1.0);
                    let cov = (outer - inner).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        self.blend_pixel(px, py, c, cov);
                    }
                }
            }
        }
    }

    /// 3 层轻量叠加投影，替代逐像素 sqrt 模糊以保持 120fps 流畅度。
    pub(crate) fn draw_soft_shadow(&mut self, r: PhysicalRect, radius: f32, offset_y: i32) {
        for (expand, alpha) in [(6, 16u8), (3, 24u8), (1, 34u8)] {
            let sr = PhysicalRect::new(
                r.x - expand,
                r.y + offset_y - expand / 2,
                (r.width as i32 + expand * 2).max(0) as u32,
                (r.height as i32 + expand * 2).max(0) as u32,
            );
            self.fill_rounded_rect(sr, radius + expand as f32 * 0.5, Rgba::new(0, 0, 0, alpha));
        }
    }

    pub(crate) fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, c: Rgba) {
        let x0 = (cx - radius - 1.0).floor().max(0.0) as i32;
        let y0 = (cy - radius - 1.0).floor().max(0.0) as i32;
        let x1 = (cx + radius + 1.0).ceil().min(self.width as f32) as i32;
        let y1 = (cy + radius + 1.0).ceil().min(self.height as f32) as i32;

        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let cov = (0.5 - ((dx * dx + dy * dy).sqrt() - radius)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, c, cov);
                }
            }
        }
    }

    fn stroke_rainbow_rounded_rect(&mut self, rect: PhysicalRect, radius: f32, thickness: f32) {
        let rw = rect.width as f32;
        let rh = rect.height as f32;
        let r = radius.min(rw * 0.5).min(rh * 0.5);
        let half_w = rw * 0.5;
        let half_h = rh * 0.5;
        let cx = rect.x as f32 + half_w;
        let cy = rect.y as f32 + half_h;
        let x0 = (rect.x - 1).max(0);
        let y0 = (rect.y - 1).max(0);
        let x1 = (rect.right() + 1).min(self.width as i32);
        let y1 = (rect.bottom() + 1).min(self.height as i32);

        for py in y0..y1 {
            for px in x0..x1 {
                let fx = px as f32 + 0.5 - cx;
                let fy = py as f32 + 0.5 - cy;
                let d = sd_rounded_box(fx.abs() - (half_w - r), fy.abs() - (half_h - r), r);
                let cov = (0.5 - d).clamp(0.0, 1.0) * (d + thickness + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let angle = fy.atan2(fx);
                    let hue = (angle / std::f32::consts::TAU + 1.0) % 1.0;
                    self.blend_pixel(px, py, hsv_to_rgba(hue, 0.85, 0.96), cov);
                }
            }
        }
    }

    pub(crate) fn stroke_circle(&mut self, cx: f32, cy: f32, radius: f32, thickness: f32, c: Rgba) {
        let x0 = (cx - radius - 1.0).floor().max(0.0) as i32;
        let y0 = (cy - radius - 1.0).floor().max(0.0) as i32;
        let x1 = (cx + radius + 1.0).ceil().min(self.width as f32) as i32;
        let y1 = (cy + radius + 1.0).ceil().min(self.height as f32) as i32;

        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let dist = (dx * dx + dy * dy).sqrt() - radius;
                let outer = (0.5 - dist).clamp(0.0, 1.0);
                let inner = (0.5 - (dist + thickness)).clamp(0.0, 1.0);
                let cov = (outer - inner).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, c, cov);
                }
            }
        }
    }

    pub(crate) fn draw_line_aa(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Rgba) {
        let half = width * 0.5;
        let pad = half + 1.5;
        let min_x = x0.min(x1).floor() as i32 - pad.ceil() as i32;
        let max_x = x0.max(x1).ceil() as i32 + pad.ceil() as i32;
        let min_y = y0.min(y1).floor() as i32 - pad.ceil() as i32;
        let max_y = y0.max(y1).ceil() as i32 + pad.ceil() as i32;

        let vx = x1 - x0;
        let vy = y1 - y0;
        let len_sq = (vx * vx + vy * vy).max(1e-6);

        for py in min_y.max(0)..=max_y.min(self.height as i32 - 1) {
            let fy = py as f32 + 0.5;
            for px in min_x.max(0)..=max_x.min(self.width as i32 - 1) {
                let fx = px as f32 + 0.5;
                let t = (((fx - x0) * vx + (fy - y0) * vy) / len_sq).clamp(0.0, 1.0);
                let dx = fx - (x0 + t * vx);
                let dy = fy - (y0 + t * vy);
                let dist = (dx * dx + dy * dy).sqrt() - half;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, c, cov);
                }
            }
        }
    }
}

fn hsv_to_rgba(h: f32, s: f32, v: f32) -> Rgba {
    let h6 = (h * 6.0).rem_euclid(6.0);
    let c = v * s;
    let x = c * (1.0 - (h6 % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h6 as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    Rgba::new(
        ((r + m) * 255.0).round() as u8,
        ((g + m) * 255.0).round() as u8,
        ((b + m) * 255.0).round() as u8,
        255,
    )
}

#[inline]
fn sd_rounded_box(dx: f32, dy: f32, radius: f32) -> f32 {
    let ox = dx.max(0.0);
    let oy = dy.max(0.0);
    let outside = (ox * ox + oy * oy).sqrt();
    let inside = dx.max(dy).min(0.0);
    outside + inside - radius
}

/// 增量渲染输出：本帧需要绘制的 GDI 文本列表，以及本帧实际发生像素变化的显示器局部脏区列表。
pub struct RenderOutput {
    pub texts: Vec<TextRun>,
    pub dirty_rects: Vec<PhysicalRect>,
    pub full_redraw: bool,
}

const LAYER_COUNT: usize = 8;
const LAYER_CANVAS: usize = 0;
const LAYER_REGION: usize = 1;
const LAYER_SHAPE_HANDLES: usize = 2;
const LAYER_TOOLBAR: usize = 3;
const LAYER_STYLE_BAR: usize = 4;
const LAYER_RULER: usize = 5;
const LAYER_GUIDE: usize = 6;
const LAYER_MAGNIFIER: usize = 7;

#[derive(Debug, Clone, PartialEq, Eq)]
enum LayerKey {
    None,
    Canvas {
        selection_local: PhysicalRect,
        fingerprint: u64,
    },
    Region {
        rect: PhysicalRect,
        with_handles: bool,
    },
    ShapeHandles {
        kind: ShapeKind,
        rect: PhysicalRect,
        corner_radius_bits: u32,
        dragging: bool,
        hovering_corner: bool,
    },
    Toolbar {
        bar_rect: PhysicalRect,
        active_tool: Option<ToolKind>,
        hovered_action: Option<ToolbarAction>,
        can_undo: bool,
    },
    StyleBar {
        bar_rect: PhysicalRect,
        tool: ToolKind,
        hovered_style: Option<StyleWidget>,
        popover: StylePopover,
        color: Rgba,
        thickness_bits: u32,
        shape_kind: ShapeKind,
        shape_filled: bool,
        shape_corner_radius: u32,
        line_style: LineStyle,
        arrow_style: ArrowStyle,
        text_size: u32,
        text_bold: bool,
        text_italic: bool,
        text_outline: bool,
        step_format: StepFormat,
        step_size: u32,
        next_step: u32,
        mosaic_mode: StrokeMode,
        mosaic_effect: MosaicEffect,
        mosaic_strength: u32,
        mosaic_brush_size: u32,
        eraser_mode: StrokeMode,
        eraser_size: u32,
        preset_hover_idx: Option<usize>,
        active_shape_max_r: u32,
    },
    Ruler {
        selection_local: Option<PhysicalRect>,
        cursor_local: Option<PhysicalPoint>,
    },
    Guide {
        panel_rect: PhysicalRect,
        snap_window_only: bool,
    },
    Magnifier {
        panel_rect: PhysicalRect,
        cursor: PhysicalPoint,
        color_format: ColorFormat,
    },
}

/// 单块显示器的跨帧增量渲染状态：记录上一帧高光区域与各叠加层的外包矩形和内容指纹，
/// 仅恢复与重绘真正变化或被波及的区域，消除高分屏选区拖拽时的全屏拷贝与全屏 BitBlt 掉帧。
pub struct MonitorRenderState {
    initialized: bool,
    prev_highlight: Option<PhysicalRect>,
    prev_keys: [LayerKey; LAYER_COUNT],
    prev_rects: [Vec<PhysicalRect>; LAYER_COUNT],
}

impl Default for MonitorRenderState {
    fn default() -> Self {
        Self {
            initialized: false,
            prev_highlight: None,
            prev_keys: std::array::from_fn(|_| LayerKey::None),
            prev_rects: std::array::from_fn(|_| Vec::new()),
        }
    }
}

pub fn render_monitor(
    session: &CaptureSession,
    monitor: &MonitorInfo,
    cache: &MonitorCache,
    dst_bgra: &mut [u8],
) -> Vec<TextRun> {
    let mb = monitor.bounds;
    let w = mb.width as usize;
    let h = mb.height as usize;
    let scale = monitor.scale_factor().clamp(1.0, 3.0);

    blit_cached_background(session, mb, cache, dst_bgra);

    if let Some(sel) = session.selection {
        session
            .canvas
            .render_onto(dst_bgra, w, h, PhysicalPoint::new(mb.x, mb.y), Some(sel));
    }

    let mut surface = Surface {
        width: w,
        height: h,
        bgra: dst_bgra,
    };
    let mut texts = Vec::with_capacity(5);

    if let Some(sel) = session.selection {
        draw_region_frame(&mut surface, sel, mb, scale, true, &mut texts);
        draw_active_shape_handles(&mut surface, session, mb, scale, &mut texts);
        draw_toolbar(&mut surface, session, mb, scale, &mut texts);
        draw_style_bar(&mut surface, session, mb, scale, &mut texts);
    } else if let Some(snap) = session.hovered_snap {
        draw_region_frame(&mut surface, snap, mb, scale, false, &mut texts);
    }

    if session.show_ruler {
        draw_pixel_ruler(&mut surface, session, mb, scale, &mut texts);
    }

    let magnifier_rect = if session.show_magnifier() && mb.contains(session.cursor) {
        Some(magnifier_panel_rect(session, mb, scale))
    } else {
        None
    };

    if session.show_shortcut_guide() && mb.contains(session.cursor) {
        draw_shortcut_guide(&mut surface, session, mb, scale, magnifier_rect, &mut texts);
    }

    if let Some(panel_rect) = magnifier_rect {
        draw_magnifier(&mut surface, session, mb, panel_rect, scale, &mut texts);
    }

    texts
}

/// 增量脏区渲染入口：首帧执行全屏绘制并建立图层状态，后续帧仅更新高光差集与发生变更/被波及的叠加层，
/// 返回本帧需要绘制的 GDI 文本及局部 `BitBlt` 脏区列表，像素输出与全量渲染完全一致。
pub fn render_monitor_incremental(
    session: &CaptureSession,
    monitor: &MonitorInfo,
    cache: &MonitorCache,
    dst_bgra: &mut [u8],
    state: &mut MonitorRenderState,
) -> RenderOutput {
    let mb = monitor.bounds;
    let w = mb.width as usize;
    let h = mb.height as usize;
    let mon_local = PhysicalRect::new(0, 0, mb.width, mb.height);
    let scale = monitor.scale_factor().clamp(1.0, 3.0);

    let curr_highlight = session
        .active_highlight()
        .and_then(|s| s.intersect(&mb))
        .map(|s| PhysicalRect::new(s.x - mb.x, s.y - mb.y, s.width, s.height));

    let magnifier_rect = if session.show_magnifier() && mb.contains(session.cursor) {
        Some(magnifier_panel_rect(session, mb, scale))
    } else {
        None
    };

    let guide_layout = if session.show_shortcut_guide() && mb.contains(session.cursor) {
        compute_shortcut_guide_layout(session, mb, scale, magnifier_rect)
    } else {
        None
    };

    let mut curr_keys: [LayerKey; LAYER_COUNT] = std::array::from_fn(|_| LayerKey::None);
    let mut curr_rects: [Vec<PhysicalRect>; LAYER_COUNT] = std::array::from_fn(|_| Vec::new());

    // 0: 标注画布层
    if let Some(sel) = session.selection {
        if session.canvas.has_renderables() {
            if let Some(inter) = sel.intersect(&mb) {
                let sel_local =
                    PhysicalRect::new(inter.x - mb.x, inter.y - mb.y, inter.width, inter.height);
                curr_keys[LAYER_CANVAS] = LayerKey::Canvas {
                    selection_local: sel_local,
                    fingerprint: session.canvas.render_fingerprint(),
                };
                curr_rects[LAYER_CANVAS].push(sel_local);
            }
        }
    }

    // 1: 选区/吸附边框、8 点手柄与尺寸胶囊层
    let region_target = session
        .selection
        .map(|s| (s, true))
        .or_else(|| session.hovered_snap.map(|s| (s, false)));
    if let Some((rect, with_handles)) = region_target {
        curr_keys[LAYER_REGION] = LayerKey::Region { rect, with_handles };
        collect_region_frame_bounds(
            rect,
            mb,
            scale,
            with_handles,
            mon_local,
            &mut curr_rects[LAYER_REGION],
        );
    }

    // 2: 活动图形缩放与圆角控点层
    if session.selection.is_some() {
        if let Some((kind, rect, corner_radius)) = session.canvas.active_shape() {
            if rect.intersect(&mb).is_some() {
                let dragging = session.drag == DragMode::AdjustingCornerRadius;
                let hovering_corner = kind == ShapeKind::Rect
                    && (dragging
                        || session.hit_active_shape(session.cursor)
                            == Some(ShapeHit::CornerRadius));
                curr_keys[LAYER_SHAPE_HANDLES] = LayerKey::ShapeHandles {
                    kind,
                    rect,
                    corner_radius_bits: corner_radius.to_bits(),
                    dragging,
                    hovering_corner,
                };
                collect_active_shape_bounds(
                    session,
                    kind,
                    rect,
                    corner_radius,
                    mb,
                    scale,
                    mon_local,
                    &mut curr_rects[LAYER_SHAPE_HANDLES],
                );
            }
        }
    }

    // 3: 主工具栏 + 悬浮气泡层
    if session.selection.is_some() {
        if let Some(layout) = session.toolbar_layout() {
            if layout.bar_rect.intersect(&mb).is_some() {
                curr_keys[LAYER_TOOLBAR] = LayerKey::Toolbar {
                    bar_rect: layout.bar_rect,
                    active_tool: session.canvas.active_tool,
                    hovered_action: session.hovered_action,
                    can_undo: session.canvas.can_undo(),
                };
                collect_toolbar_bounds(
                    session,
                    &layout,
                    mb,
                    scale,
                    mon_local,
                    &mut curr_rects[LAYER_TOOLBAR],
                );
            }
        }
    }

    // 4: 二级样式条 + 样式弹层
    if session.selection.is_some() {
        if let Some(tool) = session.canvas.active_tool {
            if let Some(layout) = session.style_bar_layout() {
                if layout.bar_rect.intersect(&mb).is_some() {
                    let pop = session.popup_layout();
                    let preset_hover_idx = match &pop {
                        Some(PopupLayout::Slider { presets, .. }) => presets
                            .iter()
                            .position(|&(_, _, pr)| pr.contains(session.cursor)),
                        _ => None,
                    };
                    let active_shape_max_r = session
                        .canvas
                        .active_shape()
                        .filter(|(k, _, _)| *k == ShapeKind::Rect)
                        .map(|(_, r, _)| (r.width.min(r.height) / 2).clamp(1, 200))
                        .unwrap_or(100);
                    let c = &session.canvas;
                    curr_keys[LAYER_STYLE_BAR] = LayerKey::StyleBar {
                        bar_rect: layout.bar_rect,
                        tool,
                        hovered_style: session.hovered_style,
                        popover: session.style_popover,
                        color: c.color,
                        thickness_bits: c.thickness.to_bits(),
                        shape_kind: c.shape_kind,
                        shape_filled: c.shape_filled,
                        shape_corner_radius: c.shape_corner_radius,
                        line_style: c.line_style,
                        arrow_style: c.arrow_style,
                        text_size: c.text_size,
                        text_bold: c.text_bold,
                        text_italic: c.text_italic,
                        text_outline: c.text_outline,
                        step_format: c.step_format,
                        step_size: c.step_size,
                        next_step: c.next_step,
                        mosaic_mode: c.mosaic_mode,
                        mosaic_effect: c.mosaic_effect,
                        mosaic_strength: c.mosaic_strength,
                        mosaic_brush_size: c.mosaic_brush_size,
                        eraser_mode: c.eraser_mode,
                        eraser_size: c.eraser_size,
                        preset_hover_idx,
                        active_shape_max_r,
                    };
                    collect_style_bar_bounds(
                        &layout,
                        pop.as_ref(),
                        mb,
                        scale,
                        mon_local,
                        &mut curr_rects[LAYER_STYLE_BAR],
                    );
                }
            }
        }
    }

    // 5: 像素标尺层
    if session.show_ruler {
        if let Some(sel) = session.selection.and_then(|s| s.intersect(&mb)) {
            let sel_local = PhysicalRect::new(sel.x - mb.x, sel.y - mb.y, sel.width, sel.height);
            curr_keys[LAYER_RULER] = LayerKey::Ruler {
                selection_local: Some(sel_local),
                cursor_local: None,
            };
            collect_ruler_bounds(
                Some(sel_local),
                None,
                mb,
                scale,
                mon_local,
                &mut curr_rects[LAYER_RULER],
            );
        } else if mb.contains(session.cursor) {
            let cur_local = PhysicalPoint::new(session.cursor.x - mb.x, session.cursor.y - mb.y);
            curr_keys[LAYER_RULER] = LayerKey::Ruler {
                selection_local: None,
                cursor_local: Some(cur_local),
            };
            collect_ruler_bounds(
                None,
                Some(cur_local),
                mb,
                scale,
                mon_local,
                &mut curr_rects[LAYER_RULER],
            );
        }
    }

    // 6: 全局快捷键提示卡层
    if let Some(gl) = &guide_layout {
        curr_keys[LAYER_GUIDE] = LayerKey::Guide {
            panel_rect: gl.panel_rect,
            snap_window_only: session.snap_window_only,
        };
        if let Some(r) =
            shadow_bounds(gl.panel_rect, (4.0 * scale).round() as i32).intersect(&mon_local)
        {
            curr_rects[LAYER_GUIDE].push(r);
        }
    }

    // 7: 像素放大镜层
    if let Some(panel_rect) = magnifier_rect {
        curr_keys[LAYER_MAGNIFIER] = LayerKey::Magnifier {
            panel_rect,
            cursor: session.cursor,
            color_format: session.color_format,
        };
        if let Some(r) =
            shadow_bounds(panel_rect, (4.0 * scale).round() as i32).intersect(&mon_local)
        {
            curr_rects[LAYER_MAGNIFIER].push(r);
        }
    }

    // 首帧未初始化时执行一次全屏渲染并保存状态。
    if !state.initialized {
        let texts = render_monitor(session, monitor, cache, dst_bgra);
        state.initialized = true;
        state.prev_highlight = curr_highlight;
        state.prev_keys = curr_keys;
        state.prev_rects = curr_rects;
        return RenderOutput {
            texts,
            dirty_rects: vec![mon_local],
            full_redraw: true,
        };
    }

    // Step A: 计算底图高光区域差集（旧高光\新高光 恢复暗底，新高光\旧高光 恢复原图）。
    let mut dirty: Vec<PhysicalRect> = Vec::with_capacity(24);
    let mut to_veil = [PhysicalRect::default(); 4];
    let mut to_veil_len = 0usize;
    let mut to_raw = [PhysicalRect::default(); 4];
    let mut to_raw_len = 0usize;

    if state.prev_highlight != curr_highlight {
        match (state.prev_highlight, curr_highlight) {
            (Some(prev), Some(curr)) => {
                to_veil_len = rect_subtract_stack(prev, curr, &mut to_veil);
                to_raw_len = rect_subtract_stack(curr, prev, &mut to_raw);
            }
            (Some(prev), None) => {
                to_veil[0] = prev;
                to_veil_len = 1;
            }
            (None, Some(curr)) => {
                to_raw[0] = curr;
                to_raw_len = 1;
            }
            (None, None) => {}
        }
        for &r in &to_veil[..to_veil_len] {
            dirty.push(r);
        }
        for &r in &to_raw[..to_raw_len] {
            dirty.push(r);
        }
    }

    // Step B: 标记内容发生变化的图层，并通过不动点传播所有与脏区相交的未变图层，保证严格画家顺序。
    let mut redraw = [false; LAYER_COUNT];
    for i in 0..LAYER_COUNT {
        if curr_keys[i] != state.prev_keys[i] {
            redraw[i] = true;
            dirty.extend_from_slice(&state.prev_rects[i]);
            dirty.extend_from_slice(&curr_rects[i]);
        }
    }

    loop {
        let mut expanded = false;
        for i in 0..LAYER_COUNT {
            if redraw[i] || state.prev_rects[i].is_empty() {
                continue;
            }
            if rects_any_intersect(&state.prev_rects[i], &dirty) {
                redraw[i] = true;
                dirty.extend_from_slice(&state.prev_rects[i]);
                dirty.extend_from_slice(&curr_rects[i]);
                expanded = true;
            }
        }
        if !expanded {
            break;
        }
    }

    if dirty.is_empty() {
        return RenderOutput {
            texts: Vec::new(),
            dirty_rects: Vec::new(),
            full_redraw: false,
        };
    }

    // Step C: 先同步底图高光差集，再把所有待重绘图层的旧区域恢复为本帧干净底图。
    for &r in &to_veil[..to_veil_len] {
        copy_rect_from_slice(dst_bgra, &cache.veiled_bgra, w, r);
    }
    for &r in &to_raw[..to_raw_len] {
        copy_rect_from_slice(dst_bgra, &cache.raw_bgra, w, r);
    }
    for i in 0..LAYER_COUNT {
        if redraw[i] {
            for &r in &state.prev_rects[i] {
                restore_base_rect(dst_bgra, cache, w, curr_highlight, r);
            }
        }
    }

    // Step D: 按严格画家顺序 0..LAYER_COUNT 仅重绘标记为 redraw 的图层。
    let mut texts = Vec::with_capacity(8);

    if redraw[LAYER_CANVAS] {
        if let Some(sel) = session.selection {
            if session.canvas.has_renderables() {
                session.canvas.render_onto(
                    dst_bgra,
                    w,
                    h,
                    PhysicalPoint::new(mb.x, mb.y),
                    Some(sel),
                );
            }
        }
    }

    let mut surface = Surface {
        width: w,
        height: h,
        bgra: dst_bgra,
    };

    if redraw[LAYER_REGION] {
        if let Some((rect, with_handles)) = region_target {
            draw_region_frame(&mut surface, rect, mb, scale, with_handles, &mut texts);
        }
    }
    if redraw[LAYER_SHAPE_HANDLES] && session.selection.is_some() {
        draw_active_shape_handles(&mut surface, session, mb, scale, &mut texts);
    }
    if redraw[LAYER_TOOLBAR] && session.selection.is_some() {
        draw_toolbar(&mut surface, session, mb, scale, &mut texts);
    }
    if redraw[LAYER_STYLE_BAR] && session.selection.is_some() {
        draw_style_bar(&mut surface, session, mb, scale, &mut texts);
    }
    if redraw[LAYER_RULER] && session.show_ruler {
        draw_pixel_ruler(&mut surface, session, mb, scale, &mut texts);
    }
    if redraw[LAYER_GUIDE] {
        if let Some(gl) = &guide_layout {
            draw_shortcut_guide_with_layout(&mut surface, gl, scale, &mut texts);
        }
    }
    if redraw[LAYER_MAGNIFIER] {
        if let Some(panel_rect) = magnifier_rect {
            draw_magnifier(&mut surface, session, mb, panel_rect, scale, &mut texts);
        }
    }

    state.prev_highlight = curr_highlight;
    state.prev_keys = curr_keys;
    state.prev_rects = curr_rects;

    let dirty_rects = coalesce_dirty_rects(dirty, mon_local);
    let full_redraw = dirty_rects.len() == 1 && dirty_rects[0] == mon_local;

    RenderOutput {
        texts,
        dirty_rects,
        full_redraw,
    }
}

#[inline]
fn shadow_bounds(r: PhysicalRect, offset_y: i32) -> PhysicalRect {
    let left = r.x - 8;
    let top = (r.y + offset_y - 4).min(r.y - 2);
    let right = r.right() + 8;
    let bottom = (r.bottom() + offset_y + 10).max(r.bottom() + 2);
    PhysicalRect::new(
        left,
        top,
        (right - left).max(0) as u32,
        (bottom - top).max(0) as u32,
    )
}

#[inline]
fn push_clamped(out: &mut Vec<PhysicalRect>, r: PhysicalRect, bounds: PhysicalRect) {
    if let Some(inter) = r.intersect(&bounds) {
        if inter.width > 0 && inter.height > 0 {
            out.push(inter);
        }
    }
}

#[inline]
fn copy_rect_from_slice(dst: &mut [u8], src: &[u8], width_px: usize, r: PhysicalRect) {
    if r.width == 0 || r.height == 0 {
        return;
    }
    let stride = width_px * 4;
    let x0 = r.x as usize * 4;
    let x1 = r.right() as usize * 4;
    for y in r.y as usize..r.bottom() as usize {
        let off = y * stride;
        dst[off + x0..off + x1].copy_from_slice(&src[off + x0..off + x1]);
    }
}

/// 计算矩形差集 `a \ b`，最多产生 4 个互不重叠的子矩形（零堆分配）。
fn rect_subtract_stack(a: PhysicalRect, b: PhysicalRect, out: &mut [PhysicalRect; 4]) -> usize {
    let Some(inter) = a.intersect(&b) else {
        if a.width > 0 && a.height > 0 {
            out[0] = a;
            return 1;
        }
        return 0;
    };
    let mut n = 0;
    if inter.y > a.y {
        out[n] = PhysicalRect::new(a.x, a.y, a.width, (inter.y - a.y) as u32);
        n += 1;
    }
    if a.bottom() > inter.bottom() {
        out[n] = PhysicalRect::new(
            a.x,
            inter.bottom(),
            a.width,
            (a.bottom() - inter.bottom()) as u32,
        );
        n += 1;
    }
    if inter.x > a.x {
        out[n] = PhysicalRect::new(a.x, inter.y, (inter.x - a.x) as u32, inter.height);
        n += 1;
    }
    if a.right() > inter.right() {
        out[n] = PhysicalRect::new(
            inter.right(),
            inter.y,
            (a.right() - inter.right()) as u32,
            inter.height,
        );
        n += 1;
    }
    n
}

fn restore_base_rect(
    dst: &mut [u8],
    cache: &MonitorCache,
    width_px: usize,
    curr_highlight: Option<PhysicalRect>,
    r: PhysicalRect,
) {
    if let Some(hl) = curr_highlight {
        if let Some(inter) = r.intersect(&hl) {
            copy_rect_from_slice(dst, &cache.raw_bgra, width_px, inter);
        }
        let mut strips = [PhysicalRect::default(); 4];
        let n = rect_subtract_stack(r, hl, &mut strips);
        for &s in &strips[..n] {
            copy_rect_from_slice(dst, &cache.veiled_bgra, width_px, s);
        }
    } else {
        copy_rect_from_slice(dst, &cache.veiled_bgra, width_px, r);
    }
}

#[inline]
fn rects_any_intersect(a: &[PhysicalRect], b: &[PhysicalRect]) -> bool {
    for ra in a {
        for rb in b {
            if ra.intersect(rb).is_some() {
                return true;
            }
        }
    }
    false
}

#[inline]
fn rect_union(a: PhysicalRect, b: PhysicalRect) -> PhysicalRect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = a.right().max(b.right());
    let y1 = a.bottom().max(b.bottom());
    PhysicalRect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)
}

/// 合并重叠或紧邻的局部脏区，减少 `BitBlt` 调用次数，同时避免将远距离小块错误合并为全屏大块。
fn coalesce_dirty_rects(raw: Vec<PhysicalRect>, bounds: PhysicalRect) -> Vec<PhysicalRect> {
    let mut list: Vec<PhysicalRect> = Vec::with_capacity(raw.len());
    for r in raw {
        if let Some(clamped) = r.intersect(&bounds) {
            if clamped.width > 0 && clamped.height > 0 {
                list.push(clamped);
            }
        }
    }
    if list.len() <= 1 {
        return list;
    }

    // 贪心合并：仅当两个矩形重叠，或合并后新增浪费面积很小（<= 8192 px）时合并。
    let mut changed = true;
    while changed && list.len() > 1 {
        changed = false;
        'outer: for i in 0..list.len() {
            for j in (i + 1)..list.len() {
                let a = list[i];
                let b = list[j];
                let u = rect_union(a, b);
                let ua = u.width as u64 * u.height as u64;
                let sa = a.width as u64 * a.height as u64 + b.width as u64 * b.height as u64;
                if a.intersect(&b).is_some() || ua <= sa + 8192 {
                    list[i] = u;
                    list.swap_remove(j);
                    changed = true;
                    break 'outer;
                }
            }
        }
    }

    let total_area: u64 = list.iter().map(|r| r.width as u64 * r.height as u64).sum();
    let full_area = bounds.width as u64 * bounds.height as u64;
    if total_area * 100 >= full_area * 65 {
        return vec![bounds];
    }
    list
}

fn collect_region_frame_bounds(
    sel: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
    with_handles: bool,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let lx = sel.x - mb.x;
    let ly = sel.y - mb.y;
    let lw = sel.width as i32;
    let lh = sel.height as i32;
    let border = if with_handles {
        (1.5 * scale).round().max(1.0) as i32
    } else {
        (2.0 * scale).round().max(2.0) as i32
    };
    let t = border + 2;

    // 4 条边框细条（不覆盖选区内部）
    push_clamped(
        out,
        PhysicalRect::new(lx - t, ly - t, (lw + t * 2).max(0) as u32, (t + 1) as u32),
        mon_local,
    );
    push_clamped(
        out,
        PhysicalRect::new(
            lx - t,
            ly + lh - 1,
            (lw + t * 2).max(0) as u32,
            (t + 1) as u32,
        ),
        mon_local,
    );
    push_clamped(
        out,
        PhysicalRect::new(lx - t, ly, (t + 1) as u32, lh.max(0) as u32),
        mon_local,
    );
    push_clamped(
        out,
        PhysicalRect::new(lx + lw - 1, ly, (t + 1) as u32, lh.max(0) as u32),
        mon_local,
    );

    if with_handles {
        let handle_r = 4.2 * scale;
        let pad = (handle_r + scale + 3.0).ceil() as i32;
        let side = (pad * 2 + 1) as u32;
        for handle in ResizeHandle::ALL {
            let hp = handle.position_on(sel);
            push_clamped(
                out,
                PhysicalRect::new(hp.x - mb.x - pad, hp.y - mb.y - pad, side, side),
                mon_local,
            );
        }
    }

    if lx + lw > 0 && lx < mb.width as i32 && ly + lh > 0 && ly < mb.height as i32 {
        let label = format!("{} × {}", sel.width, sel.height);
        let pill_w = ((label.chars().count() as f32 * 7.6 + 22.0) * scale).round() as i32;
        let pill_h = (26.0 * scale).round() as i32;
        let gap = (10.0 * scale).round() as i32;
        let pill_x = lx.clamp(8, (mb.width as i32 - pill_w - 8).max(8));
        let pill_y = if ly - pill_h - gap >= 8 {
            ly - pill_h - gap
        } else {
            ly + gap
        };
        let pill_rect = PhysicalRect::new(pill_x, pill_y, pill_w as u32, pill_h as u32);
        push_clamped(
            out,
            shadow_bounds(pill_rect, (2.0 * scale).round() as i32),
            mon_local,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_active_shape_bounds(
    session: &CaptureSession,
    kind: ShapeKind,
    rect: PhysicalRect,
    corner_radius: f32,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let handle_sz = (7.2 * scale).round().max(6.0) as i32;
    let half = handle_sz / 2;
    let pad = 3;
    let side = (handle_sz + pad * 2) as u32;
    for handle in ResizeHandle::ALL {
        let hp = handle.position_on(rect);
        push_clamped(
            out,
            PhysicalRect::new(
                hp.x - mb.x - half - pad,
                hp.y - mb.y - half - pad,
                side,
                side,
            ),
            mon_local,
        );
    }

    if kind == ShapeKind::Rect {
        if let Some(cp) = session.active_shape_corner_handle() {
            let lx = cp.x - mb.x;
            let ly = cp.y - mb.y;
            let kpad = (8.2 * scale + 3.0).ceil() as i32;
            push_clamped(
                out,
                PhysicalRect::new(
                    lx - kpad,
                    ly - kpad,
                    (kpad * 2 + 1) as u32,
                    (kpad * 2 + 1) as u32,
                ),
                mon_local,
            );
            let dragging = session.drag == DragMode::AdjustingCornerRadius;
            let hovering = dragging
                || session.hit_active_shape(session.cursor) == Some(ShapeHit::CornerRadius);
            if hovering {
                let right_x = rect.right() - mb.x;
                let x0 = lx.min(right_x) - 3;
                let x1 = lx.max(right_x) + 3;
                let lh = (3.0 * scale).ceil().max(4.0) as i32;
                push_clamped(
                    out,
                    PhysicalRect::new(x0, ly - lh, (x1 - x0).max(1) as u32, (lh * 2 + 1) as u32),
                    mon_local,
                );
            }
            if dragging {
                let max_r = (rect.width.min(rect.height) / 2).min(200);
                let cur_r = corner_radius.round() as u32;
                let badge = if cur_r >= max_r && max_r > 0 {
                    format!("圆角 {cur_r}px · 最大")
                } else {
                    format!("圆角 {cur_r}px")
                };
                let bw = (estimate_ui_text_width(&badge, scale).ceil() as i32
                    + (16.0 * scale).round() as i32)
                    .max((72.0 * scale).round() as i32);
                let bh = (24.0 * scale).round() as i32;
                let bx = (lx - bw / 2).clamp(8, (mb.width as i32 - bw - 8).max(8));
                let by = (ly - bh - (12.0 * scale).round() as i32).max(8);
                let br = PhysicalRect::new(bx, by, bw as u32, bh as u32);
                push_clamped(
                    out,
                    shadow_bounds(br, (2.0 * scale).round() as i32),
                    mon_local,
                );
            }
        }
    }
}

fn collect_toolbar_bounds(
    session: &CaptureSession,
    layout: &crate::session::ToolbarLayout,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let bar_local = PhysicalRect::new(
        layout.bar_rect.x - mb.x,
        layout.bar_rect.y - mb.y,
        layout.bar_rect.width,
        layout.bar_rect.height,
    );
    push_clamped(
        out,
        shadow_bounds(bar_local, (3.0 * scale).round() as i32),
        mon_local,
    );

    if let Some(hovered_action) = session.hovered_action {
        if let Some(btn) = layout.buttons.iter().find(|b| b.action == hovered_action) {
            let btn_local = PhysicalRect::new(
                btn.rect.x - mb.x,
                btn.rect.y - mb.y,
                btn.rect.width,
                btn.rect.height,
            );
            let theme = ToolbarTheme::for_scale(scale);
            let (label, keys) = hovered_action.tooltip_parts();
            let (tip_w, tip_h, _, _) = measure_tooltip(label, keys, scale);
            let tip_x = (btn_local.x + btn_local.width as i32 / 2 - tip_w / 2)
                .clamp(8, (mb.width as i32 - tip_w - 8).max(8));
            let tip_gap = theme.tooltip_gap;
            let tip_y = if bar_local.y - tip_gap - tip_h >= 4 {
                bar_local.y - tip_gap - tip_h
            } else {
                (bar_local.bottom() + tip_gap).min((mb.height as i32 - tip_h - 4).max(4))
            };
            let tip_rect = PhysicalRect::new(tip_x, tip_y, tip_w as u32, tip_h as u32);
            push_clamped(
                out,
                shadow_bounds(tip_rect, (2.5 * scale).round() as i32),
                mon_local,
            );
        }
    }
}

fn collect_style_bar_bounds(
    layout: &crate::session::StyleBarLayout,
    popup: Option<&PopupLayout>,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let bar_local = PhysicalRect::new(
        layout.bar_rect.x - mb.x,
        layout.bar_rect.y - mb.y,
        layout.bar_rect.width,
        layout.bar_rect.height,
    );
    push_clamped(
        out,
        shadow_bounds(bar_local, (2.5 * scale).round() as i32),
        mon_local,
    );

    if let Some(pop) = popup {
        let (gr, extra_caret) = match pop {
            PopupLayout::LineStyles { rect, .. }
            | PopupLayout::ArrowStyles { rect, .. }
            | PopupLayout::StepFormats { rect, .. }
            | PopupLayout::MosaicEffects { rect, .. } => (*rect, 0),
            PopupLayout::Slider { rect, .. } => (*rect, (5.5 * scale).round().max(4.0) as i32 + 3),
        };
        let local_pop = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
        let mut sb = shadow_bounds(local_pop, (3.0 * scale).round() as i32);
        if extra_caret > 0 {
            sb = PhysicalRect::new(
                sb.x,
                sb.y - extra_caret,
                sb.width,
                sb.height + (extra_caret * 2) as u32,
            );
        }
        push_clamped(out, sb, mon_local);
    }
}

fn collect_ruler_bounds(
    sel_local: Option<PhysicalRect>,
    cursor_local: Option<PhysicalPoint>,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let mw = mb.width as i32;
    let mh = mb.height as i32;
    let strip = (20.0 * scale).round() as i32;

    if let Some(sel) = sel_local {
        let sx = sel.x;
        let sy = sel.y;
        let sw = sel.width as i32;
        let sh = sel.height as i32;
        let top_y = if sy >= strip + 4 {
            sy - strip - 2
        } else {
            sy + 2
        };
        push_clamped(
            out,
            PhysicalRect::new(
                sx - 2,
                top_y - 2,
                (sw + 6).max(0) as u32,
                (strip + 4) as u32,
            ),
            mon_local,
        );
        let left_x = if sx >= strip + 4 {
            sx - strip - 2
        } else {
            sx + 2
        };
        push_clamped(
            out,
            PhysicalRect::new(
                left_x - 2,
                sy - 2,
                (strip + 4) as u32,
                (sh + 6).max(0) as u32,
            ),
            mon_local,
        );
    } else if let Some(cur) = cursor_local {
        push_clamped(
            out,
            PhysicalRect::new(0, 0, mw as u32, (strip + 2) as u32),
            mon_local,
        );
        push_clamped(
            out,
            PhysicalRect::new(0, strip, (strip + 2) as u32, (mh - strip).max(0) as u32),
            mon_local,
        );
        push_clamped(
            out,
            PhysicalRect::new(0, cur.y - 2, mw as u32, 5),
            mon_local,
        );
        push_clamped(
            out,
            PhysicalRect::new(cur.x - 2, 0, 5, mh as u32),
            mon_local,
        );
    }
}

fn blit_cached_background(
    session: &CaptureSession,
    mb: PhysicalRect,
    cache: &MonitorCache,
    dst_bgra: &mut [u8],
) {
    dst_bgra.copy_from_slice(&cache.veiled_bgra);

    let Some(sel) = session.active_highlight().and_then(|s| s.intersect(&mb)) else {
        return;
    };

    let stride = mb.width as usize * 4;
    let sx0 = (sel.x - mb.x) as usize * 4;
    let sx1 = (sel.right() - mb.x) as usize * 4;
    let sy0 = (sel.y - mb.y) as usize;
    let sy1 = (sel.bottom() - mb.y) as usize;

    for y in sy0..sy1 {
        let row_start = y * stride + sx0;
        let row_end = y * stride + sx1;
        dst_bgra[row_start..row_end].copy_from_slice(&cache.raw_bgra[row_start..row_end]);
    }
}

fn draw_toolbar(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let Some(layout) = session.toolbar_layout() else {
        return;
    };
    let bar_global = layout.bar_rect;
    if bar_global.intersect(&mb).is_none() {
        return;
    }

    let bar_local = PhysicalRect::new(
        bar_global.x - mb.x,
        bar_global.y - mb.y,
        bar_global.width,
        bar_global.height,
    );
    let theme = ToolbarTheme::for_scale(scale);
    let radius = theme.bar_radius;
    let btn_radius = theme.btn_radius;

    surface.draw_soft_shadow(bar_local, radius, (3.0 * scale).round() as i32);
    surface.fill_rounded_rect(bar_local, radius, TOOLBAR_BG);
    surface.stroke_rounded_rect(bar_local, radius, theme.border_width, TOOLBAR_BORDER);

    // 左侧 6 点抓手装饰。
    let grip_cx = bar_local.x as f32 + 12.0 * scale;
    let grip_cy = bar_local.y as f32 + bar_local.height as f32 * 0.5;
    draw_toolbar_grip(surface, grip_cx, grip_cy, scale);

    // 工具分组竖向分隔线。
    let div_y = bar_local.y + (9.0 * scale).round() as i32;
    let div_h = (bar_local.height as i32 - (18.0 * scale).round() as i32).max(4);
    for div_gx in layout.dividers {
        surface.fill_rect(div_gx - mb.x, div_y, 1, div_h, TOOLBAR_BORDER);
    }

    let mut hovered_btn = None;
    for btn in layout.buttons {
        let local = PhysicalRect::new(
            btn.rect.x - mb.x,
            btn.rect.y - mb.y,
            btn.rect.width,
            btn.rect.height,
        );
        let active = matches!(
            btn.action,
            ToolbarAction::Tool(t) if session.canvas.active_tool == Some(t)
        );
        let disabled = btn.action == ToolbarAction::Undo && !session.canvas.can_undo();
        let hovered = session.hovered_action == Some(btn.action);

        if active {
            surface.fill_rounded_rect(local, btn_radius, TOOLBAR_ACTIVE);
        } else if hovered && !disabled {
            surface.fill_rounded_rect(local, btn_radius, TOOLBAR_HOVER);
        }
        if hovered {
            hovered_btn = Some((btn.action, local));
        }

        let icon_color = if active {
            ACCENT
        } else if disabled {
            TOOLBAR_ICON_DISABLED
        } else {
            TOOLBAR_ICON
        };
        let cx = local.x as f32 + local.width as f32 * 0.5;
        let cy = local.y as f32 + local.height as f32 * 0.5;
        draw_toolbar_icon(surface, btn.action, cx, cy, theme.icon_scale, icon_color);
    }

    if let Some((action, btn_local)) = hovered_btn {
        let (label, keys) = action.tooltip_parts();
        let (tip_w, tip_h, _, _) = measure_tooltip(label, keys, scale);
        let tip_x = (btn_local.x + btn_local.width as i32 / 2 - tip_w / 2)
            .clamp(8, (mb.width as i32 - tip_w - 8).max(8));
        let tip_gap = theme.tooltip_gap;
        let tip_y = if bar_local.y - tip_gap - tip_h >= 4 {
            bar_local.y - tip_gap - tip_h
        } else {
            (bar_local.bottom() + tip_gap).min((mb.height as i32 - tip_h - 4).max(4))
        };

        let tip_rect = PhysicalRect::new(tip_x, tip_y, tip_w as u32, tip_h as u32);
        draw_tooltip_card(surface, tip_rect, label, keys, scale, true, texts);
    }
}

fn draw_style_bar(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let Some(layout) = session.style_bar_layout() else {
        return;
    };
    let bar_global = layout.bar_rect;
    if bar_global.intersect(&mb).is_none() {
        return;
    }

    let bar_local = PhysicalRect::new(
        bar_global.x - mb.x,
        bar_global.y - mb.y,
        bar_global.width,
        bar_global.height,
    );
    let radius = 10.0 * scale;
    let swatch_r = 7.0 * scale;

    surface.draw_soft_shadow(bar_local, radius, (2.5 * scale).round() as i32);
    surface.fill_rounded_rect(bar_local, radius, TOOLBAR_BG);
    surface.stroke_rounded_rect(bar_local, radius, 1.0, TOOLBAR_BORDER);

    let div_y = bar_local.y + (8.0 * scale).round() as i32;
    let div_h = (bar_local.height as i32 - (16.0 * scale).round() as i32).max(4);
    for dx in layout.dividers {
        surface.fill_rect(dx - mb.x, div_y, 1, div_h, TOOLBAR_BORDER);
    }

    for item in layout.items {
        let local = PhysicalRect::new(
            item.rect.x - mb.x,
            item.rect.y - mb.y,
            item.rect.width,
            item.rect.height,
        );
        let cx = local.x as f32 + local.width as f32 * 0.5;
        let cy = local.y as f32 + local.height as f32 * 0.5;
        let is_hovered = session.hovered_style == Some(item.widget);

        match item.widget {
            StyleWidget::ShapeRect => {
                let active = session.canvas.shape_kind == ShapeKind::Rect;
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_ACTIVE);
                    ACCENT
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_HOVER);
                    }
                    TOOLBAR_ICON
                };
                draw_shape_rect_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::ShapeEllipse => {
                let active = session.canvas.shape_kind == ShapeKind::Ellipse;
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_ACTIVE);
                    ACCENT
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_HOVER);
                    }
                    TOOLBAR_ICON
                };
                draw_shape_ellipse_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::ShapeFill => {
                let filled = session.canvas.shape_filled;
                let box_sz = (15.0 * scale).round() as u32;
                let bx = local.x + (3.0 * scale).round() as i32;
                let by = local.y + (local.height as i32 - box_sz as i32) / 2;
                let box_rc = PhysicalRect::new(bx, by, box_sz, box_sz);
                if filled {
                    surface.fill_rounded_rect(box_rc, 4.0 * scale, ACCENT);
                    let mcx = bx as f32 + box_sz as f32 * 0.5;
                    let mcy = by as f32 + box_sz as f32 * 0.5;
                    draw_checkmark_icon(surface, mcx, mcy, box_sz as f32 * 0.85, WHITE);
                } else {
                    surface.stroke_rounded_rect(box_rc, 4.0 * scale, 1.4 * scale, TOOLBAR_GRIP);
                }
                texts.push(TextRun {
                    x: bx + box_sz as i32 + (4.0 * scale).round() as i32,
                    y: local.y,
                    width: (local.width as i32 - box_sz as i32 - (6.0 * scale).round() as i32)
                        .max(20),
                    height: local.height as i32,
                    text: "填充".into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Left,
                    color: if filled { ACCENT } else { TOOLBAR_ICON },
                });
            }
            StyleWidget::LineStylePill => {
                surface.fill_rounded_rect(local, local.height as f32 * 0.5, TOOLBAR_HOVER);
                draw_line_style_preview(
                    surface,
                    local.x as f32 + 10.0 * scale,
                    local.right() as f32 - 22.0 * scale,
                    cy,
                    session.canvas.line_style,
                    (1.6 * scale).max(1.4),
                    TOOLBAR_ICON,
                );
                draw_chevron(
                    surface,
                    local.right() as f32 - 12.0 * scale,
                    cy,
                    scale,
                    session.style_popover == StylePopover::LineStyle,
                );
            }
            StyleWidget::ArrowStylePill => {
                surface.fill_rounded_rect(local, local.height as f32 * 0.5, TOOLBAR_HOVER);
                draw_arrow_style_preview(
                    surface,
                    local.x as f32 + 10.0 * scale,
                    local.right() as f32 - 22.0 * scale,
                    cy,
                    session.canvas.arrow_style,
                    (1.6 * scale).max(1.4),
                    TOOLBAR_ICON,
                );
                draw_chevron(
                    surface,
                    local.right() as f32 - 12.0 * scale,
                    cy,
                    scale,
                    session.style_popover == StylePopover::ArrowStyle,
                );
            }
            StyleWidget::ThicknessBtn => {
                let active = session.style_popover == StylePopover::Slider(SliderTarget::MainSize);
                let icon_color = if active || is_hovered {
                    ACCENT
                } else {
                    TOOLBAR_ICON
                };
                draw_thickness_icon(
                    surface,
                    local.x as f32 + 11.0 * scale,
                    cy,
                    scale,
                    icon_color,
                );
                let vx = local.x + (23.0 * scale).round() as i32;
                let vw = (local.width as i32 - (23.0 * scale).round() as i32).max(26);
                let vrc = PhysicalRect::new(vx, local.y, vw as u32, local.height);
                surface.fill_rounded_rect(
                    vrc,
                    6.0 * scale,
                    if active || is_hovered {
                        TOOLBAR_ACTIVE
                    } else {
                        TOOLBAR_HOVER
                    },
                );
                texts.push(TextRun {
                    x: vrc.x,
                    y: vrc.y,
                    width: vrc.width as i32,
                    height: vrc.height as i32,
                    text: format!("{}", session.canvas.current_size_value()),
                    style: TextStyle::UiValue,
                    align: TextAlign::Center,
                    color: if active { ACCENT } else { TOOLBAR_ICON },
                });
            }
            StyleWidget::CornerRadiusBtn => {
                let active =
                    session.style_popover == StylePopover::Slider(SliderTarget::CornerRadius);
                let icon_color = if active || is_hovered {
                    ACCENT
                } else {
                    TOOLBAR_ICON
                };
                draw_corner_radius_icon(
                    surface,
                    local.x as f32 + 11.5 * scale,
                    cy,
                    scale,
                    icon_color,
                );
                let vx = local.x + (24.0 * scale).round() as i32;
                let vw = (local.width as i32 - (24.0 * scale).round() as i32).max(28);
                let vrc = PhysicalRect::new(vx, local.y, vw as u32, local.height);
                surface.fill_rounded_rect(
                    vrc,
                    6.0 * scale,
                    if active || is_hovered {
                        TOOLBAR_ACTIVE
                    } else {
                        TOOLBAR_HOVER
                    },
                );
                texts.push(TextRun {
                    x: vrc.x,
                    y: vrc.y,
                    width: vrc.width as i32,
                    height: vrc.height as i32,
                    text: format!("{}", session.canvas.shape_corner_radius),
                    style: TextStyle::UiValue,
                    align: TextAlign::Center,
                    color: if active { ACCENT } else { TOOLBAR_ICON },
                });
            }
            StyleWidget::TextBold => {
                let active = session.canvas.text_bold;
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_ACTIVE);
                    ACCENT
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_HOVER);
                    }
                    TOOLBAR_ICON
                };
                draw_text_bold_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::TextItalic => {
                let active = session.canvas.text_italic;
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_ACTIVE);
                    ACCENT
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_HOVER);
                    }
                    TOOLBAR_ICON
                };
                draw_text_italic_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::TextOutline => {
                let active = session.canvas.text_outline;
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_ACTIVE);
                    ACCENT
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_HOVER);
                    }
                    TOOLBAR_ICON
                };
                draw_text_outline_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::FontSizeBtn => {
                let active = session.style_popover == StylePopover::Slider(SliderTarget::MainSize);
                surface.fill_rounded_rect(
                    local,
                    local.height as f32 * 0.5,
                    if active || is_hovered {
                        TOOLBAR_ACTIVE
                    } else {
                        TOOLBAR_HOVER
                    },
                );
                texts.push(TextRun {
                    x: local.x + (4.0 * scale).round() as i32,
                    y: local.y,
                    width: (local.width as i32 - (22.0 * scale).round() as i32).max(24),
                    height: local.height as i32,
                    text: format!("{}", session.canvas.text_size),
                    style: TextStyle::UiValue,
                    align: TextAlign::Center,
                    color: if active { ACCENT } else { TOOLBAR_ICON },
                });
                draw_chevron(
                    surface,
                    local.right() as f32 - 11.0 * scale,
                    cy,
                    scale,
                    active,
                );
            }
            StyleWidget::StepPreview => {
                surface.fill_circle(cx, cy, 12.0 * scale, TOOLBAR_ICON);
                texts.push(TextRun {
                    x: local.x,
                    y: local.y,
                    width: local.width as i32,
                    height: local.height as i32,
                    text: session
                        .canvas
                        .step_format
                        .format_value(session.canvas.next_step),
                    style: TextStyle::UiValue,
                    align: TextAlign::Center,
                    color: WHITE,
                });
            }
            StyleWidget::StepInc => {
                if is_hovered {
                    surface.fill_rounded_rect(local, 5.0 * scale, TOOLBAR_HOVER);
                }
                draw_chevron(surface, cx, cy, scale, true);
            }
            StyleWidget::StepDec => {
                if is_hovered {
                    surface.fill_rounded_rect(local, 5.0 * scale, TOOLBAR_HOVER);
                }
                draw_chevron(surface, cx, cy, scale, false);
            }
            StyleWidget::StepFormatPill => {
                let open = session.style_popover == StylePopover::StepFormat;
                surface.fill_rounded_rect(
                    local,
                    local.height as f32 * 0.5,
                    if open || is_hovered {
                        TOOLBAR_ACTIVE
                    } else {
                        TOOLBAR_HOVER
                    },
                );
                texts.push(TextRun {
                    x: local.x + (6.0 * scale).round() as i32,
                    y: local.y,
                    width: (local.width as i32 - (22.0 * scale).round() as i32).max(28),
                    height: local.height as i32,
                    text: session.canvas.step_format.preview_label().into(),
                    style: TextStyle::UiValue,
                    align: TextAlign::Center,
                    color: ACCENT,
                });
                draw_chevron(
                    surface,
                    local.right() as f32 - 10.0 * scale,
                    cy,
                    scale,
                    open,
                );
            }
            StyleWidget::StepSizeBtn => {
                let active = session.style_popover == StylePopover::Slider(SliderTarget::MainSize);
                let icon_color = if active || is_hovered {
                    ACCENT
                } else {
                    TOOLBAR_ICON
                };
                draw_thickness_icon(
                    surface,
                    local.x as f32 + 11.0 * scale,
                    cy,
                    scale,
                    icon_color,
                );
                let vx = local.x + (23.0 * scale).round() as i32;
                let vw = (local.width as i32 - (23.0 * scale).round() as i32).max(26);
                let vrc = PhysicalRect::new(vx, local.y, vw as u32, local.height);
                surface.fill_rounded_rect(
                    vrc,
                    6.0 * scale,
                    if active || is_hovered {
                        TOOLBAR_ACTIVE
                    } else {
                        TOOLBAR_HOVER
                    },
                );
                texts.push(TextRun {
                    x: vrc.x,
                    y: vrc.y,
                    width: vrc.width as i32,
                    height: vrc.height as i32,
                    text: format!("{}", session.canvas.step_size),
                    style: TextStyle::UiValue,
                    align: TextAlign::Center,
                    color: if active { ACCENT } else { TOOLBAR_ICON },
                });
            }
            StyleWidget::ModeRect => {
                let active = match session.canvas.active_tool {
                    Some(ToolKind::Mosaic) => session.canvas.mosaic_mode == StrokeMode::Rect,
                    Some(ToolKind::Eraser) => session.canvas.eraser_mode == StrokeMode::Rect,
                    _ => false,
                };
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_ACTIVE);
                    ACCENT
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_HOVER);
                    }
                    TOOLBAR_ICON
                };
                draw_mode_rect_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::ModeBrush => {
                let active = match session.canvas.active_tool {
                    Some(ToolKind::Mosaic) => session.canvas.mosaic_mode == StrokeMode::Brush,
                    Some(ToolKind::Eraser) => session.canvas.eraser_mode == StrokeMode::Brush,
                    _ => false,
                };
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_ACTIVE);
                    ACCENT
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_HOVER);
                    }
                    TOOLBAR_ICON
                };
                draw_mode_brush_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::MosaicEffectPill => {
                surface.fill_rounded_rect(local, local.height as f32 * 0.5, TOOLBAR_HOVER);
                texts.push(TextRun {
                    x: local.x + (8.0 * scale).round() as i32,
                    y: local.y,
                    width: (local.width as i32 - (24.0 * scale).round() as i32).max(28),
                    height: local.height as i32,
                    text: session.canvas.mosaic_effect.label().into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: TOOLBAR_ICON,
                });
                draw_chevron(
                    surface,
                    local.right() as f32 - 11.0 * scale,
                    cy,
                    scale,
                    session.style_popover == StylePopover::MosaicEffect,
                );
            }
            StyleWidget::InlineMosaicSlider => {
                draw_slider_track(surface, local, scale, 4, 48, session.canvas.mosaic_strength);
            }
            StyleWidget::ClearAllBtn => {
                if is_hovered {
                    surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_HOVER);
                }
                texts.push(TextRun {
                    x: local.x,
                    y: local.y,
                    width: local.width as i32,
                    height: local.height as i32,
                    text: "全部清除".into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: DANGER,
                });
            }
            StyleWidget::ActiveSwatch => {
                let pad = (3.0 * scale).round() as i32;
                let inner = PhysicalRect::new(
                    local.x + pad,
                    local.y + pad,
                    (local.width as i32 - pad * 2).max(4) as u32,
                    (local.height as i32 - pad * 2).max(4) as u32,
                );
                surface.stroke_rainbow_rounded_rect(
                    local,
                    swatch_r + 1.5 * scale,
                    (2.0 * scale).max(1.8),
                );
                surface.fill_rounded_rect(
                    inner,
                    (swatch_r - 1.5 * scale).max(2.0),
                    session.canvas.color,
                );
                if session.canvas.color == WHITE {
                    surface.stroke_rounded_rect(
                        inner,
                        (swatch_r - 1.5 * scale).max(2.0),
                        1.0,
                        TOOLBAR_BORDER,
                    );
                }
            }
            StyleWidget::ColorSwatch(i) => {
                let color = COLOR_PALETTE[i];
                surface.fill_rounded_rect(local, swatch_r, color);
                if color == WHITE {
                    surface.stroke_rounded_rect(local, swatch_r, 1.0, TOOLBAR_BORDER);
                }
                if session.canvas.color == color {
                    surface.stroke_rounded_rect(local, swatch_r, (1.8 * scale).max(1.5), ACCENT);
                }
            }
        }
    }

    draw_style_popup(surface, session, mb, scale, texts);
}

pub(crate) fn draw_chevron(surface: &mut Surface<'_>, cx: f32, cy: f32, scale: f32, up: bool) {
    draw_chevron_icon(surface, cx, cy, scale, up, TEXT_HINT);
}

fn draw_slider_track(
    surface: &mut Surface<'_>,
    rect: PhysicalRect,
    scale: f32,
    min: u32,
    max: u32,
    value: u32,
) {
    let track_h = (12.0 * scale).round() as i32;
    let ty = rect.y + (rect.height as i32 - track_h) / 2;
    let tw = rect.width as i32;
    let bg = PhysicalRect::new(rect.x, ty, tw as u32, track_h as u32);
    surface.fill_rounded_rect(bg, track_h as f32 * 0.5, TOOLBAR_HOVER);

    let frac = (value.clamp(min, max) - min) as f32 / (max - min).max(1) as f32;
    let fill_w = ((tw as f32 * frac).round() as i32).max(track_h);
    let fill = PhysicalRect::new(rect.x, ty, fill_w as u32, track_h as u32);
    surface.fill_rounded_rect(fill, track_h as f32 * 0.5, ACCENT);

    let knob_r = (track_h as f32 * 0.5 - 1.5 * scale).max(3.5);
    let knob_cx = rect.x as f32 + fill_w as f32 - track_h as f32 * 0.5;
    let knob_cy = ty as f32 + track_h as f32 * 0.5;
    surface.fill_circle(knob_cx, knob_cy, knob_r, WHITE);
}

fn draw_line_style_preview(
    surface: &mut Surface<'_>,
    x0: f32,
    x1: f32,
    y: f32,
    style: LineStyle,
    w: f32,
    c: Rgba,
) {
    let pattern = style.pattern();
    if pattern.is_empty() {
        surface.draw_line_aa(x0, y, x1, y, w, c);
        return;
    }
    let unit = (w * 1.4).max(2.2);
    let mut x = x0;
    let mut idx = 0usize;
    while x < x1 {
        let seg = (pattern[idx % pattern.len()] * unit).min(x1 - x);
        if idx.is_multiple_of(2) && seg > 0.4 {
            surface.draw_line_aa(x, y, x + seg, y, w, c);
        }
        x += seg;
        idx += 1;
    }
}

fn draw_arrow_style_preview(
    surface: &mut Surface<'_>,
    x0: f32,
    x1: f32,
    y: f32,
    style: ArrowStyle,
    w: f32,
    c: Rgba,
) {
    let head = 5.4 * (w / 1.6);
    let wing = 3.4 * (w / 1.6);
    match style {
        ArrowStyle::Tapered => {
            let mid = (x0 + x1) * 0.5;
            surface.draw_line_aa(x0, y, mid, y, w * 0.55, c);
            surface.draw_line_aa(mid, y, x1 - head * 0.65, y, w * 1.25, c);
            fill_triangle_aa(
                surface,
                (x1, y),
                (x1 - head, y - wing),
                (x1 - head, y + wing),
                0.35,
                c,
            );
        }
        ArrowStyle::OpenSingle => {
            surface.draw_line_aa(x0, y, x1, y, w, c);
            surface.draw_line_aa(x1, y, x1 - head, y - wing, w, c);
            surface.draw_line_aa(x1, y, x1 - head, y + wing, w, c);
        }
        ArrowStyle::OpenDouble => {
            surface.draw_line_aa(x0, y, x1, y, w, c);
            surface.draw_line_aa(x1, y, x1 - head, y - wing, w, c);
            surface.draw_line_aa(x1, y, x1 - head, y + wing, w, c);
            surface.draw_line_aa(x0, y, x0 + head, y - wing, w, c);
            surface.draw_line_aa(x0, y, x0 + head, y + wing, w, c);
        }
        ArrowStyle::FilledSingle => {
            surface.draw_line_aa(x0, y, x1 - head * 0.65, y, w, c);
            fill_triangle_aa(
                surface,
                (x1, y),
                (x1 - head, y - wing),
                (x1 - head, y + wing),
                0.35,
                c,
            );
        }
        ArrowStyle::FilledDouble => {
            surface.draw_line_aa(x0 + head * 0.65, y, x1 - head * 0.65, y, w, c);
            fill_triangle_aa(
                surface,
                (x1, y),
                (x1 - head, y - wing),
                (x1 - head, y + wing),
                0.35,
                c,
            );
            fill_triangle_aa(
                surface,
                (x0, y),
                (x0 + head, y - wing),
                (x0 + head, y + wing),
                0.35,
                c,
            );
        }
        ArrowStyle::Dimension => {
            surface.draw_line_aa(x0, y, x1, y, w, c);
            surface.draw_line_aa(x0, y - wing, x0, y + wing, w, c);
            surface.draw_line_aa(x1, y - wing, x1, y + wing, w, c);
        }
        ArrowStyle::DimensionArrow => {
            surface.draw_line_aa(x0, y, x1, y, w, c);
            surface.draw_line_aa(x0, y - wing, x0, y + wing, w, c);
            surface.draw_line_aa(x1, y - wing, x1, y + wing, w, c);
            surface.draw_line_aa(x1 - 1.5, y, x1 - head, y - wing * 0.85, w, c);
            surface.draw_line_aa(x1 - 1.5, y, x1 - head, y + wing * 0.85, w, c);
            surface.draw_line_aa(x0 + 1.5, y, x0 + head, y - wing * 0.85, w, c);
            surface.draw_line_aa(x0 + 1.5, y, x0 + head, y + wing * 0.85, w, c);
        }
    }
}

fn draw_style_popup(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let Some(pop) = session.popup_layout() else {
        return;
    };
    let radius = 10.0 * scale;

    match pop {
        PopupLayout::LineStyles { rect, items } => {
            let local_pop =
                PhysicalRect::new(rect.x - mb.x, rect.y - mb.y, rect.width, rect.height);
            surface.draw_soft_shadow(local_pop, radius, (3.0 * scale).round() as i32);
            surface.fill_rounded_rect(local_pop, radius, TOOLBAR_BG);
            surface.stroke_rounded_rect(local_pop, radius, 1.0, TOOLBAR_BORDER);
            for (style, gr) in items {
                let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
                let sel = session.canvas.line_style == style;
                let lc = if sel {
                    surface.fill_rounded_rect(lr, 6.0 * scale, ACCENT);
                    WHITE
                } else {
                    TOOLBAR_ICON
                };
                draw_line_style_preview(
                    surface,
                    lr.x as f32 + 12.0 * scale,
                    lr.right() as f32 - 12.0 * scale,
                    lr.y as f32 + lr.height as f32 * 0.5,
                    style,
                    (1.8 * scale).max(1.6),
                    lc,
                );
            }
        }
        PopupLayout::ArrowStyles { rect, items } => {
            let local_pop =
                PhysicalRect::new(rect.x - mb.x, rect.y - mb.y, rect.width, rect.height);
            surface.draw_soft_shadow(local_pop, radius, (3.0 * scale).round() as i32);
            surface.fill_rounded_rect(local_pop, radius, TOOLBAR_BG);
            surface.stroke_rounded_rect(local_pop, radius, 1.0, TOOLBAR_BORDER);
            for (style, gr) in items {
                let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
                let sel = session.canvas.arrow_style == style;
                let lc = if sel {
                    surface.fill_rounded_rect(lr, 6.0 * scale, ACCENT);
                    WHITE
                } else {
                    TOOLBAR_ICON
                };
                draw_arrow_style_preview(
                    surface,
                    lr.x as f32 + 14.0 * scale,
                    lr.right() as f32 - 14.0 * scale,
                    lr.y as f32 + lr.height as f32 * 0.5,
                    style,
                    (1.7 * scale).max(1.5),
                    lc,
                );
            }
        }
        PopupLayout::StepFormats { rect, items } => {
            let local_pop =
                PhysicalRect::new(rect.x - mb.x, rect.y - mb.y, rect.width, rect.height);
            surface.draw_soft_shadow(local_pop, radius, (3.0 * scale).round() as i32);
            surface.fill_rounded_rect(local_pop, radius, TOOLBAR_BG);
            surface.stroke_rounded_rect(local_pop, radius, 1.0, TOOLBAR_BORDER);
            for (fmt, gr) in items {
                let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
                let sel = session.canvas.step_format == fmt;
                let tc = if sel {
                    surface.fill_rounded_rect(lr, 6.0 * scale, ACCENT);
                    WHITE
                } else {
                    TOOLBAR_ICON
                };
                texts.push(TextRun {
                    x: lr.x + (10.0 * scale).round() as i32,
                    y: lr.y,
                    width: lr.width as i32 - (10.0 * scale).round() as i32,
                    height: lr.height as i32,
                    text: fmt.preview_label().into(),
                    style: TextStyle::UiValue,
                    align: TextAlign::Left,
                    color: tc,
                });
            }
        }
        PopupLayout::MosaicEffects { rect, items } => {
            let local_pop =
                PhysicalRect::new(rect.x - mb.x, rect.y - mb.y, rect.width, rect.height);
            surface.draw_soft_shadow(local_pop, radius, (3.0 * scale).round() as i32);
            surface.fill_rounded_rect(local_pop, radius, TOOLBAR_BG);
            surface.stroke_rounded_rect(local_pop, radius, 1.0, TOOLBAR_BORDER);
            for (ef, gr) in items {
                let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
                let sel = session.canvas.mosaic_effect == ef;
                let tc = if sel {
                    surface.fill_rounded_rect(lr, 6.0 * scale, ACCENT);
                    WHITE
                } else {
                    TOOLBAR_ICON
                };
                texts.push(TextRun {
                    x: lr.x + (10.0 * scale).round() as i32,
                    y: lr.y,
                    width: lr.width as i32 - (10.0 * scale).round() as i32,
                    height: lr.height as i32,
                    text: ef.label().into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Left,
                    color: tc,
                });
            }
        }
        PopupLayout::Slider {
            target,
            rect,
            anchor_x,
            anchor_above,
            label_rect,
            track_rect,
            value_rect,
            presets,
            hint_rect,
            title,
            min,
            max,
            value,
        } => {
            let local_pop =
                PhysicalRect::new(rect.x - mb.x, rect.y - mb.y, rect.width, rect.height);
            surface.draw_soft_shadow(local_pop, radius, (3.0 * scale).round() as i32);
            surface.fill_rounded_rect(local_pop, radius, TOOLBAR_BG);
            surface.stroke_rounded_rect(local_pop, radius, 1.0, TOOLBAR_BORDER);
            draw_popover_caret(
                surface,
                local_pop,
                (anchor_x - mb.x) as f32,
                anchor_above,
                scale,
            );

            texts.push(TextRun {
                x: label_rect.x - mb.x,
                y: label_rect.y - mb.y,
                width: label_rect.width as i32,
                height: label_rect.height as i32,
                text: title.into(),
                style: TextStyle::UiCaption,
                align: TextAlign::Left,
                color: TOOLBAR_ICON,
            });

            let local_track = PhysicalRect::new(
                track_rect.x - mb.x,
                track_rect.y - mb.y,
                track_rect.width,
                track_rect.height,
            );
            draw_slider_track(surface, local_track, scale, min, max, value);

            let display_val = if target == SliderTarget::CornerRadius {
                session.canvas.shape_corner_radius
            } else {
                value
            };
            texts.push(TextRun {
                x: value_rect.x - mb.x,
                y: value_rect.y - mb.y,
                width: value_rect.width as i32,
                height: value_rect.height as i32,
                text: format!("{display_val}"),
                style: TextStyle::UiValue,
                align: TextAlign::Center,
                color: TOOLBAR_ICON,
            });

            if !presets.is_empty() {
                let full_r = session
                    .canvas
                    .active_shape()
                    .filter(|(k, _, _)| *k == ShapeKind::Rect)
                    .map(|(_, r, _)| (r.width.min(r.height) / 2).clamp(1, 200))
                    .unwrap_or(100);
                for (label, preset_val, gr) in presets {
                    let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
                    let is_active = match preset_val {
                        Some(v) => session.canvas.shape_corner_radius == v,
                        None => session.canvas.shape_corner_radius >= full_r && full_r > 24,
                    };
                    let is_hov = gr.contains(session.cursor);
                    let bg = if is_active {
                        ACCENT
                    } else if is_hov {
                        TOOLBAR_ACTIVE
                    } else {
                        TOOLBAR_HOVER
                    };
                    let tc = if is_active {
                        WHITE
                    } else if is_hov {
                        ACCENT
                    } else {
                        TOOLBAR_ICON
                    };
                    surface.fill_rounded_rect(lr, 6.0 * scale, bg);
                    texts.push(TextRun {
                        x: lr.x,
                        y: lr.y,
                        width: lr.width as i32,
                        height: lr.height as i32,
                        text: label.into(),
                        style: TextStyle::UiCaption,
                        align: TextAlign::Center,
                        color: tc,
                    });
                }
            }

            texts.push(TextRun {
                x: hint_rect.x - mb.x,
                y: hint_rect.y - mb.y,
                width: hint_rect.width as i32,
                height: hint_rect.height as i32,
                text: "也可以用滚轮调整。".into(),
                style: TextStyle::UiCaption,
                align: TextAlign::Left,
                color: TEXT_HINT,
            });
        }
    }
}

/// 在二级样式弹窗顶部或底部绘制指向触发按钮的细边框小三角箭头。
fn draw_popover_caret(
    surface: &mut Surface<'_>,
    pop: PhysicalRect,
    anchor_x: f32,
    point_up: bool,
    scale: f32,
) {
    let tip_h = (5.5 * scale).round().max(4.0) as i32;
    let half_w = 5.5 * scale;
    let cx = anchor_x.clamp(
        pop.x as f32 + 14.0 * scale,
        (pop.right() as f32 - 14.0 * scale).max(pop.x as f32 + 14.0 * scale),
    );
    let base_y = if point_up { pop.y } else { pop.bottom() - 1 };
    let dir = if point_up { -1 } else { 1 };

    // 逐行填充三角内部（并覆盖底边 1px 边框以消除接缝）
    for step in 0..=tip_h {
        let frac = 1.0 - (step as f32 / tip_h as f32);
        let span = (half_w * frac).round() as i32;
        let y = base_y + dir * step;
        surface.fill_rect(
            cx.round() as i32 - span,
            y,
            (span * 2 + 1).max(1),
            1,
            TOOLBAR_BG,
        );
    }
    let tip_y = (base_y + dir * tip_h) as f32;
    surface.draw_line_aa(cx - half_w, base_y as f32, cx, tip_y, 1.0, TOOLBAR_BORDER);
    surface.draw_line_aa(cx + half_w, base_y as f32, cx, tip_y, 1.0, TOOLBAR_BORDER);
}

/// 绘制活动图形的 8 点蓝色方框缩放控点，以及矩形右上角内侧的画布圆角直接拖拽控点。
fn draw_active_shape_handles(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let Some((kind, rect, corner_radius)) = session.canvas.active_shape() else {
        return;
    };
    if rect.intersect(&mb).is_none() {
        return;
    }

    let handle_sz = (7.2 * scale).round().max(6.0) as i32;
    let half = handle_sz / 2;
    let fill = Rgba::new(0xE8, 0xEC, 0xF3, 0xFF);
    let stroke = (1.3 * scale).max(1.2);
    for handle in ResizeHandle::ALL {
        let hp = handle.position_on(rect);
        let hr = PhysicalRect::new(
            hp.x - mb.x - half,
            hp.y - mb.y - half,
            handle_sz as u32,
            handle_sz as u32,
        );
        surface.fill_rect(hr.x, hr.y, handle_sz, handle_sz, fill);
        surface.stroke_rounded_rect(hr, 1.0, stroke, ACCENT);
    }

    if kind == ShapeKind::Rect {
        if let Some(cp) = session.active_shape_corner_handle() {
            let lx = (cp.x - mb.x) as f32;
            let ly = (cp.y - mb.y) as f32;
            let dragging = session.drag == DragMode::AdjustingCornerRadius;
            let hovering = dragging
                || session.hit_active_shape(session.cursor) == Some(ShapeHit::CornerRadius);

            if hovering {
                let right_x = (rect.right() - mb.x) as f32;
                surface.draw_line_aa(lx, ly, right_x, ly, (1.2 * scale).max(1.0), ACCENT_SOFT);
                surface.fill_circle(lx, ly, 8.2 * scale, ACCENT_SOFT);
            }

            let knob_r = 4.8 * scale;
            surface.fill_circle(lx, ly, knob_r, WHITE);
            surface.stroke_circle(lx, ly, knob_r, (1.6 * scale).max(1.4), ACCENT);
            surface.fill_circle(lx, ly, 1.7 * scale, ACCENT);

            if dragging {
                let max_r = (rect.width.min(rect.height) / 2).min(200);
                let cur_r = corner_radius.round() as u32;
                let badge = if cur_r >= max_r && max_r > 0 {
                    format!("圆角 {cur_r}px · 最大")
                } else {
                    format!("圆角 {cur_r}px")
                };
                let bw = (estimate_ui_text_width(&badge, scale).ceil() as i32
                    + (16.0 * scale).round() as i32)
                    .max((72.0 * scale).round() as i32);
                let bh = (24.0 * scale).round() as i32;
                let bx = (lx.round() as i32 - bw / 2).clamp(8, (mb.width as i32 - bw - 8).max(8));
                let by = (ly.round() as i32 - bh - (12.0 * scale).round() as i32).max(8);
                let br = PhysicalRect::new(bx, by, bw as u32, bh as u32);
                surface.draw_soft_shadow(br, 6.0 * scale, (2.0 * scale).round() as i32);
                surface.fill_rounded_rect(br, 6.0 * scale, GLASS_BG);
                surface.stroke_rounded_rect(br, 6.0 * scale, 1.0, GLASS_BORDER);
                texts.push(TextRun {
                    x: br.x,
                    y: br.y,
                    width: bw,
                    height: bh,
                    text: badge,
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: TEXT_PRIMARY,
                });
            }
        }
    }
}

pub(crate) fn draw_toolbar_grip(surface: &mut Surface<'_>, cx: f32, cy: f32, scale: f32) {
    for col in [-1.0f32, 1.0] {
        for row in [-1.0f32, 0.0, 1.0] {
            surface.fill_circle(
                cx + col * 2.2 * scale,
                cy + row * 4.2 * scale,
                1.1 * scale,
                TOOLBAR_GRIP,
            );
        }
    }
}

fn draw_region_frame(
    surface: &mut Surface<'_>,
    sel: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
    with_handles: bool,
    texts: &mut Vec<TextRun>,
) {
    let lx = sel.x - mb.x;
    let ly = sel.y - mb.y;
    let lw = sel.width as i32;
    let lh = sel.height as i32;
    let border = if with_handles {
        (1.5 * scale).round().max(1.0) as i32
    } else {
        (2.0 * scale).round().max(2.0) as i32
    };

    surface.stroke_rect(
        lx - border - 1,
        ly - border - 1,
        lw + (border + 1) * 2,
        lh + (border + 1) * 2,
        1,
        CONTRAST_OUTLINE,
    );
    surface.stroke_rect(
        lx - border,
        ly - border,
        lw + border * 2,
        lh + border * 2,
        border,
        ACCENT,
    );

    if with_handles {
        let handle_r = 4.2 * scale;
        for handle in ResizeHandle::ALL {
            let hp = handle.position_on(sel);
            let hx = (hp.x - mb.x) as f32;
            let hy = (hp.y - mb.y) as f32;
            surface.fill_circle(hx, hy + scale, handle_r + 1.0, Rgba::new(0, 0, 0, 90));
            surface.fill_circle(hx, hy, handle_r, WHITE);
            surface.stroke_circle(hx, hy, handle_r, 1.5 * scale, ACCENT);
        }
    }

    if lx + lw > 0 && lx < mb.width as i32 && ly + lh > 0 && ly < mb.height as i32 {
        let label = format!("{} × {}", sel.width, sel.height);
        let pill_w = ((label.chars().count() as f32 * 7.6 + 22.0) * scale).round() as i32;
        let pill_h = (26.0 * scale).round() as i32;
        let gap = (10.0 * scale).round() as i32;
        let radius = 6.0 * scale;

        let pill_x = lx.clamp(8, (mb.width as i32 - pill_w - 8).max(8));
        let pill_y = if ly - pill_h - gap >= 8 {
            ly - pill_h - gap
        } else {
            ly + gap
        };

        let pill_rect = PhysicalRect::new(pill_x, pill_y, pill_w as u32, pill_h as u32);
        surface.draw_soft_shadow(pill_rect, radius, (2.0 * scale).round() as i32);
        surface.fill_rounded_rect(pill_rect, radius, GLASS_BG);
        surface.stroke_rounded_rect(pill_rect, radius, 1.0, GLASS_BORDER);

        texts.push(TextRun {
            x: pill_x,
            y: pill_y,
            width: pill_w,
            height: pill_h,
            text: label,
            style: TextStyle::UiSemibold,
            align: TextAlign::Center,
            color: TEXT_PRIMARY,
        });
    }
}

fn estimate_ui_text_width(text: &str, scale: f32) -> f32 {
    let base: f32 = text
        .chars()
        .map(|ch| {
            if ch == ' ' {
                4.2
            } else if ch.is_ascii() {
                8.0
            } else {
                13.6
            }
        })
        .sum();
    base * scale
}

fn expand_rect(r: PhysicalRect, pad: i32) -> PhysicalRect {
    PhysicalRect::new(
        r.x - pad,
        r.y - pad,
        (r.width as i32 + pad * 2).max(0) as u32,
        (r.height as i32 + pad * 2).max(0) as u32,
    )
}

/// 计算全局快捷键提示卡的避让位置：默认贴左下角，光标或选区靠近时自动移至左上角（再到右侧）。
fn compute_shortcut_guide_rect(
    mon_w: i32,
    mon_h: i32,
    cursor_local: PhysicalPoint,
    avoid_rects: &[PhysicalRect],
    panel_w: i32,
    panel_h: i32,
    scale: f32,
) -> Option<PhysicalRect> {
    let margin = (18.0 * scale).round() as i32;
    if panel_w + margin * 2 > mon_w || panel_h + margin * 2 > mon_h {
        return None;
    }

    let cursor_pad = (28.0 * scale).round() as i32;
    let rect_pad = (10.0 * scale).round() as i32;
    let pw = panel_w as u32;
    let ph = panel_h as u32;

    let candidates = [
        // 1. 默认左下角
        PhysicalRect::new(margin, mon_h - margin - panel_h, pw, ph),
        // 2. 光标/选区靠近左下角时自动上移至左上角
        PhysicalRect::new(margin, margin, pw, ph),
        // 3. 左侧均被遮挡时依次回退至右下角、右上角
        PhysicalRect::new(mon_w - margin - panel_w, mon_h - margin - panel_h, pw, ph),
        PhysicalRect::new(mon_w - margin - panel_w, margin, pw, ph),
    ];

    candidates.into_iter().find(|&cand| {
        let cursor_zone = expand_rect(cand, cursor_pad);
        if cursor_zone.contains(cursor_local) {
            return false;
        }
        let rect_zone = expand_rect(cand, rect_pad);
        avoid_rects.iter().all(|r| rect_zone.intersect(r).is_none())
    })
}

struct ShortcutGuideLayout {
    panel_rect: PhysicalRect,
    rows: [(&'static str, &'static str); 13],
    pill_widths: [i32; 13],
    pad_x: i32,
    pad_y: i32,
    row_h: i32,
    row_gap: i32,
    pill_h: i32,
    pill_radius: f32,
    col_gap: i32,
    key_col_w: i32,
    desc_col_w: i32,
}

fn compute_shortcut_guide_layout(
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    magnifier_rect: Option<PhysicalRect>,
) -> Option<ShortcutGuideLayout> {
    let tab_desc = if session.snap_window_only {
        "切换检测窗口或元素（仅窗口）"
    } else {
        "切换检测窗口或元素"
    };
    let rows: [(&'static str, &'static str); 13] = [
        ("W / A / S / D", "移动鼠标光标"),
        ("鼠标滚轮", "选择上层或下层 UI 元素"),
        ("Tab", tab_desc),
        (", / .", "查看截图历史记录"),
        ("R / Shift+R", "恢复 / 重复上次选区"),
        ("M", "开关屏幕像素标尺"),
        ("Shift / C", "切换色值格式 / 复制色值"),
        ("方向键", "微调选区（Shift 调大小）"),
        ("Ctrl+A", "全屏选中"),
        ("L / G", "长截图 / 录制视频"),
        ("T", "识别翻译区域文字"),
        ("F2", "贴图"),
        ("Esc / 右键", "取消选区或退出"),
    ];

    let pad_x = (16.0 * scale).round() as i32;
    let pad_y = (14.0 * scale).round() as i32;
    let row_h = (25.0 * scale).round() as i32;
    let row_gap = (8.0 * scale).round() as i32;
    let pill_h = (23.0 * scale).round() as i32;
    let pill_pad_x = (9.0 * scale).round() as i32;
    let pill_min_w = (26.0 * scale).round() as i32;
    let pill_radius = 6.0 * scale;
    let col_gap = (12.0 * scale).round() as i32;

    let mut pill_widths = [0i32; 13];
    let mut key_col_w = 0i32;
    let mut desc_col_w = 0i32;
    for (i, &(key, desc)) in rows.iter().enumerate() {
        let kw =
            (estimate_ui_text_width(key, scale).ceil() as i32 + pill_pad_x * 2).max(pill_min_w);
        let dw = estimate_ui_text_width(desc, scale).ceil() as i32 + (4.0 * scale).round() as i32;
        pill_widths[i] = kw;
        key_col_w = key_col_w.max(kw);
        desc_col_w = desc_col_w.max(dw);
    }

    let panel_w = pad_x * 2 + key_col_w + col_gap + desc_col_w;
    let panel_h = pad_y * 2 + rows.len() as i32 * row_h + (rows.len() as i32 - 1) * row_gap;

    let mut avoid = Vec::with_capacity(3);
    if let Some(sel) = session.selection.and_then(|s| s.intersect(&mb)) {
        avoid.push(PhysicalRect::new(
            sel.x - mb.x,
            sel.y - mb.y,
            sel.width,
            sel.height,
        ));
    }
    if let Some(bar) = session
        .toolbar_layout()
        .and_then(|l| l.bar_rect.intersect(&mb))
    {
        avoid.push(PhysicalRect::new(
            bar.x - mb.x,
            bar.y - mb.y,
            bar.width,
            bar.height,
        ));
    }
    if let Some(mag) = magnifier_rect {
        avoid.push(mag);
    }

    let cursor_local = PhysicalPoint::new(session.cursor.x - mb.x, session.cursor.y - mb.y);
    let panel_rect = compute_shortcut_guide_rect(
        mb.width as i32,
        mb.height as i32,
        cursor_local,
        &avoid,
        panel_w,
        panel_h,
        scale,
    )?;

    Some(ShortcutGuideLayout {
        panel_rect,
        rows,
        pill_widths,
        pad_x,
        pad_y,
        row_h,
        row_gap,
        pill_h,
        pill_radius,
        col_gap,
        key_col_w,
        desc_col_w,
    })
}

fn draw_shortcut_guide(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    magnifier_rect: Option<PhysicalRect>,
    texts: &mut Vec<TextRun>,
) {
    if let Some(gl) = compute_shortcut_guide_layout(session, mb, scale, magnifier_rect) {
        draw_shortcut_guide_with_layout(surface, &gl, scale, texts);
    }
}

fn draw_shortcut_guide_with_layout(
    surface: &mut Surface<'_>,
    gl: &ShortcutGuideLayout,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let panel_rect = gl.panel_rect;
    let radius = 12.0 * scale;
    let card_bg = Rgba::new(0x0E, 0x10, 0x14, 0xE6);
    let keycap_bg = Rgba::new(0xF6, 0xF7, 0xF9, 0xFF);

    surface.draw_soft_shadow(panel_rect, radius, (4.0 * scale).round() as i32);
    surface.fill_rounded_rect(panel_rect, radius, card_bg);
    surface.stroke_rounded_rect(panel_rect, radius, 1.0, GLASS_BORDER);

    let key_col_right = panel_rect.x + gl.pad_x + gl.key_col_w;
    let desc_x = key_col_right + gl.col_gap;
    let mut y = panel_rect.y + gl.pad_y;

    for (i, &(key, desc)) in gl.rows.iter().enumerate() {
        let kw = gl.pill_widths[i];
        let pill_rect = PhysicalRect::new(
            key_col_right - kw,
            y + (gl.row_h - gl.pill_h) / 2,
            kw as u32,
            gl.pill_h as u32,
        );
        surface.fill_rounded_rect(pill_rect, gl.pill_radius, keycap_bg);

        texts.push(TextRun {
            x: pill_rect.x,
            y: pill_rect.y,
            width: kw,
            height: gl.pill_h,
            text: key.into(),
            style: TextStyle::UiSemibold,
            align: TextAlign::Center,
            color: TOOLBAR_ICON,
        });
        texts.push(TextRun {
            x: desc_x,
            y,
            width: gl.desc_col_w,
            height: gl.row_h,
            text: desc.into(),
            style: TextStyle::UiSemibold,
            align: TextAlign::Left,
            color: TEXT_PRIMARY,
        });
        y += gl.row_h + gl.row_gap;
    }
}

fn magnifier_panel_rect(session: &CaptureSession, mb: PhysicalRect, scale: f32) -> PhysicalRect {
    const GRID: i32 = 11;
    let pad = (10.0 * scale).round() as i32;
    let cell = (13.0 * scale).round() as i32;
    let loupe_size = GRID * cell;
    let panel_w = (loupe_size + pad * 2).max((196.0 * scale).round() as i32);
    let info_h = (76.0 * scale).round() as i32;
    let panel_h = pad + loupe_size + info_h;

    let cx = session.cursor.x - mb.x;
    let cy = session.cursor.y - mb.y;
    let offset = (20.0 * scale).round() as i32;

    let px = if cx + offset + panel_w + 8 <= mb.width as i32 {
        cx + offset
    } else {
        (cx - offset - panel_w).max(8)
    };
    let py = if cy + offset + panel_h + 8 <= mb.height as i32 {
        cy + offset
    } else {
        (cy - offset - panel_h).max(8)
    };
    PhysicalRect::new(px, py, panel_w as u32, panel_h as u32)
}

fn draw_magnifier(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    _mb: PhysicalRect,
    panel_rect: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    const GRID: i32 = 11;
    const HALF_GRID: i32 = GRID / 2;

    let pad = (10.0 * scale).round() as i32;
    let cell = (13.0 * scale).round() as i32;
    let loupe_size = GRID * cell;
    let panel_w = panel_rect.width as i32;
    let px = panel_rect.x;
    let py = panel_rect.y;
    let radius = 10.0 * scale;

    surface.draw_soft_shadow(panel_rect, radius, (4.0 * scale).round() as i32);
    surface.fill_rounded_rect(panel_rect, radius, GLASS_BG);

    let loupe_x = px + (panel_w - loupe_size) / 2;
    let loupe_y = py + pad;

    for gy in -HALF_GRID..=HALF_GRID {
        for gx in -HALF_GRID..=HALF_GRID {
            let sample_pt = PhysicalPoint::new(session.cursor.x + gx, session.cursor.y + gy);
            let sample = session
                .snapshot
                .pixel_at_global(sample_pt)
                .unwrap_or(Rgba::new(0, 0, 0, 255));
            let cell_x = loupe_x + (gx + HALF_GRID) * cell;
            let cell_y = loupe_y + (gy + HALF_GRID) * cell;
            surface.fill_rect(cell_x, cell_y, cell, cell, sample);
        }
    }

    let grid_color = Rgba::new(255, 255, 255, 22);
    for i in 1..GRID {
        surface.fill_rect(loupe_x + i * cell, loupe_y, 1, loupe_size, grid_color);
        surface.fill_rect(loupe_x, loupe_y + i * cell, loupe_size, 1, grid_color);
    }

    let center_x = loupe_x + HALF_GRID * cell;
    let center_y = loupe_y + HALF_GRID * cell;
    let mid_x = center_x + cell / 2;
    let mid_y = center_y + cell / 2;
    surface.fill_rect(loupe_x, mid_y, center_x - loupe_x, 1, ACCENT_SOFT);
    surface.fill_rect(
        center_x + cell,
        mid_y,
        loupe_x + loupe_size - (center_x + cell),
        1,
        ACCENT_SOFT,
    );
    surface.fill_rect(mid_x, loupe_y, 1, center_y - loupe_y, ACCENT_SOFT);
    surface.fill_rect(
        mid_x,
        center_y + cell,
        1,
        loupe_y + loupe_size - (center_y + cell),
        ACCENT_SOFT,
    );

    surface.stroke_rect(
        center_x,
        center_y,
        cell,
        cell,
        (1.5 * scale).round().max(1.0) as i32,
        ACCENT,
    );
    surface.stroke_rect(loupe_x, loupe_y, loupe_size, loupe_size, 1, GLASS_BORDER);
    surface.stroke_rounded_rect(panel_rect, radius, 1.0, GLASS_BORDER);

    let info_top = loupe_y + loupe_size + (8.0 * scale).round() as i32;
    let color = session.current_color().unwrap_or_default();
    let color_str = session.formatted_color().unwrap_or_default();

    let swatch_r = 6.5 * scale;
    let swatch_cx = (px + pad) as f32 + swatch_r;
    let swatch_cy = info_top as f32 + 10.0 * scale;
    surface.fill_circle(swatch_cx, swatch_cy, swatch_r, color);
    surface.stroke_circle(
        swatch_cx,
        swatch_cy,
        swatch_r,
        1.0,
        Rgba::new(255, 255, 255, 160),
    );

    let text_x = px + pad + (swatch_r * 2.0 + 8.0 * scale).round() as i32;
    let text_w = panel_w - (text_x - px) - pad;
    texts.push(TextRun {
        x: text_x,
        y: info_top,
        width: text_w,
        height: (20.0 * scale).round() as i32,
        text: color_str,
        style: TextStyle::MonoSemibold,
        align: TextAlign::Left,
        color: TEXT_PRIMARY,
    });

    let coord_y = info_top + (20.0 * scale).round() as i32;
    texts.push(TextRun {
        x: px + pad,
        y: coord_y,
        width: panel_w - pad * 2,
        height: (18.0 * scale).round() as i32,
        text: format!("POS  {}, {}", session.cursor.x, session.cursor.y),
        style: TextStyle::MonoRegular,
        align: TextAlign::Left,
        color: TEXT_SECONDARY,
    });

    let div_y = coord_y + (21.0 * scale).round() as i32;
    surface.fill_rect(px + pad, div_y, panel_w - pad * 2, 1, GLASS_DIVIDER);

    texts.push(TextRun {
        x: px + pad,
        y: div_y + (4.0 * scale).round() as i32,
        width: panel_w - pad * 2,
        height: (16.0 * scale).round() as i32,
        text: "Shift 切换 · C 取色 · Ctrl+S 保存".into(),
        style: TextStyle::UiCaption,
        align: TextAlign::Center,
        color: TEXT_HINT,
    });
}

/// 屏幕像素标尺：未框选时绘制全屏十字测距线与顶/左侧像素刻度条；框选后沿选区上/左边缘标出相对像素刻度。
fn draw_pixel_ruler(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let mw = mb.width as i32;
    let mh = mb.height as i32;
    let strip = (20.0 * scale).round() as i32;
    let bg = Rgba::new(15, 23, 42, 215);
    let tick_minor = Rgba::new(203, 213, 225, 165);
    let tick_major = Rgba::new(248, 250, 252, 240);
    let guide_line = Rgba::new(56, 189, 248, 175);

    if let Some(sel) = session.selection.and_then(|s| s.intersect(&mb)) {
        let sx = sel.x - mb.x;
        let sy = sel.y - mb.y;
        let sw = sel.width as i32;
        let sh = sel.height as i32;

        // 顶部水平像素标尺条
        let top_y = if sy >= strip + 4 {
            sy - strip - 2
        } else {
            sy + 2
        };
        surface.fill_rect(sx, top_y, sw, strip, bg);
        let mut x = 0;
        while x <= sw {
            let major = x % 100 == 0;
            let mid = x % 50 == 0;
            let len = if major {
                (10.0 * scale).round() as i32
            } else if mid {
                (7.0 * scale).round() as i32
            } else {
                (4.0 * scale).round() as i32
            };
            surface.fill_rect(
                sx + x,
                top_y + strip - len,
                1,
                len,
                if major { tick_major } else { tick_minor },
            );
            if major && x + 28 < sw {
                texts.push(TextRun {
                    x: sx + x + 3,
                    y: top_y + 1,
                    width: (36.0 * scale).round() as i32,
                    height: (12.0 * scale).round() as i32,
                    text: x.to_string(),
                    style: TextStyle::MonoRegular,
                    align: TextAlign::Left,
                    color: TEXT_PRIMARY,
                });
            }
            x += 10;
        }

        // 左侧垂直像素标尺条
        let left_x = if sx >= strip + 4 {
            sx - strip - 2
        } else {
            sx + 2
        };
        surface.fill_rect(left_x, sy, strip, sh, bg);
        let mut y = 0;
        while y <= sh {
            let major = y % 100 == 0;
            let mid = y % 50 == 0;
            let len = if major {
                (10.0 * scale).round() as i32
            } else if mid {
                (7.0 * scale).round() as i32
            } else {
                (4.0 * scale).round() as i32
            };
            surface.fill_rect(
                left_x + strip - len,
                sy + y,
                len,
                1,
                if major { tick_major } else { tick_minor },
            );
            if major && y > 0 && y + 14 < sh {
                texts.push(TextRun {
                    x: left_x + 1,
                    y: sy + y + 2,
                    width: strip - 2,
                    height: (12.0 * scale).round() as i32,
                    text: y.to_string(),
                    style: TextStyle::MonoRegular,
                    align: TextAlign::Left,
                    color: TEXT_PRIMARY,
                });
            }
            y += 10;
        }
    } else if mb.contains(session.cursor) {
        let cx = session.cursor.x - mb.x;
        let cy = session.cursor.y - mb.y;

        // 全屏十字准星测距参考线
        surface.fill_rect(0, cy, mw, 1, guide_line);
        surface.fill_rect(cx, 0, 1, mh, guide_line);

        // 屏幕顶部与左侧全局像素标尺
        surface.fill_rect(0, 0, mw, strip, bg);
        surface.fill_rect(0, strip, strip, (mh - strip).max(0), bg);
        let mut x = 0;
        while x < mw {
            let major = x % 100 == 0;
            let mid = x % 50 == 0;
            let len = if major {
                (10.0 * scale).round() as i32
            } else if mid {
                (7.0 * scale).round() as i32
            } else {
                (4.0 * scale).round() as i32
            };
            surface.fill_rect(
                x,
                strip - len,
                1,
                len,
                if major { tick_major } else { tick_minor },
            );
            if major && x > 0 && x + 36 < mw {
                texts.push(TextRun {
                    x: x + 3,
                    y: 1,
                    width: (36.0 * scale).round() as i32,
                    height: (12.0 * scale).round() as i32,
                    text: x.to_string(),
                    style: TextStyle::MonoRegular,
                    align: TextAlign::Left,
                    color: TEXT_PRIMARY,
                });
            }
            x += 10;
        }
        let mut y = 0;
        while y < mh {
            let major = y % 100 == 0;
            let mid = y % 50 == 0;
            let len = if major {
                (10.0 * scale).round() as i32
            } else if mid {
                (7.0 * scale).round() as i32
            } else {
                (4.0 * scale).round() as i32
            };
            surface.fill_rect(
                strip - len,
                y,
                len,
                1,
                if major { tick_major } else { tick_minor },
            );
            y += 10;
        }
        // 高亮当前光标在标尺上的投影刻度
        surface.fill_rect(cx - 1, 0, 3, strip, ACCENT);
        surface.fill_rect(0, cy - 1, strip, 3, ACCENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_render_matches_full_render_pixel_for_pixel() {
        use rustpin_platform::SnapWindow;
        let bounds = PhysicalRect::new(0, 0, 1280, 800);
        let mut pixels = vec![0u8; 1280 * 800 * 4];
        for y in 0..800usize {
            for x in 0..1280usize {
                let off = (y * 1280 + x) * 4;
                pixels[off] = (x % 251) as u8;
                pixels[off + 1] = (y % 241) as u8;
                pixels[off + 2] = ((x + y) % 233) as u8;
                pixels[off + 3] = 255;
            }
        }
        let frame = CapturedFrame::new(bounds, pixels).unwrap();
        let monitor = MonitorInfo {
            id: 0,
            name: "Test".into(),
            bounds,
            dpi: 120,
            is_primary: true,
        };
        let mut session = CaptureSession::new(
            frame,
            vec![monitor.clone()],
            vec![SnapWindow {
                hwnd: 1,
                bounds: PhysicalRect::new(120, 80, 900, 620),
                elements: vec![
                    PhysicalRect::new(140, 100, 320, 400),
                    PhysicalRect::new(500, 120, 460, 460),
                ],
            }],
            PhysicalPoint::new(600, 300),
        );
        let cache = MonitorCache::build(&session.snapshot, &monitor);
        let mut inc_buf = vec![0u8; 1280 * 800 * 4];
        let mut ref_buf = vec![0u8; 1280 * 800 * 4];
        let mut state = MonitorRenderState::default();

        let assert_step = |step: &str,
                           session: &CaptureSession,
                           inc_buf: &mut [u8],
                           ref_buf: &mut [u8],
                           state: &mut MonitorRenderState| {
            let prev_snapshot = inc_buf.to_vec();
            let out = render_monitor_incremental(session, &monitor, &cache, inc_buf, state);
            let _ = render_monitor(session, &monitor, &cache, ref_buf);
            assert_eq!(inc_buf, ref_buf, "pixel mismatch at step: {step}");

            // 验证每一颗实际发生变化的像素均落入返回的 dirty_rects 中，保证局部 BitBlt 无残影。
            for y in 0..800i32 {
                let row = y as usize * 1280 * 4;
                if inc_buf[row..row + 1280 * 4] == prev_snapshot[row..row + 1280 * 4] {
                    continue;
                }
                for x in 0..1280i32 {
                    let off = row + x as usize * 4;
                    if inc_buf[off..off + 4] != prev_snapshot[off..off + 4] {
                        let pt = PhysicalPoint::new(x, y);
                        assert!(
                            out.dirty_rects.iter().any(|r| r.contains(pt)),
                            "changed pixel ({x}, {y}) missing from dirty_rects at step: {step}"
                        );
                    }
                }
            }
        };

        // 1. 首帧 + 悬停在吸附区域间切换 + 触发快捷键卡避让
        assert_step("initial", &session, &mut inc_buf, &mut ref_buf, &mut state);
        session.on_mouse_move(PhysicalPoint::new(620, 310));
        assert_step(
            "hover-same-snap",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );
        session.on_mouse_move(PhysicalPoint::new(200, 200));
        assert_step(
            "hover-other-snap",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );
        session.on_mouse_move(PhysicalPoint::new(80, 740));
        assert_step(
            "guide-dodge-up",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );
        session.toggle_snap_mode();
        assert_step(
            "toggle-snap-mode",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );

        // 2. 拖拽创建选区（扩张 & 收缩）
        session.on_left_down(PhysicalPoint::new(300, 200));
        assert_step(
            "drag-down",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );
        for &(x, y) in &[(420, 310), (760, 520), (650, 440), (920, 580)] {
            session.on_mouse_move(PhysicalPoint::new(x, y));
            assert_step(
                "drag-create",
                &session,
                &mut inc_buf,
                &mut ref_buf,
                &mut state,
            );
        }
        session.on_left_up(PhysicalPoint::new(920, 580));
        assert_step(
            "drag-up-toolbar",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );

        // 3. 选区后悬停空白与工具栏按钮（触发气泡出现、切换、消失）
        session.on_mouse_move(PhysicalPoint::new(500, 350));
        assert_step(
            "idle-inside-sel",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );
        let toolbar = session.toolbar_layout().expect("toolbar should exist");
        for btn in [toolbar.buttons[0], toolbar.buttons[11], toolbar.buttons[14]] {
            session.on_mouse_move(PhysicalPoint::new(
                btn.rect.x + btn.rect.width as i32 / 2,
                btn.rect.y + btn.rect.height as i32 / 2,
            ));
            assert_step(
                "toolbar-hover",
                &session,
                &mut inc_buf,
                &mut ref_buf,
                &mut state,
            );
        }
        session.on_mouse_move(PhysicalPoint::new(100, 100));
        assert_step(
            "toolbar-leave",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );

        // 4. 移动选区与缩放选区
        session.on_left_down(PhysicalPoint::new(500, 350));
        session.on_mouse_move(PhysicalPoint::new(540, 380));
        assert_step(
            "move-selection",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );
        session.on_left_up(PhysicalPoint::new(540, 380));
        assert_step(
            "move-selection-up",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );

        // 5. 激活形状工具（二级样式条 + 滑块弹层 + 活动图形控点 + 标注层）
        let _ = session.trigger_toolbar(ToolbarAction::Tool(ToolKind::Shape));
        assert_step(
            "activate-shape",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );
        session.on_left_down(PhysicalPoint::new(400, 280));
        session.on_mouse_move(PhysicalPoint::new(620, 420));
        assert_step(
            "draw-shape-draft",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );
        session.on_left_up(PhysicalPoint::new(620, 420));
        assert_step(
            "draw-shape-commit",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );

        let style_bar = session.style_bar_layout().expect("style bar should exist");
        let corner_btn = style_bar
            .items
            .iter()
            .find(|it| it.widget == StyleWidget::CornerRadiusBtn)
            .unwrap();
        session.on_mouse_move(PhysicalPoint::new(
            corner_btn.rect.x + corner_btn.rect.width as i32 / 2,
            corner_btn.rect.y + corner_btn.rect.height as i32 / 2,
        ));
        assert_step(
            "style-slider-popover",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );

        // 6. 像素标尺开关 + 取消选区
        session.toggle_ruler();
        assert_step(
            "ruler-on-with-sel",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );
        let _ = session.on_right_click();
        assert_step(
            "cancel-to-hover-with-ruler",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );
        session.on_mouse_move(PhysicalPoint::new(450, 260));
        assert_step(
            "ruler-crosshair-move",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );
        session.toggle_ruler();
        assert_step(
            "ruler-off",
            &session,
            &mut inc_buf,
            &mut ref_buf,
            &mut state,
        );
    }

    #[test]
    fn rounded_rect_primitives_match_naive_sdf() {
        let w = 160usize;
        let h = 100usize;
        let rect = PhysicalRect::new(12, 10, 130, 72);
        let c = Rgba::new(0x25, 0x89, 0xFF, 0xD0);

        for radius in [0.5f32, 4.0, 10.5, 24.0] {
            let mut fast_buf = vec![0x40u8; w * h * 4];
            let mut ref_buf = vec![0x40u8; w * h * 4];
            Surface::new(w, h, &mut fast_buf).fill_rounded_rect(rect, radius, c);

            let mut ref_surf = Surface::new(w, h, &mut ref_buf);
            let cx = rect.x as f32 + rect.width as f32 * 0.5;
            let cy = rect.y as f32 + rect.height as f32 * 0.5;
            let hx = rect.width as f32 * 0.5 - radius;
            let hy = rect.height as f32 * 0.5 - radius;
            for py in rect.y..rect.bottom() {
                let dy = (py as f32 + 0.5 - cy).abs() - hy;
                for px in rect.x..rect.right() {
                    let dx = (px as f32 + 0.5 - cx).abs() - hx;
                    let cov = (0.5 - sd_rounded_box(dx, dy, radius)).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        ref_surf.blend_pixel(px, py, c, cov);
                    }
                }
            }
            assert_eq!(
                fast_buf, ref_buf,
                "fill_rounded_rect mismatch for r={radius}"
            );

            let mut fast_stroke = vec![0x40u8; w * h * 4];
            let mut ref_stroke = vec![0x40u8; w * h * 4];
            let thickness = 1.6;
            Surface::new(w, h, &mut fast_stroke).stroke_rounded_rect(rect, radius, thickness, c);

            let mut ref_s = Surface::new(w, h, &mut ref_stroke);
            for py in (rect.y - 1)..(rect.bottom() + 1) {
                let dy = (py as f32 + 0.5 - cy).abs() - hy;
                for px in (rect.x - 1)..(rect.right() + 1) {
                    let dx = (px as f32 + 0.5 - cx).abs() - hx;
                    let dist = sd_rounded_box(dx, dy, radius);
                    let outer = (0.5 - dist).clamp(0.0, 1.0);
                    let inner = (0.5 - (dist + thickness)).clamp(0.0, 1.0);
                    let cov = (outer - inner).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        ref_s.blend_pixel(px, py, c, cov);
                    }
                }
            }
            assert_eq!(
                fast_stroke, ref_stroke,
                "stroke_rounded_rect mismatch for r={radius}"
            );
        }
    }

    #[test]
    fn shortcut_guide_defaults_bottom_left_and_dodges_upward() {
        let pw = 320;
        let ph = 340;
        // 鼠标在屏幕中央时默认位于左下角
        let default_rc =
            compute_shortcut_guide_rect(1920, 1080, PhysicalPoint::new(960, 540), &[], pw, ph, 1.0)
                .unwrap();
        assert_eq!(default_rc.x, 18);
        assert_eq!(default_rc.y, 1080 - 18 - ph);

        // 鼠标靠近/进入左下角区域时自动移至左上角
        let dodged_up =
            compute_shortcut_guide_rect(1920, 1080, PhysicalPoint::new(120, 900), &[], pw, ph, 1.0)
                .unwrap();
        assert_eq!(dodged_up.x, 18);
        assert_eq!(dodged_up.y, 18);

        // 左侧上下均被选区占据时自动避让至右下角
        let left_half = PhysicalRect::new(0, 0, 500, 1080);
        let dodged_right = compute_shortcut_guide_rect(
            1920,
            1080,
            PhysicalPoint::new(400, 400),
            &[left_half],
            pw,
            ph,
            1.0,
        )
        .unwrap();
        assert_eq!(dodged_right.x, 1920 - 18 - pw);
        assert_eq!(dodged_right.y, 1080 - 18 - ph);
    }
}
