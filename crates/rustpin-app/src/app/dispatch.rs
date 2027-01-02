//! 主线程事件分发：`controller_bus` 消息与热键/托盘 `AppEvent` 处理。

use std::time::{Duration, Instant};

use rustpin_platform::{write_text_to_clipboard, TrayIcon, TrayMenuState, WindowHandle};
use tracing::{error, info, warn};

use super::capture::{complete_capture_on_main_thread, open_save_directory};
use super::{
    maybe_notify_cached_update, on_clipboard_debounce_timer, with_controller, with_controller_mut,
    AppController, CLIPBOARD_DEBOUNCE_DELAY,
};
use crate::app_events::{self, AppEvent};
use crate::config::AppConfig;
use crate::controller_bus::{self, ControllerMsg};
use crate::{
    history_ui, image_editor, memory, pin, record_result, record_ui, settings_ui, stitch_ui, theme,
    toast, translate_ui, update_schedule, updater,
};

static TRAY_MENU_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn is_tray_menu_open() -> bool {
    TRAY_MENU_OPEN.load(std::sync::atomic::Ordering::SeqCst)
}

struct TrayMenuGuard;

impl TrayMenuGuard {
    fn enter() -> Self {
        TRAY_MENU_OPEN.store(true, std::sync::atomic::Ordering::SeqCst);
        Self
    }
}

impl Drop for TrayMenuGuard {
    fn drop(&mut self) {
        TRAY_MENU_OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

pub(super) fn drain_controller_bus() {
    for msg in controller_bus::drain() {
        dispatch_controller_msg(msg);
    }
}

/// 统一处理来自 [`controller_bus`] 的强类型跨平台消息（在进程主线程执行）。
fn dispatch_controller_msg(msg: ControllerMsg) {
    match msg {
        ControllerMsg::AppEvent(event) => dispatch_app_event(event),
        ControllerMsg::TrayLeftClick => {
            with_controller_mut(AppController::start_capture);
        }
        ControllerMsg::TrayRightClick => {
            // 先释放 CONTROLLER 借用再弹出模态右键菜单，避免嵌套消息循环重入借用冲突。
            let snapshot = with_controller(|c| {
                (
                    c.owner,
                    c.capture_summary_label(),
                    c.active_hotkeys(),
                    c.config.recent_colors.clone(),
                    c.visible_available_update(),
                )
            });
            if let Some((owner, capture_summary, active, colors, available_tag)) = snapshot {
                let _guard = TrayMenuGuard::enter();
                TrayIcon::show_context_menu(
                    owner,
                    &TrayMenuState {
                        capture_hotkey: &capture_summary,
                        quick_copy_hotkey: active.quick_copy.as_deref(),
                        record_hotkey: active.record.as_deref(),
                        pin_hotkey: active.pin.as_deref(),
                        toggle_pins_hotkey: active.toggle_pins.as_deref(),
                        pins_hidden: pin::are_pins_hidden(),
                        recent_colors: &colors,
                        available_update: available_tag.as_deref(),
                    },
                );
            }
        }
        ControllerMsg::HotkeyPressed(id) => {
            if settings_ui::is_recording_hotkey() {
                return;
            }
            if id == record_ui::HOTKEY_ESC_RECORD && record_ui::is_active() {
                record_ui::handle_esc_hotkey();
                return;
            }
            if record_ui::is_active() && record_ui::handle_session_hotkey(id) {
                return;
            }
            if id == stitch_ui::HOTKEY_ESC_STITCH && stitch_ui::is_active() {
                stitch_ui::handle_esc_hotkey();
                return;
            }
            if id == rustpin_platform::HOTKEY_DELAYED_CAPTURE_ID {
                let secs = with_controller(|c| c.config.delayed_capture_secs).unwrap_or(3);
                dispatch_app_event(AppEvent::DelayedCapture(secs));
                return;
            }
            if let Some(event) = app_events::hotkey_id_to_event(id) {
                dispatch_app_event(event);
            }
        }
        ControllerMsg::HotkeyPressedWithSnapshot {
            id,
            monitors,
            snapshot,
        } => {
            if settings_ui::is_recording_hotkey() {
                return;
            }
            match id {
                rustpin_platform::HOTKEY_CAPTURE_ID => {
                    with_controller_mut(|c| {
                        c.start_overlay_with_snapshot(monitors, snapshot, false, false);
                    });
                }
                rustpin_platform::HOTKEY_QUICK_COPY_ID => {
                    with_controller_mut(|c| {
                        c.start_overlay_with_snapshot(monitors, snapshot, true, false);
                    });
                }
                rustpin_platform::HOTKEY_RECORD_ID => {
                    with_controller_mut(|c| {
                        if record_ui::is_active() {
                            toast::show_pill_error("当前正在录屏，请先结束当前录制".into());
                        } else {
                            c.start_overlay_with_snapshot(monitors, snapshot, false, true);
                        }
                    });
                }
                rustpin_platform::HOTKEY_FULLSCREEN_ID => {
                    with_controller_mut(|c| {
                        c.capture_fullscreen_with_snapshot(monitors, snapshot);
                    });
                }
                _ => {
                    if let Some(event) = app_events::hotkey_id_to_event(id) {
                        dispatch_app_event(event);
                    }
                }
            }
        }
        ControllerMsg::SystemThemeChanged => {
            if let Some(mode) = with_controller(|c| c.config.theme_mode.clone()) {
                if theme::apply_theme_mode(&mode) {
                    with_controller_mut(|c| {
                        c.tray_check_timer.stop();
                        c.tray_check_active = false;
                        let has_update = c.visible_available_update().is_some();
                        c.last_tray_update_badge = has_update;
                        crate::app_icon::apply_tray_icon_with_badge(
                            &mut c.tray,
                            &c.config.app_icon,
                            has_update,
                        );
                    });
                    history_ui::refresh_theme_if_open();
                    translate_ui::refresh_theme_if_open();
                    settings_ui::refresh_theme_if_open();
                }
            }
        }
        ControllerMsg::SystemTimeOrPowerChanged => {
            with_controller(|c| {
                if c.config.auto_check_update {
                    c.schedule_bg_update_check(Duration::from_secs(60));
                }
            });
        }
        ControllerMsg::CaptureDone => complete_capture_on_main_thread(),
        ControllerMsg::PinAnnotate { pin_id, frame } => {
            with_controller_mut(|c| c.start_pin_annotate(pin_id, frame));
        }
        ControllerMsg::RecordBarEvent(event) => record_ui::handle_bar_event(event),
        ControllerMsg::StitchBarEvent(event) => stitch_ui::handle_bar_event(event),
        ControllerMsg::RecordFinished(mut notice) => {
            toast::hide_pill();
            match notice.saved_path.clone() {
                Some(mut path) => {
                    if notice.prompt_save_as {
                        // 在未持有 CONTROLLER 借用时弹出原生另存为对话框，避免嵌套消息循环重入。
                        let owner = with_controller(|c| c.owner).unwrap_or(WindowHandle::NONE);
                        match record_result::prompt_move_recording_as(owner, &path) {
                            Ok(Some(new_path)) => {
                                path = new_path;
                                toast::show_pill_success("录屏已另存为".into());
                            }
                            Ok(None) => {
                                toast::show_pill_success("已取消另存为，文件保存在默认目录".into());
                            }
                            Err(err) => {
                                error!("failed to save recording as: {err}");
                                toast::show_pill_error(format!("另存为失败：{err}"));
                            }
                        }
                    }
                    let thumb = notice.thumbnail.clone();
                    with_controller_mut(|c| {
                        if let Err(err) = c.history.record_video(
                            &path,
                            notice.duration_ms,
                            notice.bytes,
                            notice.frames,
                            thumb.as_ref(),
                        ) {
                            error!("failed to record video history: {err}");
                        } else {
                            history_ui::refresh_if_open();
                        }
                    });
                    record_result::show(record_result::RecordResult {
                        path,
                        duration_ms: notice.duration_ms,
                        bytes: notice.bytes,
                        frames: notice.frames,
                        dropped: notice.dropped,
                        thumbnail: notice.thumbnail.take(),
                    });
                }
                // 初始化或保存失败时没有可交互的成品，仍用右下角卡片说明原因。
                None => toast::show_toast(notice.title, notice.subtitle, None),
            }
            memory::reclaim_after_transient_close();
        }
        ControllerMsg::UpdateStateChanged => {
            with_controller_mut(AppController::refresh_tray_tooltip);
        }
        ControllerMsg::TrayFlashCheck {
            duration_ms,
            tooltip_hint,
        } => {
            with_controller_mut(|c| c.flash_tray_check(duration_ms, tooltip_hint));
        }
        ControllerMsg::SettingsApply => settings_ui::handle_apply_message(),
        ControllerMsg::SaveSettingsWindowPos(pos) => {
            with_controller_mut(|c| c.remember_settings_window_pos(pos));
        }
        ControllerMsg::HistoryPin(frame) => {
            if let Err(err) = pin::spawn_pin_window(frame) {
                error!("failed to pin history image: {err}");
            }
        }
        ControllerMsg::HistoryPinText(text) => {
            if let Err(err) = pin::spawn_text_pin(&text) {
                error!("failed to pin history text: {err}");
            }
        }
        ControllerMsg::ArchiveHistory {
            frame,
            category,
            kind,
        } => {
            with_controller_mut(|c| c.archive_capture(&frame, category, kind, false));
        }
        ControllerMsg::ArchivePreparedImage {
            prepared,
            category,
            kind,
        } => {
            with_controller_mut(|c| c.archive_prepared_image(prepared, category, kind));
        }
        ControllerMsg::SaveImageFailed(message) => {
            toast::show_pill_error(message);
        }
        ControllerMsg::QuickSaveCompleted { path } => {
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            toast::show_toast("已快速保存".into(), file_name, Some(path));
        }
        ControllerMsg::ClipboardUpdated => {
            let suppressed = with_controller_mut(|c| {
                if c.quick_translate_capturing {
                    // 划词兜底模拟 Ctrl+C 期间屏蔽剪贴板历史采集，避免临时文本与还原操作污染历史记录。
                    c.clipboard_suppress_until = Some(Instant::now() + Duration::from_millis(450));
                    return true;
                }
                if let Some(until) = c.clipboard_suppress_until {
                    if Instant::now() < until {
                        return true;
                    }
                    c.clipboard_suppress_until = None;
                }
                false
            })
            .unwrap_or(false);
            if suppressed {
                return;
            }
            with_controller(|c| {
                c.clipboard_debounce_timer.start(
                    slint::TimerMode::SingleShot,
                    CLIPBOARD_DEBOUNCE_DELAY,
                    on_clipboard_debounce_timer,
                );
            });
        }
        ControllerMsg::BgUpdateDone {
            source_key,
            started_at,
            check,
        } => {
            let outcome = with_controller_mut(|c| {
                c.update_in_flight = false;
                // 请求期间切换更新源或完成了较新的手动检查时，丢弃过期结果。
                if c.config.update_source != source_key || c.config.last_check_time > started_at {
                    return None;
                }
                c.config.record_update_check(&check, true);
                if let Err(err) = c.config.save() {
                    warn!("failed to persist update check schedule: {err}");
                }
                Some((
                    c.config.auto_check_update,
                    c.config.skipped_version.clone(),
                    c.config.clone(),
                ))
            })
            .flatten();
            let Some((enabled, ignored, config)) = outcome else {
                return;
            };
            settings_ui::sync_update_metadata(&config);
            let res = check.result;
            if !enabled {
                return;
            }
            if let updater::UpdateCheckResult::UpdateAvailable {
                ref latest, source, ..
            } = res
            {
                if update_schedule::should_suppress_version(&ignored, latest) {
                    return;
                }
                updater::sync_cached_from_check_result(&res);
                with_controller_mut(AppController::refresh_tray_tooltip);
                settings_ui::refresh_update_badge();
                info!(latest = %latest, source = source.label(), "background update available");
                maybe_notify_cached_update();
            } else {
                updater::sync_cached_from_check_result(&res);
                with_controller_mut(AppController::refresh_tray_tooltip);
                settings_ui::refresh_update_badge();
            }
        }
        ControllerMsg::OpenHistorySettings => {
            let Some((current, active)) =
                with_controller(|c| (c.config.clone(), c.active_hotkeys()))
            else {
                return;
            };
            if let Err(err) = settings_ui::open_settings_history(&current, active, move |next| {
                with_controller_mut(|c| c.apply_config(next)).unwrap_or_default()
            }) {
                error!("failed to open history tab in settings: {err}");
            }
        }
        ControllerMsg::OpenClipboardHistorySettings => {
            let Some((current, active)) =
                with_controller(|c| (c.config.clone(), c.active_hotkeys()))
            else {
                return;
            };
            if let Err(err) =
                settings_ui::open_settings_clipboard_history(&current, active, move |next| {
                    with_controller_mut(|c| c.apply_config(next)).unwrap_or_default()
                })
            {
                error!("failed to open clipboard history tab in settings: {err}");
            }
        }
        ControllerMsg::OpenTranslateSettings => {
            let Some((current, active)) =
                with_controller(|c| (c.config.clone(), c.active_hotkeys()))
            else {
                return;
            };
            if let Err(err) = settings_ui::open_settings_translate(&current, active, move |next| {
                with_controller_mut(|c| c.apply_config(next)).unwrap_or_default()
            }) {
                error!("failed to open translate tab in settings: {err}");
            }
        }
        ControllerMsg::OpenQuickTranslateText(text) => {
            if let Some(trans_cfg) = with_controller(|c| c.config.to_translation_config()) {
                settings_ui::open_quick_translate(trans_cfg, Some(text));
            }
        }
        ControllerMsg::QuickTranslateSelectionCaptured(selected) => {
            let trans_cfg = with_controller_mut(|c| {
                c.quick_translate_capturing = false;
                if c.clipboard_suppress_until.is_some() {
                    // 延长短暂宽限期，确保静默还原剪贴板触发的异步 WM_CLIPBOARDUPDATE 也被屏蔽。
                    c.clipboard_suppress_until = Some(Instant::now() + Duration::from_millis(350));
                }
                c.config.to_translation_config()
            });
            if let Some(trans_cfg) = trans_cfg {
                settings_ui::open_quick_translate(trans_cfg, selected);
            }
        }
        ControllerMsg::OpenUpdateSettings => {
            dispatch_app_event(AppEvent::OpenUpdateSettings);
        }
        ControllerMsg::OpenUpdateDetails => {
            let Some((current, active)) =
                with_controller(|c| (c.config.clone(), c.active_hotkeys()))
            else {
                return;
            };
            if let Err(err) =
                settings_ui::open_settings_about_details(&current, active, move |next| {
                    with_controller_mut(|c| c.apply_config(next)).unwrap_or_default()
                })
            {
                error!("failed to open settings update details: {err}");
            }
        }
        ControllerMsg::OpenUpdateAndStart => {
            let Some((current, active)) =
                with_controller(|c| (c.config.clone(), c.active_hotkeys()))
            else {
                return;
            };
            if let Err(err) =
                settings_ui::open_settings_about(&current, active, true, move |next| {
                    with_controller_mut(|c| c.apply_config(next)).unwrap_or_default()
                })
            {
                error!("failed to open settings and start update: {err}");
            }
        }
        ControllerMsg::SkipAvailableUpdate => {
            dispatch_app_event(AppEvent::IgnoreUpdate);
        }
        ControllerMsg::SnoozeAvailableUpdate => {
            if let Some(info) = updater::cached_available_update() {
                with_controller_mut(|c| {
                    let now = update_schedule::unix_now();
                    c.config.update_snoozed_version = info.latest;
                    c.config.update_snooze_until =
                        now.saturating_add(update_schedule::SNOOZE_DURATION_SECS);
                    if let Err(err) = c.config.save() {
                        warn!("failed to persist snoozed update version: {err}");
                    }
                });
            }
        }
        ControllerMsg::LocalOcrPathsUpdated(detected) => {
            let updated_cfg = with_controller_mut(|c| {
                let mut changed = false;
                if let Some(p) = detected.ocr_exe_path {
                    let s = p.to_string_lossy().into_owned();
                    if c.config.local_ocr_exe != s {
                        c.config.local_ocr_exe = s;
                        changed = true;
                    }
                }
                if let Some(p) = detected.runtime_dir {
                    let s = p.to_string_lossy().into_owned();
                    if c.config.local_ocr_dir != s {
                        c.config.local_ocr_dir = s;
                        changed = true;
                    }
                }
                if !changed {
                    return None;
                }
                if let Err(err) = c.config.save() {
                    warn!("保存自动更新的本地 OCR 路径失败: {err}");
                } else {
                    info!(
                        exe = %c.config.local_ocr_exe,
                        dir = %c.config.local_ocr_dir,
                        "已自动检测并更新本地 OCR 路径"
                    );
                }
                Some(c.config.clone())
            })
            .flatten();
            if let Some(cfg) = updated_cfg {
                if settings_ui::is_open() {
                    settings_ui::sync_update_metadata(&cfg);
                }
            }
        }
    }
}

/// 统一处理来自热键、托盘菜单与跨平台事件源的 [`AppEvent`]。
fn dispatch_app_event(event: AppEvent) {
    match event {
        AppEvent::StartCapture => {
            with_controller_mut(AppController::start_capture);
        }
        AppEvent::QuickCopyCapture => {
            with_controller_mut(AppController::trigger_quick_copy_capture);
        }
        AppEvent::DelayedCapture(seconds) => {
            with_controller_mut(|c| c.schedule_delayed_capture(seconds));
        }
        AppEvent::CaptureFullscreen => {
            with_controller_mut(AppController::capture_fullscreen);
        }
        AppEvent::RecordScreen => {
            with_controller_mut(AppController::start_record_select);
        }
        AppEvent::DemoCanvas => {
            with_controller_mut(AppController::start_demo_canvas);
        }
        AppEvent::OpenImageEditor => {
            if let Err(err) = image_editor::open_empty_image_editor() {
                error!("failed to open image editor: {err}");
            }
        }
        AppEvent::PinClipboard => {
            // 若当前截图会话存在选区，则优先贴图选区；否则贴图剪贴板内容。
            let pinned_selection = with_controller(|c| {
                c.overlay
                    .as_ref()
                    .is_some_and(crate::overlay::ActiveOverlay::confirm_pin_if_selected)
            })
            .unwrap_or(false);
            if !pinned_selection {
                if let Err(err) = pin::pin_from_clipboard() {
                    error!("failed to pin clipboard: {err}");
                }
            }
        }
        AppEvent::TogglePinsVisibility => {
            let _ = pin::toggle_all_pins_visibility();
        }
        AppEvent::RestoreLastPin => {
            if let Err(err) = pin::restore_last_pin() {
                error!("failed to restore closed pin: {err}");
            }
        }
        AppEvent::CopyRecentColor(idx) => {
            let color = with_controller(|c| c.config.recent_colors.get(idx).cloned()).flatten();
            if let Some(color) = color {
                if let Err(err) = write_text_to_clipboard(&color) {
                    error!("failed to copy recent color: {err}");
                }
            }
        }
        AppEvent::OpenHistory => {
            if let Err(err) = history_ui::open_history_window() {
                error!("failed to open history window: {err}");
            }
        }
        AppEvent::OpenClipboardPopup => {
            settings_ui::toggle_clipboard_popup();
        }
        AppEvent::OpenQuickTranslate => {
            let started = with_controller_mut(|c| {
                if c.quick_translate_capturing {
                    return false;
                }
                c.quick_translate_capturing = true;
                true
            })
            .unwrap_or(false);
            if !started {
                return;
            }
            // 在后台线程抓取当前前台窗口划选文本（UIA 优先 + 静默 Ctrl+C 兜底），避免阻塞主事件循环。
            std::thread::spawn(|| {
                let selected = rustpin_platform::capture_selected_text();
                controller_bus::send(ControllerMsg::QuickTranslateSelectionCaptured(selected));
            });
        }
        AppEvent::OpenSaveDir => {
            let dir = with_controller(|c| record_ui::record_output_dir(&c.config))
                .unwrap_or_else(AppConfig::pictures_dir);
            open_save_directory(&dir);
        }
        AppEvent::OpenSettings => {
            let Some((current, active)) =
                with_controller(|c| (c.config.clone(), c.active_hotkeys()))
            else {
                return;
            };
            if let Err(err) = settings_ui::open_settings_window(&current, active, move |next| {
                with_controller_mut(|c| c.apply_config(next)).unwrap_or_default()
            }) {
                error!("failed to open settings window: {err}");
            }
        }
        AppEvent::OpenUpdateSettings => {
            let Some((current, active)) =
                with_controller(|c| (c.config.clone(), c.active_hotkeys()))
            else {
                return;
            };
            let auto_start = updater::cached_available_update().is_some();
            if let Err(err) =
                settings_ui::open_settings_about(&current, active, auto_start, move |next| {
                    with_controller_mut(|c| c.apply_config(next)).unwrap_or_default()
                })
            {
                error!("failed to open settings for update: {err}");
            }
        }
        AppEvent::IgnoreUpdate => {
            if let Some(info) = updater::cached_available_update() {
                let external = with_controller_mut(|c| {
                    c.config.ignored_update_version = info.latest;
                    c.config.skipped_version = c.config.ignored_update_version.clone();
                    if let Err(err) = c.config.save() {
                        warn!("failed to persist ignored update version: {err}");
                    }
                    updater::set_cached_available_update(None);
                    toast::close_toast();
                    c.refresh_tray_tooltip();
                    (
                        c.config.auto_check_update,
                        c.config.ignored_update_version.clone(),
                    )
                });
                if let Some((auto_check, ignored)) = external {
                    settings_ui::sync_external_update_prefs(auto_check, &ignored);
                }
            }
        }
        AppEvent::DisableUpdateNotify => {
            let ignored = with_controller_mut(|c| {
                c.config.auto_check_update = false;
                c.config.update_check_interval = "manual".into();
                if let Err(err) = c.config.save() {
                    warn!("failed to persist auto_check_update=false: {err}");
                }
                c.bg_update_timer.stop();
                updater::set_cached_available_update(None);
                toast::close_toast();
                c.refresh_tray_tooltip();
                c.config.ignored_update_version.clone()
            });
            if let Some(ignored) = ignored {
                settings_ui::sync_external_update_prefs(false, &ignored);
            }
        }
        AppEvent::Exit => {
            if let Some(pos) = settings_ui::current_window_pos_for_persist() {
                with_controller_mut(|c| c.remember_settings_window_pos(pos));
            }
            settings_ui::quit_event_loop();
        }
    }
}
