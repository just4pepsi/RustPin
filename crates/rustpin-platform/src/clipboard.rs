use std::mem::size_of;
use std::ptr::copy_nonoverlapping;

use rustpin_core::CapturedFrame;
use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{BITMAPV5HEADER, BI_BITFIELDS, LCS_GM_IMAGES};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

use crate::error::PlatformError;

const CF_UNICODETEXT: u32 = 13;
const CF_DIBV5: u32 = 17;
const LCS_SRGB: u32 = 0x7352_4742;

struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self, PlatformError> {
        unsafe {
            OpenClipboard(HWND::default())
                .map_err(|e| PlatformError::Clipboard(format!("OpenClipboard: {e}")))?;
        }
        Ok(Self)
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// 单次剪贴板事务同时写入 CF_DIBV5（兼容传统软件）与 PNG（保留透明通道）。
pub fn write_image_to_clipboard(frame: &CapturedFrame) -> Result<(), PlatformError> {
    let dibv5 = build_dibv5_bytes(frame);
    let png_bytes = frame.encode_png()?;
    let png_format = unsafe { RegisterClipboardFormatW(w!("PNG")) };

    let _guard = ClipboardGuard::open()?;
    unsafe {
        EmptyClipboard().map_err(|e| PlatformError::Clipboard(format!("EmptyClipboard: {e}")))?;
    }

    set_clipboard_bytes(CF_DIBV5, &dibv5)?;
    if png_format != 0 {
        set_clipboard_bytes(png_format, &png_bytes)?;
    }

    Ok(())
}

pub fn write_text_to_clipboard(text: &str) -> Result<(), PlatformError> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };

    let _guard = ClipboardGuard::open()?;
    unsafe {
        EmptyClipboard().map_err(|e| PlatformError::Clipboard(format!("EmptyClipboard: {e}")))?;
    }
    set_clipboard_bytes(CF_UNICODETEXT, bytes)
}

fn set_clipboard_bytes(format: u32, data: &[u8]) -> Result<(), PlatformError> {
    unsafe {
        let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, data.len())
            .map_err(|e| PlatformError::Clipboard(format!("GlobalAlloc: {e}")))?;
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = GlobalFree(hmem);
            return Err(PlatformError::Clipboard("GlobalLock returned null".into()));
        }
        copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
        let _ = GlobalUnlock(hmem);

        // SetClipboardData 成功后内存所有权移交系统，仅失败时手动释放。
        if SetClipboardData(format, HANDLE(hmem.0)).is_err() {
            let _ = GlobalFree(hmem);
            return Err(PlatformError::Clipboard(format!(
                "SetClipboardData failed for format {format}"
            )));
        }
    }
    Ok(())
}

fn build_dibv5_bytes(frame: &CapturedFrame) -> Vec<u8> {
    let width = frame.width() as usize;
    let height = frame.height() as usize;
    let stride = width * 4;
    let pixel_bytes = stride * height;

    let header = BITMAPV5HEADER {
        bV5Size: size_of::<BITMAPV5HEADER>() as u32,
        bV5Width: frame.width() as i32,
        bV5Height: frame.height() as i32,
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_BITFIELDS,
        bV5SizeImage: pixel_bytes as u32,
        bV5RedMask: 0x00FF_0000,
        bV5GreenMask: 0x0000_FF00,
        bV5BlueMask: 0x0000_00FF,
        bV5AlphaMask: 0xFF00_0000,
        bV5CSType: LCS_SRGB,
        bV5Intent: LCS_GM_IMAGES as u32,
        ..Default::default()
    };

    let header_bytes = unsafe {
        std::slice::from_raw_parts(
            &header as *const BITMAPV5HEADER as *const u8,
            size_of::<BITMAPV5HEADER>(),
        )
    };

    let mut out = Vec::with_capacity(header_bytes.len() + pixel_bytes);
    out.extend_from_slice(header_bytes);

    // 采用自底向上行序，确保老版本 Win32 程序正确解析 DIBV5 位图。
    for row in (0..height).rev() {
        let start = row * stride;
        for &[b, g, r, _] in frame.bgra[start..start + stride].as_chunks::<4>().0 {
            out.extend_from_slice(&[b, g, r, 255]);
        }
    }

    out
}
