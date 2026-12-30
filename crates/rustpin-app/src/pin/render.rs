//! 贴图旋转翻转与文本/色卡生成。

use rustpin_core::{CapturedFrame, PhysicalRect, Rgba};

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

pub(super) fn parse_hex_color(s: &str) -> Option<Rgba> {
    let hex = s.strip_prefix('#')?;
    if !hex.is_ascii() {
        return None;
    }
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

pub(super) fn render_color_card(color: Rgba, scale: f32) -> CapturedFrame {
    let label = format!("{}\n{}", color.to_hex(), color.to_rgb_string());
    let s = scale.clamp(1.0, 3.0);
    let w = (240.0 * s).round() as i32;
    let h = (112.0 * s).round() as i32;
    render_card_bitmap(w, h, Some(color), &label, s, 14.5 * s)
}

pub(super) fn render_text_card(text: &str, scale: f32) -> CapturedFrame {
    let clipped: String = text.chars().take(600).collect();
    let s = scale.clamp(1.0, 3.0);
    // 卡片按物理像素显示，先将逻辑字号和排版范围一起换算，避免高分屏字形缩小。
    let font_px = 18.0 * s;
    let max_w = (500.0 * s).round() as i32;
    let min_w = (160.0 * s).round() as i32;
    let min_h = (56.0 * s).round() as i32;
    let max_h = (430.0 * s).round() as i32;
    let pad = (16.0 * s).round() as i32;
    let (tw, th) = crate::text_engine::measure_multiline_text(
        &clipped,
        (max_w - pad * 2) as f32,
        font_px,
        false,
    );
    let w = (tw + pad * 2).clamp(min_w, max_w);
    let h = (th + pad * 2).clamp(min_h, max_h);
    render_card_bitmap(w, h, None, &clipped, s, font_px)
}

fn render_card_bitmap(
    w: i32,
    h: i32,
    swatch: Option<Rgba>,
    text: &str,
    scale: f32,
    font_px: f32,
) -> CapturedFrame {
    let mut bgra = vec![255u8; (w as usize) * (h as usize) * 4];
    let pad_outer = (14.0 * scale).round() as i32;
    let text_left = if let Some(c) = swatch {
        let swatch_right = (88.0 * scale).round() as i32;
        for y in pad_outer..(h - pad_outer).max(pad_outer) {
            for x in pad_outer..swatch_right.min(w) {
                let idx = (y as usize * w as usize + x as usize) * 4;
                bgra[idx] = c.b;
                bgra[idx + 1] = c.g;
                bgra[idx + 2] = c.r;
                bgra[idx + 3] = 255;
            }
        }
        (104.0 * scale).round() as i32
    } else {
        (16.0 * scale).round() as i32
    };

    let text_top = if swatch.is_some() {
        (32.0 * scale).round() as i32
    } else {
        pad_outer
    };
    let text_rect = PhysicalRect::new(
        text_left,
        text_top,
        (w - pad_outer - text_left).max(0) as u32,
        (h - pad_outer - text_top).max(0) as u32,
    );
    crate::text_engine::draw_multiline_text_bgra(
        &mut bgra,
        w as usize,
        h as usize,
        text_rect,
        text,
        font_px,
        swatch.is_some(),
        Rgba::new(0x1F, 0x23, 0x29, 0xFF),
    );

    CapturedFrame::new(PhysicalRect::new(0, 0, w as u32, h as u32), bgra)
        .expect("card dimensions are valid")
}
