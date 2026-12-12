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
        for &[b, g, r, _] in self.bgra.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[r, g, b, 255]);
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
