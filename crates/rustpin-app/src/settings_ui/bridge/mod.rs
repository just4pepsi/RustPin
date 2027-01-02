//! Slint UI 桥接核心：常驻事件循环上下文、指令队列与跨线程入口。

mod commands;
mod dispatch;
mod win32;

pub(in crate::settings_ui) use commands::{
    PinDockBarSlot, PinSlot, PinWindowHandle, SlintUiCtx, TranslateSlot, UiCmd,
};

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Mutex, OnceLock};

pub(in crate::settings_ui) use std::cell::RefCell;
pub(in crate::settings_ui) use std::sync::atomic::Ordering;
pub(in crate::settings_ui) use std::thread;

pub(in crate::settings_ui) use rustpin_platform::write_text_to_clipboard;
use rustpin_platform::PlatformError;
pub(in crate::settings_ui) use tracing::{error, warn};
#[cfg(target_os = "windows")]
pub(in crate::settings_ui) use windows::Win32::Foundation::HWND;

use crate::config::AppConfig;
pub(in crate::settings_ui) use crate::controller_bus::{self, ControllerMsg};
pub(in crate::settings_ui) use crate::theme;

pub(in crate::settings_ui) use super::hosts::feedback::hollow_frame;
#[cfg(target_os = "windows")]
pub(in crate::settings_ui) use super::hosts::pin;
pub(in crate::settings_ui) use super::settings::settings_helpers::open_url;
pub(in crate::settings_ui) use super::{
    ActiveHotkeys, BannerRequest, ToastAction, ToastRequest, TranslateOpenRequest,
};

use super::hosts::bars::{
    hide_record_bar_on_slint_thread, hide_stitch_bar_on_slint_thread,
    raise_record_bar_topmost_on_slint_thread, show_record_bar_on_slint_thread,
    show_stitch_bar_on_slint_thread, show_stitch_preview_on_slint_thread,
};
use super::hosts::clipboard_popup::{
    refresh_clipboard_popup_if_open_on_slint_thread, toggle_clipboard_popup_on_slint_thread,
    ClipboardPopupState,
};
use super::hosts::feedback::banner::hide_banner_on_slint_thread;
use super::hosts::feedback::hollow_frame::{
    hide_hollow_frame_on_slint_thread, set_hollow_frame_color_on_slint_thread,
    show_hollow_frame_on_slint_thread,
};
use super::hosts::overlay::{
    close_overlay_on_slint_thread, open_overlay_on_slint_thread,
    release_idle_overlay_buffers_on_slint_thread, PooledOverlayWindow,
};
use super::hosts::translate::quick::{
    open_quick_translate_on_slint_thread, sync_quick_translate_config_on_slint_thread,
    QuickTranslateState,
};
use super::settings::settings_helpers::{read_settings_window_pos, should_skip_pos_save};

slint::include_modules!();

#[cfg(target_os = "windows")]
pub(in crate::settings_ui) use super::hosts::pin::native_hwnd;
pub(in crate::settings_ui) use super::hosts::translate::ocr_window::bgra_to_slint_image;
pub(in crate::settings_ui) use dispatch::drain_ui_cmds;
pub(in crate::settings_ui) use win32::{
    active_renderer_summary, apply_window_app_icon, apply_window_dark_titlebar,
    refresh_all_window_icons_on_slint_thread, schedule_apply_settings_window_chrome,
    select_slint_backend, sync_palette, sync_toolbar_spec,
};

pub(in crate::settings_ui) const REPO_URL: &str = "https://github.com/just4pepsi/RustPin";
pub(in crate::settings_ui) const ISSUES_URL: &str = "https://github.com/just4pepsi/RustPin/issues";
pub(in crate::settings_ui) const FEEDBACK_URL: &str = "https://docs.qq.com/doc/DSmdNaGpNaGxtaHJR";

type SaveCallback = Box<dyn Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static>;

pub(in crate::settings_ui) static SLINT_STARTED: AtomicBool = AtomicBool::new(false);
pub(in crate::settings_ui) static HISTORY_OPEN: AtomicBool = AtomicBool::new(false);
pub(in crate::settings_ui) static TRANSLATE_ACTIVE_COUNT: AtomicUsize = AtomicUsize::new(0);
pub(in crate::settings_ui) static IS_OPEN: AtomicBool = AtomicBool::new(false);
pub(in crate::settings_ui) static BANNER_VISIBLE: AtomicBool = AtomicBool::new(false);
pub(in crate::settings_ui) static UPDATE_BUSY: AtomicBool = AtomicBool::new(false);
pub(in crate::settings_ui) static DETECT_OCR_BUSY: AtomicBool = AtomicBool::new(false);
pub(in crate::settings_ui) static PP_OCR_DOWNLOADING: AtomicBool = AtomicBool::new(false);
pub(in crate::settings_ui) static RECORDING_HOTKEY: AtomicBool = AtomicBool::new(false);

static PENDING_SAVES: OnceLock<Mutex<Vec<AppConfig>>> = OnceLock::new();
static PENDING_UI_CMDS: OnceLock<Mutex<Vec<UiCmd>>> = OnceLock::new();

thread_local! {
    static SAVE_CALLBACK: RefCell<Option<SaveCallback>> = const { RefCell::new(None) };
    /// 仅在常驻 Slint UI 线程内持有窗口弱引用与当前配置状态。
    pub(in crate::settings_ui) static SLINT_CTX: RefCell<Option<SlintUiCtx>> =
        const { RefCell::new(None) };
}

fn pending_saves() -> &'static Mutex<Vec<AppConfig>> {
    PENDING_SAVES.get_or_init(|| Mutex::new(Vec::new()))
}

pub(in crate::settings_ui) fn pending_ui_cmds() -> &'static Mutex<Vec<UiCmd>> {
    PENDING_UI_CMDS.get_or_init(|| Mutex::new(Vec::new()))
}

pub(in crate::settings_ui) fn send_ui_cmd(cmd: UiCmd) {
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        return;
    }
    if let Ok(mut queue) = pending_ui_cmds().lock() {
        queue.push(cmd);
    }
    let _ = slint::invoke_from_event_loop(drain_ui_cmds);
}

/// 由 Slint 线程提交配置变更，主线程收到 `ControllerMsg::SettingsApply` 后安全调用 `apply_config`。
pub(in crate::settings_ui) fn request_save(cfg: AppConfig) {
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

pub(in crate::settings_ui) fn show_settings_notice(
    win: &SettingsWindow,
    text: impl Into<String>,
    is_error: bool,
) {
    let msg = text.into();
    win.set_notice_text(msg.clone().into());
    win.set_notice_is_error(is_error);
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            ctx.settings_notice_timer.stop();
            if !msg.is_empty() {
                let weak = win.as_weak();
                let ms = if is_error { 3200 } else { 2200 };
                ctx.settings_notice_timer.start(
                    slint::TimerMode::SingleShot,
                    std::time::Duration::from_millis(ms),
                    move || {
                        if let Some(w) = weak.upgrade() {
                            w.set_notice_text("".into());
                            w.set_notice_is_error(false);
                        }
                    },
                );
            }
        }
    });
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

/// 主线程处理 `ControllerMsg::SettingsApply`：取出队列中的配置并回调 `AppController::apply_config`。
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

fn dispatch_or_start(cmd: UiCmd, label: &str) {
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(cmd);
        }
        if let Err(err) = ensure_slint_thread() {
            warn!("failed to start Slint {label} thread: {err}");
        }
        return;
    }
    enqueue_ui_cmd(cmd);
}

fn dispatch_or_start_res(cmd: UiCmd) -> Result<(), PlatformError> {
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
        if can_run_inline_on_slint_thread() {
            hide_banner_on_slint_thread();
        } else if was_visible {
            enqueue_ui_cmd(UiCmd::HideBanner);
        }
    }
    was_visible
}

pub fn show_countdown(remaining: u32, center: rustpin_core::PhysicalPoint) {
    dispatch_or_start(UiCmd::ShowCountdown { remaining, center }, "countdown");
}

pub fn hide_countdown() {
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::HideCountdown);
    }
}

pub fn show_toast_card(req: ToastRequest) {
    dispatch_or_start(UiCmd::ShowToast(req), "toast");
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
    if let Err(err) = dispatch_or_start_res(UiCmd::OpenTranslate(Box::new(req))) {
        TRANSLATE_ACTIVE_COUNT.fetch_sub(1, Ordering::Relaxed);
        return Err(err);
    }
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
    dispatch_or_start(UiCmd::ToggleClipboardPopup, "clipboard popup");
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
    dispatch_or_start(
        UiCmd::OpenQuickTranslate {
            config: Box::new(config),
            prefill_text,
        },
        "quick translate",
    );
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
    dispatch_or_start(UiCmd::ShowRecordResult(Box::new(result)), "record result");
}

pub(crate) fn spawn_pin_window(
    id: u64,
    frame: rustpin_core::CapturedFrame,
    prefs: crate::pin::PinPrefs,
) -> Result<(), PlatformError> {
    dispatch_or_start_res(UiCmd::SpawnPin { id, frame, prefs })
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

pub(crate) fn set_pins_topmost_suspended(suspend: bool) {
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        return;
    }
    if can_run_inline_on_slint_thread() {
        super::hosts::pin::set_pins_topmost_suspended_on_slint_thread(suspend);
    } else {
        enqueue_ui_cmd(UiCmd::SetPinsTopmostSuspended(suspend));
    }
}

pub(crate) fn show_record_bar(snap: crate::record_ui::RecordBarSnapshot) {
    if can_run_inline_on_slint_thread() {
        show_record_bar_on_slint_thread(snap);
        return;
    }
    dispatch_or_start(UiCmd::ShowRecordBar(Box::new(snap)), "record bar");
}

pub(crate) fn hide_record_bar() {
    if can_run_inline_on_slint_thread() {
        hide_record_bar_on_slint_thread();
        return;
    }
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::HideRecordBar);
    }
}

pub(crate) fn raise_record_bar_topmost() {
    if can_run_inline_on_slint_thread() {
        raise_record_bar_topmost_on_slint_thread();
        return;
    }
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::RaiseRecordBarTopmost);
    }
}

pub(crate) fn show_stitch_bar(snap: crate::stitch_ui::StitchBarSnapshot) {
    if can_run_inline_on_slint_thread() {
        show_stitch_bar_on_slint_thread(snap);
        return;
    }
    dispatch_or_start(UiCmd::ShowStitchBar(Box::new(snap)), "stitch bar");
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
    dispatch_or_start_res(UiCmd::OpenImageEditor(Some(frame)))
}

pub(crate) fn open_empty_image_editor() -> Result<(), PlatformError> {
    dispatch_or_start_res(UiCmd::OpenImageEditor(None))
}

pub(crate) fn open_overlay(
    shared: std::sync::Arc<std::sync::Mutex<crate::overlay::OverlayShared>>,
) -> Result<(), PlatformError> {
    if can_run_inline_on_slint_thread() {
        open_overlay_on_slint_thread(shared);
        return Ok(());
    }
    dispatch_or_start_res(UiCmd::OpenOverlay(shared))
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
    dispatch_or_start(
        UiCmd::ShowHollowFrame {
            id,
            rect,
            color,
            initially_cloaked,
        },
        "hollow frame",
    );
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
    dispatch_or_start(UiCmd::ShowHudOverlay { rect, premul_bgra }, "hud overlay");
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
    open_window_inner(
        current,
        initial_tab,
        history_category,
        false,
        false,
        on_saved,
    )
}

pub fn open_window_about(
    current: &AppConfig,
    _active_hotkeys: ActiveHotkeys,
    auto_start_update: bool,
    open_update_details: bool,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    open_window_inner(
        current,
        crate::settings_ui::TAB_ABOUT,
        None,
        auto_start_update,
        open_update_details,
        on_saved,
    )
}

fn open_window_inner(
    current: &AppConfig,
    initial_tab: i32,
    history_category: Option<crate::history::HistoryCategory>,
    auto_start_update: bool,
    open_update_details: bool,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    SAVE_CALLBACK.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(on_saved));
    });

    IS_OPEN.store(true, Ordering::SeqCst);
    let cmd = UiCmd::Open {
        cfg: Box::new(current.clone()),
        tab: initial_tab,
        history_category,
        auto_start_update,
        open_update_details,
    };
    if let Err(err) = dispatch_or_start_res(cmd) {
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
        select_slint_backend();
        let mut overlay_pool = Vec::new();
        if let Some(pooled) = PooledOverlayWindow::create_prewarmed() {
            overlay_pool.push(pooled);
        }
        *slot.borrow_mut() = Some(SlintUiCtx {
            win: None,
            settings_visible: false,
            settings_notice_timer: slint::Timer::default(),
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
            pin_dock_bars: HashMap::new(),
            pin_dock_preview: None,
            pin_dock_hide_timer: slint::Timer::default(),
            pin_dock_bar_hovered: false,
            pin_dock_preview_hovered: false,
            pin_dock_snap_monitor: None,
            pin_menu_win: None,
            pin_menu_hwnd: None,
            pin_menu_shown: false,
            pin_menu_anchor: (0, 0),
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
