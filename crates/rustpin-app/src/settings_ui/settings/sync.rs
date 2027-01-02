//! 设置中心配置到 UI 属性的同步与映射辅助。

use std::sync::atomic::Ordering;

use rustpin_ocr::{
    filter_languages, language_display_label, model_file_names, normalize_language_code,
    TranslationProviderKind,
};
use rustpin_platform::format_hotkey_display;
use slint::{Color, ComponentHandle, ModelRc, VecModel};

use crate::config::AppConfig;
use crate::theme;
use crate::updater::{cached_available_update, CURRENT_VERSION};

use crate::settings_ui::bridge::{
    active_renderer_summary, apply_window_app_icon, apply_window_dark_titlebar, sync_palette,
    sync_toolbar_spec, Palette, SelectOption, SettingsWindow, ShortcutRowData, ToolbarSlotItem,
    ToolbarSpec, PP_OCR_DOWNLOADING,
};

pub(in crate::settings_ui) fn config_prefers_dark(cfg: &AppConfig) -> bool {
    match cfg.theme_mode.as_str() {
        "dark" => true,
        "light" => false,
        _ => theme::system_prefers_dark(),
    }
}

#[cfg(any(target_os = "windows", test))]
fn format_windows_os_label(major: u32, build: u32) -> (String, String) {
    if major > 10 || (major == 10 && build >= 22000) {
        (
            "Windows11".to_string(),
            format!("Windows 11 (Build {build})"),
        )
    } else if major == 10 {
        (
            "Windows10".to_string(),
            format!("Windows 10 (Build {build})"),
        )
    } else {
        (
            format!("Windows{major}"),
            format!("Windows {major} (Build {build})"),
        )
    }
}

/// 组装「关于」页一键复制的精简排查信息（仅保留版本、系统、渲染后端与屏幕像素/缩放，不含隐私或无关配置）。
fn format_env_diagnostics(
    version: &str,
    os_label: &str,
    arch: &str,
    renderer: &str,
    monitors: &[rustpin_core::MonitorInfo],
) -> String {
    let mut lines = vec![
        format!("RustPin v{version}"),
        format!("系统: {os_label} {arch}"),
        format!("渲染: {renderer}"),
    ];
    match monitors {
        [] => lines.push("屏幕: 未获取到显示器信息".to_string()),
        [m] => {
            let scale_pct = (m.scale_factor() * 100.0).round() as u32;
            lines.push(format!(
                "屏幕: {}×{} px ({scale_pct}%)",
                m.bounds.width, m.bounds.height
            ));
        }
        many => {
            lines.push(format!("屏幕: {} 块", many.len()));
            for (i, m) in many.iter().enumerate() {
                let scale_pct = (m.scale_factor() * 100.0).round() as u32;
                let primary = if m.is_primary { " (主屏)" } else { "" };
                lines.push(format!(
                    "  - 屏{}{}: {}×{} px ({scale_pct}%) [{},{}]",
                    i + 1,
                    primary,
                    m.bounds.width,
                    m.bounds.height,
                    m.bounds.x,
                    m.bounds.y
                ));
            }
        }
    }
    lines.join("\n")
}

pub(in crate::settings_ui) fn os_env_badge_and_copy_text() -> (String, String) {
    let arch = std::env::consts::ARCH;
    #[cfg(target_os = "windows")]
    let (badge, os_label) = match crate::floating_ui::query_windows_version() {
        Some((major, build)) => format_windows_os_label(major, build),
        None => ("Windows".to_string(), "Windows".to_string()),
    };
    #[cfg(not(target_os = "windows"))]
    let (badge, os_label) = {
        let os_name = match std::env::consts::OS {
            "macos" => "macOS",
            "linux" => "Linux",
            other => other,
        };
        (os_name.to_string(), os_name.to_string())
    };
    let monitors = rustpin_platform::enumerate_monitors().unwrap_or_default();
    let renderer = active_renderer_summary();
    let copy_text = format_env_diagnostics(CURRENT_VERSION, &os_label, arch, renderer, &monitors);
    (badge, copy_text)
}

pub(in crate::settings_ui) fn pp_ocr_status_summary(size: &str) -> (String, bool) {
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

/// 按检索词构建可搜索语言下拉框的数据模型（仅展示中文语种名称，仍支持按中英文/拼音/代码搜索）。
pub(in crate::settings_ui) fn build_lang_options_model(
    query: &str,
    for_target: bool,
) -> ModelRc<SelectOption> {
    let items: Vec<SelectOption> = filter_languages(query, for_target)
        .into_iter()
        .map(|opt| SelectOption {
            code: opt.code.into(),
            label: opt.display_label(for_target).into(),
            sub_label: "".into(),
        })
        .collect();
    ModelRc::new(VecModel::from(items))
}

pub(in crate::settings_ui) fn sync_translation_provider_to_ui(
    win: &SettingsWindow,
    cfg: &AppConfig,
) {
    let provider_kind = TranslationProviderKind::from_key(&cfg.translation_provider);
    win.set_trans_provider_label(provider_kind.display_name().into());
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

/// 将开机自启与管理员运行状态同步到系统设置页 UI。
pub(in crate::settings_ui) fn sync_startup_status_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
    let builtin = rustpin_platform::is_builtin_admin_account();
    let elevated = rustpin_platform::is_process_elevated();
    let effective_admin = builtin || cfg.run_as_admin;

    win.set_auto_start(cfg.auto_start);
    win.set_run_as_admin(effective_admin);
    win.set_run_as_admin_locked(builtin);
    win.set_run_as_admin_elevated(elevated);

    let auto_start_desc = if !cfg.auto_start {
        ""
    } else if cfg!(target_os = "windows") {
        if cfg.run_as_admin && !builtin {
            "已启用：通过任务计划程序免 UAC 管理员自启"
        } else {
            "已启用：通过系统启动文件夹快捷方式自启（不写注册表）"
        }
    } else {
        "已启用：通过系统登录项自启"
    };
    win.set_auto_start_desc(auto_start_desc.into());

    let run_as_admin_desc = if builtin {
        "当前为内置 Administrator 账户，默认始终以管理员身份运行"
    } else if elevated && cfg.run_as_admin {
        "当前已以管理员身份运行"
    } else if elevated {
        "当前为管理员权限（下次启动恢复普通权限）"
    } else if cfg.run_as_admin {
        "已开启，下次启动将请求管理员权限"
    } else {
        "普通权限运行；开启后将通过 UAC 提权重启"
    };
    win.set_run_as_admin_desc(run_as_admin_desc.into());
}

pub(in crate::settings_ui) fn apply_config_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
    let dark = config_prefers_dark(cfg);
    win.set_dark_mode(dark);
    sync_palette(&win.global::<Palette>());
    sync_toolbar_spec(&win.global::<ToolbarSpec>());
    apply_window_dark_titlebar(win.window(), dark);
    win.set_app_version(format!("v{CURRENT_VERSION}").into());
    let (env_badge, _) = os_env_badge_and_copy_text();
    win.set_env_badge_text(env_badge.into());
    win.set_has_update_badge(cfg.auto_check_update && cached_available_update().is_some());

    // 系统与外观
    let theme_idx = match cfg.theme_mode.as_str() {
        "light" => 1,
        "dark" => 2,
        _ => 0,
    };
    win.set_theme_mode_index(theme_idx);
    win.set_theme_accent(cfg.theme_accent.clone().into());
    win.set_theme_accent_input(cfg.theme_accent.clone().into());
    let accent_rgba = crate::config::parse_theme_color(&cfg.theme_accent).unwrap_or(theme::ACCENT);
    let (h, s, v) = crate::color_picker::rgba_to_hsv(accent_rgba);
    let hue_rgb = crate::color_picker::hsv_to_rgba(h, 1.0, 1.0, 255);
    win.set_accent_hue(h);
    win.set_accent_sat(s);
    win.set_accent_val(v);
    win.set_accent_hue_color(Color::from_rgb_u8(hue_rgb.r, hue_rgb.g, hue_rgb.b));
    sync_app_icon_previews_to_ui(win, cfg);
    apply_window_app_icon(win.window(), &cfg.app_icon);
    sync_pin_appearance_to_ui(win, cfg);
    win.set_toolbar_scale(i32::from(cfg.toolbar_scale));
    win.set_toolbar_radius_index(
        theme::RadiusStyle::from_key(&cfg.toolbar_radius_style).to_index(),
    );
    sync_toolbar_items_to_ui(win, cfg);
    sync_startup_status_to_ui(win, cfg);
    win.set_notify_on_startup(cfg.notify_on_startup);
    win.set_notification_mode_index(
        crate::config::NotificationMode::from_key(&cfg.notification_mode).to_index(),
    );
    win.set_show_shortcut_guide(cfg.show_shortcut_guide);
    win.set_capture_cursor(cfg.capture_cursor);
    win.set_pin_double_click_index(match cfg.pin_double_click.as_str() {
        "none" => 0,
        "dock" => 1,
        "copy" => 2,
        "copy_and_close" => 3,
        _ => 4,
    });
    win.set_pin_top_edge_dock_index(if cfg.pin_top_edge_dock == "snap" {
        1
    } else {
        0
    });
    win.set_data_dir_display(AppConfig::app_data_dir().to_string_lossy().as_ref().into());

    // 保存
    win.set_auto_save(cfg.auto_save);
    win.set_save_dir(cfg.save_dir.clone().into());
    win.set_save_name_template(cfg.save_name_template.clone().into());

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
    let target_code = normalize_language_code(&cfg.translation_target_lang);
    win.set_trans_provider_index(translation_provider_to_index(&cfg.translation_provider));
    win.set_trans_target_lang_code(target_code.into());
    win.set_trans_target_lang_label(language_display_label(target_code, true).into());
    win.set_trans_target_lang_options(build_lang_options_model("", true));
    win.set_qt_source_lang_options(build_lang_options_model("", false));
    win.set_qt_target_lang_options(build_lang_options_model("", true));
    if win.get_qt_source_lang_code().is_empty() {
        win.set_qt_source_lang_code("auto".into());
        win.set_qt_source_lang_label(language_display_label("auto", false).into());
    }
    win.set_qt_target_lang_code(target_code.into());
    win.set_qt_target_lang_label(language_display_label(target_code, true).into());
    sync_translation_provider_to_ui(win, cfg);

    // 快捷键（全局 + 系统）
    sync_shortcuts_to_ui(win, cfg);

    // 历史记录
    win.set_history_retention_index(
        crate::config::HistoryRetention::from_key(&cfg.history_retention).to_index(),
    );

    // 关于 / 更新
    let interval_idx = match cfg.update_check_interval.as_str() {
        "weekly" => 1,
        "manual" => 2,
        _ => 0,
    };
    win.set_update_interval_index(interval_idx);
    win.set_update_source_index(match cfg.update_source.as_str() {
        "github" => 1,
        "atomgit" => 2,
        _ => 0,
    });
    if let Some(info) = cached_available_update() {
        let notes_lines = crate::updater::format_release_notes_lines(info.notes.as_deref(), 20);
        let notes_text = notes_lines
            .iter()
            .map(|l| format!("• {l}"))
            .collect::<Vec<_>>()
            .join("\n");
        win.set_update_status_text(format!("发现新版本 {}", info.latest).into());
        win.set_update_status_color(Color::from_rgb_u8(0x25, 0x89, 0xFF));
        win.set_update_ready_to_install(true);
        win.set_update_failed(false);
        win.set_update_latest_version(info.latest.clone().into());
        win.set_update_pub_date(info.pub_date.unwrap_or_default().into());
        win.set_update_source_label(info.source.label().into());
        win.set_update_notes_text(notes_text.into());
        win.set_update_button_label(format!("立即更新 {}", info.latest).into());
    } else {
        win.set_update_ready_to_install(false);
        win.set_update_failed(false);
        win.set_update_latest_version("".into());
        win.set_update_pub_date("".into());
        win.set_update_source_label("".into());
        win.set_update_notes_text("".into());
        win.set_update_button_label("检查更新".into());
    }
}

/// 同步应用图标预设预览与自定义图标状态。
pub(in crate::settings_ui) fn sync_app_icon_previews_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
    let custom = crate::app_icon::custom_preview_image();
    win.set_app_icon_key(cfg.app_icon.clone().into());
    if let Some(img) = custom {
        win.set_icon_custom_preview(img);
        win.set_has_custom_icon(true);
    } else {
        win.set_has_custom_icon(false);
    }
}

/// 将贴图边框颜色、粗细与圆角同步至系统外观页 UI。
pub(in crate::settings_ui) fn sync_pin_appearance_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
    win.set_pin_border_color(cfg.pin_border_color.clone().into());
    let effective_hex = if cfg.pin_border_color.is_empty() {
        cfg.theme_accent.as_str()
    } else {
        cfg.pin_border_color.as_str()
    };
    win.set_pin_border_color_input(effective_hex.into());
    let rgba = crate::config::parse_theme_color(effective_hex).unwrap_or(theme::ACCENT);
    let (h, s, v) = crate::color_picker::rgba_to_hsv(rgba);
    let hue_rgb = crate::color_picker::hsv_to_rgba(h, 1.0, 1.0, 255);
    win.set_pin_border_hue(h);
    win.set_pin_border_sat(s);
    win.set_pin_border_val(v);
    win.set_pin_border_hue_color(Color::from_rgb_u8(hue_rgb.r, hue_rgb.g, hue_rgb.b));
    win.set_pin_border_preview_color(Color::from_rgb_u8(rgba.r, rgba.g, rgba.b));
    win.set_pin_border_width_index(i32::from(cfg.pin_border_width.min(6)));
    win.set_pin_corner_radius_index(i32::from(cfg.pin_corner_radius.min(100)));
}

/// 将当前选中的工具栏（截图 / 录屏 / 演示）可见与隐藏按钮顺序同步至外观设置页。
pub(in crate::settings_ui) fn sync_toolbar_items_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
    let kind = crate::config::ToolbarKind::from_index(win.get_toolbar_kind_index());
    let (raw_order, raw_hidden) = match kind {
        crate::config::ToolbarKind::Screenshot => (&cfg.toolbar_order, &cfg.toolbar_hidden),
        crate::config::ToolbarKind::Record => {
            (&cfg.record_toolbar_order, &cfg.record_toolbar_hidden)
        }
        crate::config::ToolbarKind::Demo => (&cfg.demo_toolbar_order, &cfg.demo_toolbar_hidden),
    };
    let order = crate::config::normalize_toolbar_order_for(kind, raw_order);
    let hidden = crate::config::normalize_toolbar_hidden_for(kind, raw_hidden, &order);
    let mut vis_items = Vec::with_capacity(order.len());
    let mut hid_items = Vec::new();
    for key in &order {
        let Some(meta) = crate::config::toolbar_slot_meta_for(kind, key) else {
            continue;
        };
        let item = ToolbarSlotItem {
            key: meta.key.into(),
            label: meta.label.into(),
            icon_id: meta.icon_id,
        };
        if hidden.iter().any(|h| h == key) {
            hid_items.push(item);
        } else {
            vis_items.push(item);
        }
    }
    win.set_visible_toolbar_items(ModelRc::new(VecModel::from(vis_items)));
    win.set_hidden_toolbar_items(ModelRc::new(VecModel::from(hid_items)));
}

fn build_shortcut_model(rows: &[(&str, &str, &str, &str)]) -> ModelRc<ShortcutRowData> {
    let items: Vec<ShortcutRowData> = rows
        .iter()
        .map(|&(id, title, tooltip, raw)| ShortcutRowData {
            id: id.into(),
            title: title.into(),
            tooltip: tooltip.into(),
            display_value: format_hotkey_display(raw).into(),
        })
        .collect();
    ModelRc::new(VecModel::from(items))
}

/// 将全局与系统快捷键同步至设置中心双 Tab 列表（仅对非显而易见的功能提供悬浮提示说明）。
pub(in crate::settings_ui) fn sync_shortcuts_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
    let sc = &cfg.sys_shortcuts;
    let delayed_tip = format!(
        "倒计时 {} 秒后截取桌面，适合抓取悬浮菜单",
        cfg.delayed_capture_secs
    );
    let global_rows: [(&str, &str, &str, &str); 13] = [
        ("global_capture", "开始截图", "", &cfg.hotkey_capture),
        (
            "global_quick_copy",
            "快速复制选区",
            "框选后直接复制到剪贴板，不弹出工具栏",
            &cfg.hotkey_quick_copy,
        ),
        (
            "global_delayed",
            "延迟截图",
            &delayed_tip,
            &cfg.hotkey_delayed_capture,
        ),
        ("global_fullscreen", "截取全屏", "", &cfg.hotkey_fullscreen),
        (
            "global_pin",
            "贴图",
            "如果有正在截图中的选区，则贴图选区，否则贴图剪贴板内容",
            &cfg.hotkey_pin,
        ),
        (
            "global_toggle_pins",
            "显示 / 隐藏所有贴图",
            "",
            &cfg.hotkey_toggle_pins,
        ),
        (
            "global_restore_pin",
            "恢复上次关闭的贴图",
            "",
            &cfg.hotkey_restore_pin,
        ),
        ("global_record", "屏幕录制", "", &cfg.hotkey_record),
        (
            "global_demo_canvas",
            "演示画布",
            "全屏桌面标注与白板演示",
            &cfg.hotkey_demo_canvas,
        ),
        (
            "global_image_editor",
            "图片编辑",
            "打开独立图像编辑器，支持导入或拖入图片",
            &cfg.hotkey_image_editor,
        ),
        (
            "global_open_history",
            "打开历史记录",
            "",
            &cfg.hotkey_open_history,
        ),
        (
            "global_clipboard_popup",
            "剪贴板弹窗",
            "呼出快捷剪贴板弹窗，支持搜索与一键粘贴",
            &cfg.hotkey_clipboard_popup,
        ),
        (
            "global_quick_translate",
            "快捷翻译",
            "呼出快捷翻译弹窗，自动读取剪贴板文本即时翻译",
            &cfg.hotkey_quick_translate,
        ),
    ];
    let sys_common_rows: [(&str, &str, &str, &str); 6] = [
        ("sys_select_all", "全选", "", &sc.select_all),
        (
            "sys_copy",
            "复制",
            "默认复制图片；在识别文字或翻译状态下复制选中或全部文字",
            &sc.copy,
        ),
        ("sys_save", "保存", "", &sc.save),
        ("sys_undo", "撤销", "", &sc.undo),
        ("sys_redo", "重做", "", &sc.redo),
        (
            "sys_pin_dock",
            "图片贴边",
            "贴图获得焦点时按此键快速收起到屏幕顶部居中色块或取消贴边",
            &sc.pin_dock,
        ),
    ];
    let sys_capture_rows: [(&str, &str, &str, &str); 11] = [
        (
            "sys_toggle_snap",
            "切换窗口吸附",
            "在窗口级与界面元素级智能吸附之间切换",
            &sc.toggle_snap,
        ),
        (
            "sys_restore_selection",
            "恢复上次选区",
            "",
            &sc.restore_selection,
        ),
        (
            "sys_repeat_selection",
            "重复上次选区并复制",
            "",
            &sc.repeat_selection,
        ),
        (
            "sys_ruler",
            "像素标尺",
            "开启或关闭截图时的屏幕像素测距标尺",
            &sc.ruler,
        ),
        ("sys_copy_color", "复制色值", "", &sc.copy_color),
        (
            "sys_ocr",
            "识别文字",
            "在截图或贴图中识别文字并支持划选复制（不自动翻译）",
            &sc.ocr,
        ),
        (
            "sys_translate",
            "翻译",
            "识别文字并直接显示译文，再次按键切换或关闭",
            &sc.translate,
        ),
        ("sys_long_screenshot", "长截图", "", &sc.long_screenshot),
        ("sys_record_selection", "录制选区", "", &sc.record_selection),
        (
            "sys_toggle_whiteboard",
            "切换白板",
            "演示画布中切换桌面底图与纯白板",
            &sc.toggle_whiteboard,
        ),
        (
            "sys_toggle_cursor",
            "显隐鼠标光标",
            "截图时切换鼠标光标显示并记住状态，下次截图生效",
            &sc.toggle_cursor,
        ),
    ];
    let sys_record_rows: [(&str, &str, &str, &str); 6] = [
        (
            "sys_rec_toggle",
            "开始 / 停止录屏",
            "仅在区域录屏开启期间生效",
            &sc.rec_toggle,
        ),
        ("sys_rec_pause", "暂停 / 继续录屏", "", &sc.rec_pause),
        (
            "sys_rec_system_audio",
            "打开 / 关闭系统声音",
            "开始录制前切换系统内录声音",
            &sc.rec_system_audio,
        ),
        (
            "sys_rec_mic_audio",
            "打开 / 关闭麦克风",
            "开始录制前切换麦克风录音",
            &sc.rec_mic_audio,
        ),
        (
            "sys_rec_annotate",
            "开启 / 退出录屏标注",
            "在绘制标注与鼠标穿透状态间切换",
            &sc.rec_annotate,
        ),
        (
            "sys_rec_hud",
            "开启 / 关闭键鼠提示",
            "切换录屏画面中的实时键鼠按键提示",
            &sc.rec_hud,
        ),
    ];

    win.set_delayed_capture_secs_index(crate::config::delayed_capture_secs_to_index(
        cfg.delayed_capture_secs,
    ));
    win.set_global_shortcuts(build_shortcut_model(&global_rows));
    win.set_sys_common_shortcuts(build_shortcut_model(&sys_common_rows));
    win.set_sys_capture_shortcuts(build_shortcut_model(&sys_capture_rows));
    win.set_sys_record_shortcuts(build_shortcut_model(&sys_record_rows));
}

/// 将 Slint `key-pressed` 传入的 `event.text` 转换为通用 Win32 风格虚拟键码。
pub(in crate::settings_ui) fn slint_key_to_vk(key_text: &str) -> Option<u32> {
    let mut chars = key_text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    match ch {
        '\u{F704}'..='\u{F71B}' => Some(0x70 + (ch as u32) - 0xF704),
        '\u{F700}' => Some(0x26),
        '\u{F701}' => Some(0x28),
        '\u{F702}' => Some(0x25),
        '\u{F703}' => Some(0x27),
        '\u{F727}' => Some(0x2D),
        '\u{007F}' | '\u{F728}' => Some(0x2E),
        '\u{F729}' => Some(0x24),
        '\u{F72B}' => Some(0x23),
        '\u{F72C}' => Some(0x21),
        '\u{F72D}' => Some(0x22),
        '\t' => Some(0x09),
        ' ' => Some(0x20),
        c if c.is_ascii_alphanumeric() => Some(c.to_ascii_uppercase() as u32),
        '`' | '~' => Some(0xC0),
        ',' => Some(0xBC),
        '.' => Some(0xBE),
        '-' => Some(0xBD),
        '=' => Some(0xBB),
        '[' => Some(0xDB),
        ']' => Some(0xDD),
        ';' => Some(0xBA),
        '\'' => Some(0xDE),
        '/' => Some(0xBF),
        '\\' => Some(0xDC),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use rustpin_core::{MonitorInfo, PhysicalRect};

    use super::*;

    #[test]
    fn formats_env_diagnostics_with_monitors_dpi_and_renderer() {
        let (badge, os_label) = format_windows_os_label(10, 19045);
        assert_eq!(badge, "Windows10");
        assert_eq!(os_label, "Windows 10 (Build 19045)");

        let (badge11, os_label11) = format_windows_os_label(10, 26100);
        assert_eq!(badge11, "Windows11");
        assert_eq!(os_label11, "Windows 11 (Build 26100)");

        let monitors = vec![
            MonitorInfo {
                id: 0,
                name: r"\\.\DISPLAY1".into(),
                bounds: PhysicalRect::new(0, 0, 1920, 1080),
                dpi: 144,
                is_primary: true,
            },
            MonitorInfo {
                id: 1,
                name: r"\\.\DISPLAY2".into(),
                bounds: PhysicalRect::new(-1280, 0, 1280, 720),
                dpi: 96,
                is_primary: false,
            },
        ];
        let single = format_env_diagnostics(
            "1.0.0",
            &os_label,
            "x86_64",
            "FemtoVG (OpenGL 4.6.0 / Test GPU)",
            &monitors[..1],
        );
        assert_eq!(
            single,
            "RustPin v1.0.0\n系统: Windows 10 (Build 19045) x86_64\n渲染: FemtoVG (OpenGL 4.6.0 / Test GPU)\n屏幕: 1920×1080 px (150%)"
        );

        let multi = format_env_diagnostics(
            "1.0.0",
            &os_label,
            "x86_64",
            "FemtoVG (OpenGL 4.6.0 / Test GPU)",
            &monitors,
        );
        assert!(multi.contains("屏幕: 2 块"));
        assert!(multi.contains("屏1 (主屏): 1920×1080 px (150%) [0,0]"));
        assert!(multi.contains("屏2: 1280×720 px (100%) [-1280,0]"));
    }
}
