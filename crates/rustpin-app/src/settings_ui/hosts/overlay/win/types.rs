//! Windows GDI 蒙层底层缓冲、复用窗口池与按键/光标辅助类型。

use std::cell::Cell;
use std::ptr::null_mut;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};

use rustpin_core::PhysicalRect;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DIB_RGB_COLORS, FW_NORMAL,
    HBITMAP, HDC, HGDIOBJ, LOGFONTW,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::Ime::{
    ImmAssociateContext, ImmAssociateContextEx, ImmGetContext, ImmGetConversionStatus,
    ImmGetDefaultIMEWnd, ImmGetVirtualKey, ImmReleaseContext, ImmSetCandidateWindow,
    ImmSetCompositionFontW, ImmSetCompositionWindow, ImmSetConversionStatus, ImmSetOpenStatus,
    CANDIDATEFORM, CFS_EXCLUDE, CFS_POINT, COMPOSITIONFORM, HIMC, IACE_DEFAULT,
    IME_CMODE_ALPHANUMERIC, IME_CONVERSION_MODE, IME_SENTENCE_MODE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ActivateKeyboardLayout, GetFocus, GetKeyboardLayout, MapVirtualKeyW, SetFocus,
    UnregisterHotKey, ACTIVATE_KEYBOARD_LAYOUT_FLAGS, MAPVK_VSC_TO_VK, VK_BACK, VK_DELETE, VK_DOWN,
    VK_END, VK_ESCAPE, VK_F2, VK_HOME, VK_LEFT, VK_NEXT, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD,
    VK_PRIOR, VK_PROCESSKEY, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindowThreadProcessId, LoadCursorW, RegisterClassW,
    SendMessageTimeoutW, SendMessageW, SetCursor, CS_DBLCLKS, IDC_ARROW, IDC_CROSS, IDC_HAND,
    IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, SMTO_ABORTIFHUNG,
    WM_IME_SETCONTEXT, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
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

const WM_IME_CONTROL: u32 = 0x0283;
const IMC_GETCONVERSIONMODE: usize = 0x0001;
const IMC_SETCONVERSIONMODE: usize = 0x0002;
const IMC_GETOPENSTATUS: usize = 0x0005;
const IMC_SETOPENSTATUS: usize = 0x0006;
const IME_CTRL_TIMEOUT_MS: u32 = 20;
/// Win32 `ISC_SHOWUIALL`：允许系统与第三方输入法显示组合串、候选框与引导界面。
const ISC_SHOWUIALL: isize = 0xC000_000Fu32 as isize;

thread_local! {
    /// 正在为重新激活 TSF 候选框而执行瞬时焦点重入（期间忽略 `WM_KILLFOCUS` 副作用）。
    static REACQUIRING_IME_FOCUS: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn is_reacquiring_ime_focus() -> bool {
    REACQUIRING_IME_FOCUS.with(Cell::get)
}

/// 将输入法组合串字体（按 DPI 缩放）、组合位置与候选框避让区域同步至目标输入框。
pub(super) fn position_hwnd_ime_window(hwnd: HWND, target: (i32, i32, u32, u32)) {
    let (px, py, box_h, font_px) = target;
    let anchor = POINT {
        x: px,
        y: py + box_h as i32 + 4,
    };
    let mut lf = LOGFONTW {
        lfHeight: -(font_px.clamp(12, 48) as i32),
        lfWeight: FW_NORMAL.0 as i32,
        lfCharSet: DEFAULT_CHARSET,
        lfQuality: CLEARTYPE_QUALITY,
        ..Default::default()
    };
    for (dst, src) in lf
        .lfFaceName
        .iter_mut()
        .zip(crate::theme::FONT_UI_FAMILY.encode_utf16())
    {
        *dst = src;
    }
    unsafe {
        let himc = ImmGetContext(hwnd);
        if !himc.0.is_null() {
            let _ = ImmSetCompositionFontW(himc, &lf);
            let comp = COMPOSITIONFORM {
                dwStyle: CFS_POINT,
                ptCurrentPos: anchor,
                ..Default::default()
            };
            let cand = CANDIDATEFORM {
                dwIndex: 0,
                dwStyle: CFS_EXCLUDE,
                ptCurrentPos: anchor,
                rcArea: RECT {
                    left: px,
                    top: py,
                    right: px + 16,
                    bottom: py + box_h as i32 + 4,
                },
            };
            let _ = ImmSetCompositionWindow(himc, &comp);
            let _ = ImmSetCandidateWindow(himc, &cand);
            let _ = ImmReleaseContext(hwnd, himc);
        }
    }
}

/// 通知窗口重新启用或关闭 IME UI 上下文；在已聚焦窗口上动态开启 IME 时，
/// 通过一次无副作用的 `SetFocus(NULL) -> SetFocus(hwnd)` 触发 Win10/11 TSF 重新挂载现代候选框工具条。
pub(super) fn notify_hwnd_ime_context(
    hwnd: HWND,
    enabled: bool,
    target: Option<(i32, i32, u32, u32)>,
) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        if enabled && GetFocus() == hwnd {
            REACQUIRING_IME_FOCUS.with(|f| f.set(true));
            let _ = SetFocus(HWND::default());
            let _ = SetFocus(hwnd);
            REACQUIRING_IME_FOCUS.with(|f| f.set(false));
        } else {
            let flags = if enabled { ISC_SHOWUIALL } else { 0 };
            let _ = SendMessageW(hwnd, WM_IME_SETCONTEXT, WPARAM(1), LPARAM(flags));
        }
    }
    if enabled {
        if let Some(t) = target {
            position_hwnd_ime_window(hwnd, t);
        }
    }
}

/// 截图前或退出文字输入态时的输入法开关与转换模式快照。
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ImeModeSnapshot {
    pub(super) open: bool,
    pub(super) conv_mode: u32,
}

/// 池化复用的 Windows GDI 全屏置顶蒙层窗口（常驻隐藏，零 OpenGL / WGL 开销）。
pub(in crate::settings_ui) struct PooledOverlayWindow {
    pub(super) hwnd: HWND,
    pub(super) dib: Option<GdiBackbuffer>,
    pub(super) self_invalidated: bool,
    pub(super) force_full_blit: bool,
    pub(super) saved_himc: HIMC,
    pub(super) saved_ime_mode: Option<ImeModeSnapshot>,
    pub(super) ime_enabled: bool,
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
            saved_himc: HIMC::default(),
            saved_ime_mode: None,
            ime_enabled: true,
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

    /// 在非 `SLINT_CTX` 借用上下文中挂载或断开窗口 IME 上下文。
    pub(super) fn set_ime_enabled(&mut self, enabled: bool) {
        if self.hwnd.0.is_null() || self.ime_enabled == enabled {
            return;
        }
        let (next_himc, next_mode) =
            apply_hwnd_ime_state(self.hwnd, self.saved_himc, self.saved_ime_mode, enabled);
        self.saved_himc = next_himc;
        self.saved_ime_mode = next_mode;
        self.ime_enabled = enabled;
    }
}

impl Drop for PooledOverlayWindow {
    fn drop(&mut self) {
        self.dib = None;
        if !self.hwnd.0.is_null() {
            if !self.ime_enabled {
                let _ = apply_hwnd_ime_state(self.hwnd, self.saved_himc, self.saved_ime_mode, true);
                self.saved_himc = HIMC::default();
                self.saved_ime_mode = None;
                self.ime_enabled = true;
            }
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

/// 读取指定窗口的输入法开关与转换模式（支持跨进程 TSF 默认 IME 窗口，带短超时保护）。
pub(super) fn read_hwnd_ime_mode(hwnd: HWND) -> Option<ImeModeSnapshot> {
    if hwnd.0.is_null() {
        return None;
    }
    unsafe {
        let ime_wnd = ImmGetDefaultIMEWnd(hwnd);
        if ime_wnd.0.is_null() {
            return None;
        }
        let mut open_res = 0usize;
        let ok_open = SendMessageTimeoutW(
            ime_wnd,
            WM_IME_CONTROL,
            WPARAM(IMC_GETOPENSTATUS),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            IME_CTRL_TIMEOUT_MS,
            Some(&mut open_res),
        )
        .0 != 0;
        let mut conv_res = 0usize;
        let ok_conv = SendMessageTimeoutW(
            ime_wnd,
            WM_IME_CONTROL,
            WPARAM(IMC_GETCONVERSIONMODE),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            IME_CTRL_TIMEOUT_MS,
            Some(&mut conv_res),
        )
        .0 != 0;
        (ok_open || ok_conv).then_some(ImeModeSnapshot {
            open: open_res != 0,
            conv_mode: conv_res as u32,
        })
    }
}

/// 将指定窗口的键盘布局同步至截图前的前景窗口（避免从 `en-US` 进入截图时被切成 `zh-CN`）。
pub(super) fn sync_thread_layout_from_hwnd(prev_fg: HWND) {
    if prev_fg.0.is_null() {
        return;
    }
    unsafe {
        let prev_tid = GetWindowThreadProcessId(prev_fg, None);
        if prev_tid == 0 {
            return;
        }
        let prev_hkl = GetKeyboardLayout(prev_tid);
        let cur_hkl = GetKeyboardLayout(0);
        if !prev_hkl.0.is_null() && prev_hkl != cur_hkl {
            let _ = ActivateKeyboardLayout(prev_hkl, ACTIVATE_KEYBOARD_LAYOUT_FLAGS(0));
        }
    }
}

/// 强制将指定窗口的 IME 切至关闭与半角英文状态（同时兼容 IMM32 与 Win10/11 TSF 默认 IME 窗口）。
pub(super) fn force_hwnd_ime_english(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let himc = ImmGetContext(hwnd);
        if !himc.0.is_null() {
            let mut conv = IME_CONVERSION_MODE::default();
            let mut sent = IME_SENTENCE_MODE::default();
            let _ = ImmGetConversionStatus(himc, Some(&mut conv), Some(&mut sent));
            let _ = ImmSetConversionStatus(himc, IME_CMODE_ALPHANUMERIC, sent);
            let _ = ImmSetOpenStatus(himc, false);
            let _ = ImmReleaseContext(hwnd, himc);
        }
        let ime_wnd = ImmGetDefaultIMEWnd(hwnd);
        if !ime_wnd.0.is_null() {
            let mut _res = 0usize;
            let _ = SendMessageTimeoutW(
                ime_wnd,
                WM_IME_CONTROL,
                WPARAM(IMC_SETCONVERSIONMODE),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                IME_CTRL_TIMEOUT_MS,
                Some(&mut _res),
            );
            let _ = SendMessageTimeoutW(
                ime_wnd,
                WM_IME_CONTROL,
                WPARAM(IMC_SETOPENSTATUS),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                IME_CTRL_TIMEOUT_MS,
                Some(&mut _res),
            );
        }
    }
}

pub(super) fn restore_hwnd_ime_mode(hwnd: HWND, mode: ImeModeSnapshot) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let himc = ImmGetContext(hwnd);
        if !himc.0.is_null() {
            let mut _conv = IME_CONVERSION_MODE::default();
            let mut sent = IME_SENTENCE_MODE::default();
            let _ = ImmGetConversionStatus(himc, Some(&mut _conv), Some(&mut sent));
            let _ = ImmSetConversionStatus(himc, IME_CONVERSION_MODE(mode.conv_mode), sent);
            let _ = ImmSetOpenStatus(himc, mode.open);
            let _ = ImmReleaseContext(hwnd, himc);
        }
        let ime_wnd = ImmGetDefaultIMEWnd(hwnd);
        if !ime_wnd.0.is_null() {
            let mut _res = 0usize;
            let _ = SendMessageTimeoutW(
                ime_wnd,
                WM_IME_CONTROL,
                WPARAM(IMC_SETCONVERSIONMODE),
                LPARAM(mode.conv_mode as isize),
                SMTO_ABORTIFHUNG,
                IME_CTRL_TIMEOUT_MS,
                Some(&mut _res),
            );
            let _ = SendMessageTimeoutW(
                ime_wnd,
                WM_IME_CONTROL,
                WPARAM(IMC_SETOPENSTATUS),
                LPARAM(i32::from(mode.open) as isize),
                SMTO_ABORTIFHUNG,
                IME_CTRL_TIMEOUT_MS,
                Some(&mut _res),
            );
        }
    }
}

/// 查询当前窗口在 `SLINT_CTX` 中记录的 IME 启用状态（使用 `try_borrow` 防止同步消息重入）。
pub(super) fn is_overlay_ime_enabled(hwnd: HWND) -> bool {
    SLINT_CTX.with(|ctx_slot| {
        ctx_slot
            .try_borrow()
            .ok()
            .and_then(|b| {
                b.as_ref()?
                    .overlay_slot
                    .as_ref()?
                    .entries
                    .iter()
                    .find(|e| e.win.hwnd == hwnd)
                    .map(|e| e.win.ime_enabled)
            })
            .unwrap_or(false)
    })
}

/// 挂载或断开指定窗口的 IME 上下文（调用方需先释放 `SLINT_CTX` 借用，防止 `WM_IME_*` 同步重入）。
///
/// 非文字输入态同时执行「强制英文关闭 + 断开 `HIMC`」，避免按下单键快捷键弹出候选框或将英文状态切回中文；
/// 进入文字标注、水印编辑等输入态时恢复原上下文与模式快照，不破坏用户原本的中文输入体验。
pub(super) fn apply_hwnd_ime_state(
    hwnd: HWND,
    saved_himc: HIMC,
    saved_mode: Option<ImeModeSnapshot>,
    enabled: bool,
) -> (HIMC, Option<ImeModeSnapshot>) {
    unsafe {
        if enabled {
            if !saved_himc.0.is_null() {
                let _ = ImmAssociateContext(hwnd, saved_himc);
            } else {
                let _ = ImmAssociateContextEx(hwnd, HIMC::default(), IACE_DEFAULT);
            }
            if let Some(mode) = saved_mode {
                restore_hwnd_ime_mode(hwnd, mode);
            }
            (HIMC::default(), saved_mode)
        } else {
            let mode = read_hwnd_ime_mode(hwnd).or(saved_mode);
            force_hwnd_ime_english(hwnd);
            let prev_himc = ImmAssociateContext(hwnd, HIMC::default());
            (prev_himc, mode)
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
