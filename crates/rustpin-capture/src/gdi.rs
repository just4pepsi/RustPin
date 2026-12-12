use std::mem::size_of;
use std::ptr::null_mut;

use rustpin_core::{CapturedFrame, PhysicalRect};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP,
    HBRUSH, HDC, HGDIOBJ, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, GetCursorInfo, GetIconInfo, CURSORINFO, CURSOR_SHOWING, DI_NORMAL, ICONINFO,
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
    let dib = unsafe { CreateDIBSection(mem_dc.0, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)? };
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

/// 可复用的区域 GDI 连续抓屏器（面向录屏高频采样）：
///
/// 仅在会话创建时分配一次 `CreateCompatibleDC` + `CreateDIBSection`，每帧复用同一块
/// 内存位图与目标 `CapturedFrame` 缓冲区，消除 30/60FPS 录屏时的 GDI 句柄抖动与堆分配；
/// 同时可选通过 `GetCursorInfo + DrawIconEx` 将系统真实鼠标光标合成进录屏画面。
pub struct GdiRegionCapturer {
    bounds: PhysicalRect,
    // Rust 按字段声明顺序析构：Drop 恢复旧位图后依次释放 _dib -> mem_dc -> screen_dc。
    _dib: OwnedBitmap,
    mem_dc: MemoryDc,
    screen_dc: ScreenDc,
    prev: HGDIOBJ,
    bits: *const u8,
    byte_len: usize,
}

impl GdiRegionCapturer {
    pub fn new(bounds: PhysicalRect) -> Result<Self, CaptureError> {
        if bounds.is_empty() {
            return Err(CaptureError::NoMonitors);
        }
        let screen_dc = ScreenDc::acquire()?;
        let raw_mem_dc = unsafe { CreateCompatibleDC(screen_dc.0) };
        if raw_mem_dc.is_invalid() {
            return Err(CaptureError::Win32(windows::core::Error::from_win32()));
        }
        let mem_dc = MemoryDc(raw_mem_dc);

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
        let dib = unsafe { CreateDIBSection(mem_dc.0, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)? };
        let dib = OwnedBitmap(dib);
        let prev = unsafe { SelectObject(mem_dc.0, dib.0) };
        let byte_len = (bounds.width as usize) * (bounds.height as usize) * 4;

        Ok(Self {
            bounds,
            screen_dc,
            mem_dc,
            _dib: dib,
            prev,
            bits: bits as *const u8,
            byte_len,
        })
    }

    pub const fn bounds(&self) -> PhysicalRect {
        self.bounds
    }

    /// 零分配抓取当前区域帧到 `dst`，可选叠加系统真实鼠标指针。
    pub fn capture_into(
        &mut self,
        dst: &mut CapturedFrame,
        draw_cursor: bool,
    ) -> Result<(), CaptureError> {
        unsafe {
            BitBlt(
                self.mem_dc.0,
                0,
                0,
                self.bounds.width as i32,
                self.bounds.height as i32,
                self.screen_dc.0,
                self.bounds.x,
                self.bounds.y,
                SRCCOPY | CAPTUREBLT,
            )?;
        }

        if draw_cursor {
            draw_system_cursor(self.mem_dc.0, self.bounds);
        }

        if dst.bgra.len() != self.byte_len {
            dst.bgra.resize(self.byte_len, 0);
        }
        dst.bounds = self.bounds;
        unsafe {
            std::ptr::copy_nonoverlapping(self.bits, dst.bgra.as_mut_ptr(), self.byte_len);
        }
        Ok(())
    }
}

impl Drop for GdiRegionCapturer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem_dc.0, self.prev);
        }
    }
}

/// 将当前可见的系统鼠标指针（含热点偏移）合成到录制内存 DC 上。
fn draw_system_cursor(mem_dc: HDC, bounds: PhysicalRect) {
    unsafe {
        let mut ci = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        if GetCursorInfo(&mut ci).is_err()
            || (ci.flags.0 & CURSOR_SHOWING.0) == 0
            || ci.hCursor.is_invalid()
        {
            return;
        }
        let mut icon_info = ICONINFO::default();
        let (hx, hy) = if GetIconInfo(ci.hCursor, &mut icon_info).is_ok() {
            if !icon_info.hbmMask.is_invalid() {
                let _ = DeleteObject(icon_info.hbmMask);
            }
            if !icon_info.hbmColor.is_invalid() {
                let _ = DeleteObject(icon_info.hbmColor);
            }
            (icon_info.xHotspot as i32, icon_info.yHotspot as i32)
        } else {
            (0, 0)
        };

        let cx = ci.ptScreenPos.x - bounds.x - hx;
        let cy = ci.ptScreenPos.y - bounds.y - hy;
        if cx > bounds.width as i32 + 64 || cy > bounds.height as i32 + 64 || cx < -64 || cy < -64 {
            return;
        }
        let _ = DrawIconEx(
            mem_dc,
            cx,
            cy,
            ci.hCursor,
            0,
            0,
            0,
            HBRUSH::default(),
            DI_NORMAL,
        );
    }
}
