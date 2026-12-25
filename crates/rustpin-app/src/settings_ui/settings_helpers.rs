//! 设置中心辅助转换与系统环境工具函数。
//!
//! 集中放置配置→UI 属性映射、操作系统环境信息格式化、快捷键文本规范化以及外部链接/目录打开等纯逻辑与系统调用。

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::Ordering;

use rustpin_ocr::model_file_names;
use rustpin_platform::parse_hotkey;
use slint::Color;

use crate::config::AppConfig;
use crate::theme;
use crate::updater::{cached_available_update, CURRENT_VERSION};

use super::{SettingsWindow, PP_OCR_DOWNLOADING};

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

fn translation_target_lang_to_index(key: &str) -> i32 {
    match key {
        "zh-CN" | "zh" => 1,
        "en" => 2,
        "ja" => 3,
        "ko" => 4,
        _ => 0,
    }
}

pub(super) fn sync_translation_provider_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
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

pub(super) fn apply_config_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
    let dark = config_prefers_dark(cfg);
    win.set_dark_mode(dark);
    win.set_app_version(format!("v{CURRENT_VERSION}").into());
    let (env_badge, _) = os_env_badge_and_copy_text();
    win.set_env_badge_text(env_badge.into());
    win.set_has_update_badge(cfg.auto_check_update && cached_available_update().is_some());

    // 系统
    let theme_idx = match cfg.theme_mode.as_str() {
        "light" => 1,
        "dark" => 2,
        _ => 0,
    };
    win.set_theme_mode_index(theme_idx);
    win.set_auto_start(cfg.auto_start);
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
    win.set_trans_provider_index(translation_provider_to_index(&cfg.translation_provider));
    win.set_trans_target_lang_index(translation_target_lang_to_index(
        &cfg.translation_target_lang,
    ));
    sync_translation_provider_to_ui(win, cfg);

    // 快捷键
    win.set_hotkey_capture(cfg.hotkey_capture.clone().into());
    win.set_hotkey_quick_copy(cfg.hotkey_quick_copy.clone().into());
    win.set_hotkey_delayed(cfg.hotkey_delayed_capture.clone().into());
    win.set_hotkey_pin(cfg.hotkey_pin.clone().into());
    win.set_hotkey_toggle_pins(cfg.hotkey_toggle_pins.clone().into());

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

/// 将 Slint `key-pressed` 传入的 `event.text` 与修饰键转换为标准快捷键字符串。
pub(super) fn slint_key_to_hotkey_spec(
    key_text: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
) -> Option<String> {
    let mut chars = key_text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let key_name = match ch {
        // Slint 内部 Private Use Area 功能键与方向键映射
        '\u{F704}'..='\u{F71B}' => {
            let n = (ch as u32) - 0xF704 + 1;
            format!("F{n}")
        }
        '\u{F700}' => "Up".to_string(),
        '\u{F701}' => "Down".to_string(),
        '\u{F702}' => "Left".to_string(),
        '\u{F703}' => "Right".to_string(),
        '\u{F727}' => "Insert".to_string(),
        '\u{007F}' | '\u{F728}' => "Delete".to_string(),
        '\u{F729}' => "Home".to_string(),
        '\u{F72B}' => "End".to_string(),
        '\u{F72C}' => "PageUp".to_string(),
        '\u{F72D}' => "PageDown".to_string(),
        '\t' => "Tab".to_string(),
        ' ' => "Space".to_string(),
        c if c.is_ascii_alphanumeric() => c.to_ascii_uppercase().to_string(),
        '`' | '~' => "~".to_string(),
        ',' | '.' | '-' | '=' | '[' | ']' | ';' | '\'' | '/' | '\\' => ch.to_string(),
        _ => return None,
    };
    let mut parts = Vec::with_capacity(4);
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    parts.push(&key_name);
    let candidate = parts.join("+");
    parse_hotkey(&candidate).map(|p| p.label)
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

#[cfg(target_os = "linux")]
pub(super) fn open_folder(path: &PathBuf) {
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("xdg-open").arg(path).spawn();
}
