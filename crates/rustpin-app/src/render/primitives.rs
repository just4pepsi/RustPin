//! 工具栏与二级样式栏共用的轻量矢量绘制原语。
//!
//! 集中封装下拉箭头、滑轨、线型/箭头预览、虚线矩形框以及 6 点拖拽抓手等复用小图元。

use rustpin_core::{PhysicalRect, Rgba};

use crate::canvas::{ArrowStyle, LineStyle};
use crate::icons::draw_chevron_icon;
use crate::theme::{ACCENT, WHITE};

use super::surface::Surface;
pub(super) fn draw_chevron(surface: &mut Surface<'_>, cx: f32, cy: f32, scale: f32, up: bool) {
    draw_chevron_icon(
        surface,
        cx,
        cy,
        scale,
        up,
        crate::theme::palette().text_hint,
    );
}

pub(super) fn draw_slider_track(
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
    surface.fill_rounded_rect(bg, track_h as f32 * 0.5, crate::theme::palette().hover);

    let frac = (value.clamp(min, max) - min) as f32 / (max - min).max(1) as f32;
    let fill_w = ((tw as f32 * frac).round() as i32).max(track_h);
    let fill = PhysicalRect::new(rect.x, ty, fill_w as u32, track_h as u32);
    surface.fill_rounded_rect(fill, track_h as f32 * 0.5, ACCENT);

    let knob_r = (track_h as f32 * 0.5 - 1.5 * scale).max(3.5);
    let knob_cx = rect.x as f32 + fill_w as f32 - track_h as f32 * 0.5;
    let knob_cy = ty as f32 + track_h as f32 * 0.5;
    surface.fill_circle(knob_cx, knob_cy, knob_r, WHITE);
}

pub(super) fn draw_line_style_preview(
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

fn fill_triangle_aa(
    surface: &mut Surface<'_>,
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
    round: f32,
    color: Rgba,
) {
    #[inline]
    fn sd_edge(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> (f32, f32) {
        let ex = bx - ax;
        let ey = by - ay;
        let vx = px - ax;
        let vy = py - ay;
        let t = ((vx * ex + vy * ey) / (ex * ex + ey * ey).max(1e-8)).clamp(0.0, 1.0);
        let dx = vx - ex * t;
        let dy = vy - ey * t;
        (dx * dx + dy * dy, ex * vy - ey * vx)
    }

    let orient = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
    let sign = if orient >= 0.0 { 1.0 } else { -1.0 };
    let pad = round + 1.5;
    let x0 = (a.0.min(b.0).min(c.0) - pad).floor().max(0.0) as i32;
    let y0 = (a.1.min(b.1).min(c.1) - pad).floor().max(0.0) as i32;
    let x1 = (a.0.max(b.0).max(c.0) + pad)
        .ceil()
        .min(surface.width() as f32) as i32;
    let y1 = (a.1.max(b.1).max(c.1) + pad)
        .ceil()
        .min(surface.height() as f32) as i32;
    for py in y0..y1 {
        let fy = py as f32 + 0.5;
        for px in x0..x1 {
            let fx = px as f32 + 0.5;
            let (d0, s0) = sd_edge(fx, fy, a.0, a.1, b.0, b.1);
            let (d1, s1) = sd_edge(fx, fy, b.0, b.1, c.0, c.1);
            let (d2, s2) = sd_edge(fx, fy, c.0, c.1, a.0, a.1);
            let min_d2 = d0.min(d1).min(d2);
            let inside = s0 * sign >= 0.0 && s1 * sign >= 0.0 && s2 * sign >= 0.0;
            let d = if inside {
                -min_d2.sqrt()
            } else {
                min_d2.sqrt()
            } - round;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                surface.blend_pixel(px, py, color, cov);
            }
        }
    }
}

pub(super) fn draw_arrow_style_preview(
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

pub(super) fn draw_dashed_rect_outline(
    surface: &mut Surface<'_>,
    rect: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
    color: Rgba,
) {
    let lx = rect.x - mb.x;
    let ly = rect.y - mb.y;
    let lw = rect.width as i32;
    let lh = rect.height as i32;
    if lw < 2 || lh < 2 {
        return;
    }
    let thick = (1.4 * scale).round().max(1.0) as i32;
    let dash = (6.0 * scale).round().max(4.0) as i32;
    let gap = (4.0 * scale).round().max(3.0) as i32;
    let step = dash + gap;

    let mut x = 0;
    while x < lw {
        let len = dash.min(lw - x);
        surface.fill_rect(lx + x, ly, len, thick, color);
        surface.fill_rect(lx + x, ly + lh - thick, len, thick, color);
        x += step;
    }
    let mut y = 0;
    while y < lh {
        let len = dash.min(lh - y);
        surface.fill_rect(lx, ly + y, thick, len, color);
        surface.fill_rect(lx + lw - thick, ly + y, thick, len, color);
        y += step;
    }
}

pub(super) fn draw_toolbar_grip(surface: &mut Surface<'_>, cx: f32, cy: f32, scale: f32) {
    for col in [-1.0f32, 1.0] {
        for row in [-1.0f32, 0.0, 1.0] {
            surface.fill_circle(
                cx + col * 2.2 * scale,
                cy + row * 4.2 * scale,
                1.1 * scale,
                crate::theme::palette().grip,
            );
        }
    }
}
