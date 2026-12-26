//! 设置中心辅助转换与系统环境工具函数。
//!
//! 集中放置配置→UI 属性映射、操作系统环境信息格式化、快捷键文本规范化以及外部链接/目录打开等纯逻辑与系统调用。

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::Ordering;

use rustpin_core::{PhysicalPoint, PhysicalRect};
use rustpin_ocr::{
    filter_languages, language_display_label, model_file_names, normalize_language_code,
    TranslationProviderKind,
};
use rustpin_platform::format_hotkey_display;
use slint::{Color, ComponentHandle, ModelRc, VecModel};

use crate::config::AppConfig;
use crate::theme;
use crate::updater::{cached_available_update, CURRENT_VERSION};

use super::{
    apply_window_app_icon, apply_window_dark_titlebar, sync_palette, sync_toolbar_spec, Palette,
    SelectOption, SettingsWindow, ShortcutRowData, ToolbarSlotItem, ToolbarSpec,
    PP_OCR_DOWNLOADING,
};

pub(super) fn config_prefers_dark(cfg: &AppConfig) -> bool {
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

pub(super) fn os_env_badge_and_copy_text() -> (String, String) {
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

pub(super) fn pp_ocr_status_summary(size: &str) -> (String, bool) {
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
pub(super) fn build_lang_options_model(query: &str, for_target: bool) -> ModelRc<SelectOption> {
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

pub(super) fn sync_translation_provider_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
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
pub(super) fn sync_startup_status_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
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

pub(super) fn apply_config_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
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

/// 同步应用图标预设预览与自定义图标状态。
pub(super) fn sync_app_icon_previews_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
    let (presets, custom) = crate::app_icon::preview_images();
    win.set_app_icon_key(cfg.app_icon.clone().into());
    win.set_icon_preset_0(presets[0].clone());
    win.set_icon_preset_1(presets[1].clone());
    win.set_icon_preset_2(presets[2].clone());
    win.set_icon_preset_3(presets[3].clone());
    win.set_icon_preset_4(presets[4].clone());
    if let Some(img) = custom {
        win.set_icon_custom_preview(img);
        win.set_has_custom_icon(true);
    } else {
        win.set_has_custom_icon(false);
    }
}

/// 将贴图边框颜色、粗细与圆角同步至系统外观页 UI。
pub(super) fn sync_pin_appearance_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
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
    let radius_idx = match cfg.pin_corner_radius {
        0..=2 => 0,
        3..=9 => 1,
        10..=15 => 2,
        _ => 3,
    };
    win.set_pin_corner_radius_index(radius_idx);
}

/// 将当前选中的工具栏（截图 / 录屏 / 演示）可见与隐藏按钮顺序同步至外观设置页。
pub(super) fn sync_toolbar_items_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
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
pub(super) fn sync_shortcuts_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
    let sc = &cfg.sys_shortcuts;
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
            "倒计时 3 秒后截取桌面，适合抓取悬浮菜单",
            &cfg.hotkey_delayed_capture,
        ),
        ("global_fullscreen", "截取全屏", "", &cfg.hotkey_fullscreen),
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
            "global_pin",
            "剪贴板贴图",
            "将剪贴板中的图片、文本或色值贴到桌面",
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
        ("sys_copy", "复制", "", &sc.copy),
        ("sys_save", "保存", "", &sc.save),
        ("sys_undo", "撤销", "", &sc.undo),
        ("sys_redo", "重做", "", &sc.redo),
        ("sys_pin", "贴图", "", &sc.pin),
        ("sys_select_all", "全选", "", &sc.select_all),
    ];
    let sys_capture_rows: [(&str, &str, &str, &str); 9] = [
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
            "sys_translate",
            "翻译 / OCR 贴字",
            "识别选区文字并支持行内翻译与贴字",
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

    win.set_global_shortcuts(build_shortcut_model(&global_rows));
    win.set_sys_common_shortcuts(build_shortcut_model(&sys_common_rows));
    win.set_sys_capture_shortcuts(build_shortcut_model(&sys_capture_rows));
    win.set_sys_record_shortcuts(build_shortcut_model(&sys_record_rows));
}

/// 将 Slint `key-pressed` 传入的 `event.text` 转换为通用 Win32 风格虚拟键码。
pub(super) fn slint_key_to_vk(key_text: &str) -> Option<u32> {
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

pub(super) fn format_bytes_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

#[cfg(target_os = "windows")]
pub(super) fn open_url(url: &str) {
    use std::os::windows::process::CommandExt;
    let _ = Command::new("cmd")
        .args(["/C", "start", "", url])
        .creation_flags(0x0800_0000)
        .spawn();
}

#[cfg(target_os = "macos")]
pub(super) fn open_url(url: &str) {
    let _ = Command::new("open").arg(url).spawn();
}

#[cfg(target_os = "linux")]
pub(super) fn open_url(url: &str) {
    let _ = Command::new("xdg-open").arg(url).spawn();
}

#[cfg(target_os = "windows")]
pub(super) fn open_folder(path: &PathBuf) {
    use std::os::windows::process::CommandExt;
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("explorer")
        .arg(path)
        .creation_flags(0x0800_0000)
        .spawn();
}

#[cfg(target_os = "macos")]
pub(super) fn open_folder(path: &PathBuf) {
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("open").arg(path).spawn();
}

pub(super) const SETTINGS_DEFAULT_LOGICAL_W: f32 = 940.0;
pub(super) const SETTINGS_DEFAULT_LOGICAL_H: f32 = 620.0;
/// 最小/最大化异常坐标保护阈值（Windows 最小化时坐标通常为 -32000）。
const MINIMIZED_COORD_GUARD: i32 = -16000;

/// 显示器可用工作区（物理像素，Windows 下已排除任务栏区域）。
#[derive(Debug, Clone, Copy)]
pub(super) struct ScreenWorkArea {
    pub rect: PhysicalRect,
    pub scale: f32,
    pub is_primary: bool,
}

/// 查询当前所有显示器的可用工作区与缩放比例。
pub(super) fn query_work_areas() -> Vec<ScreenWorkArea> {
    #[cfg(target_os = "windows")]
    {
        use std::mem::size_of;
        use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
        use windows::Win32::Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
        };
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
        use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

        unsafe extern "system" fn proc_cb(
            hmonitor: HMONITOR,
            _hdc: HDC,
            _clip: *mut RECT,
            data: LPARAM,
        ) -> BOOL {
            let list = &mut *(data.0 as *mut Vec<ScreenWorkArea>);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmonitor, &mut info).as_bool() {
                let mut dpi_x = 96u32;
                let mut dpi_y = 96u32;
                let _ = GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
                let r = info.rcWork;
                if r.right > r.left && r.bottom > r.top {
                    list.push(ScreenWorkArea {
                        rect: PhysicalRect::from_ltrb(r.left, r.top, r.right, r.bottom),
                        scale: (dpi_x.max(96) as f32 / 96.0).clamp(1.0, 4.0),
                        is_primary: (info.dwFlags & MONITORINFOF_PRIMARY) != 0,
                    });
                }
            }
            BOOL(1)
        }

        let mut list: Vec<ScreenWorkArea> = Vec::new();
        let ptr = &mut list as *mut Vec<ScreenWorkArea> as isize;
        unsafe {
            let _ = EnumDisplayMonitors(HDC::default(), None, Some(proc_cb), LPARAM(ptr));
        }
        if !list.is_empty() {
            return list;
        }
    }

    rustpin_platform::enumerate_monitors()
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m.bounds.width > 0 && m.bounds.height > 0)
        .map(|m| ScreenWorkArea {
            rect: m.bounds,
            scale: m.scale_factor().clamp(1.0, 4.0),
            is_primary: m.is_primary,
        })
        .collect()
}

/// 根据已保存坐标与当前显示器工作区计算设置窗口应放置的左上角物理坐标。
///
/// - 若存在已保存坐标，且窗口顶部拖动区仍与任一显示器有效重叠，则尽量保持原位
///   （仅在标题栏越过工作区顶部时向下收回到可拖动位置）；
/// - 否则按主屏（无主屏时取首屏）工作区居中。
pub(super) fn compute_settings_window_pos(
    saved: Option<PhysicalPoint>,
    work_areas: &[ScreenWorkArea],
    logical_w: f32,
    logical_h: f32,
    physical_size_override: Option<(u32, u32)>,
) -> Option<PhysicalPoint> {
    if work_areas.is_empty() {
        return None;
    }
    let primary = work_areas
        .iter()
        .find(|a| a.is_primary)
        .unwrap_or(&work_areas[0]);

    if let Some(pos) = saved {
        if pos.x > MINIMIZED_COORD_GUARD && pos.y > MINIMIZED_COORD_GUARD {
            // 优先用包含左上角（或水平重叠最大）的显示器比例计算校验尺寸。
            let best_area = work_areas
                .iter()
                .find(|a| {
                    pos.x >= a.rect.x
                        && pos.x < a.rect.right()
                        && pos.y >= a.rect.y
                        && pos.y < a.rect.bottom()
                })
                .unwrap_or(primary);
            let (win_w, win_h) = match physical_size_override {
                Some((w, h)) if w > 0 && h > 0 => (w as i32, h as i32),
                _ => (
                    (logical_w * best_area.scale).round() as i32,
                    (logical_h * best_area.scale).round() as i32,
                ),
            };
            let min_visible_x = 120.min(win_w.max(1));
            let min_visible_y = 40.min(win_h.max(1));

            for area in work_areas {
                let overlap_x = (pos.x + win_w).min(area.rect.right()) - pos.x.max(area.rect.x);
                let visible_from_top = pos.y < area.rect.bottom() - min_visible_y;
                let window_reaches_area = pos.y + win_h > area.rect.y + min_visible_y;
                if overlap_x >= min_visible_x && visible_from_top && window_reaches_area {
                    // 若标题栏顶部跑出工作区上沿（例如顶部任务栏），收回到上沿以便用户继续拖动。
                    let clamped_y = pos.y.max(area.rect.y);
                    return Some(PhysicalPoint::new(pos.x, clamped_y));
                }
            }
        }
    }

    let (win_w, win_h) = match physical_size_override {
        Some((w, h)) if w > 0 && h > 0 => (w as i32, h as i32),
        _ => (
            (logical_w * primary.scale).round() as i32,
            (logical_h * primary.scale).round() as i32,
        ),
    };
    let area_w = primary.rect.width as i32;
    let area_h = primary.rect.height as i32;
    let x = primary.rect.x + ((area_w - win_w) / 2).max(0);
    let y = primary.rect.y + ((area_h - win_h) / 2).max(0);
    Some(PhysicalPoint::new(x, y))
}

/// 计算瞬态快捷弹窗在当前鼠标所在屏幕上的最佳物理左上角坐标（贴近鼠标并安全限制在工作区内）。
pub(super) fn compute_popup_pos_near_cursor(
    logical_w: f32,
    logical_h: f32,
) -> Option<PhysicalPoint> {
    let areas = query_work_areas();
    if areas.is_empty() {
        return None;
    }
    let cursor = query_cursor_pos();
    let area = cursor
        .and_then(|pt| {
            areas.iter().find(|a| {
                pt.x >= a.rect.x
                    && pt.x < a.rect.right()
                    && pt.y >= a.rect.y
                    && pt.y < a.rect.bottom()
            })
        })
        .or_else(|| areas.iter().find(|a| a.is_primary))
        .unwrap_or(&areas[0]);

    let pw = (logical_w * area.scale).round() as i32;
    let ph = (logical_h * area.scale).round() as i32;
    let margin = (14.0 * area.scale).round() as i32;

    let (raw_x, raw_y) = match cursor {
        Some(pt) => (pt.x - pw / 2, pt.y - (36.0 * area.scale).round() as i32),
        None => (
            area.rect.x + ((area.rect.width as i32 - pw) / 2).max(0),
            area.rect.y + ((area.rect.height as i32 - ph) / 2).max(0),
        ),
    };
    let min_x = area.rect.x + margin;
    let max_x = (area.rect.right() - pw - margin).max(min_x);
    let min_y = area.rect.y + margin;
    let max_y = (area.rect.bottom() - ph - margin).max(min_y);
    Some(PhysicalPoint::new(
        raw_x.clamp(min_x, max_x),
        raw_y.clamp(min_y, max_y),
    ))
}

fn query_cursor_pos() -> Option<PhysicalPoint> {
    #[cfg(target_os = "windows")]
    {
        let mut pt = windows::Win32::Foundation::POINT::default();
        if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) }.is_ok() {
            return Some(PhysicalPoint::new(pt.x, pt.y));
        }
    }
    None
}

/// 将设置窗口移动到恢复位置或主屏工作区居中位置，返回 `(实际设置的坐标, 是否为默认居中回退)`。
pub(super) fn apply_settings_window_position(
    win: &SettingsWindow,
    saved: Option<PhysicalPoint>,
    use_current_size: bool,
) -> Option<(PhysicalPoint, bool)> {
    let areas = query_work_areas();
    let size_override = if use_current_size {
        let s = win.window().size();
        (s.width > 0 && s.height > 0).then_some((s.width, s.height))
    } else {
        None
    };
    let pos = compute_settings_window_pos(
        saved,
        &areas,
        SETTINGS_DEFAULT_LOGICAL_W,
        SETTINGS_DEFAULT_LOGICAL_H,
        size_override,
    )?;
    win.window().set_position(slint::WindowPosition::Physical(
        slint::PhysicalPosition::new(pos.x, pos.y),
    ));
    let used_fallback_center = saved.is_none();
    Some((pos, used_fallback_center))
}

/// 判断当前读取到的窗口坐标相对未拖动基线是否可视作有效移动（忽略 2px 以内舍入误差）。
pub(super) fn should_skip_pos_save(
    current: PhysicalPoint,
    unchanged_baseline: Option<PhysicalPoint>,
) -> bool {
    let Some(base) = unchanged_baseline else {
        return false;
    };
    (current.x - base.x).abs() <= 2 && (current.y - base.y).abs() <= 2
}

/// 安全读取设置窗口当前左上角物理坐标；最小化、最大化或异常坐标时返回 `None`。
pub(super) fn read_settings_window_pos(win: &SettingsWindow) -> Option<PhysicalPoint> {
    let w = win.window();
    if w.is_minimized() || w.is_maximized() {
        return None;
    }
    #[cfg(target_os = "windows")]
    if let Some(hwnd_raw) = super::native_hwnd(w) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsZoomed};
        let hwnd = HWND(hwnd_raw as *mut _);
        unsafe {
            if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
                return None;
            }
        }
    }
    let pos = w.position();
    if pos.x <= MINIMIZED_COORD_GUARD || pos.y <= MINIMIZED_COORD_GUARD {
        return None;
    }
    Some(PhysicalPoint::new(pos.x, pos.y))
}

#[cfg(target_os = "linux")]
pub(super) fn open_folder(path: &PathBuf) {
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("xdg-open").arg(path).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn primary_1080p() -> ScreenWorkArea {
        ScreenWorkArea {
            rect: PhysicalRect::from_ltrb(0, 0, 1920, 1032),
            scale: 1.0,
            is_primary: true,
        }
    }

    #[test]
    fn center_on_primary_work_area_when_no_saved_pos() {
        let areas = [primary_1080p()];
        let pos = compute_settings_window_pos(None, &areas, 940.0, 620.0, None).unwrap();
        assert_eq!(pos, PhysicalPoint::new((1920 - 940) / 2, (1032 - 620) / 2));
    }

    #[test]
    fn center_respects_scale_factor_and_size_override() {
        let areas = [ScreenWorkArea {
            rect: PhysicalRect::from_ltrb(0, 0, 2560, 1392),
            scale: 1.5,
            is_primary: true,
        }];
        let scaled = compute_settings_window_pos(None, &areas, 940.0, 620.0, None).unwrap();
        assert_eq!(
            scaled,
            PhysicalPoint::new((2560 - 1410) / 2, (1392 - 930) / 2)
        );
        let overridden =
            compute_settings_window_pos(None, &areas, 940.0, 620.0, Some((1000, 700))).unwrap();
        assert_eq!(
            overridden,
            PhysicalPoint::new((2560 - 1000) / 2, (1392 - 700) / 2)
        );
    }

    #[test]
    fn restores_valid_saved_position_including_negative_secondary_monitor() {
        let areas = [
            primary_1080p(),
            ScreenWorkArea {
                rect: PhysicalRect::from_ltrb(-1920, 0, 0, 1080),
                scale: 1.0,
                is_primary: false,
            },
        ];
        let saved = PhysicalPoint::new(-1600, 180);
        let pos = compute_settings_window_pos(Some(saved), &areas, 940.0, 620.0, None).unwrap();
        assert_eq!(pos, saved);
    }

    #[test]
    fn falls_back_to_primary_center_when_saved_pos_is_offscreen_or_minimized() {
        let areas = [primary_1080p()];
        let expected = PhysicalPoint::new((1920 - 940) / 2, (1032 - 620) / 2);

        let offscreen = PhysicalPoint::new(3200, 200);
        assert_eq!(
            compute_settings_window_pos(Some(offscreen), &areas, 940.0, 620.0, None),
            Some(expected)
        );

        let minimized = PhysicalPoint::new(-32000, -32000);
        assert_eq!(
            compute_settings_window_pos(Some(minimized), &areas, 940.0, 620.0, None),
            Some(expected)
        );
    }

    #[test]
    fn clamps_titlebar_if_saved_pos_above_work_area_top() {
        let areas = [ScreenWorkArea {
            rect: PhysicalRect::from_ltrb(0, 48, 1920, 1080),
            scale: 1.0,
            is_primary: true,
        }];
        let saved = PhysicalPoint::new(300, 20);
        let pos = compute_settings_window_pos(Some(saved), &areas, 940.0, 620.0, None).unwrap();
        assert_eq!(pos, PhysicalPoint::new(300, 48));
    }

    #[test]
    fn toml_roundtrip_preserves_settings_window_pos_including_negatives() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.settings_window_pos, None);

        cfg.settings_window_pos = Some(PhysicalPoint::new(-1280, 240));
        let toml = cfg.to_toml_string();
        assert!(toml.contains("settings_window_pos = \"-1280,240\""));

        let parsed = AppConfig::from_toml_str(&toml);
        assert_eq!(
            parsed.settings_window_pos,
            Some(PhysicalPoint::new(-1280, 240))
        );
    }

    #[test]
    fn skip_pos_save_ignores_small_rounding_jitter() {
        let base = Some(PhysicalPoint::new(490, 206));
        assert!(should_skip_pos_save(PhysicalPoint::new(491, 205), base));
        assert!(!should_skip_pos_save(PhysicalPoint::new(495, 206), base));
        assert!(!should_skip_pos_save(PhysicalPoint::new(490, 206), None));
    }
}
