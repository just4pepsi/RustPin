//! 贴图卡片边框/圆角/光晕预乘合成、旋转翻转与文本/色卡生成。

use rustpin_core::{CapturedFrame, PhysicalRect, Rgba};

use super::{PinChromeMetrics, PinPrefs};
use crate::theme::{FLOATING_BG, TEXT_HINT, TEXT_SECONDARY, TOOLBAR_ICON};

pub(crate) fn rotate_frame_cw(frame: &CapturedFrame) -> Option<CapturedFrame> {
    let w = frame.width() as usize;
    let h = frame.height() as usize;
    let mut rotated = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let src = (y * w + x) * 4;
            let dst_x = h - 1 - y;
            let dst_y = x;
            let dst = (dst_y * h + dst_x) * 4;
            rotated[dst..dst + 4].copy_from_slice(&frame.bgra[src..src + 4]);
        }
    }
    let bounds = PhysicalRect::new(frame.bounds.x, frame.bounds.y, h as u32, w as u32);
    CapturedFrame::new(bounds, rotated).ok()
}

pub(crate) fn rotate_frame_ccw(frame: &CapturedFrame) -> Option<CapturedFrame> {
    let w = frame.width() as usize;
    let h = frame.height() as usize;
    let mut rotated = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let src = (y * w + x) * 4;
            let dst_x = y;
            let dst_y = w - 1 - x;
            let dst = (dst_y * h + dst_x) * 4;
            rotated[dst..dst + 4].copy_from_slice(&frame.bgra[src..src + 4]);
        }
    }
    let bounds = PhysicalRect::new(frame.bounds.x, frame.bounds.y, h as u32, w as u32);
    CapturedFrame::new(bounds, rotated).ok()
}

pub(crate) fn flip_frame_horizontal(frame: &mut CapturedFrame) {
    let w = frame.width() as usize;
    let h = frame.height() as usize;
    for y in 0..h {
        let row = &mut frame.bgra[y * w * 4..(y + 1) * w * 4];
        let pixels = row.as_chunks_mut::<4>().0;
        pixels.reverse();
    }
}

pub(crate) fn flip_frame_vertical(frame: &mut CapturedFrame) {
    let stride = frame.width() as usize * 4;
    let h = frame.height() as usize;
    for y in 0..(h / 2) {
        let top = y * stride;
        let bot = (h - 1 - y) * stride;
        let (head, tail) = frame.bgra.split_at_mut(bot);
        head[top..top + stride].swap_with_slice(&mut tail[..stride]);
    }
}

/// 合成贴图边框、圆角和光晕的预乘 BGRA 图像。
pub(crate) fn compose_pin_card_premul(
    frame: &CapturedFrame,
    img_w: i32,
    img_h: i32,
    prefs: PinPrefs,
    topmost: bool,
    hovered: bool,
) -> (i32, i32, Vec<u8>) {
    let m = PinChromeMetrics::for_prefs(prefs);
    let win_w = m.total_w(img_w);
    let win_h = m.total_h(img_h);
    let w_usize = win_w as usize;
    let h_usize = win_h as usize;
    let mut buf = vec![0u8; w_usize * h_usize * 4];

    let zoom_scale = img_w.max(1) as f32 / frame.width().max(1) as f32;
    let inner_r = (m.inner_radius * zoom_scale).min((img_w.min(img_h) as f32 * 0.5).max(0.0));
    let card_r = if inner_r > 0.0 {
        inner_r + m.mat_pad as f32
    } else {
        m.card_radius
    };

    let card_x = m.shadow_x;
    let card_y = m.shadow_top;
    let card_w = img_w + m.mat_pad * 2;
    let card_h = img_h + m.mat_pad * 2;
    let card_cx = card_x as f32 + card_w as f32 * 0.5;
    let card_cy = card_y as f32 + card_h as f32 * 0.5;
    let card_hx = (card_w as f32 * 0.5 - card_r).max(0.0);
    let card_hy = (card_h as f32 * 0.5 - card_r).max(0.0);

    let img_x = m.img_offset_x();
    let img_y = m.img_offset_y();

    let accent_color = prefs.border_color.unwrap_or_else(crate::theme::accent);
    let hover_color = Rgba::new(
        accent_color.r.saturating_add(24),
        accent_color.g.saturating_add(24),
        accent_color.b.saturating_add(24),
        255,
    );
    let has_border = m.mat_pad > 0;
    let use_accent_glow = prefs.elevated_card && topmost;
    let (border, border_alpha) = if !has_border {
        (accent_color, 0.0f32)
    } else if hovered {
        (hover_color, 0.98)
    } else if use_accent_glow || prefs.border_color.is_some() {
        (accent_color, 0.96)
    } else if topmost {
        (TEXT_HINT, 0.80)
    } else {
        (TEXT_SECONDARY, 0.72)
    };

    let (glow, glow_peak, glow_sigma) = if use_accent_glow {
        if hovered {
            (hover_color, 0.58, 5.1)
        } else {
            (accent_color, 0.45, 4.7)
        }
    } else if prefs.elevated_card {
        (FLOATING_BG, 0.28, 4.8)
    } else {
        (TOOLBAR_ICON, 0.20, 3.4)
    };
    let dark_ambient_peak = if use_accent_glow { 0.14f32 } else { 0.0f32 };
    let skip_pad = inner_r.ceil() as i32 + 1;

    for py in 0..win_h {
        let fy = py as f32 + 0.5;
        let dy_card = (fy - card_cy).abs() - card_hy;
        let dy_amb = (fy - (card_cy + 1.5)).abs() - card_hy;
        let row_off = py as usize * w_usize;
        let in_img_y = py >= img_y && py < img_y + img_h;
        let in_core_y = inner_r <= 0.0 || (py >= img_y + skip_pad && py < img_y + img_h - skip_pad);

        for px in 0..win_w {
            if in_img_y && px >= img_x && px < img_x + img_w {
                let in_core_x =
                    inner_r <= 0.0 || (px >= img_x + skip_pad && px < img_x + img_w - skip_pad);
                if in_core_y || in_core_x {
                    continue;
                }
            }
            let fx = px as f32 + 0.5;
            let dx_card = (fx - card_cx).abs() - card_hx;
            let d_card = sd_rounded_box(dx_card, dy_card, card_r);
            let card_cov = (0.5 - d_card).clamp(0.0, 1.0);

            let mut dst_r = 0.0f32;
            let mut dst_g = 0.0f32;
            let mut dst_b = 0.0f32;
            let mut dst_a = 0.0f32;

            if card_cov < 1.0 {
                let d_out = d_card.max(0.0);
                if dark_ambient_peak > 0.0 {
                    let d_amb = sd_rounded_box(dx_card, dy_amb, card_r).max(0.0);
                    let aa = dark_ambient_peak * (-(d_amb / 4.2).powf(1.6)).exp();
                    if aa > 0.002 {
                        dst_r = f32::from(FLOATING_BG.r) * aa;
                        dst_g = f32::from(FLOATING_BG.g) * aa;
                        dst_b = f32::from(FLOATING_BG.b) * aa;
                        dst_a = aa;
                    }
                }
                let ga = glow_peak * (-(d_out / glow_sigma).powf(1.55)).exp();
                if ga > 0.002 {
                    let inv = 1.0 - ga;
                    dst_r = f32::from(glow.r) * ga + dst_r * inv;
                    dst_g = f32::from(glow.g) * ga + dst_g * inv;
                    dst_b = f32::from(glow.b) * ga + dst_b * inv;
                    dst_a = ga + dst_a * inv;
                }
            }

            if card_cov > 0.0 && border_alpha > 0.0 {
                let ba = border_alpha * card_cov;
                let inv_b = 1.0 - ba;
                dst_r = f32::from(border.r) * ba + dst_r * inv_b;
                dst_g = f32::from(border.g) * ba + dst_g * inv_b;
                dst_b = f32::from(border.b) * ba + dst_b * inv_b;
                dst_a = ba + dst_a * inv_b;
            }

            if dst_a > 0.001 {
                let idx = (row_off + px as usize) * 4;
                let a_u8 = (dst_a * 255.0).round().clamp(0.0, 255.0) as u8;
                buf[idx] = dst_b.round().clamp(0.0, a_u8 as f32) as u8;
                buf[idx + 1] = dst_g.round().clamp(0.0, a_u8 as f32) as u8;
                buf[idx + 2] = dst_r.round().clamp(0.0, a_u8 as f32) as u8;
                buf[idx + 3] = a_u8;
            }
        }
    }

    let src_w = frame.width() as usize;
    let src_h = frame.height() as usize;
    let is_identity = src_w as i32 == img_w && src_h as i32 == img_h;
    let scale_x = src_w as f32 / img_w.max(1) as f32;
    let scale_y = src_h as f32 / img_h.max(1) as f32;
    let img_cx = img_w as f32 * 0.5;
    let img_cy = img_h as f32 * 0.5;
    let img_hx = (img_cx - inner_r).max(0.0);
    let img_hy = (img_cy - inner_r).max(0.0);

    for iy in 0..img_h {
        let py = img_y + iy;
        let row_dst = py as usize * w_usize;
        let dy_img = (iy as f32 + 0.5 - img_cy).abs() - img_hy;
        let row_in_corner = inner_r > 0.0 && dy_img > -1.0;

        if is_identity && !row_in_corner {
            let src_row = &frame.bgra[iy as usize * src_w * 4..(iy as usize + 1) * src_w * 4];
            let dst_start = (row_dst + img_x as usize) * 4;
            let dst_row = &mut buf[dst_start..dst_start + src_w * 4];
            for (s, d) in src_row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
            {
                let a = s[3];
                if a == 255 {
                    *d = [s[0], s[1], s[2], 255];
                } else if a == 0 {
                    *d = [0, 0, 0, 0];
                } else {
                    let af = u32::from(a);
                    *d = [
                        ((u32::from(s[0]) * af + 127) / 255) as u8,
                        ((u32::from(s[1]) * af + 127) / 255) as u8,
                        ((u32::from(s[2]) * af + 127) / 255) as u8,
                        a,
                    ];
                }
            }
        } else {
            for ix in 0..img_w {
                let cov = if row_in_corner {
                    let dx_img = (ix as f32 + 0.5 - img_cx).abs() - img_hx;
                    if dx_img > -1.0 {
                        (0.5 - sd_rounded_box(dx_img, dy_img, inner_r)).clamp(0.0, 1.0)
                    } else {
                        1.0
                    }
                } else {
                    1.0
                };
                if cov <= 0.0 {
                    continue;
                }
                let (sb, sg, sr, sa) = if is_identity {
                    let sidx = (iy as usize * src_w + ix as usize) * 4;
                    (
                        frame.bgra[sidx],
                        frame.bgra[sidx + 1],
                        frame.bgra[sidx + 2],
                        frame.bgra[sidx + 3],
                    )
                } else {
                    let (b, g, r) =
                        sample_bilinear_bgra(&frame.bgra, src_w, src_h, ix, iy, scale_x, scale_y);
                    (b, g, r, 255)
                };
                let idx = (row_dst + (img_x + ix) as usize) * 4;
                let eff_a = (f32::from(sa) / 255.0) * cov;
                if eff_a >= 0.999 {
                    buf[idx] = sb;
                    buf[idx + 1] = sg;
                    buf[idx + 2] = sr;
                    buf[idx + 3] = 255;
                } else if eff_a > 0.001 {
                    let inv = 1.0 - eff_a;
                    let out_b = f32::from(sb) * eff_a + f32::from(buf[idx]) * inv;
                    let out_g = f32::from(sg) * eff_a + f32::from(buf[idx + 1]) * inv;
                    let out_r = f32::from(sr) * eff_a + f32::from(buf[idx + 2]) * inv;
                    let out_a = eff_a * 255.0 + f32::from(buf[idx + 3]) * inv;
                    let a_u8 = out_a.round().clamp(0.0, 255.0) as u8;
                    buf[idx] = out_b.round().clamp(0.0, a_u8 as f32) as u8;
                    buf[idx + 1] = out_g.round().clamp(0.0, a_u8 as f32) as u8;
                    buf[idx + 2] = out_r.round().clamp(0.0, a_u8 as f32) as u8;
                    buf[idx + 3] = a_u8;
                }
            }
        }
    }

    (win_w, win_h, buf)
}

#[inline]
fn sd_rounded_box(dx: f32, dy: f32, radius: f32) -> f32 {
    let ox = dx.max(0.0);
    let oy = dy.max(0.0);
    let outside = (ox * ox + oy * oy).sqrt();
    let inside = dx.max(dy).min(0.0);
    outside + inside - radius
}

#[inline]
fn sample_bilinear_bgra(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    dx: i32,
    dy: i32,
    scale_x: f32,
    scale_y: f32,
) -> (u8, u8, u8) {
    let fx = ((dx as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (src_w - 1) as f32);
    let fy = ((dy as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (src_h - 1) as f32);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(src_w - 1);
    let y1 = (y0 + 1).min(src_h - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;

    let i00 = (y0 * src_w + x0) * 4;
    let i10 = (y0 * src_w + x1) * 4;
    let i01 = (y1 * src_w + x0) * 4;
    let i11 = (y1 * src_w + x1) * 4;

    let b = src[i00] as f32 * w00
        + src[i10] as f32 * w10
        + src[i01] as f32 * w01
        + src[i11] as f32 * w11;
    let g = src[i00 + 1] as f32 * w00
        + src[i10 + 1] as f32 * w10
        + src[i01 + 1] as f32 * w01
        + src[i11 + 1] as f32 * w11;
    let r = src[i00 + 2] as f32 * w00
        + src[i10 + 2] as f32 * w10
        + src[i01 + 2] as f32 * w01
        + src[i11 + 2] as f32 * w11;
    (
        b.round().clamp(0.0, 255.0) as u8,
        g.round().clamp(0.0, 255.0) as u8,
        r.round().clamp(0.0, 255.0) as u8,
    )
}

pub(super) fn parse_hex_color(s: &str) -> Option<Rgba> {
    let hex = s.strip_prefix('#')?;
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Rgba::new(r, g, b, 255))
        }
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some(Rgba::new(r, g, b, 255))
        }
        _ => None,
    }
}

pub(super) fn render_color_card(color: Rgba) -> CapturedFrame {
    let label = format!("{}\n{}", color.to_hex(), color.to_rgb_string());
    render_card_bitmap(240, 112, Some(color), &label)
}

pub(super) fn render_text_card(text: &str) -> CapturedFrame {
    let clipped: String = text.chars().take(600).collect();
    let max_w = 420i32;
    let pad = 16i32;
    let (tw, th) =
        crate::text_engine::measure_multiline_text(&clipped, (max_w - pad * 2) as f32, 15.0, false);
    let w = (tw + pad * 2).clamp(160, max_w);
    let h = (th + pad * 2).clamp(56, 360);
    render_card_bitmap(w, h, None, &clipped)
}

fn render_card_bitmap(w: i32, h: i32, swatch: Option<Rgba>, text: &str) -> CapturedFrame {
    let mut bgra = vec![255u8; (w as usize) * (h as usize) * 4];
    let text_left = if let Some(c) = swatch {
        for y in 14..(h - 14).max(14) {
            for x in 14..88.min(w) {
                let idx = (y as usize * w as usize + x as usize) * 4;
                bgra[idx] = c.b;
                bgra[idx + 1] = c.g;
                bgra[idx + 2] = c.r;
                bgra[idx + 3] = 255;
            }
        }
        104
    } else {
        16
    };

    let text_top = if swatch.is_some() { 32 } else { 14 };
    let text_rect = PhysicalRect::new(
        text_left,
        text_top,
        (w - 14 - text_left).max(0) as u32,
        (h - 14 - text_top).max(0) as u32,
    );
    crate::text_engine::draw_multiline_text_bgra(
        &mut bgra,
        w as usize,
        h as usize,
        text_rect,
        text,
        if swatch.is_some() { 14.5 } else { 15.0 },
        swatch.is_some(),
        Rgba::new(0x1F, 0x23, 0x29, 0xFF),
    );

    CapturedFrame::new(PhysicalRect::new(0, 0, w as u32, h as u32), bgra)
        .expect("card dimensions are valid")
}
