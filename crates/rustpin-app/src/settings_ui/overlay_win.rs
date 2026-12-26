//! Windows 专属无边框置顶 GDI 蒙层宿主实现（CreateDIBSection + 脏区 BitBlt 窗口池）。

#[path = "overlay_win_refresh.rs"]
mod refresh;

use self::refresh::{start_live_refresh, stop_live_refresh};
use std::ptr::null_mut;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rustpin_core::{PhysicalPoint, PhysicalRect};
use tracing::{error, info};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EndPaint,
    GetUpdateRect, InvalidateRect, SelectObject, UpdateWindow, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::Ime::{
    ImmGetContext, ImmGetVirtualKey, ImmReleaseContext, ImmSetCompositionWindow, CFS_POINT,
    COMPOSITIONFORM,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, MapVirtualKeyW, RegisterHotKey, ReleaseCapture, SetCapture, SetFocus,
    UnregisterHotKey, HOT_KEY_MODIFIERS, MAPVK_VSC_TO_VK, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN,
    VK_END, VK_ESCAPE, VK_F2, VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_OEM_COMMA, VK_OEM_MINUS,
    VK_OEM_PERIOD, VK_PRIOR, VK_PROCESSKEY, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, LoadCursorW, RegisterClassW, SetCursor,
    SetForegroundWindow, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, CS_DBLCLKS, HTCLIENT,
    HWND_TOPMOST, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS,
    IDC_SIZENWSE, IDC_SIZEWE, SWP_HIDEWINDOW, SWP_NOACTIVATE, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE,
    WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_CAPTURECHANGED, WM_CHAR, WM_ERASEBKGND, WM_HOTKEY,
    WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SYSKEYDOWN, WM_XBUTTONDOWN, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::super::*;
use crate::overlay::{
    notify_controller_done, OverlayCursor, OverlayEffects, OverlayKey, OverlayShared,
};

const OVERLAY_CLASS: PCWSTR = w!("RustPin.OverlayGdi");
const HOTKEY_ESC_OVERLAY: i32 = 9001;

static CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

/// 32bpp 自顶向下 BGRA `CreateDIBSection` RAII 封装，跨截屏会话复用以消除重复大块内存分配。
struct GdiBackbuffer {
    mem_dc: HDC,
    bitmap: HBITMAP,
    prev: HGDIOBJ,
    bits: *mut u8,
    byte_len: usize,
    width: u32,
    height: u32,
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

    fn as_bytes_mut(&mut self) -> &mut [u8] {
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
pub(in super::super) struct PooledOverlayWindow {
    hwnd: HWND,
    dib: Option<GdiBackbuffer>,
    self_invalidated: bool,
    force_full_blit: bool,
}

impl PooledOverlayWindow {
    pub(in super::super) fn create_prewarmed() -> Option<Self> {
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

    fn ensure_dib(&mut self, width: u32, height: u32) -> Option<&mut GdiBackbuffer> {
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
    pub(in super::super) fn release_idle_buffer(&mut self) {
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

struct ActiveOverlayEntry {
    monitor_index: usize,
    bounds: PhysicalRect,
    win: PooledOverlayWindow,
}

type RefreshedPayload = (rustpin_core::CapturedFrame, Vec<Vec<u8>>);

struct RefreshWorkerState {
    stop: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<RefreshedPayload>>>,
}

pub(in super::super) struct OverlaySlot {
    shared: Arc<Mutex<OverlayShared>>,
    entries: Vec<ActiveOverlayEntry>,
    esc_hotkey_hwnd: Option<HWND>,
    ocr_anim_timer: slint::Timer,
    refresh_timer: slint::Timer,
    refresh_tip_timer: slint::Timer,
    refresh_worker: Option<RefreshWorkerState>,
    refresh_active: bool,
    pending_high_surrogate: Option<u16>,
    suppress_next_ime_history_char: bool,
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

fn register_overlay_class() -> Option<()> {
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

fn disable_dwm_transitions(hwnd: HWND) {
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

fn apply_win32_cursor(cursor: OverlayCursor) {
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

fn map_vk_key(vk: u16, allow_printable: bool) -> Option<OverlayKey> {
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

fn is_history_shortcut_vk(vk: u16) -> bool {
    vk == VK_OEM_COMMA.0 || vk == VK_OEM_PERIOD.0
}

/// 将中文输入法上屏的逗号/句号字符映射为对应的 Win32 虚拟键码。
fn ime_history_char_to_vk(ch: char) -> Option<u16> {
    match ch {
        '，' => Some(VK_OEM_COMMA.0),
        '。' | '．' => Some(VK_OEM_PERIOD.0),
        _ => None,
    }
}

/// 从 `ImmGetVirtualKey` 与硬件扫描码反查结果中还原历史快捷键虚拟键码。
fn resolve_ime_history_vk_from(vk: u16, imm_vk: u32, scancode_vk: u32) -> u16 {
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
fn resolve_ime_history_vk(hwnd: HWND, vk: u16, lparam: LPARAM) -> u16 {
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

fn set_suppress_next_ime_history_char(suppress: bool) {
    SLINT_CTX.with(|ctx_slot| {
        if let Ok(mut borrow) = ctx_slot.try_borrow_mut() {
            if let Some(slot) = borrow.as_mut().and_then(|ctx| ctx.overlay_slot.as_mut()) {
                slot.suppress_next_ime_history_char = suppress;
            }
        }
    });
}

fn take_suppress_next_ime_history_char() -> bool {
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

/// 隐藏当前 GDI 蒙层窗口并归还复用池（零黑屏、零闪烁、不销毁窗口与 DIB）。
fn recycle_overlay_slot(mut slot: OverlaySlot) {
    slot.ocr_anim_timer.stop();
    slot.refresh_timer.stop();
    slot.refresh_tip_timer.stop();
    if let Some(worker) = slot.refresh_worker.take() {
        worker
            .stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if slot.refresh_active {
        for entry in &slot.entries {
            unsafe {
                let _ = SetWindowDisplayAffinity(entry.win.hwnd, WDA_NONE);
            }
        }
        slot.refresh_active = false;
    }
    if let Some(hwnd) = slot.esc_hotkey_hwnd.take() {
        unsafe {
            let _ = UnregisterHotKey(hwnd, HOTKEY_ESC_OVERLAY);
        }
    }
    let captured = unsafe { GetCapture() };
    let mut recycled = Vec::with_capacity(slot.entries.len());
    for mut entry in std::mem::take(&mut slot.entries) {
        if !captured.0.is_null() && captured == entry.win.hwnd {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        unsafe {
            let _ = ShowWindow(entry.win.hwnd, SW_HIDE);
        }
        entry.win.self_invalidated = false;
        entry.win.force_full_blit = false;
        recycled.push(entry.win);
    }
    SLINT_CTX.with(|ctx_slot| {
        if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
            ctx.overlay_pool.extend(recycled);
        }
    });
}

/// 为当前会话的所有显示器标记异步脏区重绘（由 Windows 自动合并至显示器刷新率）。
fn invalidate_overlay_windows(id: u64) {
    let flags = SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        let slot = ctx.overlay_slot.as_mut()?;
        let (anim, want_tip) = {
            let guard = slot.shared.lock().ok()?;
            if guard.id != id || guard.is_finished() {
                return None;
            }
            (
                guard.is_ocr_anim_active(),
                guard.wants_refresh_tooltip_delay(),
            )
        };
        for entry in &mut slot.entries {
            if !entry.win.self_invalidated {
                unsafe {
                    let mut existing = RECT::default();
                    if GetUpdateRect(entry.win.hwnd, Some(&mut existing), false).as_bool() {
                        entry.win.force_full_blit = true;
                    }
                    let _ = InvalidateRect(entry.win.hwnd, None, false);
                }
                entry.win.self_invalidated = true;
            }
        }
        Some((anim, want_tip))
    });
    if let Some((active, want_tip)) = flags {
        update_ocr_anim_timer(id, active);
        update_refresh_tip_timer(id, want_tip);
    }
}

fn update_refresh_tip_timer(id: u64, want_delay: bool) {
    SLINT_CTX.with(|ctx_slot| {
        let borrow = ctx_slot.borrow();
        let Some(slot) = borrow.as_ref().and_then(|ctx| ctx.overlay_slot.as_ref()) else {
            return;
        };
        if !slot.shared.lock().is_ok_and(|g| g.id == id) {
            return;
        }
        if want_delay {
            if !slot.refresh_tip_timer.running() {
                slot.refresh_tip_timer.start(
                    slint::TimerMode::SingleShot,
                    Duration::from_millis(450),
                    move || {
                        let shown = SLINT_CTX.with(|c| {
                            c.borrow()
                                .as_ref()
                                .and_then(|ctx| ctx.overlay_slot.as_ref())
                                .and_then(|s| {
                                    s.shared.lock().ok().map(|mut g| {
                                        g.id == id && g.show_refresh_tooltip_if_hovered()
                                    })
                                })
                                .unwrap_or(false)
                        });
                        if shown {
                            invalidate_overlay_windows(id);
                        }
                    },
                );
            }
        } else if slot.refresh_tip_timer.running() {
            slot.refresh_tip_timer.stop();
        }
    });
}

fn update_ocr_anim_timer(id: u64, active: bool) {
    SLINT_CTX.with(|ctx_slot| {
        let borrow = ctx_slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        let Some(slot) = ctx.overlay_slot.as_ref() else {
            return;
        };
        if !slot.shared.lock().is_ok_and(|g| g.id == id) {
            return;
        }
        if active {
            if !slot.ocr_anim_timer.running() {
                slot.ocr_anim_timer.start(
                    slint::TimerMode::Repeated,
                    Duration::from_millis(16),
                    move || {
                        let ticked = SLINT_CTX.with(|c| {
                            c.borrow()
                                .as_ref()
                                .and_then(|ctx| ctx.overlay_slot.as_ref())
                                .and_then(|s| {
                                    s.shared
                                        .lock()
                                        .ok()
                                        .map(|mut g| (g.id == id, g.tick_ocr_anim()))
                                })
                                .is_some_and(|(same, t)| same && t)
                        });
                        if ticked {
                            invalidate_overlay_windows(id);
                        } else {
                            update_ocr_anim_timer(id, false);
                        }
                    },
                );
            }
        } else if slot.ocr_anim_timer.running() {
            slot.ocr_anim_timer.stop();
        }
    });
}

fn apply_overlay_effects(id: u64, effects: OverlayEffects) {
    if let Some(url) = effects.open_url {
        open_url(&url);
    }
    if effects.finish {
        finish_overlay_on_slint_thread(id);
        return;
    }
    if effects.start_refresh {
        start_live_refresh(id);
    } else if effects.stop_refresh {
        stop_live_refresh(id);
    }
    invalidate_overlay_windows(id);
}

fn finish_overlay_on_slint_thread(id: u64) {
    let removed = SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        let matches = ctx
            .overlay_slot
            .as_ref()
            .is_some_and(|s| s.shared.lock().is_ok_and(|g| g.id == id));
        if matches {
            ctx.overlay_slot.take()
        } else {
            None
        }
    });
    let Some(slot) = removed else {
        return;
    };
    let should_notify = slot
        .shared
        .lock()
        .ok()
        .is_some_and(|mut g| g.take_done_notification());
    recycle_overlay_slot(slot);
    if should_notify {
        notify_controller_done();
    }
}

pub(in super::super) fn close_overlay_on_slint_thread(id: u64) {
    let removed = SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        let matches = ctx
            .overlay_slot
            .as_ref()
            .is_some_and(|s| s.shared.lock().is_ok_and(|g| g.id == id));
        if matches {
            ctx.overlay_slot.take()
        } else {
            None
        }
    });
    if let Some(slot) = removed {
        recycle_overlay_slot(slot);
    }
}

pub(in super::super) fn wake_overlay_on_slint_thread(id: u64) {
    let changed = SLINT_CTX.with(|ctx_slot| {
        let borrow = ctx_slot.borrow();
        let ctx = borrow.as_ref()?;
        let slot = ctx.overlay_slot.as_ref()?;
        let mut guard = slot.shared.lock().ok()?;
        if guard.id != id || guard.is_finished() {
            return None;
        }
        Some(guard.drain_async_results())
    });
    if changed == Some(true) {
        invalidate_overlay_windows(id);
    }
}

/// 60s 完全空闲巡检调用：释放池中隐藏窗口的 DIB 像素缓冲以降低常驻内存。
pub(in super::super) fn release_idle_overlay_buffers_on_slint_thread() {
    SLINT_CTX.with(|ctx_slot| {
        if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
            if ctx.overlay_slot.is_none() {
                for entry in &mut ctx.overlay_pool {
                    entry.release_idle_buffer();
                }
            }
        }
    });
}

pub(in super::super) fn open_overlay_on_slint_thread(shared: Arc<Mutex<OverlayShared>>) {
    let t0 = Instant::now();
    let (count, focus_idx) = match shared.lock() {
        Ok(g) => {
            if g.is_finished() {
                return;
            }
            (g.monitor_count(), g.initial_focus_monitor)
        }
        Err(_) => return,
    };

    // 先归还可能残留的旧会话窗口。
    let prev = SLINT_CTX.with(|ctx_slot| {
        ctx_slot
            .borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.overlay_slot.take())
    });
    if let Some(old) = prev {
        recycle_overlay_slot(old);
    }

    let mut pooled = SLINT_CTX.with(|ctx_slot| {
        ctx_slot
            .borrow_mut()
            .as_mut()
            .map(|ctx| std::mem::take(&mut ctx.overlay_pool))
            .unwrap_or_default()
    });
    let reused_count = pooled.len().min(count);

    let mut active_entries = Vec::with_capacity(count);
    for idx in 0..count {
        let Some((bounds, _)) = shared.lock().ok().and_then(|g| g.monitor_geometry(idx)) else {
            continue;
        };
        let mut win = match pooled.pop() {
            Some(w) => w,
            None => match PooledOverlayWindow::create_prewarmed() {
                Some(w) => w,
                None => {
                    error!("创建 Win32 GDI 截图蒙层窗口失败 (monitor {idx})");
                    continue;
                }
            },
        };
        let want_w = bounds.width.max(1);
        let want_h = bounds.height.max(1);
        let Some(dib) = win.ensure_dib(want_w, want_h) else {
            error!("分配 GDI DIB 后备缓冲失败 (monitor {idx}, {want_w}x{want_h})");
            pooled.push(win);
            continue;
        };

        // 窗口仍隐藏时即直接渲染首帧到 DIB，后续 ShowWindow + UpdateWindow 原子贴出完整画面，零黑屏/灰闪。
        if let Ok(mut guard) = shared.lock() {
            let _ = guard.render_monitor_into_bgra(idx, dib.as_bytes_mut());
        }

        unsafe {
            let _ = SetWindowPos(
                win.hwnd,
                HWND_TOPMOST,
                bounds.x,
                bounds.y,
                want_w as i32,
                want_h as i32,
                SWP_NOACTIVATE | SWP_HIDEWINDOW,
            );
        }
        win.self_invalidated = false;
        win.force_full_blit = true;

        active_entries.push(ActiveOverlayEntry {
            monitor_index: idx,
            bounds,
            win,
        });
    }

    if !pooled.is_empty() {
        SLINT_CTX.with(|ctx_slot| {
            if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
                ctx.overlay_pool.extend(pooled);
            }
        });
    }

    if active_entries.is_empty() {
        error!("没有任何 Win32 GDI 蒙层窗口创建成功，已中止本次截图会话");
        let should_notify = shared.lock().ok().is_some_and(|mut g| {
            g.cancel_for_host_error();
            g.take_done_notification()
        });
        if should_notify {
            notify_controller_done();
        }
        return;
    }

    let show_list: Vec<(HWND, bool)> = active_entries
        .iter()
        .map(|e| (e.win.hwnd, e.monitor_index == focus_idx))
        .collect();
    let focus_hwnd = show_list
        .iter()
        .find_map(|&(h, is_focus)| is_focus.then_some(h))
        .or_else(|| show_list.first().map(|&(h, _)| h));

    let esc_hotkey_hwnd = focus_hwnd.filter(|&hwnd| unsafe {
        RegisterHotKey(
            hwnd,
            HOTKEY_ESC_OVERLAY,
            HOT_KEY_MODIFIERS(0),
            VK_ESCAPE.0 as u32,
        )
        .is_ok()
    });

    let shown = active_entries.len();
    SLINT_CTX.with(|ctx_slot| {
        if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
            ctx.overlay_slot = Some(OverlaySlot {
                shared: Arc::clone(&shared),
                entries: active_entries,
                esc_hotkey_hwnd,
                ocr_anim_timer: slint::Timer::default(),
                refresh_timer: slint::Timer::default(),
                refresh_tip_timer: slint::Timer::default(),
                refresh_worker: None,
                refresh_active: false,
                pending_high_surrogate: None,
                suppress_next_ime_history_char: false,
            });
        }
    });

    // 释放 SLINT_CTX 借用后再显窗并同步刷出首帧，避免 WM_PAINT 重入借用冲突。
    for &(hwnd, is_focus) in &show_list {
        unsafe {
            let _ = ShowWindow(hwnd, if is_focus { SW_SHOW } else { SW_SHOWNOACTIVATE });
            let _ = InvalidateRect(hwnd, None, false);
            let _ = UpdateWindow(hwnd);
        }
    }
    if let Some(hwnd) = focus_hwnd {
        unsafe {
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(hwnd);
        }
    }

    info!(
        monitors = shown,
        reused = reused_count,
        host_show_ms = t0.elapsed().as_millis(),
        "overlay windows presented (gdi)"
    );
}

fn lookup_hwnd_context(
    hwnd: HWND,
) -> Option<(u64, usize, PhysicalRect, Arc<Mutex<OverlayShared>>)> {
    SLINT_CTX.with(|ctx_slot| {
        let borrow = ctx_slot.try_borrow().ok()?;
        let ctx = borrow.as_ref()?;
        let slot = ctx.overlay_slot.as_ref()?;
        let entry = slot.entries.iter().find(|e| e.win.hwnd == hwnd)?;
        let id = slot.shared.lock().ok()?.id;
        Some((
            id,
            entry.monitor_index,
            entry.bounds,
            Arc::clone(&slot.shared),
        ))
    })
}

fn handle_paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };

    let paint_plan = SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.try_borrow_mut().ok()?;
        let ctx = borrow.as_mut()?;
        let slot = ctx.overlay_slot.as_mut()?;
        let entry = slot.entries.iter_mut().find(|e| e.win.hwnd == hwnd)?;

        let was_self = entry.win.self_invalidated;
        let force_full = entry.win.force_full_blit;
        entry.win.self_invalidated = false;
        entry.win.force_full_blit = false;

        let dib = entry.win.dib.as_mut()?;
        let (mem_dc, dib_w, dib_h) = (dib.mem_dc, dib.width as i32, dib.height as i32);

        let blit =
            slot.shared.lock().ok().and_then(|mut g| {
                g.render_monitor_into_bgra(entry.monitor_index, dib.as_bytes_mut())
            });

        let (full_blit, dirty_rects) = match blit {
            Some(b) => (!was_self || force_full || b.full_redraw, b.dirty_rects),
            None => (true, Vec::new()),
        };
        Some((mem_dc, dib_w, dib_h, full_blit, dirty_rects))
    });

    if let Some((mem_dc, dib_w, dib_h, full_blit, dirty_rects)) = paint_plan {
        unsafe {
            if full_blit {
                let x = ps.rcPaint.left.clamp(0, dib_w);
                let y = ps.rcPaint.top.clamp(0, dib_h);
                let r = ps.rcPaint.right.clamp(x, dib_w);
                let b = ps.rcPaint.bottom.clamp(y, dib_h);
                if r > x && b > y {
                    let _ = BitBlt(hdc, x, y, r - x, b - y, mem_dc, x, y, SRCCOPY);
                }
            } else {
                for rect in &dirty_rects {
                    let x = rect.x.clamp(0, dib_w);
                    let y = rect.y.clamp(0, dib_h);
                    let r = rect.right().clamp(x, dib_w);
                    let b = rect.bottom().clamp(y, dib_h);
                    if r > x && b > y {
                        let _ = BitBlt(hdc, x, y, r - x, b - y, mem_dc, x, y, SRCCOPY);
                    }
                }
            }
        }
    }

    unsafe {
        let _ = EndPaint(hwnd, &ps);
    }
}

fn decode_wm_char(code_unit: u16) -> Option<char> {
    // 支持 UTF-16 代理对（Emoji 与扩展区汉字）。
    SLINT_CTX.with(|ctx_slot| {
        let mut borrow = ctx_slot.try_borrow_mut().ok()?;
        let slot = borrow.as_mut()?.overlay_slot.as_mut()?;
        if (0xD800..=0xDBFF).contains(&code_unit) {
            slot.pending_high_surrogate = Some(code_unit);
            return None;
        }
        if (0xDC00..=0xDFFF).contains(&code_unit) {
            let hi = slot.pending_high_surrogate.take()? as u32;
            let lo = code_unit as u32;
            let cp = 0x10000 + (((hi - 0xD800) << 10) | (lo - 0xDC00));
            return char::from_u32(cp);
        }
        slot.pending_high_surrogate = None;
        char::from_u32(u32::from(code_unit))
    })
}

fn point_from_lparam(bounds: PhysicalRect, lparam: LPARAM) -> PhysicalPoint {
    let lx = (lparam.0 & 0xFFFF) as i16 as i32;
    let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    PhysicalPoint::new(bounds.x + lx, bounds.y + ly)
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            handle_paint(hwnd);
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                if let Some((_, _, _, shared)) = lookup_hwnd_context(hwnd) {
                    if let Ok(guard) = shared.lock() {
                        apply_win32_cursor(guard.cursor_for_current());
                        return LRESULT(1);
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let Some((id, monitor_index, bounds, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let pt = point_from_lparam(bounds, lparam);
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let (effects, cursor) = match shared.lock() {
                Ok(mut g) if !g.is_finished() => {
                    let e = g.pointer_move(monitor_index, pt, shift);
                    (e, g.cursor_for_current())
                }
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            apply_win32_cursor(cursor);
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            let Some((id, monitor_index, bounds, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let _ = SetFocus(hwnd);
            if msg == WM_LBUTTONDOWN {
                SetCapture(hwnd);
            }
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            if msg == WM_MBUTTONDOWN {
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                let effects = match shared.lock() {
                    Ok(mut g) if !g.is_finished() => g.dispatch_system_mouse(
                        rustpin_platform::MouseButtonKey::Middle,
                        ctrl,
                        alt,
                        shift,
                    ),
                    _ => return LRESULT(0),
                };
                apply_overlay_effects(id, effects);
                return LRESULT(0);
            }
            let button = if msg == WM_LBUTTONDOWN { 0 } else { 1 };
            let pt = point_from_lparam(bounds, lparam);
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => g.pointer_down(monitor_index, pt, button, shift),
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_XBUTTONDOWN => {
            let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let xbtn = ((wparam.0 >> 16) & 0xFFFF) as u16;
            let mouse_btn = match xbtn {
                1 => rustpin_platform::MouseButtonKey::X1,
                2 => rustpin_platform::MouseButtonKey::X2,
                _ => return LRESULT(0),
            };
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => {
                    g.dispatch_system_mouse(mouse_btn, ctrl, alt, shift)
                }
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(1)
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            if msg == WM_LBUTTONUP && GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
            let Some((id, _, bounds, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let button = match msg {
                WM_LBUTTONUP => 0,
                WM_RBUTTONUP => 1,
                _ => 2,
            };
            let pt = point_from_lparam(bounds, lparam);
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => g.pointer_up(pt, button, shift),
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let Some((id, _, bounds, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let pt = point_from_lparam(bounds, lparam);
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => g.double_click(pt),
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16;
            if delta == 0 {
                return LRESULT(0);
            }
            let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let (dx, dy) = if msg == WM_MOUSEHWHEEL {
                (-(delta as f32), 0.0)
            } else {
                (0.0, delta as f32)
            };
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => g.wheel_scroll(dx, dy, ctrl, shift),
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_IME_STARTCOMPOSITION => {
            // 将中文输入法候选框精确定位至当前文字标注或水印输入框下方。
            if let Some((_, monitor_index, _, shared)) = lookup_hwnd_context(hwnd) {
                let target = shared.lock().ok().and_then(|g| g.ime_target(monitor_index));
                if let Some((px, py, ph)) = target {
                    let himc = ImmGetContext(hwnd);
                    if !himc.0.is_null() {
                        let cf = COMPOSITIONFORM {
                            dwStyle: CFS_POINT,
                            ptCurrentPos: POINT {
                                x: px,
                                y: py + ph as i32 + 4,
                            },
                            ..Default::default()
                        };
                        let _ = ImmSetCompositionWindow(himc, &cf);
                        let _ = ImmReleaseContext(hwnd, himc);
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CHAR => {
            let Some(ch) = decode_wm_char((wparam.0 & 0xFFFF) as u16) else {
                return LRESULT(0);
            };
            // 控制字符（Enter/Backspace/Esc/Tab 等）统一在 WM_KEYDOWN 处理，避免重复触发。
            if ch < ' ' {
                return LRESULT(0);
            }
            let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let suppressed = take_suppress_next_ime_history_char();
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => {
                    if g.is_text_input_active() {
                        g.key_down(OverlayKey::Char(ch), false, shift)
                    } else if !suppressed && !ctrl && !alt {
                        // 兜底处理未携带物理扫描码的虚拟键盘或输入法直出中文逗号/句号。
                        let Some(mapped_vk) = ime_history_char_to_vk(ch) else {
                            return LRESULT(0);
                        };
                        if let Some(sys_eff) =
                            g.dispatch_system_key(u32::from(mapped_vk), false, false, shift)
                        {
                            sys_eff
                        } else {
                            g.key_down(OverlayKey::Char(ch), false, shift)
                        }
                    } else {
                        return LRESULT(0);
                    }
                }
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 == HOTKEY_ESC_OVERLAY as usize => {
            let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let effects = match shared.lock() {
                Ok(mut g) if !g.is_finished() => g.key_down(OverlayKey::Escape, ctrl, shift),
                _ => return LRESULT(0),
            };
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            set_suppress_next_ime_history_char(false);
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetKeyState(VK_MENU.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let vk = wparam.0 as u16;
            let (effects, resolved_from_ime) = match shared.lock() {
                Ok(mut g) if !g.is_finished() => {
                    let effective_vk = if msg == WM_KEYDOWN && !g.is_text_input_active() {
                        resolve_ime_history_vk(hwnd, vk, lparam)
                    } else {
                        vk
                    };
                    let resolved = effective_vk != vk;
                    if let Some(sys_eff) =
                        g.dispatch_system_key(u32::from(effective_vk), ctrl, alt, shift)
                    {
                        (sys_eff, resolved)
                    } else if msg == WM_SYSKEYDOWN {
                        return LRESULT(0);
                    } else {
                        // 文字输入态下仅在按下 Ctrl 时拦截字母/数字键，其余可打印字符交由 WM_CHAR 上屏（兼容中文输入法与 Shift 符号）。
                        let allow_printable = ctrl || !g.is_text_input_active();
                        let Some(key) = map_vk_key(effective_vk, allow_printable) else {
                            return LRESULT(0);
                        };
                        (g.key_down(key, ctrl, shift), resolved)
                    }
                }
                _ => return LRESULT(0),
            };
            // 若本次由 `VK_PROCESSKEY` 还原触发但未结束会话（如先取消实时刷新或命中改绑系统快捷键），
            // 抑制紧随其后的 `WM_CHAR('，'/'。')`，防止单次按键重复触发。
            if resolved_from_ime && !effects.finish {
                set_suppress_next_ime_history_char(true);
            }
            apply_overlay_effects(id, effects);
            LRESULT(0)
        }
        WM_KEYUP if wparam.0 as u16 == VK_SHIFT.0 => {
            let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) else {
                return LRESULT(0);
            };
            let changed = match shared.lock() {
                Ok(mut g) if !g.is_finished() => g.key_up(OverlayKey::Shift),
                _ => false,
            };
            if changed {
                invalidate_overlay_windows(id);
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED | WM_KILLFOCUS => {
            if let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) {
                let was_held = shared
                    .lock()
                    .ok()
                    .is_some_and(|mut g| g.finish_refresh_hold());
                if was_held {
                    stop_live_refresh(id);
                    invalidate_overlay_windows(id);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::{ime_history_char_to_vk, resolve_ime_history_vk_from};
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_OEM_COMMA, VK_OEM_PERIOD, VK_PROCESSKEY};

    #[test]
    fn ime_history_char_maps_chinese_comma_and_period() {
        assert_eq!(ime_history_char_to_vk('，'), Some(VK_OEM_COMMA.0));
        assert_eq!(ime_history_char_to_vk('。'), Some(VK_OEM_PERIOD.0));
        assert_eq!(ime_history_char_to_vk('．'), Some(VK_OEM_PERIOD.0));
        assert_eq!(ime_history_char_to_vk(','), None);
        assert_eq!(ime_history_char_to_vk('.'), None);
        assert_eq!(ime_history_char_to_vk('《'), None);
    }

    #[test]
    fn resolve_ime_history_vk_prefers_imm_then_scancode_fallback() {
        let proc_vk = VK_PROCESSKEY.0;
        assert_eq!(
            resolve_ime_history_vk_from(proc_vk, u32::from(VK_OEM_COMMA.0), 0),
            VK_OEM_COMMA.0
        );
        assert_eq!(
            resolve_ime_history_vk_from(proc_vk, u32::from(proc_vk), u32::from(VK_OEM_COMMA.0)),
            VK_OEM_COMMA.0
        );
        assert_eq!(
            resolve_ime_history_vk_from(proc_vk, 0, u32::from(VK_OEM_PERIOD.0)),
            VK_OEM_PERIOD.0
        );
        // 非逗号/句号按键不应被改写，保留 VK_PROCESSKEY。
        assert_eq!(
            resolve_ime_history_vk_from(proc_vk, b'A' as u32, b'A' as u32),
            proc_vk
        );
        // 非 VK_PROCESSKEY 保持原样。
        assert_eq!(resolve_ime_history_vk_from(b'W' as u16, 0, 0), b'W' as u16);
    }
}
