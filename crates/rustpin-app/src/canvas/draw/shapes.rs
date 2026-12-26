//! 矢量图形、曲线折线、虚线与序号格式转换光栅化辅助。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use super::super::LineStyle;
use super::text::put_pixel;

#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn draw_shape_rect(
    rect: PhysicalRect,
    color: Rgba,
    thickness: f32,
    style: LineStyle,
    filled: bool,
    corner_radius: f32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let r = corner_radius.min(rect.width.min(rect.height) as f32 * 0.5);
    if filled || (r > 0.5 && style == LineStyle::Solid) {
        let half_w = rect.width as f32 * 0.5;
        let half_h = rect.height as f32 * 0.5;
        let cx = (rect.x - origin.x) as f32 + half_w;
        let cy = (rect.y - origin.y) as f32 + half_h;
        let half_t = thickness * 0.5;
        let pad = if filled { 2.0 } else { half_t + 2.0 };
        let x0 = (cx - half_w - pad).floor() as i32;
        let y0 = (cy - half_h - pad).floor() as i32;
        let x1 = (cx + half_w + pad).ceil() as i32;
        let y1 = (cy + half_h + pad).ceil() as i32;
        for py in y0..=y1 {
            for px in x0..=x1 {
                let dx = (px as f32 + 0.5 - cx).abs() - (half_w - r);
                let dy = (py as f32 + 0.5 - cy).abs() - (half_h - r);
                let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
                let cov = if filled {
                    (0.5 - d).clamp(0.0, 1.0)
                } else {
                    (half_t + 0.5 - d.abs()).clamp(0.0, 1.0)
                };
                if cov > 0.0 {
                    put_pixel(bgra, width, height, px, py, color, cov, clip, origin);
                }
            }
        }
        return;
    }

    if r > 0.5 {
        // 虚线/点线圆角矩形：按圆角周界折线连续传递虚线相位，保证拐角过渡平滑。
        let pts = rounded_rect_outline_points(rect, r);
        let mut phase = 0.0;
        for pair in pts.windows(2) {
            phase = draw_styled_segment(
                pair[0], pair[1], color, thickness, style, phase, bgra, width, height, origin, clip,
            );
        }
        return;
    }

    let tl = PhysicalPoint::new(rect.x, rect.y);
    let tr = PhysicalPoint::new(rect.right(), rect.y);
    let br = PhysicalPoint::new(rect.right(), rect.bottom());
    let bl = PhysicalPoint::new(rect.x, rect.bottom());
    let p = draw_styled_segment(
        tl, tr, color, thickness, style, 0.0, bgra, width, height, origin, clip,
    );
    let p = draw_styled_segment(
        tr, br, color, thickness, style, p, bgra, width, height, origin, clip,
    );
    let p = draw_styled_segment(
        br, bl, color, thickness, style, p, bgra, width, height, origin, clip,
    );
    let _ = draw_styled_segment(
        bl, tl, color, thickness, style, p, bgra, width, height, origin, clip,
    );
}

pub(in crate::canvas) fn rounded_rect_outline_points(
    rect: PhysicalRect,
    r: f32,
) -> Vec<PhysicalPoint> {
    let x0 = rect.x as f32;
    let y0 = rect.y as f32;
    let x1 = rect.right() as f32;
    let y1 = rect.bottom() as f32;
    let steps = ((r * 0.5).ceil() as usize).clamp(6, 24);
    let corners = [
        (x1 - r, y0 + r, -std::f32::consts::FRAC_PI_2, 0.0),
        (x1 - r, y1 - r, 0.0, std::f32::consts::FRAC_PI_2),
        (
            x0 + r,
            y1 - r,
            std::f32::consts::FRAC_PI_2,
            std::f32::consts::PI,
        ),
        (
            x0 + r,
            y0 + r,
            std::f32::consts::PI,
            std::f32::consts::PI * 1.5,
        ),
    ];

    let mut pts = Vec::with_capacity(steps * 4 + 5);
    for (cx, cy, a0, a1) in corners {
        for i in 0..=steps {
            let a = a0 + (a1 - a0) * (i as f32 / steps as f32);
            pts.push(PhysicalPoint::new(
                (cx + r * a.cos()).round() as i32,
                (cy + r * a.sin()).round() as i32,
            ));
        }
    }
    if let Some(&first) = pts.first() {
        pts.push(first);
    }
    pts
}

/// 计算二次贝塞尔曲线在 t=0.5 处的曲线中点（控制点为 None 时即直线中点）。
pub fn quad_bezier_midpoint(
    a: PhysicalPoint,
    control: Option<PhysicalPoint>,
    b: PhysicalPoint,
) -> PhysicalPoint {
    match control {
        Some(c) => PhysicalPoint::new(
            (0.25 * a.x as f32 + 0.5 * c.x as f32 + 0.25 * b.x as f32).round() as i32,
            (0.25 * a.y as f32 + 0.5 * c.y as f32 + 0.25 * b.y as f32).round() as i32,
        ),
        None => PhysicalPoint::new((a.x + b.x) / 2, (a.y + b.y) / 2),
    }
}

/// 根据用户拖拽后的曲线中点反推二次贝塞尔控制点，使曲线精确穿过拖拽点；
/// 若拖拽点贴近弦中点（6px 内）则自动吸附恢复为笔直直线（返回 None）。
pub fn quad_control_from_midpoint(
    a: PhysicalPoint,
    mid: PhysicalPoint,
    b: PhysicalPoint,
) -> Option<PhysicalPoint> {
    let chord_mx = (a.x + b.x) as f32 * 0.5;
    let chord_my = (a.y + b.y) as f32 * 0.5;
    if (mid.x as f32 - chord_mx).hypot(mid.y as f32 - chord_my) <= 6.0 {
        return None;
    }
    Some(PhysicalPoint::new(
        (2.0 * mid.x as f32 - chord_mx).round() as i32,
        (2.0 * mid.y as f32 - chord_my).round() as i32,
    ))
}

pub(in crate::canvas) fn sample_quad_bezier(
    p0: PhysicalPoint,
    c: PhysicalPoint,
    p1: PhysicalPoint,
) -> Vec<PhysicalPoint> {
    let l1 = ((c.x - p0.x) as f32).hypot((c.y - p0.y) as f32);
    let l2 = ((p1.x - c.x) as f32).hypot((p1.y - c.y) as f32);
    let steps = ((l1 + l2) / 6.0).ceil().clamp(16.0, 96.0) as usize;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let inv = 1.0 - t;
        let x = inv * inv * p0.x as f32 + 2.0 * inv * t * c.x as f32 + t * t * p1.x as f32;
        let y = inv * inv * p0.y as f32 + 2.0 * inv * t * c.y as f32 + t * t * p1.y as f32;
        pts.push(PhysicalPoint::new(x.round() as i32, y.round() as i32));
    }
    pts
}

pub fn dist_to_quad_bezier(
    pt: PhysicalPoint,
    a: PhysicalPoint,
    control: Option<PhysicalPoint>,
    b: PhysicalPoint,
) -> f32 {
    let Some(c) = control else {
        return dist_to_segment(pt, a, b);
    };
    let pts = sample_quad_bezier(a, c, b);
    pts.windows(2)
        .map(|w| dist_to_segment(pt, w[0], w[1]))
        .fold(f32::INFINITY, f32::min)
}

pub(in crate::canvas) fn quad_bezier_bounds(
    a: PhysicalPoint,
    control: Option<PhysicalPoint>,
    b: PhysicalPoint,
) -> PhysicalRect {
    let Some(c) = control else {
        return PhysicalRect::from_points(a, b);
    };
    let min_x = a.x.min(b.x).min(c.x);
    let min_y = a.y.min(b.y).min(c.y);
    let max_x = a.x.max(b.x).max(c.x);
    let max_y = a.y.max(b.y).max(c.y);
    PhysicalRect::from_points(
        PhysicalPoint::new(min_x, min_y),
        PhysicalPoint::new(max_x, max_y),
    )
}

#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn draw_polyline_with_curves(
    points: &[PhysicalPoint],
    controls: &[Option<PhysicalPoint>],
    color: Rgba,
    thickness: f32,
    line_style: LineStyle,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let mut phase = 0.0f32;
    for (idx, seg) in points.windows(2).enumerate() {
        if let Some(ctrl) = controls.get(idx).copied().flatten() {
            let sampled = sample_quad_bezier(seg[0], ctrl, seg[1]);
            for w in sampled.windows(2) {
                phase = draw_styled_segment(
                    w[0], w[1], color, thickness, line_style, phase, bgra, width, height, origin,
                    clip,
                );
            }
        } else {
            phase = draw_styled_segment(
                seg[0], seg[1], color, thickness, line_style, phase, bgra, width, height, origin,
                clip,
            );
        }
    }
}

pub(in crate::canvas) fn trim_polyline_end(pts: &[PhysicalPoint], trim: f32) -> Vec<PhysicalPoint> {
    if pts.len() < 2 || trim <= 0.5 {
        return pts.to_vec();
    }
    let mut out = pts.to_vec();
    let mut rem = trim;
    while out.len() >= 2 && rem > 0.0 {
        let last = *out.last().unwrap();
        let prev = out[out.len() - 2];
        let seg = ((last.x - prev.x) as f32).hypot((last.y - prev.y) as f32);
        if seg <= rem && out.len() > 2 {
            out.pop();
            rem -= seg;
        } else if seg > 0.5 {
            let keep = ((seg - rem) / seg).clamp(0.0, 1.0);
            let nx = (prev.x as f32 + (last.x - prev.x) as f32 * keep).round() as i32;
            let ny = (prev.y as f32 + (last.y - prev.y) as f32 * keep).round() as i32;
            *out.last_mut().unwrap() = PhysicalPoint::new(nx, ny);
            break;
        } else {
            break;
        }
    }
    out
}

pub(in crate::canvas) fn trim_polyline_start(
    pts: &[PhysicalPoint],
    trim: f32,
) -> Vec<PhysicalPoint> {
    let mut rev: Vec<PhysicalPoint> = pts.iter().copied().rev().collect();
    rev = trim_polyline_end(&rev, trim);
    rev.reverse();
    rev
}

#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn draw_styled_segment(
    a: PhysicalPoint,
    b: PhysicalPoint,
    color: Rgba,
    thickness: f32,
    style: LineStyle,
    start_phase: f32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) -> f32 {
    let pattern = style.pattern();
    let dx = (b.x - a.x) as f32;
    let dy = (b.y - a.y) as f32;
    let seg_len = dx.hypot(dy);
    if seg_len < 0.5 {
        return start_phase;
    }
    if pattern.is_empty() {
        draw_segment(a, b, color, thickness, bgra, width, height, origin, clip);
        return start_phase + seg_len;
    }

    let unit = thickness.max(2.0);
    let period: f32 = pattern.iter().sum::<f32>() * unit;
    let ux = dx / seg_len;
    let uy = dy / seg_len;

    let mut pos = 0.0f32;
    while pos < seg_len {
        let mut p = (start_phase + pos).rem_euclid(period);
        let mut draw = true;
        let mut rem_in_run = period;
        for &mult in pattern {
            let run_len = mult * unit;
            if p < run_len {
                rem_in_run = run_len - p;
                break;
            }
            p -= run_len;
            draw = !draw;
        }

        let step = rem_in_run.min(seg_len - pos).max(0.5);
        if draw {
            let p0 = PhysicalPoint::new(
                (a.x as f32 + ux * pos).round() as i32,
                (a.y as f32 + uy * pos).round() as i32,
            );
            let p1 = PhysicalPoint::new(
                (a.x as f32 + ux * (pos + step)).round() as i32,
                (a.y as f32 + uy * (pos + step)).round() as i32,
            );
            draw_segment(p0, p1, color, thickness, bgra, width, height, origin, clip);
        }
        pos += step;
    }

    start_phase + seg_len
}

#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn draw_segment(
    a: PhysicalPoint,
    b: PhysicalPoint,
    color: Rgba,
    thickness: f32,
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
    let half = thickness * 0.5;
    let x0 = (ax.min(bx) - half - 2.0).floor() as i32;
    let y0 = (ay.min(by) - half - 2.0).floor() as i32;
    let x1 = (ax.max(bx) + half + 2.0).ceil() as i32;
    let y1 = (ay.max(by) + half + 2.0).ceil() as i32;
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
            let dist = (fx - (ax + vx * t)).hypot(fy - (ay + vy * t)) - half;
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                put_pixel(bgra, width, height, px, py, color, cov, clip, origin);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn draw_ellipse(
    rect: PhysicalRect,
    color: Rgba,
    thickness: f32,
    style: LineStyle,
    filled: bool,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let rx = (rect.width as f32 * 0.5).max(1.0);
    let ry = (rect.height as f32 * 0.5).max(1.0);
    let cx = rect.x as f32 + rx;
    let cy = rect.y as f32 + ry;

    if filled || style == LineStyle::Solid {
        let lcx = cx - origin.x as f32;
        let lcy = cy - origin.y as f32;
        let half = thickness * 0.5;
        let pad = if filled { 2.0 } else { half + 2.0 };
        let x0 = (lcx - rx - pad).floor() as i32;
        let y0 = (lcy - ry - pad).floor() as i32;
        let x1 = (lcx + rx + pad).ceil() as i32;
        let y1 = (lcy + ry + pad).ceil() as i32;

        for py in y0..=y1 {
            for px in x0..=x1 {
                let nx = (px as f32 + 0.5 - lcx) / rx;
                let ny = (py as f32 + 0.5 - lcy) / ry;
                let norm = nx.hypot(ny);
                if norm < 0.0001 {
                    if filled {
                        put_pixel(bgra, width, height, px, py, color, 1.0, clip, origin);
                    }
                    continue;
                }
                let gx = nx / rx;
                let gy = ny / ry;
                let signed = (norm - 1.0) / gx.hypot(gy);
                let cov = if filled {
                    (0.5 - signed).clamp(0.0, 1.0)
                } else {
                    (half + 0.5 - signed.abs()).clamp(0.0, 1.0)
                };
                if cov > 0.0 {
                    put_pixel(bgra, width, height, px, py, color, cov, clip, origin);
                }
            }
        }
        return;
    }

    let steps = ((rx + ry) * 0.6).clamp(36.0, 180.0) as usize;
    let mut phase = 0.0f32;
    let mut prev = PhysicalPoint::new((cx + rx).round() as i32, cy.round() as i32);
    for i in 1..=steps {
        let theta = std::f32::consts::TAU * (i as f32 / steps as f32);
        let next = PhysicalPoint::new(
            (cx + theta.cos() * rx).round() as i32,
            (cy + theta.sin() * ry).round() as i32,
        );
        phase = draw_styled_segment(
            prev, next, color, thickness, style, phase, bgra, width, height, origin, clip,
        );
        prev = next;
    }
}

/// 按住 Shift 时将当前线段端点吸附至最近 45° 方向（水平/垂直/45° 斜线）。
pub fn snap_45_degrees(anchor: PhysicalPoint, pt: PhysicalPoint) -> PhysicalPoint {
    let dx = (pt.x - anchor.x) as f32;
    let dy = (pt.y - anchor.y) as f32;
    let dist = (dx * dx + dy * dy).sqrt();
    if dist < 1.0 {
        return pt;
    }
    let step = std::f32::consts::FRAC_PI_4;
    let angle = (dy.atan2(dx) / step).round() * step;
    PhysicalPoint::new(
        anchor.x + (angle.cos() * dist).round() as i32,
        anchor.y + (angle.sin() * dist).round() as i32,
    )
}

pub(in crate::canvas) fn dist_to_segment(
    pt: PhysicalPoint,
    a: PhysicalPoint,
    b: PhysicalPoint,
) -> f32 {
    let ax = a.x as f32;
    let ay = a.y as f32;
    let bx = b.x as f32;
    let by = b.y as f32;
    let vx = bx - ax;
    let vy = by - ay;
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq > 0.0001 {
        (((pt.x as f32 - ax) * vx + (pt.y as f32 - ay) * vy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (pt.x as f32 - (ax + vx * t)).hypot(pt.y as f32 - (ay + vy * t))
}

pub(in crate::canvas) fn to_roman(mut n: u32) -> String {
    const TABLE: &[(u32, &str)] = &[
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for &(v, sym) in TABLE {
        while n >= v {
            out.push_str(sym);
            n -= v;
        }
    }
    out
}

pub(in crate::canvas) fn to_alpha(n: u32, base: u8) -> String {
    let idx = (n - 1) % 26;
    ((base + idx as u8) as char).to_string()
}

pub(in crate::canvas) fn to_chinese(n: u32) -> String {
    const DIGITS: &[&str] = &["", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    if n < 10 {
        return DIGITS[n as usize].into();
    }
    if n < 20 {
        return format!("十{}", DIGITS[(n - 10) as usize]);
    }
    if n < 100 {
        return format!(
            "{}十{}",
            DIGITS[(n / 10) as usize],
            DIGITS[(n % 10) as usize]
        );
    }
    n.to_string()
}
