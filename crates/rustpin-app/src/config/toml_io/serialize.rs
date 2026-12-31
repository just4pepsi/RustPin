//! AppConfig 零依赖手写 TOML 序列化实现。

use super::super::keys::{
    arrow_style_key, escape_toml, format_hex_rgb, line_style_key, mosaic_effect_key,
    shape_kind_key, step_format_key, stroke_mode_key,
};
use super::super::AppConfig;

impl AppConfig {
    pub fn to_toml_string(&self) -> String {
        let mut out = String::new();
        out.push_str("# RustPin 配置文件\n");
        out.push_str(&format!("auto_save = {}\n", self.auto_save));
        out.push_str(&format!("save_dir = \"{}\"\n", escape_toml(&self.save_dir)));
        out.push_str(&format!(
            "save_name_template = \"{}\"\n",
            escape_toml(&self.save_name_template)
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
        let norm_order = super::super::normalize_toolbar_order(&self.toolbar_order);
        let norm_hidden = super::super::normalize_toolbar_hidden(&self.toolbar_hidden, &norm_order);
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
        let rec_order = super::super::normalize_toolbar_order_for(
            super::super::ToolbarKind::Record,
            &self.record_toolbar_order,
        );
        let rec_hidden = super::super::normalize_toolbar_hidden_for(
            super::super::ToolbarKind::Record,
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
        let demo_order = super::super::normalize_toolbar_order_for(
            super::super::ToolbarKind::Demo,
            &self.demo_toolbar_order,
        );
        let demo_hidden = super::super::normalize_toolbar_hidden_for(
            super::super::ToolbarKind::Demo,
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
            "delayed_capture_secs = {}\n",
            self.delayed_capture_secs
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
        out.push_str(&format!(
            "anno_text_font = \"{}\"\n",
            escape_toml(&a.text_font)
        ));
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
            "\n[system_shortcuts]\ncopy = \"{}\"\nsave = \"{}\"\nundo = \"{}\"\nredo = \"{}\"\nselect_all = \"{}\"\ntoggle_snap = \"{}\"\nrestore_selection = \"{}\"\nrepeat_selection = \"{}\"\nruler = \"{}\"\ncopy_color = \"{}\"\ntranslate = \"{}\"\nlong_screenshot = \"{}\"\nrecord_selection = \"{}\"\ntoggle_whiteboard = \"{}\"\nrec_toggle = \"{}\"\nrec_pause = \"{}\"\nrec_system_audio = \"{}\"\nrec_mic_audio = \"{}\"\nrec_annotate = \"{}\"\nrec_hud = \"{}\"\n",
            escape_toml(&sc.copy),
            escape_toml(&sc.save),
            escape_toml(&sc.undo),
            escape_toml(&sc.redo),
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
}
