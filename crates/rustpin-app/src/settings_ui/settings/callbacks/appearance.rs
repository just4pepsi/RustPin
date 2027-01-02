//! 设置中心外观分页（主题色、应用图标、贴图外观、三套工具栏排序显隐）回调绑定。

use std::cell::RefCell;
use std::rc::Rc;

use slint::{Color, ComponentHandle};

use crate::config::AppConfig;

#[cfg(target_os = "windows")]
use crate::settings_ui::bridge::native_hwnd;
use crate::settings_ui::bridge::{
    refresh_all_window_icons_on_slint_thread, request_save, sync_palette, sync_toolbar_spec,
    Palette, SettingsWindow, ToolbarSpec,
};
use crate::settings_ui::settings::settings_helpers::{
    apply_config_to_ui, sync_app_icon_previews_to_ui, sync_pin_appearance_to_ui,
    sync_toolbar_items_to_ui,
};

pub(in crate::settings_ui::settings) fn bind_appearance_callbacks(
    win: &SettingsWindow,
    state: &Rc<RefCell<AppConfig>>,
) {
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
                    crate::settings_ui::bridge::show_settings_notice(
                        &w,
                        "请输入有效的 6 位十六进制色值，如 #2589FF",
                        true,
                    );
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
            let filter = "图标/图片 (*.svg;*.png;*.ico;*.jpg;*.jpeg;*.bmp;*.webp)\0*.svg;*.png;*.ico;*.jpg;*.jpeg;*.bmp;*.webp\0所有文件 (*.*)\0*.*\0\0";
            let Some(picked) = rustpin_platform::pick_file_dialog(owner, "选择应用图标", filter, None)
            else {
                return;
            };
            if let Err(err) = crate::app_icon::import_custom_icon(&picked) {
                if let Some(w) = win_weak.upgrade() {
                    crate::settings_ui::bridge::show_settings_notice(&w, err, true);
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
                        crate::settings_ui::bridge::show_settings_notice(
                            &w,
                            "请输入有效的 6 位十六进制色值，如 #2589FF",
                            true,
                        );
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
                &cfg.pin_top_edge_dock,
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
                &cfg.pin_top_edge_dock,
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
                    crate::settings_ui::bridge::show_settings_notice(
                        &w,
                        "至少保留 1 个工具栏按钮",
                        true,
                    );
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
                &cfg.pin_top_edge_dock,
                cfg.pin_default_topmost,
            );
            let icon_key = cfg.app_icon.clone();
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            refresh_all_window_icons_on_slint_thread(&icon_key);
            if let Some(w) = win_weak.upgrade() {
                apply_config_to_ui(&w, &cloned);
                crate::settings_ui::bridge::show_settings_notice(&w, "已恢复默认系统外观", false);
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
                crate::settings_ui::bridge::show_settings_notice(&w, "已恢复默认工具栏外观", false);
            }
        });
    }
}
