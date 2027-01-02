//! 聚光灯（局部高亮并集镂空遮罩）与荧光笔（正片叠底 / 常规半透明无接缝涂抹）光栅化辅助。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use super::super::{BlendMode, ShapeKind, StrokeMode};
use super::shapes::{draw_ellipse, draw_shape_rect};

/// 单个聚光灯孔洞的几何描述。
#[derive(Debug, Clone, Copy)]
pub(in crate::canvas) struct SpotlightHole {
    pub kind: ShapeKind,
    pub rect: PhysicalRect,
    pub corner_radius: f32,
}

/// 单个聚光灯可选描边描述。
#[derive(Debug, Clone, Copy)]
pub(in crate::canvas) struct SpotlightOutline {
    pub kind: ShapeKind,
    pub rect: PhysicalRect,
    pub corner_radius: f32,
    pub thickness: f32,
    pub color: Rgba,
}

/// 计算点 `(px + 0.5, py + 0.5)`（本地坐标）相对聚光灯孔洞的有向距离（孔洞内部 `< 0`，外部 `> 0`）。
#[inline]
fn hole_sdf(hole: SpotlightHole, px: f32, py: f32, origin: PhysicalPoint) -> f32 {
    let hw = hole.rect.width as f32 * 0.5;
    let hh = hole.rect.height as f32 * 0.5;
    if hw <= 0.5 || hh <= 0.5 {
        return 1e6;
    }
    let cx = (hole.rect.x - origin.x) as f32 + hw;
    let cy = (hole.rect.y - origin.y) as f32 + hh;
    match hole.kind {
        ShapeKind::Rect => {
            let r = hole.corner_radius.min(hw.min(hh)).max(0.0);
            let dx = (px - cx).abs() - (hw - r);
            let dy = (py - cy).abs() - (hh - r);
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
        }
        ShapeKind::Ellipse => {
            let nx = (px - cx) / hw;
            let ny = (py - cy) / hh;
            let norm = nx.hypot(ny);
            if norm < 1e-5 {
                return -hw.min(hh);
            }
            let gx = nx / hw;
            let gy = ny / hh;
            (norm - 1.0) / gx.hypot(gy)
        }
    }
}

/// 在 `clip`（未指定时为整帧缓冲）内渲染多聚光灯并集镂空黑色压暗遮罩。
///
/// 多个聚光灯通过取最小外部覆盖度求并集，保证彼此绝不互相压暗。
#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn draw_spotlight_mask(
    holes: &[SpotlightHole],
    opacity: u8,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
    transparent_layer: bool,
) {
    if holes.is_empty() || width == 0 || height == 0 {
        return;
    }
    let alpha = (opacity.clamp(1, 100) as f32) / 100.0;
    let (x0, y0, x1, y1) = if let Some(cl) = clip {
        let lx0 = (cl.x - origin.x).clamp(0, width as i32);
        let ly0 = (cl.y - origin.y).clamp(0, height as i32);
        let lx1 = (cl.right() - origin.x).clamp(lx0, width as i32);
        let ly1 = (cl.bottom() - origin.y).clamp(ly0, height as i32);
        (lx0, ly0, lx1, ly1)
    } else {
        (0, 0, width as i32, height as i32)
    };
    if x1 <= x0 || y1 <= y0 {
        return;
    }

    let stride = width * 4;
    for py in y0..y1 {
        let fy = py as f32 + 0.5;
        let row = py as usize * stride;
        for px in x0..x1 {
            let fx = px as f32 + 0.5;
            // 最小孔洞外部覆盖度即所有孔洞的并集补集。
            let mut min_outside = 1.0f32;
            for &hole in holes {
                let d = hole_sdf(hole, fx, fy, origin);
                let out_cov = (d + 0.5).clamp(0.0, 1.0);
                if out_cov < min_outside {
                    min_outside = out_cov;
                    if min_outside <= 0.0 {
                        break;
                    }
                }
            }
            let a = min_outside * alpha;
            if a <= 0.001 {
                continue;
            }
            let off = row + px as usize * 4;
            if transparent_layer {
                // 预乘 BGRA 透明浮窗：黑色压暗层叠加。
                let inv = 1.0 - a;
                let dst_a = bgra[off + 3] as f32 / 255.0;
                let out_a = a + dst_a * inv;
                bgra[off] = (bgra[off] as f32 * inv).round().clamp(0.0, 255.0) as u8;
                bgra[off + 1] = (bgra[off + 1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
                bgra[off + 2] = (bgra[off + 2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
                bgra[off + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
            } else {
                let inv = 1.0 - a;
                bgra[off] = (bgra[off] as f32 * inv).round().clamp(0.0, 255.0) as u8;
                bgra[off + 1] = (bgra[off + 1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
                bgra[off + 2] = (bgra[off + 2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
                bgra[off + 3] = 255;
            }
        }
    }
}

/// 在聚光灯压暗遮罩之上绘制勾选了「描边」的孔洞边框。
pub(in crate::canvas) fn draw_spotlight_outlines(
    outlines: &[SpotlightOutline],
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    for &o in outlines {
        match o.kind {
            ShapeKind::Rect => draw_shape_rect(
                o.rect,
                o.color,
                o.thickness,
                super::super::LineStyle::Solid,
                false,
                o.corner_radius,
                bgra,
                width,
                height,
                origin,
                clip,
            ),
            ShapeKind::Ellipse => draw_ellipse(
                o.rect,
                o.color,
                o.thickness,
                super::super::LineStyle::Solid,
                false,
                bgra,
                width,
                height,
                origin,
                clip,
            ),
        }
    }
}

#[inline]
fn blend_pixel_mode(
    bgra: &mut [u8],
    off: usize,
    color: Rgba,
    a: f32,
    blend: BlendMode,
    transparent_layer: bool,
) {
    if a <= 0.001 {
        return;
    }
    let db = bgra[off] as f32;
    let dg = bgra[off + 1] as f32;
    let dr = bgra[off + 2] as f32;
    let sb = color.b as f32;
    let sg = color.g as f32;
    let sr = color.r as f32;

    if transparent_layer && bgra[off + 3] == 0 {
        let out_a = (a * 255.0).round().clamp(0.0, 255.0) as u8;
        bgra[off] = (sb * a).round().clamp(0.0, 255.0) as u8;
        bgra[off + 1] = (sg * a).round().clamp(0.0, 255.0) as u8;
        bgra[off + 2] = (sr * a).round().clamp(0.0, 255.0) as u8;
        bgra[off + 3] = out_a;
        return;
    }

    match blend {
        BlendMode::Multiply => {
            // 正片叠底：dst * src / 255，按覆盖度 a 与原像素插值，白底高亮、黑字保持纯黑锐利。
            let mb = (db * sb) / 255.0;
            let mg = (dg * sg) / 255.0;
            let mr = (dr * sr) / 255.0;
            bgra[off] = (db + (mb - db) * a).round().clamp(0.0, 255.0) as u8;
            bgra[off + 1] = (dg + (mg - dg) * a).round().clamp(0.0, 255.0) as u8;
            bgra[off + 2] = (dr + (mr - dr) * a).round().clamp(0.0, 255.0) as u8;
            if !transparent_layer {
                bgra[off + 3] = 255;
            }
        }
        BlendMode::Normal => {
            let inv = 1.0 - a;
            bgra[off] = (db * inv + sb * a).round().clamp(0.0, 255.0) as u8;
            bgra[off + 1] = (dg * inv + sg * a).round().clamp(0.0, 255.0) as u8;
            bgra[off + 2] = (dr * inv + sr * a).round().clamp(0.0, 255.0) as u8;
            if transparent_layer {
                let da = bgra[off + 3] as f32 / 255.0;
                bgra[off + 3] = ((a + da * inv) * 255.0).round().clamp(0.0, 255.0) as u8;
            } else {
                bgra[off + 3] = 255;
            }
        }
    }
}

/// 点到线段的精确距离。
#[inline]
fn dist_point_to_seg(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let len_sq = abx * abx + aby * aby;
    if len_sq < 1e-6 {
        return (px - ax).hypot(py - ay);
    }
    let t = (((px - ax) * abx + (py - ay) * aby) / len_sq).clamp(0.0, 1.0);
    let cx = ax + abx * t;
    let cy = ay + aby * t;
    (px - cx).hypot(py - cy)
}

/// 渲染单笔荧光笔（矩形高亮块或自由涂抹），按每像素最小距离一次性混合，避免折线接头重复叠加变深。
#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn draw_highlighter(
    mode: StrokeMode,
    rect: PhysicalRect,
    points: &[PhysicalPoint],
    color: Rgba,
    thickness: f32,
    blend: BlendMode,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
    transparent_layer: bool,
) {
    if width == 0 || height == 0 {
        return;
    }
    let base_alpha = match blend {
        BlendMode::Multiply => color.a as f32 / 255.0,
        // 常规模式下若用户未手动调低 alpha，使用 40% 半透明确保底图文字可读。
        BlendMode::Normal => {
            if color.a == 255 {
                0.40
            } else {
                color.a as f32 / 255.0
            }
        }
    };

    let (cl_x0, cl_y0, cl_x1, cl_y1) = if let Some(cl) = clip {
        let lx0 = (cl.x - origin.x).clamp(0, width as i32);
        let ly0 = (cl.y - origin.y).clamp(0, height as i32);
        let lx1 = (cl.right() - origin.x).clamp(lx0, width as i32);
        let ly1 = (cl.bottom() - origin.y).clamp(ly0, height as i32);
        (lx0, ly0, lx1, ly1)
    } else {
        (0, 0, width as i32, height as i32)
    };
    let stride = width * 4;

    match mode {
        StrokeMode::Rect => {
            if rect.width == 0 || rect.height == 0 {
                return;
            }
            let x0 = (rect.x - origin.x).max(cl_x0);
            let y0 = (rect.y - origin.y).max(cl_y0);
            let x1 = (rect.right() - origin.x).min(cl_x1);
            let y1 = (rect.bottom() - origin.y).min(cl_y1);
            for py in y0..y1 {
                let row = py as usize * stride;
                for px in x0..x1 {
                    blend_pixel_mode(
                        bgra,
                        row + px as usize * 4,
                        color,
                        base_alpha,
                        blend,
                        transparent_layer,
                    );
                }
            }
        }
        StrokeMode::Brush => {
            if points.is_empty() {
                return;
            }
            let radius = (thickness * 0.5).max(1.0);
            let pad = radius.ceil() as i32 + 2;
            let (mut min_x, mut min_y, mut max_x, mut max_y) =
                (points[0].x, points[0].y, points[0].x, points[0].y);
            for p in &points[1..] {
                min_x = min_x.min(p.x);
                min_y = min_y.min(p.y);
                max_x = max_x.max(p.x);
                max_y = max_y.max(p.y);
            }
            let x0 = (min_x - origin.x - pad).max(cl_x0);
            let y0 = (min_y - origin.y - pad).max(cl_y0);
            let x1 = (max_x - origin.x + pad + 1).min(cl_x1);
            let y1 = (max_y - origin.y + pad + 1).min(cl_y1);
            if x1 <= x0 || y1 <= y0 {
                return;
            }
            let local_pts: Vec<(f32, f32)> = points
                .iter()
                .map(|p| ((p.x - origin.x) as f32 + 0.5, (p.y - origin.y) as f32 + 0.5))
                .collect();

            for py in y0..y1 {
                let fy = py as f32 + 0.5;
                let row = py as usize * stride;
                for px in x0..x1 {
                    let fx = px as f32 + 0.5;
                    let mut min_d = f32::INFINITY;
                    if local_pts.len() == 1 {
                        min_d = (fx - local_pts[0].0).hypot(fy - local_pts[0].1);
                    } else {
                        for seg in local_pts.windows(2) {
                            let d =
                                dist_point_to_seg(fx, fy, seg[0].0, seg[0].1, seg[1].0, seg[1].1);
                            if d < min_d {
                                min_d = d;
                                if min_d <= radius - 0.5 {
                                    break;
                                }
                            }
                        }
                    }
                    let cov = (radius + 0.5 - min_d).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        blend_pixel_mode(
                            bgra,
                            row + px as usize * 4,
                            color,
                            base_alpha * cov,
                            blend,
                            transparent_layer,
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_bgra(w: usize, h: usize, r: u8, g: u8, b: u8) -> Vec<u8> {
        let mut buf = vec![0u8; w * h * 4];
        for px in buf.as_chunks_mut::<4>().0 {
            *px = [b, g, r, 255];
        }
        buf
    }

    fn px_rgb(buf: &[u8], w: usize, x: usize, y: usize) -> (u8, u8, u8) {
        let off = (y * w + x) * 4;
        (buf[off + 2], buf[off + 1], buf[off])
    }

    #[test]
    fn multiple_spotlights_union_without_darkening_each_other() {
        let (w, h) = (40usize, 20usize);
        let mut bgra = solid_bgra(w, h, 200, 200, 200);
        let holes = [
            SpotlightHole {
                kind: ShapeKind::Rect,
                rect: PhysicalRect::new(2, 2, 12, 12),
                corner_radius: 0.0,
            },
            SpotlightHole {
                kind: ShapeKind::Rect,
                rect: PhysicalRect::new(22, 2, 12, 12),
                corner_radius: 0.0,
            },
        ];
        draw_spotlight_mask(
            &holes,
            70,
            &mut bgra,
            w,
            h,
            PhysicalPoint::new(0, 0),
            None,
            false,
        );
        // 两个聚光灯内部都应保持原亮 200，不会互相压暗。
        assert_eq!(px_rgb(&bgra, w, 8, 8), (200, 200, 200));
        assert_eq!(px_rgb(&bgra, w, 28, 8), (200, 200, 200));
        // 外部区域按 70% 不透明度压暗为 200 * 0.3 = 60。
        assert_eq!(px_rgb(&bgra, w, 18, 10), (60, 60, 60));
    }

    #[test]
    fn highlighter_multiply_keeps_black_text_and_tints_white() {
        let (w, h) = (20usize, 20usize);
        let mut bgra = solid_bgra(w, h, 255, 255, 255);
        // 在 (10, 10) 放置一个纯黑文字像素。
        let black_off = (10 * w + 10) * 4;
        bgra[black_off..black_off + 4].copy_from_slice(&[0, 0, 0, 255]);

        let yellow = Rgba::new(255, 242, 0, 255);
        // 故意重复覆盖同一条路径，验证不会产生自叠加深色斑。
        let pts = [
            PhysicalPoint::new(4, 10),
            PhysicalPoint::new(16, 10),
            PhysicalPoint::new(4, 10),
        ];
        draw_highlighter(
            StrokeMode::Brush,
            PhysicalRect::default(),
            &pts,
            yellow,
            10.0,
            BlendMode::Multiply,
            &mut bgra,
            w,
            h,
            PhysicalPoint::new(0, 0),
            None,
            false,
        );
        // 白底被正片叠底染为纯荧光黄，黑字保持纯黑。
        assert_eq!(px_rgb(&bgra, w, 6, 10), (255, 242, 0));
        assert_eq!(px_rgb(&bgra, w, 10, 10), (0, 0, 0));
        assert_eq!(px_rgb(&bgra, w, 14, 10), (255, 242, 0));
    }
}
