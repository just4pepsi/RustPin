//! macOS 剪贴板读写实现（基于 `arboard`，复用项目统一 BGRA 帧布局）。

use std::borrow::Cow;

use arboard::{Clipboard, ImageData};
use rustpin_core::{CapturedFrame, PhysicalRect};

use crate::error::PlatformError;
use crate::traits::ClipboardContent;

pub fn write_image(frame: &CapturedFrame) -> Result<(), PlatformError> {
    let mut cb = Clipboard::new().map_err(|e| PlatformError::Clipboard(e.to_string()))?;
    let mut rgba = vec![0u8; frame.bgra.len()];
    for (s, d) in frame
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
    {
        *d = [s[2], s[1], s[0], s[3]];
    }
    cb.set_image(ImageData {
        width: frame.width() as usize,
        height: frame.height() as usize,
        bytes: Cow::Owned(rgba),
    })
    .map_err(|e| PlatformError::Clipboard(e.to_string()))
}

pub fn write_text(text: &str) -> Result<(), PlatformError> {
    let mut cb = Clipboard::new().map_err(|e| PlatformError::Clipboard(e.to_string()))?;
    cb.set_text(text.to_string())
        .map_err(|e| PlatformError::Clipboard(e.to_string()))
}

pub fn read_content() -> Result<Option<ClipboardContent>, PlatformError> {
    let mut cb = Clipboard::new().map_err(|e| PlatformError::Clipboard(e.to_string()))?;
    if let Ok(img) = cb.get_image() {
        let mut bgra = vec![0u8; img.bytes.len()];
        for (s, d) in img
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .zip(bgra.as_chunks_mut::<4>().0.iter_mut())
        {
            *d = [s[2], s[1], s[0], s[3]];
        }
        let rect = PhysicalRect::new(0, 0, img.width as u32, img.height as u32);
        if let Ok(frame) = CapturedFrame::new(rect, bgra) {
            return Ok(Some(ClipboardContent::Image(frame)));
        }
    }
    if let Ok(text) = cb.get_text() {
        if !text.trim().is_empty() {
            return Ok(Some(ClipboardContent::Text(text)));
        }
    }
    Ok(None)
}
