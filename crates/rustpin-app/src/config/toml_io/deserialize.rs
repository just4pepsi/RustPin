//! AppConfig 零依赖手写 TOML 反序列化与分表解析实现。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};
use rustpin_platform::{
    DEFAULT_CAPTURE_HOTKEY, DEFAULT_PIN_HOTKEY, DEFAULT_QUICK_COPY_HOTKEY,
    DEFAULT_TOGGLE_PINS_HOTKEY,
};

use super::super::keys::{
    normalize_theme_color, parse_arrow_style, parse_line_style, parse_mosaic_effect,
    parse_shape_kind, parse_step_format, parse_stroke_mode, parse_theme_color, unescape_toml,
};
use super::super::AppConfig;

impl AppConfig {
    pub fn from_toml_str(src: &str) -> Self {
        let mut cfg = Self::default();
        let mut has_interval = false;
        let mut shortcuts_v2 = false;
        let mut has_sys_ocr = false;
        let mut record_order_had_legacy_style = false;
        let mut has_save_name_template = false;
        let mut legacy_file_prefix: Option<String> = None;
        let mut legacy_save_name_format: Option<String> = None;
        let mut table = String::new();
        for raw in src.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                table.clear();
                table.push_str(&line[1..line.len() - 1]);
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            if apply_system_shortcuts_table_value(&mut cfg, &table, key, val) {
                if key == "ocr" {
                    has_sys_ocr = true;
                }
                continue;
            }
            if apply_translation_table_value(&mut cfg, &table, key, val) {
                continue;
            }
            match key {
                "auto_save" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.auto_save = b;
                    }
                }
                "save_quick_mode" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.save_quick_mode = b;
                    }
                }
                "auto_start" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.auto_start = b;
                    }
                }
                "run_as_admin" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.run_as_admin = b;
                    }
                }
                "auto_start_exe" => {
                    cfg.auto_start_exe = unescape_toml(val);
                }
                "notify_on_startup" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.notify_on_startup = b;
                    }
                }
                "notification_mode" => {
                    cfg.notification_mode =
                        crate::config::NotificationMode::from_key(&unescape_toml(val))
                            .as_key()
                            .into();
                }
                "history_retention" => {
                    cfg.history_retention =
                        crate::config::HistoryRetention::from_key(&unescape_toml(val))
                            .as_key()
                            .into();
                }
                "show_shortcut_guide" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.show_shortcut_guide = b;
                    }
                }
                "capture_cursor" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.capture_cursor = b;
                    }
                }
                "default_window_snap" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.default_window_snap = b;
                    }
                }
                "record_delay_secs" => {
                    if let Ok(n) = val.parse::<u32>() {
                        if matches!(n, 0 | 1 | 2 | 3 | 5 | 10) {
                            cfg.record_delay_secs = n;
                        }
                    }
                }
                "record_format" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "mp4" | "gif") {
                        cfg.record_format = s;
                    }
                }
                "record_fps" => {
                    if let Ok(n) = val.parse::<u32>() {
                        if matches!(n, 15 | 24 | 30 | 60) {
                            cfg.record_fps = n;
                        }
                    }
                }
                "record_system_audio" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.record_system_audio = b;
                    }
                }
                "record_mic_audio" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.record_mic_audio = b;
                    }
                }
                "record_show_input_hud" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.record_show_input_hud = b;
                    }
                }
                "save_dir" => cfg.save_dir = unescape_toml(val),
                "save_name_template" => {
                    let s = unescape_toml(val);
                    if !s.trim().is_empty() {
                        cfg.save_name_template = s;
                        has_save_name_template = true;
                    }
                }
                "file_prefix" => {
                    let s = unescape_toml(val);
                    if !s.trim().is_empty() {
                        legacy_file_prefix = Some(s);
                    }
                }
                "save_name_format" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "datetime" | "timestamp") {
                        legacy_save_name_format = Some(s);
                    }
                }
                "pin_card_style" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "elevated" | "minimal") {
                        cfg.pin_card_style = s;
                    }
                }
                "pin_border_color" => {
                    let raw = unescape_toml(val);
                    if raw.trim().is_empty() {
                        cfg.pin_border_color.clear();
                    } else if parse_theme_color(&raw).is_some() {
                        cfg.pin_border_color = normalize_theme_color(val, "");
                    }
                }
                "pin_border_width" => {
                    if let Ok(v) = val.parse::<u8>() {
                        cfg.pin_border_width = v.min(6);
                    }
                }
                "pin_corner_radius" => {
                    if let Ok(v) = val.parse::<u8>() {
                        cfg.pin_corner_radius = v.min(100);
                    }
                }
                "pin_double_click" => {
                    let s = unescape_toml(val);
                    if matches!(
                        s.as_str(),
                        "none" | "dock" | "copy" | "copy_and_close" | "close"
                    ) {
                        cfg.pin_double_click = s;
                    }
                }
                "pin_top_edge_dock" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "none" | "snap") {
                        cfg.pin_top_edge_dock = s;
                    }
                }
                "pin_default_topmost" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.pin_default_topmost = b;
                    }
                }
                "ocr_engine" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "local" | "windows" | "pp_ocr" | "ai") {
                        cfg.ocr_engine = s;
                    }
                }
                "ocr_fallback_windows" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.ocr_fallback_windows = b;
                    }
                }
                "local_ocr_bridge" => cfg.local_ocr_bridge = unescape_toml(val),
                "local_ocr_exe" => cfg.local_ocr_exe = unescape_toml(val),
                "local_ocr_dir" => cfg.local_ocr_dir = unescape_toml(val),
                "pp_ocr_worker" => cfg.pp_ocr_worker = unescape_toml(val),
                "pp_ocr_models" => cfg.pp_ocr_models = unescape_toml(val),
                "pp_ocr_model_size" => {
                    let value = unescape_toml(val);
                    if value == "tiny" || value == "small" {
                        cfg.pp_ocr_model_size = value;
                    } else if value == "medium" || value == "middle" {
                        // 旧版 medium 体积过大，迁移至平衡档 small
                        cfg.pp_ocr_model_size = "small".into();
                    }
                }
                "ai_ocr_protocol" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "openai" | "ollama" | "anthropic") {
                        cfg.ai_ocr_protocol = s;
                    }
                }
                "theme_mode" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "light" | "dark" | "system") {
                        cfg.theme_mode = s;
                    }
                }
                "theme_accent" => {
                    cfg.theme_accent = normalize_theme_color(val, crate::theme::DEFAULT_ACCENT_HEX);
                }
                "app_icon" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "default" | "stack" | "r_blue" | "custom") {
                        cfg.app_icon = s;
                    } else if matches!(s.as_str(), "light" | "violet" | "emerald" | "coral") {
                        cfg.app_icon = "default".into();
                    }
                }
                "theme_surface" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "neutral" | "cool" | "warm" | "oled") {
                        cfg.theme_surface = s;
                    }
                }
                "toolbar_scale" => {
                    if let Ok(v) = val.parse::<u16>() {
                        cfg.toolbar_scale = v.clamp(
                            crate::theme::MIN_TOOLBAR_SCALE,
                            crate::theme::MAX_TOOLBAR_SCALE,
                        );
                    }
                }
                "toolbar_radius_style" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "sharp" | "standard" | "round") {
                        cfg.toolbar_radius_style = s;
                    }
                }
                "toolbar_opacity" => {
                    if let Ok(v) = val.parse::<u8>() {
                        cfg.toolbar_opacity = v.clamp(
                            crate::theme::MIN_TOOLBAR_OPACITY,
                            crate::theme::MAX_TOOLBAR_OPACITY,
                        );
                    }
                }
                "toolbar_order" => {
                    let list: Vec<String> = unescape_toml(val)
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    cfg.toolbar_order = super::super::normalize_toolbar_order(&list);
                }
                "toolbar_hidden" => {
                    let list: Vec<String> = unescape_toml(val)
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    cfg.toolbar_hidden = list;
                }
                "record_toolbar_order" => {
                    let list: Vec<String> = unescape_toml(val)
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if list.iter().any(|k| k == "style") {
                        record_order_had_legacy_style = true;
                    }
                    cfg.record_toolbar_order = super::super::normalize_toolbar_order_for(
                        super::super::ToolbarKind::Record,
                        &list,
                    );
                }
                "record_toolbar_hidden" => {
                    let list: Vec<String> = unescape_toml(val)
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    cfg.record_toolbar_hidden = list;
                }
                "demo_toolbar_order" => {
                    let list: Vec<String> = unescape_toml(val)
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    cfg.demo_toolbar_order = super::super::normalize_toolbar_order_for(
                        super::super::ToolbarKind::Demo,
                        &list,
                    );
                }
                "demo_toolbar_hidden" => {
                    let list: Vec<String> = unescape_toml(val)
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    cfg.demo_toolbar_hidden = list;
                }
                "theme_button_color" => {
                    cfg.theme_button_color = normalize_theme_color(val, "#2589FF")
                }
                "theme_button_hover_color" => {
                    cfg.theme_button_hover_color = normalize_theme_color(val, "#1976EB")
                }
                "theme_border_color" => {
                    cfg.theme_border_color = normalize_theme_color(val, "#E2E6ED")
                }
                "theme_control_border_color" => {
                    cfg.theme_control_border_color = normalize_theme_color(val, "#D8DEE8")
                }
                "update_source" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "auto" | "cnb" | "github" | "atomgit") {
                        cfg.update_source = if s == "auto" { "cnb".into() } else { s };
                    }
                }
                "auto_check_update" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.auto_check_update = b;
                    }
                }
                "ignored_update_version" => cfg.ignored_update_version = unescape_toml(val),
                "update_check_interval" => {
                    let value = unescape_toml(val);
                    if matches!(value.as_str(), "daily" | "weekly" | "manual") {
                        cfg.update_check_interval = value;
                        has_interval = true;
                    }
                }
                "last_check_time" => cfg.last_check_time = val.parse().unwrap_or(0),
                "skipped_version" => cfg.skipped_version = unescape_toml(val),
                "update_snoozed_version" => cfg.update_snoozed_version = unescape_toml(val),
                "update_snooze_until" => cfg.update_snooze_until = val.parse().unwrap_or(0),
                "update_etag" => cfg.update_etag = unescape_toml(val),
                "update_retry_at" => cfg.update_retry_at = val.parse().unwrap_or(0),
                "update_failures" => cfg.update_failures = val.parse::<u8>().unwrap_or(0).min(3),
                "ai_ocr_endpoint" => cfg.ai_ocr_endpoint = unescape_toml(val),
                "ai_ocr_model" => cfg.ai_ocr_model = unescape_toml(val),
                "ai_ocr_api_key" => cfg.ai_ocr_api_key = unescape_toml(val),
                "translation_provider" => {
                    let s = unescape_toml(val);
                    if matches!(
                        s.as_str(),
                        "ai" | "deepl" | "baidu" | "tencent" | "youdao" | "volcano" | "microsoft"
                    ) {
                        cfg.translation_provider = s;
                    }
                }
                "translation_target_lang" => {
                    let s = unescape_toml(val);
                    if let Some(lang) = rustpin_ocr::find_language(&s) {
                        cfg.translation_target_lang = lang.code.into();
                    }
                }
                "translation_endpoint" => cfg.translation_endpoint = unescape_toml(val),
                "translation_api_key" => cfg.translation_api_key = unescape_toml(val),
                "translation_app_id" => cfg.translation_app_id = unescape_toml(val),
                "translation_model" => cfg.translation_model = unescape_toml(val),
                "translation_ai_endpoint" => cfg.translation_ai_endpoint = unescape_toml(val),
                "translation_ai_model" => cfg.translation_ai_model = unescape_toml(val),
                "translation_ai_api_key" => cfg.translation_ai_api_key = unescape_toml(val),
                "translation_deepl_endpoint" => cfg.translation_deepl_endpoint = unescape_toml(val),
                "translation_deepl_api_key" => cfg.translation_deepl_api_key = unescape_toml(val),
                "translation_baidu_app_id" => cfg.translation_baidu_app_id = unescape_toml(val),
                "translation_baidu_secret_key" => {
                    cfg.translation_baidu_secret_key = unescape_toml(val)
                }
                "translation_tencent_secret_id" => {
                    cfg.translation_tencent_secret_id = unescape_toml(val)
                }
                "translation_tencent_secret_key" => {
                    cfg.translation_tencent_secret_key = unescape_toml(val)
                }
                "translation_tencent_region" => cfg.translation_tencent_region = unescape_toml(val),
                "translation_youdao_app_id" => cfg.translation_youdao_app_id = unescape_toml(val),
                "translation_youdao_secret_key" => {
                    cfg.translation_youdao_secret_key = unescape_toml(val)
                }
                "translation_volcano_access_key" => {
                    cfg.translation_volcano_access_key = unescape_toml(val)
                }
                "translation_volcano_secret_key" => {
                    cfg.translation_volcano_secret_key = unescape_toml(val)
                }
                "translation_microsoft_key" => cfg.translation_microsoft_key = unescape_toml(val),
                "translation_microsoft_region" => {
                    cfg.translation_microsoft_region = unescape_toml(val)
                }
                "shortcuts_v2" => {
                    if let Ok(b) = val.parse::<bool>() {
                        shortcuts_v2 = b;
                    }
                }
                "hotkey_capture" => cfg.hotkey_capture = unescape_toml(val),
                "hotkey_capture_extra" => {
                    // 旧版多快捷键字段已废弃，读取时平滑忽略
                }
                "hotkey_quick_copy" => cfg.hotkey_quick_copy = unescape_toml(val),
                "delayed_capture_secs" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.delayed_capture_secs = n.clamp(1, 60);
                    }
                }
                "hotkey_delayed_capture" => cfg.hotkey_delayed_capture = unescape_toml(val),
                "hotkey_fullscreen" => cfg.hotkey_fullscreen = unescape_toml(val),
                "hotkey_record" => cfg.hotkey_record = unescape_toml(val),
                "hotkey_demo_canvas" => cfg.hotkey_demo_canvas = unescape_toml(val),
                "hotkey_image_editor" => cfg.hotkey_image_editor = unescape_toml(val),
                "hotkey_pin" => cfg.hotkey_pin = unescape_toml(val),
                "hotkey_toggle_pins" => cfg.hotkey_toggle_pins = unescape_toml(val),
                "hotkey_restore_pin" => cfg.hotkey_restore_pin = unescape_toml(val),
                "hotkey_open_history" => cfg.hotkey_open_history = unescape_toml(val),
                "hotkey_clipboard_popup" => cfg.hotkey_clipboard_popup = unescape_toml(val),
                "hotkey_quick_translate" => cfg.hotkey_quick_translate = unescape_toml(val),
                "recent_colors" => {
                    let s = unescape_toml(val);
                    cfg.recent_colors = s
                        .split('|')
                        .map(str::trim)
                        .filter(|c| !c.is_empty())
                        .take(10)
                        .map(ToString::to_string)
                        .collect();
                }
                "last_selection" => {
                    let s = unescape_toml(val);
                    let parts: Vec<&str> = s.split(',').collect();
                    if parts.len() == 4 {
                        if let (Ok(x), Ok(y), Ok(w), Ok(h)) = (
                            parts[0].parse::<i32>(),
                            parts[1].parse::<i32>(),
                            parts[2].parse::<u32>(),
                            parts[3].parse::<u32>(),
                        ) {
                            if w > 0 && h > 0 {
                                cfg.last_selection = Some(PhysicalRect::new(x, y, w, h));
                            }
                        }
                    }
                }
                "settings_window_pos" => {
                    let s = unescape_toml(val);
                    let parts: Vec<&str> = s.split(',').collect();
                    if parts.len() == 2 {
                        if let (Ok(x), Ok(y)) = (
                            parts[0].trim().parse::<i32>(),
                            parts[1].trim().parse::<i32>(),
                        ) {
                            cfg.settings_window_pos = Some(PhysicalPoint::new(x, y));
                        }
                    }
                }
                "anno_palette" => {
                    let s = unescape_toml(val);
                    let parsed: Vec<Rgba> =
                        s.split(',').filter_map(parse_theme_color).take(6).collect();
                    if parsed.len() == 6 {
                        cfg.annotation.palette.copy_from_slice(&parsed);
                    }
                }
                "anno_color" => {
                    if let Some(c) = parse_theme_color(&unescape_toml(val)) {
                        cfg.annotation.color = c;
                    }
                }
                "anno_thickness" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.annotation.thickness = n.clamp(1, 100);
                    }
                }
                "anno_shape_kind" => {
                    cfg.annotation.shape_kind = parse_shape_kind(&unescape_toml(val));
                }
                "anno_shape_filled" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.annotation.shape_filled = b;
                    }
                }
                "anno_shape_corner_radius" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.annotation.shape_corner_radius = n.min(100);
                    }
                }
                "anno_line_style" => {
                    cfg.annotation.line_style = parse_line_style(&unescape_toml(val));
                }
                "anno_arrow_style" => {
                    cfg.annotation.arrow_style = parse_arrow_style(&unescape_toml(val));
                }
                "anno_text_size" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.annotation.text_size = n.clamp(12, 80);
                    }
                }
                "anno_text_font" => {
                    cfg.annotation.text_font = unescape_toml(val);
                }
                "anno_text_bold" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.annotation.text_bold = b;
                    }
                }
                "anno_text_italic" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.annotation.text_italic = b;
                    }
                }
                "anno_text_outline" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.annotation.text_outline = b;
                    }
                }
                "anno_step_format" => {
                    cfg.annotation.step_format = parse_step_format(&unescape_toml(val));
                }
                "anno_step_size" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.annotation.step_size = n.clamp(18, 90);
                    }
                }
                "anno_mosaic_mode" => {
                    cfg.annotation.mosaic_mode = parse_stroke_mode(&unescape_toml(val));
                }
                "anno_mosaic_effect" => {
                    cfg.annotation.mosaic_effect = parse_mosaic_effect(&unescape_toml(val));
                }
                "anno_mosaic_strength" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.annotation.mosaic_strength = n.clamp(4, 48);
                    }
                }
                "anno_mosaic_brush_size" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.annotation.mosaic_brush_size = n.clamp(6, 100);
                    }
                }
                "anno_eraser_mode" => {
                    cfg.annotation.eraser_mode = parse_stroke_mode(&unescape_toml(val));
                }
                "anno_eraser_size" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.annotation.eraser_size = n.clamp(6, 100);
                    }
                }
                "anno_watermark_text" => {
                    let s = unescape_toml(val);
                    if !s.trim().is_empty() {
                        cfg.annotation.watermark_text = s;
                    }
                }
                "anno_watermark_color" => {
                    if let Some(c) = parse_theme_color(&unescape_toml(val)) {
                        cfg.annotation.watermark_color = c;
                    }
                }
                "anno_watermark_size" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.annotation.watermark_size = n.clamp(12, 64);
                    }
                }
                "anno_watermark_opacity" => {
                    if let Ok(n) = val.parse::<u8>() {
                        cfg.annotation.watermark_opacity = n.clamp(5, 100);
                    }
                }
                "anno_watermark_angle" => {
                    if let Ok(n) = val.parse::<i32>() {
                        if matches!(n, -45 | -30 | 0 | 30) {
                            cfg.annotation.watermark_angle = n;
                        }
                    }
                }
                "anno_watermark_spacing" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.annotation.watermark_spacing = n.clamp(36, 240);
                    }
                }
                "anno_arrow_group_polyline" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.annotation.arrow_group_polyline = b;
                    }
                }
                "anno_text_group_watermark" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.annotation.text_group_watermark = b;
                    }
                }
                "anno_shape_group_spotlight" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.annotation.shape_group_spotlight = b;
                    }
                }
                "anno_pen_group_highlighter" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.annotation.pen_group_highlighter = b;
                    }
                }
                "anno_spotlight_opacity" => {
                    if let Ok(n) = val.parse::<u8>() {
                        cfg.annotation.spotlight_opacity = n.clamp(10, 95);
                    }
                }
                "anno_spotlight_outlined" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.annotation.spotlight_outlined = b;
                    }
                }
                "anno_highlighter_color" => {
                    if let Some(c) = parse_theme_color(&unescape_toml(val)) {
                        cfg.annotation.highlighter_color = c;
                    }
                }
                "anno_highlighter_mode" => {
                    cfg.annotation.highlighter_mode = parse_stroke_mode(&unescape_toml(val));
                }
                "anno_highlighter_blend" => {
                    cfg.annotation.highlighter_blend = match val.trim_matches('"') {
                        "normal" => crate::canvas::BlendMode::Normal,
                        _ => crate::canvas::BlendMode::Multiply,
                    };
                }
                "anno_highlighter_thickness" => {
                    if let Ok(n) = val.parse::<u32>() {
                        cfg.annotation.highlighter_thickness = n.clamp(4, 100);
                    }
                }
                _ => {}
            }
        }
        if !has_interval && !cfg.auto_check_update {
            cfg.update_check_interval = "manual".into();
        }
        if cfg.skipped_version.is_empty() {
            cfg.skipped_version.clone_from(&cfg.ignored_update_version);
        }
        cfg.ignored_update_version.clone_from(&cfg.skipped_version);
        cfg.auto_check_update = cfg.update_check_interval != "manual";
        // 旧版配置把默认全局快捷键写成空串并由运行时隐式回退；迁移一次以保持升级后原有默认键位不变。
        if !shortcuts_v2 {
            if cfg.hotkey_capture.trim().is_empty() {
                cfg.hotkey_capture = DEFAULT_CAPTURE_HOTKEY.into();
            }
            if cfg.hotkey_quick_copy.trim().is_empty() {
                cfg.hotkey_quick_copy = DEFAULT_QUICK_COPY_HOTKEY.into();
            }
            if cfg.hotkey_pin.trim().is_empty() {
                cfg.hotkey_pin = DEFAULT_PIN_HOTKEY.into();
            }
            if cfg.hotkey_toggle_pins.trim().is_empty() {
                cfg.hotkey_toggle_pins = DEFAULT_TOGGLE_PINS_HOTKEY.into();
            }
        }
        // 旧配置无 ocr 字段且用户已把默认 O 绑给其他互斥操作时置空，避免升级后冲突。
        if !has_sys_ocr
            && super::super::find_shortcut_conflict(&cfg, "sys_ocr", &cfg.sys_shortcuts.ocr)
                .is_some()
        {
            cfg.sys_shortcuts.ocr.clear();
        }
        cfg.toolbar_order = super::super::normalize_toolbar_order(&cfg.toolbar_order);
        cfg.toolbar_hidden =
            super::super::normalize_toolbar_hidden(&cfg.toolbar_hidden, &cfg.toolbar_order);
        cfg.record_toolbar_order = super::super::normalize_toolbar_order_for(
            super::super::ToolbarKind::Record,
            &cfg.record_toolbar_order,
        );
        // 旧版双排录屏工具栏包含 "style" 调色盘槽位且默认全展示；升级为单排后自动切换为常用标注精简默认集。
        if record_order_had_legacy_style && cfg.record_toolbar_hidden.is_empty() {
            cfg.record_toolbar_hidden = super::super::default_record_toolbar_hidden();
        }
        cfg.record_toolbar_hidden = super::super::normalize_toolbar_hidden_for(
            super::super::ToolbarKind::Record,
            &cfg.record_toolbar_hidden,
            &cfg.record_toolbar_order,
        );
        cfg.demo_toolbar_order = super::super::normalize_toolbar_order_for(
            super::super::ToolbarKind::Demo,
            &cfg.demo_toolbar_order,
        );
        cfg.demo_toolbar_hidden = super::super::normalize_toolbar_hidden_for(
            super::super::ToolbarKind::Demo,
            &cfg.demo_toolbar_hidden,
            &cfg.demo_toolbar_order,
        );
        if !has_save_name_template
            && (legacy_file_prefix.is_some() || legacy_save_name_format.is_some())
        {
            let prefix = legacy_file_prefix.as_deref().unwrap_or("RustPin").trim();
            let suffix = if legacy_save_name_format.as_deref() == Some("timestamp") {
                "{{timestamp}}"
            } else {
                "{{YYYY-MM-DD_HH-mm-ss}}"
            };
            cfg.save_name_template = format!("{prefix}_{suffix}");
        }
        cfg.migrate_legacy_translation_fields();
        cfg
    }
}

fn apply_system_shortcuts_table_value(
    cfg: &mut AppConfig,
    table: &str,
    key: &str,
    val: &str,
) -> bool {
    if table != "system_shortcuts" {
        return false;
    }
    let value = unescape_toml(val);
    let sc = &mut cfg.sys_shortcuts;
    match key {
        "copy" => sc.copy = value,
        "pin_dock" => sc.pin_dock = value,
        // 已移除独立 copy_text 系统快捷键，静默忽略以兼容旧配置
        "copy_text" => {}
        "save" => sc.save = value,
        "undo" => sc.undo = value,
        "redo" => sc.redo = value,
        // 旧版独立选区贴图快捷键已合并至全局 hotkey_pin（默认 F3），静默忽略以兼容旧配置
        "pin" => {}
        "select_all" => sc.select_all = value,
        "toggle_snap" => sc.toggle_snap = value,
        "restore_selection" => sc.restore_selection = value,
        "repeat_selection" => sc.repeat_selection = value,
        "ruler" => sc.ruler = value,
        "copy_color" => sc.copy_color = value,
        "ocr" => sc.ocr = value,
        "translate" => sc.translate = value,
        "long_screenshot" => sc.long_screenshot = value,
        "record_selection" => sc.record_selection = value,
        "toggle_whiteboard" => sc.toggle_whiteboard = value,
        "toggle_cursor" => sc.toggle_cursor = value,
        "rec_toggle" => sc.rec_toggle = value,
        "rec_pause" => sc.rec_pause = value,
        "rec_system_audio" => sc.rec_system_audio = value,
        "rec_mic_audio" => sc.rec_mic_audio = value,
        "rec_annotate" => sc.rec_annotate = value,
        "rec_hud" => sc.rec_hud = value,
        _ => return false,
    }
    true
}

fn apply_translation_table_value(cfg: &mut AppConfig, table: &str, key: &str, val: &str) -> bool {
    let value = unescape_toml(val);
    match (table, key) {
        ("translation", "provider") => {
            if matches!(
                value.as_str(),
                "ai" | "deepl" | "baidu" | "tencent" | "youdao" | "volcano" | "microsoft"
            ) {
                cfg.translation_provider = value;
            }
        }
        ("translation", "target_lang") => {
            if let Some(lang) = rustpin_ocr::find_language(&value) {
                cfg.translation_target_lang = lang.code.into();
            }
        }
        ("translation.ai", "endpoint") => cfg.translation_ai_endpoint = value,
        ("translation.ai", "model") => cfg.translation_ai_model = value,
        ("translation.ai", "api_key") => cfg.translation_ai_api_key = value,
        ("translation.deepl", "endpoint") => cfg.translation_deepl_endpoint = value,
        ("translation.deepl", "api_key") => cfg.translation_deepl_api_key = value,
        ("translation.baidu", "app_id") => cfg.translation_baidu_app_id = value,
        ("translation.baidu", "secret_key") => cfg.translation_baidu_secret_key = value,
        ("translation.tencent", "secret_id") => cfg.translation_tencent_secret_id = value,
        ("translation.tencent", "secret_key") => cfg.translation_tencent_secret_key = value,
        ("translation.tencent", "region") => cfg.translation_tencent_region = value,
        ("translation.youdao", "app_id") => cfg.translation_youdao_app_id = value,
        ("translation.youdao", "secret_key") => cfg.translation_youdao_secret_key = value,
        ("translation.volcano", "access_key") => cfg.translation_volcano_access_key = value,
        ("translation.volcano", "secret_key") => cfg.translation_volcano_secret_key = value,
        ("translation.microsoft", "api_key") => cfg.translation_microsoft_key = value,
        ("translation.microsoft", "region") => cfg.translation_microsoft_region = value,
        _ => return false,
    }
    true
}
