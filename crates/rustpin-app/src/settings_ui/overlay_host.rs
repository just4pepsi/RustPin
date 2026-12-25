//! 全屏截图选择与标注蒙层宿主模块。
//!
//! 架构分层：
//! - **核心状态与像素绘制 100% 跨平台共享**：[`OverlayShared`]、[`CaptureSession`]、增量脏区引擎与
//!   `parley + swash` 文字渲染在 Windows / macOS 间完全一致；
//! - **Windows 宿主（`#[cfg(target_os = "windows")]`）**：在主线程同一 `winit` 消息循环中直接承载无边框置顶
//!   GDI `CreateDIBSection` + 脏区 `BitBlt` 窗口池。彻底规避 WGL OpenGL 全屏无边框窗口触发 GPU 驱动
//!   Exclusive Fullscreen / DirectFlip / G-Sync 切屏导致的 **F1 启动与 Esc 退出黑屏**，同时免去
//!   `BGRA -> RGBA` 转码与每帧全屏纹理上传，恢复亚毫秒脏区刷新与高刷满帧体验；
//! - **非 Windows 宿主（macOS 等，`#[cfg(not(target_os = "windows"))]`）**：由 Slint [`OverlayWindow`] 承载并池化复用，
//!   在原地刷新 `SharedPixelBuffer` 前先解除旧图像引用以避免整帧堆拷贝。

#[cfg(target_os = "windows")]
mod imp {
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
        ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow, CFS_POINT, COMPOSITIONFORM,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetCapture, GetKeyState, RegisterHotKey, ReleaseCapture, SetCapture, SetFocus,
        UnregisterHotKey, HOT_KEY_MODIFIERS, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END,
        VK_ESCAPE, VK_F2, VK_HOME, VK_LEFT, VK_NEXT, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD,
        VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, LoadCursorW, RegisterClassW, SetCursor,
        SetForegroundWindow, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, CS_DBLCLKS,
        HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_SIZEALL,
        IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, SWP_HIDEWINDOW, SWP_NOACTIVATE,
        SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_CAPTURECHANGED,
        WM_CHAR, WM_ERASEBKGND, WM_HOTKEY, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP,
        WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
        WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP,
        WM_SETCURSOR, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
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

    /// 消费后台抓帧线程产出的最新桌面帧与预压暗底图，并将旧帧移至后台线程释放以免阻塞 UI。
    fn apply_pending_refreshed_frame(id: u64) {
        let taken = SLINT_CTX.with(|ctx_slot| {
            let borrow = ctx_slot.borrow();
            let ctx = borrow.as_ref()?;
            let slot = ctx.overlay_slot.as_ref()?;
            if !slot
                .shared
                .lock()
                .is_ok_and(|g| g.id == id && !g.is_finished())
            {
                return None;
            }
            let worker = slot.refresh_worker.as_ref()?;
            let payload = worker.latest.lock().ok()?.take()?;
            Some((Arc::clone(&slot.shared), payload))
        });
        let Some((shared, (frame, veiled))) = taken else {
            return;
        };
        let old_frame = shared
            .lock()
            .ok()
            .and_then(|mut g| g.apply_refreshed_frame_with_veiled(frame, veiled));
        if let Some(old) = old_frame {
            let _ = std::thread::Builder::new()
                .name("rustpin-drop-refresh".into())
                .spawn(move || drop(old));
        }
        SLINT_CTX.with(|ctx_slot| {
            if let Some(slot) = ctx_slot
                .borrow_mut()
                .as_mut()
                .and_then(|c| c.overlay_slot.as_mut())
            {
                if slot.shared.lock().is_ok_and(|g| g.id == id) {
                    for entry in &mut slot.entries {
                        entry.win.force_full_blit = true;
                    }
                }
            }
        });
        invalidate_overlay_windows(id);
    }

    /// 采集一帧实时桌面并回填到当前截图蒙层（旧版 Win10 无 WDA_EXCLUDEFROMCAPTURE 时的兼容回退）。
    fn refresh_overlay_desktop_once(id: u64) {
        let info = SLINT_CTX.with(|ctx_slot| {
            let borrow = ctx_slot.borrow();
            let ctx = borrow.as_ref()?;
            let slot = ctx.overlay_slot.as_ref()?;
            let guard = slot.shared.lock().ok()?;
            if guard.id != id || guard.is_finished() {
                return None;
            }
            let monitors = guard.monitors_snapshot()?;
            let hwnds: Vec<HWND> = slot.entries.iter().map(|e| e.win.hwnd).collect();
            Some((Arc::clone(&slot.shared), monitors, hwnds))
        });
        let Some((shared, monitors, hwnds)) = info else {
            return;
        };

        for &h in &hwnds {
            unsafe {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
        rustpin_platform::wait_compositor_frame();
        rustpin_platform::wait_compositor_frame();
        let captured = rustpin_capture::capture_desktop(&monitors).ok();
        for &h in &hwnds {
            unsafe {
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            }
        }

        if let Some(frame) = captured {
            if let Ok(mut guard) = shared.lock() {
                if guard.id == id && !guard.is_finished() {
                    guard.apply_refreshed_snapshot(frame);
                }
            }
            SLINT_CTX.with(|ctx_slot| {
                if let Some(slot) = ctx_slot
                    .borrow_mut()
                    .as_mut()
                    .and_then(|c| c.overlay_slot.as_mut())
                {
                    if slot.shared.lock().is_ok_and(|g| g.id == id) {
                        for entry in &mut slot.entries {
                            entry.win.force_full_blit = true;
                        }
                    }
                }
            });
            invalidate_overlay_windows(id);
        }
    }

    fn start_live_refresh(id: u64) {
        let use_affinity = crate::floating_ui::supports_exclude_from_capture();
        if !use_affinity {
            let started = SLINT_CTX.with(|ctx_slot| {
                let mut borrow = ctx_slot.borrow_mut();
                let Some(slot) = borrow.as_mut().and_then(|c| c.overlay_slot.as_mut()) else {
                    return false;
                };
                if !slot.shared.lock().is_ok_and(|g| g.id == id) {
                    return false;
                }
                slot.refresh_active = true;
                slot.refresh_timer.start(
                    slint::TimerMode::Repeated,
                    Duration::from_millis(120),
                    move || {
                        let spun = SLINT_CTX.with(|c| {
                            c.borrow()
                                .as_ref()
                                .and_then(|ctx| ctx.overlay_slot.as_ref())
                                .and_then(|s| {
                                    s.shared.lock().ok().map(|mut g| g.bump_refresh_spin(28))
                                })
                                .unwrap_or(false)
                        });
                        if spun {
                            refresh_overlay_desktop_once(id);
                        }
                    },
                );
                true
            });
            if started {
                refresh_overlay_desktop_once(id);
            }
            return;
        }

        let setup = SLINT_CTX.with(|ctx_slot| {
            let mut borrow = ctx_slot.borrow_mut();
            let slot = borrow.as_mut()?.overlay_slot.as_mut()?;
            let monitors = {
                let guard = slot.shared.lock().ok()?;
                if guard.id != id || guard.is_finished() {
                    return None;
                }
                guard.monitors_snapshot()?
            };
            for entry in &slot.entries {
                unsafe {
                    let _ = SetWindowDisplayAffinity(entry.win.hwnd, WDA_EXCLUDEFROMCAPTURE);
                }
            }
            if let Some(prev) = slot.refresh_worker.take() {
                prev.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            let stop = Arc::new(AtomicBool::new(false));
            let latest = Arc::new(Mutex::new(None));
            slot.refresh_worker = Some(RefreshWorkerState {
                stop: Arc::clone(&stop),
                latest: Arc::clone(&latest),
            });
            slot.refresh_active = true;
            // 仅驱动刷新图标旋转动画（只脏重绘极小图标区），桌面抓帧与压暗计算全在后台线程完成。
            slot.refresh_timer.start(
                slint::TimerMode::Repeated,
                Duration::from_millis(33),
                move || {
                    let spun = SLINT_CTX.with(|c| {
                        c.borrow()
                            .as_ref()
                            .and_then(|ctx| ctx.overlay_slot.as_ref())
                            .and_then(|s| {
                                let g = s.shared.lock().ok();
                                g.map(|mut g| g.id == id && g.bump_refresh_spin(14))
                            })
                            .unwrap_or(false)
                    });
                    if spun {
                        invalidate_overlay_windows(id);
                    }
                },
            );
            Some((monitors, stop, latest))
        });

        let Some((monitors, stop, latest)) = setup else {
            return;
        };

        let _ = std::thread::Builder::new()
            .name("rustpin-live-refresh".into())
            .spawn(move || {
                // 等待 DWM 至少提交一帧 WDA_EXCLUDEFROMCAPTURE，避免首帧拍到蒙层自身。
                rustpin_platform::wait_compositor_frame();
                let Some(vbounds) = rustpin_core::virtual_bounds(&monitors) else {
                    return;
                };
                let Ok(mut capturer) = rustpin_capture::RecordingCapturer::new(vbounds) else {
                    return;
                };
                let byte_len = (vbounds.width as usize)
                    .saturating_mul(vbounds.height as usize)
                    .saturating_mul(4);
                let mut frame = rustpin_core::CapturedFrame {
                    bounds: vbounds,
                    bgra: Vec::with_capacity(byte_len),
                };

                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let tick_start = Instant::now();
                    if capturer.capture_into(&mut frame, false).is_ok() {
                        let mut veiled_list = Vec::with_capacity(monitors.len());
                        for m in &monitors {
                            let mb = m.bounds;
                            let mw = mb.width as usize;
                            let mh = mb.height as usize;
                            let src_x0 = (mb.x - frame.bounds.x).max(0) as usize;
                            let src_y0 = (mb.y - frame.bounds.y).max(0) as usize;
                            let mut veiled = vec![0u8; mw * mh * 4];
                            rustpin_core::darken_bgra_region(
                                &frame,
                                src_x0,
                                src_y0,
                                mw,
                                mh,
                                &mut veiled,
                            );
                            veiled_list.push(veiled);
                        }
                        if stop.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                        if let Ok(mut slot) = latest.lock() {
                            *slot = Some((frame.clone(), veiled_list));
                        }
                        let _ = slint::invoke_from_event_loop(move || {
                            apply_pending_refreshed_frame(id);
                        });
                    }
                    let elapsed = tick_start.elapsed();
                    let target = Duration::from_millis(33);
                    if elapsed < target {
                        std::thread::sleep(target - elapsed);
                    }
                }
            });
    }

    fn stop_live_refresh(id: u64) {
        let was_active = SLINT_CTX.with(|ctx_slot| {
            let mut borrow = ctx_slot.borrow_mut();
            let Some(slot) = borrow.as_mut().and_then(|c| c.overlay_slot.as_mut()) else {
                return false;
            };
            if !slot.shared.lock().is_ok_and(|g| g.id == id) {
                return false;
            }
            slot.refresh_timer.stop();
            let used_worker = slot.refresh_worker.is_some();
            if let Some(worker) = slot.refresh_worker.take() {
                worker
                    .stop
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                if let Ok(Some((frame, veiled))) = worker.latest.lock().map(|mut g| g.take()) {
                    let _ = slot
                        .shared
                        .lock()
                        .ok()
                        .and_then(|mut g| g.apply_refreshed_frame_with_veiled(frame, veiled));
                    for entry in &mut slot.entries {
                        entry.win.force_full_blit = true;
                    }
                }
            }
            let active = slot.refresh_active;
            slot.refresh_active = false;
            if active && used_worker {
                for entry in &slot.entries {
                    unsafe {
                        let _ = SetWindowDisplayAffinity(entry.win.hwnd, WDA_NONE);
                    }
                }
                return false;
            }
            active
        });
        if was_active {
            refresh_overlay_desktop_once(id);
        }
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

            let blit = slot.shared.lock().ok().and_then(|mut g| {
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
                let button = match msg {
                    WM_LBUTTONDOWN => 0,
                    WM_RBUTTONDOWN => 1,
                    _ => 2,
                };
                let pt = point_from_lparam(bounds, lparam);
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let effects = match shared.lock() {
                    Ok(mut g) if !g.is_finished() => {
                        g.pointer_down(monitor_index, pt, button, shift)
                    }
                    _ => return LRESULT(0),
                };
                apply_overlay_effects(id, effects);
                LRESULT(0)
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
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let effects = match shared.lock() {
                    Ok(mut g) if !g.is_finished() && g.is_text_input_active() => {
                        g.key_down(OverlayKey::Char(ch), false, shift)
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
            WM_KEYDOWN => {
                let Some((id, _, _, shared)) = lookup_hwnd_context(hwnd) else {
                    return LRESULT(0);
                };
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let vk = wparam.0 as u16;
                let effects = match shared.lock() {
                    Ok(mut g) if !g.is_finished() => {
                        // 文字输入态下仅在按下 Ctrl 时拦截字母/数字键，其余可打印字符交由 WM_CHAR 上屏（兼容中文输入法与 Shift 符号）。
                        let allow_printable = ctrl || !g.is_text_input_active();
                        let Some(key) = map_vk_key(vk, allow_printable) else {
                            return LRESULT(0);
                        };
                        g.key_down(key, ctrl, shift)
                    }
                    _ => return LRESULT(0),
                };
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
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::super::*;
    use crate::overlay::{notify_controller_done, OverlayEffects, OverlayKey, OverlayShared};

    /// 鼠标高频移动时的帧上传最小间隔（~60Hz），防止高回报率鼠标连续触发全屏纹理上传。
    const MOVE_SYNC_INTERVAL: Duration = Duration::from_millis(16);

    pub(in super::super) struct PooledOverlayWindow {
        win: OverlayWindow,
    }

    impl PooledOverlayWindow {
        pub(in super::super) fn create_prewarmed() -> Option<Self> {
            OverlayWindow::new().ok().map(|win| Self { win })
        }

        pub(in super::super) fn release_idle_buffer(&mut self) {
            self.win.set_frame_image(slint::Image::default());
        }
    }

    pub(in super::super) struct OverlaySlot {
        shared: Arc<Mutex<OverlayShared>>,
        entries: Vec<PooledOverlayWindow>,
        ocr_anim_timer: slint::Timer,
        refresh_timer: slint::Timer,
        refresh_tip_timer: slint::Timer,
        sync_timer: slint::Timer,
        last_sync_at: Instant,
        sync_pending: bool,
    }

    fn recycle_overlay_slot(slot: OverlaySlot) {
        slot.ocr_anim_timer.stop();
        slot.refresh_timer.stop();
        slot.refresh_tip_timer.stop();
        slot.sync_timer.stop();
        let mut recycled = Vec::with_capacity(slot.entries.len());
        for entry in slot.entries {
            let _ = entry.win.hide();
            recycled.push(entry);
        }
        SLINT_CTX.with(|ctx_slot| {
            if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
                ctx.overlay_pool.extend(recycled);
            }
        });
        // `Callback::call` 返回前禁止调用 `set_handler`（否则触发 `Callback Handler set while called` panic），
        // 因此将池中窗口的旧闭包与帧缓冲清理推迟到下一轮事件循环执行。
        let _ = slint::invoke_from_event_loop(clear_pooled_overlay_callbacks);
    }

    fn clear_pooled_overlay_callbacks() {
        SLINT_CTX.with(|ctx_slot| {
            let borrow = ctx_slot.borrow();
            let Some(ctx) = borrow.as_ref() else {
                return;
            };
            for entry in &ctx.overlay_pool {
                let win = &entry.win;
                win.on_pointer_moved(|_, _, _| {});
                win.on_pointer_down(|_, _, _, _| {});
                win.on_pointer_up(|_, _, _, _| {});
                win.on_pointer_double_clicked(|_, _| {});
                win.on_wheel_scrolled(|_, _, _, _, _, _| {});
                win.on_key_pressed_event(|_, _, _| {});
                win.on_key_released_event(|_, _, _| {});
                win.on_ime_text_committed(|_| {});
                win.set_ime_active(false);
                win.set_frame_image(slint::Image::default());
            }
        });
    }

    fn map_slint_key(text: &str) -> Option<OverlayKey> {
        let mut chars = text.chars();
        let ch = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        if ch == char::from(slint::platform::Key::Escape) {
            Some(OverlayKey::Escape)
        } else if ch == char::from(slint::platform::Key::Return) || ch == '\r' || ch == '\n' {
            Some(OverlayKey::Return)
        } else if ch == char::from(slint::platform::Key::Backspace) || ch == '\x08' {
            Some(OverlayKey::Backspace)
        } else if ch == char::from(slint::platform::Key::Delete) {
            Some(OverlayKey::Delete)
        } else if ch == char::from(slint::platform::Key::Tab) || ch == '\t' {
            Some(OverlayKey::Tab)
        } else if ch == char::from(slint::platform::Key::LeftArrow) {
            Some(OverlayKey::Left)
        } else if ch == char::from(slint::platform::Key::RightArrow) {
            Some(OverlayKey::Right)
        } else if ch == char::from(slint::platform::Key::UpArrow) {
            Some(OverlayKey::Up)
        } else if ch == char::from(slint::platform::Key::DownArrow) {
            Some(OverlayKey::Down)
        } else if ch == char::from(slint::platform::Key::Home) {
            Some(OverlayKey::Home)
        } else if ch == char::from(slint::platform::Key::End) {
            Some(OverlayKey::End)
        } else if ch == char::from(slint::platform::Key::PageUp) {
            Some(OverlayKey::PageUp)
        } else if ch == char::from(slint::platform::Key::PageDown) {
            Some(OverlayKey::PageDown)
        } else if ch == char::from(slint::platform::Key::F2) {
            Some(OverlayKey::F2)
        } else if ch == char::from(slint::platform::Key::Shift)
            || ch == char::from(slint::platform::Key::ShiftR)
        {
            Some(OverlayKey::Shift)
        } else {
            Some(OverlayKey::Char(ch))
        }
    }

    fn sync_overlay_windows(id: u64) {
        let slot_info = SLINT_CTX.with(|ctx_slot| {
            let borrow = ctx_slot.borrow();
            let ctx = borrow.as_ref()?;
            let slot = ctx.overlay_slot.as_ref()?;
            let ok = slot.shared.lock().is_ok_and(|g| g.id == id);
            if ok {
                let weaks: Vec<slint::Weak<OverlayWindow>> =
                    slot.entries.iter().map(|e| e.win.as_weak()).collect();
                Some((Arc::clone(&slot.shared), weaks))
            } else {
                None
            }
        });
        let Some((shared, wins)) = slot_info else {
            return;
        };

        // 先对确实需要重绘的显示器解除 Slint `frame_image` 对 `SharedPixelBuffer` 的引用，
        // 使 `make_mut_bytes()` 命中引用计数=1 的原地修改路径，避免每帧整屏 15-33 MB 堆克隆。
        let dirty_flags: Vec<bool> = match shared.lock() {
            Ok(guard) if !guard.is_finished() => (0..wins.len())
                .map(|idx| guard.monitor_needs_render(idx))
                .collect(),
            _ => return,
        };
        for (idx, weak) in wins.iter().enumerate() {
            if dirty_flags.get(idx).copied().unwrap_or(false) {
                if let Some(w) = weak.upgrade() {
                    w.set_frame_image(slint::Image::default());
                }
            }
        }

        let (updates, ime_targets, cursor_kind, anim_active) = {
            let Ok(mut guard) = shared.lock() else {
                return;
            };
            if guard.is_finished() {
                return;
            }
            let mut updates = Vec::with_capacity(wins.len());
            let mut ime_targets = Vec::with_capacity(wins.len());
            for idx in 0..wins.len() {
                if guard.render_monitor(idx) || dirty_flags.get(idx).copied().unwrap_or(false) {
                    if let Some(img) = guard.monitor_slint_image(idx) {
                        updates.push((idx, img));
                    }
                }
                ime_targets.push(guard.ime_target(idx));
            }
            (
                updates,
                ime_targets,
                guard.cursor_for_current() as i32,
                guard.is_ocr_anim_active(),
            )
        };

        for (idx, weak) in wins.iter().enumerate() {
            if let Some(w) = weak.upgrade() {
                w.set_cursor_kind(cursor_kind);
                if let Some((_, img)) = updates.iter().find(|(i, _)| *i == idx) {
                    w.set_frame_image(img.clone());
                }
                let was_ime = w.get_ime_active();
                match ime_targets.get(idx).copied().flatten() {
                    Some((px, py, ph)) => {
                        let s = w.window().scale_factor().max(1.0);
                        w.set_ime_x(px as f32 / s);
                        w.set_ime_y(py as f32 / s);
                        w.set_ime_height(ph as f32 / s);
                        if !was_ime {
                            w.set_ime_active(true);
                            w.invoke_focus_input();
                        }
                    }
                    None => {
                        if was_ime {
                            w.set_ime_active(false);
                            w.invoke_focus_input();
                        }
                    }
                }
            }
        }

        update_ocr_anim_timer(id, anim_active);
        let want_tip = shared
            .lock()
            .ok()
            .is_some_and(|g| g.wants_refresh_tooltip_delay());
        update_refresh_tip_timer(id, want_tip);
        SLINT_CTX.with(|ctx_slot| {
            if let Some(slot) = ctx_slot
                .borrow_mut()
                .as_mut()
                .and_then(|ctx| ctx.overlay_slot.as_mut())
            {
                if slot.shared.lock().is_ok_and(|g| g.id == id) {
                    slot.last_sync_at = Instant::now();
                    slot.sync_pending = false;
                }
            }
        });
    }

    fn schedule_move_sync(id: u64) {
        let delay = SLINT_CTX.with(|ctx_slot| {
            let mut borrow = ctx_slot.borrow_mut();
            let ctx = borrow.as_mut()?;
            let slot = ctx.overlay_slot.as_mut()?;
            if !slot.shared.lock().is_ok_and(|g| g.id == id) {
                return None;
            }
            let elapsed = slot.last_sync_at.elapsed();
            if elapsed >= MOVE_SYNC_INTERVAL {
                slot.sync_pending = false;
                slot.sync_timer.stop();
                Some(Duration::ZERO)
            } else if !slot.sync_pending {
                slot.sync_pending = true;
                let remain = MOVE_SYNC_INTERVAL.saturating_sub(elapsed);
                slot.sync_timer
                    .start(slint::TimerMode::SingleShot, remain, move || {
                        sync_overlay_windows(id);
                    });
                Some(remain)
            } else {
                Some(Duration::MAX)
            }
        });
        if delay == Some(Duration::ZERO) {
            sync_overlay_windows(id);
        }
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
                                sync_overlay_windows(id);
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
                                sync_overlay_windows(id);
                            }
                        },
                    );
                }
            } else if slot.refresh_tip_timer.running() {
                slot.refresh_tip_timer.stop();
            }
        });
    }

    fn refresh_overlay_desktop_once(id: u64) {
        let info = SLINT_CTX.with(|ctx_slot| {
            let borrow = ctx_slot.borrow();
            let ctx = borrow.as_ref()?;
            let slot = ctx.overlay_slot.as_ref()?;
            let guard = slot.shared.lock().ok()?;
            if guard.id != id || guard.is_finished() {
                return None;
            }
            let monitors = guard.monitors_snapshot()?;
            let weaks: Vec<slint::Weak<OverlayWindow>> =
                slot.entries.iter().map(|e| e.win.as_weak()).collect();
            Some((Arc::clone(&slot.shared), monitors, weaks))
        });
        let Some((shared, monitors, weaks)) = info else {
            return;
        };
        for w in &weaks {
            if let Some(win) = w.upgrade() {
                let _ = win.hide();
            }
        }
        rustpin_platform::wait_compositor_frame();
        if let Ok(frame) = rustpin_capture::capture_desktop(&monitors) {
            if let Ok(mut guard) = shared.lock() {
                if guard.id == id && !guard.is_finished() {
                    guard.apply_refreshed_snapshot(frame);
                }
            }
        }
        for w in &weaks {
            if let Some(win) = w.upgrade() {
                let _ = win.show();
            }
        }
        sync_overlay_windows(id);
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
            SLINT_CTX.with(|ctx_slot| {
                if let Some(slot) = ctx_slot
                    .borrow_mut()
                    .as_mut()
                    .and_then(|c| c.overlay_slot.as_mut())
                {
                    if slot.shared.lock().is_ok_and(|g| g.id == id) {
                        slot.refresh_timer.start(
                            slint::TimerMode::Repeated,
                            Duration::from_millis(120),
                            move || refresh_overlay_desktop_once(id),
                        );
                    }
                }
            });
            refresh_overlay_desktop_once(id);
        } else if effects.stop_refresh {
            SLINT_CTX.with(|ctx_slot| {
                if let Some(slot) = ctx_slot
                    .borrow_mut()
                    .as_mut()
                    .and_then(|c| c.overlay_slot.as_mut())
                {
                    if slot.shared.lock().is_ok_and(|g| g.id == id) {
                        slot.refresh_timer.stop();
                    }
                }
            });
            refresh_overlay_desktop_once(id);
        }
        sync_overlay_windows(id);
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
            sync_overlay_windows(id);
        }
    }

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
        let (id, count, focus_idx) = match shared.lock() {
            Ok(g) => {
                if g.is_finished() {
                    return;
                }
                (g.id, g.monitor_count(), g.initial_focus_monitor)
            }
            Err(_) => return,
        };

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

        let mut prepared = Vec::with_capacity(count);
        for idx in 0..count {
            let (bounds, initial_img, cursor_kind) = match shared.lock() {
                Ok(g) => {
                    let Some((b, _)) = g.monitor_geometry(idx) else {
                        continue;
                    };
                    let img = g.monitor_slint_image(idx).unwrap_or_default();
                    (b, img, g.cursor_for_current() as i32)
                }
                Err(_) => continue,
            };

            let entry = match pooled.pop() {
                Some(e) => e,
                None => match OverlayWindow::new() {
                    Ok(win) => PooledOverlayWindow { win },
                    Err(err) => {
                        error!("创建 OverlayWindow 失败 (monitor {idx}): {err}");
                        continue;
                    }
                },
            };

            let win = &entry.win;
            let title = format!("RustPin Overlay #{idx}");
            win.set_win_title(title.into());
            win.set_ime_active(false);
            win.set_frame_image(initial_img);
            win.set_cursor_kind(cursor_kind);

            let want_w = bounds.width.max(1);
            let want_h = bounds.height.max(1);
            let cur_sz = win.window().size();
            if cur_sz.width != want_w || cur_sz.height != want_h {
                win.window()
                    .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                        want_w, want_h,
                    )));
            }
            let cur_pos = win.window().position();
            if cur_pos.x != bounds.x || cur_pos.y != bounds.y {
                win.window().set_position(slint::WindowPosition::Physical(
                    slint::PhysicalPosition::new(bounds.x, bounds.y),
                ));
            }

            {
                let weak = win.as_weak();
                let sh = Arc::clone(&shared);
                win.on_pointer_moved(move |lx, ly, shift| {
                    let Some(w) = weak.upgrade() else { return };
                    let s = w.window().scale_factor().max(1.0);
                    let effects = match sh.lock() {
                        Ok(mut g) if !g.is_finished() => {
                            let pt = g.global_from_local(idx, lx, ly, s);
                            g.pointer_move(idx, pt, shift)
                        }
                        _ => return,
                    };
                    if effects.finish || effects.open_url.is_some() {
                        apply_overlay_effects(id, effects);
                    } else {
                        schedule_move_sync(id);
                    }
                });
            }
            {
                let weak = win.as_weak();
                let sh = Arc::clone(&shared);
                win.on_pointer_down(move |lx, ly, button, shift| {
                    let Some(w) = weak.upgrade() else { return };
                    let s = w.window().scale_factor().max(1.0);
                    let effects = match sh.lock() {
                        Ok(mut g) if !g.is_finished() => {
                            let pt = g.global_from_local(idx, lx, ly, s);
                            g.pointer_down(idx, pt, button, shift)
                        }
                        _ => return,
                    };
                    apply_overlay_effects(id, effects);
                });
            }
            {
                let weak = win.as_weak();
                let sh = Arc::clone(&shared);
                win.on_pointer_up(move |lx, ly, button, shift| {
                    let Some(w) = weak.upgrade() else { return };
                    let s = w.window().scale_factor().max(1.0);
                    let effects = match sh.lock() {
                        Ok(mut g) if !g.is_finished() => {
                            let pt = g.global_from_local(idx, lx, ly, s);
                            g.pointer_up(pt, button, shift)
                        }
                        _ => return,
                    };
                    apply_overlay_effects(id, effects);
                });
            }
            {
                let weak = win.as_weak();
                let sh = Arc::clone(&shared);
                win.on_pointer_double_clicked(move |lx, ly| {
                    let Some(w) = weak.upgrade() else { return };
                    let s = w.window().scale_factor().max(1.0);
                    let effects = match sh.lock() {
                        Ok(mut g) if !g.is_finished() => {
                            let pt = g.global_from_local(idx, lx, ly, s);
                            g.double_click(pt)
                        }
                        _ => return,
                    };
                    apply_overlay_effects(id, effects);
                });
            }
            {
                let sh = Arc::clone(&shared);
                win.on_wheel_scrolled(move |_lx, _ly, dx, dy, ctrl, shift| {
                    let effects = match sh.lock() {
                        Ok(mut g) if !g.is_finished() => g.wheel_scroll(dx, dy, ctrl, shift),
                        _ => return,
                    };
                    apply_overlay_effects(id, effects);
                });
            }
            {
                let sh = Arc::clone(&shared);
                win.on_key_pressed_event(move |text, ctrl, shift| {
                    let Some(key) = map_slint_key(text.as_str()) else {
                        return;
                    };
                    let effects = match sh.lock() {
                        Ok(mut g) if !g.is_finished() => g.key_down(key, ctrl, shift),
                        _ => return,
                    };
                    apply_overlay_effects(id, effects);
                });
            }
            {
                let sh = Arc::clone(&shared);
                win.on_key_released_event(move |text, _ctrl, _shift| {
                    let Some(key) = map_slint_key(text.as_str()) else {
                        return;
                    };
                    let changed = match sh.lock() {
                        Ok(mut g) if !g.is_finished() => g.key_up(key),
                        _ => return,
                    };
                    if changed {
                        sync_overlay_windows(id);
                    }
                });
            }
            {
                let sh = Arc::clone(&shared);
                win.on_ime_text_committed(move |text| {
                    let changed = match sh.lock() {
                        Ok(mut g) if !g.is_finished() => g.commit_ime_text(text.as_str()),
                        _ => return,
                    };
                    if changed {
                        sync_overlay_windows(id);
                    }
                });
            }

            prepared.push((idx, entry));
        }

        if !pooled.is_empty() {
            SLINT_CTX.with(|ctx_slot| {
                if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
                    ctx.overlay_pool.extend(pooled);
                }
            });
        }

        let mut active_entries = Vec::with_capacity(prepared.len());
        for (idx, entry) in prepared {
            if let Err(err) = entry.win.show() {
                error!("显示 OverlayWindow 失败 (monitor {idx}): {err}");
                continue;
            }
            if idx == focus_idx {
                entry.win.invoke_focus_input();
            }
            active_entries.push(entry);
        }

        if active_entries.is_empty() {
            error!("没有任何 OverlayWindow 成功显示，已中止本次截图会话");
            let should_notify = shared.lock().ok().is_some_and(|mut g| {
                g.cancel_for_host_error();
                g.take_done_notification()
            });
            if should_notify {
                notify_controller_done();
            }
            return;
        }

        let shown = active_entries.len();
        SLINT_CTX.with(|ctx_slot| {
            if let Some(ctx) = ctx_slot.borrow_mut().as_mut() {
                ctx.overlay_slot = Some(OverlaySlot {
                    shared: Arc::clone(&shared),
                    entries: active_entries,
                    ocr_anim_timer: slint::Timer::default(),
                    refresh_timer: slint::Timer::default(),
                    refresh_tip_timer: slint::Timer::default(),
                    sync_timer: slint::Timer::default(),
                    last_sync_at: Instant::now(),
                    sync_pending: false,
                });
            }
        });

        info!(
            monitors = shown,
            reused = reused_count,
            host_show_ms = t0.elapsed().as_millis(),
            "overlay windows presented"
        );
    }
}

pub(super) use imp::{
    close_overlay_on_slint_thread, open_overlay_on_slint_thread,
    release_idle_overlay_buffers_on_slint_thread, wake_overlay_on_slint_thread, OverlaySlot,
    PooledOverlayWindow,
};
