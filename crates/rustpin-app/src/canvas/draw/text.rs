//! DirectWrite 灰度遮罩文字标签、圆形平滑描边与像素混合辅助。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use crate::text::{rasterize_text_mask, rasterize_text_mask_wrapped};

use super::super::{text_inner_wrap_width, TEXT_BOX_PAD_X, TEXT_BOX_PAD_Y, WHITE};

#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn draw_text_label(
    pos: PhysicalPoint,
    max_width: u32,
    text: &str,
    color: Rgba,
    font_size: u32,
    font_family: &str,
    bold: bool,
    italic: bool,
    outline: bool,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    if text.is_empty() {
        return;
    }
    let inner_max = text_inner_wrap_width(max_width);
    let Some((mask, mw, mh, off_x, off_y)) = rasterize_text_mask_wrapped(
        text,
        font_size as i32,
        font_family,
        bold,
        italic,
        Some(inner_max),
        false,
    ) else {
        return;
    };
    let lx = pos.x + TEXT_BOX_PAD_X - origin.x - off_x;
    let ly = pos.y + TEXT_BOX_PAD_Y - origin.y - off_y;

    if outline {
        let halo = if color == WHITE {
            Rgba::new(0x18, 0x1A, 0x20, 0xCC)
        } else {
            Rgba::new(0xFF, 0xFF, 0xFF, 0xDC)
        };
        let radius = ((font_size as f32 * 0.065).round() as i32).clamp(1, 4);
        let (halo_mask, hw, hh) = dilate_circular_mask(&mask, mw, mh, radius);
        blit_mask(
            &halo_mask,
            hw,
            hh,
            lx - radius,
            ly - radius,
            halo,
            bgra,
            width,
            height,
            clip,
            origin,
        );
    }
    blit_mask(
        &mask, mw, mh, lx, ly, color, bgra, width, height, clip, origin,
    );
}

/// 生成单次均匀的圆形膨胀描边遮罩，避免 4 方向叠加导致的重影与大字号断边。
fn dilate_circular_mask(mask: &[u8], mw: usize, mh: usize, radius: i32) -> (Vec<u8>, usize, usize) {
    let r = radius.max(1) as usize;
    let ow = mw + r * 2;
    let oh = mh + r * 2;
    let mut out = vec![0u8; ow * oh];
    let rf = radius as f32;
    let mut kernel: Vec<(i32, i32, f32)> = Vec::new();
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            if d <= rf + 0.35 {
                let w = ((rf + 0.35 - d) / 0.85).clamp(0.0, 1.0);
                kernel.push((dx, dy, w));
            }
        }
    }

    for sy in 0..mh {
        let row = sy * mw;
        for sx in 0..mw {
            let src = mask[row + sx];
            if src == 0 {
                continue;
            }
            let cx = sx as i32 + radius;
            let cy = sy as i32 + radius;
            for &(dx, dy, w) in &kernel {
                let val = ((src as f32 * w).round() as u32).min(255) as u8;
                let idx = (cy + dy) as usize * ow + (cx + dx) as usize;
                if val > out[idx] {
                    out[idx] = val;
                }
            }
        }
    }
    (out, ow, oh)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn draw_centered_gdi_text(
    center: PhysicalPoint,
    text: &str,
    circle_size: u32,
    color: Rgba,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let char_count = text.chars().count().max(1) as f32;
    let font_px = ((circle_size as f32 * 0.56) / (1.0 + (char_count - 1.0) * 0.32))
        .round()
        .clamp(11.0, 48.0) as i32;
    let Some((mask, mw, mh)) = rasterize_text_mask(text, font_px, true, false, true) else {
        return;
    };
    let lx = center.x - origin.x - mw as i32 / 2;
    let ly = center.y - origin.y - mh as i32 / 2;
    blit_mask(
        &mask, mw, mh, lx, ly, color, bgra, width, height, clip, origin,
    );
}

#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn blit_mask(
    mask: &[u8],
    mw: usize,
    mh: usize,
    lx: i32,
    ly: i32,
    color: Rgba,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    clip: Option<PhysicalRect>,
    origin: PhysicalPoint,
) {
    for y in 0..mh {
        for x in 0..mw {
            let alpha = mask[y * mw + x];
            if alpha > 0 {
                put_pixel(
                    bgra,
                    width,
                    height,
                    lx + x as i32,
                    ly + y as i32,
                    color,
                    alpha as f32 / 255.0,
                    clip,
                    origin,
                );
            }
        }
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
pub(in crate::canvas) fn put_pixel(
    bgra: &mut [u8],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    c: Rgba,
    alpha_scale: f32,
    clip: Option<PhysicalRect>,
    origin: PhysicalPoint,
) {
    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
        return;
    }
    if let Some(cl) = clip {
        if !cl.contains(PhysicalPoint::new(origin.x + x, origin.y + y)) {
            return;
        }
    }
    let a = ((c.a as f32) * alpha_scale).round().clamp(0.0, 255.0) as u32;
    if a == 0 {
        return;
    }
    let idx = (y as usize * width + x as usize) * 4;
    if a == 255 {
        bgra[idx] = c.b;
        bgra[idx + 1] = c.g;
        bgra[idx + 2] = c.r;
        bgra[idx + 3] = 255;
    } else {
        let inv = 255 - a;
        bgra[idx] = ((c.b as u32 * a + bgra[idx] as u32 * inv) / 255) as u8;
        bgra[idx + 1] = ((c.g as u32 * a + bgra[idx + 1] as u32 * inv) / 255) as u8;
        bgra[idx + 2] = ((c.r as u32 * a + bgra[idx + 2] as u32 * inv) / 255) as u8;
        bgra[idx + 3] = (a + (bgra[idx + 3] as u32 * inv + 127) / 255).min(255) as u8;
    }
}
