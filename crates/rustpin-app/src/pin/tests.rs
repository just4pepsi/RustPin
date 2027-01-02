//! 贴图圆角与边框合成单元测试。

use super::*;
use rustpin_core::PhysicalRect;

#[test]
fn rounded_card_keeps_its_border_and_source_alpha() {
    let mut frame = CapturedFrame::new(
        PhysicalRect::new(0, 0, 120, 80),
        [0x10, 0xcc, 0x20, 0x80].repeat(120 * 80),
    )
    .unwrap();
    let prefs = PinPrefs {
        border_width: 2,
        corner_radius: 15,
        ..PinPrefs::default()
    };
    let m = PinChromeMetrics::for_prefs(prefs);
    assert_eq!(m.inner_radius, 30.0);
    assert_eq!(m.img_offset_x(), m.shadow_x + 2);
    assert_eq!(m.img_offset_y(), m.shadow_top + 2);
    rustpin_core::frame::apply_corner_radius_alpha(&mut frame.bgra, 120, 80, m.inner_radius as u32);
    for (x, y) in [(0, 0), (0, 79), (119, 0), (119, 79)] {
        assert_eq!(frame.pixel_at_local(x, y).unwrap().a, 0);
    }
    assert_eq!(
        frame.pixel_at_local(60, 40),
        Some(Rgba::new(0x20, 0xcc, 0x10, 0x80))
    );
}

#[test]
fn save_dialog_guards_deduplicate_pin_and_refcount_topmost_suspend() {
    assert!(!save_dialog_suspend_active());
    {
        let _g1 = SaveDialogTopmostGuard::enter();
        assert!(save_dialog_suspend_active());
        {
            let _g2 = SaveDialogTopmostGuard::enter();
            assert!(save_dialog_suspend_active());
        }
        assert!(save_dialog_suspend_active());
    }
    assert!(!save_dialog_suspend_active());

    let id = u64::MAX - 42;
    let first = PinSaveDialogGuard::try_acquire(id);
    assert!(first.is_some());
    assert!(PinSaveDialogGuard::try_acquire(id).is_none());
    let other = PinSaveDialogGuard::try_acquire(id - 1);
    assert!(other.is_some());
    drop(first);
    assert!(PinSaveDialogGuard::try_acquire(id).is_some());
}

#[test]
fn text_and_color_cards_scale_with_display_dpi() {
    let text_1x = render_text_card("Hello RustPin 高分屏测试", 1.0);
    let text_2x = render_text_card("Hello RustPin 高分屏测试", 2.0);
    assert!(
        text_2x.width() >= text_1x.width() * 3 / 2 && text_2x.height() >= text_1x.height() * 3 / 2,
        "text 1x={}x{}, 2x={}x{}",
        text_1x.width(),
        text_1x.height(),
        text_2x.width(),
        text_2x.height()
    );

    let color = Rgba::new(0x25, 0x89, 0xFF, 0xFF);
    let color_1x = render_color_card(color, 1.0);
    let color_2x = render_color_card(color, 2.0);
    assert_eq!(color_1x.width(), 240);
    assert_eq!(color_1x.height(), 112);
    assert_eq!(color_2x.width(), 480);
    assert_eq!(color_2x.height(), 224);
}

#[test]
fn text_card_scales_glyphs_at_fractional_dpi() {
    // 仅检查卡片宽高无法捕捉「画布变大但字形仍按 1× 绘制」的回归。
    let glyph_height = |scale| {
        let card = render_text_card("H", scale);
        card.bgra
            .chunks_exact(card.width() as usize * 4)
            .filter(|row| row.iter().any(|&channel| channel < 200))
            .count() as f32
    };
    let base = glyph_height(1.0);
    assert!(base > 0.0);
    for scale in [1.25, 1.5, 2.0] {
        let height = glyph_height(scale);
        assert!(
            (height - base * scale).abs() <= 2.0,
            "{scale}×: {height}/{base}"
        );
    }
}

#[test]
fn non_ascii_hashtags_are_plain_text() {
    assert_eq!(parse_hex_color("#中"), None);
    assert_eq!(parse_hex_color("#中文"), None);
}

#[test]
fn pin_centered_zoom_keeps_anchor_center_invariant() {
    for (w, h) in [(101, 75), (100, 74), (103, 80)] {
        let frame = CapturedFrame::new(
            PhysicalRect::new(-1850, -200, w, h),
            vec![255u8; (w * h * 4) as usize],
        )
        .unwrap();
        let mut st = PinState::new(frame, PinPrefs::default());
        let initial = st.window_rect();
        let initial_center = (-1850 * 2 + w as i32, -200 * 2 + h as i32);
        // 用二倍物理坐标精确比较半像素，覆盖不对称阴影和负坐标副屏。
        let center = |st: &PinState| {
            let rect = st.window_rect();
            let m = st.metrics();
            (
                2 * rect.x + rect.width as i32,
                2 * rect.y + rect.height as i32 + m.shadow_top - m.shadow_bottom,
            )
        };
        for _ in 0..50 {
            for delta in [60., 30., 15., -15., -30., -60.] {
                st.zoom_by(delta);
                assert_eq!(center(&st), initial_center);
            }
        }
        assert_eq!(st.window_rect(), initial);
        st.prefs.elevated_card = false;
        st.prefs.border_width = 6;
        st.collapsed = true;
        let mut moved = st.window_rect();
        moved.x += 417;
        moved.y -= 35;
        st.moved_to(moved);
        assert!(!st.zoom_by(60.0));
        st.collapsed = false;
        for delta in [-6000., 60., 6000., -30.] {
            st.zoom_by(delta);
            assert_eq!(center(&st), (initial_center.0 + 834, initial_center.1 - 70));
        }
    }
}

#[test]
fn precision_wheel_accumulates_without_forcing_a_resize_per_event() {
    let frame =
        CapturedFrame::new(PhysicalRect::new(0, 0, 160, 56), vec![0; 160 * 56 * 4]).unwrap();
    let mut st = PinState::new(frame, PinPrefs::default());
    let initial = st.window_rect();
    let mut changed = 0;
    for _ in 0..60 {
        changed += usize::from(st.zoom_by(1.0));
    }
    assert!((1..15).contains(&changed));
    assert!((st.scale - 1.1).abs() < 0.0001);
    assert!(st.zoom_by(-60.0));
    assert_eq!(st.window_rect(), initial);
    assert!(!st.zoom_by(f32::NAN));
}

#[test]
fn pin_max_zoom_scale_caps_large_frames_and_allows_small_cards() {
    let small =
        CapturedFrame::new(PhysicalRect::new(0, 0, 300, 200), vec![0u8; 300 * 200 * 4]).unwrap();
    let st_small = PinState::new(small, PinPrefs::default());
    assert_eq!(st_small.max_zoom_scale(), 5.0);

    let large = CapturedFrame::new(
        PhysicalRect::new(0, 0, 1920, 1080),
        vec![0u8; 1920 * 1080 * 4],
    )
    .unwrap();
    let st_large = PinState::new(large, PinPrefs::default());
    assert!((st_large.max_zoom_scale() - (3200.0 / 1920.0)).abs() < 1e-3);
}

#[test]
fn dock_color_picker_prefers_unused_and_balances_overflow() {
    assert_eq!(pick_dock_color_index(&[]), 0);
    assert_eq!(pick_dock_color_index(&[0, 1]), 2);
    assert_eq!(pick_dock_color_index(&[0, 2]), 1);
    let all: Vec<usize> = (0..DOCK_TAB_PALETTE.len()).collect();
    assert_eq!(pick_dock_color_index(&all), 0);
}
