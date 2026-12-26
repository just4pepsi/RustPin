//! 矢量标注斜铺防截屏水印光栅化与旋转缓存。

use std::cell::RefCell;

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use crate::text::rasterize_text_mask;

struct CachedWatermarkTile {
    text: String,
    font_size: u32,
    angle_deg: i32,
    mask: Vec<u8>,
    width: usize,
    height: usize,
}

thread_local! {
    static WATERMARK_TILE_CACHE: RefCell<Option<CachedWatermarkTile>> = const { RefCell::new(None) };
}

fn rotate_mask_bilinear(
    mask: &[u8],
    mw: usize,
    mh: usize,
    angle_deg: i32,
) -> (Vec<u8>, usize, usize) {
    if angle_deg == 0 || mw == 0 || mh == 0 {
        return (mask.to_vec(), mw, mh);
    }
    let rad = (angle_deg as f32).to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();
    let w_f = mw as f32;
    let h_f = mh as f32;
    let out_w = ((w_f * cos_a.abs() + h_f * sin_a.abs()).ceil() as usize + 2).max(1);
    let out_h = ((w_f * sin_a.abs() + h_f * cos_a.abs()).ceil() as usize + 2).max(1);
    let src_cx = w_f * 0.5;
    let src_cy = h_f * 0.5;
    let dst_cx = out_w as f32 * 0.5;
    let dst_cy = out_h as f32 * 0.5;

    let mut out = vec![0u8; out_w * out_h];
    for dy in 0..out_h {
        let ry = dy as f32 + 0.5 - dst_cy;
        for dx in 0..out_w {
            let rx = dx as f32 + 0.5 - dst_cx;
            // 反向映射到源遮罩坐标并做双线性插值，保证倾斜中文/英文边缘无锯齿。
            let sx = rx * cos_a + ry * sin_a + src_cx - 0.5;
            let sy = -rx * sin_a + ry * cos_a + src_cy - 0.5;
            if sx < -1.0 || sy < -1.0 || sx >= w_f || sy >= h_f {
                continue;
            }
            let x0 = sx.floor() as i32;
            let y0 = sy.floor() as i32;
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let sample = |ix: i32, iy: i32| -> f32 {
                if ix >= 0 && iy >= 0 && (ix as usize) < mw && (iy as usize) < mh {
                    mask[iy as usize * mw + ix as usize] as f32
                } else {
                    0.0
                }
            };
            let v00 = sample(x0, y0);
            let v10 = sample(x0 + 1, y0);
            let v01 = sample(x0, y0 + 1);
            let v11 = sample(x0 + 1, y0 + 1);
            let top = v00 + (v10 - v00) * fx;
            let bot = v01 + (v11 - v01) * fx;
            let val = (top + (bot - top) * fy).round().clamp(0.0, 255.0) as u8;
            out[dy * out_w + dx] = val;
        }
    }
    (out, out_w, out_h)
}

/// 在目标选区（或导出全图）内按交错砖墙网格高效绘制倾斜平铺水印。
#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn draw_watermark_tile(
    text: &str,
    color: Rgba,
    font_size: u32,
    opacity: u8,
    angle_deg: i32,
    spacing: u32,
    offset_x: i32,
    offset_y: i32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
    watermark_origin: Option<PhysicalPoint>,
) {
    let trimmed = text.trim();
    if trimmed.is_empty() || opacity == 0 || width == 0 || height == 0 {
        return;
    }

    let area = clip.unwrap_or(PhysicalRect::new(
        origin.x,
        origin.y,
        width as u32,
        height as u32,
    ));
    let local_area = PhysicalRect::new(
        (area.x - origin.x).max(0),
        (area.y - origin.y).max(0),
        area.width,
        area.height,
    );
    let clip_x0 = local_area.x.clamp(0, width as i32);
    let clip_y0 = local_area.y.clamp(0, height as i32);
    let clip_x1 = (area.right() - origin.x).clamp(clip_x0, width as i32);
    let clip_y1 = (area.bottom() - origin.y).clamp(clip_y0, height as i32);
    if clip_x1 <= clip_x0 || clip_y1 <= clip_y0 {
        return;
    }

    WATERMARK_TILE_CACHE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let need_rebuild = match slot.as_ref() {
            Some(c) => c.text != trimmed || c.font_size != font_size || c.angle_deg != angle_deg,
            None => true,
        };
        if need_rebuild {
            let Some((raw_mask, mw, mh)) =
                rasterize_text_mask(trimmed, font_size as i32, true, false, false)
            else {
                return;
            };
            let (mask, tw, th) = rotate_mask_bilinear(&raw_mask, mw, mh, angle_deg);
            *slot = Some(CachedWatermarkTile {
                text: trimmed.to_string(),
                font_size,
                angle_deg,
                mask,
                width: tw,
                height: th,
            });
        }
        let Some(tile) = slot.as_ref() else {
            return;
        };

        let tw = tile.width as i32;
        let th = tile.height as i32;
        if tw <= 0 || th <= 0 {
            return;
        }
        let step_x = (tw + spacing as i32).max(tw + 24);
        let step_y = (th + ((spacing as f32 * 0.72).round() as i32)).max(th + 20);
        let alpha_scale = (opacity.clamp(1, 100) as u32 * color.a as u32) / 100;

        let anchor = watermark_origin.unwrap_or(PhysicalPoint::new(area.x, area.y));
        let base_x = anchor.x - origin.x + offset_x.rem_euclid(step_x) - step_x;
        let base_y = anchor.y - origin.y + offset_y.rem_euclid(step_y) - step_y;

        let mut row_idx = ((clip_y0 - base_y - th).div_euclid(step_y) + 1).max(0);
        let mut ty = base_y + row_idx * step_y;
        while ty < clip_y1 {
            let stagger = if row_idx % 2 != 0 { step_x / 2 } else { 0 };
            let row_x = base_x - stagger;
            let first_col = ((clip_x0 - row_x - tw).div_euclid(step_x) + 1).max(0);
            let mut tx = row_x + first_col * step_x;
            while tx < clip_x1 {
                let y_start = (clip_y0 - ty).max(0);
                let y_end = (clip_y1 - ty).min(th);
                let x_start = (clip_x0 - tx).max(0);
                let x_end = (clip_x1 - tx).min(tw);
                if x_end > x_start && y_end > y_start {
                    for my in y_start..y_end {
                        let dst_y = (ty + my) as usize;
                        let m_row = my as usize * tile.width;
                        let d_row = dst_y * width;
                        for mx in x_start..x_end {
                            let cov = tile.mask[m_row + mx as usize] as u32;
                            if cov == 0 {
                                continue;
                            }
                            let a = (cov * alpha_scale) / 255;
                            if a == 0 {
                                continue;
                            }
                            let inv = 255 - a;
                            let off = (d_row + (tx + mx) as usize) * 4;
                            bgra[off] = ((color.b as u32 * a + bgra[off] as u32 * inv) / 255) as u8;
                            bgra[off + 1] =
                                ((color.g as u32 * a + bgra[off + 1] as u32 * inv) / 255) as u8;
                            bgra[off + 2] =
                                ((color.r as u32 * a + bgra[off + 2] as u32 * inv) / 255) as u8;
                            bgra[off + 3] =
                                (a + (bgra[off + 3] as u32 * inv + 127) / 255).min(255) as u8;
                        }
                    }
                }
                tx += step_x;
            }
            ty += step_y;
            row_idx += 1;
        }
    });
}
