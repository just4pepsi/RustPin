//! 设置中心主窗口（SettingsWindow）创建、装配与全局快捷键录制处理。

use std::sync::atomic::Ordering;

use rustpin_platform::{
    format_hotkey, format_mouse_hotkey, format_system_hotkey, HotkeyCaptureEvent,
};
use slint::ComponentHandle;

use crate::config::{find_shortcut_conflict, set_shortcut_value, shortcut_meta, AppConfig};

use super::callbacks::{
    bind_appearance_callbacks, bind_config_callbacks, bind_ocr_and_translate_callbacks,
    bind_shortcuts_and_update_callbacks,
};
use crate::settings_ui::bridge::{
    controller_bus, request_save, schedule_apply_settings_window_chrome, ControllerMsg,
    SettingsWindow, HISTORY_OPEN, IS_OPEN, RECORDING_HOTKEY, SLINT_CTX,
};
use crate::settings_ui::hosts::history::{bind_history_callbacks, sync_history_page_for_win};
use crate::settings_ui::settings::settings_helpers::{
    apply_config_to_ui, apply_settings_window_position, read_settings_window_pos,
    should_skip_pos_save, sync_shortcuts_to_ui,
};

pub(in crate::settings_ui) fn ensure_settings_window(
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
    let initial_saved_pos = initial_cfg.settings_window_pos;
    let initial_applied = apply_settings_window_position(&win, initial_saved_pos, false);

    let (state, reset_confirm) = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut().expect("SLINT_CTX initialized");
        *ctx.state.borrow_mut() = initial_cfg;
        ctx.win = Some(win.as_weak());
        ctx.settings_visible = true;
        ctx.settings_unchanged_pos =
            initial_applied.and_then(|(pos, fallback)| fallback.then_some(pos));
        (ctx.state.clone(), ctx.reset_confirm.clone())
    });

    // 点击关闭按钮仅隐藏窗口，保持唯一 Slint 线程存活，避免二次打开触发跨线程初始化错误。
    {
        let reset_flag = reset_confirm.clone();
        let win_weak = win.as_weak();
        let thumb_cache = SLINT_CTX.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|ctx| ctx.history_thumb_cache.clone())
        });
        win.window().on_close_requested(move || {
            IS_OPEN.store(false, Ordering::SeqCst);
            HISTORY_OPEN.store(false, Ordering::SeqCst);
            stop_hotkey_recording_state();
            *reset_flag.borrow_mut() = false;
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target("".into());
                let current_pos = read_settings_window_pos(&w);
                let persist_pos = SLINT_CTX.with(|slot| {
                    let mut borrow = slot.borrow_mut();
                    let ctx = borrow.as_mut()?;
                    ctx.settings_visible = false;
                    let pos = current_pos?;
                    if should_skip_pos_save(pos, ctx.settings_unchanged_pos) {
                        return None;
                    }
                    ctx.settings_unchanged_pos = None;
                    ctx.state.borrow_mut().settings_window_pos = Some(pos);
                    Some(pos)
                });
                if let Some(pos) = persist_pos {
                    controller_bus::send(ControllerMsg::SaveSettingsWindowPos(Some(pos)));
                }
                w.set_history_clear_confirm_open(false);
                w.set_history_filter_popover_open(false);
            } else {
                SLINT_CTX.with(|slot| {
                    if let Some(ctx) = slot.borrow_mut().as_mut() {
                        ctx.settings_visible = false;
                    }
                });
            }
            if let Some(cache) = &thumb_cache {
                cache.borrow_mut().clear();
            }
            crate::memory::reclaim_after_transient_close();
            slint::CloseRequestResponse::HideWindow
        });
    }

    // 绑定历史记录页回调（与设置中心统一宿主，不再单独创建 HistoryWindow）
    bind_history_callbacks(&win, &state);
    if initial_tab == crate::settings_ui::TAB_HISTORY {
        HISTORY_OPEN.store(true, Ordering::SeqCst);
        sync_history_page_for_win(&win, true);
    }

    bind_config_callbacks(&win, &state);
    bind_appearance_callbacks(&win, &state);
    bind_ocr_and_translate_callbacks(&win, &state);
    bind_shortcuts_and_update_callbacks(&win, &state, &reset_confirm);

    if let Err(err) = win.show() {
        SLINT_CTX.with(|slot| {
            if let Some(ctx) = slot.borrow_mut().as_mut() {
                ctx.settings_visible = false;
            }
        });
        return Err(format!("显示 SettingsWindow 失败: {err}"));
    }
    // `winit` 在 `about_to_wait` 才真正创建 HWND 并写入 `settings.slint` 默认图标，延后补刷自定义图标与深浅标题栏。
    schedule_apply_settings_window_chrome(0);
    Ok(win)
}

/// 停止当前快捷键录制状态并立即释放 Raw Input 捕获监听。
pub(in crate::settings_ui) fn stop_hotkey_recording_state() {
    RECORDING_HOTKEY.store(false, Ordering::SeqCst);
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.hotkey_capture_guard = None;
        }
    });
}

/// 处理录制期间捕获到的键盘或鼠标事件，完成合法性分级校验、冲突检测与持久化保存。
pub(in crate::settings_ui) fn apply_captured_hotkey_event(
    win: &SettingsWindow,
    state: &std::rc::Rc<std::cell::RefCell<AppConfig>>,
    event: HotkeyCaptureEvent,
) {
    if !RECORDING_HOTKEY.load(Ordering::SeqCst) {
        return;
    }
    let target = win.get_recording_target().to_string();
    if target.is_empty() {
        stop_hotkey_recording_state();
        return;
    }
    let Some(meta) = shortcut_meta(&target) else {
        stop_hotkey_recording_state();
        win.set_recording_target("".into());
        return;
    };

    let combo = match event {
        HotkeyCaptureEvent::Cancel => {
            stop_hotkey_recording_state();
            win.set_recording_target("".into());
            return;
        }
        HotkeyCaptureEvent::Clear => {
            stop_hotkey_recording_state();
            let mut cfg = state.borrow_mut();
            if set_shortcut_value(&mut cfg, &target, String::new()) {
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned.clone());
                win.set_recording_target("".into());
                sync_shortcuts_to_ui(win, &cloned);
            } else {
                win.set_recording_target("".into());
            }
            return;
        }
        HotkeyCaptureEvent::Mouse {
            button,
            ctrl,
            alt,
            shift,
        } => format_mouse_hotkey(ctrl, alt, shift, button),
        HotkeyCaptureEvent::Key {
            vk,
            ctrl,
            alt,
            shift,
        } => {
            let formatted = if meta.scope.requires_global_safety() {
                format_hotkey(ctrl, alt, shift, vk)
            } else {
                format_system_hotkey(ctrl, alt, shift, vk)
            };
            let Some(spec) = formatted else {
                crate::settings_ui::bridge::show_settings_notice(
                    win,
                    "需搭配 Ctrl/Alt/Shift，或使用功能键 / 鼠标键",
                    true,
                );
                return;
            };
            spec
        }
    };

    if let Some(conflict_label) = find_shortcut_conflict(&state.borrow(), &target, &combo) {
        crate::settings_ui::bridge::show_settings_notice(
            win,
            format!("与「{conflict_label}」冲突，请更换按键"),
            true,
        );
        return;
    }

    stop_hotkey_recording_state();
    let mut cfg = state.borrow_mut();
    if !set_shortcut_value(&mut cfg, &target, combo.clone()) {
        return;
    }
    let cloned = cfg.clone();
    drop(cfg);
    request_save(cloned.clone());
    win.set_recording_target("".into());
    sync_shortcuts_to_ui(win, &cloned);
}
