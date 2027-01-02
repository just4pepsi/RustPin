//! Slint 线程指令消费与设置中心状态分发。

use std::sync::atomic::Ordering;

use slint::{Color, ComponentHandle};
use tracing::{error, info};

use super::{
    apply_window_app_icon, apply_window_dark_titlebar, pending_ui_cmds, request_save,
    schedule_apply_settings_window_chrome, sync_palette, sync_toolbar_spec, Palette, ToolbarSpec,
    UiCmd, BANNER_VISIBLE, DETECT_OCR_BUSY, HISTORY_OPEN, IS_OPEN, PP_OCR_DOWNLOADING,
    RECORDING_HOTKEY, SLINT_CTX, UPDATE_BUSY,
};
use crate::controller_bus::{self, ControllerMsg};
use crate::settings_ui::hosts::bars::{
    hide_record_bar_on_slint_thread, hide_stitch_bar_on_slint_thread,
    raise_record_bar_topmost_on_slint_thread, show_record_bar_on_slint_thread,
    show_stitch_bar_on_slint_thread, show_stitch_preview_on_slint_thread,
};
use crate::settings_ui::hosts::clipboard_popup::{
    refresh_clipboard_popup_if_open_on_slint_thread, refresh_clipboard_popup_theme_on_slint_thread,
    toggle_clipboard_popup_on_slint_thread,
};
use crate::settings_ui::hosts::feedback::banner::{
    apply_banner_request, hide_banner_on_slint_thread, hide_countdown_on_slint_thread,
    show_countdown_on_slint_thread, update_banner_delay_on_slint_thread,
};
use crate::settings_ui::hosts::feedback::hollow_frame::{
    hide_hollow_frame_on_slint_thread, set_hollow_frame_color_on_slint_thread,
    show_hollow_frame_on_slint_thread,
};
use crate::settings_ui::hosts::feedback::hud::{
    hide_hud_overlay_on_slint_thread, show_hud_overlay_on_slint_thread,
};
use crate::settings_ui::hosts::feedback::toast::{
    hide_toast_on_slint_thread, show_record_result_on_slint_thread, show_toast_on_slint_thread,
};
use crate::settings_ui::hosts::history::{
    refresh_history_on_slint_thread, select_history_category_for_win, sync_history_page_for_win,
};
use crate::settings_ui::hosts::image_editor::open_image_editor_on_slint_thread;
use crate::settings_ui::hosts::overlay::{
    close_overlay_on_slint_thread, open_overlay_on_slint_thread, wake_overlay_on_slint_thread,
};
use crate::settings_ui::hosts::pin::{
    refresh_pin_styles_on_slint_thread, replace_pin_frame_on_slint_thread,
    set_all_pins_hidden_on_slint_thread, set_pins_topmost_suspended_on_slint_thread,
    spawn_pin_on_slint_thread,
};
use crate::settings_ui::hosts::translate::ocr_window::{
    handle_translate_ocr_done, handle_translate_text_done, open_translate_on_slint_thread,
    refresh_translate_theme_on_slint_thread,
};
use crate::settings_ui::hosts::translate::quick::{
    handle_quick_translate_done, open_quick_translate_on_slint_thread,
    refresh_quick_translate_theme_on_slint_thread, sync_quick_translate_config_on_slint_thread,
};
use crate::settings_ui::settings::settings_helpers::{
    apply_config_to_ui, apply_settings_window_position, config_prefers_dark, format_bytes_mb,
};
use crate::settings_ui::settings::settings_window::{
    apply_captured_hotkey_event, ensure_settings_window,
};
use crate::settings_ui::{TAB_HISTORY, TAB_TRANSLATE};
use crate::theme;
use crate::updater::{cached_available_update, UpdateCheckResult};

/// 在常驻 Slint UI 线程内即时消费跨线程指令（由 `invoke_from_event_loop` 触发）。
pub(in crate::settings_ui) fn drain_ui_cmds() {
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
            }
            UiCmd::RefreshBannerDelay => update_banner_delay_on_slint_thread(),
            UiCmd::HideBanner => hide_banner_on_slint_thread(),
            UiCmd::ShowCountdown { remaining, center } => {
                show_countdown_on_slint_thread(remaining, center);
            }
            UiCmd::HideCountdown => hide_countdown_on_slint_thread(),
            UiCmd::ShowToast(req) => show_toast_on_slint_thread(req),
            UiCmd::HideToast => hide_toast_on_slint_thread(),
            UiCmd::RefreshHistory => refresh_history_on_slint_thread(),
            UiCmd::OpenTranslate(req) => open_translate_on_slint_thread(*req),
            UiCmd::RefreshTranslateTheme => refresh_translate_theme_on_slint_thread(),
            UiCmd::TranslateOcrDone {
                id,
                provider,
                result,
            } => handle_translate_ocr_done(id, provider, result),
            UiCmd::TranslateTextDone { id, result } => handle_translate_text_done(id, result),
            UiCmd::ToggleClipboardPopup => toggle_clipboard_popup_on_slint_thread(),
            UiCmd::RefreshClipboardPopup => refresh_clipboard_popup_if_open_on_slint_thread(),
            UiCmd::OpenQuickTranslate {
                config,
                prefill_text,
            } => open_quick_translate_on_slint_thread(*config, prefill_text),
            UiCmd::SyncQuickTranslateConfig(config) => {
                sync_quick_translate_config_on_slint_thread(*config);
            }
            UiCmd::QuickTranslateDone { turn_id, result } => {
                handle_quick_translate_done(turn_id, result);
            }
            UiCmd::ShowRecordResult(result) => show_record_result_on_slint_thread(*result),
            UiCmd::SpawnPin { id, frame, prefs } => spawn_pin_on_slint_thread(id, frame, prefs),
            UiCmd::ReplacePinFrame { id, frame } => replace_pin_frame_on_slint_thread(id, frame),
            UiCmd::RefreshPinStyles { prefs } => refresh_pin_styles_on_slint_thread(prefs),
            UiCmd::SetAllPinsHidden(hidden) => set_all_pins_hidden_on_slint_thread(hidden),
            UiCmd::SetPinsTopmostSuspended(suspend) => {
                set_pins_topmost_suspended_on_slint_thread(suspend);
            }
            UiCmd::ShowRecordBar(snap) => show_record_bar_on_slint_thread(*snap),
            UiCmd::RaiseRecordBarTopmost => raise_record_bar_topmost_on_slint_thread(),
            UiCmd::HideRecordBar => hide_record_bar_on_slint_thread(),
            UiCmd::ShowStitchBar(snap) => show_stitch_bar_on_slint_thread(*snap),
            UiCmd::ShowStitchPreview(snap) => show_stitch_preview_on_slint_thread(*snap),
            UiCmd::OpenImageEditor(frame) => open_image_editor_on_slint_thread(frame),
            UiCmd::OpenOverlay(shared) => open_overlay_on_slint_thread(shared),
            UiCmd::WakeOverlay(id) => wake_overlay_on_slint_thread(id),
            UiCmd::CloseOverlay(id) => close_overlay_on_slint_thread(id),
            UiCmd::ShowHollowFrame {
                id,
                rect,
                color,
                initially_cloaked,
            } => show_hollow_frame_on_slint_thread(id, rect, color, initially_cloaked),
            UiCmd::SetHollowFrameColor { id, color } => {
                set_hollow_frame_color_on_slint_thread(id, color);
            }
            UiCmd::HideHollowFrame(id) => hide_hollow_frame_on_slint_thread(id),
            UiCmd::ShowHudOverlay { rect, premul_bgra } => {
                show_hud_overlay_on_slint_thread(rect, premul_bgra);
            }
            UiCmd::HideHudOverlay => hide_hud_overlay_on_slint_thread(),
            UiCmd::HideStitchBar => hide_stitch_bar_on_slint_thread(),
            UiCmd::Open {
                cfg,
                tab,
                history_category,
                auto_start_update,
                open_update_details,
            } => handle_open_settings(
                *cfg,
                tab,
                history_category,
                auto_start_update,
                open_update_details,
            ),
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
            }
            other => dispatch_settings_cmd(other),
        }
    }
}

fn handle_open_settings(
    cfg: crate::config::AppConfig,
    tab: i32,
    history_category: Option<crate::history::HistoryCategory>,
    auto_start_update: bool,
    open_update_details: bool,
) {
    let exists = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.win.as_ref()?.upgrade())
            .is_some()
    });
    if !exists {
        match ensure_settings_window(cfg, tab) {
            Ok(w) => {
                if tab == TAB_HISTORY {
                    if let Some(cat) = history_category {
                        select_history_category_for_win(&w, cat, true);
                    }
                } else if tab == TAB_TRANSLATE {
                    w.set_trans_sub_tab_index(0);
                } else if tab == crate::settings_ui::TAB_ABOUT {
                    if auto_start_update {
                        crate::settings_ui::settings::callbacks::start_update_download_for_win(&w);
                    } else if open_update_details && w.get_update_ready_to_install() {
                        w.set_update_details_open(true);
                    }
                }
            }
            Err(err) => {
                error!("Slint 设置中心创建失败: {err}");
                IS_OPEN.store(false, Ordering::SeqCst);
            }
        }
        return;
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
        *ctx.state.borrow_mut() = cfg.clone();
        w.set_active_tab(tab);
        if tab == TAB_TRANSLATE {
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
            let applied = apply_settings_window_position(&w, cfg.settings_window_pos, true);
            ctx.settings_unchanged_pos =
                applied.and_then(|(pos, fallback)| fallback.then_some(pos));
        }
        let is_hist = tab == TAB_HISTORY;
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
        schedule_apply_settings_window_chrome(0);
        ctx.settings_visible = true;
        IS_OPEN.store(true, Ordering::SeqCst);
        if tab == crate::settings_ui::TAB_ABOUT && auto_start_update {
            w.set_update_details_open(false);
            crate::settings_ui::settings::callbacks::start_update_download_for_win(&w);
        } else {
            w.set_update_details_open(
                tab == crate::settings_ui::TAB_ABOUT
                    && open_update_details
                    && w.get_update_ready_to_install(),
            );
        }
    });
    if tab == TAB_HISTORY {
        let win = SLINT_CTX.with(|slot| {
            slot.borrow()
                .as_ref()
                .and_then(|ctx| ctx.win.as_ref()?.upgrade())
        });
        if let Some(w) = win {
            sync_history_page_for_win(&w, true);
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
            slint::Timer::single_shot(std::time::Duration::ZERO, || {
                crate::settings_ui::hosts::pin::refresh_all_dock_bars_theme_on_slint_thread();
            });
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
            UiCmd::RefreshTheme => {
                let cfg_snapshot = st_timer.borrow().clone();
                let dark = config_prefers_dark(&cfg_snapshot);
                w.set_dark_mode(dark);
                sync_palette(&w.global::<Palette>());
                sync_toolbar_spec(&w.global::<ToolbarSpec>());
                apply_window_dark_titlebar(w.window(), dark);
                crate::settings_ui::settings::sync::sync_app_icon_previews_to_ui(&w, &cfg_snapshot);
                crate::settings_ui::bridge::refresh_all_window_icons_on_slint_thread(
                    &cfg_snapshot.app_icon,
                );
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
                crate::settings_ui::bridge::show_settings_notice(&w, text, is_error);
            }
            UiCmd::UpdateChecked(res) => {
                UPDATE_BUSY.store(false, Ordering::SeqCst);
                w.set_update_busy(false);
                w.set_update_downloading(false);
                w.set_update_failed(false);
                w.set_update_button_label("检查更新".into());
                w.set_update_ready_to_install(false);
                match res {
                    UpdateCheckResult::UpdateAvailable {
                        latest,
                        source,
                        pub_date,
                        notes,
                        ..
                    } => {
                        let notes_lines =
                            crate::updater::format_release_notes_lines(notes.as_deref(), 20);
                        let notes_text = notes_lines
                            .iter()
                            .map(|l| format!("• {l}"))
                            .collect::<Vec<_>>()
                            .join("\n");
                        w.set_update_status_text(
                            format!("发现新版本 {latest}（{}）", source.label()).into(),
                        );
                        w.set_update_status_color(Color::from_rgb_u8(0x25, 0x89, 0xFF));
                        w.set_update_latest_version(latest.clone().into());
                        w.set_update_pub_date(pub_date.unwrap_or_default().into());
                        w.set_update_source_label(source.label().into());
                        w.set_update_notes_text(notes_text.into());
                        w.set_update_ready_to_install(true);
                        w.set_update_button_label(format!("立即更新 {latest}").into());
                        w.set_has_update_badge(true);
                        info!("发现新版本: {latest}");
                    }
                    UpdateCheckResult::UpToDate { current, .. } => {
                        w.set_update_status_text(format!("已是最新版本 {current}").into());
                        w.set_update_status_color(Color::from_rgb_u8(0x22, 0xC5, 0x5E));
                        w.set_update_latest_version("".into());
                        w.set_update_pub_date("".into());
                        w.set_update_source_label("".into());
                        w.set_update_notes_text("".into());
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
                        w.set_update_failed(false);
                        w.set_update_progress(1.0);
                        w.set_update_progress_text("校验完成，正在重启…".into());
                        w.set_update_status_text("更新已就绪，即将自动重启".into());
                        w.set_update_status_color(Color::from_rgb_u8(0x22, 0xC5, 0x5E));
                        std::process::exit(0);
                    }
                    Err(err) => {
                        w.set_update_downloading(false);
                        w.set_update_failed(true);
                        w.set_update_button_label("重试更新".into());
                        w.set_update_status_text(err.into());
                        w.set_update_status_color(Color::from_rgb_u8(0xF5, 0x9E, 0x0B));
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
                    crate::settings_ui::bridge::show_settings_notice(
                        &w,
                        "已自动填充检测路径",
                        false,
                    );
                } else {
                    crate::settings_ui::bridge::show_settings_notice(
                        &w,
                        "未检测到本地 OCR 组件，请手动选择",
                        true,
                    );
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
                        crate::settings_ui::bridge::show_settings_notice(
                            &w,
                            "离线 OCR 模型下载完成",
                            false,
                        );
                    }
                    Err(err) => {
                        w.set_pp_ocr_ready(false);
                        w.set_pp_ocr_status(format!("模型下载失败：{err}").into());
                        crate::settings_ui::bridge::show_settings_notice(
                            &w,
                            "离线 OCR 模型下载失败",
                            true,
                        );
                    }
                }
            }
            UiCmd::AiTestDone(res) => {
                w.set_ai_test_busy(false);
                match res {
                    Ok(msg) => {
                        w.set_ai_test_status(msg.into());
                        crate::settings_ui::bridge::show_settings_notice(
                            &w,
                            "AI 连接测试成功",
                            false,
                        );
                    }
                    Err(msg) => {
                        w.set_ai_test_status(msg.into());
                        crate::settings_ui::bridge::show_settings_notice(
                            &w,
                            "AI 连接测试失败",
                            true,
                        );
                    }
                }
            }
            UiCmd::TransTestDone(res) => {
                w.set_trans_test_busy(false);
                match res {
                    Ok(msg) => {
                        w.set_trans_test_ok(true);
                        w.set_trans_test_status(msg.into());
                        crate::settings_ui::bridge::show_settings_notice(
                            &w,
                            "翻译连接测试成功",
                            false,
                        );
                    }
                    Err(msg) => {
                        w.set_trans_test_ok(false);
                        w.set_trans_test_status(msg.into());
                        crate::settings_ui::bridge::show_settings_notice(
                            &w,
                            "翻译连接测试失败",
                            true,
                        );
                    }
                }
            }
            _ => {}
        }
    });
}
