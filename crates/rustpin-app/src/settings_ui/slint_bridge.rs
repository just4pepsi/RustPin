//! Slint 设置中心窗口桥接模块。
//!
//! 职责：
//! - 整个进程生命周期内仅启动 **一个** 常驻 Slint 线程（满足 `i-slint-backend-winit` 只能在同一线程初始化的限制）；
//! - 关闭窗口时仅 `HideWindow` 隐藏并回收瞬态内存，再次打开时通过 `invoke_from_event_loop` 零延迟唤醒；
//! - 将 [`AppConfig`] 同步至 `SettingsWindow` 属性，并将变更通过 `controller_bus` 回传主线程执行 `apply_config`。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;

use rustpin_platform::{write_text_to_clipboard, PlatformError};
use slint::{Color, ComponentHandle};
use tracing::{error, info, warn};
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::HWND;

use crate::config::AppConfig;
use crate::controller_bus::{self, ControllerMsg};
use crate::theme;
use crate::updater::{cached_available_update, DownloadProgress, UpdateCheckResult, UpdateSource};

use super::{ActiveHotkeys, BannerRequest, ToastAction, ToastRequest, TranslateOpenRequest};

slint::include_modules!();

#[path = "banner_host.rs"]
mod banner_host;
#[path = "bars_host.rs"]
mod bars_host;
#[path = "clipboard_popup_host.rs"]
mod clipboard_popup_host;
#[path = "history_host.rs"]
mod history_host;
#[path = "hollow_frame_host.rs"]
mod hollow_frame_host;
#[path = "hud_host.rs"]
mod hud_host;
#[path = "image_editor_host.rs"]
mod image_editor_host;
#[path = "overlay_host.rs"]
mod overlay_host;
#[path = "pin_host.rs"]
mod pin_host;
#[path = "quick_translate_host.rs"]
mod quick_translate_host;
#[path = "settings_helpers.rs"]
mod settings_helpers;
#[path = "settings_window.rs"]
mod settings_window;
#[path = "toast_host.rs"]
mod toast_host;
#[path = "translate_host.rs"]
mod translate_host;

use banner_host::{
    apply_banner_request, hide_banner_on_slint_thread, hide_countdown_on_slint_thread,
    show_countdown_on_slint_thread, update_banner_delay_on_slint_thread,
};
use bars_host::{
    hide_record_bar_on_slint_thread, hide_stitch_bar_on_slint_thread,
    raise_record_bar_topmost_on_slint_thread, show_record_bar_on_slint_thread,
    show_stitch_bar_on_slint_thread, show_stitch_preview_on_slint_thread,
};
use clipboard_popup_host::{
    refresh_clipboard_popup_if_open_on_slint_thread, refresh_clipboard_popup_theme_on_slint_thread,
    toggle_clipboard_popup_on_slint_thread, ClipboardPopupState,
};
use history_host::{
    refresh_history_on_slint_thread, select_history_category_for_win, sync_history_page_for_win,
};
use hollow_frame_host::{
    hide_hollow_frame_on_slint_thread, set_hollow_frame_color_on_slint_thread,
    show_hollow_frame_on_slint_thread, HollowFrameSlot,
};
use hud_host::{
    hide_hud_overlay_on_slint_thread, show_hud_overlay_on_slint_thread, HudOverlaySlot,
};
use image_editor_host::{open_image_editor_on_slint_thread, ImageEditorSlot};
use overlay_host::{
    close_overlay_on_slint_thread, open_overlay_on_slint_thread,
    release_idle_overlay_buffers_on_slint_thread, wake_overlay_on_slint_thread, OverlaySlot,
    PooledOverlayWindow,
};
#[cfg(target_os = "windows")]
use pin_host::native_hwnd;
use pin_host::{
    refresh_pin_styles_on_slint_thread, replace_pin_frame_on_slint_thread,
    set_all_pins_hidden_on_slint_thread, spawn_pin_on_slint_thread,
};
use quick_translate_host::{
    handle_quick_translate_done, open_quick_translate_on_slint_thread,
    refresh_quick_translate_theme_on_slint_thread, sync_quick_translate_config_on_slint_thread,
    QuickTranslateState,
};
use settings_helpers::{
    apply_config_to_ui, apply_settings_window_position, config_prefers_dark, format_bytes_mb,
    open_url, read_settings_window_pos, should_skip_pos_save,
};
use settings_window::{apply_captured_hotkey_event, ensure_settings_window};
use toast_host::{
    hide_toast_on_slint_thread, show_record_result_on_slint_thread, show_toast_on_slint_thread,
};
use translate_host::{
    bgra_to_slint_image, handle_translate_ocr_done, handle_translate_text_done,
    open_translate_on_slint_thread, refresh_translate_theme_on_slint_thread,
};

const REPO_URL: &str = "https://github.com/just4pepsi/RustPin";
const ISSUES_URL: &str = "https://github.com/just4pepsi/RustPin/issues";
const RELEASES_URL: &str = "https://github.com/just4pepsi/RustPin/releases";
const FEEDBACK_URL: &str = "https://docs.qq.com/doc/DSmdNaGpNaGxtaHJR";

#[inline]
fn rgba_to_slint(c: rustpin_core::Rgba) -> Color {
    Color::from_argb_u8(c.a, c.r, c.g, c.b)
}

/// 同步更新单个原生窗口的标题栏/任务栏图标。
pub(super) fn apply_window_app_icon(win: &slint::Window, icon_spec: &str) {
    #[cfg(target_os = "windows")]
    if let Some(raw) = native_hwnd(win) {
        crate::app_icon::apply_window_icon_by_hwnd(raw, icon_spec);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (win, icon_spec);
    }
}

/// 同步更新所有已创建的带标题栏窗口（设置中心、翻译、快捷翻译、剪贴板弹窗、录屏结果）的图标。
pub(super) fn refresh_all_window_icons_on_slint_thread(icon_spec: &str) {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        if let Some(w) = ctx.win.as_ref().and_then(|wk| wk.upgrade()) {
            apply_window_app_icon(w.window(), icon_spec);
        }
        if let Some(w) = ctx.quick_translate_win.as_ref().and_then(|wk| wk.upgrade()) {
            apply_window_app_icon(w.window(), icon_spec);
        }
        if let Some(w) = ctx.clipboard_popup_win.as_ref().and_then(|wk| wk.upgrade()) {
            apply_window_app_icon(w.window(), icon_spec);
        }
        if let Some(w) = ctx.record_result_win.as_ref().and_then(|wk| wk.upgrade()) {
            apply_window_app_icon(w.window(), icon_spec);
        }
        for entry in ctx.translate_wins.values() {
            if let Some(w) = entry.win.upgrade() {
                apply_window_app_icon(w.window(), icon_spec);
            }
        }
    });
}

/// 同步 Windows 原生标题栏深浅色（DWM `DWMWA_USE_IMMERSIVE_DARK_MODE`），消除深色模式下白标题栏割裂感。
pub(super) fn apply_window_dark_titlebar(win: &slint::Window, dark: bool) {
    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;
        use std::mem::size_of;
        use windows::Win32::Foundation::BOOL;
        use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};

        let Some(raw) = native_hwnd(win) else {
            return;
        };
        let hwnd = HWND(raw as *mut c_void);
        let value = BOOL::from(dark);
        unsafe {
            // Windows 10 2004+ 与 Windows 11 使用属性 20，旧版 Windows 10 1903/1909 回退至 19
            if DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(20),
                (&value as *const BOOL).cast::<c_void>(),
                size_of::<BOOL>() as u32,
            )
            .is_err()
            {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWINDOWATTRIBUTE(19),
                    (&value as *const BOOL).cast::<c_void>(),
                    size_of::<BOOL>() as u32,
                );
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (win, dark);
    }
}

/// 将 Rust 全局 `theme::slint_palette()` 同步至任意 Slint 窗口的 `Palette` 全局对象。
pub(super) fn sync_palette(pal: &Palette<'_>) {
    let t = theme::slint_palette();
    pal.set_dark(t.is_dark);
    pal.set_bg_window(rgba_to_slint(t.bg_window));
    pal.set_bg_sidebar(rgba_to_slint(t.bg_sidebar));
    pal.set_bg_card(rgba_to_slint(t.bg_card));
    pal.set_bg_toolbar(rgba_to_slint(t.bg_toolbar));
    pal.set_bg_row_subtle(rgba_to_slint(t.bg_row_subtle));
    pal.set_bg_tag(rgba_to_slint(t.bg_tag));
    pal.set_bg_tag_blue(rgba_to_slint(t.bg_tag_blue));
    pal.set_bg_nav_active(rgba_to_slint(t.bg_nav_active));
    pal.set_bg_nav_hover(rgba_to_slint(t.bg_nav_hover));
    pal.set_bg_btn(rgba_to_slint(t.bg_btn));
    pal.set_bg_btn_hover(rgba_to_slint(t.bg_btn_hover));
    pal.set_bg_plain_hover(rgba_to_slint(t.bg_plain_hover));
    pal.set_bg_tooltip(rgba_to_slint(t.bg_tooltip));
    pal.set_bg_input(rgba_to_slint(t.bg_input));
    pal.set_border(rgba_to_slint(t.border));
    pal.set_border_control(rgba_to_slint(t.border_control));
    pal.set_text_primary(rgba_to_slint(t.text_primary));
    pal.set_text_secondary(rgba_to_slint(t.text_secondary));
    pal.set_text_muted(rgba_to_slint(t.text_muted));
    pal.set_text_accent(rgba_to_slint(t.text_accent));
    pal.set_accent(rgba_to_slint(t.accent));
    pal.set_accent_hover(rgba_to_slint(t.accent_hover));
}

/// 将 Rust `theme::ToolbarTheme::for_logical_ui()` 同步至任意 Slint 窗口的 `ToolbarSpec`。
pub(super) fn sync_toolbar_spec(spec: &ToolbarSpec<'_>) {
    let t = theme::ToolbarTheme::for_logical_ui();
    spec.set_icon_size(t.icon_size);
    spec.set_btn_size(t.btn_size as f32);
    spec.set_pad_x(t.pad_x as f32);
    spec.set_pad_y(t.pad_y as f32);
    spec.set_gap(t.gap as f32);
    spec.set_grip_w(t.grip_w as f32);
    spec.set_bar_h(t.bar_h as f32);
    spec.set_bar_radius(t.bar_radius);
    spec.set_btn_radius(t.btn_radius);
    spec.set_chip_h(t.chip_h as f32);
}

type SaveCallback = Box<dyn Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static>;

static SLINT_STARTED: AtomicBool = AtomicBool::new(false);
static HISTORY_OPEN: AtomicBool = AtomicBool::new(false);
static TRANSLATE_ACTIVE_COUNT: AtomicUsize = AtomicUsize::new(0);
static IS_OPEN: AtomicBool = AtomicBool::new(false);
static BANNER_VISIBLE: AtomicBool = AtomicBool::new(false);
static UPDATE_BUSY: AtomicBool = AtomicBool::new(false);
static DETECT_OCR_BUSY: AtomicBool = AtomicBool::new(false);
static PP_OCR_DOWNLOADING: AtomicBool = AtomicBool::new(false);
static RECORDING_HOTKEY: AtomicBool = AtomicBool::new(false);

/// 待回传主线程执行的配置保存请求。
static PENDING_SAVES: OnceLock<Mutex<Vec<AppConfig>>> = OnceLock::new();
/// 发送给常驻 Slint 线程的跨线程指令队列（配合 `invoke_from_event_loop` 即时唤醒，零轮询）。
static PENDING_UI_CMDS: OnceLock<Mutex<Vec<UiCmd>>> = OnceLock::new();

thread_local! {
    static SAVE_CALLBACK: RefCell<Option<SaveCallback>> = const { RefCell::new(None) };
    /// 仅在常驻 Slint UI 线程内持有窗口弱引用与当前配置状态。
    static SLINT_CTX: RefCell<Option<SlintUiCtx>> = const { RefCell::new(None) };
}

struct SlintUiCtx {
    win: Option<slint::Weak<SettingsWindow>>,
    settings_visible: bool,
    /// 默认居中打开或恢复默认设置时的窗口坐标基线；若关闭前未移动超过阈值则跳过写盘。
    settings_unchanged_pos: Option<rustpin_core::PhysicalPoint>,
    state: std::rc::Rc<RefCell<AppConfig>>,
    reset_confirm: std::rc::Rc<RefCell<bool>>,
    hotkey_capture_guard: Option<rustpin_platform::HotkeyCaptureGuard>,
    banner: Option<slint::Weak<TopBanner>>,
    banner_timer: slint::Timer,
    banner_delay: Option<(std::time::Instant, std::time::Duration)>,
    banner_hwnd: Option<isize>,
    banner_size_logical: (f32, f32),
    countdown: Option<slint::Weak<CountdownOverlay>>,
    countdown_hwnd: Option<isize>,
    toast: Option<slint::Weak<ToastCard>>,
    toast_timer: slint::Timer,
    toast_action: std::rc::Rc<RefCell<ToastAction>>,
    toast_dismiss_ms: u32,
    toast_hwnd: Option<isize>,
    history_store: std::rc::Rc<RefCell<crate::history::HistoryStore>>,
    history_category: std::rc::Rc<RefCell<crate::history::HistoryCategory>>,
    history_time_range: std::rc::Rc<RefCell<crate::history::HistoryTimeRange>>,
    history_search: std::rc::Rc<RefCell<String>>,
    history_filtered_ids: std::rc::Rc<RefCell<Vec<u64>>>,
    history_selected: std::rc::Rc<RefCell<Option<u64>>>,
    history_thumb_cache: std::rc::Rc<RefCell<HashMap<u64, slint::Image>>>,
    translate_wins: HashMap<u64, TranslateSlot>,
    translate_loading_timer: slint::Timer,
    clipboard_popup_win: Option<slint::Weak<ClipboardPopupWindow>>,
    clipboard_popup_state: std::rc::Rc<RefCell<ClipboardPopupState>>,
    quick_translate_win: Option<slint::Weak<QuickTranslateWindow>>,
    quick_translate_state: std::rc::Rc<RefCell<QuickTranslateState>>,
    record_result_win: Option<slint::Weak<RecordResultWindow>>,
    record_result_path: std::rc::Rc<RefCell<Option<PathBuf>>>,
    pin_wins: HashMap<u64, PinSlot>,
    pin_menu_win: Option<slint::Weak<PinMenuWindow>>,
    pin_menu_target: std::rc::Rc<RefCell<Option<u64>>>,
    record_bar_win: Option<slint::Weak<RecordBarWindow>>,
    record_bar_hwnd: Option<isize>,
    record_bar_shown: bool,
    record_popup_win: Option<slint::Weak<RecordPopupWindow>>,
    record_popup_hwnd: Option<isize>,
    record_popup_shown: bool,
    stitch_bar_win: Option<slint::Weak<StitchBarWindow>>,
    stitch_bar_hwnd: Option<isize>,
    stitch_bar_shown: bool,
    stitch_preview_win: Option<slint::Weak<StitchPreviewWindow>>,
    #[cfg(target_os = "windows")]
    win_stitch_preview: Option<bars_host::WinStitchPreview>,
    image_editor_wins: HashMap<u64, ImageEditorSlot>,
    overlay_slot: Option<OverlaySlot>,
    overlay_pool: Vec<PooledOverlayWindow>,
    hollow_frames: HashMap<u64, HollowFrameSlot>,
    hud_overlay: Option<HudOverlaySlot>,
    popup_owner_stitch: bool,
}

struct PinSlot {
    win: slint::Weak<PinWindow>,
    state: std::rc::Rc<RefCell<crate::pin::PinState>>,
}

struct TranslateSlot {
    win: slint::Weak<TranslateWindow>,
    state: std::rc::Rc<RefCell<crate::translate_ui::TranslateState>>,
}

enum UiCmd {
    Open {
        cfg: Box<AppConfig>,
        tab: i32,
        history_category: Option<crate::history::HistoryCategory>,
    },
    ShowBanner(BannerRequest),
    RefreshBannerDelay,
    HideBanner,
    ShowCountdown {
        remaining: u32,
        center: rustpin_core::PhysicalPoint,
    },
    HideCountdown,
    ShowToast(ToastRequest),
    HideToast,
    RefreshHistory,
    OpenTranslate(Box<TranslateOpenRequest>),
    RefreshTranslateTheme,
    TranslateOcrDone {
        id: u64,
        provider: String,
        result: Result<rustpin_ocr::OcrResult, String>,
    },
    TranslateTextDone {
        id: u64,
        result: Result<crate::translate_ui::TranslationOutput, String>,
    },
    ToggleClipboardPopup,
    RefreshClipboardPopup,
    OpenQuickTranslate {
        config: Box<rustpin_ocr::TranslationConfig>,
        prefill_text: Option<String>,
    },
    SyncQuickTranslateConfig(Box<rustpin_ocr::TranslationConfig>),
    QuickTranslateDone {
        turn_id: u64,
        result: Result<String, (String, bool)>,
    },
    ShowRecordResult(Box<crate::record_result::RecordResult>),
    SpawnPin {
        id: u64,
        frame: rustpin_core::CapturedFrame,
        prefs: crate::pin::PinPrefs,
    },
    ReplacePinFrame {
        id: u64,
        frame: rustpin_core::CapturedFrame,
    },
    RefreshPinStyles {
        prefs: crate::pin::PinPrefs,
    },
    SetAllPinsHidden(bool),
    ShowRecordBar(Box<crate::record_ui::RecordBarSnapshot>),
    RaiseRecordBarTopmost,
    HideRecordBar,
    ShowStitchBar(Box<crate::stitch_ui::StitchBarSnapshot>),
    ShowStitchPreview(Box<crate::stitch_ui::StitchPreviewSnapshot>),
    OpenImageEditor(Option<rustpin_core::CapturedFrame>),
    OpenOverlay(std::sync::Arc<std::sync::Mutex<crate::overlay::OverlayShared>>),
    WakeOverlay(u64),
    CloseOverlay(u64),
    ShowHollowFrame {
        id: u64,
        rect: rustpin_core::PhysicalRect,
        color: rustpin_core::Rgba,
        initially_cloaked: bool,
    },
    SetHollowFrameColor {
        id: u64,
        color: rustpin_core::Rgba,
    },
    HideHollowFrame(u64),
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    ShowHudOverlay {
        rect: rustpin_core::PhysicalRect,
        premul_bgra: Vec<u8>,
    },
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    HideHudOverlay,
    HideStitchBar,
    RefreshTheme,
    RefreshUpdateBadge,
    SyncUpdatePrefs {
        auto_check: bool,
        ignored_version: String,
    },
    SyncConfig(Box<AppConfig>),
    ShowNotice {
        text: String,
        is_error: bool,
    },
    HotkeyCaptured(rustpin_platform::HotkeyCaptureEvent),
    UpdateChecked(UpdateCheckResult),
    UpdateDownloadProgress(DownloadProgress),
    UpdateInstallDone(Result<(), String>),
    LocalOcrDetected(rustpin_ocr::DetectedLocalOcr),
    PpOcrProgress(String),
    PpOcrDone(Result<String, String>),
    AiTestDone(Result<String, String>),
    TransTestDone(Result<String, String>),
}

fn pending_saves() -> &'static Mutex<Vec<AppConfig>> {
    PENDING_SAVES.get_or_init(|| Mutex::new(Vec::new()))
}

fn pending_ui_cmds() -> &'static Mutex<Vec<UiCmd>> {
    PENDING_UI_CMDS.get_or_init(|| Mutex::new(Vec::new()))
}

fn send_ui_cmd(cmd: UiCmd) {
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        return;
    }
    if let Ok(mut queue) = pending_ui_cmds().lock() {
        queue.push(cmd);
    }
    let _ = slint::invoke_from_event_loop(drain_ui_cmds);
}

/// 由 Slint 线程提交配置变更，主线程收到 `ControllerMsg::SettingsApply` 后安全调用 `apply_config`。
fn request_save(cfg: AppConfig) {
    if let Ok(mut queue) = pending_saves().lock() {
        queue.push(cfg);
    }
    controller_bus::send(ControllerMsg::SettingsApply);
}

pub fn is_open() -> bool {
    IS_OPEN.load(Ordering::SeqCst)
}

/// 进程退出前读取设置中心当前坐标，以便在窗口未先关闭时也能持久化拖动后的位置。
pub fn current_window_pos_for_persist() -> Option<Option<rustpin_core::PhysicalPoint>> {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let ctx = borrow.as_ref()?;
        if !ctx.settings_visible {
            return None;
        }
        let w = ctx.win.as_ref()?.upgrade()?;
        let pos = read_settings_window_pos(&w)?;
        if should_skip_pos_save(pos, ctx.settings_unchanged_pos) {
            return None;
        }
        Some(Some(pos))
    })
}

pub fn update_is_busy() -> bool {
    UPDATE_BUSY.load(Ordering::SeqCst)
}

pub fn is_recording_hotkey() -> bool {
    RECORDING_HOTKEY.load(Ordering::SeqCst)
}

pub fn refresh_theme_if_open() {
    send_ui_cmd(UiCmd::RefreshTheme);
}

pub fn refresh_update_badge() {
    send_ui_cmd(UiCmd::RefreshUpdateBadge);
}

pub fn sync_external_update_prefs(auto_check_update: bool, ignored_version: &str) {
    send_ui_cmd(UiCmd::SyncUpdatePrefs {
        auto_check: auto_check_update,
        ignored_version: ignored_version.to_string(),
    });
}

pub fn sync_update_metadata(config: &AppConfig) {
    send_ui_cmd(UiCmd::SyncConfig(Box::new(config.clone())));
}

/// 主线程处理 `WM_SETTINGS_APPLY`：取出队列中的配置并回调 `AppController::apply_config`。
pub fn handle_apply_message() {
    let batch: Vec<AppConfig> = match pending_saves().lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => return,
    };
    if batch.is_empty() {
        return;
    }
    SAVE_CALLBACK.with(|slot| {
        if let Some(cb) = slot.borrow().as_ref() {
            for cfg in batch {
                let (_active, warn_msg) = cb(cfg);
                if let Some(msg) = warn_msg {
                    send_ui_cmd(UiCmd::ShowNotice {
                        text: msg,
                        is_error: true,
                    });
                }
            }
        }
    });
}

fn ensure_slint_thread() -> Result<(), PlatformError> {
    if SLINT_STARTED.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    thread::Builder::new()
        .name("rustpin-slint-ui".into())
        .spawn(move || {
            let result = run_slint_host();
            if let Err(err) = result {
                error!("Slint UI 线程运行异常: {err}");
            }
            SLINT_STARTED.store(false, Ordering::SeqCst);
            IS_OPEN.store(false, Ordering::SeqCst);
            BANNER_VISIBLE.store(false, Ordering::SeqCst);
            UPDATE_BUSY.store(false, Ordering::SeqCst);
            RECORDING_HOTKEY.store(false, Ordering::SeqCst);
        })
        .map_err(|err| {
            SLINT_STARTED.store(false, Ordering::SeqCst);
            PlatformError::Io(std::io::Error::other(format!(
                "启动 Slint UI 线程失败: {err}"
            )))
        })?;
    Ok(())
}

fn enqueue_ui_cmd(cmd: UiCmd) {
    if let Ok(mut queue) = pending_ui_cmds().lock() {
        queue.push(cmd);
    }
    let _ = slint::invoke_from_event_loop(drain_ui_cmds);
}

pub fn show_banner(req: BannerRequest) {
    BANNER_VISIBLE.store(true, Ordering::SeqCst);
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(UiCmd::ShowBanner(req));
        }
        if let Err(err) = ensure_slint_thread() {
            warn!("failed to start Slint banner thread: {err}");
            BANNER_VISIBLE.store(false, Ordering::SeqCst);
        }
        return;
    }
    enqueue_ui_cmd(UiCmd::ShowBanner(req));
}

pub fn refresh_banner_delay() {
    if SLINT_STARTED.load(Ordering::SeqCst) && BANNER_VISIBLE.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::RefreshBannerDelay);
    }
}

pub fn hide_banner() -> bool {
    let was_visible = BANNER_VISIBLE.swap(false, Ordering::SeqCst);
    if SLINT_STARTED.load(Ordering::SeqCst) {
        // 若已在主 Slint 线程，无论标志位是否刚被内部定时器清零都执行一次幂等同步隐藏，
        // 彻底避免延迟截图结束瞬间与 33ms 倒计时定时器的竞态。
        if can_run_inline_on_slint_thread() {
            hide_banner_on_slint_thread();
        } else if was_visible {
            enqueue_ui_cmd(UiCmd::HideBanner);
        }
    }
    was_visible
}

pub fn show_countdown(remaining: u32, center: rustpin_core::PhysicalPoint) {
    let cmd = UiCmd::ShowCountdown { remaining, center };
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        if let Err(err) = ensure_slint_thread() {
            warn!("failed to start Slint countdown thread: {err}");
        }
        return;
    }
    enqueue_ui_cmd(cmd);
}

pub fn hide_countdown() {
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::HideCountdown);
    }
}

pub fn show_toast_card(req: ToastRequest) {
    let cmd = UiCmd::ShowToast(req);
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        if let Err(err) = ensure_slint_thread() {
            warn!("failed to start Slint toast thread: {err}");
        }
        return;
    }
    enqueue_ui_cmd(cmd);
}

pub fn hide_toast_card() {
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::HideToast);
    }
}

pub fn history_is_open() -> bool {
    HISTORY_OPEN.load(Ordering::SeqCst)
}

pub fn refresh_history_if_open() {
    if HISTORY_OPEN.load(Ordering::SeqCst) && SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::RefreshHistory);
    }
}

pub fn refresh_history_theme_if_open() {
    if HISTORY_OPEN.load(Ordering::SeqCst) && SLINT_STARTED.load(Ordering::SeqCst) {
        refresh_theme_if_open();
    }
}

pub(crate) fn open_translate_window(req: TranslateOpenRequest) -> Result<(), PlatformError> {
    TRANSLATE_ACTIVE_COUNT.fetch_add(1, Ordering::Relaxed);
    let cmd = UiCmd::OpenTranslate(Box::new(req));
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        if let Err(err) = ensure_slint_thread() {
            TRANSLATE_ACTIVE_COUNT.fetch_sub(1, Ordering::Relaxed);
            return Err(err);
        }
        return Ok(());
    }
    enqueue_ui_cmd(cmd);
    Ok(())
}

pub fn refresh_translate_theme_if_open() {
    if TRANSLATE_ACTIVE_COUNT.load(Ordering::Relaxed) > 0 && SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::RefreshTranslateTheme);
    }
}

pub fn translate_active_count() -> usize {
    TRANSLATE_ACTIVE_COUNT.load(Ordering::Relaxed)
}

pub fn toggle_clipboard_popup() {
    if can_run_inline_on_slint_thread() {
        toggle_clipboard_popup_on_slint_thread();
        return;
    }
    let cmd = UiCmd::ToggleClipboardPopup;
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        if let Err(err) = ensure_slint_thread() {
            warn!("failed to start Slint clipboard popup thread: {err}");
        }
        return;
    }
    enqueue_ui_cmd(cmd);
}

pub fn refresh_clipboard_popup_if_open() {
    if can_run_inline_on_slint_thread() {
        refresh_clipboard_popup_if_open_on_slint_thread();
        return;
    }
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::RefreshClipboardPopup);
    }
}

pub fn open_quick_translate(config: rustpin_ocr::TranslationConfig, prefill_text: Option<String>) {
    if can_run_inline_on_slint_thread() {
        open_quick_translate_on_slint_thread(config, prefill_text);
        return;
    }
    let cmd = UiCmd::OpenQuickTranslate {
        config: Box::new(config),
        prefill_text,
    };
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        if let Err(err) = ensure_slint_thread() {
            warn!("failed to start Slint quick translate thread: {err}");
        }
        return;
    }
    enqueue_ui_cmd(cmd);
}

pub fn sync_quick_translate_config(config: &rustpin_ocr::TranslationConfig) {
    if can_run_inline_on_slint_thread() {
        sync_quick_translate_config_on_slint_thread(config.clone());
        return;
    }
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::SyncQuickTranslateConfig(Box::new(config.clone())));
    }
}

pub fn show_record_result(result: crate::record_result::RecordResult) {
    let cmd = UiCmd::ShowRecordResult(Box::new(result));
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        if let Err(err) = ensure_slint_thread() {
            warn!("failed to start Slint record result thread: {err}");
        }
        return;
    }
    enqueue_ui_cmd(cmd);
}

pub(crate) fn spawn_pin_window(
    id: u64,
    frame: rustpin_core::CapturedFrame,
    prefs: crate::pin::PinPrefs,
) -> Result<(), PlatformError> {
    let cmd = UiCmd::SpawnPin { id, frame, prefs };
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        return ensure_slint_thread();
    }
    enqueue_ui_cmd(cmd);
    Ok(())
}

pub(crate) fn replace_pin_frame(id: u64, frame: rustpin_core::CapturedFrame) {
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::ReplacePinFrame { id, frame });
    }
}

pub(crate) fn refresh_pin_styles(prefs: crate::pin::PinPrefs) {
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::RefreshPinStyles { prefs });
    }
}

pub(crate) fn set_all_pins_hidden(hidden: bool) {
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::SetAllPinsHidden(hidden));
    }
}

pub(crate) fn show_record_bar(snap: crate::record_ui::RecordBarSnapshot) {
    if SLINT_STARTED.load(Ordering::SeqCst) {
        // 已在主 Slint 线程时直接同步刷新，避免额外事件循环跳转导致的弹窗延迟。
        let on_slint_thread = SLINT_CTX.with(|slot| slot.borrow().is_some());
        if on_slint_thread {
            show_record_bar_on_slint_thread(snap);
            return;
        }
    }
    let cmd = UiCmd::ShowRecordBar(Box::new(snap));
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        if let Err(err) = ensure_slint_thread() {
            warn!("failed to start Slint record bar thread: {err}");
        }
        return;
    }
    enqueue_ui_cmd(cmd);
}

pub(crate) fn hide_record_bar() {
    if SLINT_STARTED.load(Ordering::SeqCst) {
        let on_slint_thread = SLINT_CTX.with(|slot| slot.borrow().is_some());
        if on_slint_thread {
            hide_record_bar_on_slint_thread();
        } else {
            enqueue_ui_cmd(UiCmd::HideRecordBar);
        }
    }
}

pub(crate) fn raise_record_bar_topmost() {
    if SLINT_STARTED.load(Ordering::SeqCst) {
        let on_slint_thread = SLINT_CTX.with(|slot| slot.borrow().is_some());
        if on_slint_thread {
            raise_record_bar_topmost_on_slint_thread();
        } else {
            enqueue_ui_cmd(UiCmd::RaiseRecordBarTopmost);
        }
    }
}

pub(crate) fn show_stitch_bar(snap: crate::stitch_ui::StitchBarSnapshot) {
    if can_run_inline_on_slint_thread() {
        show_stitch_bar_on_slint_thread(snap);
        return;
    }
    let cmd = UiCmd::ShowStitchBar(Box::new(snap));
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        if let Err(err) = ensure_slint_thread() {
            warn!("failed to start Slint stitch bar thread: {err}");
        }
        return;
    }
    enqueue_ui_cmd(cmd);
}

pub(crate) fn hide_stitch_bar() {
    if can_run_inline_on_slint_thread() {
        hide_stitch_bar_on_slint_thread();
        return;
    }
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::HideStitchBar);
    }
}

pub(crate) fn show_stitch_preview(snap: crate::stitch_ui::StitchPreviewSnapshot) {
    if can_run_inline_on_slint_thread() {
        show_stitch_preview_on_slint_thread(snap);
        return;
    }
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::ShowStitchPreview(Box::new(snap)));
    }
}

pub(crate) fn open_image_editor(frame: rustpin_core::CapturedFrame) -> Result<(), PlatformError> {
    let cmd = UiCmd::OpenImageEditor(Some(frame));
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        return ensure_slint_thread();
    }
    enqueue_ui_cmd(cmd);
    Ok(())
}

pub(crate) fn open_empty_image_editor() -> Result<(), PlatformError> {
    let cmd = UiCmd::OpenImageEditor(None);
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        return ensure_slint_thread();
    }
    enqueue_ui_cmd(cmd);
    Ok(())
}

/// 检查当前线程是否已承载主线程 Slint 上下文且当前未被借用（用于无跳转同步直调）。
fn can_run_inline_on_slint_thread() -> bool {
    SLINT_CTX.with(|slot| slot.try_borrow().is_ok_and(|b| b.is_some()))
}

pub(crate) fn open_overlay(
    shared: std::sync::Arc<std::sync::Mutex<crate::overlay::OverlayShared>>,
) -> Result<(), PlatformError> {
    if can_run_inline_on_slint_thread() {
        open_overlay_on_slint_thread(shared);
        return Ok(());
    }
    let cmd = UiCmd::OpenOverlay(shared);
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        return ensure_slint_thread();
    }
    enqueue_ui_cmd(cmd);
    Ok(())
}

pub(crate) fn wake_overlay(id: u64) {
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::WakeOverlay(id));
    }
}

pub(crate) fn close_overlay(id: u64) {
    if can_run_inline_on_slint_thread() {
        close_overlay_on_slint_thread(id);
        return;
    }
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::CloseOverlay(id));
    }
}

pub fn release_idle_overlay_buffers() {
    if can_run_inline_on_slint_thread() {
        release_idle_overlay_buffers_on_slint_thread();
        return;
    }
    if SLINT_STARTED.load(Ordering::SeqCst) {
        let _ = slint::invoke_from_event_loop(release_idle_overlay_buffers_on_slint_thread);
    }
}

pub(crate) fn show_hollow_frame(
    id: u64,
    rect: rustpin_core::PhysicalRect,
    color: rustpin_core::Rgba,
    initially_cloaked: bool,
) {
    if can_run_inline_on_slint_thread() {
        show_hollow_frame_on_slint_thread(id, rect, color, initially_cloaked);
        return;
    }
    let cmd = UiCmd::ShowHollowFrame {
        id,
        rect,
        color,
        initially_cloaked,
    };
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        let _ = ensure_slint_thread();
        return;
    }
    enqueue_ui_cmd(cmd);
}

pub(crate) fn is_record_bar_warm() -> bool {
    #[cfg(target_os = "windows")]
    {
        SLINT_CTX.with(|slot| {
            slot.try_borrow()
                .ok()
                .and_then(|b| b.as_ref().map(|c| c.record_bar_hwnd.is_some()))
                .unwrap_or(false)
        })
    }
    #[cfg(not(target_os = "windows"))]
    {
        true
    }
}

pub(crate) fn is_stitch_bar_warm() -> bool {
    #[cfg(target_os = "windows")]
    {
        SLINT_CTX.with(|slot| {
            slot.try_borrow()
                .ok()
                .and_then(|b| b.as_ref().map(|c| c.stitch_bar_hwnd.is_some()))
                .unwrap_or(false)
        })
    }
    #[cfg(not(target_os = "windows"))]
    {
        true
    }
}

pub(crate) fn set_hollow_frame_color(id: u64, color: rustpin_core::Rgba) {
    if can_run_inline_on_slint_thread() {
        set_hollow_frame_color_on_slint_thread(id, color);
        return;
    }
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::SetHollowFrameColor { id, color });
    }
}

pub(crate) fn hide_hollow_frame(id: u64) {
    if can_run_inline_on_slint_thread() {
        hide_hollow_frame_on_slint_thread(id);
        return;
    }
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::HideHollowFrame(id));
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn show_hud_overlay(rect: rustpin_core::PhysicalRect, premul_bgra: Vec<u8>) {
    let cmd = UiCmd::ShowHudOverlay { rect, premul_bgra };
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        let _ = ensure_slint_thread();
        return;
    }
    enqueue_ui_cmd(cmd);
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn hide_hud_overlay() {
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::HideHudOverlay);
    }
}

pub fn open_window(
    current: &AppConfig,
    _active_hotkeys: ActiveHotkeys,
    initial_tab: i32,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    open_window_with_history_category(current, _active_hotkeys, initial_tab, None, on_saved)
}

pub fn open_window_with_history_category(
    current: &AppConfig,
    _active_hotkeys: ActiveHotkeys,
    initial_tab: i32,
    history_category: Option<crate::history::HistoryCategory>,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    SAVE_CALLBACK.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(on_saved));
    });

    IS_OPEN.store(true, Ordering::SeqCst);
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::Open {
            cfg: Box::new(current.clone()),
            tab: initial_tab,
            history_category,
        });
        return Ok(());
    }

    if let Ok(mut queue) = pending_ui_cmds().lock() {
        queue.push(UiCmd::Open {
            cfg: Box::new(current.clone()),
            tab: initial_tab,
            history_category,
        });
    }
    if let Err(err) = ensure_slint_thread() {
        IS_OPEN.store(false, Ordering::SeqCst);
        return Err(err);
    }

    Ok(())
}

fn init_slint_ctx_on_current_thread() {
    SLINT_CTX.with(|slot| {
        if slot.borrow().is_some() {
            return;
        }
        // 确保 Slint/winit 后端与定时器队列立即就绪，同时预创建一扇隐藏蒙层窗口放入复用池
        //（Windows 为极轻量隐藏 GDI HWND，不触发任何 OpenGL 上下文初始化或启动闪屏）。
        let _ = slint::BackendSelector::new().select();
        let mut overlay_pool = Vec::new();
        if let Some(pooled) = PooledOverlayWindow::create_prewarmed() {
            overlay_pool.push(pooled);
        }
        *slot.borrow_mut() = Some(SlintUiCtx {
            win: None,
            settings_visible: false,
            settings_unchanged_pos: None,
            state: std::rc::Rc::new(RefCell::new(AppConfig::default())),
            reset_confirm: std::rc::Rc::new(RefCell::new(false)),
            hotkey_capture_guard: None,
            banner: None,
            banner_timer: slint::Timer::default(),
            banner_delay: None,
            banner_hwnd: None,
            banner_size_logical: (240.0, 48.0),
            countdown: None,
            countdown_hwnd: None,
            toast: None,
            toast_timer: slint::Timer::default(),
            toast_action: std::rc::Rc::new(RefCell::new(ToastAction::None)),
            toast_dismiss_ms: 4500,
            toast_hwnd: None,
            history_store: std::rc::Rc::new(RefCell::new(
                crate::history::HistoryStore::open_default(),
            )),
            history_category: std::rc::Rc::new(RefCell::new(crate::history::HistoryCategory::All)),
            history_time_range: std::rc::Rc::new(RefCell::new(
                crate::history::HistoryTimeRange::All,
            )),
            history_search: std::rc::Rc::new(RefCell::new(String::new())),
            history_filtered_ids: std::rc::Rc::new(RefCell::new(Vec::new())),
            history_selected: std::rc::Rc::new(RefCell::new(None)),
            history_thumb_cache: std::rc::Rc::new(RefCell::new(HashMap::new())),
            translate_wins: HashMap::new(),
            translate_loading_timer: slint::Timer::default(),
            clipboard_popup_win: None,
            clipboard_popup_state: std::rc::Rc::new(RefCell::new(ClipboardPopupState::default())),
            quick_translate_win: None,
            quick_translate_state: std::rc::Rc::new(RefCell::new(QuickTranslateState::default())),
            record_result_win: None,
            record_result_path: std::rc::Rc::new(RefCell::new(None)),
            pin_wins: HashMap::new(),
            pin_menu_win: None,
            pin_menu_target: std::rc::Rc::new(RefCell::new(None)),
            record_bar_win: None,
            record_bar_hwnd: None,
            record_bar_shown: false,
            record_popup_win: None,
            record_popup_hwnd: None,
            record_popup_shown: false,
            stitch_bar_win: None,
            stitch_bar_hwnd: None,
            stitch_bar_shown: false,
            stitch_preview_win: None,
            #[cfg(target_os = "windows")]
            win_stitch_preview: None,
            image_editor_wins: HashMap::new(),
            overlay_slot: None,
            overlay_pool,
            hollow_frames: HashMap::new(),
            hud_overlay: None,
            popup_owner_stitch: false,
        });
    });
}

/// 在进程主线程初始化 Slint 上下文与后端（满足 macOS AppKit 主线程要求并消除跨线程延迟）。
pub fn init_on_main_thread() -> Result<(), PlatformError> {
    init_slint_ctx_on_current_thread();
    SLINT_STARTED.store(true, Ordering::SeqCst);
    drain_ui_cmds();
    Ok(())
}

/// 在进程主线程运行 Slint 常驻事件循环，直至 `quit_event_loop()` 被调用。
pub fn run_event_loop() -> Result<(), PlatformError> {
    let result = slint::run_event_loop_until_quit()
        .map_err(|e| PlatformError::Native(format!("Slint 事件循环错误: {e}")));
    SLINT_CTX.with(|slot| {
        slot.borrow_mut().take();
    });
    SLINT_STARTED.store(false, Ordering::SeqCst);
    IS_OPEN.store(false, Ordering::SeqCst);
    HISTORY_OPEN.store(false, Ordering::SeqCst);
    BANNER_VISIBLE.store(false, Ordering::SeqCst);
    UPDATE_BUSY.store(false, Ordering::SeqCst);
    RECORDING_HOTKEY.store(false, Ordering::SeqCst);
    result
}

pub fn quit_event_loop() {
    let _ = slint::quit_event_loop();
}

fn run_slint_host() -> Result<(), String> {
    init_slint_ctx_on_current_thread();
    drain_ui_cmds();
    slint::run_event_loop_until_quit().map_err(|e| format!("Slint 事件循环错误: {e}"))?;
    Ok(())
}

/// 在常驻 Slint UI 线程内即时消费跨线程指令（由 `invoke_from_event_loop` 触发）。
fn drain_ui_cmds() {
    let batch: Vec<UiCmd> = match pending_ui_cmds().lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => return,
    };
    if batch.is_empty() {
        return;
    }
    for cmd in batch {
        match cmd {
            UiCmd::ShowBanner(req) => {
                if BANNER_VISIBLE.load(Ordering::SeqCst) {
                    apply_banner_request(req);
                }
                continue;
            }
            UiCmd::RefreshBannerDelay => {
                update_banner_delay_on_slint_thread();
                continue;
            }
            UiCmd::HideBanner => {
                hide_banner_on_slint_thread();
                continue;
            }
            UiCmd::ShowCountdown { remaining, center } => {
                show_countdown_on_slint_thread(remaining, center);
                continue;
            }
            UiCmd::HideCountdown => {
                hide_countdown_on_slint_thread();
                continue;
            }
            UiCmd::ShowToast(req) => {
                show_toast_on_slint_thread(req);
                continue;
            }
            UiCmd::HideToast => {
                hide_toast_on_slint_thread();
                continue;
            }
            UiCmd::RefreshHistory => {
                refresh_history_on_slint_thread();
                continue;
            }
            UiCmd::OpenTranslate(req) => {
                open_translate_on_slint_thread(*req);
                continue;
            }
            UiCmd::RefreshTranslateTheme => {
                refresh_translate_theme_on_slint_thread();
                continue;
            }
            UiCmd::TranslateOcrDone {
                id,
                provider,
                result,
            } => {
                handle_translate_ocr_done(id, provider, result);
                continue;
            }
            UiCmd::TranslateTextDone { id, result } => {
                handle_translate_text_done(id, result);
                continue;
            }
            UiCmd::ToggleClipboardPopup => {
                toggle_clipboard_popup_on_slint_thread();
                continue;
            }
            UiCmd::RefreshClipboardPopup => {
                refresh_clipboard_popup_if_open_on_slint_thread();
                continue;
            }
            UiCmd::OpenQuickTranslate {
                config,
                prefill_text,
            } => {
                open_quick_translate_on_slint_thread(*config, prefill_text);
                continue;
            }
            UiCmd::SyncQuickTranslateConfig(config) => {
                sync_quick_translate_config_on_slint_thread(*config);
                continue;
            }
            UiCmd::QuickTranslateDone { turn_id, result } => {
                handle_quick_translate_done(turn_id, result);
                continue;
            }
            UiCmd::ShowRecordResult(result) => {
                show_record_result_on_slint_thread(*result);
                continue;
            }
            UiCmd::SpawnPin { id, frame, prefs } => {
                spawn_pin_on_slint_thread(id, frame, prefs);
                continue;
            }
            UiCmd::ReplacePinFrame { id, frame } => {
                replace_pin_frame_on_slint_thread(id, frame);
                continue;
            }
            UiCmd::RefreshPinStyles { prefs } => {
                refresh_pin_styles_on_slint_thread(prefs);
                continue;
            }
            UiCmd::SetAllPinsHidden(hidden) => {
                set_all_pins_hidden_on_slint_thread(hidden);
                continue;
            }
            UiCmd::ShowRecordBar(snap) => {
                show_record_bar_on_slint_thread(*snap);
                continue;
            }
            UiCmd::RaiseRecordBarTopmost => {
                raise_record_bar_topmost_on_slint_thread();
                continue;
            }
            UiCmd::HideRecordBar => {
                hide_record_bar_on_slint_thread();
                continue;
            }
            UiCmd::ShowStitchBar(snap) => {
                show_stitch_bar_on_slint_thread(*snap);
                continue;
            }
            UiCmd::ShowStitchPreview(snap) => {
                show_stitch_preview_on_slint_thread(*snap);
                continue;
            }
            UiCmd::OpenImageEditor(frame) => {
                open_image_editor_on_slint_thread(frame);
                continue;
            }
            UiCmd::OpenOverlay(shared) => {
                open_overlay_on_slint_thread(shared);
                continue;
            }
            UiCmd::WakeOverlay(id) => {
                wake_overlay_on_slint_thread(id);
                continue;
            }
            UiCmd::CloseOverlay(id) => {
                close_overlay_on_slint_thread(id);
                continue;
            }
            UiCmd::ShowHollowFrame {
                id,
                rect,
                color,
                initially_cloaked,
            } => {
                show_hollow_frame_on_slint_thread(id, rect, color, initially_cloaked);
                continue;
            }
            UiCmd::SetHollowFrameColor { id, color } => {
                set_hollow_frame_color_on_slint_thread(id, color);
                continue;
            }
            UiCmd::HideHollowFrame(id) => {
                hide_hollow_frame_on_slint_thread(id);
                continue;
            }
            UiCmd::ShowHudOverlay { rect, premul_bgra } => {
                show_hud_overlay_on_slint_thread(rect, premul_bgra);
                continue;
            }
            UiCmd::HideHudOverlay => {
                hide_hud_overlay_on_slint_thread();
                continue;
            }
            UiCmd::HideStitchBar => {
                hide_stitch_bar_on_slint_thread();
                continue;
            }
            UiCmd::Open {
                cfg,
                tab,
                history_category,
            } => {
                let exists = SLINT_CTX.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .and_then(|ctx| ctx.win.as_ref()?.upgrade())
                        .is_some()
                });
                if !exists {
                    match ensure_settings_window(*cfg, tab) {
                        Ok(w) => {
                            if tab == 5 {
                                if let Some(cat) = history_category {
                                    select_history_category_for_win(&w, cat, true);
                                }
                            } else if tab == 3 {
                                w.set_trans_sub_tab_index(0);
                            }
                        }
                        Err(err) => {
                            error!("Slint 设置中心创建失败: {err}");
                            IS_OPEN.store(false, Ordering::SeqCst);
                        }
                    }
                    continue;
                }
                SLINT_CTX.with(|slot| {
                    let mut borrow = slot.borrow_mut();
                    let Some(ctx) = borrow.as_mut() else {
                        return;
                    };
                    let Some(w) = ctx.win.as_ref().and_then(|wk| wk.upgrade()) else {
                        return;
                    };
                    let was_visible = ctx.settings_visible;
                    *ctx.state.borrow_mut() = (*cfg).clone();
                    w.set_active_tab(tab);
                    if tab == super::TAB_TRANSLATE {
                        w.set_trans_sub_tab_index(0);
                    }
                    w.set_notice_text("".into());
                    w.set_reset_confirming(false);
                    RECORDING_HOTKEY.store(false, Ordering::SeqCst);
                    ctx.hotkey_capture_guard = None;
                    w.set_recording_target("".into());
                    w.set_history_clear_confirm_open(false);
                    w.set_history_filter_popover_open(false);
                    apply_config_to_ui(&w, &cfg);
                    if !was_visible {
                        let applied =
                            apply_settings_window_position(&w, cfg.settings_window_pos, true);
                        ctx.settings_unchanged_pos =
                            applied.and_then(|(pos, fallback)| fallback.then_some(pos));
                    }
                    let is_hist = tab == super::TAB_HISTORY;
                    HISTORY_OPEN.store(is_hist, Ordering::SeqCst);
                    if is_hist {
                        if let Some(cat) = history_category {
                            *ctx.history_category.borrow_mut() = cat;
                            *ctx.history_selected.borrow_mut() = None;
                        }
                    }
                    let _ = w.show();
                    apply_window_dark_titlebar(w.window(), config_prefers_dark(&cfg));
                    apply_window_app_icon(w.window(), &cfg.app_icon);
                    ctx.settings_visible = true;
                    IS_OPEN.store(true, Ordering::SeqCst);
                });
                if tab == super::TAB_HISTORY {
                    let win = SLINT_CTX.with(|slot| {
                        slot.borrow()
                            .as_ref()
                            .and_then(|ctx| ctx.win.as_ref()?.upgrade())
                    });
                    if let Some(w) = win {
                        sync_history_page_for_win(&w, true);
                    }
                }
                continue;
            }
            UiCmd::HotkeyCaptured(ev) => {
                let target_and_state = SLINT_CTX.with(|slot| {
                    let borrow = slot.borrow();
                    let ctx = borrow.as_ref()?;
                    let w = ctx.win.as_ref()?.upgrade()?;
                    Some((w, ctx.state.clone()))
                });
                if let Some((w, st)) = target_and_state {
                    apply_captured_hotkey_event(&w, &st, ev);
                }
                continue;
            }
            other => {
                dispatch_settings_cmd(other);
            }
        }
    }
}

fn dispatch_settings_cmd(cmd: UiCmd) {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        if let UiCmd::RefreshTheme = &cmd {
            let dark = theme::is_dark();
            if let Some(b) = ctx.banner.as_ref().and_then(|wk| wk.upgrade()) {
                b.set_dark_mode(dark);
                sync_palette(&b.global::<Palette>());
            }
            if let Some(rr) = ctx.record_result_win.as_ref().and_then(|wk| wk.upgrade()) {
                rr.set_dark_mode(dark);
                sync_palette(&rr.global::<Palette>());
                apply_window_dark_titlebar(rr.window(), dark);
            }
            if let Some(pm) = ctx.pin_menu_win.as_ref().and_then(|wk| wk.upgrade()) {
                pm.set_dark_mode(dark);
                sync_palette(&pm.global::<Palette>());
            }
            if let Some(rb) = ctx.record_bar_win.as_ref().and_then(|wk| wk.upgrade()) {
                rb.set_dark_mode(dark);
                sync_palette(&rb.global::<Palette>());
                sync_toolbar_spec(&rb.global::<ToolbarSpec>());
            }
            if let Some(rp) = ctx.record_popup_win.as_ref().and_then(|wk| wk.upgrade()) {
                rp.set_dark_mode(dark);
                sync_palette(&rp.global::<Palette>());
            }
            if let Some(sb) = ctx.stitch_bar_win.as_ref().and_then(|wk| wk.upgrade()) {
                sb.set_dark_mode(dark);
                sync_palette(&sb.global::<Palette>());
                sync_toolbar_spec(&sb.global::<ToolbarSpec>());
            }
            if let Some(t) = ctx.toast.as_ref().and_then(|wk| wk.upgrade()) {
                t.set_dark_mode(dark);
                sync_palette(&t.global::<Palette>());
            }
            drop(borrow);
            refresh_clipboard_popup_theme_on_slint_thread();
            refresh_quick_translate_theme_on_slint_thread();
            refresh_translate_theme_on_slint_thread();
        } else {
            drop(borrow);
        }
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        let Some(w) = ctx.win.as_ref().and_then(|wk| wk.upgrade()) else {
            return;
        };
        let st_timer = &ctx.state;
        match cmd {
            UiCmd::Open { .. }
            | UiCmd::ShowBanner(_)
            | UiCmd::RefreshBannerDelay
            | UiCmd::HideBanner
            | UiCmd::ShowCountdown { .. }
            | UiCmd::HideCountdown
            | UiCmd::ShowToast(_)
            | UiCmd::HideToast
            | UiCmd::RefreshHistory
            | UiCmd::OpenTranslate(_)
            | UiCmd::RefreshTranslateTheme
            | UiCmd::TranslateOcrDone { .. }
            | UiCmd::TranslateTextDone { .. }
            | UiCmd::ToggleClipboardPopup
            | UiCmd::RefreshClipboardPopup
            | UiCmd::OpenQuickTranslate { .. }
            | UiCmd::SyncQuickTranslateConfig(_)
            | UiCmd::QuickTranslateDone { .. }
            | UiCmd::ShowRecordResult(_)
            | UiCmd::SpawnPin { .. }
            | UiCmd::ReplacePinFrame { .. }
            | UiCmd::RefreshPinStyles { .. }
            | UiCmd::SetAllPinsHidden(_)
            | UiCmd::ShowRecordBar(_)
            | UiCmd::RaiseRecordBarTopmost
            | UiCmd::HideRecordBar
            | UiCmd::ShowStitchBar(_)
            | UiCmd::ShowStitchPreview(_)
            | UiCmd::OpenImageEditor(_)
            | UiCmd::OpenOverlay(_)
            | UiCmd::WakeOverlay(_)
            | UiCmd::CloseOverlay(_)
            | UiCmd::ShowHollowFrame { .. }
            | UiCmd::SetHollowFrameColor { .. }
            | UiCmd::HideHollowFrame(_)
            | UiCmd::ShowHudOverlay { .. }
            | UiCmd::HideHudOverlay
            | UiCmd::HideStitchBar
            | UiCmd::HotkeyCaptured(_) => {}
            UiCmd::RefreshTheme => {
                let dark = config_prefers_dark(&st_timer.borrow());
                w.set_dark_mode(dark);
                sync_palette(&w.global::<Palette>());
                sync_toolbar_spec(&w.global::<ToolbarSpec>());
                apply_window_dark_titlebar(w.window(), dark);
            }
            UiCmd::RefreshUpdateBadge => {
                let show =
                    st_timer.borrow().auto_check_update && cached_available_update().is_some();
                w.set_has_update_badge(show);
            }
            UiCmd::SyncUpdatePrefs {
                auto_check,
                ignored_version,
            } => {
                let mut cfg = st_timer.borrow_mut();
                cfg.auto_check_update = auto_check;
                cfg.ignored_update_version = ignored_version;
                w.set_has_update_badge(auto_check && cached_available_update().is_some());
            }
            UiCmd::SyncConfig(cfg) => {
                *st_timer.borrow_mut() = (*cfg).clone();
                apply_config_to_ui(&w, &cfg);
            }
            UiCmd::ShowNotice { text, is_error } => {
                w.set_notice_text(text.into());
                w.set_notice_is_error(is_error);
            }
            UiCmd::UpdateChecked(res) => {
                UPDATE_BUSY.store(false, Ordering::SeqCst);
                w.set_update_busy(false);
                w.set_update_downloading(false);
                w.set_update_button_label("检查更新".into());
                w.set_update_ready_to_install(false);
                match res {
                    UpdateCheckResult::UpdateAvailable { latest, source, .. } => {
                        let src = match source {
                            UpdateSource::Cnb => "CNB",
                            UpdateSource::GitHub => "GitHub",
                        };
                        w.set_update_status_text(format!("发现新版本 {latest}（{src}）").into());
                        w.set_update_status_color(Color::from_rgb_u8(0x25, 0x89, 0xFF));
                        w.set_update_ready_to_install(true);
                        w.set_update_button_label(format!("立即更新 {latest}").into());
                        w.set_has_update_badge(true);
                        info!("发现新版本: {latest}");
                    }
                    UpdateCheckResult::UpToDate { current, .. } => {
                        w.set_update_status_text(format!("已是最新版本 {current}").into());
                        w.set_update_status_color(Color::from_rgb_u8(0x22, 0xC5, 0x5E));
                        w.set_has_update_badge(false);
                    }
                    UpdateCheckResult::NoReleasePublished { .. } => {
                        w.set_update_status_text("暂未发布新版本".into());
                        w.set_update_status_color(Color::from_rgb_u8(0x87, 0x92, 0xA3));
                    }
                    UpdateCheckResult::NotModified => {
                        w.set_update_status_text("当前已是最新（缓存未变化）".into());
                        w.set_update_status_color(Color::from_rgb_u8(0x22, 0xC5, 0x5E));
                    }
                    UpdateCheckResult::Failed(err) => {
                        w.set_update_status_text(err.into());
                        w.set_update_status_color(Color::from_rgb_u8(0xF5, 0x9E, 0x0B));
                    }
                }
                controller_bus::send(ControllerMsg::UpdateStateChanged);
            }
            UiCmd::UpdateDownloadProgress(p) => {
                if let Some(total) = p.total {
                    if total > 0 {
                        let ratio = (p.received as f32 / total as f32).clamp(0.0, 1.0);
                        w.set_update_progress(ratio);
                        w.set_update_progress_text(
                            format!(
                                "{}% ({}/{})",
                                (ratio * 100.0).round() as u32,
                                format_bytes_mb(p.received),
                                format_bytes_mb(total)
                            )
                            .into(),
                        );
                    }
                } else {
                    w.set_update_progress(0.0);
                    w.set_update_progress_text(format_bytes_mb(p.received).into());
                }
            }
            UiCmd::UpdateInstallDone(res) => {
                UPDATE_BUSY.store(false, Ordering::SeqCst);
                w.set_update_busy(false);
                match res {
                    Ok(()) => {
                        w.set_update_progress(1.0);
                        w.set_update_progress_text("校验完成，正在重启…".into());
                        w.set_update_status_text("更新已就绪，即将自动重启".into());
                        w.set_update_status_color(Color::from_rgb_u8(0x22, 0xC5, 0x5E));
                        std::process::exit(0);
                    }
                    Err(err) => {
                        w.set_update_downloading(false);
                        w.set_update_button_label("重试更新".into());
                        w.set_update_status_text(err.into());
                        w.set_update_status_color(Color::from_rgb_u8(0xEF, 0x44, 0x44));
                    }
                }
            }
            UiCmd::LocalOcrDetected(detected) => {
                DETECT_OCR_BUSY.store(false, Ordering::SeqCst);
                w.set_local_ocr_detecting(false);
                let mut found_any = false;
                let mut cfg = st_timer.borrow_mut();
                if let Some(p) = detected.ocr_exe_path {
                    cfg.local_ocr_exe = p.to_string_lossy().into_owned();
                    found_any = true;
                }
                if let Some(p) = detected.runtime_dir {
                    cfg.local_ocr_dir = p.to_string_lossy().into_owned();
                    found_any = true;
                }
                if found_any {
                    let cloned = cfg.clone();
                    drop(cfg);
                    request_save(cloned.clone());
                    apply_config_to_ui(&w, &cloned);
                    w.set_notice_text("已自动填充检测路径".into());
                    w.set_notice_is_error(false);
                } else {
                    w.set_notice_text("未检测到本地 OCR 组件，请手动选择".into());
                    w.set_notice_is_error(true);
                }
            }
            UiCmd::PpOcrProgress(text) => {
                w.set_pp_ocr_status(text.into());
            }
            UiCmd::PpOcrDone(res) => {
                PP_OCR_DOWNLOADING.store(false, Ordering::SeqCst);
                w.set_pp_ocr_downloading(false);
                match res {
                    Ok(path) => {
                        w.set_pp_ocr_ready(true);
                        w.set_pp_ocr_status(format!("模型已安装：{path}").into());
                        w.set_notice_text("离线 OCR 模型下载完成".into());
                        w.set_notice_is_error(false);
                    }
                    Err(err) => {
                        w.set_pp_ocr_ready(false);
                        w.set_pp_ocr_status(format!("模型下载失败：{err}").into());
                        w.set_notice_text("离线 OCR 模型下载失败".into());
                        w.set_notice_is_error(true);
                    }
                }
            }
            UiCmd::AiTestDone(res) => {
                w.set_ai_test_busy(false);
                match res {
                    Ok(msg) => {
                        w.set_ai_test_status(msg.into());
                        w.set_notice_text("AI 连接测试成功".into());
                        w.set_notice_is_error(false);
                    }
                    Err(msg) => {
                        w.set_ai_test_status(msg.into());
                        w.set_notice_text("AI 连接测试失败".into());
                        w.set_notice_is_error(true);
                    }
                }
            }
            UiCmd::TransTestDone(res) => {
                w.set_trans_test_busy(false);
                match res {
                    Ok(msg) => {
                        w.set_trans_test_ok(true);
                        w.set_trans_test_status(msg.into());
                        w.set_notice_text("翻译连接测试成功".into());
                        w.set_notice_is_error(false);
                    }
                    Err(msg) => {
                        w.set_trans_test_ok(false);
                        w.set_trans_test_status(msg.into());
                        w.set_notice_text("翻译连接测试失败".into());
                        w.set_notice_is_error(true);
                    }
                }
            }
        }
    });
}
