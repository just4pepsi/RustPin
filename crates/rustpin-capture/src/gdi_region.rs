//! Windows 常驻 DIB 区域 GDI 采集器（DXGI 不可用或设备丢失时的零分配回退路径）。
//!
//! 相比每次抓屏都重建 `HBITMAP` + `RgbaImage` 并来回做 RGBA↔BGRA 转换的 `xcap` 路径，
//! 本采集器在创建时一次性分配顶向下 32-bit BGRA `CreateDIBSection` 并持续复用，
//! 支持通过 `DrawIconEx` 将真实系统光标绘制到帧内。

use std::mem::size_of;
use std::ptr::null_mut;

use rustpin_core::{CapturedFrame, PhysicalRect};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC,
    HGDIOBJ, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, GetCursorInfo, GetIconInfo, CURSORINFO, CURSOR_SHOWING, DI_NORMAL, ICONINFO,
};

use crate::error::CaptureError;

pub(crate) struct GdiRegionCapturer {
    bounds: PhysicalRect,
    mem_dc: HDC,
    bitmap: HBITMAP,
    prev: HGDIOBJ,
    bits: *const u8,
    byte_len: usize,
}

// SAFETY: 句柄与 DIB 仅由独占它的录屏工作线程持有与析构，不跨线程并发访问。
unsafe impl Send for GdiRegionCapturer {}

impl GdiRegionCapturer {
    pub(crate) fn new(bounds: PhysicalRect) -> Result<Self, CaptureError> {
        if bounds.is_empty() {
            return Err(CaptureError::InvalidRegion);
        }
        let byte_len = (bounds.width as usize)
            .checked_mul(bounds.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(CaptureError::InvalidRegion)?;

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

        unsafe {
            let screen_dc = GetDC(HWND::default());
            if screen_dc.is_invalid() {
                return Err(CaptureError::NoMonitors);
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            let mut bits = null_mut();
            let bmp_res = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
            let _ = ReleaseDC(HWND::default(), screen_dc);

            if mem_dc.is_invalid() {
                return Err(CaptureError::NoMonitors);
            }
            let Ok(bitmap) = bmp_res else {
                let _ = DeleteDC(mem_dc);
                return Err(CaptureError::InvalidRegion);
            };
            if bitmap.is_invalid() || bits.is_null() {
                if !bitmap.is_invalid() {
                    let _ = DeleteObject(bitmap);
                }
                let _ = DeleteDC(mem_dc);
                return Err(CaptureError::InvalidRegion);
            }
            let prev = SelectObject(mem_dc, bitmap);
            Ok(Self {
                bounds,
                mem_dc,
                bitmap,
                prev,
                bits: bits.cast::<u8>(),
                byte_len,
            })
        }
    }

    pub(crate) fn capture_into(
        &mut self,
        dst: &mut CapturedFrame,
        draw_cursor: bool,
    ) -> Result<bool, CaptureError> {
        unsafe {
            let screen_dc = GetDC(HWND::default());
            if screen_dc.is_invalid() {
                return Err(CaptureError::NoMonitors);
            }
            let blit_res = BitBlt(
                self.mem_dc,
                0,
                0,
                self.bounds.width as i32,
                self.bounds.height as i32,
                screen_dc,
                self.bounds.x,
                self.bounds.y,
                SRCCOPY | CAPTUREBLT,
            );
            let _ = ReleaseDC(HWND::default(), screen_dc);
            blit_res?;

            if draw_cursor {
                draw_system_cursor(self.mem_dc, self.bounds);
            }

            if dst.bgra.len() != self.byte_len {
                dst.bgra.resize(self.byte_len, 0);
            }
            dst.bounds = self.bounds;
            std::ptr::copy_nonoverlapping(self.bits, dst.bgra.as_mut_ptr(), self.byte_len);
            for px in dst.bgra.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
        Ok(true)
    }
}

impl Drop for GdiRegionCapturer {
    fn drop(&mut self) {
        unsafe {
            if !self.mem_dc.is_invalid() {
                let _ = SelectObject(self.mem_dc, self.prev);
                if !self.bitmap.is_invalid() {
                    let _ = DeleteObject(self.bitmap);
                }
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

unsafe fn draw_system_cursor(mem_dc: HDC, bounds: PhysicalRect) {
    let mut ci = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    if GetCursorInfo(&mut ci).is_err() || (ci.flags.0 & CURSOR_SHOWING.0) == 0 {
        return;
    }
    let mut ii = ICONINFO::default();
    let (hot_x, hot_y) = if GetIconInfo(ci.hCursor, &mut ii).is_ok() {
        if !ii.hbmMask.is_invalid() {
            let _ = DeleteObject(ii.hbmMask);
        }
        if !ii.hbmColor.is_invalid() {
            let _ = DeleteObject(ii.hbmColor);
        }
        (ii.xHotspot as i32, ii.yHotspot as i32)
    } else {
        (0, 0)
    };
    let x = ci.ptScreenPos.x - bounds.x - hot_x;
    let y = ci.ptScreenPos.y - bounds.y - hot_y;
    let _ = DrawIconEx(mem_dc, x, y, ci.hCursor, 0, 0, 0, None, DI_NORMAL);
}
