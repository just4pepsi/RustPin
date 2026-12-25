//! 设置中心主窗口（`SettingsWindow`）创建与回调绑定模块。

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::thread;

use rustpin_ocr::{
    detect_local_ocr_paths, model_download_urls, test_translation, AiApiProtocol,
    AiVisionOcrConfig, AiVisionOcrEngine,
};
use rustpin_platform::{
    pick_file_dialog, pick_folder_dialog, save_file_dialog, write_text_to_clipboard, WindowHandle,
};
use slint::{Color, ComponentHandle};
use tracing::warn;

use crate::config::{apply_auto_start, AppConfig, DataDirSwitchOutcome};
use crate::updater::{
    cached_available_update, check_latest_release, download_and_install,
    sync_cached_from_check_result, AvailableUpdate, UpdateSourcePref,
};

use super::history_host::{bind_history_callbacks, sync_history_page_for_win};
use super::settings_helpers::{
    apply_config_to_ui, apply_settings_window_position, config_prefers_dark, format_bytes_mb,
    open_folder, open_url, os_env_badge_and_copy_text, pp_ocr_status_summary,
    read_settings_window_pos, should_skip_pos_save, slint_key_to_hotkey_spec,
    sync_translation_provider_to_ui,
};
use super::{
    controller_bus, request_save, send_ui_cmd, ControllerMsg, SettingsWindow, UiCmd,
    DETECT_OCR_BUSY, FEEDBACK_URL, HISTORY_OPEN, ISSUES_URL, IS_OPEN, PP_OCR_DOWNLOADING,
    RECORDING_HOTKEY, RELEASES_URL, REPO_URL, SLINT_CTX, UPDATE_BUSY,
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
            RECORDING_HOTKEY.store(false, Ordering::SeqCst);
            *reset_flag.borrow_mut() = false;
            if let Some(w) = win_weak.upgrade() {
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
    if initial_tab == 5 {
        HISTORY_OPEN.store(true, Ordering::SeqCst);
        sync_history_page_for_win(&win, true);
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
                "record" => cfg.hotkey_record.clear(),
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
                "record" => cfg.hotkey_record = combo.clone(),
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
