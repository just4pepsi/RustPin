//! 图像编辑器画布背景、点阵与高清晰度图像缩放重采样绘制。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use crate::render::Surface;

use super::super::state::ImageEditorDoc;
use super::cache::*;
use super::layout::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn viewport_opaque_rect(
    canvas_rc: PhysicalRect,
    surf_w: i32,
    surf_h: i32,
    sx: f32,
    sy: f32,
    sw: f32,
    sh: f32,
    zoom: f32,
    img_w: i32,
    img_h: i32,
) -> Option<PhysicalRect> {
    if img_w <= 0 || img_h <= 0 || sw <= 0.5 || sh <= 0.5 {
        return None;
    }
    let (x0, y0, x1, y1) = if (zoom - 1.0).abs() < 0.004 {
        let ix = sx.round() as i32;
        let iy = sy.round() as i32;
        (
            ix.max(canvas_rc.x).max(0),
            iy.max(canvas_rc.y).max(0),
            (ix + img_w).min(canvas_rc.right()).min(surf_w),
            (iy + img_h).min(canvas_rc.bottom()).min(surf_h),
        )
    } else {
        (
            (sx.floor() as i32).max(canvas_rc.x).max(0),
            (sy.floor() as i32).max(canvas_rc.y).max(0),
            (sx + sw)
                .ceil()
                .min(canvas_rc.right() as f32)
                .min(surf_w as f32) as i32,
            (sy + sh)
                .ceil()
                .min(canvas_rc.bottom() as f32)
                .min(surf_h as f32) as i32,
        )
    };
    if x1 <= x0 || y1 <= y0 {
        None
    } else {
        Some(PhysicalRect::new(
            x0,
            y0,
            (x1 - x0) as u32,
            (y1 - y0) as u32,
        ))
    }
}

pub(super) fn draw_dotted_grid(
    surface: &mut Surface<'_>,
    rc: PhysicalRect,
    skip: Option<PhysicalRect>,
    scale: f32,
) {
    let step = (14.0 * scale).round().max(10.0) as i32;
    let dot_sz = (1.6 * scale).round().clamp(1.0, 3.0) as i32;
    let x0 = rc.x + step / 2;
    let y0 = rc.y + step / 2;
    let mut y = y0;
    while y + dot_sz < rc.bottom() - 2 {
        let y_inside = skip.is_some_and(|s| y >= s.y && y + dot_sz <= s.bottom());
        let mut x = x0;
        while x + dot_sz < rc.right() - 2 {
            if y_inside {
                if let Some(s) = skip {
                    if x >= s.x && x + dot_sz <= s.right() {
                        let dist = s.right() - dot_sz - x;
                        let skip_cols = dist / step + 1;
                        x += skip_cols * step;
                        continue;
                    }
                }
            }
            surface.fill_rect(x, y, dot_sz, dot_sz, CANVAS_DOT);
            x += step;
        }
        y += step;
    }
}

pub(super) fn draw_image_shadow_clipped(
    surface: &mut Surface<'_>,
    img_rc: PhysicalRect,
    canvas_rc: PhysicalRect,
    opaque_img_vis: Option<PhysicalRect>,
) {
    for (expand, alpha) in [(5, 10u8), (2, 16u8), (1, 22u8)] {
        let sr = PhysicalRect::new(
            img_rc.x - expand,
            img_rc.y + 2 - expand / 2,
            img_rc.width.saturating_add((expand * 2) as u32),
            img_rc.height.saturating_add((expand * 2) as u32),
        );
        if let Some(vis) = sr.intersect(&canvas_rc) {
            let color = Rgba::new(0x0F, 0x17, 0x2A, alpha);
            if let Some(ov) = opaque_img_vis {
                for strip in rect_difference(vis, ov).into_iter().flatten() {
                    surface.fill_rect(
                        strip.x,
                        strip.y,
                        strip.width as i32,
                        strip.height as i32,
                        color,
                    );
                }
            } else {
                surface.fill_rect(vis.x, vis.y, vis.width as i32, vis.height as i32, color);
            }
        }
    }
}

#[inline]
fn avg4_bgra_u32(a0: u32, a1: u32, b0: u32, b1: u32) -> u32 {
    let rb = (((a0 & 0x00FF_00FF)
        + (a1 & 0x00FF_00FF)
        + (b0 & 0x00FF_00FF)
        + (b1 & 0x00FF_00FF)
        + 0x0002_0002)
        >> 2)
        & 0x00FF_00FF;
    let g = (((a0 & 0x0000_FF00)
        + (a1 & 0x0000_FF00)
        + (b0 & 0x0000_FF00)
        + (b1 & 0x0000_FF00)
        + 0x0000_0200)
        >> 2)
        & 0x0000_FF00;
    rb | g | 0xFF00_0000
}

#[inline]
fn lerp_bgra_u32(a: u32, b: u32, w: u32) -> u32 {
    let iw = 256 - w;
    let rb = (((a & 0x00FF_00FF) * iw + (b & 0x00FF_00FF) * w + 0x0080_0080) >> 8) & 0x00FF_00FF;
    let g = ((((a >> 8) & 0xFF) * iw + ((b >> 8) & 0xFF) * w + 128) >> 8) << 8;
    rb | g
}

/// 将指定屏幕矩形 `region` 内的缩放图像重采样写入 `dst_buf`（其坐标系原点位于 `buf_origin`）。
#[allow(clippy::too_many_arguments)]
fn resample_region_into(
    dst_buf: &mut [u8],
    dst_stride_px: usize,
    buf_origin: PhysicalPoint,
    region: PhysicalRect,
    doc: &ImageEditorDoc,
    tile: &mut AnnotationTileCache,
    luts: &mut ResampleLuts,
    sx: f32,
    sy: f32,
    zoom: f32,
) {
    let img_w = doc.width() as i32;
    let img_h = doc.height() as i32;
    let dst_x0 = region.x;
    let dst_y0 = region.y;
    let dst_x1 = region.right();
    let dst_y1 = region.bottom();
    if img_w <= 0 || img_h <= 0 || dst_x1 <= dst_x0 || dst_y1 <= dst_y0 {
        return;
    }

    let inv_zoom = 1.0 / zoom;
    let margin = if zoom < 0.996 {
        ((inv_zoom * 0.35).max(0.25).ceil() as i32 + 2).max(2)
    } else {
        2
    };
    let src_x0 = (((dst_x0 as f32 - sx) * inv_zoom).floor() as i32 - margin).clamp(0, img_w - 1);
    let src_y0 = (((dst_y0 as f32 - sy) * inv_zoom).floor() as i32 - margin).clamp(0, img_h - 1);
    let src_x1 =
        (((dst_x1 as f32 - sx) * inv_zoom).ceil() as i32 + margin).clamp(src_x0 + 1, img_w);
    let src_y1 =
        (((dst_y1 as f32 - sy) * inv_zoom).ceil() as i32 + margin).clamp(src_y0 + 1, img_h);
    let vis_src = PhysicalRect::new(
        src_x0,
        src_y0,
        (src_x1 - src_x0) as u32,
        (src_y1 - src_y0) as u32,
    );

    let (src_bgra, src_w, src_h, src_origin) = tile.ensure(doc, vis_src);
    let max_lx = (src_w as i32 - 1).max(0);
    let max_ly = (src_h as i32 - 1).max(0);
    let src_px = src_bgra.as_chunks::<4>().0;
    let dst_px = dst_buf.as_chunks_mut::<4>().0;
    let local_x0 = (dst_x0 - buf_origin.x) as usize;
    let span_w = (dst_x1 - dst_x0) as usize;

    if zoom < 0.996 {
        // 缩小视图：2×2 区域盒滤波 + X 轴预计算查找表 + SWAR u32 打包均值。
        let half_span = (inv_zoom * 0.35).max(0.25);
        luts.box_x.clear();
        luts.box_x.reserve(span_w);
        for px in dst_x0..dst_x1 {
            let cx = (px as f32 + 0.5 - sx) * inv_zoom - src_origin.x as f32;
            let x_a = (cx - half_span).floor().clamp(0.0, max_lx as f32) as usize;
            let x_b = (cx + half_span).floor().clamp(0.0, max_lx as f32) as usize;
            luts.box_x.push((x_a, x_b));
        }

        for py in dst_y0..dst_y1 {
            let cy = (py as f32 + 0.5 - sy) * inv_zoom - src_origin.y as f32;
            let y_a = (cy - half_span).floor().clamp(0.0, max_ly as f32) as usize;
            let y_b = (cy + half_span).floor().clamp(0.0, max_ly as f32) as usize;
            let row_a = &src_px[y_a * src_w..(y_a + 1) * src_w];
            let row_b = &src_px[y_b * src_w..(y_b + 1) * src_w];
            let dst_row_start = (py - buf_origin.y) as usize * dst_stride_px + local_x0;
            let dst_row = &mut dst_px[dst_row_start..dst_row_start + span_w];

            for (out_px, &(xa, xb)) in dst_row.iter_mut().zip(luts.box_x.iter()) {
                let a0 = u32::from_le_bytes(row_a[xa]);
                let a1 = u32::from_le_bytes(row_a[xb]);
                let b0 = u32::from_le_bytes(row_b[xa]);
                let b1 = u32::from_le_bytes(row_b[xb]);
                *out_px = avg4_bgra_u32(a0, a1, b0, b1).to_le_bytes();
            }
        }
    } else if zoom < 2.2 {
        // 中等放大（100%–220%）：可分离双线性插值 + X 轴预计算查找表 + SWAR u32。
        luts.bilinear_x.clear();
        luts.bilinear_x.reserve(span_w);
        for px in dst_x0..dst_x1 {
            let fx = ((px as f32 + 0.5 - sx) * inv_zoom - 0.5 - src_origin.x as f32)
                .clamp(0.0, max_lx as f32);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(max_lx as usize);
            let wx = ((fx - x0 as f32) * 256.0).round() as u32;
            luts.bilinear_x.push((x0, x1, wx));
        }

        for py in dst_y0..dst_y1 {
            let fy = ((py as f32 + 0.5 - sy) * inv_zoom - 0.5 - src_origin.y as f32)
                .clamp(0.0, max_ly as f32);
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(max_ly as usize);
            let wy = ((fy - y0 as f32) * 256.0).round() as u32;
            let row0 = &src_px[y0 * src_w..(y0 + 1) * src_w];
            let row1 = &src_px[y1 * src_w..(y1 + 1) * src_w];
            let dst_row_start = (py - buf_origin.y) as usize * dst_stride_px + local_x0;
            let dst_row = &mut dst_px[dst_row_start..dst_row_start + span_w];

            for (out_px, &(x0, x1, wx)) in dst_row.iter_mut().zip(luts.bilinear_x.iter()) {
                let top = lerp_bgra_u32(
                    u32::from_le_bytes(row0[x0]),
                    u32::from_le_bytes(row0[x1]),
                    wx,
                );
                let bot = lerp_bgra_u32(
                    u32::from_le_bytes(row1[x0]),
                    u32::from_le_bytes(row1[x1]),
                    wx,
                );
                *out_px = (lerp_bgra_u32(top, bot, wy) | 0xFF00_0000).to_le_bytes();
            }
        }
    } else {
        // 高倍放大（>= 220%）：保留清晰像素边界 + X 轴查找表加速拷贝。
        luts.nearest_x.clear();
        luts.nearest_x.reserve(span_w);
        for px in dst_x0..dst_x1 {
            let lx = (((px as f32 + 0.5 - sx) * inv_zoom).floor() as i32 - src_origin.x)
                .clamp(0, max_lx) as usize;
            luts.nearest_x.push(lx);
        }

        for py in dst_y0..dst_y1 {
            let ly = (((py as f32 + 0.5 - sy) * inv_zoom).floor() as i32 - src_origin.y)
                .clamp(0, max_ly) as usize;
            let s_row = &src_px[ly * src_w..(ly + 1) * src_w];
            let dst_row_start = (py - buf_origin.y) as usize * dst_stride_px + local_x0;
            let dst_row = &mut dst_px[dst_row_start..dst_row_start + span_w];

            for (out_px, &lx) in dst_row.iter_mut().zip(luts.nearest_x.iter()) {
                let p = s_row[lx];
                *out_px = [p[0], p[1], p[2], 255];
            }
        }
    }
}

fn copy_cached_viewport_to_surface(
    surface: &mut Surface<'_>,
    vc_bgra: &[u8],
    canvas_rc: PhysicalRect,
    dst_rect: PhysicalRect,
) {
    let vc_stride = canvas_rc.width as usize * 4;
    let surf_stride = surface.width() * 4;
    let dst_buf = surface.pixels_mut();
    let row_bytes = dst_rect.width as usize * 4;
    let local_x = (dst_rect.x - canvas_rc.x) as usize * 4;
    let dst_x = dst_rect.x as usize * 4;
    for py in dst_rect.y..dst_rect.bottom() {
        let src_off = (py - canvas_rc.y) as usize * vc_stride + local_x;
        let dst_off = py as usize * surf_stride + dst_x;
        dst_buf[dst_off..dst_off + row_bytes]
            .copy_from_slice(&vc_bgra[src_off..src_off + row_bytes]);
    }
}

/// 将可见区域内的原图/带标注合成图按当前缩放率高质量采样绘制到画布视口。
#[allow(clippy::too_many_arguments)]
pub(super) fn blit_viewport_image(
    surface: &mut Surface<'_>,
    doc: &ImageEditorDoc,
    cache: &mut CompositeCache,
    canvas_rc: PhysicalRect,
    sx: f32,
    sy: f32,
    sw: f32,
    sh: f32,
) {
    let img_w = doc.width() as i32;
    let img_h = doc.height() as i32;
    if img_w <= 0 || img_h <= 0 || sw <= 0.5 || sh <= 0.5 {
        return;
    }

    let zoom = doc.viewport.zoom;
    let surf_w = surface.width();
    let surf_h = surface.height();

    if (zoom - 1.0).abs() < 0.004 {
        // 100% 原尺寸：整行零插值直接拷贝，无需经过视口重采样缓存。
        let Some(dst_rect) = viewport_opaque_rect(
            canvas_rc,
            surf_w as i32,
            surf_h as i32,
            sx,
            sy,
            sw,
            sh,
            zoom,
            img_w,
            img_h,
        ) else {
            return;
        };
        let ix_base = sx.round() as i32;
        let iy_base = sy.round() as i32;
        let src_x0 = (dst_rect.x - ix_base).clamp(0, img_w - 1);
        let src_y0 = (dst_rect.y - iy_base).clamp(0, img_h - 1);
        let src_x1 = (dst_rect.right() - ix_base).clamp(src_x0 + 1, img_w);
        let src_y1 = (dst_rect.bottom() - iy_base).clamp(src_y0 + 1, img_h);
        let vis_src = PhysicalRect::new(
            src_x0,
            src_y0,
            (src_x1 - src_x0) as u32,
            (src_y1 - src_y0) as u32,
        );
        let (src_bgra, src_w, src_h, src_origin) = cache.tile.ensure(doc, vis_src);
        let dst_buf = surface.pixels_mut();
        for py in dst_rect.y..dst_rect.bottom() {
            let gy = py - iy_base;
            if gy < src_origin.y || gy >= src_origin.y + src_h as i32 {
                continue;
            }
            let ly = (gy - src_origin.y) as usize;
            let gx0 = (dst_rect.x - ix_base).max(src_origin.x);
            let gx1 = (dst_rect.right() - ix_base).min(src_origin.x + src_w as i32);
            if gx1 <= gx0 {
                continue;
            }
            let lx0 = (gx0 - src_origin.x) as usize;
            let px0 = (gx0 + ix_base) as usize;
            let count = (gx1 - gx0) as usize * 4;
            let s_off = (ly * src_w + lx0) * 4;
            let d_off = (py as usize * surf_w + px0) * 4;
            if s_off + count <= src_bgra.len() && d_off + count <= dst_buf.len() {
                dst_buf[d_off..d_off + count].copy_from_slice(&src_bgra[s_off..s_off + count]);
            }
        }
        return;
    }

    let Some(dst_rect) = viewport_opaque_rect(
        canvas_rc,
        surf_w as i32,
        surf_h as i32,
        sx,
        sy,
        sw,
        sh,
        zoom,
        img_w,
        img_h,
    ) else {
        return;
    };

    let fp_opt = doc
        .canvas
        .has_renderables()
        .then(|| doc.canvas.render_fingerprint());
    let zoom_bits = zoom.to_bits();
    let vc_w = canvas_rc.width as usize;
    let vc_h = canvas_rc.height as usize;
    let vc_bytes = vc_w * vc_h * 4;
    let buf_origin = PhysicalPoint::new(canvas_rc.x, canvas_rc.y);

    let CompositeCache {
        tile,
        viewport: vc,
        luts,
    } = cache;

    let key_matches = vc.valid
        && vc.frame_epoch == doc.frame_epoch
        && vc.canvas_fp == fp_opt
        && vc.zoom_bits == zoom_bits
        && vc.canvas_rect == canvas_rc
        && vc.bgra.len() == vc_bytes;

    if key_matches
        && (vc.sx - sx).abs() < 1e-4
        && (vc.sy - sy).abs() < 1e-4
        && vc.img_vis == dst_rect
    {
        copy_cached_viewport_to_surface(surface, &vc.bgra, canvas_rc, dst_rect);
        return;
    }

    let dx_f = sx - vc.sx;
    let dy_f = sy - vc.sy;
    let dx = dx_f.round() as i32;
    let dy = dy_f.round() as i32;
    let can_scroll_shift =
        key_matches && (dx_f - dx as f32).abs() < 1e-4 && (dy_f - dy as f32).abs() < 1e-4;

    if can_scroll_shift {
        if let Some(keep) = vc.img_vis.translated(dx, dy).intersect(&dst_rect) {
            // 原地按平移方向搬移重合区域（向下移逆序、向上移正序），再仅重采样新露出边缘细条。
            let stride = vc_w * 4;
            let row_bytes = keep.width as usize * 4;
            let src_x_off = (keep.x - dx - canvas_rc.x) as usize * 4;
            let dst_x_off = (keep.x - canvas_rc.x) as usize * 4;
            let rows = keep.height as usize;
            if dy > 0 {
                for r in (0..rows).rev() {
                    let dst_y = (keep.y - canvas_rc.y) as usize + r;
                    let src_y = (keep.y - dy - canvas_rc.y) as usize + r;
                    let s_off = src_y * stride + src_x_off;
                    let d_off = dst_y * stride + dst_x_off;
                    vc.bgra.copy_within(s_off..s_off + row_bytes, d_off);
                }
            } else {
                for r in 0..rows {
                    let dst_y = (keep.y - canvas_rc.y) as usize + r;
                    let src_y = (keep.y - dy - canvas_rc.y) as usize + r;
                    let s_off = src_y * stride + src_x_off;
                    let d_off = dst_y * stride + dst_x_off;
                    vc.bgra.copy_within(s_off..s_off + row_bytes, d_off);
                }
            }

            for strip in rect_difference(dst_rect, keep).into_iter().flatten() {
                resample_region_into(
                    &mut vc.bgra,
                    vc_w,
                    buf_origin,
                    strip,
                    doc,
                    tile,
                    luts,
                    sx,
                    sy,
                    zoom,
                );
            }
            vc.sx = sx;
            vc.sy = sy;
            vc.img_vis = dst_rect;
            copy_cached_viewport_to_surface(surface, &vc.bgra, canvas_rc, dst_rect);
            return;
        }
    }

    if vc.bgra.len() != vc_bytes {
        vc.bgra.resize(vc_bytes, 0);
    }
    resample_region_into(
        &mut vc.bgra,
        vc_w,
        buf_origin,
        dst_rect,
        doc,
        tile,
        luts,
        sx,
        sy,
        zoom,
    );
    vc.valid = true;
    vc.frame_epoch = doc.frame_epoch;
    vc.canvas_fp = fp_opt;
    vc.zoom_bits = zoom_bits;
    vc.canvas_rect = canvas_rc;
    vc.sx = sx;
    vc.sy = sy;
    vc.img_vis = dst_rect;
    copy_cached_viewport_to_surface(surface, &vc.bgra, canvas_rc, dst_rect);
}
