use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalPoint, PhysicalRect, Rgba};

use crate::canvas::ToolKind;
use crate::session::{CaptureSession, ResizeHandle, ToolbarAction};
use crate::text::{TextAlign, TextRun, TextStyle};

const ACCENT: Rgba = Rgba::new(0x25, 0x89, 0xFF, 0xFF);
const ACCENT_SOFT: Rgba = Rgba::new(0x25, 0x89, 0xFF, 0x66);
const CONTRAST_OUTLINE: Rgba = Rgba::new(0x00, 0x00, 0x00, 0x8C);
const WHITE: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0xFF);
const GLASS_BG: Rgba = Rgba::new(0x18, 0x1A, 0x20, 0xE8);
const GLASS_BORDER: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0x26);
const GLASS_DIVIDER: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0x16);
const TOOLBAR_BG: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0xFA);
const TOOLBAR_BORDER: Rgba = Rgba::new(0xE2, 0xE6, 0xED, 0xFF);
const TOOLBAR_HOVER: Rgba = Rgba::new(0xEE, 0xF1, 0xF6, 0xFF);
const TOOLBAR_ACTIVE: Rgba = Rgba::new(0xE6, 0xF0, 0xFF, 0xFF);
const TOOLBAR_GRIP: Rgba = Rgba::new(0xC2, 0xC8, 0xD4, 0xFF);
const TOOLBAR_ICON: Rgba = Rgba::new(0x1F, 0x23, 0x29, 0xFF);
const TOOLBAR_ICON_DISABLED: Rgba = Rgba::new(0xC5, 0xCB, 0xD6, 0xFF);
const TEXT_PRIMARY: Rgba = Rgba::new(0xF5, 0xF7, 0xFA, 0xFF);
const TEXT_SECONDARY: Rgba = Rgba::new(0x9A, 0xA3, 0xB2, 0xFF);
const TEXT_HINT: Rgba = Rgba::new(0x78, 0x82, 0x94, 0xFF);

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

struct Surface<'a> {
    width: usize,
    height: usize,
    bgra: &'a mut [u8],
}

impl<'a> Surface<'a> {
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

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Rgba) {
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
    fn fill_rounded_rect(&mut self, r: PhysicalRect, radius: f32, c: Rgba) {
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

    fn stroke_rounded_rect(&mut self, r: PhysicalRect, radius: f32, thickness: f32, c: Rgba) {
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
    fn draw_soft_shadow(&mut self, r: PhysicalRect, radius: f32, offset_y: i32) {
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

    fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, c: Rgba) {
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

    fn stroke_circle(&mut self, cx: f32, cy: f32, radius: f32, thickness: f32, c: Rgba) {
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

    fn draw_line_aa(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Rgba) {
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
    let radius = 10.0 * scale;
    let btn_radius = 6.0 * scale;

    surface.draw_soft_shadow(bar_local, radius, (3.0 * scale).round() as i32);
    surface.fill_rounded_rect(bar_local, radius, TOOLBAR_BG);
    surface.stroke_rounded_rect(bar_local, radius, 1.0, TOOLBAR_BORDER);

    // 左侧 6 点抓手装饰。
    let grip_cx = bar_local.x as f32 + 12.0 * scale;
    let grip_cy = bar_local.y as f32 + bar_local.height as f32 * 0.5;
    for col in [-1.0f32, 1.0] {
        for row in [-1.0f32, 0.0, 1.0] {
            surface.fill_circle(
                grip_cx + col * 2.2 * scale,
                grip_cy + row * 4.2 * scale,
                1.1 * scale,
                TOOLBAR_GRIP,
            );
        }
    }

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
        draw_toolbar_icon(surface, btn.action, cx, cy, scale, icon_color);
    }

    if let Some((action, btn_local)) = hovered_btn {
        let tip = action.tooltip();
        let tip_w = ((tip.chars().count() as f32 * 8.5 + 18.0) * scale).round() as i32;
        let tip_h = (24.0 * scale).round() as i32;
        let tip_x = (btn_local.x + btn_local.width as i32 / 2 - tip_w / 2)
            .clamp(8, (mb.width as i32 - tip_w - 8).max(8));
        let tip_y = if bar_local.bottom() + 6 + tip_h < mb.height as i32 {
            bar_local.bottom() + 6
        } else {
            (bar_local.y - 6 - tip_h).max(4)
        };
        let tip_rect = PhysicalRect::new(tip_x, tip_y, tip_w as u32, tip_h as u32);
        surface.fill_rounded_rect(tip_rect, 5.0 * scale, GLASS_BG);
        texts.push(TextRun {
            x: tip_x,
            y: tip_y,
            width: tip_w,
            height: tip_h,
            text: tip.into(),
            style: TextStyle::UiCaption,
            align: TextAlign::Center,
            color: TEXT_PRIMARY,
        });
    }
}

fn draw_toolbar_icon(
    surface: &mut Surface<'_>,
    action: ToolbarAction,
    cx: f32,
    cy: f32,
    s: f32,
    c: Rgba,
) {
    let w = (1.7 * s).max(1.4);
    match action {
        ToolbarAction::Tool(ToolKind::Rect) => {
            let r = PhysicalRect::new(
                (cx - 6.2 * s).round() as i32,
                (cy - 5.2 * s).round() as i32,
                (12.4 * s).round() as u32,
                (10.4 * s).round() as u32,
            );
            surface.stroke_rounded_rect(r, 1.5 * s, w, c);
        }
        ToolbarAction::Tool(ToolKind::Ellipse) => {
            surface.stroke_circle(cx, cy, 6.0 * s, w, c);
        }
        ToolbarAction::Tool(ToolKind::Pen) => {
            surface.draw_line_aa(cx - 5.2 * s, cy + 5.2 * s, cx + 4.5 * s, cy - 4.5 * s, w, c);
            surface.draw_line_aa(cx + 2.2 * s, cy - 6.0 * s, cx + 6.0 * s, cy - 2.2 * s, w, c);
            surface.draw_line_aa(cx - 6.0 * s, cy + 6.0 * s, cx - 2.5 * s, cy + 5.2 * s, w, c);
            surface.draw_line_aa(cx - 6.0 * s, cy + 6.0 * s, cx - 5.2 * s, cy + 2.5 * s, w, c);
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
            surface.draw_line_aa(cx - 5.5 * s, cy - 1.5 * s, cx + 2.5 * s, cy - 1.5 * s, w, c);
            surface.draw_line_aa(cx - 5.5 * s, cy - 1.5 * s, cx - 2.0 * s, cy - 5.0 * s, w, c);
            surface.draw_line_aa(cx - 5.5 * s, cy - 1.5 * s, cx - 2.0 * s, cy + 2.0 * s, w, c);
            surface.draw_line_aa(cx + 2.5 * s, cy - 1.5 * s, cx + 5.0 * s, cy + 1.0 * s, w, c);
            surface.draw_line_aa(cx + 5.0 * s, cy + 1.0 * s, cx + 5.0 * s, cy + 4.5 * s, w, c);
            surface.draw_line_aa(cx + 5.0 * s, cy + 4.5 * s, cx - 1.0 * s, cy + 4.5 * s, w, c);
        }
        ToolbarAction::Pin => {
            surface.draw_line_aa(cx - 1.5 * s, cy - 6.0 * s, cx + 6.0 * s, cy + 1.5 * s, w, c);
            surface.draw_line_aa(cx - 4.5 * s, cy + 0.5 * s, cx + 1.5 * s, cy + 6.5 * s, w, c);
            surface.draw_line_aa(cx - 0.5 * s, cy - 4.5 * s, cx - 3.5 * s, cy + 1.0 * s, w, c);
            surface.draw_line_aa(cx + 4.5 * s, cy + 0.5 * s, cx + 0.5 * s, cy + 5.0 * s, w, c);
            surface.draw_line_aa(cx - 1.8 * s, cy + 3.2 * s, cx - 6.0 * s, cy + 6.5 * s, w, c);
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
