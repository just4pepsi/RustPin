//! AppConfig TOML 往返序列化单元测试。

use super::super::AppConfig;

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
        app_icon: "stack".into(),
        pin_border_color: "#F43F5E".into(),
        pin_border_width: 3,
        pin_corner_radius: 45,
        toolbar_order: vec!["pin".into(), "copy".into(), "shape".into()],
        toolbar_hidden: vec!["record_screen".into(), "long_screenshot".into()],
        record_toolbar_order: vec!["pen".into(), "pointer".into()],
        record_toolbar_hidden: vec!["polyline".into()],
        demo_toolbar_order: vec!["whiteboard".into(), "pen".into()],
        demo_toolbar_hidden: vec!["step".into()],
        ..AppConfig::default()
    };
    let parsed_tb = AppConfig::from_toml_str(&custom_tb.to_toml_string());
    assert_eq!(parsed_tb.app_icon, "stack");
    assert_eq!(parsed_tb.pin_border_color, "#F43F5E");
    assert_eq!(parsed_tb.pin_border_width, 3);
    assert_eq!(parsed_tb.pin_corner_radius, 45);
    assert_eq!(parsed_tb.toolbar_order[0], "pin");
    assert_eq!(parsed_tb.toolbar_order[1], "copy");
    assert_eq!(parsed_tb.toolbar_order.len(), 16);
    assert_eq!(
        parsed_tb.toolbar_hidden,
        vec!["record_screen".to_string(), "long_screenshot".to_string()]
    );
    assert_eq!(parsed_tb.record_toolbar_order[0], "pen");
    assert_eq!(parsed_tb.record_toolbar_order.len(), 11);
    assert_eq!(
        parsed_tb.record_toolbar_hidden,
        vec!["polyline".to_string()]
    );
    assert_eq!(parsed_tb.demo_toolbar_order[0], "whiteboard");
    assert_eq!(parsed_tb.demo_toolbar_order.len(), 14);
    assert_eq!(parsed_tb.demo_toolbar_hidden, vec!["step".to_string()]);

    // 默认工具栏顺序与默认隐藏集合不写入 TOML；主动清空录屏默认隐藏项时写入空串以保持生效。
    let default_toml = AppConfig::default().to_toml_string();
    assert!(!default_toml.contains("toolbar_order ="));
    assert!(!default_toml.contains("toolbar_hidden ="));
    assert!(!default_toml.contains("record_toolbar_order ="));
    assert!(!default_toml.contains("record_toolbar_hidden ="));
    assert!(!default_toml.contains("demo_toolbar_order ="));
    assert!(!default_toml.contains("demo_toolbar_hidden ="));

    let show_all_rec = AppConfig {
        record_toolbar_hidden: Vec::new(),
        ..AppConfig::default()
    };
    let show_all_toml = show_all_rec.to_toml_string();
    assert!(show_all_toml.contains("record_toolbar_hidden = \"\""));
    let parsed_show_all = AppConfig::from_toml_str(&show_all_toml);
    assert!(parsed_show_all.record_toolbar_hidden.is_empty());
}

#[test]
fn round_trips_history_retention_and_falls_back_on_invalid() {
    for key in ["7d", "30d", "forever"] {
        let cfg = AppConfig {
            history_retention: key.into(),
            ..AppConfig::default()
        };
        let toml = cfg.to_toml_string();
        assert!(toml.contains(&format!("history_retention = \"{key}\"")));
        let parsed = AppConfig::from_toml_str(&toml);
        assert_eq!(parsed.history_retention, key);
    }

    let invalid = AppConfig::from_toml_str("history_retention = \"999d\"\n");
    assert_eq!(invalid.history_retention, "forever");
}
