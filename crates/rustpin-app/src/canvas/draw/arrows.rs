//! 7 种矢量箭头（直线/弯曲、实心/空心/锥形）光栅化绘制。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use super::super::ArrowStyle;
use super::shapes::*;
use super::text::put_pixel;

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_arrow(
    start: PhysicalPoint,
    end: PhysicalPoint,
    control: Option<PhysicalPoint>,
    color: Rgba,
    thickness: f32,
    style: ArrowStyle,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let dx = (end.x - start.x) as f32;
    let dy = (end.y - start.y) as f32;
    let len = dx.hypot(dy);
    if len < 4.0 && control.is_none() {
        return;
    }
    let base_ux = if len > 0.5 { dx / len } else { 1.0 };
    let base_uy = if len > 0.5 { dy / len } else { 0.0 };

    // 起点与终点的切向单位向量（直线时与弦方向一致，曲线时沿二次贝塞尔端点切线方向）。
    let (ux0, uy0, ux1, uy1) = if let Some(c) = control {
        let sdx = (c.x - start.x) as f32;
        let sdy = (c.y - start.y) as f32;
        let slen = sdx.hypot(sdy);
        let (u0x, u0y) = if slen > 1.0 {
            (sdx / slen, sdy / slen)
        } else {
            (base_ux, base_uy)
        };
        let edx = (end.x - c.x) as f32;
        let edy = (end.y - c.y) as f32;
        let elen = edx.hypot(edy);
        let (u1x, u1y) = if elen > 1.0 {
            (edx / elen, edy / elen)
        } else {
            (base_ux, base_uy)
        };
        (u0x, u0y, u1x, u1y)
    } else {
        (base_ux, base_uy, base_ux, base_uy)
    };

    let head = (thickness * 3.6).clamp(14.0, 56.0);
    let wing = head * 0.56;

    if let Some(c) = control {
        let curve_pts = sample_quad_bezier(start, c, end);
        match style {
            ArrowStyle::Tapered => {
                let shaft = trim_polyline_end(&curve_pts, head * 0.72);
                let w0 = (thickness * 0.25).max(1.2);
                let w1 = thickness * 1.15;
                let total_segs = shaft.len().saturating_sub(1).max(1) as f32;
                for (i, w) in shaft.windows(2).enumerate() {
                    let t0 = i as f32 / total_segs;
                    let t1 = (i + 1) as f32 / total_segs;
                    draw_tapered_shaft(
                        w[0],
                        w[1],
                        w0 + (w1 - w0) * t0,
                        w0 + (w1 - w0) * t1,
                        color,
                        bgra,
                        width,
                        height,
                        origin,
                        clip,
                    );
                }
                draw_filled_arrowhead(
                    end, ux1, uy1, head, wing, color, bgra, width, height, origin, clip,
                );
            }
            ArrowStyle::TaperedHollow => {
                draw_tapered_hollow_arrow(
                    &curve_pts, end, ux1, uy1, thickness, color, bgra, width, height, origin, clip,
                );
            }
            ArrowStyle::OpenSingle => {
                for w in curve_pts.windows(2) {
                    draw_segment(
                        w[0], w[1], color, thickness, bgra, width, height, origin, clip,
                    );
                }
                draw_open_arrowhead(
                    end, ux1, uy1, head, wing, color, thickness, bgra, width, height, origin, clip,
                );
            }
            ArrowStyle::OpenDouble => {
                for w in curve_pts.windows(2) {
                    draw_segment(
                        w[0], w[1], color, thickness, bgra, width, height, origin, clip,
                    );
                }
                draw_open_arrowhead(
                    end, ux1, uy1, head, wing, color, thickness, bgra, width, height, origin, clip,
                );
                draw_open_arrowhead(
                    start, -ux0, -uy0, head, wing, color, thickness, bgra, width, height, origin,
                    clip,
                );
            }
            ArrowStyle::FilledSingle => {
                let shaft = trim_polyline_end(&curve_pts, head * 0.7);
                for w in shaft.windows(2) {
                    draw_segment(
                        w[0], w[1], color, thickness, bgra, width, height, origin, clip,
                    );
                }
                draw_filled_arrowhead(
                    end, ux1, uy1, head, wing, color, bgra, width, height, origin, clip,
                );
            }
            ArrowStyle::FilledDouble => {
                let shaft =
                    trim_polyline_start(&trim_polyline_end(&curve_pts, head * 0.7), head * 0.7);
                for w in shaft.windows(2) {
                    draw_segment(
                        w[0], w[1], color, thickness, bgra, width, height, origin, clip,
                    );
                }
                draw_filled_arrowhead(
                    end, ux1, uy1, head, wing, color, bgra, width, height, origin, clip,
                );
                draw_filled_arrowhead(
                    start, -ux0, -uy0, head, wing, color, bgra, width, height, origin, clip,
                );
            }
            ArrowStyle::Dimension => {
                for w in curve_pts.windows(2) {
                    draw_segment(
                        w[0], w[1], color, thickness, bgra, width, height, origin, clip,
                    );
                }
                draw_end_bar(
                    start, ux0, uy0, wing, color, thickness, bgra, width, height, origin, clip,
                );
                draw_end_bar(
                    end, ux1, uy1, wing, color, thickness, bgra, width, height, origin, clip,
                );
            }
            ArrowStyle::DimensionArrow => {
                for w in curve_pts.windows(2) {
                    draw_segment(
                        w[0], w[1], color, thickness, bgra, width, height, origin, clip,
                    );
                }
                draw_open_arrowhead(
                    end,
                    ux1,
                    uy1,
                    head * 0.85,
                    wing * 0.85,
                    color,
                    thickness,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
                draw_open_arrowhead(
                    start,
                    -ux0,
                    -uy0,
                    head * 0.85,
                    wing * 0.85,
                    color,
                    thickness,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
                draw_end_bar(
                    start, ux0, uy0, wing, color, thickness, bgra, width, height, origin, clip,
                );
                draw_end_bar(
                    end, ux1, uy1, wing, color, thickness, bgra, width, height, origin, clip,
                );
            }
        }
        return;
    }

    let ux = base_ux;
    let uy = base_uy;

    match style {
        ArrowStyle::Tapered => {
            // 锥形渐变箭头：尾部纤细，向箭头处线性加粗，末端接实心三角箭头。
            let shaft_end = PhysicalPoint::new(
                (end.x as f32 - ux * head * 0.75).round() as i32,
                (end.y as f32 - uy * head * 0.75).round() as i32,
            );
            draw_tapered_shaft(
                start,
                shaft_end,
                (thickness * 0.25).max(1.2),
                thickness * 1.15,
                color,
                bgra,
                width,
                height,
                origin,
                clip,
            );
            draw_filled_arrowhead(
                end, ux, uy, head, wing, color, bgra, width, height, origin, clip,
            );
        }
        ArrowStyle::TaperedHollow => {
            draw_tapered_hollow_arrow(
                &[start, end],
                end,
                ux,
                uy,
                thickness,
                color,
                bgra,
                width,
                height,
                origin,
                clip,
            );
        }
        ArrowStyle::OpenSingle => {
            draw_segment(
                start, end, color, thickness, bgra, width, height, origin, clip,
            );
            draw_open_arrowhead(
                end, ux, uy, head, wing, color, thickness, bgra, width, height, origin, clip,
            );
        }
        ArrowStyle::OpenDouble => {
            draw_segment(
                start, end, color, thickness, bgra, width, height, origin, clip,
            );
            draw_open_arrowhead(
                end, ux, uy, head, wing, color, thickness, bgra, width, height, origin, clip,
            );
            draw_open_arrowhead(
                start, -ux, -uy, head, wing, color, thickness, bgra, width, height, origin, clip,
            );
        }
        ArrowStyle::FilledSingle => {
            if len > head * 0.72 {
                let shaft_end = PhysicalPoint::new(
                    (end.x as f32 - ux * head * 0.7).round() as i32,
                    (end.y as f32 - uy * head * 0.7).round() as i32,
                );
                draw_segment(
                    start, shaft_end, color, thickness, bgra, width, height, origin, clip,
                );
            }
            draw_filled_arrowhead(
                end, ux, uy, head, wing, color, bgra, width, height, origin, clip,
            );
        }
        ArrowStyle::FilledDouble => {
            if len > head * 1.44 {
                let s0 = PhysicalPoint::new(
                    (start.x as f32 + ux * head * 0.7).round() as i32,
                    (start.y as f32 + uy * head * 0.7).round() as i32,
                );
                let s1 = PhysicalPoint::new(
                    (end.x as f32 - ux * head * 0.7).round() as i32,
                    (end.y as f32 - uy * head * 0.7).round() as i32,
                );
                draw_segment(s0, s1, color, thickness, bgra, width, height, origin, clip);
            }
            draw_filled_arrowhead(
                end, ux, uy, head, wing, color, bgra, width, height, origin, clip,
            );
            draw_filled_arrowhead(
                start, -ux, -uy, head, wing, color, bgra, width, height, origin, clip,
            );
        }
        ArrowStyle::Dimension => {
            draw_segment(
                start, end, color, thickness, bgra, width, height, origin, clip,
            );
            draw_end_bar(
                start, ux, uy, wing, color, thickness, bgra, width, height, origin, clip,
            );
            draw_end_bar(
                end, ux, uy, wing, color, thickness, bgra, width, height, origin, clip,
            );
        }
        ArrowStyle::DimensionArrow => {
            draw_segment(
                start, end, color, thickness, bgra, width, height, origin, clip,
            );
            draw_open_arrowhead(
                end,
                ux,
                uy,
                head * 0.85,
                wing * 0.85,
                color,
                thickness,
                bgra,
                width,
                height,
                origin,
                clip,
            );
            draw_open_arrowhead(
                start,
                -ux,
                -uy,
                head * 0.85,
                wing * 0.85,
                color,
                thickness,
                bgra,
                width,
                height,
                origin,
                clip,
            );
            draw_end_bar(
                start, ux, uy, wing, color, thickness, bgra, width, height, origin, clip,
            );
            draw_end_bar(
                end, ux, uy, wing, color, thickness, bgra, width, height, origin, clip,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_open_arrowhead(
    tip: PhysicalPoint,
    ux: f32,
    uy: f32,
    head: f32,
    wing: f32,
    color: Rgba,
    thickness: f32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let bx = tip.x as f32 - ux * head;
    let by = tip.y as f32 - uy * head;
    let left = PhysicalPoint::new(
        (bx - uy * wing).round() as i32,
        (by + ux * wing).round() as i32,
    );
    let right = PhysicalPoint::new(
        (bx + uy * wing).round() as i32,
        (by - ux * wing).round() as i32,
    );
    draw_segment(
        tip, left, color, thickness, bgra, width, height, origin, clip,
    );
    draw_segment(
        tip, right, color, thickness, bgra, width, height, origin, clip,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_end_bar(
    pt: PhysicalPoint,
    ux: f32,
    uy: f32,
    half_len: f32,
    color: Rgba,
    thickness: f32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let a = PhysicalPoint::new(
        (pt.x as f32 - uy * half_len).round() as i32,
        (pt.y as f32 + ux * half_len).round() as i32,
    );
    let b = PhysicalPoint::new(
        (pt.x as f32 + uy * half_len).round() as i32,
        (pt.y as f32 - ux * half_len).round() as i32,
    );
    draw_segment(a, b, color, thickness, bgra, width, height, origin, clip);
}

#[allow(clippy::too_many_arguments)]
fn draw_filled_arrowhead(
    tip: PhysicalPoint,
    ux: f32,
    uy: f32,
    head: f32,
    wing: f32,
    color: Rgba,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let tx = (tip.x - origin.x) as f32;
    let ty = (tip.y - origin.y) as f32;
    let bx = tx - ux * head;
    let by = ty - uy * head;
    let lx = bx - uy * wing;
    let ly = by + ux * wing;
    let rx = bx + uy * wing;
    let ry = by - ux * wing;

    let x0 = tx.min(lx).min(rx).floor() as i32 - 1;
    let y0 = ty.min(ly).min(ry).floor() as i32 - 1;
    let x1 = tx.max(lx).max(rx).ceil() as i32 + 1;
    let y1 = ty.max(ly).max(ry).ceil() as i32 + 1;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let s1 = edge_fn(tx, ty, lx, ly, fx, fy);
            let s2 = edge_fn(lx, ly, rx, ry, fx, fy);
            let s3 = edge_fn(rx, ry, tx, ty, fx, fy);
            let inside =
                (s1 >= 0.0 && s2 >= 0.0 && s3 >= 0.0) || (s1 <= 0.0 && s2 <= 0.0 && s3 <= 0.0);
            if inside {
                put_pixel(bgra, width, height, px, py, color, 1.0, clip, origin);
            }
        }
    }
}

/// 软件回退路径：绘制由细到粗的空心渐变箭头轮廓（同时兼容直线与曲线采样点）。
#[allow(clippy::too_many_arguments)]
fn draw_tapered_hollow_arrow(
    spine: &[PhysicalPoint],
    end: PhysicalPoint,
    ux1: f32,
    uy1: f32,
    thickness: f32,
    color: Rgba,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    if spine.len() < 2 {
        return;
    }
    let eff_head = (thickness * 3.8).clamp(16.0, 62.0);
    let eff_wing = eff_head * 0.62;
    let outline_w = (thickness * 0.34).clamp(1.8, 8.0);
    let r_end = (thickness * 0.72).max(3.0);
    let shaft = trim_polyline_end(spine, eff_head * 0.78);
    if shaft.len() < 2 {
        return;
    }

    let n = shaft.len();
    let total = (n - 1).max(1) as f32;
    let mut left_pts = Vec::with_capacity(n);
    let mut right_pts = Vec::with_capacity(n);
    for i in 0..n {
        let p = shaft[i];
        let (dx, dy) = if i == 0 {
            ((shaft[1].x - p.x) as f32, (shaft[1].y - p.y) as f32)
        } else if i + 1 == n {
            ((p.x - shaft[i - 1].x) as f32, (p.y - shaft[i - 1].y) as f32)
        } else {
            (
                (shaft[i + 1].x - shaft[i - 1].x) as f32,
                (shaft[i + 1].y - shaft[i - 1].y) as f32,
            )
        };
        let l = dx.hypot(dy).max(1e-4);
        let nx = -dy / l;
        let ny = dx / l;
        let r = r_end * (i as f32 / total);
        left_pts.push(PhysicalPoint::new(
            (p.x as f32 + nx * r).round() as i32,
            (p.y as f32 + ny * r).round() as i32,
        ));
        right_pts.push(PhysicalPoint::new(
            (p.x as f32 - nx * r).round() as i32,
            (p.y as f32 - ny * r).round() as i32,
        ));
    }

    let bx = end.x as f32 - ux1 * eff_head;
    let by = end.y as f32 - uy1 * eff_head;
    let head_left = PhysicalPoint::new(
        (bx - uy1 * eff_wing).round() as i32,
        (by + ux1 * eff_wing).round() as i32,
    );
    let head_right = PhysicalPoint::new(
        (bx + uy1 * eff_wing).round() as i32,
        (by - ux1 * eff_wing).round() as i32,
    );

    let mut ring = Vec::with_capacity(n * 2 + 3);
    ring.extend_from_slice(&left_pts);
    ring.push(head_left);
    ring.push(end);
    ring.push(head_right);
    for &p in right_pts[1..].iter().rev() {
        ring.push(p);
    }
    ring.push(left_pts[0]);

    for w in ring.windows(2) {
        draw_segment(
            w[0], w[1], color, outline_w, bgra, width, height, origin, clip,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tapered_shaft(
    a: PhysicalPoint,
    b: PhysicalPoint,
    w_start: f32,
    w_end: f32,
    color: Rgba,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let ax = (a.x - origin.x) as f32;
    let ay = (a.y - origin.y) as f32;
    let bx = (b.x - origin.x) as f32;
    let by = (b.y - origin.y) as f32;
    let max_r = w_start.max(w_end) * 0.5 + 2.0;
    let x0 = (ax.min(bx) - max_r).floor() as i32;
    let y0 = (ay.min(by) - max_r).floor() as i32;
    let x1 = (ax.max(bx) + max_r).ceil() as i32;
    let y1 = (ay.max(by) + max_r).ceil() as i32;
    let vx = bx - ax;
    let vy = by - ay;
    let len_sq = vx * vx + vy * vy;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let t = if len_sq > 0.0001 {
                (((fx - ax) * vx + (fy - ay) * vy) / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let half = (w_start + (w_end - w_start) * t) * 0.5;
            let dist = (fx - (ax + vx * t)).hypot(fy - (ay + vy * t)) - half;
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                put_pixel(bgra, width, height, px, py, color, cov, clip, origin);
            }
        }
    }
}

#[inline]
fn edge_fn(ax: f32, ay: f32, bx: f32, by: f32, px: f32, py: f32) -> f32 {
    (px - ax) * (by - ay) - (py - ay) * (bx - ax)
}
