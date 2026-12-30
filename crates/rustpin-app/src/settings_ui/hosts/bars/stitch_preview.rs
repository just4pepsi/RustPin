//! Windows 原生 GDI 长截图实时缩略图窗口（零 OpenGL、支持 DWMWA_CLOAK 同步显现）。

use crate::settings_ui::bridge::*;

/// Windows 原生 GDI 长截图实时缩略图窗口（零 OpenGL、支持 `DWMWA_CLOAK` 同步显现）。
#[cfg(target_os = "windows")]
pub(in crate::settings_ui) struct WinStitchPreview {
    pub(super) hwnd: HWND,
    pub(super) excluded_from_capture: bool,
    mem_dc: windows::Win32::Graphics::Gdi::HDC,
    bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    prev: windows::Win32::Graphics::Gdi::HGDIOBJ,
    bits: *mut u8,
    width: u32,
    height: u32,
    pub(super) visible: bool,
    pub(super) cloaked: bool,
}

#[cfg(target_os = "windows")]
impl WinStitchPreview {
    fn ensure_class_registered() -> bool {
        use std::sync::OnceLock;
        use windows::core::w;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            RegisterClassW, CS_HREDRAW, CS_VREDRAW, WNDCLASSW,
        };
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        *REGISTERED.get_or_init(|| unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(stitch_preview_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: w!("RustPin.StitchPreviewWin32"),
                ..Default::default()
            };
            RegisterClassW(&wc) != 0
        })
    }

    pub(super) fn create() -> Option<Self> {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Graphics::Gdi::{HBITMAP, HDC, HGDIOBJ};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
        };
        if !Self::ensure_class_registered() {
            return None;
        }
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                w!("RustPin.StitchPreviewWin32"),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                hinst,
                None,
            )
            .ok()?
        };
        hollow_frame::disable_window_transitions(hwnd);
        hollow_frame::set_window_cloaked(hwnd, true);
        // 在首次显示前设置，复用该 HWND 时仍然生效，避免每次采集都要隐藏和恢复窗口。
        let excluded_from_capture = crate::floating_ui::exclude_window_from_capture(hwnd);
        Some(Self {
            hwnd,
            excluded_from_capture,
            mem_dc: HDC::default(),
            bitmap: HBITMAP::default(),
            prev: HGDIOBJ::default(),
            bits: std::ptr::null_mut(),
            width: 0,
            height: 0,
            visible: false,
            cloaked: true,
        })
    }

    fn ensure_dib(&mut self, w: u32, h: u32) -> bool {
        use std::mem::size_of;
        use std::ptr::null_mut;
        use windows::Win32::Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
        };
        if self.width == w && self.height == h && !self.bits.is_null() {
            return true;
        }
        self.release_dib();
        if w == 0 || h == 0 {
            return false;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mem_dc = CreateCompatibleDC(None);
            if mem_dc.is_invalid() {
                return false;
            }
            let mut bits = null_mut();
            let Ok(bitmap) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(mem_dc);
                return false;
            };
            if bitmap.is_invalid() || bits.is_null() {
                if !bitmap.is_invalid() {
                    let _ = DeleteObject(bitmap);
                }
                let _ = DeleteDC(mem_dc);
                return false;
            }
            let prev = SelectObject(mem_dc, bitmap);
            self.mem_dc = mem_dc;
            self.bitmap = bitmap;
            self.prev = prev;
            self.bits = bits.cast::<u8>();
            self.width = w;
            self.height = h;
        }
        let _ = (HDC::default(), HBITMAP::default(), HGDIOBJ::default());
        true
    }

    fn release_dib(&mut self) {
        use windows::Win32::Graphics::Gdi::{
            DeleteDC, DeleteObject, SelectObject, HBITMAP, HDC, HGDIOBJ,
        };
        unsafe {
            if !self.mem_dc.is_invalid() {
                let _ = SelectObject(self.mem_dc, self.prev);
                if !self.bitmap.is_invalid() {
                    let _ = DeleteObject(self.bitmap);
                }
                let _ = DeleteDC(self.mem_dc);
            }
        }
        self.mem_dc = HDC::default();
        self.bitmap = HBITMAP::default();
        self.prev = HGDIOBJ::default();
        self.bits = std::ptr::null_mut();
        self.width = 0;
        self.height = 0;
    }

    pub(super) fn update_pixels(&mut self, w: u32, h: u32, bgra: &[u8]) -> bool {
        let byte_len = (w as usize).saturating_mul(h as usize).saturating_mul(4);
        if byte_len == 0 || bgra.len() < byte_len || !self.ensure_dib(w, h) {
            return false;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), self.bits, byte_len);
        }
        true
    }

    pub(super) fn hwnd_raw(&self) -> isize {
        self.hwnd.0 as isize
    }

    pub(super) fn reveal(&mut self) {
        if self.visible && self.cloaked {
            hollow_frame::set_window_cloaked(self.hwnd, false);
            self.cloaked = false;
        }
    }

    /// 标记隐藏并返回待脱锁调用 `ShowWindow(SW_HIDE)` 的窗口句柄，避免在持有 `SLINT_CTX` 借用时触发同步 Win32 消息。
    pub(super) fn take_hide_hwnd(&mut self) -> Option<HWND> {
        if self.visible {
            self.visible = false;
            self.cloaked = true;
            Some(self.hwnd)
        } else {
            None
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for WinStitchPreview {
    fn drop(&mut self) {
        self.release_dib();
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.hwnd);
            }
        }
    }
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn stitch_preview_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::Graphics::Gdi::{BeginPaint, BitBlt, EndPaint, PAINTSTRUCT, SRCCOPY};
    use windows::Win32::UI::WindowsAndMessaging::{DefWindowProcW, WM_ERASEBKGND, WM_PAINT};

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let dc_info = SLINT_CTX.with(|slot| {
                let b = slot.try_borrow().ok()?;
                let p = b.as_ref()?.win_stitch_preview.as_ref()?;
                if p.hwnd == hwnd && !p.mem_dc.is_invalid() && p.width > 0 && p.height > 0 {
                    Some((p.mem_dc, p.width as i32, p.height as i32))
                } else {
                    None
                }
            });
            if let Some((mem_dc, w, h)) = dc_info {
                let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
