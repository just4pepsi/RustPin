use std::mem::size_of;
use std::ptr::null_mut;

use rustpin_core::{CapturedFrame, PhysicalRect};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC,
    HGDIOBJ, SRCCOPY,
};

use crate::error::CaptureError;

struct ScreenDc(HDC);

impl ScreenDc {
    fn acquire() -> Result<Self, CaptureError> {
        let dc = unsafe { GetDC(HWND::default()) };
        if dc.is_invalid() {
            return Err(CaptureError::Win32(windows::core::Error::from_win32()));
        }
        Ok(Self(dc))
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseDC(HWND::default(), self.0);
        }
    }
}

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

struct OwnedBitmap(HBITMAP);

impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0);
        }
    }
}

pub fn capture_gdi(bounds: PhysicalRect) -> Result<CapturedFrame, CaptureError> {
    if bounds.is_empty() {
        return Err(CaptureError::NoMonitors);
    }

    let screen_dc = ScreenDc::acquire()?;
    let mem_dc = unsafe { CreateCompatibleDC(screen_dc.0) };
    if mem_dc.is_invalid() {
        return Err(CaptureError::Win32(windows::core::Error::from_win32()));
    }
    let mem_dc = MemoryDc(mem_dc);

    // 负高度表示自顶向下的 DIB 内存布局，与 CapturedFrame 保持一致。
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: bounds.width as i32,
            biHeight: -(bounds.height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits = null_mut();
    let dib = unsafe {
        CreateDIBSection(mem_dc.0, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?
    };
    let dib = OwnedBitmap(dib);

    let prev: HGDIOBJ = unsafe { SelectObject(mem_dc.0, dib.0) };
    let blit_result = unsafe {
        BitBlt(
            mem_dc.0,
            0,
            0,
            bounds.width as i32,
            bounds.height as i32,
            screen_dc.0,
            bounds.x,
            bounds.y,
            SRCCOPY | CAPTUREBLT,
        )
    };
    unsafe {
        SelectObject(mem_dc.0, prev);
    }
    blit_result?;

    let byte_len = (bounds.width as usize) * (bounds.height as usize) * 4;
    let mut bgra = vec![0u8; byte_len];
    unsafe {
        std::ptr::copy_nonoverlapping(bits as *const u8, bgra.as_mut_ptr(), byte_len);
    }

    Ok(CapturedFrame::new(bounds, bgra)?)
}
