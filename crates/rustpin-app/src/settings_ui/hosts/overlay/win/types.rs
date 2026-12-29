//! Windows GDI 蒙层底层缓冲、复用窗口池与按键/光标辅助类型。

use std::ptr::null_mut;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};

use rustpin_core::PhysicalRect;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::Ime::ImmGetVirtualKey;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, UnregisterHotKey, MAPVK_VSC_TO_VK, VK_BACK, VK_DELETE, VK_DOWN, VK_END,
    VK_ESCAPE, VK_F2, VK_HOME, VK_LEFT, VK_NEXT, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD,
    VK_PRIOR, VK_PROCESSKEY, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, LoadCursorW, RegisterClassW, SetCursor, CS_DBLCLKS, IDC_ARROW,
    IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE,
    IDC_SIZEWE, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::wndproc::overlay_wnd_proc;
use crate::overlay::{OverlayCursor, OverlayKey, OverlayShared};
use crate::settings_ui::bridge::*;

pub(super) const OVERLAY_CLASS: PCWSTR = w!("RustPin.OverlayGdi");
pub(super) const HOTKEY_ESC_OVERLAY: i32 = 9001;

static CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

/// 32bpp 自顶向下 BGRA `CreateDIBSection` RAII 封装，跨截屏会话复用以消除重复大块内存分配。
pub(super) struct GdiBackbuffer {
    pub(super) mem_dc: HDC,
    bitmap: HBITMAP,
    prev: HGDIOBJ,
    bits: *mut u8,
    byte_len: usize,
    pub(super) width: u32,
    pub(super) height: u32,
}

impl GdiBackbuffer {
    fn new(width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let byte_len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mem_dc = CreateCompatibleDC(None);
            if mem_dc.0.is_null() {
                return None;
            }
            let mut bits = null_mut();
            let Ok(bitmap) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(mem_dc);
                return None;
            };
            if bitmap.0.is_null() || bits.is_null() {
                if !bitmap.0.is_null() {
                    let _ = DeleteObject(bitmap);
                }
                let _ = DeleteDC(mem_dc);
                return None;
            }
            let prev = SelectObject(mem_dc, bitmap);
            Some(Self {
                mem_dc,
                bitmap,
                prev,
                bits: bits.cast::<u8>(),
                byte_len,
                width,
                height,
            })
        }
    }

    pub(super) fn as_bytes_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.byte_len) }
    }
}

impl Drop for GdiBackbuffer {
    fn drop(&mut self) {
        unsafe {
            if !self.mem_dc.0.is_null() {
                let _ = SelectObject(self.mem_dc, self.prev);
                if !self.bitmap.0.is_null() {
                    let _ = DeleteObject(self.bitmap);
                }
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

/// 池化复用的 Windows GDI 全屏置顶蒙层窗口（常驻隐藏，零 OpenGL / WGL 开销）。
pub(in crate::settings_ui) struct PooledOverlayWindow {
    pub(super) hwnd: HWND,
    pub(super) dib: Option<GdiBackbuffer>,
    pub(super) self_invalidated: bool,
    pub(super) force_full_blit: bool,
}

impl PooledOverlayWindow {
    pub(in crate::settings_ui) fn create_prewarmed() -> Option<Self> {
        register_overlay_class()?;
        let hinstance = unsafe { GetModuleHandleW(None).ok()? };
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                OVERLAY_CLASS,
                w!("RustPin Overlay"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                hinstance,
                None,
            )
            .ok()?
        };
        disable_dwm_transitions(hwnd);
        Some(Self {
            hwnd,
            dib: None,
            self_invalidated: false,
            force_full_blit: false,
        })
    }

    pub(super) fn ensure_dib(&mut self, width: u32, height: u32) -> Option<&mut GdiBackbuffer> {
        let need_new = self
            .dib
            .as_ref()
            .is_none_or(|d| d.width != width || d.height != height);
        if need_new {
            self.dib = GdiBackbuffer::new(width, height);
        }
        self.dib.as_mut()
    }

    /// 60s 托盘完全空闲巡检时释放后备 DIB 内存，保留轻量级隐藏 HWND。
    pub(in crate::settings_ui) fn release_idle_buffer(&mut self) {
        self.dib = None;
    }
}

impl Drop for PooledOverlayWindow {
    fn drop(&mut self) {
        self.dib = None;
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

pub(super) struct ActiveOverlayEntry {
    pub(super) monitor_index: usize,
    pub(super) bounds: PhysicalRect,
    pub(super) win: PooledOverlayWindow,
}

pub(super) type RefreshedPayload = (rustpin_core::CapturedFrame, Vec<Vec<u8>>);

pub(super) struct RefreshWorkerState {
    pub(super) stop: Arc<AtomicBool>,
    pub(super) latest: Arc<Mutex<Option<RefreshedPayload>>>,
}

pub(in crate::settings_ui) struct OverlaySlot {
    pub(super) shared: Arc<Mutex<OverlayShared>>,
    pub(super) entries: Vec<ActiveOverlayEntry>,
    pub(super) esc_hotkey_hwnd: Option<HWND>,
    pub(super) ocr_anim_timer: slint::Timer,
    pub(super) refresh_timer: slint::Timer,
    pub(super) refresh_tip_timer: slint::Timer,
    pub(super) refresh_worker: Option<RefreshWorkerState>,
    pub(super) refresh_active: bool,
    pub(super) pending_high_surrogate: Option<u16>,
    pub(super) suppress_next_ime_history_char: bool,
    /// 本次截图翻译浮层期间贴出的对比原图窗口 ID 列表，点击蒙层时保持其悬浮于蒙层之上。
    pub(super) overlay_pinned_ids: Vec<u64>,
}

impl Drop for OverlaySlot {
    fn drop(&mut self) {
        self.ocr_anim_timer.stop();
        self.refresh_timer.stop();
        self.refresh_tip_timer.stop();
        if let Some(worker) = self.refresh_worker.take() {
            worker
                .stop
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(hwnd) = self.esc_hotkey_hwnd.take() {
            unsafe {
                let _ = UnregisterHotKey(hwnd, HOTKEY_ESC_OVERLAY);
            }
        }
    }
}

pub(super) fn register_overlay_class() -> Option<()> {
    let mut ok = true;
    CLASS_REGISTERED.get_or_init(|| {
        let Ok(hinstance) = (unsafe { GetModuleHandleW(None) }) else {
            ok = false;
            return;
        };
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: OVERLAY_CLASS,
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }
    });
    ok.then_some(())
}

pub(super) fn disable_dwm_transitions(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    let val: u32 = 1;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&val as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }
}

fn cursor_resource(cursor: OverlayCursor) -> Option<PCWSTR> {
    match cursor {
        OverlayCursor::Arrow => Some(IDC_ARROW),
        OverlayCursor::Hand => Some(IDC_HAND),
        OverlayCursor::Cross => Some(IDC_CROSS),
        OverlayCursor::SizeAll => Some(IDC_SIZEALL),
        OverlayCursor::IBeam => Some(IDC_IBEAM),
        OverlayCursor::SizeNs => Some(IDC_SIZENS),
        OverlayCursor::SizeEw => Some(IDC_SIZEWE),
        OverlayCursor::SizeNwSe => Some(IDC_SIZENWSE),
        OverlayCursor::SizeNeSw => Some(IDC_SIZENESW),
        OverlayCursor::Hidden => None,
    }
}

pub(super) fn apply_win32_cursor(cursor: OverlayCursor) {
    unsafe {
        match cursor_resource(cursor) {
            Some(res) => {
                if let Ok(hcursor) = LoadCursorW(None, res) {
                    SetCursor(hcursor);
                }
            }
            None => {
                SetCursor(windows::Win32::UI::WindowsAndMessaging::HCURSOR::default());
            }
        }
    }
}

pub(super) fn map_vk_key(vk: u16, allow_printable: bool) -> Option<OverlayKey> {
    match vk {
        x if x == VK_ESCAPE.0 => Some(OverlayKey::Escape),
        x if x == VK_RETURN.0 => Some(OverlayKey::Return),
        x if x == VK_BACK.0 => Some(OverlayKey::Backspace),
        x if x == VK_DELETE.0 => Some(OverlayKey::Delete),
        x if x == VK_TAB.0 => Some(OverlayKey::Tab),
        x if x == VK_LEFT.0 => Some(OverlayKey::Left),
        x if x == VK_RIGHT.0 => Some(OverlayKey::Right),
        x if x == VK_UP.0 => Some(OverlayKey::Up),
        x if x == VK_DOWN.0 => Some(OverlayKey::Down),
        x if x == VK_HOME.0 => Some(OverlayKey::Home),
        x if x == VK_END.0 => Some(OverlayKey::End),
        x if x == VK_PRIOR.0 => Some(OverlayKey::PageUp),
        x if x == VK_NEXT.0 => Some(OverlayKey::PageDown),
        x if x == VK_F2.0 => Some(OverlayKey::F2),
        x if x == VK_SHIFT.0 => Some(OverlayKey::Shift),
        x if allow_printable && (b'A' as u16..=b'Z' as u16).contains(&x) => {
            Some(OverlayKey::Char((x as u8).to_ascii_lowercase() as char))
        }
        x if allow_printable && (b'0' as u16..=b'9' as u16).contains(&x) => {
            Some(OverlayKey::Char(x as u8 as char))
        }
        x if allow_printable && x == VK_OEM_MINUS.0 => Some(OverlayKey::Char('-')),
        x if allow_printable && x == VK_OEM_COMMA.0 => Some(OverlayKey::Char(',')),
        x if allow_printable && x == VK_OEM_PERIOD.0 => Some(OverlayKey::Char('.')),
        _ => None,
    }
}

pub(super) fn is_history_shortcut_vk(vk: u16) -> bool {
    vk == VK_OEM_COMMA.0 || vk == VK_OEM_PERIOD.0
}

/// 将中文输入法上屏的逗号/句号字符映射为对应的 Win32 虚拟键码。
pub(super) fn ime_history_char_to_vk(ch: char) -> Option<u16> {
    match ch {
        '，' => Some(VK_OEM_COMMA.0),
        '。' | '．' => Some(VK_OEM_PERIOD.0),
        _ => None,
    }
}

/// 从 `ImmGetVirtualKey` 与硬件扫描码反查结果中还原历史快捷键虚拟键码。
pub(super) fn resolve_ime_history_vk_from(vk: u16, imm_vk: u32, scancode_vk: u32) -> u16 {
    if vk != VK_PROCESSKEY.0 {
        return vk;
    }
    let candidate = if imm_vk != 0 && imm_vk != u32::from(VK_PROCESSKEY.0) {
        imm_vk as u16
    } else {
        scancode_vk as u16
    };
    if is_history_shortcut_vk(candidate) {
        candidate
    } else {
        vk
    }
}

/// 中文输入法开启时，按下 `,` / `.` 在 `WM_KEYDOWN` 中常以 `VK_PROCESSKEY` 到达；
/// 优先查 `ImmGetVirtualKey`，若已被 `TranslateMessage` 消费则用 `lParam` 扫描码反查物理键位。
pub(super) fn resolve_ime_history_vk(hwnd: HWND, vk: u16, lparam: LPARAM) -> u16 {
    if vk != VK_PROCESSKEY.0 {
        return vk;
    }
    let imm_vk = unsafe { ImmGetVirtualKey(hwnd) };
    let is_extended = (lparam.0 & (1 << 24)) != 0;
    let scancode = ((lparam.0 >> 16) & 0xFF) as u32;
    let scancode_vk = if !is_extended && scancode != 0 {
        unsafe { MapVirtualKeyW(scancode, MAPVK_VSC_TO_VK) }
    } else {
        0
    };
    resolve_ime_history_vk_from(vk, imm_vk, scancode_vk)
}

pub(super) fn set_suppress_next_ime_history_char(suppress: bool) {
    SLINT_CTX.with(|ctx_slot| {
        if let Ok(mut borrow) = ctx_slot.try_borrow_mut() {
            if let Some(slot) = borrow.as_mut().and_then(|ctx| ctx.overlay_slot.as_mut()) {
                slot.suppress_next_ime_history_char = suppress;
            }
        }
    });
}

pub(super) fn take_suppress_next_ime_history_char() -> bool {
    SLINT_CTX.with(|ctx_slot| {
        let Ok(mut borrow) = ctx_slot.try_borrow_mut() else {
            return false;
        };
        let Some(slot) = borrow.as_mut().and_then(|ctx| ctx.overlay_slot.as_mut()) else {
            return false;
        };
        std::mem::take(&mut slot.suppress_next_ime_history_char)
    })
}
