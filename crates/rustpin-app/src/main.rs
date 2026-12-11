#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod canvas;
mod config;
mod floating_ui;
mod history;
mod history_ui;
mod overlay;
mod pin;
mod record_ui;
mod render;
mod session;
mod settings_ui;
mod stitch_ui;
mod text;
mod theme;
mod translate_ui;

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rustpin_capture::capture_desktop;
use rustpin_core::CapturedFrame;
use rustpin_platform::{
    enable_per_monitor_v2, enumerate_monitors, enumerate_visible_windows, save_png_with_dialog,
    write_image_to_clipboard, write_text_to_clipboard, HotKeyRegistration, PlatformError,
    SingleInstance, TrayIcon, CMD_CAPTURE, CMD_EXIT, CMD_HISTORY, CMD_PIN_CLIPBOARD,
    CMD_RESTORE_PIN, CMD_SETTINGS, CMD_UNTHRU_PINS, HOTKEY_CAPTURE_ID, HOTKEY_PIN_ID, WM_TRAY_ICON,
};
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, PostQuitMessage, RegisterClassW, SetWindowLongPtrW, TranslateMessage,
    GWLP_USERDATA, MSG, WM_COMMAND, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::config::AppConfig;
use crate::history::HistoryStore;
use crate::overlay::{ActiveOverlay, WM_CAPTURE_DONE};
use crate::session::CaptureOutcome;

struct AppController {
    hwnd: HWND,
    hotkey_label: &'static str,
    pin_hotkey_label: Option<&'static str>,
    overlay: Option<ActiveOverlay>,
    config: AppConfig,
    history: HistoryStore,
}

impl AppController {
    fn archive_capture(&mut self, frame: &CapturedFrame, kind: &str, auto_save: bool) {
        if let Err(err) = self
            .history
            .record_frame(frame, kind, self.config.history_limit)
        {
            error!("failed to record capture history: {err}");
        }
        if auto_save && self.config.auto_save {
            let dir = PathBuf::from(&self.config.save_dir);
            if std::fs::create_dir_all(&dir).is_ok() {
                let ts = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let path = dir.join(format!("{}_{ts}.png", self.config.file_prefix));
                if let Ok(bytes) = frame.encode_png() {
                    if let Err(err) = std::fs::write(&path, bytes) {
                        error!("auto-save PNG failed: {err}");
                    } else {
                        info!(path = %path.display(), "auto-saved screenshot");
                    }
                }
            }
        }
    }
    fn start_capture(&mut self) {
        if self.overlay.is_some() {
            return;
        }

        let started = Instant::now();
        let monitors = match enumerate_monitors() {
            Ok(m) if !m.is_empty() => m,
            Ok(_) => {
                warn!("no display monitors detected");
                return;
            }
            Err(err) => {
                error!("monitor enumeration failed: {err}");
                return;
            }
        };

        // 在创建 Overlay 之前先采集可见窗口轮廓并冻结桌面帧，防止抢占焦点导致悬浮弹窗消失。
        let snapshot = match capture_desktop(&monitors) {
            Ok(frame) => frame,
            Err(err) => {
                error!("desktop capture failed: {err}");
                return;
            }
        };
        let snap_rects = enumerate_visible_windows(snapshot.bounds);

        match ActiveOverlay::start(
            self.hwnd,
            monitors,
            snapshot,
            snap_rects,
            self.config.show_shortcut_guide,
            self.config.default_window_snap,
        ) {
            Ok(overlay) => {
                self.overlay = Some(overlay);
                info!(
                    elapsed_ms = started.elapsed().as_millis(),
                    "capture overlay ready"
                );
            }
            Err(err) => error!("failed to open capture overlays: {err}"),
        }
    }

    fn complete_capture(&mut self) {
        let Some(overlay) = self.overlay.take() else {
            return;
        };

        // 先销毁所有全屏置顶 Overlay，再执行剪贴板写入或弹出系统保存对话框。
        let (snapshot, Some(outcome)) = overlay.take_result() else {
            return;
        };

        match outcome {
            CaptureOutcome::Cancelled => info!("capture cancelled"),
            CaptureOutcome::CopyColor(color) => match write_text_to_clipboard(&color) {
                Ok(()) => info!(%color, "copied color to clipboard"),
                Err(err) => error!("failed to copy color: {err}"),
            },
            CaptureOutcome::CopyImage(rect) => {
                let Some(cropped) = snapshot.crop_global(rect) else {
                    return;
                };
                self.archive_capture(&cropped, "复制", true);
                match write_image_to_clipboard(&cropped) {
                    Ok(()) => info!(
                        width = cropped.width(),
                        height = cropped.height(),
                        "copied screenshot to clipboard"
                    ),
                    Err(err) => error!("clipboard write failed: {err}"),
                }
            }
            CaptureOutcome::SaveImage(rect) => {
                let Some(cropped) = snapshot.crop_global(rect) else {
                    return;
                };
                self.archive_capture(&cropped, "保存", false);
                match save_png_with_dialog(self.hwnd, &cropped) {
                    Ok(Some(path)) => info!(path = %path.display(), "saved screenshot"),
                    Ok(None) => info!("save dialog dismissed"),
                    Err(err) => error!("failed to save PNG: {err}"),
                }
            }
            CaptureOutcome::PinImage(rect) => {
                let Some(cropped) = snapshot.crop_global(rect) else {
                    return;
                };
                self.archive_capture(&cropped, "贴图", true);
                match pin::spawn_pin_window(cropped) {
                    Ok(()) => info!("pinned screenshot to desktop"),
                    Err(err) => error!("failed to spawn pin window: {err}"),
                }
            }
            CaptureOutcome::TranslateImage(rect) => {
                let Some(cropped) = snapshot.crop_global(rect) else {
                    return;
                };
                let ocr_cfg = self.config.to_ocr_config();
                match translate_ui::spawn_translate_window(cropped, ocr_cfg) {
                    Ok(()) => info!("opened screenshot translation window"),
                    Err(err) => error!("failed to open translation window: {err}"),
                }
            }
            CaptureOutcome::LongScreenshot(rect) => match stitch_ui::spawn_stitch_session(rect) {
                Ok(()) => info!("started long screenshot session"),
                Err(err) => error!("failed to start long screenshot: {err}"),
            },
            CaptureOutcome::RecordScreen(rect) => match record_ui::spawn_record_session(rect) {
                Ok(()) => info!("started screen recording session"),
                Err(err) => error!("failed to start screen recording: {err}"),
            },
        }
    }
}

fn main() {
    init_logging();
    enable_per_monitor_v2();

    let _instance = match SingleInstance::acquire() {
        Ok(lock) => lock,
        Err(PlatformError::AlreadyRunning) => {
            warn!("RustPin is already running");
            return;
        }
        Err(err) => {
            error!("single-instance lock failed: {err}");
            return;
        }
    };

    if let Err(err) = run_app() {
        error!("fatal error: {err}");
    }
}

fn init_logging() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

fn run_app() -> Result<(), PlatformError> {
    let hinstance = unsafe { GetModuleHandleW(None)? };
    let class_name = w!("RustPin.ControllerWindow");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(controller_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&wc);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class_name,
            w!("RustPin"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        )?
    };

    let hotkey = HotKeyRegistration::register_default(hwnd)?;
    let pin_hotkey = HotKeyRegistration::register_pin(hwnd).ok();
    let pin_label = pin_hotkey.as_ref().map(|h| h.label());
    let tooltip = match pin_label {
        Some(p) => format!("RustPin ({} / {})", hotkey.label(), p),
        None => format!("RustPin ({})", hotkey.label()),
    };
    let _tray = TrayIcon::create(hwnd, &tooltip)?;

    let controller = Box::new(RefCell::new(AppController {
        hwnd,
        hotkey_label: hotkey.label(),
        pin_hotkey_label: pin_label,
        overlay: None,
        config: AppConfig::load(),
        history: HistoryStore::open_default(),
    }));
    let controller_ptr = Box::into_raw(controller);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, controller_ptr as isize);
    }

    info!(hotkey = hotkey.label(), "RustPin ready in system tray");

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(hwnd);
        drop(Box::from_raw(controller_ptr));
    }

    Ok(())
}

unsafe extern "system" fn controller_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<AppController>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let controller = &*ptr;

    match msg {
        WM_HOTKEY => {
            match wparam.0 as i32 {
                HOTKEY_CAPTURE_ID => controller.borrow_mut().start_capture(),
                HOTKEY_PIN_ID => {
                    if let Err(err) = crate::pin::pin_from_clipboard() {
                        error!("failed to pin clipboard: {err}");
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CAPTURE_DONE => {
            controller.borrow_mut().complete_capture();
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            match lparam.0 as u32 {
                WM_LBUTTONDBLCLK => controller.borrow_mut().start_capture(),
                WM_RBUTTONUP => {
                    let ctrl = controller.borrow();
                    TrayIcon::show_context_menu(hwnd, ctrl.hotkey_label, ctrl.pin_hotkey_label);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            match wparam.0 & 0xFFFF {
                CMD_CAPTURE => controller.borrow_mut().start_capture(),
                CMD_PIN_CLIPBOARD => {
                    if let Err(err) = crate::pin::pin_from_clipboard() {
                        error!("failed to pin clipboard: {err}");
                    }
                }
                CMD_RESTORE_PIN => {
                    if let Err(err) = crate::pin::restore_last_pin() {
                        error!("failed to restore closed pin: {err}");
                    }
                }
                CMD_UNTHRU_PINS => crate::pin::disable_all_click_through(),
                CMD_HISTORY => {
                    if let Err(err) = history_ui::open_history_window() {
                        error!("failed to open history window: {err}");
                    }
                }
                CMD_SETTINGS => {
                    let current = controller.borrow().config.clone();
                    let ctrl_addr = ptr as usize;
                    if let Err(err) = settings_ui::open_settings_window(&current, move |next| {
                        let c = &*(ctrl_addr as *const RefCell<AppController>);
                        c.borrow_mut().config = next;
                    }) {
                        error!("failed to open settings window: {err}");
                    }
                }
                CMD_EXIT => PostQuitMessage(0),
                _ => {}
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
