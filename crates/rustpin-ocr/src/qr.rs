//! 离线二维码识别模块（基于轻量纯 Rust 解码库 `rqrr`）。
//!
//! 职责：
//! - 直接从 BGRA 像素缓冲转换为灰度图并检测、解码二维码（支持正常与暗底反色二维码）；
//! - 对超大选区先做 2× 快速下采样检测以压低后台线程耗时，未命中再按需回退全分辨率；
//! - 提供严格的 HTTP/HTTPS 链接白名单校验，防止恶意二维码诱导打开危险协议。

/// 单个二维码识别结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrDetection {
    pub text: String,
    pub is_url: bool,
}

/// 严格校验文本是否为可安全交给浏览器打开的 `http://` 或 `https://` 链接。
pub fn is_safe_http_url(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return false;
    }
    if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !host.starts_with('.') && host.contains('.')
}

/// 从 32 位 BGRA 像素缓冲中检测并解码全部二维码（按发现顺序去重）。
pub fn decode_qr_bgra(bgra: &[u8], width: u32, height: u32) -> Vec<QrDetection> {
    let w = width as usize;
    let h = height as usize;
    if w < 21 || h < 21 || bgra.len() < w.saturating_mul(h).saturating_mul(4) {
        return Vec::new();
    }

    // 超大选区优先 2× 下采样加速（5~15ms 内返回），若未检出且尺寸可控则回退全分辨率以覆盖微小高密二维码。
    if w.max(h) > 1200 {
        let (dw, dh, down) = bgra_to_gray_half(bgra, w, h);
        let fast = decode_gray_with_invert_fallback(&down, dw, dh);
        if !fast.is_empty() || w.max(h) > 2600 {
            return fast;
        }
    }

    let gray = bgra_to_gray(bgra, w, h);
    decode_gray_with_invert_fallback(&gray, w, h)
}

fn bgra_to_gray(bgra: &[u8], w: usize, h: usize) -> Vec<u8> {
    let count = w * h;
    let mut gray = Vec::with_capacity(count);
    for px in bgra[..count * 4].as_chunks::<4>().0 {
        let b = px[0] as u32;
        let g = px[1] as u32;
        let r = px[2] as u32;
        gray.push(((29 * b + 150 * g + 77 * r) >> 8) as u8);
    }
    gray
}

fn bgra_to_gray_half(bgra: &[u8], w: usize, h: usize) -> (usize, usize, Vec<u8>) {
    let dw = (w / 2).max(1);
    let dh = (h / 2).max(1);
    let mut gray = Vec::with_capacity(dw * dh);
    let stride = w * 4;
    for y in 0..dh {
        let row0 = (y * 2) * stride;
        let row1 = (y * 2 + 1).min(h - 1) * stride;
        for x in 0..dw {
            let x0 = (x * 2) * 4;
            let x1 = (x * 2 + 1).min(w - 1) * 4;
            let sum_b = bgra[row0 + x0] as u32
                + bgra[row0 + x1] as u32
                + bgra[row1 + x0] as u32
                + bgra[row1 + x1] as u32;
            let sum_g = bgra[row0 + x0 + 1] as u32
                + bgra[row0 + x1 + 1] as u32
                + bgra[row1 + x0 + 1] as u32
                + bgra[row1 + x1 + 1] as u32;
            let sum_r = bgra[row0 + x0 + 2] as u32
                + bgra[row0 + x1 + 2] as u32
                + bgra[row1 + x0 + 2] as u32
                + bgra[row1 + x1 + 2] as u32;
            gray.push(((29 * sum_b + 150 * sum_g + 77 * sum_r) >> 10) as u8);
        }
    }
    (dw, dh, gray)
}

fn decode_gray_with_invert_fallback(gray: &[u8], w: usize, h: usize) -> Vec<QrDetection> {
    let normal = decode_gray(gray, w, h, false);
    if !normal.is_empty() {
        return normal;
    }
    decode_gray(gray, w, h, true)
}

fn decode_gray(gray: &[u8], w: usize, h: usize, invert: bool) -> Vec<QrDetection> {
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| {
        let v = gray[y * w + x];
        if invert {
            255 - v
        } else {
            v
        }
    });
    let mut results: Vec<QrDetection> = Vec::new();
    for grid in img.detect_grids() {
        if let Ok((_meta, content)) = grid.decode() {
            let trimmed = content.trim();
            if trimmed.is_empty() {
                continue;
            }
            if results.iter().any(|r| r.text == trimmed) {
                continue;
            }
            results.push(QrDetection {
                is_url: is_safe_http_url(trimmed),
                text: trimmed.to_string(),
            });
        }
    }
    results
}
