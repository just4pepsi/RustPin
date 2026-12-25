//! Slint 设置中心窗口桥接模块。
//!
//! 职责：
//! - 整个进程生命周期内仅启动 **一个** 常驻 Slint 线程（满足 `i-slint-backend-winit` 只能在同一线程初始化的限制）；
//! - 关闭窗口时仅 `HideWindow` 隐藏并回收瞬态内存，再次打开时通过 `invoke_from_event_loop` 零延迟唤醒；
//! - 将 [`AppConfig`] 同步至 `SettingsWindow` 属性，并将变更通过 `controller_bus` 回传主线程执行 `apply_config`。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;

use rustpin_ocr::{
    detect_local_ocr_paths, model_download_urls, model_file_names, test_translation, AiApiProtocol,
    AiVisionOcrConfig, AiVisionOcrEngine,
};
use rustpin_platform::{
    parse_hotkey, pick_file_dialog, pick_folder_dialog, save_file_dialog, write_text_to_clipboard,
    PlatformError, WindowHandle,
};
use slint::{Color, ComponentHandle};
use tracing::{error, info, warn};
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::HWND;

use crate::config::{apply_auto_start, AppConfig, DataDirSwitchOutcome};
use crate::controller_bus::{self, ControllerMsg};
use crate::theme;
use crate::updater::{
    cached_available_update, check_latest_release, download_and_install,
    sync_cached_from_check_result, AvailableUpdate, DownloadProgress, UpdateCheckResult,
    UpdateSource, UpdateSourcePref, CURRENT_VERSION,
};

use super::{ActiveHotkeys, BannerRequest, ToastAction, ToastRequest, TranslateOpenRequest};

slint::include_modules!();

#[path = "bars_host.rs"]
mod bars_host;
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
#[path = "translate_host.rs"]
mod translate_host;

use bars_host::{
    hide_record_bar_on_slint_thread, hide_stitch_bar_on_slint_thread,
    show_record_bar_on_slint_thread, show_stitch_bar_on_slint_thread,
    show_stitch_preview_on_slint_thread,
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
use translate_host::{
    bgra_to_slint_image, handle_translate_ocr_done, handle_translate_text_done,
    open_translate_on_slint_thread, refresh_translate_theme_on_slint_thread,
};

const REPO_URL: &str = "https://github.com/just4pepsi/RustPin";
const ISSUES_URL: &str = "https://github.com/just4pepsi/RustPin/issues";
const RELEASES_URL: &str = "https://github.com/just4pepsi/RustPin/releases";
const FEEDBACK_URL: &str = "https://docs.qq.com/doc/DSmdNaGpNaGxtaHJR";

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
    state: std::rc::Rc<RefCell<AppConfig>>,
    reset_confirm: std::rc::Rc<RefCell<bool>>,
    banner: Option<slint::Weak<TopBanner>>,
    banner_timer: slint::Timer,
    banner_delay: Option<(std::time::Instant, std::time::Duration)>,
    banner_hwnd: Option<isize>,
    countdown: Option<slint::Weak<CountdownOverlay>>,
    countdown_hwnd: Option<isize>,
    toast: Option<slint::Weak<ToastCard>>,
    toast_timer: slint::Timer,
    toast_action: std::rc::Rc<RefCell<ToastAction>>,
    toast_dismiss_ms: u32,
    toast_hwnd: Option<isize>,
    history_win: Option<slint::Weak<HistoryWindow>>,
    history_store: std::rc::Rc<RefCell<crate::history::HistoryStore>>,
    history_selected: std::rc::Rc<RefCell<Option<usize>>>,
    translate_wins: HashMap<u64, TranslateSlot>,
    translate_loading_timer: slint::Timer,
    record_result_win: Option<slint::Weak<RecordResultWindow>>,
    record_result_path: std::rc::Rc<RefCell<Option<PathBuf>>>,
    pin_wins: HashMap<u64, PinSlot>,
    pin_menu_win: Option<slint::Weak<PinMenuWindow>>,
    pin_menu_target: std::rc::Rc<RefCell<Option<u64>>>,
    record_bar_win: Option<slint::Weak<RecordBarWindow>>,
    record_popup_win: Option<slint::Weak<RecordPopupWindow>>,
    stitch_bar_win: Option<slint::Weak<StitchBarWindow>>,
    stitch_preview_win: Option<slint::Weak<StitchPreviewWindow>>,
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
    OpenHistory,
    RefreshHistory,
    RefreshHistoryTheme,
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
        elevated_card: bool,
    },
    SetAllPinsHidden(bool),
    ShowRecordBar(Box<crate::record_ui::RecordBarSnapshot>),
    HideRecordBar,
    ShowStitchBar(Box<crate::stitch_ui::StitchBarSnapshot>),
    ShowStitchPreview(Box<crate::stitch_ui::StitchPreviewSnapshot>),
    OpenImageEditor(rustpin_core::CapturedFrame),
    OpenOverlay(std::sync::Arc<std::sync::Mutex<crate::overlay::OverlayShared>>),
    WakeOverlay(u64),
    CloseOverlay(u64),
    ShowHollowFrame {
        id: u64,
        rect: rustpin_core::PhysicalRect,
        color: rustpin_core::Rgba,
    },
    SetHollowFrameColor {
        id: u64,
        color: rustpin_core::Rgba,
    },
    HideHollowFrame(u64),
    ShowHudOverlay {
        rect: rustpin_core::PhysicalRect,
        premul_bgra: Vec<u8>,
    },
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

pub fn open_history_window() -> Result<(), PlatformError> {
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(UiCmd::OpenHistory);
        }
        ensure_slint_thread()?;
        return Ok(());
    }
    enqueue_ui_cmd(UiCmd::OpenHistory);
    Ok(())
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
        enqueue_ui_cmd(UiCmd::RefreshHistoryTheme);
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

pub(crate) fn refresh_pin_styles(elevated_card: bool) {
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::RefreshPinStyles { elevated_card });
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
    let cmd = UiCmd::OpenImageEditor(frame);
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
) {
    if can_run_inline_on_slint_thread() {
        show_hollow_frame_on_slint_thread(id, rect, color);
        return;
    }
    let cmd = UiCmd::ShowHollowFrame { id, rect, color };
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        let _ = ensure_slint_thread();
        return;
    }
    enqueue_ui_cmd(cmd);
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
    SAVE_CALLBACK.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(on_saved));
    });

    IS_OPEN.store(true, Ordering::SeqCst);
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::Open {
            cfg: Box::new(current.clone()),
            tab: initial_tab,
        });
        return Ok(());
    }

    if let Ok(mut queue) = pending_ui_cmds().lock() {
        queue.push(UiCmd::Open {
            cfg: Box::new(current.clone()),
            tab: initial_tab,
        });
    }
    if let Err(err) = ensure_slint_thread() {
        IS_OPEN.store(false, Ordering::SeqCst);
        return Err(err);
    }

    Ok(())
}

fn config_prefers_dark(cfg: &AppConfig) -> bool {
    match cfg.theme_mode.as_str() {
        "dark" => true,
        "light" => false,
        _ => theme::system_prefers_dark(),
    }
}

#[cfg(any(target_os = "windows", test))]
fn format_windows_env_info(major: u32, build: u32, arch: &str, version: &str) -> (String, String) {
    let (badge, full_os) = if major > 10 || (major == 10 && build >= 22000) {
        ("Windows11".to_string(), "Windows 11".to_string())
    } else if major == 10 {
        ("Windows10".to_string(), "Windows 10".to_string())
    } else {
        (format!("Windows{major}"), format!("Windows {major}"))
    };
    let copy_text = format!("RustPin v{version}\n系统: {full_os} (Build {build})\n架构: {arch}");
    (badge, copy_text)
}

fn os_env_badge_and_copy_text() -> (String, String) {
    let arch = std::env::consts::ARCH;
    #[cfg(target_os = "windows")]
    {
        if let Some((major, build)) = crate::floating_ui::query_windows_version() {
            return format_windows_env_info(major, build, arch, CURRENT_VERSION);
        }
        (
            "Windows".to_string(),
            format!("RustPin v{CURRENT_VERSION}\n系统: Windows\n架构: {arch}"),
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let os_name = match std::env::consts::OS {
            "macos" => "macOS",
            "linux" => "Linux",
            other => other,
        };
        (
            os_name.to_string(),
            format!("RustPin v{CURRENT_VERSION}\n系统: {os_name}\n架构: {arch}"),
        )
    }
}

fn pp_ocr_status_summary(size: &str) -> (String, bool) {
    let dir = AppConfig::pp_ocr_models_dir(size);
    let ready = model_file_names()
        .iter()
        .all(|name| dir.join(name).is_file());
    if ready {
        ("模型已就绪".into(), true)
    } else {
        ("未下载；需包含 det.onnx、rec.onnx 和字典文件".into(), false)
    }
}

fn ocr_engine_to_index(key: &str) -> i32 {
    match key {
        "windows" => 1,
        "pp_ocr" | "ppocr" => 2,
        "ai" => 3,
        _ => 0,
    }
}

fn translation_provider_to_index(key: &str) -> i32 {
    match key {
        "deepl" => 1,
        "baidu" => 2,
        "tencent" => 3,
        "youdao" => 4,
        "volcano" => 5,
        "microsoft" => 6,
        _ => 0,
    }
}

fn translation_target_lang_to_index(key: &str) -> i32 {
    match key {
        "zh-CN" | "zh" => 1,
        "en" => 2,
        "ja" => 3,
        "ko" => 4,
        _ => 0,
    }
}

fn sync_translation_provider_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
    let (endpoint, model, api_key, app_id, region) = match cfg.translation_provider.as_str() {
        "deepl" => (
            cfg.translation_deepl_endpoint.as_str(),
            "",
            cfg.translation_deepl_api_key.as_str(),
            "",
            "",
        ),
        "baidu" => (
            "",
            "",
            cfg.translation_baidu_secret_key.as_str(),
            cfg.translation_baidu_app_id.as_str(),
            "",
        ),
        "tencent" => (
            "",
            "",
            cfg.translation_tencent_secret_key.as_str(),
            cfg.translation_tencent_secret_id.as_str(),
            cfg.translation_tencent_region.as_str(),
        ),
        "youdao" => (
            "",
            "",
            cfg.translation_youdao_secret_key.as_str(),
            cfg.translation_youdao_app_id.as_str(),
            "",
        ),
        "volcano" => (
            "",
            "",
            cfg.translation_volcano_secret_key.as_str(),
            cfg.translation_volcano_access_key.as_str(),
            "",
        ),
        "microsoft" => (
            "",
            "",
            cfg.translation_microsoft_key.as_str(),
            "",
            cfg.translation_microsoft_region.as_str(),
        ),
        _ => (
            cfg.translation_ai_endpoint.as_str(),
            cfg.translation_ai_model.as_str(),
            cfg.translation_ai_api_key.as_str(),
            "",
            "",
        ),
    };
    win.set_trans_endpoint(endpoint.into());
    win.set_trans_model(model.into());
    win.set_trans_api_key(api_key.into());
    win.set_trans_app_id(app_id.into());
    win.set_trans_region(region.into());
}

fn apply_config_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
    let dark = config_prefers_dark(cfg);
    win.set_dark_mode(dark);
    win.set_app_version(format!("v{CURRENT_VERSION}").into());
    let (env_badge, _) = os_env_badge_and_copy_text();
    win.set_env_badge_text(env_badge.into());
    win.set_has_update_badge(cfg.auto_check_update && cached_available_update().is_some());

    // 系统
    let theme_idx = match cfg.theme_mode.as_str() {
        "light" => 1,
        "dark" => 2,
        _ => 0,
    };
    win.set_theme_mode_index(theme_idx);
    win.set_auto_start(cfg.auto_start);
    win.set_notify_on_startup(cfg.notify_on_startup);
    win.set_show_shortcut_guide(cfg.show_shortcut_guide);
    win.set_data_dir_display(AppConfig::app_data_dir().to_string_lossy().as_ref().into());

    // 保存
    win.set_auto_save(cfg.auto_save);
    win.set_save_dir(cfg.save_dir.clone().into());
    win.set_file_prefix(cfg.file_prefix.clone().into());
    win.set_save_name_format_index(if cfg.save_name_format == "timestamp" {
        1
    } else {
        0
    });

    // OCR
    win.set_is_windows(cfg!(target_os = "windows"));
    win.set_ocr_engine_index(ocr_engine_to_index(&cfg.ocr_engine));
    win.set_ocr_fallback_windows(cfg.ocr_fallback_windows);
    win.set_local_ocr_exe(cfg.local_ocr_exe.clone().into());
    win.set_local_ocr_dir(cfg.local_ocr_dir.clone().into());
    let pp_size_idx = if cfg.pp_ocr_model_size == "small" {
        1
    } else {
        0
    };
    win.set_pp_ocr_model_size_index(pp_size_idx);
    win.set_pp_ocr_models_dir(
        AppConfig::pp_ocr_models_dir(&cfg.pp_ocr_model_size)
            .to_string_lossy()
            .into_owned()
            .into(),
    );
    if !PP_OCR_DOWNLOADING.load(Ordering::SeqCst) {
        let (status, ready) = pp_ocr_status_summary(&cfg.pp_ocr_model_size);
        win.set_pp_ocr_status(status.into());
        win.set_pp_ocr_ready(ready);
    }
    win.set_pp_ocr_downloading(PP_OCR_DOWNLOADING.load(Ordering::SeqCst));
    let proto_idx = match cfg.ai_ocr_protocol.as_str() {
        "ollama" => 1,
        "anthropic" => 2,
        _ => 0,
    };
    win.set_ai_protocol_index(proto_idx);
    win.set_ai_endpoint(cfg.ai_ocr_endpoint.clone().into());
    win.set_ai_model(cfg.ai_ocr_model.clone().into());
    win.set_ai_api_key(cfg.ai_ocr_api_key.clone().into());

    // 翻译
    win.set_trans_provider_index(translation_provider_to_index(&cfg.translation_provider));
    win.set_trans_target_lang_index(translation_target_lang_to_index(
        &cfg.translation_target_lang,
    ));
    sync_translation_provider_to_ui(win, cfg);

    // 快捷键
    win.set_hotkey_capture(cfg.hotkey_capture.clone().into());
    win.set_hotkey_quick_copy(cfg.hotkey_quick_copy.clone().into());
    win.set_hotkey_delayed(cfg.hotkey_delayed_capture.clone().into());
    win.set_hotkey_pin(cfg.hotkey_pin.clone().into());
    win.set_hotkey_toggle_pins(cfg.hotkey_toggle_pins.clone().into());

    // 关于 / 更新
    let interval_idx = match cfg.update_check_interval.as_str() {
        "weekly" => 1,
        "manual" => 2,
        _ => 0,
    };
    win.set_update_interval_index(interval_idx);
    win.set_update_source_index(if cfg.update_source == "github" { 1 } else { 0 });
    if let Some(info) = cached_available_update() {
        win.set_update_status_text(format!("发现新版本 {}", info.latest).into());
        win.set_update_status_color(Color::from_rgb_u8(0x25, 0x89, 0xFF));
        win.set_update_ready_to_install(true);
        win.set_update_button_label(format!("立即更新 {}", info.latest).into());
    } else {
        win.set_update_ready_to_install(false);
        win.set_update_button_label("检查更新".into());
    }
}

/// 将 Slint `key-pressed` 传入的 `event.text` 与修饰键转换为标准快捷键字符串。
fn slint_key_to_hotkey_spec(key_text: &str, ctrl: bool, alt: bool, shift: bool) -> Option<String> {
    let mut chars = key_text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let key_name = match ch {
        // Slint 内部 Private Use Area 功能键与方向键映射
        '\u{F704}'..='\u{F71B}' => {
            let n = (ch as u32) - 0xF704 + 1;
            format!("F{n}")
        }
        '\u{F700}' => "Up".to_string(),
        '\u{F701}' => "Down".to_string(),
        '\u{F702}' => "Left".to_string(),
        '\u{F703}' => "Right".to_string(),
        '\u{F727}' => "Insert".to_string(),
        '\u{007F}' | '\u{F728}' => "Delete".to_string(),
        '\u{F729}' => "Home".to_string(),
        '\u{F72B}' => "End".to_string(),
        '\u{F72C}' => "PageUp".to_string(),
        '\u{F72D}' => "PageDown".to_string(),
        '\t' => "Tab".to_string(),
        ' ' => "Space".to_string(),
        c if c.is_ascii_alphanumeric() => c.to_ascii_uppercase().to_string(),
        '`' | '~' => "~".to_string(),
        ',' | '.' | '-' | '=' | '[' | ']' | ';' | '\'' | '/' | '\\' => ch.to_string(),
        _ => return None,
    };
    let mut parts = Vec::with_capacity(4);
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    parts.push(&key_name);
    let candidate = parts.join("+");
    parse_hotkey(&candidate).map(|p| p.label)
}

fn format_bytes_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

#[cfg(target_os = "windows")]
fn open_url(url: &str) {
    use std::os::windows::process::CommandExt;
    let _ = Command::new("cmd")
        .args(["/C", "start", "", url])
        .creation_flags(0x0800_0000)
        .spawn();
}

#[cfg(target_os = "macos")]
fn open_url(url: &str) {
    let _ = Command::new("open").arg(url).spawn();
}

#[cfg(target_os = "linux")]
fn open_url(url: &str) {
    let _ = Command::new("xdg-open").arg(url).spawn();
}

#[cfg(target_os = "windows")]
fn open_folder(path: &PathBuf) {
    use std::os::windows::process::CommandExt;
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("explorer")
        .arg(path)
        .creation_flags(0x0800_0000)
        .spawn();
}

#[cfg(target_os = "macos")]
fn open_folder(path: &PathBuf) {
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("open").arg(path).spawn();
}

#[cfg(target_os = "linux")]
fn open_folder(path: &PathBuf) {
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("xdg-open").arg(path).spawn();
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
            state: std::rc::Rc::new(RefCell::new(AppConfig::default())),
            reset_confirm: std::rc::Rc::new(RefCell::new(false)),
            banner: None,
            banner_timer: slint::Timer::default(),
            banner_delay: None,
            banner_hwnd: None,
            countdown: None,
            countdown_hwnd: None,
            toast: None,
            toast_timer: slint::Timer::default(),
            toast_action: std::rc::Rc::new(RefCell::new(ToastAction::None)),
            toast_dismiss_ms: 4500,
            toast_hwnd: None,
            history_win: None,
            history_store: std::rc::Rc::new(RefCell::new(
                crate::history::HistoryStore::open_default(),
            )),
            history_selected: std::rc::Rc::new(RefCell::new(None)),
            translate_wins: HashMap::new(),
            translate_loading_timer: slint::Timer::default(),
            record_result_win: None,
            record_result_path: std::rc::Rc::new(RefCell::new(None)),
            pin_wins: HashMap::new(),
            pin_menu_win: None,
            pin_menu_target: std::rc::Rc::new(RefCell::new(None)),
            record_bar_win: None,
            record_popup_win: None,
            stitch_bar_win: None,
            stitch_preview_win: None,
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

fn ensure_settings_window(
    initial_cfg: AppConfig,
    initial_tab: i32,
) -> Result<SettingsWindow, String> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.win.as_ref()?.upgrade())
    });
    if let Some(w) = existing {
        return Ok(w);
    }

    let win = SettingsWindow::new().map_err(|e| format!("创建 SettingsWindow 失败: {e}"))?;
    win.set_active_tab(initial_tab);
    apply_config_to_ui(&win, &initial_cfg);

    let (state, reset_confirm) = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut().expect("SLINT_CTX initialized");
        *ctx.state.borrow_mut() = initial_cfg;
        ctx.win = Some(win.as_weak());
        (ctx.state.clone(), ctx.reset_confirm.clone())
    });

    // 点击关闭按钮仅隐藏窗口，保持唯一 Slint 线程存活，避免二次打开触发跨线程初始化错误。
    {
        let reset_flag = reset_confirm.clone();
        win.window().on_close_requested(move || {
            IS_OPEN.store(false, Ordering::SeqCst);
            RECORDING_HOTKEY.store(false, Ordering::SeqCst);
            *reset_flag.borrow_mut() = false;
            crate::memory::reclaim_after_transient_close();
            slint::CloseRequestResponse::HideWindow
        });
    }

    // bool 配置变更
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_config_bool_changed(move |key, val| {
            let mut cfg = st.borrow_mut();
            match key.as_str() {
                "auto_start" => {
                    cfg.auto_start = val;
                    if let Err(err) = apply_auto_start(val) {
                        warn!("apply_auto_start failed: {err}");
                    }
                }
                "notify_on_startup" => cfg.notify_on_startup = val,
                "show_shortcut_guide" => cfg.show_shortcut_guide = val,
                "auto_save" => cfg.auto_save = val,
                "ocr_fallback_windows" => cfg.ocr_fallback_windows = val,
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned);
            if let Some(w) = win_weak.upgrade() {
                w.set_notice_text("已保存".into());
                w.set_notice_is_error(false);
            }
        });
    }

    // 下拉/索引配置变更
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_config_index_changed(move |key, idx| {
            let mut cfg = st.borrow_mut();
            match key.as_str() {
                "theme_mode" => {
                    cfg.theme_mode = match idx {
                        1 => "light",
                        2 => "dark",
                        _ => "system",
                    }
                    .into();
                    if let Some(w) = win_weak.upgrade() {
                        w.set_dark_mode(config_prefers_dark(&cfg));
                    }
                }
                "save_name_format" => {
                    cfg.save_name_format = if idx == 1 { "timestamp" } else { "datetime" }.into();
                }
                "ocr_engine" => {
                    cfg.ocr_engine = match idx {
                        1 => "windows",
                        2 => "pp_ocr",
                        3 => "ai",
                        _ => "local",
                    }
                    .into();
                }
                "pp_ocr_model_size" => {
                    cfg.pp_ocr_model_size = if idx == 1 { "small" } else { "tiny" }.into();
                    if let Some(w) = win_weak.upgrade() {
                        w.set_pp_ocr_models_dir(
                            AppConfig::pp_ocr_models_dir(&cfg.pp_ocr_model_size)
                                .to_string_lossy()
                                .into_owned()
                                .into(),
                        );
                        if !PP_OCR_DOWNLOADING.load(Ordering::SeqCst) {
                            let (status, ready) = pp_ocr_status_summary(&cfg.pp_ocr_model_size);
                            w.set_pp_ocr_status(status.into());
                            w.set_pp_ocr_ready(ready);
                        }
                    }
                }
                "ai_protocol" => {
                    cfg.ai_ocr_protocol = match idx {
                        1 => "ollama",
                        2 => "anthropic",
                        _ => "openai",
                    }
                    .into();
                }
                "translation_provider" => {
                    cfg.translation_provider = match idx {
                        1 => "deepl",
                        2 => "baidu",
                        3 => "tencent",
                        4 => "youdao",
                        5 => "volcano",
                        6 => "microsoft",
                        _ => "ai",
                    }
                    .into();
                    if let Some(w) = win_weak.upgrade() {
                        w.set_trans_test_status("".into());
                        w.set_trans_test_ok(false);
                        sync_translation_provider_to_ui(&w, &cfg);
                    }
                }
                "translation_target_lang" => {
                    cfg.translation_target_lang = match idx {
                        1 => "zh-CN",
                        2 => "en",
                        3 => "ja",
                        4 => "ko",
                        _ => "auto",
                    }
                    .into();
                }
                "update_interval" => {
                    cfg.update_check_interval = match idx {
                        1 => "weekly",
                        2 => "manual",
                        _ => "daily",
                    }
                    .into();
                    cfg.auto_check_update = idx != 2;
                }
                "update_source" => {
                    cfg.update_source = if idx == 1 { "github" } else { "cnb" }.into();
                }
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned);
        });
    }

    // 文本配置变更
    {
        let st = state.clone();
        win.on_config_string_changed(move |key, val| {
            let mut cfg = st.borrow_mut();
            match key.as_str() {
                "file_prefix" => cfg.file_prefix = val.to_string(),
                "save_dir" => cfg.save_dir = val.trim().to_string(),
                "local_ocr_exe" => cfg.local_ocr_exe = val.trim().to_string(),
                "local_ocr_dir" => cfg.local_ocr_dir = val.trim().to_string(),
                "ai_endpoint" => cfg.ai_ocr_endpoint = val.to_string(),
                "ai_model" => cfg.ai_ocr_model = val.to_string(),
                "ai_api_key" => cfg.ai_ocr_api_key = val.to_string(),
                "translation_endpoint" => match cfg.translation_provider.as_str() {
                    "deepl" => cfg.translation_deepl_endpoint = val.trim().to_string(),
                    _ => cfg.translation_ai_endpoint = val.trim().to_string(),
                },
                "translation_model" => cfg.translation_ai_model = val.trim().to_string(),
                "translation_api_key" => match cfg.translation_provider.as_str() {
                    "deepl" => cfg.translation_deepl_api_key = val.trim().to_string(),
                    "baidu" => cfg.translation_baidu_secret_key = val.trim().to_string(),
                    "tencent" => cfg.translation_tencent_secret_key = val.trim().to_string(),
                    "youdao" => cfg.translation_youdao_secret_key = val.trim().to_string(),
                    "volcano" => cfg.translation_volcano_secret_key = val.trim().to_string(),
                    "microsoft" => cfg.translation_microsoft_key = val.trim().to_string(),
                    _ => cfg.translation_ai_api_key = val.trim().to_string(),
                },
                "translation_app_id" => match cfg.translation_provider.as_str() {
                    "baidu" => cfg.translation_baidu_app_id = val.trim().to_string(),
                    "tencent" => cfg.translation_tencent_secret_id = val.trim().to_string(),
                    "youdao" => cfg.translation_youdao_app_id = val.trim().to_string(),
                    "volcano" => cfg.translation_volcano_access_key = val.trim().to_string(),
                    _ => {}
                },
                "translation_region" => match cfg.translation_provider.as_str() {
                    "tencent" => cfg.translation_tencent_region = val.trim().to_string(),
                    "microsoft" => cfg.translation_microsoft_region = val.trim().to_string(),
                    _ => {}
                },
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned);
        });
    }

    // 快捷键快捷预设 / 录制 / 清空
    {
        let win_weak = win.as_weak();
        win.on_start_hotkey_record(move |target| {
            RECORDING_HOTKEY.store(true, Ordering::SeqCst);
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target(target);
                w.set_hotkey_status_hint("正在录制快捷键：请按下组合键，按 Esc 取消。".into());
            }
        });
    }
    {
        let win_weak = win.as_weak();
        win.on_cancel_hotkey_record(move || {
            RECORDING_HOTKEY.store(false, Ordering::SeqCst);
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target("".into());
                w.set_hotkey_status_hint(
                    "点击「录制」后直接按下组合键（Esc 取消），修改后即时生效。".into(),
                );
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_clear_hotkey(move |target| {
            let mut cfg = st.borrow_mut();
            match target.as_str() {
                "quick_copy" => cfg.hotkey_quick_copy.clear(),
                "delayed" => cfg.hotkey_delayed_capture.clear(),
                "toggle_pins" => cfg.hotkey_toggle_pins.clear(),
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                apply_config_to_ui(&w, &cloned);
                w.set_notice_text("已清空快捷键绑定".into());
                w.set_notice_is_error(false);
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_hotkey_key_captured(move |key_text, ctrl, alt, shift| {
            let Some(w) = win_weak.upgrade() else {
                return;
            };
            let target = w.get_recording_target().to_string();
            if target.is_empty() {
                return;
            }
            let Some(combo) = slint_key_to_hotkey_spec(key_text.as_str(), ctrl, alt, shift) else {
                w.set_hotkey_status_hint(
                    "不支持单独使用普通字母/数字/空格，请搭配 Ctrl / Alt / Shift，或使用 F1~F24。"
                        .into(),
                );
                return;
            };
            RECORDING_HOTKEY.store(false, Ordering::SeqCst);
            let mut cfg = st.borrow_mut();
            match target.as_str() {
                "capture" => cfg.hotkey_capture = combo.clone(),
                "pin" => cfg.hotkey_pin = combo.clone(),
                "quick_copy" => cfg.hotkey_quick_copy = combo.clone(),
                "delayed" => cfg.hotkey_delayed_capture = combo.clone(),
                "toggle_pins" => cfg.hotkey_toggle_pins = combo.clone(),
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            w.set_recording_target("".into());
            apply_config_to_ui(&w, &cloned);
            w.set_notice_text(format!("已绑定快捷键 {combo}").into());
            w.set_notice_is_error(false);
            w.set_hotkey_status_hint(
                "点击「录制」后直接按下组合键（Esc 取消），修改后即时生效。".into(),
            );
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_hotkey_preset_clicked(move |spec| {
            let Some((kind, combo)) = spec.split_once(':') else {
                return;
            };
            RECORDING_HOTKEY.store(false, Ordering::SeqCst);
            let mut cfg = st.borrow_mut();
            match kind {
                "capture" => cfg.hotkey_capture = combo.to_string(),
                "pin" => cfg.hotkey_pin = combo.to_string(),
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target("".into());
                apply_config_to_ui(&w, &cloned);
                w.set_notice_text(format!("已更新快捷键为 {combo}").into());
                w.set_notice_is_error(false);
            }
        });
    }

    // 数据目录修改
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_browse_data_dir(move || {
            let current = st.borrow().clone();
            if let Some(picked) =
                pick_folder_dialog(WindowHandle::NONE, "选择 RustPin 配置与数据目录", None)
            {
                match AppConfig::change_data_dir(&current, Some(&picked)) {
                    Ok(DataDirSwitchOutcome::Unchanged) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text("当前已使用该配置目录".into());
                            w.set_notice_is_error(false);
                        }
                    }
                    Ok(DataDirSwitchOutcome::Migrated(loaded))
                    | Ok(DataDirSwitchOutcome::SwitchedExisting(loaded)) => {
                        *st.borrow_mut() = loaded.clone();
                        request_save(loaded.clone());
                        if let Some(w) = win_weak.upgrade() {
                            apply_config_to_ui(&w, &loaded);
                            w.set_notice_text("配置与数据目录已更新".into());
                            w.set_notice_is_error(false);
                        }
                    }
                    Err(err) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text(err.into());
                            w.set_notice_is_error(true);
                        }
                    }
                }
            }
        });
    }

    // 导入 / 导出配置
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_export_config(move || {
            let current = st.borrow().clone();
            if let Some(path) = save_file_dialog(
                WindowHandle::NONE,
                "导出 RustPin 配置",
                "TOML 配置文件 (*.toml)\0*.toml\0所有文件 (*.*)\0*.*\0\0",
                "toml",
                "rustpin-config.toml",
                None,
            ) {
                match std::fs::write(&path, current.to_toml_string()) {
                    Ok(()) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text("配置已导出".into());
                            w.set_notice_is_error(false);
                        }
                    }
                    Err(err) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text(format!("导出失败: {err}").into());
                            w.set_notice_is_error(true);
                        }
                    }
                }
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_import_config(move || {
            if let Some(path) = pick_file_dialog(
                WindowHandle::NONE,
                "导入 RustPin 配置",
                "TOML 配置文件 (*.toml)\0*.toml\0所有文件 (*.*)\0*.*\0\0",
                None,
            ) {
                match std::fs::read_to_string(&path) {
                    Ok(content) => {
                        let loaded = AppConfig::from_toml_str(&content);
                        *st.borrow_mut() = loaded.clone();
                        request_save(loaded.clone());
                        if let Some(w) = win_weak.upgrade() {
                            apply_config_to_ui(&w, &loaded);
                            w.set_notice_text("配置已导入并生效".into());
                            w.set_notice_is_error(false);
                        }
                    }
                    Err(err) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text(format!("导入失败: {err}").into());
                            w.set_notice_is_error(true);
                        }
                    }
                }
            }
        });
    }

    // 日志 / 保存目录 / 复制环境与版本信息
    win.on_open_logs_dir(|| {
        open_folder(&crate::logging::logs_dir());
    });
    {
        let win_weak = win.as_weak();
        win.on_copy_env_info(move || {
            let (_, copy_text) = os_env_badge_and_copy_text();
            match write_text_to_clipboard(&copy_text) {
                Ok(()) => {
                    if let Some(w) = win_weak.upgrade() {
                        w.set_notice_text("已复制环境与版本信息".into());
                        w.set_notice_is_error(false);
                    }
                }
                Err(err) => {
                    if let Some(w) = win_weak.upgrade() {
                        w.set_notice_text(format!("复制失败: {err}").into());
                        w.set_notice_is_error(true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        win.on_open_save_dir(move || {
            let raw = st.borrow().save_dir.trim().to_string();
            if raw.is_empty() {
                return;
            }
            open_folder(&PathBuf::from(raw));
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_browse_save_dir(move || {
            if let Some(picked) =
                pick_folder_dialog(WindowHandle::NONE, "选择默认截图保存目录", None)
            {
                let mut cfg = st.borrow_mut();
                cfg.save_dir = picked.to_string_lossy().into_owned();
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned.clone());
                if let Some(w) = win_weak.upgrade() {
                    w.set_save_dir(cloned.save_dir.into());
                }
            }
        });
    }

    // OCR 自动检测路径 & 路径管理
    {
        let win_weak = win.as_weak();
        win.on_detect_local_ocr(move || {
            if DETECT_OCR_BUSY.swap(true, Ordering::SeqCst) {
                return;
            }
            if let Some(w) = win_weak.upgrade() {
                w.set_local_ocr_detecting(true);
            }
            thread::spawn(move || {
                let detected = detect_local_ocr_paths();
                send_ui_cmd(UiCmd::LocalOcrDetected(detected));
            });
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_browse_ocr_path(move |kind| {
            let picked = match kind.as_str() {
                "dir" => pick_folder_dialog(WindowHandle::NONE, "选择本地 OCR 模型目录", None),
                _ => pick_file_dialog(
                    WindowHandle::NONE,
                    "选择 OCR 可执行文件",
                    "可执行文件 (*.exe)\0*.exe\0所有文件 (*.*)\0*.*\0\0",
                    None,
                ),
            };
            if let Some(path) = picked {
                let val = path.to_string_lossy().into_owned();
                let mut cfg = st.borrow_mut();
                match kind.as_str() {
                    "dir" => cfg.local_ocr_dir = val,
                    _ => cfg.local_ocr_exe = val,
                }
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned.clone());
                if let Some(w) = win_weak.upgrade() {
                    apply_config_to_ui(&w, &cloned);
                }
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_open_ocr_dir(move || {
            let raw = st.borrow().local_ocr_dir.trim().to_string();
            if raw.is_empty() {
                return;
            }
            let dir = PathBuf::from(raw);
            if dir.is_dir() {
                open_folder(&dir);
            } else if let Some(w) = win_weak.upgrade() {
                w.set_notice_text("目录不存在".into());
                w.set_notice_is_error(true);
            }
        });
    }

    // 离线 OCR 模型目录与下载
    {
        let st = state.clone();
        win.on_open_pp_ocr_models_dir(move || {
            let size = st.borrow().pp_ocr_model_size.clone();
            let dir = AppConfig::pp_ocr_models_dir(&size);
            open_folder(&dir);
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_download_pp_ocr(move || {
            if PP_OCR_DOWNLOADING.swap(true, Ordering::SeqCst) {
                return;
            }
            let size = if st.borrow().pp_ocr_model_size == "small" {
                "small".to_string()
            } else {
                "tiny".to_string()
            };
            let model_dir = AppConfig::pp_ocr_models_dir(&size);
            {
                let mut cfg = st.borrow_mut();
                cfg.pp_ocr_models = model_dir.to_string_lossy().into_owned();
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned);
            }
            if let Some(w) = win_weak.upgrade() {
                w.set_pp_ocr_downloading(true);
                w.set_pp_ocr_ready(false);
                w.set_pp_ocr_models_dir(model_dir.to_string_lossy().into_owned().into());
                w.set_pp_ocr_status(format!("正在下载离线 OCR ({size}) 模型…").into());
            }
            thread::spawn(move || {
                let result = (|| -> Result<String, String> {
                    let parent = model_dir
                        .parent()
                        .ok_or_else(|| "模型目录没有有效的父目录".to_string())?
                        .to_path_buf();
                    std::fs::create_dir_all(&parent)
                        .map_err(|e| format!("创建模型目录失败：{e}"))?;
                    let stage = parent.join(format!(".ppocr-{}-download", std::process::id()));
                    if stage.exists() {
                        let _ = std::fs::remove_dir_all(&stage);
                    }
                    std::fs::create_dir_all(&stage)
                        .map_err(|e| format!("创建临时目录失败：{e}"))?;
                    for (name, url) in model_download_urls(&size) {
                        let temp = stage.join(format!("{name}.part"));
                        send_ui_cmd(UiCmd::PpOcrProgress(format!("正在下载 {name}…")));
                        crate::updater::download_url_to_file(
                            &url,
                            &temp,
                            512 * 1024 * 1024,
                            &mut |progress| {
                                let label = match progress.total {
                                    Some(total) => format!(
                                        "正在下载 {name}：{}%",
                                        (progress.received.saturating_mul(100) / total.max(1))
                                            .min(100)
                                    ),
                                    None => format!(
                                        "正在下载 {name}：{}",
                                        format_bytes_mb(progress.received)
                                    ),
                                };
                                send_ui_cmd(UiCmd::PpOcrProgress(label));
                            },
                        )?;
                        let final_name = stage.join(name);
                        std::fs::rename(&temp, &final_name)
                            .map_err(|e| format!("保存模型文件 {name} 失败：{e}"))?;
                    }
                    let backup = parent.join(format!(".ppocr-{}-old", std::process::id()));
                    if backup.exists() {
                        let _ = std::fs::remove_dir_all(&backup);
                    }
                    if model_dir.exists() {
                        std::fs::rename(&model_dir, &backup)
                            .map_err(|e| format!("替换旧模型失败：{e}"))?;
                    }
                    std::fs::rename(&stage, &model_dir)
                        .map_err(|e| format!("安装新模型失败：{e}"))?;
                    let _ = std::fs::remove_dir_all(&backup);
                    Ok(model_dir.to_string_lossy().into_owned())
                })();
                send_ui_cmd(UiCmd::PpOcrDone(result));
            });
        });
    }

    // AI OCR 连接测试
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_test_ai_ocr(move || {
            let ai_cfg = {
                let c = st.borrow();
                AiVisionOcrConfig {
                    protocol: AiApiProtocol::from_key(&c.ai_ocr_protocol),
                    endpoint: c.ai_ocr_endpoint.trim().to_string(),
                    api_key: c.ai_ocr_api_key.trim().to_string(),
                    model: c.ai_ocr_model.trim().to_string(),
                    ..AiVisionOcrConfig::default()
                }
            };
            if let Some(w) = win_weak.upgrade() {
                w.set_ai_test_busy(true);
                w.set_ai_test_status("正在测试连接…".into());
            }
            thread::spawn(move || {
                let engine = AiVisionOcrEngine::new(ai_cfg);
                let res = engine
                    .test_connection()
                    .map(|_| "连接成功".to_string())
                    .map_err(|e| format!("失败: {e}"));
                send_ui_cmd(UiCmd::AiTestDone(res));
            });
        });
    }

    // 翻译试译测试
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_test_translation(move || {
            let trans_cfg = st.borrow().to_translation_config();
            if let Some(w) = win_weak.upgrade() {
                w.set_trans_test_busy(true);
                w.set_trans_test_ok(false);
                w.set_trans_test_status("正在测试翻译…".into());
            }
            thread::spawn(move || {
                let res = test_translation(&trans_cfg)
                    .map(|translated| format!("你好世界 → {translated}"))
                    .map_err(|e| format!("失败：{e}"));
                send_ui_cmd(UiCmd::TransTestDone(res));
            });
        });
    }

    // 恢复默认设置（二次确认）
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        let confirm = reset_confirm.clone();
        win.on_reset_defaults_clicked(move || {
            let mut flag = confirm.borrow_mut();
            if !*flag {
                *flag = true;
                if let Some(w) = win_weak.upgrade() {
                    w.set_reset_confirming(true);
                }
                return;
            }
            *flag = false;
            let defaults = AppConfig::default();
            *st.borrow_mut() = defaults.clone();
            request_save(defaults.clone());
            if let Some(w) = win_weak.upgrade() {
                w.set_reset_confirming(false);
                apply_config_to_ui(&w, &defaults);
                w.set_notice_text("已恢复所有默认设置".into());
                w.set_notice_is_error(false);
            }
        });
    }

    // 检查更新 / 下载并安装更新
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_check_update_clicked(move || {
            if UPDATE_BUSY.swap(true, Ordering::SeqCst) {
                return;
            }
            if let Some(AvailableUpdate { latest, source, .. }) = cached_available_update() {
                if let Some(w) = win_weak.upgrade() {
                    w.set_update_busy(true);
                    w.set_update_downloading(true);
                    w.set_update_progress(0.0);
                    w.set_update_progress_text("准备下载…".into());
                    w.set_update_button_label("正在更新…".into());
                    w.set_update_status_text(format!("正在下载 {latest}…").into());
                    w.set_update_status_color(Color::from_rgb_u8(0x25, 0x89, 0xFF));
                }
                thread::spawn(move || {
                    let res = download_and_install(&latest, source, &mut |progress| {
                        send_ui_cmd(UiCmd::UpdateDownloadProgress(progress));
                    });
                    send_ui_cmd(UiCmd::UpdateInstallDone(res));
                });
                return;
            }
            let pref = UpdateSourcePref::from_key(&st.borrow().update_source);
            if let Some(w) = win_weak.upgrade() {
                w.set_update_busy(true);
                w.set_update_downloading(false);
                w.set_update_button_label("检查中…".into());
                w.set_update_status_text("正在查询最新版本…".into());
            }
            thread::spawn(move || {
                let check = check_latest_release(pref);
                sync_cached_from_check_result(&check.result);
                send_ui_cmd(UiCmd::UpdateChecked(check.result));
            });
        });
    }

    // 外部链接
    win.on_open_external_link(|kind| match kind.as_str() {
        "issues" => open_url(ISSUES_URL),
        "releases" => open_url(RELEASES_URL),
        "feedback" => open_url(FEEDBACK_URL),
        _ => open_url(REPO_URL),
    });

    win.show()
        .map_err(|e| format!("显示 SettingsWindow 失败: {e}"))?;
    Ok(win)
}

fn measure_banner_width_logical(text: &str, has_icon: bool) -> f32 {
    let text_w: f32 = text
        .chars()
        .map(|c| if c.is_ascii() { 7.4 } else { 13.0 })
        .sum();
    // 预留左右阴影边距（6px * 2）+ 胶囊内边距 + 图标与间距
    let extra = if has_icon { 66.0 } else { 42.0 };
    (text_w + extra).clamp(136.0, 440.0)
}

#[cfg(target_os = "windows")]
fn style_banner_hwnd(win: &slint::Window) -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };
    let hwnd = HWND(native_hwnd(win)? as *mut _);
    // 禁用 DWM 开关窗淡入淡出动画并排除在屏幕捕获之外，彻底避免延迟截图最后一帧拍到倒计时胶囊。
    hollow_frame_host::disable_window_transitions(hwnd);
    let _ = crate::floating_ui::exclude_window_from_capture(hwnd);
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let want = ex
            | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT).0 as isize;
        if want != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
        }
    }
    Some(hwnd)
}

#[cfg(target_os = "windows")]
fn position_banner_top_center(hwnd: HWND, logical_w: f32, logical_h: f32) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let mon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let work = unsafe {
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        }
    };
    let scale = crate::floating_ui::window_scale_factor(hwnd).clamp(1.0, 3.0);
    let pw = (logical_w * scale).round() as i32;
    let ph = (logical_h * scale).round() as i32;
    let x = work.left + ((work.right - work.left) - pw) / 2;
    let y = work.top + (34.0 * scale).round() as i32;
    hollow_frame_host::set_window_cloaked(hwnd, false);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            pw,
            ph,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

#[cfg(target_os = "windows")]
fn position_banner_top_center_fallback(banner: &TopBanner, logical_w: f32, logical_h: f32) {
    use rustpin_core::PhysicalRect;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let mon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let work = unsafe {
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        }
    };
    let cursor_rect = PhysicalRect::new(pt.x, pt.y, 1, 1);
    let scale = crate::floating_ui::scale_factor_for_rect(cursor_rect).clamp(1.0, 3.0);
    let pw = (logical_w * scale).round() as i32;
    let ph = (logical_h * scale).round() as i32;
    let x = work.left + ((work.right - work.left) - pw) / 2;
    let y = work.top + (34.0 * scale).round() as i32;
    banner
        .window()
        .set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(x, y),
        ));
    banner
        .window()
        .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
            pw as u32, ph as u32,
        )));
}

/// `i-slint-backend-winit` 在窗口首次 `show()` 时仅将其加入 `inactive_windows`，
/// 真实 Win32 `HWND` 延迟到本次事件循环末尾 `about_to_wait` 才创建；
/// 此回调在创建完成后立刻补齐禁动画、捕获排除与穿透样式，并缓存 `banner_hwnd`。
#[cfg(target_os = "windows")]
fn finalize_banner_hwnd_after_show(logical_w: f32, logical_h: f32) {
    let styled = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut()?;
        let banner = ctx.banner.as_ref()?.upgrade()?;
        let hwnd = if let Some(r) = ctx.banner_hwnd {
            HWND(r as *mut _)
        } else {
            let h = style_banner_hwnd(banner.window())?;
            ctx.banner_hwnd = Some(h.0 as isize);
            h
        };
        Some(hwnd)
    });
    if let Some(hwnd) = styled {
        if BANNER_VISIBLE.load(Ordering::SeqCst) {
            position_banner_top_center(hwnd, logical_w, logical_h);
        } else {
            hollow_frame_host::set_window_cloaked(hwnd, true);
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
        }
    }
}

fn ensure_banner_window() -> Option<TopBanner> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.banner.as_ref()?.upgrade())
    });
    if let Some(b) = existing {
        return Some(b);
    }
    let banner = match TopBanner::new() {
        Ok(b) => b,
        Err(err) => {
            error!("创建 TopBanner 失败: {err}");
            return None;
        }
    };
    let weak = banner.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.banner = Some(weak);
        }
    });
    Some(banner)
}

fn apply_banner_request(req: BannerRequest) {
    let Some(banner) = ensure_banner_window() else {
        return;
    };
    let dark = theme::is_dark();
    banner.set_dark_mode(dark);

    let (logical_w, logical_h, auto_dismiss_ms, delay_state) = match req {
        BannerRequest::Text {
            text,
            ms,
            loading,
            is_success,
            is_error,
        } => {
            let has_icon = loading || is_success || is_error;
            let lw = measure_banner_width_logical(&text, has_icon);
            let lh = 48.0;
            banner.set_mode(0);
            banner.set_text(text.into());
            banner.set_loading(loading);
            banner.set_is_success(is_success);
            banner.set_is_error(is_error);
            banner.set_banner_width(lw);
            banner.set_banner_height(lh);
            (lw, lh, (ms > 0).then_some(ms), None)
        }
        BannerRequest::Copied { text, ms } => {
            let label = if text.is_empty() {
                "已复制到剪贴板".to_string()
            } else {
                text
            };
            let lw = measure_banner_width_logical(&label, true);
            let lh = 48.0;
            banner.set_mode(1);
            banner.set_text(label.into());
            banner.set_loading(false);
            banner.set_is_success(true);
            banner.set_is_error(false);
            banner.set_banner_width(lw);
            banner.set_banner_height(lh);
            (lw, lh, (ms > 0).then_some(ms), None)
        }
        BannerRequest::CaptureDelay { deadline, duration } => {
            let lw = 180.0;
            let lh = 58.0;
            let now = std::time::Instant::now();
            let remain = deadline.saturating_duration_since(now);
            let secs = remain.as_secs_f32().ceil().max(0.0) as u32;
            let total = duration.as_secs_f32().max(0.001);
            let progress = (remain.as_secs_f32() / total).clamp(0.0, 1.0);
            banner.set_mode(2);
            banner.set_text("延迟截图".into());
            banner.set_loading(false);
            banner.set_is_success(false);
            banner.set_is_error(false);
            banner.set_countdown_text(format!("{secs}s").into());
            banner.set_progress(progress);
            banner.set_banner_width(lw);
            banner.set_banner_height(lh);
            (lw, lh, None, Some((deadline, duration)))
        }
    };

    let first_show = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.banner_hwnd)
            .is_none()
    });
    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(monitors) = rustpin_platform::enumerate_monitors() {
            if let Some(m) = monitors
                .iter()
                .find(|m| m.is_primary)
                .or_else(|| monitors.first())
            {
                let scale = m.scale_factor().clamp(1.0, 3.0);
                let pw = (logical_w * scale).round() as i32;
                let x = m.bounds.x + ((m.bounds.width as i32) - pw) / 2;
                let y = m.bounds.y + (34.0 * scale).round() as i32;
                banner
                    .window()
                    .set_position(slint::WindowPosition::Physical(
                        slint::PhysicalPosition::new(x, y),
                    ));
            }
        }
        let _ = banner.show();
    }
    #[cfg(target_os = "windows")]
    if first_show {
        // 首次 show 前先通过 winit 属性预置居中坐标，避免窗口在默认位置闪现。
        position_banner_top_center_fallback(&banner, logical_w, logical_h);
        let _ = banner.show();
        if let Some(hwnd) = style_banner_hwnd(banner.window()) {
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow_mut().as_mut() {
                    ctx.banner_hwnd = Some(hwnd.0 as isize);
                }
            });
            position_banner_top_center(hwnd, logical_w, logical_h);
        } else {
            // Slint/winit 首次 show() 将 HWND 创建推迟至 about_to_wait，下一拍立即补齐样式与捕获排除。
            let _ = slint::invoke_from_event_loop(move || {
                finalize_banner_hwnd_after_show(logical_w, logical_h);
            });
        }
    } else {
        let raw = SLINT_CTX.with(|slot| slot.borrow().as_ref().and_then(|ctx| ctx.banner_hwnd));
        if let Some(r) = raw {
            let hwnd = HWND(r as *mut _);
            hollow_frame_host::set_window_cloaked(hwnd, true);
            let _ = banner.show();
            position_banner_top_center(hwnd, logical_w, logical_h);
        } else {
            let _ = banner.show();
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (first_show, logical_h);
    BANNER_VISIBLE.store(true, Ordering::SeqCst);

    SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return;
        };
        ctx.banner_timer.stop();
        ctx.banner_delay = delay_state;
        if let Some(ms) = auto_dismiss_ms {
            ctx.banner_timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(ms as u64),
                || {
                    hide_banner_on_slint_thread();
                },
            );
        } else if delay_state.is_some() {
            ctx.banner_timer.start(
                slint::TimerMode::Repeated,
                std::time::Duration::from_millis(33),
                || {
                    update_banner_delay_on_slint_thread();
                },
            );
        }
    });
}

fn update_banner_delay_on_slint_thread() {
    if !BANNER_VISIBLE.load(Ordering::SeqCst) {
        return;
    }
    let should_hide = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return false;
        };
        let Some((deadline, duration)) = ctx.banner_delay else {
            return false;
        };
        let Some(banner) = ctx.banner.as_ref().and_then(|w| w.upgrade()) else {
            return false;
        };
        #[cfg(target_os = "windows")]
        if ctx.banner_hwnd.is_none() {
            if let Some(hwnd) = style_banner_hwnd(banner.window()) {
                ctx.banner_hwnd = Some(hwnd.0 as isize);
            }
        }
        let remain = deadline.saturating_duration_since(std::time::Instant::now());
        if remain.is_zero() {
            return true;
        }
        let secs = remain.as_secs_f32().ceil().max(0.0) as u32;
        let total = duration.as_secs_f32().max(0.001);
        let progress = (remain.as_secs_f32() / total).clamp(0.0, 1.0);
        banner.set_countdown_text(format!("{secs}s").into());
        banner.set_progress(progress);
        false
    });
    if should_hide {
        hide_banner_on_slint_thread();
    }
}

fn hide_banner_on_slint_thread() {
    BANNER_VISIBLE.store(false, Ordering::SeqCst);
    SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return;
        };
        ctx.banner_timer.stop();
        ctx.banner_delay = None;
        if let Some(banner) = ctx.banner.as_ref().and_then(|w| w.upgrade()) {
            banner.set_loading(false);
            #[cfg(target_os = "windows")]
            {
                let hwnd = ctx.banner_hwnd.map(|r| HWND(r as *mut _)).or_else(|| {
                    let h = style_banner_hwnd(banner.window())?;
                    ctx.banner_hwnd = Some(h.0 as isize);
                    Some(h)
                });
                if let Some(hwnd) = hwnd {
                    // 先立即在 DWM 中遮蔽再 SW_HIDE，避免系统关闭淡出动画残留在下一帧桌面截图中。
                    hollow_frame_host::disable_window_transitions(hwnd);
                    hollow_frame_host::set_window_cloaked(hwnd, true);
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                            hwnd,
                            windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                        );
                    }
                }
            }
            let _ = banner.hide();
        }
    });
}

fn ensure_countdown_window() -> Option<CountdownOverlay> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.countdown.as_ref()?.upgrade())
    });
    if let Some(win) = existing {
        return Some(win);
    }
    let win = match CountdownOverlay::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 CountdownOverlay 失败: {err}");
            return None;
        }
    };
    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.countdown = Some(weak);
        }
    });
    Some(win)
}

#[cfg(target_os = "windows")]
fn style_countdown_hwnd(win: &slint::Window) -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };
    let hwnd = HWND(native_hwnd(win)? as *mut _);
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let want = ex
            | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT).0 as isize;
        if want != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
        }
    }
    Some(hwnd)
}

fn show_countdown_on_slint_thread(remaining: u32, center: rustpin_core::PhysicalPoint) {
    let Some(win) = ensure_countdown_window() else {
        return;
    };
    win.set_dark_mode(theme::is_dark());
    win.set_label(remaining.to_string().into());
    #[cfg(not(target_os = "windows"))]
    {
        let half = 56;
        win.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(center.x - half, center.y - half),
        ));
        let _ = win.show();
    }
    #[cfg(target_os = "windows")]
    {
        let cached = SLINT_CTX.with(|slot| slot.borrow().as_ref().and_then(|c| c.countdown_hwnd));
        let hwnd = if let Some(raw) = cached {
            HWND(raw as *mut _)
        } else {
            let _ = win.show();
            let Some(h) = style_countdown_hwnd(win.window()) else {
                return;
            };
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow_mut().as_mut() {
                    ctx.countdown_hwnd = Some(h.0 as isize);
                }
            });
            h
        };
        let scale = crate::floating_ui::window_scale_factor(hwnd).clamp(1.0, 3.0);
        let size = (112.0 * scale).round() as i32;
        let x = center.x - size / 2;
        let y = center.y - size / 2;
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                x,
                y,
                size,
                size,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_SHOWWINDOW,
            );
        }
    }
}

fn hide_countdown_on_slint_thread() {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        if let Some(win) = ctx.countdown.as_ref().and_then(|w| w.upgrade()) {
            #[cfg(target_os = "windows")]
            if let Some(r) = ctx.countdown_hwnd {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                        HWND(r as *mut _),
                        windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                    );
                }
                return;
            }
            let _ = win.hide();
        }
    });
}

fn ensure_toast_window() -> Option<ToastCard> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.toast.as_ref()?.upgrade())
    });
    if let Some(win) = existing {
        return Some(win);
    }
    let win = match ToastCard::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 ToastCard 失败: {err}");
            return None;
        }
    };
    let action_rc = SLINT_CTX.with(|slot| slot.borrow().as_ref().map(|c| c.toast_action.clone()));
    if let Some(action_rc) = action_rc {
        win.on_card_clicked(move || {
            let act = action_rc.borrow().clone();
            match act {
                ToastAction::RevealFile(path) => {
                    let _ = rustpin_platform::reveal_in_file_manager(&path);
                }
                ToastAction::OpenUpdateSettings => {
                    controller_bus::send(ControllerMsg::OpenUpdateSettings);
                }
                ToastAction::None => {}
            }
            hide_toast_on_slint_thread();
        });
    }
    win.on_dismiss_clicked(hide_toast_on_slint_thread);
    win.on_hover_changed(|hovered| {
        if hovered {
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow().as_ref() {
                    ctx.toast_timer.stop();
                }
            });
        } else {
            restart_toast_timer_on_slint_thread();
        }
    });
    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.toast = Some(weak);
        }
    });
    Some(win)
}

#[cfg(target_os = "windows")]
fn style_toast_hwnd(win: &slint::Window) -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST,
    };
    let hwnd = HWND(native_hwnd(win)? as *mut _);
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let want = ex | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST).0 as isize;
        if want != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
        }
    }
    Some(hwnd)
}

fn restart_toast_timer_on_slint_thread() {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        let ms = ctx.toast_dismiss_ms;
        if ms > 0 {
            ctx.toast_timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(ms as u64),
                hide_toast_on_slint_thread,
            );
        }
    });
}

fn show_toast_on_slint_thread(req: ToastRequest) {
    let Some(win) = ensure_toast_window() else {
        return;
    };
    let clickable = !matches!(req.action, ToastAction::None);
    win.set_dark_mode(theme::is_dark());
    win.set_card_title(req.title.into());
    win.set_subtitle(req.subtitle.into());
    win.set_clickable(clickable);
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            *ctx.toast_action.borrow_mut() = req.action;
            ctx.toast_dismiss_ms = req.dismiss_ms;
        }
    });

    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SetWindowPos, SystemParametersInfoW, HWND_TOPMOST, SM_CXSCREEN,
            SM_CYSCREEN, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_SHOWWINDOW,
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
        };
        let cached = SLINT_CTX.with(|slot| slot.borrow().as_ref().and_then(|c| c.toast_hwnd));
        let hwnd = if let Some(raw) = cached {
            HWND(raw as *mut _)
        } else {
            let _ = win.show();
            let Some(h) = style_toast_hwnd(win.window()) else {
                return;
            };
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow_mut().as_mut() {
                    ctx.toast_hwnd = Some(h.0 as isize);
                }
            });
            h
        };
        let scale = crate::floating_ui::window_scale_factor(hwnd).clamp(1.0, 3.0);
        let pw = (344.0 * scale).round() as i32;
        let ph = (78.0 * scale).round() as i32;
        let margin = (18.0 * scale).round() as i32;
        let mut work = RECT::default();
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut work as *mut RECT).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
        };
        if !ok {
            work = RECT {
                left: 0,
                top: 0,
                right: unsafe { GetSystemMetrics(SM_CXSCREEN) },
                bottom: unsafe { GetSystemMetrics(SM_CYSCREEN) },
            };
        }
        let x = (work.right - pw - margin).max(work.left);
        let y = (work.bottom - ph - margin).max(work.top);
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                pw,
                ph,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(monitors) = rustpin_platform::enumerate_monitors() {
            if let Some(m) = monitors
                .iter()
                .find(|m| m.is_primary)
                .or_else(|| monitors.first())
            {
                let x = m.bounds.right() - 344 - 18;
                let y = m.bounds.bottom() - 78 - 18;
                win.window().set_position(slint::WindowPosition::Physical(
                    slint::PhysicalPosition::new(x, y),
                ));
            }
        }
        let _ = win.show();
    }

    restart_toast_timer_on_slint_thread();
}

fn frame_to_slint_thumb(
    frame: &rustpin_core::CapturedFrame,
    max_w: usize,
    max_h: usize,
) -> slint::Image {
    let sw = frame.width() as usize;
    let sh = frame.height() as usize;
    let ratio = (max_w as f32 / sw.max(1) as f32)
        .min(max_h as f32 / sh.max(1) as f32)
        .min(1.0);
    let tw = ((sw as f32 * ratio).round() as usize).max(1);
    let th = ((sh as f32 * ratio).round() as usize).max(1);
    let mut rgba = vec![0u8; tw * th * 4];
    for y in 0..th {
        let sy = (y * sh / th).min(sh.saturating_sub(1));
        let src_row = sy * sw * 4;
        let dst_row = y * tw * 4;
        for x in 0..tw {
            let sx = (x * sw / tw).min(sw.saturating_sub(1));
            let s_off = src_row + sx * 4;
            let d_off = dst_row + x * 4;
            rgba[d_off] = frame.bgra[s_off + 2];
            rgba[d_off + 1] = frame.bgra[s_off + 1];
            rgba[d_off + 2] = frame.bgra[s_off];
            rgba[d_off + 3] = frame.bgra[s_off + 3];
        }
    }
    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
        &rgba, tw as u32, th as u32,
    );
    slint::Image::from_rgba8(buf)
}

fn sync_history_ui(
    win: &HistoryWindow,
    store: &mut crate::history::HistoryStore,
    sel: &mut Option<usize>,
) {
    store.reload();
    let entries = store.entries();
    let model: Vec<HistoryItem> = entries
        .iter()
        .map(|entry| {
            let (thumb, has_thumb) = match crate::history::HistoryStore::load_frame(&entry.path) {
                Some(frame) => (frame_to_slint_thumb(&frame, 320, 180), true),
                None => (slint::Image::default(), false),
            };
            HistoryItem {
                id: entry.id.to_string().into(),
                kind: entry.kind.clone().into(),
                size_text: format!("{} × {}", entry.width, entry.height).into(),
                thumb,
                has_thumb,
            }
        })
        .collect();
    if entries.is_empty() {
        *sel = None;
    } else if sel.is_none_or(|i| i >= entries.len()) {
        *sel = Some(0);
    }
    let sel_idx = sel.map_or(-1, |i| i as i32);
    win.set_items(slint::ModelRc::new(slint::VecModel::from(model)));
    win.set_selected_index(sel_idx);
    win.set_count_text(format!("共 {} 条", entries.len()).into());
    win.set_selected_info(selected_history_summary(entries, *sel).into());
}

fn selected_history_summary(
    entries: &[crate::history::HistoryEntry],
    sel: Option<usize>,
) -> String {
    match sel.and_then(|i| entries.get(i)) {
        Some(entry) => format!(
            "已选中：{} · {} × {}",
            entry.kind, entry.width, entry.height
        ),
        None => "未选中记录".into(),
    }
}

fn load_history_frame_at(
    store: &crate::history::HistoryStore,
    idx: Option<usize>,
) -> Option<rustpin_core::CapturedFrame> {
    let entry = store.entries().get(idx?)?;
    crate::history::HistoryStore::load_frame(&entry.path)
}

fn open_history_on_slint_thread() {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.history_win.as_ref()?.upgrade())
    });
    if let Some(win) = existing {
        SLINT_CTX.with(|slot| {
            if let Some(ctx) = slot.borrow().as_ref() {
                let mut store = ctx.history_store.borrow_mut();
                let mut sel = ctx.history_selected.borrow_mut();
                sync_history_ui(&win, &mut store, &mut sel);
                win.set_dark_mode(theme::is_dark());
                win.set_notice_text("".into());
            }
        });
        let _ = win.show();
        HISTORY_OPEN.store(true, Ordering::SeqCst);
        return;
    }

    let win = match HistoryWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 HistoryWindow 失败: {err}");
            return;
        }
    };
    let (store_rc, sel_rc) = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let ctx = borrow.as_ref().unwrap();
        (ctx.history_store.clone(), ctx.history_selected.clone())
    });

    {
        let weak = win.as_weak();
        let st = store_rc.clone();
        let sel = sel_rc.clone();
        win.on_select_item(move |idx| {
            let next = (idx >= 0).then_some(idx as usize);
            *sel.borrow_mut() = next;
            if let Some(w) = weak.upgrade() {
                w.set_selected_info(selected_history_summary(st.borrow().entries(), next).into());
            }
        });
    }
    {
        let st = store_rc.clone();
        win.on_pin_item(move |idx| {
            let target = (idx >= 0).then_some(idx as usize);
            let Some(frame) = load_history_frame_at(&st.borrow(), target) else {
                return;
            };
            controller_bus::send(ControllerMsg::HistoryPin(frame));
        });
    }
    {
        let weak = win.as_weak();
        let st = store_rc.clone();
        let sel = sel_rc.clone();
        win.on_copy_selected(move || {
            let Some(frame) = load_history_frame_at(&st.borrow(), *sel.borrow()) else {
                return;
            };
            match rustpin_platform::write_image_to_clipboard(&frame) {
                Ok(()) => {
                    if let Some(w) = weak.upgrade() {
                        w.set_notice_text("已复制到剪贴板".into());
                    }
                }
                Err(err) => error!("failed to copy history image: {err}"),
            }
        });
    }
    {
        let st = store_rc.clone();
        let sel = sel_rc.clone();
        win.on_save_selected(move || {
            let Some(frame) = load_history_frame_at(&st.borrow(), *sel.borrow()) else {
                return;
            };
            if let Err(err) =
                rustpin_platform::save_png_with_dialog(rustpin_platform::WindowHandle::NONE, &frame)
            {
                error!("failed to save history image: {err}");
            }
        });
    }
    {
        let weak = win.as_weak();
        let st = store_rc.clone();
        let sel = sel_rc.clone();
        win.on_delete_selected(move || {
            let id_opt = {
                let store = st.borrow();
                let idx = *sel.borrow();
                idx.and_then(|i| store.entries().get(i).map(|e| e.id))
            };
            if let Some(id) = id_opt {
                let mut store = st.borrow_mut();
                store.delete(id);
                let mut s = sel.borrow_mut();
                if let Some(w) = weak.upgrade() {
                    sync_history_ui(&w, &mut store, &mut s);
                    w.set_notice_text("已删除选中记录".into());
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st = store_rc.clone();
        let sel = sel_rc.clone();
        win.on_refresh_clicked(move || {
            if let Some(w) = weak.upgrade() {
                let mut store = st.borrow_mut();
                let mut s = sel.borrow_mut();
                sync_history_ui(&w, &mut store, &mut s);
                w.set_notice_text("已刷新历史列表".into());
            }
        });
    }
    {
        let weak = win.as_weak();
        let st = store_rc.clone();
        let sel = sel_rc.clone();
        win.on_clear_all_clicked(move || {
            let mut store = st.borrow_mut();
            store.clear();
            let mut s = sel.borrow_mut();
            *s = None;
            if let Some(w) = weak.upgrade() {
                sync_history_ui(&w, &mut store, &mut s);
                w.set_notice_text("已清空历史记录".into());
            }
        });
    }
    win.window().on_close_requested(|| {
        HISTORY_OPEN.store(false, Ordering::SeqCst);
        slint::CloseRequestResponse::HideWindow
    });

    win.set_dark_mode(theme::is_dark());
    {
        let mut store = store_rc.borrow_mut();
        *store = crate::history::HistoryStore::open_default();
        let mut sel = sel_rc.borrow_mut();
        sync_history_ui(&win, &mut store, &mut sel);
    }
    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.history_win = Some(weak);
        }
    });
    HISTORY_OPEN.store(true, Ordering::SeqCst);
    let _ = win.show();
}

fn refresh_history_on_slint_thread() {
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            if let Some(win) = ctx.history_win.as_ref().and_then(|w| w.upgrade()) {
                let mut store = ctx.history_store.borrow_mut();
                *store = crate::history::HistoryStore::open_default();
                let mut sel = ctx.history_selected.borrow_mut();
                sync_history_ui(&win, &mut store, &mut sel);
                win.set_notice_text("".into());
            }
        }
    });
}

fn refresh_history_theme_on_slint_thread() {
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            if let Some(win) = ctx.history_win.as_ref().and_then(|w| w.upgrade()) {
                win.set_dark_mode(theme::is_dark());
            }
        }
    });
}

fn show_record_result_on_slint_thread(result: crate::record_result::RecordResult) {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.record_result_win.as_ref()?.upgrade())
    });

    let win = if let Some(w) = existing {
        w
    } else {
        let w = match RecordResultWindow::new() {
            Ok(w) => w,
            Err(err) => {
                error!("创建 RecordResultWindow 失败: {err}");
                return;
            }
        };
        let path_rc = SLINT_CTX.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|ctx| ctx.record_result_path.clone())
        });
        let Some(path_rc) = path_rc else {
            return;
        };

        {
            let p_rc = path_rc.clone();
            w.on_play_clicked(move || {
                if let Some(path) = p_rc.borrow().as_ref() {
                    crate::record_result::play_external(path);
                }
            });
        }
        {
            let p_rc = path_rc.clone();
            w.on_reveal_clicked(move || {
                if let Some(path) = p_rc.borrow().as_ref() {
                    crate::record_result::reveal_in_explorer(path);
                }
            });
        }
        {
            let weak = w.as_weak();
            let p_rc = path_rc.clone();
            w.on_copy_clicked(move || {
                let path_opt = p_rc.borrow().clone();
                let Some(path) = path_opt else {
                    return;
                };
                if crate::record_result::copy_file_to_clipboard(&path) {
                    if let Some(win) = weak.upgrade() {
                        win.set_thumbnail(slint::Image::default());
                        win.set_has_thumbnail(false);
                        let _ = win.hide();
                    }
                    crate::memory::reclaim_after_transient_close();
                    crate::toast::show_pill_success("已复制到剪贴板".into());
                } else if let Some(win) = weak.upgrade() {
                    win.set_meta_text("复制失败，请用「打开文件夹」".into());
                    win.set_meta_is_error(true);
                }
            });
        }
        {
            let weak = w.as_weak();
            w.on_escape_pressed(move || {
                if let Some(win) = weak.upgrade() {
                    win.set_thumbnail(slint::Image::default());
                    win.set_has_thumbnail(false);
                    let _ = win.hide();
                }
                crate::memory::reclaim_after_transient_close();
            });
        }
        {
            let weak = w.as_weak();
            w.window().on_close_requested(move || {
                if let Some(win) = weak.upgrade() {
                    win.set_thumbnail(slint::Image::default());
                    win.set_has_thumbnail(false);
                }
                crate::memory::reclaim_after_transient_close();
                slint::CloseRequestResponse::HideWindow
            });
        }

        let weak = w.as_weak();
        SLINT_CTX.with(|slot| {
            if let Some(ctx) = slot.borrow_mut().as_mut() {
                ctx.record_result_win = Some(weak);
            }
        });
        w
    };

    let meta = crate::record_result::format_meta(&result);
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            *ctx.record_result_path.borrow_mut() = Some(result.path);
        }
    });
    match result.thumbnail {
        Some((tw, th, bgra)) => {
            win.set_thumbnail(bgra_to_slint_image(tw, th, &bgra));
            win.set_has_thumbnail(true);
        }
        None => {
            win.set_thumbnail(slint::Image::default());
            win.set_has_thumbnail(false);
        }
    }
    win.set_dark_mode(theme::is_dark());
    win.set_meta_text(meta.into());
    win.set_meta_is_error(false);
    let _ = win.show();
}

fn hide_toast_on_slint_thread() {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        ctx.toast_timer.stop();
        if let Some(win) = ctx.toast.as_ref().and_then(|w| w.upgrade()) {
            #[cfg(target_os = "windows")]
            if let Some(r) = ctx.toast_hwnd {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                        HWND(r as *mut _),
                        windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                    );
                }
                return;
            }
            let _ = win.hide();
        }
    });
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
            UiCmd::OpenHistory => {
                open_history_on_slint_thread();
                continue;
            }
            UiCmd::RefreshHistory => {
                refresh_history_on_slint_thread();
                continue;
            }
            UiCmd::RefreshHistoryTheme => {
                refresh_history_theme_on_slint_thread();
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
            UiCmd::RefreshPinStyles { elevated_card } => {
                refresh_pin_styles_on_slint_thread(elevated_card);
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
            UiCmd::ShowHollowFrame { id, rect, color } => {
                show_hollow_frame_on_slint_thread(id, rect, color);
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
            UiCmd::Open { cfg, tab } => {
                let exists = SLINT_CTX.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .and_then(|ctx| ctx.win.as_ref()?.upgrade())
                        .is_some()
                });
                if !exists {
                    if let Err(err) = ensure_settings_window(*cfg, tab) {
                        error!("Slint 设置中心创建失败: {err}");
                        IS_OPEN.store(false, Ordering::SeqCst);
                    }
                    continue;
                }
                SLINT_CTX.with(|slot| {
                    let borrow = slot.borrow();
                    let Some(ctx) = borrow.as_ref() else {
                        return;
                    };
                    let Some(w) = ctx.win.as_ref().and_then(|wk| wk.upgrade()) else {
                        return;
                    };
                    *ctx.state.borrow_mut() = (*cfg).clone();
                    w.set_active_tab(tab);
                    w.set_notice_text("".into());
                    w.set_reset_confirming(false);
                    w.set_recording_target("".into());
                    apply_config_to_ui(&w, &cfg);
                    let _ = w.show();
                    IS_OPEN.store(true, Ordering::SeqCst);
                });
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
            }
            if let Some(rr) = ctx.record_result_win.as_ref().and_then(|wk| wk.upgrade()) {
                rr.set_dark_mode(dark);
            }
            if let Some(pm) = ctx.pin_menu_win.as_ref().and_then(|wk| wk.upgrade()) {
                pm.set_dark_mode(dark);
            }
            if let Some(rb) = ctx.record_bar_win.as_ref().and_then(|wk| wk.upgrade()) {
                rb.set_dark_mode(dark);
            }
            if let Some(rp) = ctx.record_popup_win.as_ref().and_then(|wk| wk.upgrade()) {
                rp.set_dark_mode(dark);
            }
            if let Some(sb) = ctx.stitch_bar_win.as_ref().and_then(|wk| wk.upgrade()) {
                sb.set_dark_mode(dark);
            }
        }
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
            | UiCmd::OpenHistory
            | UiCmd::RefreshHistory
            | UiCmd::RefreshHistoryTheme
            | UiCmd::OpenTranslate(_)
            | UiCmd::RefreshTranslateTheme
            | UiCmd::TranslateOcrDone { .. }
            | UiCmd::TranslateTextDone { .. }
            | UiCmd::ShowRecordResult(_)
            | UiCmd::SpawnPin { .. }
            | UiCmd::ReplacePinFrame { .. }
            | UiCmd::RefreshPinStyles { .. }
            | UiCmd::SetAllPinsHidden(_)
            | UiCmd::ShowRecordBar(_)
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
            | UiCmd::HideStitchBar => {}
            UiCmd::RefreshTheme => {
                let dark = config_prefers_dark(&st_timer.borrow());
                w.set_dark_mode(dark);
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
