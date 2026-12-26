//! 手写零依赖 TOML 序列化与反序列化实现。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};
use rustpin_platform::{
    DEFAULT_CAPTURE_HOTKEY, DEFAULT_PIN_HOTKEY, DEFAULT_QUICK_COPY_HOTKEY,
    DEFAULT_TOGGLE_PINS_HOTKEY,
};

use super::keys::{
    arrow_style_key, escape_toml, format_hex_rgb, line_style_key, mosaic_effect_key,
    normalize_theme_color, parse_arrow_style, parse_line_style, parse_mosaic_effect,
    parse_shape_kind, parse_step_format, parse_stroke_mode, parse_theme_color, shape_kind_key,
    step_format_key, stroke_mode_key, unescape_toml,
};
use super::AppConfig;

impl AppConfig {
    pub fn to_toml_string(&self) -> String {
        let mut out = String::new();
        out.push_str("# RustPin 配置文件\n");
        out.push_str(&format!("auto_save = {}\n", self.auto_save));
        out.push_str(&format!("save_dir = \"{}\"\n", escape_toml(&self.save_dir)));
        out.push_str(&format!(
            "file_prefix = \"{}\"\n",
            escape_toml(&self.file_prefix)
        ));
        out.push_str(&format!(
            "save_name_format = \"{}\"\n",
            escape_toml(&self.save_name_format)
        ));
        out.push_str(&format!(
            "pin_card_style = \"{}\"\n",
            escape_toml(&self.pin_card_style)
        ));
        if !self.pin_border_color.is_empty() {
            out.push_str(&format!(
                "pin_border_color = \"{}\"\n",
                escape_toml(&self.pin_border_color)
            ));
        }
        out.push_str(&format!("pin_border_width = {}\n", self.pin_border_width));
        out.push_str(&format!("pin_corner_radius = {}\n", self.pin_corner_radius));
        out.push_str(&format!(
            "pin_double_click = \"{}\"\n",
            escape_toml(&self.pin_double_click)
        ));
        out.push_str(&format!(
            "pin_default_topmost = {}\n",
            self.pin_default_topmost
        ));
        out.push_str(&format!(
            "ocr_engine = \"{}\"\n",
            escape_toml(&self.ocr_engine)
        ));
        out.push_str(&format!(
            "ocr_fallback_windows = {}\n",
            self.ocr_fallback_windows
        ));
        out.push_str(&format!(
            "local_ocr_bridge = \"{}\"\n",
            escape_toml(&self.local_ocr_bridge)
        ));
        out.push_str(&format!(
            "local_ocr_exe = \"{}\"\n",
            escape_toml(&self.local_ocr_exe)
        ));
        out.push_str(&format!(
            "local_ocr_dir = \"{}\"\n",
            escape_toml(&self.local_ocr_dir)
        ));
        out.push_str(&format!(
            "pp_ocr_worker = \"{}\"\n",
            escape_toml(&self.pp_ocr_worker)
        ));
        out.push_str(&format!(
            "pp_ocr_models = \"{}\"\n",
            escape_toml(&self.pp_ocr_models)
        ));
        out.push_str(&format!(
            "pp_ocr_model_size = \"{}\"\n",
            escape_toml(&self.pp_ocr_model_size)
        ));
        out.push_str(&format!(
            "ai_ocr_protocol = \"{}\"\n",
            escape_toml(&self.ai_ocr_protocol)
        ));
        out.push_str(&format!(
            "ai_ocr_endpoint = \"{}\"\n",
            escape_toml(&self.ai_ocr_endpoint)
        ));
        out.push_str(&format!(
            "ai_ocr_model = \"{}\"\n",
            escape_toml(&self.ai_ocr_model)
        ));
        out.push_str(&format!(
            "ai_ocr_api_key = \"{}\"\n",
            escape_toml(&self.ai_ocr_api_key)
        ));
        out.push_str(&format!("auto_start = {}\n", self.auto_start));
        out.push_str(&format!("run_as_admin = {}\n", self.run_as_admin));
        if !self.auto_start_exe.is_empty() {
            out.push_str(&format!(
                "auto_start_exe = \"{}\"\n",
                escape_toml(&self.auto_start_exe)
            ));
        }
        out.push_str(&format!("notify_on_startup = {}\n", self.notify_on_startup));
        out.push_str(&format!(
            "theme_mode = \"{}\"\n",
            escape_toml(&self.theme_mode)
        ));
        out.push_str(&format!(
            "theme_accent = \"{}\"\n",
            escape_toml(&self.theme_accent)
        ));
        out.push_str(&format!("app_icon = \"{}\"\n", escape_toml(&self.app_icon)));
        out.push_str(&format!(
            "theme_surface = \"{}\"\n",
            escape_toml(&self.theme_surface)
        ));
        out.push_str(&format!("toolbar_scale = {}\n", self.toolbar_scale));
        out.push_str(&format!(
            "toolbar_radius_style = \"{}\"\n",
            escape_toml(&self.toolbar_radius_style)
        ));
        out.push_str(&format!("toolbar_opacity = {}\n", self.toolbar_opacity));
        let norm_order = super::normalize_toolbar_order(&self.toolbar_order);
        let norm_hidden = super::normalize_toolbar_hidden(&self.toolbar_hidden, &norm_order);
        out.push_str(&format!(
            "toolbar_order = \"{}\"\n",
            escape_toml(&norm_order.join(","))
        ));
        if !norm_hidden.is_empty() {
            out.push_str(&format!(
                "toolbar_hidden = \"{}\"\n",
                escape_toml(&norm_hidden.join(","))
            ));
        }
        let rec_order = super::normalize_toolbar_order_for(
            super::ToolbarKind::Record,
            &self.record_toolbar_order,
        );
        let rec_hidden = super::normalize_toolbar_hidden_for(
            super::ToolbarKind::Record,
            &self.record_toolbar_hidden,
            &rec_order,
        );
        out.push_str(&format!(
            "record_toolbar_order = \"{}\"\n",
            escape_toml(&rec_order.join(","))
        ));
        if !rec_hidden.is_empty() {
            out.push_str(&format!(
                "record_toolbar_hidden = \"{}\"\n",
                escape_toml(&rec_hidden.join(","))
            ));
        }
        let demo_order =
            super::normalize_toolbar_order_for(super::ToolbarKind::Demo, &self.demo_toolbar_order);
        let demo_hidden = super::normalize_toolbar_hidden_for(
            super::ToolbarKind::Demo,
            &self.demo_toolbar_hidden,
            &demo_order,
        );
        out.push_str(&format!(
            "demo_toolbar_order = \"{}\"\n",
            escape_toml(&demo_order.join(","))
        ));
        if !demo_hidden.is_empty() {
            out.push_str(&format!(
                "demo_toolbar_hidden = \"{}\"\n",
                escape_toml(&demo_hidden.join(","))
            ));
        }
        out.push_str(&format!(
            "theme_button_color = \"{}\"\n",
            escape_toml(&self.theme_button_color)
        ));
        out.push_str(&format!(
            "theme_button_hover_color = \"{}\"\n",
            escape_toml(&self.theme_button_hover_color)
        ));
        out.push_str(&format!(
            "theme_border_color = \"{}\"\n",
            escape_toml(&self.theme_border_color)
        ));
        out.push_str(&format!(
            "theme_control_border_color = \"{}\"\n",
            escape_toml(&self.theme_control_border_color)
        ));
        out.push_str(&format!(
            "update_source = \"{}\"\n",
            escape_toml(&self.update_source)
        ));
        out.push_str(&format!("auto_check_update = {}\n", self.auto_check_update));
        out.push_str(&format!(
            "update_check_interval = \"{}\"\nlast_check_time = {}\nupdate_retry_at = {}\nupdate_failures = {}\n",
            self.update_check_interval,
            self.last_check_time,
            self.update_retry_at,
            self.update_failures
        ));
        if !self.skipped_version.is_empty() {
            out.push_str(&format!(
                "skipped_version = \"{}\"\n",
                escape_toml(&self.skipped_version)
            ));
        }
        if !self.update_etag.is_empty() {
            out.push_str(&format!(
                "update_etag = \"{}\"\n",
                escape_toml(&self.update_etag)
            ));
        }
        if !self.ignored_update_version.trim().is_empty() {
            out.push_str(&format!(
                "ignored_update_version = \"{}\"\n",
                escape_toml(&self.ignored_update_version)
            ));
        }
        out.push_str(&format!(
            "show_shortcut_guide = {}\n",
            self.show_shortcut_guide
        ));
        out.push_str(&format!(
            "default_window_snap = {}\n",
            self.default_window_snap
        ));
        out.push_str(&format!("record_delay_secs = {}\n", self.record_delay_secs));
        out.push_str(&format!(
            "record_format = \"{}\"\n",
            escape_toml(&self.record_format)
        ));
        out.push_str(&format!("record_fps = {}\n", self.record_fps));
        out.push_str(&format!(
            "record_system_audio = {}\n",
            self.record_system_audio
        ));
        out.push_str(&format!("record_mic_audio = {}\n", self.record_mic_audio));
        out.push_str(&format!(
            "record_show_input_hud = {}\n",
            self.record_show_input_hud
        ));
        out.push_str("shortcuts_v2 = true\n");
        out.push_str(&format!(
            "hotkey_capture = \"{}\"\n",
            escape_toml(&self.hotkey_capture)
        ));
        out.push_str(&format!(
            "hotkey_quick_copy = \"{}\"\n",
            escape_toml(&self.hotkey_quick_copy)
        ));
        out.push_str(&format!(
            "hotkey_delayed_capture = \"{}\"\n",
            escape_toml(&self.hotkey_delayed_capture)
        ));
        out.push_str(&format!(
            "hotkey_fullscreen = \"{}\"\n",
            escape_toml(&self.hotkey_fullscreen)
        ));
        out.push_str(&format!(
            "hotkey_record = \"{}\"\n",
            escape_toml(&self.hotkey_record)
        ));
        out.push_str(&format!(
            "hotkey_demo_canvas = \"{}\"\n",
            escape_toml(&self.hotkey_demo_canvas)
        ));
        out.push_str(&format!(
            "hotkey_image_editor = \"{}\"\n",
            escape_toml(&self.hotkey_image_editor)
        ));
        out.push_str(&format!(
            "hotkey_pin = \"{}\"\n",
            escape_toml(&self.hotkey_pin)
        ));
        out.push_str(&format!(
            "hotkey_toggle_pins = \"{}\"\n",
            escape_toml(&self.hotkey_toggle_pins)
        ));
        out.push_str(&format!(
            "hotkey_restore_pin = \"{}\"\n",
            escape_toml(&self.hotkey_restore_pin)
        ));
        out.push_str(&format!(
            "hotkey_open_history = \"{}\"\n",
            escape_toml(&self.hotkey_open_history)
        ));
        out.push_str(&format!(
            "hotkey_clipboard_popup = \"{}\"\n",
            escape_toml(&self.hotkey_clipboard_popup)
        ));
        out.push_str(&format!(
            "hotkey_quick_translate = \"{}\"\n",
            escape_toml(&self.hotkey_quick_translate)
        ));
        if !self.recent_colors.is_empty() {
            out.push_str(&format!(
                "recent_colors = \"{}\"\n",
                escape_toml(&self.recent_colors.join("|"))
            ));
        }
        if let Some(r) = self.last_selection {
            out.push_str(&format!(
                "last_selection = \"{},{},{},{}\"\n",
                r.x, r.y, r.width, r.height
            ));
        }
        if let Some(p) = self.settings_window_pos {
            out.push_str(&format!("settings_window_pos = \"{},{}\"\n", p.x, p.y));
        }
        let a = &self.annotation;
        let palette_csv = a
            .palette
            .iter()
            .map(|&c| format_hex_rgb(c))
            .collect::<Vec<_>>()
            .join(",");
        out.push_str(&format!("anno_palette = \"{palette_csv}\"\n"));
        out.push_str(&format!("anno_color = \"{}\"\n", format_hex_rgb(a.color)));
        out.push_str(&format!("anno_thickness = {}\n", a.thickness));
        out.push_str(&format!(
            "anno_shape_kind = \"{}\"\n",
            shape_kind_key(a.shape_kind)
        ));
        out.push_str(&format!("anno_shape_filled = {}\n", a.shape_filled));
        out.push_str(&format!(
            "anno_shape_corner_radius = {}\n",
            a.shape_corner_radius
        ));
        out.push_str(&format!(
            "anno_line_style = \"{}\"\n",
            line_style_key(a.line_style)
        ));
        out.push_str(&format!(
            "anno_arrow_style = \"{}\"\n",
            arrow_style_key(a.arrow_style)
        ));
        out.push_str(&format!("anno_text_size = {}\n", a.text_size));
        out.push_str(&format!("anno_text_bold = {}\n", a.text_bold));
        out.push_str(&format!("anno_text_italic = {}\n", a.text_italic));
        out.push_str(&format!("anno_text_outline = {}\n", a.text_outline));
        out.push_str(&format!(
            "anno_step_format = \"{}\"\n",
            step_format_key(a.step_format)
        ));
        out.push_str(&format!("anno_step_size = {}\n", a.step_size));
        out.push_str(&format!(
            "anno_mosaic_mode = \"{}\"\n",
            stroke_mode_key(a.mosaic_mode)
        ));
        out.push_str(&format!(
            "anno_mosaic_effect = \"{}\"\n",
            mosaic_effect_key(a.mosaic_effect)
        ));
        out.push_str(&format!("anno_mosaic_strength = {}\n", a.mosaic_strength));
        out.push_str(&format!(
            "anno_mosaic_brush_size = {}\n",
            a.mosaic_brush_size
        ));
        out.push_str(&format!(
            "anno_eraser_mode = \"{}\"\n",
            stroke_mode_key(a.eraser_mode)
        ));
        out.push_str(&format!("anno_eraser_size = {}\n", a.eraser_size));
        out.push_str(&format!(
            "anno_watermark_text = \"{}\"\n",
            escape_toml(&a.watermark_text)
        ));
        out.push_str(&format!(
            "anno_watermark_color = \"{}\"\n",
            format_hex_rgb(a.watermark_color)
        ));
        out.push_str(&format!("anno_watermark_size = {}\n", a.watermark_size));
        out.push_str(&format!(
            "anno_watermark_opacity = {}\n",
            a.watermark_opacity
        ));
        out.push_str(&format!("anno_watermark_angle = {}\n", a.watermark_angle));
        out.push_str(&format!(
            "anno_watermark_spacing = {}\n",
            a.watermark_spacing
        ));
        out.push_str(&format!(
            "anno_arrow_group_polyline = {}\n",
            a.arrow_group_polyline
        ));
        out.push_str(&format!(
            "anno_text_group_watermark = {}\n",
            a.text_group_watermark
        ));
        let sc = &self.sys_shortcuts;
        out.push_str(&format!(
            "\n[system_shortcuts]\ncopy = \"{}\"\nsave = \"{}\"\nundo = \"{}\"\nredo = \"{}\"\npin = \"{}\"\nselect_all = \"{}\"\ntoggle_snap = \"{}\"\nrestore_selection = \"{}\"\nrepeat_selection = \"{}\"\nruler = \"{}\"\ncopy_color = \"{}\"\ntranslate = \"{}\"\nlong_screenshot = \"{}\"\nrecord_selection = \"{}\"\ntoggle_whiteboard = \"{}\"\nrec_toggle = \"{}\"\nrec_pause = \"{}\"\nrec_system_audio = \"{}\"\nrec_mic_audio = \"{}\"\nrec_annotate = \"{}\"\nrec_hud = \"{}\"\n",
            escape_toml(&sc.copy),
            escape_toml(&sc.save),
            escape_toml(&sc.undo),
            escape_toml(&sc.redo),
            escape_toml(&sc.pin),
            escape_toml(&sc.select_all),
            escape_toml(&sc.toggle_snap),
            escape_toml(&sc.restore_selection),
            escape_toml(&sc.repeat_selection),
            escape_toml(&sc.ruler),
            escape_toml(&sc.copy_color),
            escape_toml(&sc.translate),
            escape_toml(&sc.long_screenshot),
            escape_toml(&sc.record_selection),
            escape_toml(&sc.toggle_whiteboard),
            escape_toml(&sc.rec_toggle),
            escape_toml(&sc.rec_pause),
            escape_toml(&sc.rec_system_audio),
            escape_toml(&sc.rec_mic_audio),
            escape_toml(&sc.rec_annotate),
            escape_toml(&sc.rec_hud),
        ));
        out.push_str(&format!(
            "\n[translation]\nprovider = \"{}\"\ntarget_lang = \"{}\"\n",
            escape_toml(&self.translation_provider),
            escape_toml(&self.translation_target_lang)
        ));
        out.push_str(&format!(
            "\n[translation.ai]\nendpoint = \"{}\"\nmodel = \"{}\"\napi_key = \"{}\"\n",
            escape_toml(&self.translation_ai_endpoint),
            escape_toml(&self.translation_ai_model),
            escape_toml(&self.translation_ai_api_key)
        ));
        out.push_str(&format!(
            "\n[translation.deepl]\nendpoint = \"{}\"\napi_key = \"{}\"\n",
            escape_toml(&self.translation_deepl_endpoint),
            escape_toml(&self.translation_deepl_api_key)
        ));
        out.push_str(&format!(
            "\n[translation.baidu]\napp_id = \"{}\"\nsecret_key = \"{}\"\n",
            escape_toml(&self.translation_baidu_app_id),
            escape_toml(&self.translation_baidu_secret_key)
        ));
        out.push_str(&format!(
            "\n[translation.tencent]\nsecret_id = \"{}\"\nsecret_key = \"{}\"\nregion = \"{}\"\n",
            escape_toml(&self.translation_tencent_secret_id),
            escape_toml(&self.translation_tencent_secret_key),
            escape_toml(&self.translation_tencent_region)
        ));
        out.push_str(&format!(
            "\n[translation.youdao]\napp_id = \"{}\"\nsecret_key = \"{}\"\n",
            escape_toml(&self.translation_youdao_app_id),
            escape_toml(&self.translation_youdao_secret_key)
        ));
        out.push_str(&format!(
            "\n[translation.volcano]\naccess_key = \"{}\"\nsecret_key = \"{}\"\n",
            escape_toml(&self.translation_volcano_access_key),
            escape_toml(&self.translation_volcano_secret_key)
        ));
        out.push_str(&format!(
            "\n[translation.microsoft]\napi_key = \"{}\"\nregion = \"{}\"\n",
            escape_toml(&self.translation_microsoft_key),
            escape_toml(&self.translation_microsoft_region)
        ));
        out
    }

    pub fn from_toml_str(src: &str) -> Self {
        let mut cfg = Self::default();
        let mut has_interval = false;
        let mut shortcuts_v2 = false;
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
                "show_shortcut_guide" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.show_shortcut_guide = b;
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
                "file_prefix" => {
                    let s = unescape_toml(val);
                    if !s.is_empty() {
                        cfg.file_prefix = s;
                    }
                }
                "save_name_format" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "datetime" | "timestamp") {
                        cfg.save_name_format = s;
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
                        cfg.pin_corner_radius = v.min(24);
                    }
                }
                "pin_double_click" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "close" | "reset" | "none") {
                        cfg.pin_double_click = s;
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
                    if matches!(
                        s.as_str(),
                        "default" | "light" | "violet" | "emerald" | "coral" | "custom"
                    ) {
                        cfg.app_icon = s;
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
                    cfg.toolbar_order = super::normalize_toolbar_order(&list);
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
                    cfg.record_toolbar_order =
                        super::normalize_toolbar_order_for(super::ToolbarKind::Record, &list);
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
                    cfg.demo_toolbar_order =
                        super::normalize_toolbar_order_for(super::ToolbarKind::Demo, &list);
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
                    if matches!(s.as_str(), "auto" | "cnb" | "github") {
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
        cfg.toolbar_order = super::normalize_toolbar_order(&cfg.toolbar_order);
        cfg.toolbar_hidden =
            super::normalize_toolbar_hidden(&cfg.toolbar_hidden, &cfg.toolbar_order);
        cfg.record_toolbar_order = super::normalize_toolbar_order_for(
            super::ToolbarKind::Record,
            &cfg.record_toolbar_order,
        );
        cfg.record_toolbar_hidden = super::normalize_toolbar_hidden_for(
            super::ToolbarKind::Record,
            &cfg.record_toolbar_hidden,
            &cfg.record_toolbar_order,
        );
        cfg.demo_toolbar_order =
            super::normalize_toolbar_order_for(super::ToolbarKind::Demo, &cfg.demo_toolbar_order);
        cfg.demo_toolbar_hidden = super::normalize_toolbar_hidden_for(
            super::ToolbarKind::Demo,
            &cfg.demo_toolbar_hidden,
            &cfg.demo_toolbar_order,
        );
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
        "save" => sc.save = value,
        "undo" => sc.undo = value,
        "redo" => sc.redo = value,
        "pin" => sc.pin = value,
        "select_all" => sc.select_all = value,
        "toggle_snap" => sc.toggle_snap = value,
        "restore_selection" => sc.restore_selection = value,
        "repeat_selection" => sc.repeat_selection = value,
        "ruler" => sc.ruler = value,
        "copy_color" => sc.copy_color = value,
        "translate" => sc.translate = value,
        "long_screenshot" => sc.long_screenshot = value,
        "record_selection" => sc.record_selection = value,
        "toggle_whiteboard" => sc.toggle_whiteboard = value,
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

#[cfg(test)]
mod tests {
    use super::AppConfig;

    #[test]
    fn round_trips_dual_track_startup_fields() {
        let cfg = AppConfig {
            auto_start: true,
            run_as_admin: true,
            auto_start_exe: r"D:\Tools\RustPin\rustpin.exe".into(),
            ..AppConfig::default()
        };

        let toml = cfg.to_toml_string();
        assert!(toml.contains("auto_start = true"));
        assert!(toml.contains("run_as_admin = true"));
        assert!(toml.contains("auto_start_exe = "));

        let parsed = AppConfig::from_toml_str(&toml);
        assert!(parsed.auto_start);
        assert!(parsed.run_as_admin);
        assert_eq!(parsed.auto_start_exe, cfg.auto_start_exe);
    }

    #[test]
    fn round_trips_appearance_fields_and_clamps_bounds() {
        let cfg = AppConfig {
            theme_mode: "dark".into(),
            theme_accent: "#10B981".into(),
            theme_surface: "warm".into(),
            toolbar_scale: 120,
            toolbar_radius_style: "round".into(),
            toolbar_opacity: 88,
            ..AppConfig::default()
        };
        let toml = cfg.to_toml_string();
        let parsed = AppConfig::from_toml_str(&toml);
        assert_eq!(parsed.theme_mode, "dark");
        assert_eq!(parsed.theme_accent, "#10B981");
        assert_eq!(parsed.theme_surface, "warm");
        assert_eq!(parsed.toolbar_scale, 120);
        assert_eq!(parsed.toolbar_radius_style, "round");
        assert_eq!(parsed.toolbar_opacity, 88);

        let clamped = AppConfig::from_toml_str(
            "toolbar_scale = 300\ntoolbar_opacity = 20\ntheme_accent = \"invalid\"\n",
        );
        assert_eq!(clamped.toolbar_scale, crate::theme::MAX_TOOLBAR_SCALE);
        assert_eq!(clamped.toolbar_opacity, crate::theme::MIN_TOOLBAR_OPACITY);
        assert_eq!(clamped.theme_accent, crate::theme::DEFAULT_ACCENT_HEX);

        let custom_tb = AppConfig {
            app_icon: "emerald".into(),
            pin_border_color: "#F43F5E".into(),
            pin_border_width: 3,
            pin_corner_radius: 12,
            toolbar_order: vec!["pin".into(), "copy".into(), "shape".into()],
            toolbar_hidden: vec!["record_screen".into(), "long_screenshot".into()],
            record_toolbar_order: vec!["pen".into(), "pointer".into()],
            record_toolbar_hidden: vec!["polyline".into()],
            demo_toolbar_order: vec!["whiteboard".into(), "pen".into()],
            demo_toolbar_hidden: vec!["step".into()],
            ..AppConfig::default()
        };
        let parsed_tb = AppConfig::from_toml_str(&custom_tb.to_toml_string());
        assert_eq!(parsed_tb.app_icon, "emerald");
        assert_eq!(parsed_tb.pin_border_color, "#F43F5E");
        assert_eq!(parsed_tb.pin_border_width, 3);
        assert_eq!(parsed_tb.pin_corner_radius, 12);
        assert_eq!(parsed_tb.toolbar_order[0], "pin");
        assert_eq!(parsed_tb.toolbar_order[1], "copy");
        assert_eq!(parsed_tb.toolbar_order.len(), 16);
        assert_eq!(
            parsed_tb.toolbar_hidden,
            vec!["record_screen".to_string(), "long_screenshot".to_string()]
        );
        assert_eq!(parsed_tb.record_toolbar_order[0], "pen");
        assert_eq!(parsed_tb.record_toolbar_order.len(), 12);
        assert_eq!(
            parsed_tb.record_toolbar_hidden,
            vec!["polyline".to_string()]
        );
        assert_eq!(parsed_tb.demo_toolbar_order[0], "whiteboard");
        assert_eq!(parsed_tb.demo_toolbar_order.len(), 14);
        assert_eq!(parsed_tb.demo_toolbar_hidden, vec!["step".to_string()]);
    }
}
