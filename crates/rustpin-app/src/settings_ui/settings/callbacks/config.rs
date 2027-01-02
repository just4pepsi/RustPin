//! 设置中心通用配置（系统/保存/数据目录/导入导出）回调绑定。

use std::cell::RefCell;
use std::rc::Rc;

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use rustpin_platform::{
    is_builtin_admin_account, is_process_elevated, pick_file_dialog, pick_folder_dialog,
    save_file_dialog, spawn_elevated, write_text_to_clipboard, WindowHandle,
};
use slint::ComponentHandle;
use tracing::warn;

use crate::app_events::AppEvent;
use crate::config::{apply_auto_start, AppConfig, DataDirSwitchOutcome};

use crate::settings_ui::bridge::{
    apply_window_dark_titlebar, controller_bus, request_save, sync_palette, sync_toolbar_spec,
    ControllerMsg, Palette, SettingsWindow, ToolbarSpec, PP_OCR_DOWNLOADING,
};
use crate::settings_ui::settings::settings_helpers::{
    apply_config_to_ui, config_prefers_dark, open_folder, os_env_badge_and_copy_text,
    pp_ocr_status_summary, sync_startup_status_to_ui, sync_translation_provider_to_ui,
};

pub(in crate::settings_ui::settings) fn bind_config_callbacks(
    win: &SettingsWindow,
    state: &Rc<RefCell<AppConfig>>,
) {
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
                                crate::settings_ui::bridge::show_settings_notice(
                                    &w,
                                    "当前未处于管理员权限，请先重新开启「以管理员身份运行」",
                                    true,
                                );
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
                                    crate::settings_ui::bridge::show_settings_notice(
                                        &w,
                                        format!("设置开机自启失败：{err}"),
                                        true,
                                    );
                                }
                                return;
                            }
                        }
                    }
                    "run_as_admin" => {
                        if is_builtin_admin_account() {
                            if let Some(w) = win_weak.upgrade() {
                                sync_startup_status_to_ui(&w, &cfg);
                                crate::settings_ui::bridge::show_settings_notice(
                                    &w,
                                    "当前为内置 Administrator 账户，默认始终以管理员身份运行",
                                    false,
                                );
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
                                                crate::settings_ui::bridge::show_settings_notice(
                                                    &w,
                                                    format!("切换管理员自启失败：{err}"),
                                                    true,
                                                );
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
                                            crate::settings_ui::bridge::show_settings_notice(
                                                &w,
                                                "正在以管理员身份重启…",
                                                false,
                                            );
                                        }
                                        controller_bus::send(ControllerMsg::AppEvent(
                                            AppEvent::Exit,
                                        ));
                                    }
                                    Ok(false) => {
                                        let cfg = st.borrow();
                                        if let Some(w) = win_weak.upgrade() {
                                            sync_startup_status_to_ui(&w, &cfg);
                                            crate::settings_ui::bridge::show_settings_notice(
                                                &w,
                                                "已取消管理员权限授权",
                                                false,
                                            );
                                        }
                                    }
                                    Err(err) => {
                                        warn!("spawn_elevated failed: {err}");
                                        let cfg = st.borrow();
                                        if let Some(w) = win_weak.upgrade() {
                                            sync_startup_status_to_ui(&w, &cfg);
                                            crate::settings_ui::bridge::show_settings_notice(
                                                &w,
                                                format!("请求管理员权限失败：{err}"),
                                                true,
                                            );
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
                                            crate::settings_ui::bridge::show_settings_notice(
                                                &w,
                                                format!("切换普通自启失败：{err}"),
                                                true,
                                            );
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
                    "capture_cursor" => cfg.capture_cursor = val,
                    "auto_save" => cfg.auto_save = val,
                    "ocr_fallback_windows" => cfg.ocr_fallback_windows = val,
                    _ => return,
                }
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned);
            }
            if let (Some(msg), Some(w)) = (notice_msg, win_weak.upgrade()) {
                crate::settings_ui::bridge::show_settings_notice(&w, msg, false);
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
                        crate::settings_ui::bridge::refresh_all_window_icons_on_slint_thread(
                            &cfg.app_icon,
                        );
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
                "delayed_capture_secs" => {
                    let secs = crate::config::DELAYED_CAPTURE_OPTIONS
                        .get(idx.max(0) as usize)
                        .copied()
                        .unwrap_or(3);
                    cfg.delayed_capture_secs = secs;
                    if let Some(w) = win_weak.upgrade() {
                        crate::settings_ui::settings::sync::sync_shortcuts_to_ui(&w, &cfg);
                    }
                }
                "notification_mode" => {
                    let mode = crate::config::NotificationMode::from_index(idx);
                    cfg.notification_mode = mode.as_key().into();
                    crate::toast::set_notification_mode(mode);
                }
                "pin_double_click" => {
                    cfg.pin_double_click = match idx {
                        0 => "none",
                        1 => "dock",
                        2 => "copy",
                        3 => "copy_and_close",
                        _ => "close",
                    }
                    .into();
                    crate::pin::apply_pin_preferences(
                        &cfg.pin_card_style,
                        &cfg.pin_border_color,
                        cfg.pin_border_width,
                        cfg.pin_corner_radius,
                        &cfg.pin_double_click,
                        &cfg.pin_top_edge_dock,
                        cfg.pin_default_topmost,
                    );
                }
                "pin_top_edge_dock" => {
                    cfg.pin_top_edge_dock = if idx == 1 { "snap" } else { "none" }.into();
                    crate::pin::apply_pin_preferences(
                        &cfg.pin_card_style,
                        &cfg.pin_border_color,
                        cfg.pin_border_width,
                        cfg.pin_corner_radius,
                        &cfg.pin_double_click,
                        &cfg.pin_top_edge_dock,
                        cfg.pin_default_topmost,
                    );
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
                        &cfg.pin_top_edge_dock,
                        cfg.pin_default_topmost,
                    );
                }
                "pin_corner_radius" => {
                    cfg.pin_corner_radius = idx.clamp(0, 100) as u8;
                    crate::pin::apply_pin_preferences(
                        &cfg.pin_card_style,
                        &cfg.pin_border_color,
                        cfg.pin_border_width,
                        cfg.pin_corner_radius,
                        &cfg.pin_double_click,
                        &cfg.pin_top_edge_dock,
                        cfg.pin_default_topmost,
                    );
                }
                "update_source" => {
                    cfg.update_source = match idx {
                        1 => "github",
                        2 => "atomgit",
                        _ => "cnb",
                    }
                    .into();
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
                "save_name_template" => cfg.save_name_template = val.to_string(),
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
                            crate::settings_ui::bridge::show_settings_notice(
                                &w,
                                "当前已使用该配置目录",
                                false,
                            );
                        }
                    }
                    Ok(DataDirSwitchOutcome::Migrated(loaded))
                    | Ok(DataDirSwitchOutcome::SwitchedExisting(loaded)) => {
                        *st.borrow_mut() = loaded.clone();
                        request_save(loaded.clone());
                        if let Some(w) = win_weak.upgrade() {
                            apply_config_to_ui(&w, &loaded);
                            crate::settings_ui::bridge::show_settings_notice(
                                &w,
                                "配置与数据目录已更新",
                                false,
                            );
                        }
                    }
                    Err(err) => {
                        if let Some(w) = win_weak.upgrade() {
                            crate::settings_ui::bridge::show_settings_notice(&w, err, true);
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
                            crate::settings_ui::bridge::show_settings_notice(
                                &w,
                                "配置已导出",
                                false,
                            );
                        }
                    }
                    Err(err) => {
                        if let Some(w) = win_weak.upgrade() {
                            crate::settings_ui::bridge::show_settings_notice(
                                &w,
                                format!("导出失败: {err}"),
                                true,
                            );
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
                            crate::settings_ui::bridge::show_settings_notice(
                                &w,
                                "配置已导入并生效",
                                false,
                            );
                        }
                    }
                    Err(err) => {
                        if let Some(w) = win_weak.upgrade() {
                            crate::settings_ui::bridge::show_settings_notice(
                                &w,
                                format!("导入失败: {err}"),
                                true,
                            );
                        }
                    }
                }
            }
        });
    }

    // 日志 / 保存目录 / 复制环境与版本信息
    {
        let st = state.clone();
        win.on_preview_notification(move || {
            let mode = crate::config::NotificationMode::from_key(&st.borrow().notification_mode);
            crate::toast::preview_notification(mode);
        });
    }
    win.on_open_logs_dir(|| {
        open_folder(&crate::logging::logs_dir());
    });
    {
        let win_weak = win.as_weak();
        win.on_copy_env_info(move || {
            let (_, copy_text) = os_env_badge_and_copy_text();
            match write_text_to_clipboard(&copy_text) {
                Ok(()) => {
                    crate::toast::show_pill_success("已复制环境信息".into());
                }
                Err(err) => {
                    if let Some(w) = win_weak.upgrade() {
                        crate::settings_ui::bridge::show_settings_notice(
                            &w,
                            format!("复制失败: {err}"),
                            true,
                        );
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
}
