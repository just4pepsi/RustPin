pub mod audio;
pub mod mp4;

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

pub use audio::AudioSource;
pub use mp4::Mp4Recorder;
use rustpin_core::CapturedFrame;

/// 录屏导出格式
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordFormat {
    Mp4,
    Gif,
}

impl RecordFormat {
    pub const ALL: [Self; 2] = [Self::Mp4, Self::Gif];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::Gif => "GIF",
        }
    }

    pub const fn menu_label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4 (H.264)",
            Self::Gif => "GIF 动图",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Gif => "gif",
        }
    }
}

/// 录屏配置
#[derive(Debug, Clone, Copy)]
pub struct RecordConfig {
    /// 目标帧率（如 15 / 24 / 30 / 60）
    pub fps: u32,
    /// 开始录制前的倒计时延迟（秒），支持 0/1/2/3/5/10
    pub delay_secs: u32,
    /// 最大缓存帧数，防止长时间录制内存无限增长
    pub max_frames: usize,
}

impl Default for RecordConfig {
    fn default() -> Self {
        Self {
            fps: 15,
            delay_secs: 0,
            max_frames: 900,
        }
    }
}

/// 已量化的一帧 GIF 数据
struct QuantizedFrame {
    indices: Vec<u8>,
    delay_cs: u16,
}

/// 轻量级区域录屏与 GIF89a 动图编码器（零外部依赖）
///
/// 采集时直接将 BGRA 量化为 256 色索引帧（每像素仅 1 字节，大幅降低内存占用），
/// 录制结束时通过 LZW 压缩输出标准 GIF89a 动画。
pub struct GifRecorder {
    width: u16,
    height: u16,
    config: RecordConfig,
    frames: Vec<QuantizedFrame>,
}

impl GifRecorder {
    pub fn new(width: u32, height: u32, config: RecordConfig) -> Self {
        Self {
            width: width.min(u16::MAX as u32) as u16,
            height: height.min(u16::MAX as u32) as u16,
            config,
            frames: Vec::new(),
        }
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// 追加一帧 BGRA 画面；若已达到上限则忽略后续帧以保护内存
    pub fn push_frame(&mut self, frame: &CapturedFrame, delay_ms: u32) -> bool {
        if self.frames.len() >= self.config.max_frames {
            return false;
        }
        if frame.width() as u16 != self.width || frame.height() as u16 != self.height {
            return false;
        }
        let pixel_count = self.width as usize * self.height as usize;
        let mut indices = Vec::with_capacity(pixel_count);
        for chunk in frame.bgra.as_chunks::<4>().0 {
            let b = chunk[0];
            let g = chunk[1];
            let r = chunk[2];
            indices.push(rgb_to_palette_index(r, g, b));
        }
        let delay_cs = ((delay_ms + 5) / 10).clamp(2, 600) as u16;
        self.frames.push(QuantizedFrame { indices, delay_cs });
        true
    }

    /// 将所有录制帧编码为 GIF89a 文件并落盘
    pub fn save_gif(&self, path: &Path) -> io::Result<()> {
        let file = File::create(path)?;
        let mut writer = BufWriter::new(file);
        self.encode_gif(&mut writer)?;
        writer.flush()
    }

    /// 编码为 GIF89a 字节流
    pub fn encode_gif<W: Write>(&self, w: &mut W) -> io::Result<()> {
        // 1. Header: GIF89a
        w.write_all(b"GIF89a")?;

        // 2. Logical Screen Descriptor
        w.write_all(&self.width.to_le_bytes())?;
        w.write_all(&self.height.to_le_bytes())?;
        // Global Color Table Flag (1) | Color Res (7) | Sort (0) | Size of GCT (7 => 256 colors)
        w.write_all(&[0xF7, 0x00, 0x00])?;

        // 3. Global Color Table (256 * 3 bytes)
        let palette = build_global_palette();
        w.write_all(&palette)?;

        // 4. NETSCAPE2.0 Application Extension (无限循环播放)
        w.write_all(&[
            0x21, 0xFF, 0x0B, b'N', b'E', b'T', b'S', b'C', b'A', b'P', b'E', b'2', b'.', b'0',
            0x03, 0x01, 0x00, 0x00, 0x00,
        ])?;

        // 5. 逐帧写入 Graphic Control Extension + Image Descriptor + LZW 数据
        for frame in &self.frames {
            // Graphic Control Extension
            w.write_all(&[0x21, 0xF9, 0x04, 0x04])?;
            w.write_all(&frame.delay_cs.to_le_bytes())?;
            w.write_all(&[0x00, 0x00])?;

            // Image Descriptor
            w.write_all(&[0x2C])?;
            w.write_all(&0u16.to_le_bytes())?;
            w.write_all(&0u16.to_le_bytes())?;
            w.write_all(&self.width.to_le_bytes())?;
            w.write_all(&self.height.to_le_bytes())?;
            w.write_all(&[0x00])?;

            // LZW 最小码长 = 8
            w.write_all(&[8u8])?;
            write_lzw_subblocks(w, &frame.indices)?;
            w.write_all(&[0x00])?; // Block Terminator
        }

        // 6. GIF Trailer
        w.write_all(&[0x3B])?;
        Ok(())
    }
}

/// 6×7×6 均匀色彩立方（252 色）+ 4 级灰度补齐 256 色
fn build_global_palette() -> [u8; 768] {
    let mut pal = [0u8; 768];
    let mut idx = 0usize;
    for r in 0..6u8 {
        for g in 0..7u8 {
            for b in 0..6u8 {
                pal[idx * 3] = (r as u16 * 255 / 5) as u8;
                pal[idx * 3 + 1] = (g as u16 * 255 / 6) as u8;
                pal[idx * 3 + 2] = (b as u16 * 255 / 5) as u8;
                idx += 1;
            }
        }
    }
    let grays = [32u8, 96, 160, 224];
    for &g in &grays {
        pal[idx * 3] = g;
        pal[idx * 3 + 1] = g;
        pal[idx * 3 + 2] = g;
        idx += 1;
    }
    pal
}

#[inline]
fn rgb_to_palette_index(r: u8, g: u8, b: u8) -> u8 {
    let ri = ((r as u16 * 5 + 127) / 255) as u8;
    let gi = ((g as u16 * 6 + 127) / 255) as u8;
    let bi = ((b as u16 * 5 + 127) / 255) as u8;
    ri * 42 + gi * 6 + bi
}

/// 标准 GIF LZW 编码器（变长码字 9..=12 bit，按 255 字节子块输出）
fn write_lzw_subblocks<W: Write>(w: &mut W, indices: &[u8]) -> io::Result<()> {
    const CLEAR_CODE: u16 = 256;
    const EOI_CODE: u16 = 257;
    const MAX_CODE: u16 = 4095;

    let mut bit_buf: u32 = 0;
    let mut bit_count: u8 = 0;
    let mut block = Vec::with_capacity(255);

    let flush_block = |w: &mut W, block: &mut Vec<u8>| -> io::Result<()> {
        if !block.is_empty() {
            w.write_all(&[block.len() as u8])?;
            w.write_all(block)?;
            block.clear();
        }
        Ok(())
    };

    let mut emit = |w: &mut W, code: u16, code_size: u8| -> io::Result<()> {
        bit_buf |= (code as u32) << bit_count;
        bit_count += code_size;
        while bit_count >= 8 {
            block.push((bit_buf & 0xFF) as u8);
            bit_buf >>= 8;
            bit_count -= 8;
            if block.len() == 255 {
                flush_block(w, &mut block)?;
            }
        }
        Ok(())
    };

    let mut dict: HashMap<u32, u16> = HashMap::with_capacity(4096);
    let mut next_code: u16 = 258;
    let mut code_size: u8 = 9;

    emit(w, CLEAR_CODE, code_size)?;

    if let Some((&first, rest)) = indices.split_first() {
        let mut prefix = first as u16;
        for &byte in rest {
            let key = ((prefix as u32) << 8) | byte as u32;
            if let Some(&found) = dict.get(&key) {
                prefix = found;
            } else {
                emit(w, prefix, code_size)?;
                if next_code <= MAX_CODE {
                    dict.insert(key, next_code);
                    if next_code == (1u16 << code_size) && code_size < 12 {
                        code_size += 1;
                    }
                    next_code += 1;
                } else {
                    emit(w, CLEAR_CODE, code_size)?;
                    dict.clear();
                    next_code = 258;
                    code_size = 9;
                }
                prefix = byte as u16;
            }
        }
        emit(w, prefix, code_size)?;
    }

    emit(w, EOI_CODE, code_size)?;
    if bit_count > 0 {
        block.push((bit_buf & 0xFF) as u8);
    }
    flush_block(w, &mut block)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustpin_core::PhysicalRect;

    #[test]
    fn encodes_valid_gif89a_animation() {
        let w = 32u32;
        let h = 24u32;
        let mut rec = GifRecorder::new(w, h, RecordConfig::default());
        for i in 0..3u8 {
            let mut bgra = vec![0u8; (w * h * 4) as usize];
            for px in bgra.as_chunks_mut::<4>().0 {
                px[0] = i * 80;
                px[1] = 120;
                px[2] = 200u8.saturating_sub(i * 50);
                px[3] = 255;
            }
            let frame = CapturedFrame {
                bounds: PhysicalRect::new(0, 0, w, h),
                bgra,
            };
            assert!(rec.push_frame(&frame, 66));
        }

        let mut bytes = Vec::new();
        rec.encode_gif(&mut bytes).unwrap();
        assert!(bytes.starts_with(b"GIF89a"));
        assert_eq!(*bytes.last().unwrap(), 0x3B);
        assert!(bytes.len() > 800);
    }
}
