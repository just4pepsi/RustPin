use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalPoint, PhysicalRect, Rgba};

use crate::canvas::{ArrowStyle, LineStyle, ShapeKind, StrokeMode, ToolKind, COLOR_PALETTE};
use crate::floating_ui::{draw_tooltip_card, measure_tooltip};
use crate::session::{
    CaptureSession, PopupLayout, ResizeHandle, SliderTarget, StylePopover, StyleWidget,
    ToolbarAction,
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
    fn blend_pixel(&mut self, x: i32, y: i32, c: Rgba, alpha_scale: f32) {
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

    /// 仅在四个圆角带计算 SDF，中间矩形区域直接走整行填充，兼顾抗锯齿与高帧率。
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

        for band in [r.y..r.y + corner, r.bottom() - corner..r.bottom()] {
            let y0 = band.start.max(0);
            let y1 = band.end.min(self.height as i32);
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

        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - hy;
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
        draw_toolbar(&mut surface, session, mb, scale, &mut texts);
        draw_style_bar(&mut surface, session, mb, scale, &mut texts);
    } else if let Some(snap) = session.hovered_snap {
        draw_region_frame(&mut surface, snap, mb, scale, false, &mut texts);
    }

    if session.show_magnifier() && mb.contains(session.cursor) {
        draw_magnifier(&mut surface, session, mb, scale, &mut texts);
    }

    texts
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
    let w = (1.7 * scale).max(1.4);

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
                let r = PhysicalRect::new(
                    (cx - 6.5 * scale).round() as i32,
                    (cy - 6.5 * scale).round() as i32,
                    (13.0 * scale).round() as u32,
                    (13.0 * scale).round() as u32,
                );
                surface.stroke_rounded_rect(r, 1.8 * scale, w, c);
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
                surface.stroke_circle(cx, cy, 6.6 * scale, w, c);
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
                    surface.draw_line_aa(
                        mcx - 3.5 * scale,
                        mcy,
                        mcx - 0.8 * scale,
                        mcy + 2.8 * scale,
                        w,
                        WHITE,
                    );
                    surface.draw_line_aa(
                        mcx - 0.8 * scale,
                        mcy + 2.8 * scale,
                        mcx + 3.8 * scale,
                        mcy - 2.6 * scale,
                        w,
                        WHITE,
                    );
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
                let icx = local.x as f32 + 11.0 * scale;
                let half_w = 6.8 * scale;
                surface.draw_line_aa(
                    icx - half_w,
                    cy - 5.0 * scale,
                    icx + half_w,
                    cy - 5.0 * scale,
                    (1.4 * scale).max(1.2),
                    TOOLBAR_ICON,
                );
                surface.draw_line_aa(
                    icx - half_w,
                    cy,
                    icx + half_w,
                    cy,
                    (2.3 * scale).max(2.0),
                    TOOLBAR_ICON,
                );
                surface.draw_line_aa(
                    icx - half_w,
                    cy + 5.4 * scale,
                    icx + half_w,
                    cy + 5.4 * scale,
                    (3.4 * scale).max(2.8),
                    TOOLBAR_ICON,
                );
                let vx = local.x + (23.0 * scale).round() as i32;
                let vw = (local.width as i32 - (23.0 * scale).round() as i32).max(26);
                let vrc = PhysicalRect::new(vx, local.y, vw as u32, local.height);
                let active = session.style_popover == StylePopover::Slider(SliderTarget::MainSize);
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
                let icx = local.x as f32 + 11.0 * scale;
                let r = 5.5 * scale;
                surface.draw_line_aa(icx - r, cy + r, icx - r, cy - 1.0 * scale, w, TOOLBAR_ICON);
                surface.draw_line_aa(icx - r, cy + r, icx + r, cy + r, w, TOOLBAR_ICON);
                surface.draw_line_aa(icx + r, cy + r, icx + r, cy - 1.0 * scale, w, TOOLBAR_ICON);
                surface.draw_line_aa(
                    icx - r + 2.0 * scale,
                    cy - r,
                    icx + r - 2.0 * scale,
                    cy - r,
                    w,
                    TOOLBAR_ICON,
                );
                let vx = local.x + (23.0 * scale).round() as i32;
                let vw = (local.width as i32 - (23.0 * scale).round() as i32).max(26);
                let vrc = PhysicalRect::new(vx, local.y, vw as u32, local.height);
                let active =
                    session.style_popover == StylePopover::Slider(SliderTarget::CornerRadius);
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
                if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_ACTIVE);
                }
                texts.push(TextRun {
                    x: local.x,
                    y: local.y,
                    width: local.width as i32,
                    height: local.height as i32,
                    text: "B".into(),
                    style: TextStyle::UiSemibold,
                    align: TextAlign::Center,
                    color: if active { ACCENT } else { TOOLBAR_ICON },
                });
            }
            StyleWidget::TextItalic => {
                let active = session.canvas.text_italic;
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_ACTIVE);
                    ACCENT
                } else {
                    TOOLBAR_ICON
                };
                surface.draw_line_aa(
                    cx - 2.5 * scale,
                    cy - 5.5 * scale,
                    cx + 3.5 * scale,
                    cy - 5.5 * scale,
                    w,
                    c,
                );
                surface.draw_line_aa(
                    cx - 3.5 * scale,
                    cy + 5.5 * scale,
                    cx + 2.5 * scale,
                    cy + 5.5 * scale,
                    w,
                    c,
                );
                surface.draw_line_aa(
                    cx + 1.0 * scale,
                    cy - 5.5 * scale,
                    cx - 1.0 * scale,
                    cy + 5.5 * scale,
                    w,
                    c,
                );
            }
            StyleWidget::TextOutline => {
                let active = session.canvas.text_outline;
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, TOOLBAR_ACTIVE);
                    ACCENT
                } else {
                    TOOLBAR_ICON
                };
                surface.draw_line_aa(
                    cx - 5.5 * scale,
                    cy - 5.5 * scale,
                    cx + 5.5 * scale,
                    cy - 5.5 * scale,
                    w * 1.2,
                    c,
                );
                surface.draw_line_aa(cx, cy - 5.5 * scale, cx, cy + 5.8 * scale, w * 1.2, c);
                surface.draw_line_aa(
                    cx - 2.6 * scale,
                    cy + 5.8 * scale,
                    cx + 2.6 * scale,
                    cy + 5.8 * scale,
                    w,
                    c,
                );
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
                let icx = local.x as f32 + 11.0 * scale;
                let half_w = 6.8 * scale;
                surface.draw_line_aa(
                    icx - half_w,
                    cy - 5.0 * scale,
                    icx + half_w,
                    cy - 5.0 * scale,
                    (1.4 * scale).max(1.2),
                    TOOLBAR_ICON,
                );
                surface.draw_line_aa(
                    icx - half_w,
                    cy,
                    icx + half_w,
                    cy,
                    (2.3 * scale).max(2.0),
                    TOOLBAR_ICON,
                );
                surface.draw_line_aa(
                    icx - half_w,
                    cy + 5.4 * scale,
                    icx + half_w,
                    cy + 5.4 * scale,
                    (3.4 * scale).max(2.8),
                    TOOLBAR_ICON,
                );
                let vx = local.x + (23.0 * scale).round() as i32;
                let vw = (local.width as i32 - (23.0 * scale).round() as i32).max(26);
                let vrc = PhysicalRect::new(vx, local.y, vw as u32, local.height);
                let active = session.style_popover == StylePopover::Slider(SliderTarget::MainSize);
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
                    TOOLBAR_ICON
                };
                let r = PhysicalRect::new(
                    (cx - 6.5 * scale).round() as i32,
                    (cy - 6.0 * scale).round() as i32,
                    (13.0 * scale).round() as u32,
                    (12.0 * scale).round() as u32,
                );
                surface.stroke_rounded_rect(r, 1.5 * scale, w, c);
                surface.draw_line_aa(
                    cx - 4.0 * scale,
                    cy + 3.5 * scale,
                    cx + 4.0 * scale,
                    cy - 3.5 * scale,
                    w * 0.85,
                    c,
                );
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
                    TOOLBAR_ICON
                };
                surface.draw_line_aa(
                    cx - 6.0 * scale,
                    cy + 4.0 * scale,
                    cx - 2.0 * scale,
                    cy - 4.5 * scale,
                    w,
                    c,
                );
                surface.draw_line_aa(
                    cx - 2.0 * scale,
                    cy - 4.5 * scale,
                    cx + 2.0 * scale,
                    cy + 4.0 * scale,
                    w,
                    c,
                );
                surface.draw_line_aa(
                    cx + 2.0 * scale,
                    cy + 4.0 * scale,
                    cx + 6.0 * scale,
                    cy - 3.5 * scale,
                    w,
                    c,
                );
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
    let dir = if up { -1.0 } else { 1.0 };
    let w = (1.5 * scale).max(1.3);
    surface.draw_line_aa(
        cx - 3.0 * scale,
        cy - 1.4 * scale * dir,
        cx,
        cy + 1.6 * scale * dir,
        w,
        TEXT_HINT,
    );
    surface.draw_line_aa(
        cx,
        cy + 1.6 * scale * dir,
        cx + 3.0 * scale,
        cy - 1.4 * scale * dir,
        w,
        TEXT_HINT,
    );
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
    let head = 5.0 * (w / 1.6);
    let wing = 3.2 * (w / 1.6);
    match style {
        ArrowStyle::Tapered => {
            let mid = (x0 + x1) * 0.5;
            surface.draw_line_aa(x0, y, mid, y, w * 0.6, c);
            surface.draw_line_aa(mid, y, x1 - 2.0, y, w * 1.3, c);
            surface.draw_line_aa(x1, y, x1 - head, y - wing, w, c);
            surface.draw_line_aa(x1, y, x1 - head, y + wing, w, c);
            surface.draw_line_aa(x1 - head, y - wing, x1 - head, y + wing, w, c);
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
            surface.draw_line_aa(x0, y, x1, y, w, c);
            surface.draw_line_aa(x1, y, x1 - head, y - wing, w * 1.15, c);
            surface.draw_line_aa(x1, y, x1 - head, y + wing, w * 1.15, c);
            surface.draw_line_aa(x1 - head, y - wing, x1 - head, y + wing, w * 1.15, c);
        }
        ArrowStyle::FilledDouble => {
            surface.draw_line_aa(x0, y, x1, y, w, c);
            surface.draw_line_aa(x1, y, x1 - head, y - wing, w * 1.15, c);
            surface.draw_line_aa(x1, y, x1 - head, y + wing, w * 1.15, c);
            surface.draw_line_aa(x1 - head, y - wing, x1 - head, y + wing, w * 1.15, c);
            surface.draw_line_aa(x0, y, x0 + head, y - wing, w * 1.15, c);
            surface.draw_line_aa(x0, y, x0 + head, y + wing, w * 1.15, c);
            surface.draw_line_aa(x0 + head, y - wing, x0 + head, y + wing, w * 1.15, c);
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
            rect,
            label_rect,
            track_rect,
            value_rect,
            hint_rect,
            title,
            min,
            max,
            value,
            ..
        } => {
            let local_pop =
                PhysicalRect::new(rect.x - mb.x, rect.y - mb.y, rect.width, rect.height);
            surface.draw_soft_shadow(local_pop, radius, (3.0 * scale).round() as i32);
            surface.fill_rounded_rect(local_pop, radius, TOOLBAR_BG);
            surface.stroke_rounded_rect(local_pop, radius, 1.0, TOOLBAR_BORDER);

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

            texts.push(TextRun {
                x: value_rect.x - mb.x,
                y: value_rect.y - mb.y,
                width: value_rect.width as i32,
                height: value_rect.height as i32,
                text: format!("{value}"),
                style: TextStyle::UiValue,
                align: TextAlign::Center,
                color: TOOLBAR_ICON,
            });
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

pub(crate) fn draw_toolbar_icon(
    surface: &mut Surface<'_>,
    action: ToolbarAction,
    cx: f32,
    cy: f32,
    s: f32,
    c: Rgba,
) {
    let w = (1.7 * s).max(1.4);
    match action {
        ToolbarAction::Tool(ToolKind::Shape) => {
            let r = PhysicalRect::new(
                (cx - 6.0 * s).round() as i32,
                (cy - 6.0 * s).round() as i32,
                (12.0 * s).round() as u32,
                (12.0 * s).round() as u32,
            );
            surface.stroke_rounded_rect(r, 1.8 * s, w, c);
        }
        ToolbarAction::Tool(ToolKind::Text) => {
            surface.draw_line_aa(cx - 5.2 * s, cy - 5.6 * s, cx + 5.2 * s, cy - 5.6 * s, w, c);
            surface.draw_line_aa(cx, cy - 5.6 * s, cx, cy + 5.8 * s, w, c);
            surface.draw_line_aa(cx - 2.2 * s, cy + 5.8 * s, cx + 2.2 * s, cy + 5.8 * s, w, c);
        }
        ToolbarAction::Tool(ToolKind::Pen) => {
            // 45° 空心铅笔轮廓：双平行笔身、右上笔帽分隔线与左下三角笔尖。
            let tip = (cx - 6.0 * s, cy + 6.0 * s);
            let p_ul = (cx - 4.4 * s, cy + 1.4 * s);
            let p_lr = (cx - 1.4 * s, cy + 4.4 * s);
            let t_ul = (cx + 2.4 * s, cy - 5.4 * s);
            let t_lr = (cx + 5.4 * s, cy - 2.4 * s);
            let c_ul = (cx + 0.6 * s, cy - 3.6 * s);
            let c_lr = (cx + 3.6 * s, cy - 0.6 * s);

            surface.draw_line_aa(p_ul.0, p_ul.1, t_ul.0, t_ul.1, w, c);
            surface.draw_line_aa(p_lr.0, p_lr.1, t_lr.0, t_lr.1, w, c);
            surface.draw_line_aa(t_ul.0, t_ul.1, t_lr.0, t_lr.1, w, c);
            surface.draw_line_aa(c_ul.0, c_ul.1, c_lr.0, c_lr.1, w, c);
            surface.draw_line_aa(p_ul.0, p_ul.1, tip.0, tip.1, w, c);
            surface.draw_line_aa(p_lr.0, p_lr.1, tip.0, tip.1, w, c);
        }
        ToolbarAction::Tool(ToolKind::Arrow) => {
            surface.draw_line_aa(cx - 5.5 * s, cy + 5.5 * s, cx + 5.5 * s, cy - 5.5 * s, w, c);
            surface.draw_line_aa(cx + 0.5 * s, cy - 5.5 * s, cx + 5.5 * s, cy - 5.5 * s, w, c);
            surface.draw_line_aa(cx + 5.5 * s, cy - 0.5 * s, cx + 5.5 * s, cy - 5.5 * s, w, c);
        }
        ToolbarAction::Tool(ToolKind::Step) => {
            surface.stroke_circle(cx, cy, 6.2 * s, w, c);
            surface.draw_line_aa(cx, cy - 3.2 * s, cx, cy + 3.2 * s, w, c);
            surface.draw_line_aa(cx - 1.6 * s, cy - 1.8 * s, cx, cy - 3.2 * s, w, c);
        }
        ToolbarAction::Tool(ToolKind::Mosaic) => {
            let cell = (4.0 * s).round().max(3.0) as i32;
            let x0 = (cx - 6.0 * s).round() as i32;
            let y0 = (cy - 6.0 * s).round() as i32;
            for row in 0..3 {
                for col in 0..3 {
                    if (row + col) % 2 == 0 {
                        surface.fill_rect(x0 + col * cell, y0 + row * cell, cell, cell, c);
                    }
                }
            }
        }
        ToolbarAction::Tool(ToolKind::Eraser) => {
            surface.draw_line_aa(cx - 5.0 * s, cy + 2.0 * s, cx + 1.0 * s, cy - 5.0 * s, w, c);
            surface.draw_line_aa(cx + 1.0 * s, cy - 5.0 * s, cx + 5.5 * s, cy - 0.5 * s, w, c);
            surface.draw_line_aa(cx + 5.5 * s, cy - 0.5 * s, cx - 0.5 * s, cy + 5.5 * s, w, c);
            surface.draw_line_aa(cx - 5.0 * s, cy + 2.0 * s, cx - 0.5 * s, cy + 5.5 * s, w, c);
            surface.draw_line_aa(cx - 5.5 * s, cy + 5.8 * s, cx + 5.5 * s, cy + 5.8 * s, w, c);
        }
        ToolbarAction::Undo => {
            // 平滑圆弧回旋撤销图标：左侧水平引入 + 右侧 180° 抗锯齿半圆弧 + 左上箭头。
            let tip_x = cx - 5.4 * s;
            let tip_y = cy - 2.0 * s;
            let arc_cx = cx + 1.4 * s;
            let arc_cy = cy + 1.6 * s;
            let arc_r = 3.6 * s;

            surface.draw_line_aa(tip_x, tip_y, arc_cx, tip_y, w, c);
            surface.draw_line_aa(tip_x, tip_y, tip_x + 3.0 * s, tip_y - 2.8 * s, w, c);
            surface.draw_line_aa(tip_x, tip_y, tip_x + 3.0 * s, tip_y + 2.8 * s, w, c);

            let steps = 12;
            let mut prev_x = arc_cx;
            let mut prev_y = arc_cy - arc_r;
            for i in 1..=steps {
                let angle =
                    -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * (i as f32 / steps as f32);
                let nx = arc_cx + angle.cos() * arc_r;
                let ny = arc_cy + angle.sin() * arc_r;
                surface.draw_line_aa(prev_x, prev_y, nx, ny, w, c);
                prev_x = nx;
                prev_y = ny;
            }
            surface.draw_line_aa(arc_cx, arc_cy + arc_r, cx - 3.6 * s, arc_cy + arc_r, w, c);
        }
        ToolbarAction::LongScreenshot => {
            // 纵向滚动长截图图标：上下延伸框 + 中间向下滚动箭头
            let bx = (cx - 6.0 * s).round() as i32;
            let by = (cy - 6.5 * s).round() as i32;
            let bw = (12.0 * s).round().max(8.0) as u32;
            let bh = (13.0 * s).round().max(8.0) as u32;
            surface.stroke_rounded_rect(PhysicalRect::new(bx, by, bw, bh), 2.0 * s, w, c);
            surface.draw_line_aa(cx, cy - 3.5 * s, cx, cy + 3.5 * s, w, c);
            surface.draw_line_aa(cx, cy + 3.5 * s, cx - 2.8 * s, cy + 0.8 * s, w, c);
            surface.draw_line_aa(cx, cy + 3.5 * s, cx + 2.8 * s, cy + 0.8 * s, w, c);
        }
        ToolbarAction::RecordScreen => {
            // 摄像机录屏图标：左侧圆角机身 + 右侧梯形镜头
            let bx = (cx - 7.0 * s).round() as i32;
            let by = (cy - 4.5 * s).round() as i32;
            let bw = (9.5 * s).round().max(7.0) as u32;
            let bh = (9.0 * s).round().max(6.0) as u32;
            surface.stroke_rounded_rect(PhysicalRect::new(bx, by, bw, bh), 1.8 * s, w, c);
            surface.draw_line_aa(cx + 2.5 * s, cy - 1.6 * s, cx + 6.8 * s, cy - 3.8 * s, w, c);
            surface.draw_line_aa(cx + 6.8 * s, cy - 3.8 * s, cx + 6.8 * s, cy + 3.8 * s, w, c);
            surface.draw_line_aa(cx + 6.8 * s, cy + 3.8 * s, cx + 2.5 * s, cy + 1.6 * s, w, c);
        }
        ToolbarAction::Translate => {
            // 左上「文」字几何轮廓
            surface.draw_line_aa(cx - 4.0 * s, cy - 6.5 * s, cx - 2.6 * s, cy - 4.8 * s, w, c);
            surface.draw_line_aa(cx - 7.0 * s, cy - 4.2 * s, cx + 0.5 * s, cy - 4.2 * s, w, c);
            surface.draw_line_aa(cx - 1.2 * s, cy - 4.2 * s, cx - 5.8 * s, cy + 1.8 * s, w, c);
            surface.draw_line_aa(cx - 5.2 * s, cy - 2.2 * s, cx - 0.8 * s, cy + 1.6 * s, w, c);
            // 右下「A」字几何轮廓
            surface.draw_line_aa(cx + 3.6 * s, cy - 1.2 * s, cx + 0.4 * s, cy + 6.4 * s, w, c);
            surface.draw_line_aa(cx + 3.6 * s, cy - 1.2 * s, cx + 6.8 * s, cy + 6.4 * s, w, c);
            surface.draw_line_aa(cx + 1.6 * s, cy + 3.8 * s, cx + 5.6 * s, cy + 3.8 * s, w, c);
        }
        ToolbarAction::Pin => {
            // 对称 45° 现代图钉矢量轮廓（平顶帽 + 收腰钉身 + 宽挡盘 + 细针尖）
            let ox = cx - 0.6 * s;
            let oy = cy + 0.6 * s;
            let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
            let pt = |u: f32, v: f32| -> (f32, f32) {
                (ox + (u + v) * inv_sqrt2 * s, oy + (-u + v) * inv_sqrt2 * s)
            };

            let (cap_l, cap_r) = (pt(5.6, -3.4), pt(5.6, 3.4));
            let (neck_l, neck_r) = (pt(5.6, -2.3), pt(5.6, 2.3));
            let (waist_l, waist_r) = (pt(1.2, -2.1), pt(1.2, 2.1));
            let (flange_l, flange_r) = (pt(-0.7, -4.6), pt(-0.7, 4.6));
            let (pin_base, pin_tip) = (pt(-0.7, 0.0), pt(-6.5, 0.0));

            surface.draw_line_aa(cap_l.0, cap_l.1, cap_r.0, cap_r.1, w, c);
            surface.draw_line_aa(neck_l.0, neck_l.1, waist_l.0, waist_l.1, w, c);
            surface.draw_line_aa(neck_r.0, neck_r.1, waist_r.0, waist_r.1, w, c);
            surface.draw_line_aa(waist_l.0, waist_l.1, flange_l.0, flange_l.1, w, c);
            surface.draw_line_aa(waist_r.0, waist_r.1, flange_r.0, flange_r.1, w, c);
            surface.draw_line_aa(flange_l.0, flange_l.1, flange_r.0, flange_r.1, w, c);
            surface.draw_line_aa(pin_base.0, pin_base.1, pin_tip.0, pin_tip.1, w, c);
        }
        ToolbarAction::Save => {
            surface.draw_line_aa(cx, cy - 6.5 * s, cx, cy + 2.5 * s, w, c);
            surface.draw_line_aa(cx - 3.8 * s, cy - 1.2 * s, cx, cy + 2.6 * s, w, c);
            surface.draw_line_aa(cx + 3.8 * s, cy - 1.2 * s, cx, cy + 2.6 * s, w, c);
            surface.draw_line_aa(cx - 6.2 * s, cy + 3.5 * s, cx - 6.2 * s, cy + 6.2 * s, w, c);
            surface.draw_line_aa(cx - 6.2 * s, cy + 6.2 * s, cx + 6.2 * s, cy + 6.2 * s, w, c);
            surface.draw_line_aa(cx + 6.2 * s, cy + 3.5 * s, cx + 6.2 * s, cy + 6.2 * s, w, c);
        }
        ToolbarAction::Cancel => {
            let r = 5.2 * s;
            surface.draw_line_aa(cx - r, cy - r, cx + r, cy + r, w, c);
            surface.draw_line_aa(cx + r, cy - r, cx - r, cy + r, w, c);
        }
        ToolbarAction::Copy => {
            let back = PhysicalRect::new(
                (cx - 6.2 * s).round() as i32,
                (cy - 6.2 * s).round() as i32,
                (9.2 * s).round() as u32,
                (9.2 * s).round() as u32,
            );
            let front = PhysicalRect::new(
                (cx - 2.6 * s).round() as i32,
                (cy - 2.6 * s).round() as i32,
                (9.2 * s).round() as u32,
                (9.2 * s).round() as u32,
            );
            surface.stroke_rounded_rect(back, 2.0 * s, w, c);
            surface.fill_rounded_rect(front, 2.0 * s, TOOLBAR_BG);
            surface.stroke_rounded_rect(front, 2.0 * s, w, c);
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

fn draw_magnifier(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    const GRID: i32 = 11;
    const HALF_GRID: i32 = GRID / 2;

    let pad = (10.0 * scale).round() as i32;
    let cell = (13.0 * scale).round() as i32;
    let loupe_size = GRID * cell;
    let panel_w = (loupe_size + pad * 2).max((196.0 * scale).round() as i32);
    let info_h = (76.0 * scale).round() as i32;
    let panel_h = pad + loupe_size + info_h;
    let radius = 10.0 * scale;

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

    let panel_rect = PhysicalRect::new(px, py, panel_w as u32, panel_h as u32);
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
