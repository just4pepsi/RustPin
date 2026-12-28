//! 区域马赛克、高斯模糊与透明磨砂马赛克预览绘制。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use super::super::{mosaic_bounds, MosaicCutout, MosaicEffect, StrokeMode};
use super::shapes::dist_to_segment;
use super::text::put_pixel;

fn union_rect(a: PhysicalRect, b: PhysicalRect) -> PhysicalRect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = a.right().max(b.right());
    let y1 = a.bottom().max(b.bottom());
    PhysicalRect::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
}

#[inline]
fn stamp_brush_capsule_mask(
    mask: &mut [u8],
    mw: usize,
    mh: usize,
    origin: PhysicalPoint,
    a: PhysicalPoint,
    b: PhysicalPoint,
    radius: f32,
) {
    let pad = radius.ceil().max(1.0) as i32 + 1;
    let x0 = (a.x.min(b.x) - pad - origin.x).max(0) as usize;
    let y0 = (a.y.min(b.y) - pad - origin.y).max(0) as usize;
    let x1 = (a.x.max(b.x) + pad - origin.x + 1).min(mw as i32).max(0) as usize;
    let y1 = (a.y.max(b.y) + pad - origin.y + 1).min(mh as i32).max(0) as usize;
    if x1 <= x0 || y1 <= y0 {
        return;
    }

    let ax = a.x as f32;
    let ay = a.y as f32;
    let vx = (b.x - a.x) as f32;
    let vy = (b.y - a.y) as f32;
    let len_sq = vx * vx + vy * vy;

    for y in y0..y1 {
        let gy = origin.y as f32 + y as f32 + 0.5;
        let row = y * mw;
        for x in x0..x1 {
            let gx = origin.x as f32 + x as f32 + 0.5;
            let t = if len_sq > 0.0001 {
                (((gx - ax) * vx + (gy - ay) * vy) / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let dist = (gx - (ax + vx * t)).hypot(gy - (ay + vy * t));
            let cov = ((radius + 0.5 - dist).clamp(0.0, 1.0) * 255.0).round() as u8;
            if cov > mask[row + x] {
                mask[row + x] = cov;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_mosaic_raw(
    mode: StrokeMode,
    rect: PhysicalRect,
    points: &[PhysicalPoint],
    brush_radius: f32,
    effect: MosaicEffect,
    strength: u32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    match mode {
        StrokeMode::Rect => match effect {
            MosaicEffect::Pixelate => {
                draw_mosaic_rect(rect, strength, bgra, width, height, origin, clip)
            }
            MosaicEffect::Blur => draw_blur_rect(rect, strength, bgra, width, height, origin, clip),
        },
        StrokeMode::Brush => {
            let r = brush_radius.round().max(4.0) as i32;
            for &pt in points {
                let area = PhysicalRect::new(pt.x - r, pt.y - r, (r * 2) as u32, (r * 2) as u32);
                match effect {
                    MosaicEffect::Pixelate => {
                        draw_mosaic_rect(area, strength, bgra, width, height, origin, clip)
                    }
                    MosaicEffect::Blur => draw_blur_rect(
                        area,
                        (strength / 2).max(4),
                        bgra,
                        width,
                        height,
                        origin,
                        clip,
                    ),
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn draw_mosaic_annotation(
    mode: StrokeMode,
    rect: PhysicalRect,
    points: &[PhysicalPoint],
    brush_radius: f32,
    effect: MosaicEffect,
    strength: u32,
    cutouts: &[MosaicCutout],
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    if cutouts.is_empty() {
        draw_mosaic_raw(
            mode,
            rect,
            points,
            brush_radius,
            effect,
            strength,
            bgra,
            width,
            height,
            origin,
            clip,
        );
        return;
    }

    let Some(mosaic_area) = mosaic_bounds(mode, rect, points, brush_radius) else {
        return;
    };
    let mut visible = mosaic_area;
    if let Some(cl) = clip {
        let Some(inter) = visible.intersect(&cl) else {
            return;
        };
        visible = inter;
    }
    let vx0 = (visible.x - origin.x).max(0);
    let vy0 = (visible.y - origin.y).max(0);
    let vx1 = (visible.right() - origin.x).min(width as i32);
    let vy1 = (visible.bottom() - origin.y).min(height as i32);
    if vx1 <= vx0 || vy1 <= vy0 {
        return;
    }
    let visible_clamped = PhysicalRect::new(
        origin.x + vx0,
        origin.y + vy0,
        (vx1 - vx0) as u32,
        (vy1 - vy0) as u32,
    );

    // 仅备份与挖空区域相交的最小包围盒像素，避免大面积马赛克局部擦拭时无谓拷贝全图。
    let mut cut_union: Option<PhysicalRect> = None;
    for c in cutouts {
        if let Some(inter) = c.bounds().intersect(&visible_clamped) {
            if inter.width > 0 && inter.height > 0 {
                cut_union = Some(match cut_union {
                    Some(u) => union_rect(u, inter),
                    None => inter,
                });
            }
        }
    }

    let Some(u) = cut_union else {
        draw_mosaic_raw(
            mode,
            rect,
            points,
            brush_radius,
            effect,
            strength,
            bgra,
            width,
            height,
            origin,
            clip,
        );
        return;
    };

    let ux0 = (u.x - origin.x).max(0) as usize;
    let uy0 = (u.y - origin.y).max(0) as usize;
    let uw = u.width as usize;
    let uh = u.height as usize;

    let mut orig = vec![0u8; uw * uh * 4];
    for y in 0..uh {
        let src_off = ((uy0 + y) * width + ux0) * 4;
        let dst_off = y * uw * 4;
        orig[dst_off..dst_off + uw * 4].copy_from_slice(&bgra[src_off..src_off + uw * 4]);
    }

    // 先按完整区域光栅化马赛克/模糊，保证块网格与模糊核边界完全无偏移接缝。
    draw_mosaic_raw(
        mode,
        rect,
        points,
        brush_radius,
        effect,
        strength,
        bgra,
        width,
        height,
        origin,
        clip,
    );

    let mut mask = vec![0u8; uw * uh];
    for c in cutouts {
        let Some(inter) = c.bounds().intersect(&u) else {
            continue;
        };
        match c {
            MosaicCutout::Rect(_) => {
                let lx0 = (inter.x - u.x).max(0) as usize;
                let ly0 = (inter.y - u.y).max(0) as usize;
                let lx1 = (inter.right() - u.x).min(uw as i32).max(0) as usize;
                let ly1 = (inter.bottom() - u.y).min(uh as i32).max(0) as usize;
                for y in ly0..ly1 {
                    let row = y * uw;
                    mask[row + lx0..row + lx1].fill(255);
                }
            }
            MosaicCutout::Brush { points, radius } => {
                if points.is_empty() {
                    continue;
                }
                let r = radius.max(1.0);
                let mask_origin = PhysicalPoint::new(u.x, u.y);
                if points.len() == 1 {
                    stamp_brush_capsule_mask(
                        &mut mask,
                        uw,
                        uh,
                        mask_origin,
                        points[0],
                        points[0],
                        r,
                    );
                } else {
                    for seg in points.windows(2) {
                        stamp_brush_capsule_mask(&mut mask, uw, uh, mask_origin, seg[0], seg[1], r);
                    }
                }
            }
        }
    }

    for y in 0..uh {
        let m_row = y * uw;
        let o_row = y * uw * 4;
        let d_row = (uy0 + y) * width * 4 + ux0 * 4;
        for x in 0..uw {
            let a = mask[m_row + x] as u32;
            if a == 0 {
                continue;
            }
            let o_off = o_row + x * 4;
            let d_off = d_row + x * 4;
            if a == 255 {
                bgra[d_off..d_off + 4].copy_from_slice(&orig[o_off..o_off + 4]);
            } else {
                let inv = 255 - a;
                bgra[d_off] = ((orig[o_off] as u32 * a + bgra[d_off] as u32 * inv) / 255) as u8;
                bgra[d_off + 1] =
                    ((orig[o_off + 1] as u32 * a + bgra[d_off + 1] as u32 * inv) / 255) as u8;
                bgra[d_off + 2] =
                    ((orig[o_off + 2] as u32 * a + bgra[d_off + 2] as u32 * inv) / 255) as u8;
                bgra[d_off + 3] = 255;
            }
        }
    }
}

fn draw_mosaic_rect(
    rect: PhysicalRect,
    block_size: u32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let bs = block_size.max(4) as i32;
    let mut r = rect;
    if let Some(cl) = clip {
        let Some(inter) = r.intersect(&cl) else {
            return;
        };
        r = inter;
    }
    let lx0 = (r.x - origin.x).max(0);
    let ly0 = (r.y - origin.y).max(0);
    let lx1 = (r.right() - origin.x).min(width as i32);
    let ly1 = (r.bottom() - origin.y).min(height as i32);
    if lx1 <= lx0 || ly1 <= ly0 {
        return;
    }

    let mut by = ly0;
    while by < ly1 {
        let ey = (by + bs).min(ly1);
        let mut bx = lx0;
        while bx < lx1 {
            let ex = (bx + bs).min(lx1);
            let (mut sb, mut sg, mut sr) = (0u32, 0u32, 0u32);
            for py in by..ey {
                for px in bx..ex {
                    let idx = (py as usize * width + px as usize) * 4;
                    sb += bgra[idx] as u32;
                    sg += bgra[idx + 1] as u32;
                    sr += bgra[idx + 2] as u32;
                }
            }
            let cnt = ((ey - by) * (ex - bx)) as u32;
            let c = [(sb / cnt) as u8, (sg / cnt) as u8, (sr / cnt) as u8, 255];
            for py in by..ey {
                for px in bx..ex {
                    let idx = (py as usize * width + px as usize) * 4;
                    bgra[idx..idx + 4].copy_from_slice(&c);
                }
            }
            bx = ex;
        }
        by = ey;
    }
}

/// 快速可分离二维盒式滤波（近似高斯模糊），用于打码保护敏感内容。
fn draw_blur_rect(
    rect: PhysicalRect,
    strength: u32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let mut r = rect;
    if let Some(cl) = clip {
        let Some(inter) = r.intersect(&cl) else {
            return;
        };
        r = inter;
    }
    let lx0 = (r.x - origin.x).max(0) as usize;
    let ly0 = (r.y - origin.y).max(0) as usize;
    let lx1 = (r.right() - origin.x).min(width as i32).max(0) as usize;
    let ly1 = (r.bottom() - origin.y).min(height as i32).max(0) as usize;
    if lx1 <= lx0 + 1 || ly1 <= ly0 + 1 {
        return;
    }

    let rw = lx1 - lx0;
    let rh = ly1 - ly0;
    let rad = (strength / 2).clamp(2, 18) as usize;
    let mut temp = vec![0u8; rw * rh * 4];

    // 水平方向模糊
    for y in 0..rh {
        let row = (ly0 + y) * width;
        for x in 0..rw {
            let x0 = x.saturating_sub(rad);
            let x1 = (x + rad + 1).min(rw);
            let (mut sb, mut sg, mut sr) = (0u32, 0u32, 0u32);
            for sx in x0..x1 {
                let idx = (row + lx0 + sx) * 4;
                sb += bgra[idx] as u32;
                sg += bgra[idx + 1] as u32;
                sr += bgra[idx + 2] as u32;
            }
            let cnt = (x1 - x0) as u32;
            let dst = (y * rw + x) * 4;
            temp[dst] = (sb / cnt) as u8;
            temp[dst + 1] = (sg / cnt) as u8;
            temp[dst + 2] = (sr / cnt) as u8;
            temp[dst + 3] = 255;
        }
    }

    // 垂直方向模糊并回写
    for y in 0..rh {
        let y0 = y.saturating_sub(rad);
        let y1 = (y + rad + 1).min(rh);
        let cnt = (y1 - y0) as u32;
        for x in 0..rw {
            let (mut sb, mut sg, mut sr) = (0u32, 0u32, 0u32);
            for sy in y0..y1 {
                let idx = (sy * rw + x) * 4;
                sb += temp[idx] as u32;
                sg += temp[idx + 1] as u32;
                sr += temp[idx + 2] as u32;
            }
            let dst = ((ly0 + y) * width + lx0 + x) * 4;
            bgra[dst] = (sb / cnt) as u8;
            bgra[dst + 1] = (sg / cnt) as u8;
            bgra[dst + 2] = (sr / cnt) as u8;
            bgra[dst + 3] = 255;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn draw_mosaic_transparent_preview(
    mode: StrokeMode,
    rect: PhysicalRect,
    points: &[PhysicalPoint],
    brush_radius: f32,
    effect: MosaicEffect,
    strength: u32,
    cutouts: &[MosaicCutout],
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let Some(bounds) = mosaic_bounds(mode, rect, points, brush_radius) else {
        return;
    };
    let effective = match clip {
        Some(cl) => match bounds.intersect(&cl) {
            Some(i) => i,
            None => return,
        },
        None => bounds,
    };
    let x0 = (effective.x - origin.x).clamp(0, width as i32);
    let y0 = (effective.y - origin.y).clamp(0, height as i32);
    let x1 = (effective.right() - origin.x).clamp(x0, width as i32);
    let y1 = (effective.bottom() - origin.y).clamp(y0, height as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let cell = (strength as i32).clamp(6, 28);
    let r = brush_radius.max(4.0);
    let r2 = r * r;

    let point_in_cutout = |gx: i32, gy: i32| -> bool {
        let p = PhysicalPoint::new(gx, gy);
        for c in cutouts {
            match c {
                MosaicCutout::Rect(cr) => {
                    if cr.contains(p) {
                        return true;
                    }
                }
                MosaicCutout::Brush {
                    points: cpts,
                    radius: cr,
                } => {
                    let cr2 = cr * cr;
                    if cpts.len() == 1 {
                        let dx = (gx - cpts[0].x) as f32;
                        let dy = (gy - cpts[0].y) as f32;
                        if dx * dx + dy * dy <= cr2 {
                            return true;
                        }
                    } else if cpts
                        .windows(2)
                        .any(|w| dist_to_segment(p, w[0], w[1]) <= *cr)
                    {
                        return true;
                    }
                }
            }
        }
        false
    };

    let point_in_brush = |gx: i32, gy: i32| -> bool {
        if points.len() == 1 {
            let dx = (gx - points[0].x) as f32;
            let dy = (gy - points[0].y) as f32;
            return dx * dx + dy * dy <= r2;
        }
        let p = PhysicalPoint::new(gx, gy);
        points
            .windows(2)
            .any(|w| dist_to_segment(p, w[0], w[1]) <= r)
    };

    for py in y0..y1 {
        let gy = origin.y + py;
        for px in x0..x1 {
            let gx = origin.x + px;
            if mode == StrokeMode::Brush && !point_in_brush(gx, gy) {
                continue;
            }
            if !cutouts.is_empty() && point_in_cutout(gx, gy) {
                continue;
            }
            let c = match effect {
                MosaicEffect::Pixelate => {
                    let odd = (((gx - bounds.x).div_euclid(cell))
                        + ((gy - bounds.y).div_euclid(cell)))
                        & 1
                        != 0;
                    if odd {
                        Rgba::new(0xD8, 0xDF, 0xEA, 0xB8)
                    } else {
                        Rgba::new(0x94, 0xA3, 0xB8, 0xB8)
                    }
                }
                MosaicEffect::Blur => Rgba::new(0xCB, 0xD5, 0xE1, 0xB0),
            };
            put_pixel(bgra, width, height, px, py, c, 1.0, clip, origin);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fill_circle_clipped(
    bgra: &mut [u8],
    width: usize,
    height: usize,
    cx: f32,
    cy: f32,
    r: f32,
    c: Rgba,
    clip: Option<PhysicalRect>,
    origin: PhysicalPoint,
) {
    let x0 = (cx - r - 1.0).floor() as i32;
    let y0 = (cy - r - 1.0).floor() as i32;
    let x1 = (cx + r + 1.0).ceil() as i32;
    let y1 = (cy + r + 1.0).ceil() as i32;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let d = (px as f32 + 0.5 - cx).hypot(py as f32 + 0.5 - cy) - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                put_pixel(bgra, width, height, px, py, c, cov, clip, origin);
            }
        }
    }
}
