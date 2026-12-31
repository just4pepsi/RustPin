//! 设置中心快捷键录制、恢复默认、版本更新与外链回调绑定。

use std::cell::RefCell;
use std::rc::Rc;

use std::sync::atomic::Ordering;
use std::thread;

use rustpin_platform::{start_hotkey_capture, HotkeyCaptureEvent};
use slint::{Color, ComponentHandle};
use tracing::warn;

use crate::config::{
    apply_auto_start, reset_global_shortcuts, reset_system_shortcuts, set_shortcut_value, AppConfig,
};
use crate::updater::{
    cached_available_update, check_latest_release, download_and_install,
    sync_cached_from_check_result, AvailableUpdate, UpdateSourcePref,
};

use super::super::window::{apply_captured_hotkey_event, stop_hotkey_recording_state};
use crate::settings_ui::bridge::{
    controller_bus, request_save, send_ui_cmd, ControllerMsg, SettingsWindow, UiCmd, FEEDBACK_URL,
    ISSUES_URL, RECORDING_HOTKEY, REPO_URL, SLINT_CTX, UPDATE_BUSY,
};
use crate::settings_ui::settings::settings_helpers::{
    apply_config_to_ui, open_url, read_settings_window_pos, slint_key_to_vk, sync_shortcuts_to_ui,
};

pub(in crate::settings_ui::settings) fn bind_shortcuts_and_update_callbacks(
    win: &SettingsWindow,
    state: &Rc<RefCell<AppConfig>>,
    reset_confirm: &Rc<RefCell<bool>>,
) {
    // 快捷键录制（支持键盘组合、功能键、鼠标中键/侧键/宏键）/ 清空 / 恢复当前页默认
    {
        let win_weak = win.as_weak();
        win.on_start_hotkey_record(move |target| {
            RECORDING_HOTKEY.store(true, Ordering::SeqCst);
            let guard = start_hotkey_capture(|ev| {
                send_ui_cmd(UiCmd::HotkeyCaptured(ev));
            });
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow_mut().as_mut() {
                    ctx.hotkey_capture_guard = Some(guard);
                }
            });
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target(target);
                w.set_notice_text("".into());
                w.set_notice_is_error(false);
            }
        });
    }
    {
        let win_weak = win.as_weak();
        win.on_cancel_hotkey_record(move || {
            stop_hotkey_recording_state();
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target("".into());
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_clear_hotkey(move |target| {
            let mut cfg = st.borrow_mut();
            if !set_shortcut_value(&mut cfg, target.as_str(), String::new()) {
                return;
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                sync_shortcuts_to_ui(&w, &cloned);
                w.set_notice_text("已清空快捷键".into());
                w.set_notice_is_error(false);
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_hotkey_key_captured(move |key_text, ctrl, alt, shift| {
            // Windows 平台由 Raw Input 统一接管键盘与鼠标录制，此处仅作为非 Windows 兜底。
            if cfg!(target_os = "windows") {
                return;
            }
            let Some(vk) = slint_key_to_vk(key_text.as_str()) else {
                return;
            };
            if let Some(w) = win_weak.upgrade() {
                apply_captured_hotkey_event(
                    &w,
                    &st,
                    HotkeyCaptureEvent::Key {
                        vk: vk as u16,
                        ctrl,
                        alt,
                        shift,
                    },
                );
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_reset_shortcuts_tab(move |tab_idx| {
            stop_hotkey_recording_state();
            let mut cfg = st.borrow_mut();
            let label = if tab_idx == 1 {
                reset_system_shortcuts(&mut cfg);
                "已恢复系统快捷键默认设置"
            } else {
                reset_global_shortcuts(&mut cfg);
                "已恢复全局快捷键默认设置"
            };
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target("".into());
                sync_shortcuts_to_ui(&w, &cloned);
                w.set_notice_text(label.into());
                w.set_notice_is_error(false);
            }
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
            let had_auto_start = st.borrow().auto_start;
            let defaults = AppConfig::default();
            if had_auto_start {
                if let Err(err) = apply_auto_start(false, false) {
                    warn!("failed to clear auto-start while resetting defaults: {err}");
                }
            }
            *st.borrow_mut() = defaults.clone();
            request_save(defaults.clone());
            // 记录点击恢复默认时的窗口位置：若用户未再手动拖动就关闭，不覆写已清空的默认居中设置。
            let pos_on_reset = win_weak
                .upgrade()
                .and_then(|w| read_settings_window_pos(&w));
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow_mut().as_mut() {
                    ctx.settings_unchanged_pos = pos_on_reset;
                }
            });
            controller_bus::send(ControllerMsg::SaveSettingsWindowPos(None));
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
            if let Some(w) = win_weak.upgrade() {
                if cached_available_update().is_some() {
                    start_update_download_for_win(&w);
                    return;
                }
            }
            if UPDATE_BUSY.swap(true, Ordering::SeqCst) {
                return;
            }
            let pref = UpdateSourcePref::from_key(&st.borrow().update_source);
            if let Some(w) = win_weak.upgrade() {
                w.set_update_busy(true);
                w.set_update_downloading(false);
                w.set_update_failed(false);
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

    // 跳过当前新版本（同步持久化 skipped_version 并关闭托盘/侧栏角标）
    {
        let win_weak = win.as_weak();
        win.on_skip_update_clicked(move || {
            controller_bus::send(ControllerMsg::SkipAvailableUpdate);
            if let Some(w) = win_weak.upgrade() {
                w.set_update_ready_to_install(false);
                w.set_update_failed(false);
                w.set_update_latest_version("".into());
                w.set_update_pub_date("".into());
                w.set_update_source_label("".into());
                w.set_update_notes_text("".into());
                w.set_update_button_label("检查更新".into());
                w.set_update_status_text("已跳过此版本提醒，可随时手动检查更新".into());
                w.set_update_status_color(Color::from_rgb_u8(0x64, 0x74, 0x8B));
                w.set_has_update_badge(false);
            }
        });
    }

    // 打开当前新版本发布页（失败时降级浏览器手动下载；无缓存时按当前更新源打开列表页）
    {
        let st = state.clone();
        win.on_open_update_release_page(move || {
            if let Some(info) = cached_available_update() {
                open_url(&info.url);
            } else {
                let url =
                    UpdateSourcePref::from_key(&st.borrow().update_source).releases_list_url();
                open_url(&url);
            }
        });
    }

    // 下载失败后一键切换更新源（CNB ↔ GitHub）并重新检查更新
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_switch_update_source_and_retry(move || {
            if UPDATE_BUSY.swap(true, Ordering::SeqCst) {
                return;
            }
            let next_source = if st.borrow().update_source == "github" {
                "cnb"
            } else {
                "github"
            };
            let next_idx = if next_source == "github" { 1 } else { 0 };
            let cloned = {
                let mut cfg = st.borrow_mut();
                cfg.update_source = next_source.into();
                cfg.update_etag.clear();
                cfg.clone()
            };
            request_save(cloned);
            crate::updater::set_cached_available_update(None);
            let pref = UpdateSourcePref::from_key(next_source);
            if let Some(w) = win_weak.upgrade() {
                w.set_update_source_index(next_idx);
                w.set_update_busy(true);
                w.set_update_downloading(false);
                w.set_update_failed(false);
                w.set_update_ready_to_install(false);
                w.set_update_button_label("检查中…".into());
                w.set_update_status_text("已切换更新源，正在重新检查…".into());
                w.set_update_status_color(Color::from_rgb_u8(0x25, 0x89, 0xFF));
            }
            thread::spawn(move || {
                let check = check_latest_release(pref);
                sync_cached_from_check_result(&check.result);
                send_ui_cmd(UiCmd::UpdateChecked(check.result));
            });
        });
    }

    // 外部链接（更新日志跟随当前选择的更新源）
    {
        let st = state.clone();
        win.on_open_external_link(move |kind| match kind.as_str() {
            "issues" => open_url(ISSUES_URL),
            "releases" => {
                let url =
                    UpdateSourcePref::from_key(&st.borrow().update_source).releases_list_url();
                open_url(&url);
            }
            "feedback" => open_url(FEEDBACK_URL),
            _ => open_url(REPO_URL),
        });
    }
}

/// 在 Slint 线程上立即启动当前缓存新版本的下载与热更新安装流程。
pub(in crate::settings_ui) fn start_update_download_for_win(win: &SettingsWindow) {
    let Some(AvailableUpdate {
        latest,
        source,
        download_url,
        sha256,
        ..
    }) = cached_available_update()
    else {
        return;
    };
    if UPDATE_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    win.set_update_busy(true);
    win.set_update_downloading(true);
    win.set_update_failed(false);
    win.set_update_progress(0.0);
    win.set_update_progress_text("准备下载…".into());
    win.set_update_button_label("正在更新…".into());
    win.set_update_status_text(format!("正在下载 {latest}…").into());
    win.set_update_status_color(Color::from_rgb_u8(0x25, 0x89, 0xFF));
    thread::spawn(move || {
        let res = download_and_install(
            &latest,
            source,
            download_url.as_deref(),
            sha256.as_deref(),
            &mut |progress| {
                send_ui_cmd(UiCmd::UpdateDownloadProgress(progress));
            },
        );
        send_ui_cmd(UiCmd::UpdateInstallDone(res));
    });
}
