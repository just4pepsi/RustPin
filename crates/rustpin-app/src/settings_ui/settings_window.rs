//! 设置中心主窗口（`SettingsWindow`）创建与回调绑定模块。

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::thread;

use rustpin_ocr::{
    detect_local_ocr_paths, language_display_label, model_download_urls, normalize_language_code,
    test_translation, AiApiProtocol, AiVisionOcrConfig, AiVisionOcrEngine,
};
use rustpin_platform::{
    format_hotkey, format_hotkey_display, format_mouse_hotkey, format_system_hotkey,
    is_builtin_admin_account, is_process_elevated, pick_file_dialog, pick_folder_dialog,
    save_file_dialog, spawn_elevated, start_hotkey_capture, write_text_to_clipboard,
    HotkeyCaptureEvent, WindowHandle,
};
use slint::{Color, ComponentHandle};
use tracing::warn;

use crate::app_events::AppEvent;
use crate::config::{
    apply_auto_start, find_shortcut_conflict, reset_global_shortcuts, reset_system_shortcuts,
    set_shortcut_value, shortcut_meta, AppConfig, DataDirSwitchOutcome,
};
use crate::updater::{
    cached_available_update, check_latest_release, download_and_install,
    sync_cached_from_check_result, AvailableUpdate, UpdateSourcePref,
};

use super::history_host::{bind_history_callbacks, sync_history_page_for_win};
#[cfg(target_os = "windows")]
use super::native_hwnd;
use super::quick_translate_host::{
    bind_settings_quick_translate_callbacks, sync_settings_target_lang,
};
use super::settings_helpers::{
    apply_config_to_ui, apply_settings_window_position, build_lang_options_model,
    config_prefers_dark, format_bytes_mb, open_folder, open_url, os_env_badge_and_copy_text,
    pp_ocr_status_summary, read_settings_window_pos, should_skip_pos_save, slint_key_to_vk,
    sync_app_icon_previews_to_ui, sync_pin_appearance_to_ui, sync_shortcuts_to_ui,
    sync_startup_status_to_ui, sync_toolbar_items_to_ui, sync_translation_provider_to_ui,
};
use super::{
    apply_window_dark_titlebar, controller_bus, refresh_all_window_icons_on_slint_thread,
    request_save, send_ui_cmd, sync_palette, sync_toolbar_spec, ControllerMsg, Palette,
    SettingsWindow, ToolbarSpec, UiCmd, DETECT_OCR_BUSY, FEEDBACK_URL, HISTORY_OPEN, ISSUES_URL,
    IS_OPEN, PP_OCR_DOWNLOADING, RECORDING_HOTKEY, RELEASES_URL, REPO_URL, SLINT_CTX, UPDATE_BUSY,
};

pub(super) fn ensure_settings_window(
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
    bind_history_callbacks(&win);
    if initial_tab == super::super::TAB_HISTORY {
        HISTORY_OPEN.store(true, Ordering::SeqCst);
        sync_history_page_for_win(&win, true);
    }

    // bool 配置变更
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_config_bool_changed(move |key, val| {
            let mut notice_msg: Option<&str> = None;
            {
                let mut cfg = st.borrow_mut();
                match key.as_str() {
                    "auto_start" => {
                        let needs_admin_now = val
                            && cfg.run_as_admin
                            && !is_builtin_admin_account()
                            && !is_process_elevated();
                        if needs_admin_now {
                            if let Some(w) = win_weak.upgrade() {
                                sync_startup_status_to_ui(&w, &cfg);
                                w.set_notice_text(
                                    "当前未处于管理员权限，请先重新开启「以管理员身份运行」".into(),
                                );
                                w.set_notice_is_error(true);
                            }
                            return;
                        }
                        match apply_auto_start(val, cfg.run_as_admin) {
                            Ok(exe_path) => {
                                cfg.auto_start = val;
                                cfg.auto_start_exe = exe_path;
                                if let Some(w) = win_weak.upgrade() {
                                    sync_startup_status_to_ui(&w, &cfg);
                                }
                            }
                            Err(err) => {
                                warn!("apply_auto_start failed: {err}");
                                if let Some(w) = win_weak.upgrade() {
                                    sync_startup_status_to_ui(&w, &cfg);
                                    w.set_notice_text(format!("设置开机自启失败：{err}").into());
                                    w.set_notice_is_error(true);
                                }
                                return;
                            }
                        }
                    }
                    "run_as_admin" => {
                        if is_builtin_admin_account() {
                            if let Some(w) = win_weak.upgrade() {
                                sync_startup_status_to_ui(&w, &cfg);
                                w.set_notice_text(
                                    "当前为内置 Administrator 账户，默认始终以管理员身份运行"
                                        .into(),
                                );
                                w.set_notice_is_error(false);
                            }
                            return;
                        }
                        if val {
                            if is_process_elevated() {
                                if cfg.auto_start {
                                    match apply_auto_start(true, true) {
                                        Ok(exe_path) => cfg.auto_start_exe = exe_path,
                                        Err(err) => {
                                            warn!("switch to elevated auto_start failed: {err}");
                                            if let Some(w) = win_weak.upgrade() {
                                                sync_startup_status_to_ui(&w, &cfg);
                                                w.set_notice_text(
                                                    format!("切换管理员自启失败：{err}").into(),
                                                );
                                                w.set_notice_is_error(true);
                                            }
                                            return;
                                        }
                                    }
                                }
                                cfg.run_as_admin = true;
                                if let Some(w) = win_weak.upgrade() {
                                    sync_startup_status_to_ui(&w, &cfg);
                                }
                            } else {
                                // 先释放 RefCell 借用再调用可能触发 UAC 模态对话框的 ShellExecuteExW。
                                drop(cfg);
                                match spawn_elevated(
                                    "--relaunch --open-settings --apply-admin --no-elevate",
                                ) {
                                    Ok(true) => {
                                        if let Some(w) = win_weak.upgrade() {
                                            w.set_notice_text("正在以管理员身份重启…".into());
                                            w.set_notice_is_error(false);
                                        }
                                        controller_bus::send(ControllerMsg::AppEvent(
                                            AppEvent::Exit,
                                        ));
                                    }
                                    Ok(false) => {
                                        let cfg = st.borrow();
                                        if let Some(w) = win_weak.upgrade() {
                                            sync_startup_status_to_ui(&w, &cfg);
                                            w.set_notice_text("已取消管理员权限授权".into());
                                            w.set_notice_is_error(false);
                                        }
                                    }
                                    Err(err) => {
                                        warn!("spawn_elevated failed: {err}");
                                        let cfg = st.borrow();
                                        if let Some(w) = win_weak.upgrade() {
                                            sync_startup_status_to_ui(&w, &cfg);
                                            w.set_notice_text(
                                                format!("请求管理员权限失败：{err}").into(),
                                            );
                                            w.set_notice_is_error(true);
                                        }
                                    }
                                }
                                return;
                            }
                        } else {
                            if cfg.auto_start {
                                match apply_auto_start(true, false) {
                                    Ok(exe_path) => cfg.auto_start_exe = exe_path,
                                    Err(err) => {
                                        warn!("switch to standard auto_start failed: {err}");
                                        if let Some(w) = win_weak.upgrade() {
                                            sync_startup_status_to_ui(&w, &cfg);
                                            w.set_notice_text(
                                                format!("切换普通自启失败：{err}").into(),
                                            );
                                            w.set_notice_is_error(true);
                                        }
                                        return;
                                    }
                                }
                            }
                            cfg.run_as_admin = false;
                            if let Some(w) = win_weak.upgrade() {
                                sync_startup_status_to_ui(&w, &cfg);
                            }
                            notice_msg = Some("已关闭，下次启动恢复普通权限");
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
            }
            if let Some(w) = win_weak.upgrade() {
                w.set_notice_text(notice_msg.unwrap_or("已保存").into());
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
                    crate::theme::apply_appearance(
                        &cfg.theme_mode,
                        &cfg.theme_accent,
                        &cfg.theme_surface,
                        cfg.toolbar_scale,
                        &cfg.toolbar_radius_style,
                        cfg.toolbar_opacity,
                    );
                    if let Some(w) = win_weak.upgrade() {
                        let dark = config_prefers_dark(&cfg);
                        w.set_dark_mode(dark);
                        sync_palette(&w.global::<Palette>());
                        apply_window_dark_titlebar(w.window(), dark);
                    }
                }
                "toolbar_radius_style" => {
                    cfg.toolbar_radius_style =
                        crate::theme::RadiusStyle::from_index(idx).as_key().into();
                    crate::theme::apply_appearance(
                        &cfg.theme_mode,
                        &cfg.theme_accent,
                        &cfg.theme_surface,
                        cfg.toolbar_scale,
                        &cfg.toolbar_radius_style,
                        cfg.toolbar_opacity,
                    );
                    if let Some(w) = win_weak.upgrade() {
                        sync_toolbar_spec(&w.global::<ToolbarSpec>());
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
                "update_interval" => {
                    cfg.update_check_interval = match idx {
                        1 => "weekly",
                        2 => "manual",
                        _ => "daily",
                    }
                    .into();
                    cfg.auto_check_update = idx != 2;
                }
                "pin_border_width" => {
                    cfg.pin_border_width = idx.clamp(0, 6) as u8;
                    crate::pin::apply_pin_preferences(
                        &cfg.pin_card_style,
                        &cfg.pin_border_color,
                        cfg.pin_border_width,
                        cfg.pin_corner_radius,
                        &cfg.pin_double_click,
                        cfg.pin_default_topmost,
                    );
                }
                "pin_corner_radius" => {
                    cfg.pin_corner_radius = match idx {
                        1 => 6,
                        2 => 12,
                        3 => 18,
                        _ => 0,
                    };
                    crate::pin::apply_pin_preferences(
                        &cfg.pin_card_style,
                        &cfg.pin_border_color,
                        cfg.pin_border_width,
                        cfg.pin_corner_radius,
                        &cfg.pin_double_click,
                        cfg.pin_default_topmost,
                    );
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

    // 外观：自定义或预设主题强调色
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_accent_selected(move |raw_hex| {
            let trimmed = raw_hex.trim();
            let normalized = if trimmed.starts_with('#') {
                trimmed.to_string()
            } else {
                format!("#{trimmed}")
            };
            let Some(rgba) = crate::config::parse_theme_color(&normalized) else {
                if let Some(w) = win_weak.upgrade() {
                    w.set_notice_text("请输入有效的 6 位十六进制色值，如 #2589FF".into());
                    w.set_notice_is_error(true);
                }
                return;
            };
            let hex = format!("#{:02X}{:02X}{:02X}", rgba.r, rgba.g, rgba.b);
            let mut cfg = st.borrow_mut();
            cfg.theme_accent = hex.clone();
            cfg.theme_button_color = hex.clone();
            crate::theme::apply_appearance(
                &cfg.theme_mode,
                &cfg.theme_accent,
                &cfg.theme_surface,
                cfg.toolbar_scale,
                &cfg.toolbar_radius_style,
                cfg.toolbar_opacity,
            );
            if cfg.pin_border_color.is_empty() {
                crate::settings_ui::refresh_pin_styles(crate::pin::current_prefs());
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                let (h, s, v) = crate::color_picker::rgba_to_hsv(rgba);
                let hue_rgb = crate::color_picker::hsv_to_rgba(h, 1.0, 1.0, 255);
                w.set_theme_accent(hex.clone().into());
                w.set_theme_accent_input(hex.into());
                w.set_accent_hue(h);
                w.set_accent_sat(s);
                w.set_accent_val(v);
                w.set_accent_hue_color(Color::from_rgb_u8(hue_rgb.r, hue_rgb.g, hue_rgb.b));
                sync_palette(&w.global::<Palette>());
                sync_pin_appearance_to_ui(&w, &cloned);
                w.set_notice_text("已更新主题色".into());
                w.set_notice_is_error(false);
            }
        });
    }

    // 外观：色盘 HSV 实时取色
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_accent_hsv_changed(move |h, s, v| {
            let rgba = crate::color_picker::hsv_to_rgba(h, s, v, 255);
            let hue_rgb = crate::color_picker::hsv_to_rgba(h, 1.0, 1.0, 255);
            let hex = format!("#{:02X}{:02X}{:02X}", rgba.r, rgba.g, rgba.b);
            let mut cfg = st.borrow_mut();
            cfg.theme_accent = hex.clone();
            cfg.theme_button_color = hex.clone();
            crate::theme::apply_appearance(
                &cfg.theme_mode,
                &cfg.theme_accent,
                &cfg.theme_surface,
                cfg.toolbar_scale,
                &cfg.toolbar_radius_style,
                cfg.toolbar_opacity,
            );
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned);
            if let Some(w) = win_weak.upgrade() {
                w.set_theme_accent(hex.clone().into());
                w.set_theme_accent_input(hex.into());
                w.set_accent_hue_color(Color::from_rgb_u8(hue_rgb.r, hue_rgb.g, hue_rgb.b));
                sync_palette(&w.global::<Palette>());
            }
        });
    }

    // 外观：工具栏大小（小 85% / 标准 100% / 大 115%）
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_toolbar_scale_changed(move |val| {
            let clamped = (val.clamp(
                i32::from(crate::theme::MIN_TOOLBAR_SCALE),
                i32::from(crate::theme::MAX_TOOLBAR_SCALE),
            )) as u16;
            let mut cfg = st.borrow_mut();
            if cfg.toolbar_scale == clamped {
                return;
            }
            cfg.toolbar_scale = clamped;
            crate::theme::apply_appearance(
                &cfg.theme_mode,
                &cfg.theme_accent,
                &cfg.theme_surface,
                cfg.toolbar_scale,
                &cfg.toolbar_radius_style,
                cfg.toolbar_opacity,
            );
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned);
            if let Some(w) = win_weak.upgrade() {
                w.set_toolbar_scale(i32::from(clamped));
                sync_toolbar_spec(&w.global::<ToolbarSpec>());
            }
        });
    }

    // 外观：切换内置应用图标预设
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_app_icon_selected(move |icon_key| {
            let key = icon_key.to_string();
            let mut cfg = st.borrow_mut();
            if cfg.app_icon == key {
                return;
            }
            cfg.app_icon = key.clone();
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            refresh_all_window_icons_on_slint_thread(&key);
            if let Some(w) = win_weak.upgrade() {
                sync_app_icon_previews_to_ui(&w, &cloned);
            }
        });
    }

    // 外观：选择自定义应用图标文件（PNG/JPG/BMP/WebP/ICO）
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_browse_custom_icon(move || {
            let owner = win_weak
                .upgrade()
                .and_then(|w| {
                    #[cfg(target_os = "windows")]
                    {
                        native_hwnd(w.window()).map(rustpin_platform::WindowHandle::new)
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        let _ = w;
                        None
                    }
                })
                .unwrap_or(rustpin_platform::WindowHandle::NONE);
            let filter = "图标/图片 (*.png;*.ico;*.jpg;*.jpeg;*.bmp;*.webp)\0*.png;*.ico;*.jpg;*.jpeg;*.bmp;*.webp\0所有文件 (*.*)\0*.*\0\0";
            let Some(picked) = rustpin_platform::pick_file_dialog(owner, "选择应用图标", filter, None)
            else {
                return;
            };
            if let Err(err) = crate::app_icon::import_custom_icon(&picked) {
                if let Some(w) = win_weak.upgrade() {
                    w.set_notice_text(err.into());
                    w.set_notice_is_error(true);
                }
                return;
            }
            let mut cfg = st.borrow_mut();
            cfg.app_icon = "custom".into();
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            refresh_all_window_icons_on_slint_thread("custom");
            if let Some(w) = win_weak.upgrade() {
                sync_app_icon_previews_to_ui(&w, &cloned);
                w.set_notice_text("已更换应用图标".into());
                w.set_notice_is_error(false);
            }
        });
    }

    // 外观：贴图边框颜色（空串表示跟随主题色）
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_pin_border_color_selected(move |raw_hex| {
            let trimmed = raw_hex.trim();
            let next_hex = if trimmed.is_empty() {
                String::new()
            } else {
                let normalized = if trimmed.starts_with('#') {
                    trimmed.to_string()
                } else {
                    format!("#{trimmed}")
                };
                let Some(rgba) = crate::config::parse_theme_color(&normalized) else {
                    if let Some(w) = win_weak.upgrade() {
                        w.set_notice_text("请输入有效的 6 位十六进制色值，如 #2589FF".into());
                        w.set_notice_is_error(true);
                    }
                    return;
                };
                format!("#{:02X}{:02X}{:02X}", rgba.r, rgba.g, rgba.b)
            };
            let mut cfg = st.borrow_mut();
            cfg.pin_border_color = next_hex;
            crate::pin::apply_pin_preferences(
                &cfg.pin_card_style,
                &cfg.pin_border_color,
                cfg.pin_border_width,
                cfg.pin_corner_radius,
                &cfg.pin_double_click,
                cfg.pin_default_topmost,
            );
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                sync_pin_appearance_to_ui(&w, &cloned);
            }
        });
    }

    // 外观：贴图边框色盘 HSV 实时取色
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_pin_border_hsv_changed(move |h, s, v| {
            let rgba = crate::color_picker::hsv_to_rgba(h, s, v, 255);
            let hue_rgb = crate::color_picker::hsv_to_rgba(h, 1.0, 1.0, 255);
            let hex = format!("#{:02X}{:02X}{:02X}", rgba.r, rgba.g, rgba.b);
            let mut cfg = st.borrow_mut();
            cfg.pin_border_color = hex.clone();
            crate::pin::apply_pin_preferences(
                &cfg.pin_card_style,
                &cfg.pin_border_color,
                cfg.pin_border_width,
                cfg.pin_corner_radius,
                &cfg.pin_double_click,
                cfg.pin_default_topmost,
            );
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned);
            if let Some(w) = win_weak.upgrade() {
                w.set_pin_border_color(hex.clone().into());
                w.set_pin_border_color_input(hex.into());
                w.set_pin_border_hue_color(Color::from_rgb_u8(hue_rgb.r, hue_rgb.g, hue_rgb.b));
                w.set_pin_border_preview_color(Color::from_rgb_u8(rgba.r, rgba.g, rgba.b));
            }
        });
    }

    // 外观：切换当前编排的工具栏类型（截图 / 录屏 / 演示）
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_toolbar_kind_changed(move |idx| {
            let cloned = st.borrow().clone();
            if let Some(w) = win_weak.upgrade() {
                w.set_toolbar_kind_index(idx.clamp(0, 2));
                sync_toolbar_items_to_ui(&w, &cloned);
            }
        });
    }

    // 外观：工具栏按钮拖拽换位（按当前选中的截图/录屏/演示工具栏）
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_toolbar_item_moved(move |from_idx, to_idx| {
            if from_idx < 0 || to_idx < 0 {
                return;
            }
            let kind = win_weak
                .upgrade()
                .map(|w| crate::config::ToolbarKind::from_index(w.get_toolbar_kind_index()))
                .unwrap_or(crate::config::ToolbarKind::Screenshot);
            let mut cfg = st.borrow_mut();
            let cfg_ref = &mut *cfg;
            let (order, hidden) = match kind {
                crate::config::ToolbarKind::Screenshot => {
                    (&mut cfg_ref.toolbar_order, &cfg_ref.toolbar_hidden)
                }
                crate::config::ToolbarKind::Record => (
                    &mut cfg_ref.record_toolbar_order,
                    &cfg_ref.record_toolbar_hidden,
                ),
                crate::config::ToolbarKind::Demo => (
                    &mut cfg_ref.demo_toolbar_order,
                    &cfg_ref.demo_toolbar_hidden,
                ),
            };
            if !crate::config::move_visible_toolbar_item_for(
                kind,
                order,
                hidden,
                from_idx as usize,
                to_idx as usize,
            ) {
                return;
            }
            crate::config::sync_runtime_toolbar_layouts(
                &cfg.toolbar_order,
                &cfg.toolbar_hidden,
                &cfg.record_toolbar_order,
                &cfg.record_toolbar_hidden,
                &cfg.demo_toolbar_order,
                &cfg.demo_toolbar_hidden,
            );
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                sync_toolbar_items_to_ui(&w, &cloned);
            }
        });
    }

    // 外观：隐藏当前工具栏按钮
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_toolbar_item_hide(move |key| {
            let kind = win_weak
                .upgrade()
                .map(|w| crate::config::ToolbarKind::from_index(w.get_toolbar_kind_index()))
                .unwrap_or(crate::config::ToolbarKind::Screenshot);
            let mut cfg = st.borrow_mut();
            let cfg_ref = &mut *cfg;
            let (order_field, hidden_field) = match kind {
                crate::config::ToolbarKind::Screenshot => {
                    (&mut cfg_ref.toolbar_order, &mut cfg_ref.toolbar_hidden)
                }
                crate::config::ToolbarKind::Record => (
                    &mut cfg_ref.record_toolbar_order,
                    &mut cfg_ref.record_toolbar_hidden,
                ),
                crate::config::ToolbarKind::Demo => (
                    &mut cfg_ref.demo_toolbar_order,
                    &mut cfg_ref.demo_toolbar_hidden,
                ),
            };
            let order = crate::config::normalize_toolbar_order_for(kind, order_field);
            *order_field = order.clone();
            if !crate::config::set_toolbar_item_visible_for(
                kind,
                &order,
                hidden_field,
                key.as_str(),
                false,
            ) {
                if let Some(w) = win_weak.upgrade() {
                    w.set_notice_text("至少保留 1 个工具栏按钮".into());
                    w.set_notice_is_error(true);
                }
                return;
            }
            crate::config::sync_runtime_toolbar_layouts(
                &cfg.toolbar_order,
                &cfg.toolbar_hidden,
                &cfg.record_toolbar_order,
                &cfg.record_toolbar_hidden,
                &cfg.demo_toolbar_order,
                &cfg.demo_toolbar_hidden,
            );
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                sync_toolbar_items_to_ui(&w, &cloned);
            }
        });
    }

    // 外观：恢复显示隐藏的按钮
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_toolbar_item_show(move |key| {
            let kind = win_weak
                .upgrade()
                .map(|w| crate::config::ToolbarKind::from_index(w.get_toolbar_kind_index()))
                .unwrap_or(crate::config::ToolbarKind::Screenshot);
            let mut cfg = st.borrow_mut();
            let cfg_ref = &mut *cfg;
            let (order_field, hidden_field) = match kind {
                crate::config::ToolbarKind::Screenshot => {
                    (&mut cfg_ref.toolbar_order, &mut cfg_ref.toolbar_hidden)
                }
                crate::config::ToolbarKind::Record => (
                    &mut cfg_ref.record_toolbar_order,
                    &mut cfg_ref.record_toolbar_hidden,
                ),
                crate::config::ToolbarKind::Demo => (
                    &mut cfg_ref.demo_toolbar_order,
                    &mut cfg_ref.demo_toolbar_hidden,
                ),
            };
            let order = crate::config::normalize_toolbar_order_for(kind, order_field);
            *order_field = order.clone();
            if !crate::config::set_toolbar_item_visible_for(
                kind,
                &order,
                hidden_field,
                key.as_str(),
                true,
            ) {
                return;
            }
            crate::config::sync_runtime_toolbar_layouts(
                &cfg.toolbar_order,
                &cfg.toolbar_hidden,
                &cfg.record_toolbar_order,
                &cfg.record_toolbar_hidden,
                &cfg.demo_toolbar_order,
                &cfg.demo_toolbar_hidden,
            );
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                sync_toolbar_items_to_ui(&w, &cloned);
            }
        });
    }

    // 系统外观：仅恢复系统外观默认（主题、主题色、应用图标与贴图外观）
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_reset_system_appearance(move || {
            let def = AppConfig::default();
            let mut cfg = st.borrow_mut();
            cfg.theme_mode = def.theme_mode;
            cfg.theme_accent = def.theme_accent;
            cfg.theme_surface = def.theme_surface;
            cfg.theme_button_color = def.theme_button_color;
            cfg.app_icon = def.app_icon;
            cfg.pin_border_color = def.pin_border_color;
            cfg.pin_border_width = def.pin_border_width;
            cfg.pin_corner_radius = def.pin_corner_radius;
            crate::theme::apply_appearance(
                &cfg.theme_mode,
                &cfg.theme_accent,
                &cfg.theme_surface,
                cfg.toolbar_scale,
                &cfg.toolbar_radius_style,
                cfg.toolbar_opacity,
            );
            crate::pin::apply_pin_preferences(
                &cfg.pin_card_style,
                &cfg.pin_border_color,
                cfg.pin_border_width,
                cfg.pin_corner_radius,
                &cfg.pin_double_click,
                cfg.pin_default_topmost,
            );
            let icon_key = cfg.app_icon.clone();
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            refresh_all_window_icons_on_slint_thread(&icon_key);
            if let Some(w) = win_weak.upgrade() {
                apply_config_to_ui(&w, &cloned);
                w.set_notice_text("已恢复默认系统外观".into());
                w.set_notice_is_error(false);
            }
        });
    }

    // 工具栏外观：仅恢复工具栏外观默认（大小、圆角及三套工具栏排序显隐）
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_reset_toolbar_appearance(move || {
            let def = AppConfig::default();
            let mut cfg = st.borrow_mut();
            cfg.toolbar_scale = def.toolbar_scale;
            cfg.toolbar_radius_style = def.toolbar_radius_style;
            cfg.toolbar_opacity = def.toolbar_opacity;
            cfg.toolbar_order = def.toolbar_order;
            cfg.toolbar_hidden = def.toolbar_hidden;
            cfg.record_toolbar_order = def.record_toolbar_order;
            cfg.record_toolbar_hidden = def.record_toolbar_hidden;
            cfg.demo_toolbar_order = def.demo_toolbar_order;
            cfg.demo_toolbar_hidden = def.demo_toolbar_hidden;
            crate::theme::apply_appearance(
                &cfg.theme_mode,
                &cfg.theme_accent,
                &cfg.theme_surface,
                cfg.toolbar_scale,
                &cfg.toolbar_radius_style,
                cfg.toolbar_opacity,
            );
            crate::config::sync_runtime_toolbar_layouts(
                &cfg.toolbar_order,
                &cfg.toolbar_hidden,
                &cfg.record_toolbar_order,
                &cfg.record_toolbar_hidden,
                &cfg.demo_toolbar_order,
                &cfg.demo_toolbar_hidden,
            );
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                w.set_toolbar_scale(i32::from(cloned.toolbar_scale));
                w.set_toolbar_radius_index(
                    crate::theme::RadiusStyle::from_key(&cloned.toolbar_radius_style).to_index(),
                );
                sync_toolbar_spec(&w.global::<ToolbarSpec>());
                sync_toolbar_items_to_ui(&w, &cloned);
                w.set_notice_text("已恢复默认工具栏外观".into());
                w.set_notice_is_error(false);
            }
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

    // 翻译默认目标语言可搜索下拉
    {
        let win_weak = win.as_weak();
        win.on_trans_target_lang_search_changed(move |query| {
            if let Some(w) = win_weak.upgrade() {
                w.set_trans_target_lang_options(build_lang_options_model(query.as_str(), true));
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_trans_target_lang_selected(move |code| {
            let norm = normalize_language_code(code.as_str());
            let mut cfg = st.borrow_mut();
            cfg.translation_target_lang = norm.to_string();
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned);
            sync_settings_target_lang(norm);
            if let Some(w) = win_weak.upgrade() {
                let label = language_display_label(norm, true);
                w.set_trans_target_lang_code(norm.into());
                w.set_trans_target_lang_label(label.into());
                w.set_qt_target_lang_code(norm.into());
                w.set_qt_target_lang_label(label.into());
            }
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
                let sample = if matches!(
                    normalize_language_code(&trans_cfg.target_lang),
                    "zh-CN" | "zh-TW" | "yue"
                ) {
                    "Hello world"
                } else {
                    "你好世界"
                };
                let res = test_translation(&trans_cfg)
                    .map(|translated| format!("{sample} → {translated}"))
                    .map_err(|e| format!("失败：{e}"));
                send_ui_cmd(UiCmd::TransTestDone(res));
            });
        });
    }

    // 从设置翻译页打开独立快捷翻译悬浮窗
    {
        let win_weak = win.as_weak();
        win.on_open_quick_translate_popup(move || {
            let prefill = win_weak
                .upgrade()
                .map(|w| w.get_qt_draft_text().to_string())
                .filter(|s| !s.trim().is_empty());
            if let Some(text) = prefill {
                controller_bus::send(ControllerMsg::OpenQuickTranslateText(text));
            } else {
                controller_bus::send(ControllerMsg::AppEvent(
                    crate::app_events::AppEvent::OpenQuickTranslate,
                ));
            }
        });
    }

    // 设置内对话式快捷翻译工作台（复用当前翻译服务配置与共享本地翻译历史）
    bind_settings_quick_translate_callbacks(&win, state.clone());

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

    if let Err(err) = win.show() {
        SLINT_CTX.with(|slot| {
            if let Some(ctx) = slot.borrow_mut().as_mut() {
                ctx.settings_visible = false;
            }
        });
        return Err(format!("显示 SettingsWindow 失败: {err}"));
    }
    Ok(win)
}

/// 停止当前快捷键录制状态并立即释放 Raw Input 捕获监听。
pub(super) fn stop_hotkey_recording_state() {
    RECORDING_HOTKEY.store(false, Ordering::SeqCst);
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.hotkey_capture_guard = None;
        }
    });
}

/// 处理录制期间捕获到的键盘或鼠标事件，完成合法性分级校验、冲突检测与持久化保存。
pub(super) fn apply_captured_hotkey_event(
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
                win.set_notice_text("已清空快捷键".into());
                win.set_notice_is_error(false);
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
                win.set_notice_text("需搭配 Ctrl/Alt/Shift，或使用功能键 / 鼠标键".into());
                win.set_notice_is_error(true);
                return;
            };
            spec
        }
    };

    if let Some(conflict_label) = find_shortcut_conflict(&state.borrow(), &target, &combo) {
        win.set_notice_text(format!("与「{conflict_label}」冲突，请更换按键").into());
        win.set_notice_is_error(true);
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
    let display = format_hotkey_display(&combo);
    win.set_notice_text(format!("已设置为 {display}").into());
    win.set_notice_is_error(false);
}
