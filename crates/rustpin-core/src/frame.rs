use crate::color::Rgba;
use crate::error::CoreError;
use crate::geometry::{PhysicalPoint, PhysicalRect};

/// 截屏帧缓冲，采用自顶向下的 32 位 BGRA 布局，直接对齐 DXGI 与 Win32 DIB 避免绘制时通道重排。
#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub bounds: PhysicalRect,
    pub bgra: Vec<u8>,
}

impl CapturedFrame {
    pub fn new(bounds: PhysicalRect, bgra: Vec<u8>) -> Result<Self, CoreError> {
        let expected = (bounds.width as usize)
            .saturating_mul(bounds.height as usize)
            .saturating_mul(4);
        if bounds.is_empty() || bgra.len() != expected {
            return Err(CoreError::InvalidDimensions {
                width: bounds.width,
                height: bounds.height,
                buffer_len: bgra.len(),
            });
        }
        Ok(Self { bounds, bgra })
    }

    pub const fn width(&self) -> u32 {
        self.bounds.width
    }

    pub const fn height(&self) -> u32 {
        self.bounds.height
    }

    pub fn row_bytes(&self, local_y: u32) -> Option<&[u8]> {
        if local_y >= self.bounds.height {
            return None;
        }
        let stride = self.bounds.width as usize * 4;
        let start = local_y as usize * stride;
        Some(&self.bgra[start..start + stride])
    }

    pub fn pixel_at_local(&self, x: u32, y: u32) -> Option<Rgba> {
        if x >= self.bounds.width || y >= self.bounds.height {
            return None;
        }
        let offset = ((y as usize) * (self.bounds.width as usize) + (x as usize)) * 4;
        let p = &self.bgra[offset..offset + 4];
        Some(Rgba::from_bgra([p[0], p[1], p[2], p[3]]))
    }

    pub fn pixel_at_global(&self, pt: PhysicalPoint) -> Option<Rgba> {
        if !self.bounds.contains(pt) {
            return None;
        }
        self.pixel_at_local((pt.x - self.bounds.x) as u32, (pt.y - self.bounds.y) as u32)
    }

    pub fn crop_global(&self, rect: PhysicalRect) -> Option<Self> {
        let clipped = self.bounds.intersect(&rect)?;
        let src_x = (clipped.x - self.bounds.x) as usize;
        let src_y = (clipped.y - self.bounds.y) as usize;
        let dst_w = clipped.width as usize;
        let dst_h = clipped.height as usize;
        let src_stride = self.bounds.width as usize * 4;
        let dst_stride = dst_w * 4;

        let mut out = vec![0u8; dst_stride * dst_h];
        for row in 0..dst_h {
            let src_start = (src_y + row) * src_stride + src_x * 4;
            let dst_start = row * dst_stride;
            out[dst_start..dst_start + dst_stride]
                .copy_from_slice(&self.bgra[src_start..src_start + dst_stride]);
        }

        Some(Self {
            bounds: clipped,
            bgra: out,
        })
    }

    pub fn encode_png(&self) -> Result<Vec<u8>, CoreError> {
        let mut rgba = Vec::with_capacity(self.bgra.len());
        for &[b, g, r, a] in self.bgra.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[r, g, b, a]);
        }

        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, self.width(), self.height());
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header()?;
            writer.write_image_data(&rgba)?;
        }
        Ok(out)
    }

    /// 从内存中的 PNG 字节流解码还原为自顶向下 32 位 BGRA 帧（供历史记录与贴图压缩归档复用）。
    pub fn decode_png(origin: PhysicalPoint, png_bytes: &[u8]) -> Option<Self> {
        let decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
        let mut reader = decoder.read_info().ok()?;
        let mut buf = vec![0u8; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut buf).ok()?;
        let bytes = &buf[..info.buffer_size()];
        let w = info.width;
        let h = info.height;
        let mut bgra = vec![0u8; (w as usize).checked_mul(h as usize)?.checked_mul(4)?];

        match info.color_type {
            png::ColorType::Rgba => {
                for (src, dst) in bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(bgra.as_chunks_mut::<4>().0.iter_mut())
                {
                    *dst = [src[2], src[1], src[0], src[3]];
                }
            }
            png::ColorType::Rgb => {
                for (src, dst) in bytes
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .zip(bgra.as_chunks_mut::<4>().0.iter_mut())
                {
                    *dst = [src[2], src[1], src[0], 255];
                }
            }
            _ => return None,
        }

        Self::new(PhysicalRect::new(origin.x, origin.y, w, h), bgra).ok()
    }
}

/// 将源 BGRA 帧指定矩形区域按暗化系数（`138/256`）拷贝至目标 BGRA 缓冲（用于截屏蒙层压暗底图）。
///
/// 置于 `rustpin-core` 以在 dev/release 构建中均享受 `opt-level = 3` 自动向量化优化。
pub fn darken_bgra_region(
    snapshot: &CapturedFrame,
    src_x0: usize,
    src_y0: usize,
    width: usize,
    height: usize,
    dst: &mut [u8],
) {
    let row_bytes = width.saturating_mul(4);
    for y in 0..height {
        let Some(src_row) = snapshot.row_bytes((src_y0 + y) as u32) else {
            continue;
        };
        let src_start = src_x0.saturating_mul(4);
        let dst_start = y.saturating_mul(row_bytes);
        if src_start + row_bytes > src_row.len() || dst_start + row_bytes > dst.len() {
            continue;
        }
        let src_slice = &src_row[src_start..src_start + row_bytes];
        let dst_slice = &mut dst[dst_start..dst_start + row_bytes];
        for (&[b, g, r, _], d) in src_slice
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst_slice.as_chunks_mut::<4>().0.iter_mut())
        {
            *d = [
                ((u32::from(b) * 138) >> 8) as u8,
                ((u32::from(g) * 138) >> 8) as u8,
                ((u32::from(r) * 138) >> 8) as u8,
                255,
            ];
        }
    }
}

/// 将不透明 BGRA 像素流批量转换为 RGBA（强制 Alpha = 255）。
pub fn copy_bgra_to_rgba_opaque(bgra: &[u8], rgba: &mut [u8]) {
    for (&[b, g, r, _], dst) in bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
    {
        *dst = [r, g, b, 255];
    }
}

/// 仅将指定局部脏矩形内的不透明 BGRA 像素转换为 RGBA，避免全屏扫描。
pub fn copy_bgra_to_rgba_opaque_rect(
    bgra: &[u8],
    rgba: &mut [u8],
    buf_w: usize,
    buf_h: usize,
    rect: PhysicalRect,
) {
    let x0 = rect.x.max(0) as usize;
    let y0 = rect.y.max(0) as usize;
    let x1 = rect.right().clamp(0, buf_w as i32) as usize;
    let y1 = rect.bottom().clamp(0, buf_h as i32) as usize;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let stride = buf_w * 4;
    for y in y0..y1 {
        let start = y * stride + x0 * 4;
        let end = y * stride + x1 * 4;
        if end <= bgra.len() && end <= rgba.len() {
            copy_bgra_to_rgba_opaque(&bgra[start..end], &mut rgba[start..end]);
        }
    }
}

/// 为截图帧的四个外角写入抗锯齿圆角透明蒙版（仅遍历四个角区，O(r²) 零额外分配）。
pub fn apply_corner_radius_mask(frame: &mut CapturedFrame, radius: u32) {
    let (width, height) = (frame.width(), frame.height());
    apply_corner_radius_alpha(&mut frame.bgra, width, height, radius);
}

/// 对紧密排列的 BGRA 或 RGBA 像素应用相同的抗锯齿圆角，保留原图透明度。
pub fn apply_corner_radius_alpha(pixels: &mut [u8], width: u32, height: u32, radius: u32) {
    let (w, h) = (width as usize, height as usize);
    if radius == 0 || w == 0 || h == 0 || pixels.len() / 4 / w < h {
        return;
    }
    let r = (radius as f32).min(w as f32 * 0.5).min(h as f32 * 0.5);
    let corner = (r.ceil() as usize).min(w / 2).min(h / 2);
    if corner == 0 {
        return;
    }

    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let hx = cx - r;
    let hy = cy - r;

    for y in (0..corner).chain((h - corner)..h) {
        let dy = (y as f32 + 0.5 - cy).abs() - hy;
        let row_off = y * w * 4;
        for x in (0..corner).chain((w - corner)..w) {
            let dx = (x as f32 + 0.5 - cx).abs() - hx;
            let ox = dx.max(0.0);
            let oy = dy.max(0.0);
            let dist = (ox * ox + oy * oy).sqrt() + dx.max(dy).min(0.0) - r;
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            let idx = row_off + x * 4 + 3;
            let src_a = pixels[idx] as f32;
            pixels[idx] = (src_a * cov).round().clamp(0.0, 255.0) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corner_radius_mask_rounds_only_corners() {
        let rect = PhysicalRect::new(0, 0, 40, 40);
        let mut frame = CapturedFrame::new(rect, vec![255u8; 40 * 40 * 4]).unwrap();
        apply_corner_radius_mask(&mut frame, 12);
        assert_eq!(frame.pixel_at_local(0, 0).unwrap().a, 0);
        assert_eq!(frame.pixel_at_local(39, 0).unwrap().a, 0);
        assert_eq!(frame.pixel_at_local(0, 39).unwrap().a, 0);
        assert_eq!(frame.pixel_at_local(39, 39).unwrap().a, 0);
        assert_eq!(frame.pixel_at_local(20, 20).unwrap().a, 255);
    }

    #[test]
    fn corner_radius_zero_keeps_opaque() {
        let rect = PhysicalRect::new(0, 0, 20, 20);
        let mut frame = CapturedFrame::new(rect, vec![255u8; 20 * 20 * 4]).unwrap();
        apply_corner_radius_mask(&mut frame, 0);
        assert_eq!(frame.pixel_at_local(0, 0).unwrap().a, 255);
    }
}
