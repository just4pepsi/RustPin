//! Slint 录屏与长截图浮动控制条宿主模块。
//!
//! 性能优化与同步呈现策略：
//! - Windows 下长截图侧边缩略图改由原生 Win32 `CreateDIBSection` + `BitBlt` 承载（[`WinStitchPreview`]），
//!   免去额外 Slint/OpenGL 窗口上下文创建与每帧 BGRA→RGBA 转码拷贝；
//! - 录屏条、长截图条与选项弹层在会话结束时通过 Win32 `SW_HIDE` 保留已预热的 HWND 与 OpenGL 上下文，
//!   二次及后续唤起 <2ms 即刻显现；
//! - 首次冷启动时，镂空蓝框与原生缩略图保持 `DWMWA_CLOAK` 遮蔽，待 Slint 工具栏首帧 HWND 就绪后
//!   在同一 DWM 帧瞬间同步解除遮蔽，彻底消除“先出蓝框、第二秒再出工具栏与缩略图”的视觉割裂；
//! - 选项弹层延迟 300ms 错峰预热，避免与工具栏首帧争抢 OpenGL 初始化时间导致切屏掉帧。

#[cfg(target_os = "windows")]
use super::pin_host::{apply_pin_win32_styles, native_hwnd};
use super::*;

/// Windows 原生 GDI 长截图实时缩略图窗口（零 OpenGL、支持 `DWMWA_CLOAK` 同步显现）。
#[cfg(target_os = "windows")]
pub(super) struct WinStitchPreview {
    hwnd: HWND,
    mem_dc: windows::Win32::Graphics::Gdi::HDC,
    bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    prev: windows::Win32::Graphics::Gdi::HGDIOBJ,
    bits: *mut u8,
    width: u32,
    height: u32,
    visible: bool,
    cloaked: bool,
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

    fn create() -> Option<Self> {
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
        hollow_frame_host::disable_window_transitions(hwnd);
        hollow_frame_host::set_window_cloaked(hwnd, true);
        Some(Self {
            hwnd,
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

    fn update_pixels(&mut self, w: u32, h: u32, bgra: &[u8]) -> bool {
        let byte_len = (w as usize).saturating_mul(h as usize).saturating_mul(4);
        if byte_len == 0 || bgra.len() < byte_len || !self.ensure_dib(w, h) {
            return false;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), self.bits, byte_len);
        }
        true
    }

    fn hwnd_raw(&self) -> isize {
        self.hwnd.0 as isize
    }

    fn reveal(&mut self) {
        if self.visible && self.cloaked {
            hollow_frame_host::set_window_cloaked(self.hwnd, false);
            self.cloaked = false;
        }
    }

    fn hide(&mut self) {
        if self.visible {
            hollow_frame_host::set_window_cloaked(self.hwnd, true);
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    self.hwnd,
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
            self.visible = false;
            self.cloaked = true;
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

// `sync_toolbar_spec` 已统一提升至 `slint_bridge` 以便全套 Slint 窗口共享。

fn report_record_bar_rects() {
    let (bar_rc, popup_rc) = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return (
                rustpin_core::PhysicalRect::default(),
                rustpin_core::PhysicalRect::default(),
            );
        };
        let bar = if ctx.record_bar_shown {
            ctx.record_bar_win
                .as_ref()
                .and_then(|w| w.upgrade())
                .map(|w| {
                    let p = w.window().position();
                    let s = w.window().size();
                    rustpin_core::PhysicalRect::new(p.x, p.y, s.width, s.height)
                })
                .unwrap_or_default()
        } else {
            rustpin_core::PhysicalRect::default()
        };
        let popup = if ctx.record_popup_shown {
            ctx.record_popup_win
                .as_ref()
                .and_then(|w| w.upgrade())
                .map(|w| {
                    let p = w.window().position();
                    let s = w.window().size();
                    rustpin_core::PhysicalRect::new(p.x, p.y, s.width, s.height)
                })
                .unwrap_or_default()
        } else {
            rustpin_core::PhysicalRect::default()
        };
        (bar, popup)
    });
    crate::record_ui::post_bar_event(crate::record_ui::RecordBarEvent::BarRectChanged {
        bar: bar_rc,
        popup: popup_rc,
    });
}

fn ensure_record_bar_window() -> Option<RecordBarWindow> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.record_bar_win.as_ref()?.upgrade())
    });
    if let Some(w) = existing {
        return Some(w);
    }
    let win = match RecordBarWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 RecordBarWindow 失败: {err}");
            return None;
        }
    };
    sync_toolbar_spec(&win.global::<ToolbarSpec>());
    win.on_btn_clicked(|kind, anchor_x| {
        let ev = crate::record_ui::RecordBarEvent::Button {
            kind: kind.to_string(),
            anchor_x,
        };
        if matches!(
            kind.as_str(),
            "delay" | "format" | "fps" | "audio_system" | "audio_mic"
        ) {
            // 选项弹层与双音频开关直接同步分发，消除往返事件循环的延迟。
            crate::record_ui::handle_bar_event(ev);
        } else {
            crate::record_ui::post_bar_event(ev);
        }
    });
    win.on_drag_started(|| {
        crate::record_ui::post_bar_event(crate::record_ui::RecordBarEvent::DismissPopup);
    });
    {
        let weak = win.as_weak();
        win.on_drag_moved(move |dx_l, dy_l| {
            if let Some(w) = weak.upgrade() {
                let scale = w.window().scale_factor().max(1.0);
                let dx = (dx_l * scale).round() as i32;
                let dy = (dy_l * scale).round() as i32;
                if dx != 0 || dy != 0 {
                    let cur = w.window().position();
                    w.window().set_position(slint::WindowPosition::Physical(
                        slint::PhysicalPosition::new(cur.x + dx, cur.y + dy),
                    ));
                    report_record_bar_rects();
                }
            }
        });
    }
    win.on_escape_pressed(|| {
        crate::record_ui::post_bar_event(crate::record_ui::RecordBarEvent::Escape);
    });
    win.window().on_close_requested(|| {
        crate::record_ui::post_bar_event(crate::record_ui::RecordBarEvent::Escape);
        slint::CloseRequestResponse::HideWindow
    });

    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.record_bar_win = Some(weak);
        }
    });
    Some(win)
}

fn ensure_record_popup_window() -> Option<RecordPopupWindow> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.record_popup_win.as_ref()?.upgrade())
    });
    if let Some(w) = existing {
        return Some(w);
    }
    let win = match RecordPopupWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 RecordPopupWindow 失败: {err}");
            return None;
        }
    };
    win.on_select_item(|idx| {
        if idx >= 0 {
            let is_stitch =
                SLINT_CTX.with(|slot| slot.borrow().as_ref().is_some_and(|c| c.popup_owner_stitch));
            if is_stitch {
                crate::stitch_ui::handle_bar_event(
                    crate::stitch_ui::StitchBarEvent::SelectDirection(idx as usize),
                );
            } else {
                crate::record_ui::handle_bar_event(
                    crate::record_ui::RecordBarEvent::SelectOption {
                        index: idx as usize,
                    },
                );
            }
        }
    });
    win.on_dismiss(|| {
        let is_stitch =
            SLINT_CTX.with(|slot| slot.borrow().as_ref().is_some_and(|c| c.popup_owner_stitch));
        if is_stitch {
            crate::stitch_ui::handle_bar_event(crate::stitch_ui::StitchBarEvent::DismissPopup);
        } else {
            crate::record_ui::handle_bar_event(crate::record_ui::RecordBarEvent::DismissPopup);
        }
    });
    win.window().on_close_requested(|| {
        let is_stitch =
            SLINT_CTX.with(|slot| slot.borrow().as_ref().is_some_and(|c| c.popup_owner_stitch));
        if is_stitch {
            crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::DismissPopup);
        } else {
            crate::record_ui::post_bar_event(crate::record_ui::RecordBarEvent::DismissPopup);
        }
        slint::CloseRequestResponse::HideWindow
    });

    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.record_popup_win = Some(weak);
        }
    });
    Some(win)
}

/// 错峰预热选项弹层窗口的底层 Win32 HWND 与 OpenGL 上下文，待工具栏稳定显现 300ms 后再执行，
/// 既保证首帧零竞争掉帧，又消除首次点击延迟/格式/帧率按钮时的初始化卡顿。
#[cfg(target_os = "windows")]
fn schedule_deferred_popup_prewarm() {
    let already_warm = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|ctx| ctx.record_popup_hwnd.is_some() || ctx.record_popup_shown)
    });
    if already_warm {
        return;
    }
    slint::Timer::single_shot(std::time::Duration::from_millis(300), || {
        let should_prewarm = SLINT_CTX.with(|slot| {
            slot.borrow().as_ref().is_some_and(|ctx| {
                (ctx.record_bar_shown || ctx.stitch_bar_shown)
                    && ctx.record_popup_hwnd.is_none()
                    && !ctx.record_popup_shown
            })
        });
        if should_prewarm {
            prewarm_record_popup_window();
        }
    });
}

#[cfg(target_os = "windows")]
fn prewarm_record_popup_window() {
    let already_warm = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|ctx| ctx.record_popup_hwnd.is_some() || ctx.record_popup_shown)
    });
    if already_warm {
        return;
    }
    let Some(popup) = ensure_record_popup_window() else {
        return;
    };
    popup.window().set_position(slint::WindowPosition::Physical(
        slint::PhysicalPosition::new(-32000, -32000),
    ));
    let _ = popup.show();
    schedule_finish_popup_prewarm(0);
}

#[cfg(target_os = "windows")]
fn schedule_finish_popup_prewarm(attempt: u8) {
    let delay_ms = if attempt == 0 { 1 } else { 16 };
    slint::Timer::single_shot(std::time::Duration::from_millis(delay_ms), move || {
        let done = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let Some(ctx) = borrow.as_mut() else {
                return true;
            };
            let Some(popup) = ctx.record_popup_win.as_ref().and_then(|w| w.upgrade()) else {
                return true;
            };
            let Some(h_raw) = native_hwnd(popup.window()) else {
                return false;
            };
            let hwnd = HWND(h_raw as *mut _);
            hollow_frame_host::disable_window_transitions(hwnd);
            apply_pin_win32_styles(h_raw);
            ctx.record_popup_hwnd = Some(h_raw);
            if !ctx.record_popup_shown {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                        hwnd,
                        windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                    );
                }
            }
            true
        });
        if !done && attempt < 10 {
            schedule_finish_popup_prewarm(attempt + 1);
        }
    });
}

/// 轻量隐藏选项弹层：Windows 上仅 `SW_HIDE` 保留已初始化的 HWND / OpenGL 上下文。
fn dismiss_popup_window_fast() {
    SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return;
        };
        if !ctx.record_popup_shown {
            return;
        }
        ctx.record_popup_shown = false;
        let Some(popup) = ctx.record_popup_win.as_ref().and_then(|w| w.upgrade()) else {
            return;
        };
        #[cfg(target_os = "windows")]
        {
            let hwnd_raw = ctx
                .record_popup_hwnd
                .or_else(|| native_hwnd(popup.window()));
            if let Some(raw) = hwnd_raw {
                ctx.record_popup_hwnd = Some(raw);
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                        HWND(raw as *mut _),
                        windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                    );
                }
                return;
            }
        }
        let _ = popup.hide();
    });
}

/// 一次性解除所有等待同步的镂空边框与原生缩略图遮蔽。
#[cfg(target_os = "windows")]
fn reveal_synced_session_visuals() {
    hollow_frame_host::reveal_all_cloaked_hollow_frames_on_slint_thread();
    SLINT_CTX.with(|slot| {
        if let Some(p) = slot
            .borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.win_stitch_preview.as_mut())
        {
            p.reveal();
        }
    });
}

/// 冷启动路径：等待 Slint/winit 创建真实 HWND 并提交首帧后，缓存句柄、补齐样式并同帧解除蓝框与缩略图遮蔽。
#[cfg(target_os = "windows")]
fn schedule_cold_bar_reveal(is_record: bool, attempt: u8) {
    let delay_ms = if attempt == 0 { 1 } else { 16 };
    slint::Timer::single_shot(std::time::Duration::from_millis(delay_ms), move || {
        let ready = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let Some(ctx) = borrow.as_mut() else {
                return true;
            };
            let (shown, h_raw) = if is_record {
                let h = ctx
                    .record_bar_win
                    .as_ref()
                    .and_then(|w| w.upgrade())
                    .and_then(|w| native_hwnd(w.window()));
                (ctx.record_bar_shown, h)
            } else {
                let h = ctx
                    .stitch_bar_win
                    .as_ref()
                    .and_then(|w| w.upgrade())
                    .and_then(|w| native_hwnd(w.window()));
                (ctx.stitch_bar_shown, h)
            };
            if !shown {
                return true;
            }
            let Some(raw) = h_raw else {
                return false;
            };
            let hwnd = HWND(raw as *mut _);
            hollow_frame_host::disable_window_transitions(hwnd);
            apply_pin_win32_styles(raw);
            if is_record {
                ctx.record_bar_hwnd = Some(raw);
            } else {
                ctx.stitch_bar_hwnd = Some(raw);
            }
            true
        });

        if ready || attempt >= 30 {
            reveal_synced_session_visuals();
            if is_record {
                report_record_bar_rects();
            } else {
                report_stitch_bar_hwnds();
            }
            schedule_deferred_popup_prewarm();
        } else {
            schedule_cold_bar_reveal(is_record, attempt + 1);
        }
    });
}

/// 统一呈现录屏/长截图选项弹层：复用常驻预热 HWND，单次 `SetWindowPos` 瞬时定位显现。
fn present_popup_window(
    popup: &RecordPopupWindow,
    bar: &slint::Window,
    card_w: f32,
    anchor_x: f32,
    title: &str,
    items: Vec<slint::SharedString>,
    selected_index: i32,
) {
    let scale = bar.scale_factor().max(1.0);
    let bar_pos = bar.position();
    let popup_w_px = ((card_w + 12.0) * scale).round() as i32;
    let popup_h_px = ((items.len() as f32 * 30.0 + 42.0) * scale).round() as i32;
    let px = bar_pos.x + (anchor_x * scale).round() as i32 - popup_w_px / 2;
    let py = (bar_pos.y - popup_h_px - 4).max(8);
    popup.set_dark_mode(theme::is_dark());
    sync_palette(&popup.global::<Palette>());
    popup.set_card_w(card_w);
    popup.set_popup_title(title.into());
    popup.set_items(slint::ModelRc::new(slint::VecModel::from(items)));
    popup.set_selected_index(selected_index);

    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.record_popup_shown = true;
        }
    });

    #[cfg(target_os = "windows")]
    {
        let cached_hwnd = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let ctx = borrow.as_mut()?;
            let raw = ctx
                .record_popup_hwnd
                .or_else(|| native_hwnd(popup.window()));
            if let Some(h) = raw {
                ctx.record_popup_hwnd = Some(h);
            }
            raw
        });
        if let Some(h_raw) = cached_hwnd {
            let hwnd = HWND(h_raw as *mut _);
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                    px,
                    py,
                    popup_w_px.max(1),
                    popup_h_px.max(1),
                    windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE
                        | windows::Win32::UI::WindowsAndMessaging::SWP_SHOWWINDOW,
                );
            }
            popup.window().request_redraw();
            return;
        }
        popup.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(px, py),
        ));
        popup
            .window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                popup_w_px.max(1) as u32,
                popup_h_px.max(1) as u32,
            )));
        let _ = popup.show();
        schedule_finish_popup_prewarm(0);
    }
    #[cfg(not(target_os = "windows"))]
    {
        popup.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(px, py),
        ));
        popup
            .window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                popup_w_px.max(1) as u32,
                popup_h_px.max(1) as u32,
            )));
        let _ = popup.show();
    }
}

pub(super) fn show_record_bar_on_slint_thread(snap: crate::record_ui::RecordBarSnapshot) {
    let (was_shown, cached_hwnd) = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        if let Some(ctx) = borrow.as_mut() {
            ctx.popup_owner_stitch = false;
            (ctx.record_bar_shown, ctx.record_bar_hwnd)
        } else {
            (false, None)
        }
    });
    let Some(bar) = ensure_record_bar_window() else {
        return;
    };
    bar.set_dark_mode(theme::is_dark());
    sync_palette(&bar.global::<Palette>());
    sync_toolbar_spec(&bar.global::<ToolbarSpec>());
    bar.set_phase(snap.phase);
    bar.set_delay_label(snap.delay_label.into());
    bar.set_format_label(snap.format_label.into());
    bar.set_fps_label(snap.fps_label.into());
    bar.set_system_audio_enabled(snap.system_audio_enabled);
    bar.set_mic_audio_enabled(snap.mic_audio_enabled);
    bar.set_audio_is_gif(snap.audio_is_gif);
    bar.set_show_input_hud(snap.show_input_hud);
    bar.set_annotating(snap.annotating);
    bar.set_active_tool(snap.active_tool.into());
    bar.set_style_bar_open(snap.style_bar_open);
    bar.set_can_undo(snap.can_undo);
    bar.set_has_annotations(snap.has_annotations);
    let visible_slots = crate::config::current_record_toolbar_visible_slots();
    let mut slot_items = Vec::with_capacity(visible_slots.len());
    for (idx, meta) in visible_slots.iter().enumerate() {
        let divider_before = idx > 0 && visible_slots[idx - 1].group != meta.group;
        let action = match meta.key {
            "style" => "toggle_style_bar",
            "undo" => "annot_undo",
            "clear" => "annot_clear",
            "pointer" => "tool_pointer",
            "pen" => "tool_pen",
            "shape" => "tool_shape",
            "arrow" => "tool_arrow",
            "polyline" => "tool_polyline",
            "text" => "tool_text",
            "step" => "tool_step",
            "mosaic" => "tool_mosaic",
            "eraser" => "tool_eraser",
            _ => "",
        };
        slot_items.push(RecordBarSlot {
            key: meta.key.into(),
            action: action.into(),
            icon_id: meta.icon_id,
            divider_before,
        });
    }
    bar.set_annot_slots(slint::ModelRc::new(slint::VecModel::from(slot_items)));
    bar.set_timer_text(snap.timer_text.into());
    bar.set_active_popup(snap.active_popup);

    if let Some((px, py)) = snap.pos {
        bar.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(px, py),
        ));
    }

    let need_present = !was_shown || snap.pos.is_some();
    if need_present {
        SLINT_CTX.with(|slot| {
            if let Some(ctx) = slot.borrow_mut().as_mut() {
                ctx.record_bar_shown = true;
            }
        });
        #[cfg(target_os = "windows")]
        {
            let hwnd_opt = cached_hwnd.or_else(|| native_hwnd(bar.window()));
            if let Some(h_raw) = hwnd_opt {
                SLINT_CTX.with(|slot| {
                    if let Some(ctx) = slot.borrow_mut().as_mut() {
                        ctx.record_bar_hwnd = Some(h_raw);
                    }
                });
                let hwnd = HWND(h_raw as *mut _);
                hollow_frame_host::disable_window_transitions(hwnd);
                apply_pin_win32_styles(h_raw);
                unsafe {
                    use windows::Win32::UI::WindowsAndMessaging::{
                        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
                        SWP_SHOWWINDOW,
                    };
                    let (flags, x, y) = match snap.pos {
                        Some((px, py)) => (SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW, px, py),
                        None => (
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                            0,
                            0,
                        ),
                    };
                    let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, 0, 0, flags);
                }
                bar.window().request_redraw();
                reveal_synced_session_visuals();
                schedule_deferred_popup_prewarm();
            } else {
                let _ = bar.show();
                bar.window().request_redraw();
                schedule_cold_bar_reveal(true, 0);
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = bar.show();
            bar.window().request_redraw();
            let _ = ensure_record_popup_window();
        }
    }

    if !need_present && snap.annotating {
        raise_record_bar_topmost_on_slint_thread();
    }

    if snap.active_popup >= 0 && !snap.popup_items.is_empty() {
        if let Some(popup) = ensure_record_popup_window() {
            let items: Vec<slint::SharedString> =
                snap.popup_items.into_iter().map(Into::into).collect();
            present_popup_window(
                &popup,
                bar.window(),
                snap.popup_card_w,
                snap.popup_anchor_x,
                &snap.popup_title,
                items,
                snap.popup_selected,
            );
        }
    } else {
        dismiss_popup_window_fast();
    }
    report_record_bar_rects();
}

/// 将录屏一体控制条及已展开的选项弹层重新压到 `HWND_TOPMOST` 最顶层（不抢占焦点），
/// 确保在持续绘画态下即使控制条位于录制区域上方，也能随时无缝点击操作。
pub(super) fn raise_record_bar_topmost_on_slint_thread() {
    #[cfg(target_os = "windows")]
    {
        let (bar_hwnd, popup_hwnd) = SLINT_CTX.with(|slot| {
            let borrow = slot.borrow();
            let Some(ctx) = borrow.as_ref() else {
                return (None, None);
            };
            let bar = if ctx.record_bar_shown {
                ctx.record_bar_hwnd.or_else(|| {
                    ctx.record_bar_win
                        .as_ref()
                        .and_then(|w| w.upgrade())
                        .and_then(|w| native_hwnd(w.window()))
                })
            } else {
                None
            };
            let popup = if ctx.record_popup_shown && !ctx.popup_owner_stitch {
                ctx.record_popup_hwnd.or_else(|| {
                    ctx.record_popup_win
                        .as_ref()
                        .and_then(|w| w.upgrade())
                        .and_then(|w| native_hwnd(w.window()))
                })
            } else {
                None
            };
            (bar, popup)
        });
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            };
            if let Some(raw) = bar_hwnd {
                let _ = SetWindowPos(
                    HWND(raw as *mut _),
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            if let Some(raw) = popup_hwnd {
                let _ = SetWindowPos(
                    HWND(raw as *mut _),
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }
}

pub(super) fn hide_record_bar_on_slint_thread() {
    dismiss_popup_window_fast();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.record_bar_shown = false;
            #[cfg(target_os = "windows")]
            {
                let hwnd_raw = ctx.record_bar_hwnd.or_else(|| {
                    ctx.record_bar_win
                        .as_ref()
                        .and_then(|w| w.upgrade())
                        .and_then(|w| native_hwnd(w.window()))
                });
                if let Some(raw) = hwnd_raw {
                    ctx.record_bar_hwnd = Some(raw);
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                            HWND(raw as *mut _),
                            windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                        );
                    }
                    return;
                }
            }
            if let Some(bar) = ctx.record_bar_win.as_ref().and_then(|w| w.upgrade()) {
                let _ = bar.hide();
            }
        }
    });
}

fn report_stitch_bar_hwnds() {
    let bar_rc = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|c| c.stitch_bar_shown)
            .and_then(|c| c.stitch_bar_win.as_ref()?.upgrade())
            .map(|w| {
                let p = w.window().position();
                let s = w.window().size();
                rustpin_core::PhysicalRect::new(p.x, p.y, s.width, s.height)
            })
            .unwrap_or_default()
    });
    #[cfg(target_os = "windows")]
    let (bar_hwnd, popup_hwnd, preview_hwnd) = SLINT_CTX.with(|slot| {
        let b = slot.borrow();
        let Some(c) = b.as_ref() else {
            return (0, 0, 0);
        };
        (
            c.stitch_bar_hwnd
                .or_else(|| {
                    c.stitch_bar_win
                        .as_ref()
                        .and_then(|w| w.upgrade())
                        .and_then(|w| native_hwnd(w.window()))
                })
                .unwrap_or(0),
            c.record_popup_hwnd
                .or_else(|| {
                    c.record_popup_win
                        .as_ref()
                        .and_then(|w| w.upgrade())
                        .and_then(|w| native_hwnd(w.window()))
                })
                .unwrap_or(0),
            c.win_stitch_preview
                .as_ref()
                .map_or(0, WinStitchPreview::hwnd_raw),
        )
    });
    #[cfg(not(target_os = "windows"))]
    let (bar_hwnd, popup_hwnd, preview_hwnd) = (0, 0, 0);
    crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::HwndsChanged {
        bar: bar_rc,
        bar_hwnd,
        popup_hwnd,
        preview_hwnd,
    });
}

fn ensure_stitch_bar_window() -> Option<StitchBarWindow> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.stitch_bar_win.as_ref()?.upgrade())
    });
    if let Some(w) = existing {
        return Some(w);
    }
    let win = match StitchBarWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 StitchBarWindow 失败: {err}");
            return None;
        }
    };
    sync_toolbar_spec(&win.global::<ToolbarSpec>());
    win.on_btn_clicked(|kind, anchor_x| {
        let ev = crate::stitch_ui::StitchBarEvent::Button {
            kind: kind.to_string(),
            anchor_x,
        };
        if kind.as_str() == "direction" {
            crate::stitch_ui::handle_bar_event(ev);
        } else {
            crate::stitch_ui::post_bar_event(ev);
        }
    });
    win.on_drag_started(|| {
        crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::DragStarted);
    });
    {
        let weak = win.as_weak();
        win.on_drag_moved(move |dx_l, dy_l| {
            if let Some(w) = weak.upgrade() {
                let scale = w.window().scale_factor().max(1.0);
                let dx = (dx_l * scale).round() as i32;
                let dy = (dy_l * scale).round() as i32;
                if dx != 0 || dy != 0 {
                    let cur = w.window().position();
                    w.window().set_position(slint::WindowPosition::Physical(
                        slint::PhysicalPosition::new(cur.x + dx, cur.y + dy),
                    ));
                    report_stitch_bar_hwnds();
                }
            }
        });
    }
    win.on_drag_ended(|| {
        crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::DragEnded);
    });
    win.on_escape_pressed(|| {
        crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::Escape);
    });
    win.window().on_close_requested(|| {
        crate::stitch_ui::post_bar_event(crate::stitch_ui::StitchBarEvent::Escape);
        slint::CloseRequestResponse::HideWindow
    });

    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.stitch_bar_win = Some(weak);
        }
    });
    Some(win)
}

pub(super) fn show_stitch_bar_on_slint_thread(snap: crate::stitch_ui::StitchBarSnapshot) {
    let (was_shown, cached_hwnd) = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        if let Some(ctx) = borrow.as_mut() {
            ctx.popup_owner_stitch = true;
            (ctx.stitch_bar_shown, ctx.stitch_bar_hwnd)
        } else {
            (false, None)
        }
    });
    let Some(bar) = ensure_stitch_bar_window() else {
        return;
    };
    bar.set_dark_mode(theme::is_dark());
    sync_palette(&bar.global::<Palette>());
    sync_toolbar_spec(&bar.global::<ToolbarSpec>());
    bar.set_size_label(snap.size_label.into());
    bar.set_is_horizontal(snap.is_horizontal);
    bar.set_auto_scrolling(snap.auto_scrolling);
    bar.set_popup_open(snap.popup_open);

    if let Some((px, py)) = snap.pos {
        bar.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(px, py),
        ));
    }

    let need_present = !was_shown || snap.pos.is_some();
    if need_present {
        SLINT_CTX.with(|slot| {
            if let Some(ctx) = slot.borrow_mut().as_mut() {
                ctx.stitch_bar_shown = true;
            }
        });
        #[cfg(target_os = "windows")]
        {
            let hwnd_opt = cached_hwnd.or_else(|| native_hwnd(bar.window()));
            if let Some(h_raw) = hwnd_opt {
                SLINT_CTX.with(|slot| {
                    if let Some(ctx) = slot.borrow_mut().as_mut() {
                        ctx.stitch_bar_hwnd = Some(h_raw);
                    }
                });
                let hwnd = HWND(h_raw as *mut _);
                hollow_frame_host::disable_window_transitions(hwnd);
                apply_pin_win32_styles(h_raw);
                unsafe {
                    use windows::Win32::UI::WindowsAndMessaging::{
                        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
                        SWP_SHOWWINDOW,
                    };
                    let (flags, x, y) = match snap.pos {
                        Some((px, py)) => (SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW, px, py),
                        None => (
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                            0,
                            0,
                        ),
                    };
                    let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, 0, 0, flags);
                }
                bar.window().request_redraw();
                reveal_synced_session_visuals();
                schedule_deferred_popup_prewarm();
            } else {
                let _ = bar.show();
                bar.window().request_redraw();
                schedule_cold_bar_reveal(false, 0);
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = bar.show();
            bar.window().request_redraw();
            let _ = ensure_record_popup_window();
        }
    }

    if snap.popup_open {
        if let Some(popup) = ensure_record_popup_window() {
            let items: Vec<slint::SharedString> = crate::stitch_ui::DIRECTION_MENU_ITEMS
                .iter()
                .map(|s| (*s).into())
                .collect();
            present_popup_window(
                &popup,
                bar.window(),
                136.0,
                snap.popup_anchor_x,
                "拼接方向",
                items,
                snap.selected_direction,
            );
        }
    } else {
        dismiss_popup_window_fast();
    }
    report_stitch_bar_hwnds();
}

pub(super) fn show_stitch_preview_on_slint_thread(snap: crate::stitch_ui::StitchPreviewSnapshot) {
    #[cfg(target_os = "windows")]
    {
        let paint_target = SLINT_CTX.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let ctx = borrow.as_mut()?;
            if ctx.win_stitch_preview.is_none() {
                ctx.win_stitch_preview = WinStitchPreview::create();
            }
            let preview = ctx.win_stitch_preview.as_mut()?;
            if !preview.update_pixels(snap.width.max(1), snap.height.max(1), &snap.bgra) {
                return None;
            }
            let bar_warm = ctx.stitch_bar_hwnd.is_some();
            let should_reveal = bar_warm || ctx.stitch_bar_shown;
            let just_shown = !preview.visible;
            preview.visible = true;
            if !should_reveal {
                preview.cloaked = true;
            }
            Some((preview.hwnd, just_shown, should_reveal))
        });

        if let Some((hwnd, just_shown, should_reveal)) = paint_target {
            unsafe {
                use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
                use windows::Win32::UI::WindowsAndMessaging::{
                    SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOCOPYBITS,
                    SW_SHOWNOACTIVATE,
                };
                if just_shown {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    snap.x,
                    snap.y,
                    snap.width.max(1) as i32,
                    snap.height.max(1) as i32,
                    SWP_NOACTIVATE | SWP_NOCOPYBITS,
                );
                let _ = InvalidateRect(hwnd, None, false);
                let _ = UpdateWindow(hwnd);
            }
            if should_reveal {
                SLINT_CTX.with(|slot| {
                    if let Some(p) = slot
                        .borrow_mut()
                        .as_mut()
                        .and_then(|ctx| ctx.win_stitch_preview.as_mut())
                    {
                        p.reveal();
                    }
                });
            }
            report_stitch_bar_hwnds();
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let existing = SLINT_CTX.with(|slot| {
            slot.borrow()
                .as_ref()
                .and_then(|ctx| ctx.stitch_preview_win.as_ref()?.upgrade())
        });
        let win = if let Some(w) = existing {
            w
        } else {
            let w = match StitchPreviewWindow::new() {
                Ok(w) => w,
                Err(err) => {
                    error!("创建 StitchPreviewWindow 失败: {err}");
                    return;
                }
            };
            let weak = w.as_weak();
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow_mut().as_mut() {
                    ctx.stitch_preview_win = Some(weak);
                }
            });
            w
        };
        let preview_was_visible = win.window().is_visible();
        win.set_preview_image(bgra_to_slint_image(snap.width, snap.height, &snap.bgra));
        win.window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                snap.width.max(1),
                snap.height.max(1),
            )));
        win.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(snap.x, snap.y),
        ));
        if !preview_was_visible {
            let _ = win.show();
            win.window().request_redraw();
        }
        report_stitch_bar_hwnds();
    }
}

pub(super) fn hide_stitch_bar_on_slint_thread() {
    let owner_is_stitch =
        SLINT_CTX.with(|slot| slot.borrow().as_ref().is_some_and(|c| c.popup_owner_stitch));
    if owner_is_stitch {
        dismiss_popup_window_fast();
    }
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.stitch_bar_shown = false;
            #[cfg(target_os = "windows")]
            {
                if let Some(p) = ctx.win_stitch_preview.as_mut() {
                    p.hide();
                }
                let hwnd_raw = ctx.stitch_bar_hwnd.or_else(|| {
                    ctx.stitch_bar_win
                        .as_ref()
                        .and_then(|w| w.upgrade())
                        .and_then(|w| native_hwnd(w.window()))
                });
                if let Some(raw) = hwnd_raw {
                    ctx.stitch_bar_hwnd = Some(raw);
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                            HWND(raw as *mut _),
                            windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                        );
                    }
                    return;
                }
            }
            if let Some(bar) = ctx.stitch_bar_win.as_ref().and_then(|w| w.upgrade()) {
                let _ = bar.hide();
            }
            if let Some(preview) = ctx.stitch_preview_win.as_ref().and_then(|w| w.upgrade()) {
                preview.set_preview_image(slint::Image::default());
                let _ = preview.hide();
            }
        }
    });
}
