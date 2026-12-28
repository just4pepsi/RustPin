//! 工具栏与二级样式栏共用的轻量矢量绘制原语。
//!
//! 集中封装下拉箭头、滑轨、线型/箭头预览、虚线矩形框以及 6 点拖拽抓手等复用小图元。

use rustpin_core::{PhysicalRect, Rgba};

use crate::canvas::{ArrowStyle, LineStyle};
use crate::icons::draw_chevron_icon;
use crate::theme::WHITE;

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
    surface.fill_rounded_rect(fill, track_h as f32 * 0.5, crate::theme::accent());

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

/// 计算点 `(px, py)` 到简单闭合多边形的精确有符号距离（内部为负、外部为正）。
fn sd_polygon(px: f32, py: f32, verts: &[(f32, f32)]) -> f32 {
    let n = verts.len();
    let mut min_d2 = f32::INFINITY;
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (ax, ay) = verts[j];
        let (bx, by) = verts[i];
        let ex = bx - ax;
        let ey = by - ay;
        let vx = px - ax;
        let vy = py - ay;
        let t = ((vx * ex + vy * ey) / (ex * ex + ey * ey).max(1e-8)).clamp(0.0, 1.0);
        let dx = vx - ex * t;
        let dy = vy - ey * t;
        min_d2 = min_d2.min(dx * dx + dy * dy);
        if (ay > py) != (by > py) && px < ax + (py - ay) * (bx - ax) / (by - ay) {
            inside = !inside;
        }
        j = i;
    }
    let dist = min_d2.sqrt();
    if inside {
        -dist
    } else {
        dist
    }
}

/// 基于精确多边形 SDF 抗锯齿填充或描边闭合多边形，保证渐变箭身与箭头一体平滑无接缝。
fn draw_polygon_sdf(
    surface: &mut Surface<'_>,
    verts: &[(f32, f32)],
    stroke_width: Option<f32>,
    color: Rgba,
) {
    if verts.len() < 3 {
        return;
    }
    let half_stroke = stroke_width.map(|sw| sw * 0.5).unwrap_or(0.0);
    let pad = half_stroke + 1.5;
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &(vx, vy) in verts {
        min_x = min_x.min(vx);
        min_y = min_y.min(vy);
        max_x = max_x.max(vx);
        max_y = max_y.max(vy);
    }
    let x0 = (min_x - pad).floor().max(0.0) as i32;
    let y0 = (min_y - pad).floor().max(0.0) as i32;
    let x1 = (max_x + pad).ceil().min(surface.width() as f32) as i32;
    let y1 = (max_y + pad).ceil().min(surface.height() as f32) as i32;

    for py in y0..y1 {
        let fy = py as f32 + 0.5;
        for px in x0..x1 {
            let fx = px as f32 + 0.5;
            let d = sd_polygon(fx, fy, verts);
            let cov = if stroke_width.is_some() {
                (half_stroke + 0.5 - d.abs()).clamp(0.0, 1.0)
            } else {
                (0.5 - d).clamp(0.0, 1.0)
            };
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
    let s = w / 1.6;
    let head = 5.4 * s;
    let wing = 3.4 * s;
    match style {
        ArrowStyle::Tapered => {
            // 单一闭合多边形 SDF 绘制连续由细到粗的平滑渐变实心箭头，消除两段拼缝断层。
            let t_head = 6.6 * s;
            let t_wing = 4.3 * s;
            let neck_x = (x1 - t_head * 0.80).max(x0 + 2.0);
            let r_tail = (0.32 * s).max(0.28);
            let r_neck = (1.65 * s).max(1.4);
            let verts = [
                (x0, y - r_tail),
                (neck_x, y - r_neck),
                (x1 - t_head, y - t_wing),
                (x1, y),
                (x1 - t_head, y + t_wing),
                (neck_x, y + r_neck),
                (x0, y + r_tail),
            ];
            draw_polygon_sdf(surface, &verts, None, c);
        }
        ArrowStyle::TaperedHollow => {
            // 由细到粗空心渐变箭头：尾部尖锐起笔、沿线性斜率渐粗后展开空心三角翼。
            let t_head = 7.0 * s;
            let t_wing = 4.8 * s;
            let neck_x = (x1 - t_head * 0.82).max(x0 + 2.0);
            let r_neck = (2.1 * s).max(1.8);
            let stroke = (w * 0.72).clamp(1.1, 2.2);
            let verts = [
                (x0, y),
                (neck_x, y - r_neck),
                (x1 - t_head, y - t_wing),
                (x1, y),
                (x1 - t_head, y + t_wing),
                (neck_x, y + r_neck),
            ];
            draw_polygon_sdf(surface, &verts, Some(stroke), c);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn column_coverage(bgra: &[u8], width: usize, height: usize, x: usize) -> f32 {
        (0..height)
            .map(|y| bgra[(y * width + x) * 4 + 3] as f32 / 255.0)
            .sum()
    }

    #[test]
    fn tapered_preview_icon_thickens_smoothly_along_shaft() {
        let (w, h) = (120usize, 32usize);
        let mut bgra = vec![0u8; w * h * 4];
        let mut surface = Surface::new(w, h, &mut bgra);
        draw_arrow_style_preview(
            &mut surface,
            10.0,
            110.0,
            16.0,
            ArrowStyle::Tapered,
            2.4,
            Rgba::new(0x1F, 0x23, 0x29, 0xFF),
        );
        // 沿箭身等距采样 5 个截面，确认厚度呈连续严格递增趋势而非前半/后半两段阶跃。
        let samples: Vec<f32> = [18, 36, 54, 72, 90]
            .into_iter()
            .map(|x| column_coverage(&bgra, w, h, x))
            .collect();
        for pair in samples.windows(2) {
            assert!(
                pair[1] > pair[0] + 0.15,
                "expected smooth strictly increasing shaft thickness, got {samples:?}"
            );
        }
    }

    #[test]
    fn tapered_hollow_preview_icon_has_hollow_head_interior() {
        let (w, h) = (140usize, 40usize);
        let mut bgra = vec![0u8; w * h * 4];
        let mut surface = Surface::new(w, h, &mut bgra);
        draw_arrow_style_preview(
            &mut surface,
            12.0,
            124.0,
            20.0,
            ArrowStyle::TaperedHollow,
            3.2,
            Rgba::new(0x1F, 0x23, 0x29, 0xFF),
        );
        // 箭头头部中心应保持完全空心（alpha = 0），而上下边缘存在清晰轮廓描边。
        let center_x = 114usize;
        let center_alpha = bgra[(20 * w + center_x) * 4 + 3];
        assert_eq!(
            center_alpha, 0,
            "hollow arrowhead interior should be transparent"
        );
        let edge_cov = column_coverage(&bgra, w, h, center_x);
        assert!(
            edge_cov > 2.0,
            "hollow arrowhead outline should be visible, got coverage {edge_cov}"
        );
    }
}
