//! 在 Slint 软件渲染器中检查实际显示区域，无需连接桌面或修改系统 DPI。

use std::rc::Rc;

use rustpin_core::{CapturedFrame, PhysicalRect, Rgba};
use slint::platform::{
    software_renderer::MinimalSoftwareWindow, Platform, WindowAdapter, WindowEvent,
};
use slint::ComponentHandle;

use super::menu::{compute_pin_menu_logical_height, compute_pin_menu_rect, MENU_LOGICAL_W};
use super::{display, PinWindow};
use crate::pin::{PinPrefs, PinState};
use crate::settings_ui::settings::settings_helpers::ScreenWorkArea;

struct Offscreen;

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(MinimalSoftwareWindow::new(Default::default()))
    }
}

#[test]
fn pin_image_stays_centered_with_physical_borders_at_fractional_dpi() {
    slint::platform::set_platform(Box::new(Offscreen)).unwrap();
    let win = PinWindow::new().unwrap();
    let frame = CapturedFrame::new(
        PhysicalRect::new(0, 0, 101, 75),
        [0, 255, 0, 255].repeat(101 * 75),
    )
    .unwrap();
    let mut st = PinState::new(
        frame,
        PinPrefs {
            border_width: 2,
            border_color: Some(Rgba::new(255, 0, 0, 255)),
            corner_radius: 8,
            elevated_card: false,
            ..PinPrefs::default()
        },
    );
    display::update_content(&win, &st);
    win.show().unwrap();
    let m = st.metrics();
    for scale_factor in [1.0, 1.25, 1.5, 2.0] {
        win.window()
            .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
        for delta in [60.0, 120.0, -180.0] {
            st.zoom_by(delta);
            let rect = st.window_rect();
            display::apply_rect(&win, rect);
            let snapshot = win.window().take_snapshot().unwrap();
            let (w, h) = (snapshot.width(), snapshot.height());
            assert_eq!((w, h), (rect.width, rect.height));
            let pixel = |x, y| snapshot.as_slice()[(y * w + x) as usize];
            let x = m.img_offset_x() as u32;
            let y = m.img_offset_y() as u32;
            assert!(pixel(x, y).g < 128);
            assert!(pixel(x - 1, h / 2).r > 200);
            for (px, py) in [
                (x, h / 2),
                (w - x - 1, h / 2),
                (w / 2, y),
                (w / 2, h - y - 3),
            ] {
                assert!(
                    pixel(px, py).g > 200,
                    "{scale_factor}×, ({px},{py}), {:?}",
                    pixel(px, py)
                );
            }
        }
    }
    win.hide().unwrap();
}

#[test]
fn pin_menu_rect_flips_and_clamps_inside_work_area() {
    let areas = [ScreenWorkArea {
        rect: PhysicalRect::from_ltrb(0, 0, 1920, 1032),
        scale: 1.5,
        is_primary: true,
    }];
    let logical_h = compute_pin_menu_logical_height(true, false);
    // 屏幕中央：向右下方展开
    let center = compute_pin_menu_rect(400, 200, MENU_LOGICAL_W, logical_h, &areas);
    assert_eq!(center.x, 400);
    assert_eq!(center.y, 200);
    assert_eq!(center.width, (MENU_LOGICAL_W * 1.5).round() as u32);
    assert_eq!(center.height, (logical_h * 1.5).round() as u32);

    // 靠右下角：自动向左、向上翻转并保证完整落在工作区内
    let corner = compute_pin_menu_rect(1900, 1010, MENU_LOGICAL_W, logical_h, &areas);
    assert!(corner.x >= areas[0].rect.x);
    assert!(corner.y >= areas[0].rect.y);
    assert!(corner.right() <= areas[0].rect.right());
    assert!(corner.bottom() <= areas[0].rect.bottom());

    // 展开图像处理后高度增加，在矮屏幕下依然不溢出工作区
    let expanded_h = compute_pin_menu_logical_height(true, true);
    assert!(expanded_h > logical_h);
    let expanded = compute_pin_menu_rect(1800, 900, MENU_LOGICAL_W, expanded_h, &areas);
    assert!(expanded.y >= areas[0].rect.y);
    assert!(expanded.bottom() <= areas[0].rect.bottom());
}

#[test]
fn pin_menu_rect_supports_negative_secondary_monitor() {
    let areas = [
        ScreenWorkArea {
            rect: PhysicalRect::from_ltrb(0, 0, 1920, 1032),
            scale: 1.0,
            is_primary: true,
        },
        ScreenWorkArea {
            rect: PhysicalRect::from_ltrb(-1920, 0, 0, 1080),
            scale: 1.25,
            is_primary: false,
        },
    ];
    let logical_h = compute_pin_menu_logical_height(false, false);
    let rect = compute_pin_menu_rect(-50, 950, MENU_LOGICAL_W, logical_h, &areas);
    assert!(rect.x >= -1920);
    assert!(rect.right() <= 0);
    assert!(rect.y >= 0);
    assert!(rect.bottom() <= 1080);
}

#[test]
fn pin_dock_bar_is_top_centered_and_preview_clamps_to_monitor() {
    use super::dock::{
        compute_dock_bar_rect, compute_dock_preview_pos, compute_tab_center_x,
        find_monitor_for_point, is_cursor_in_top_capsule_zone,
    };
    use rustpin_core::MonitorInfo;

    let monitors = [
        MonitorInfo {
            id: 0,
            name: "Primary".into(),
            bounds: PhysicalRect::from_ltrb(0, 0, 2560, 1440),
            dpi: 144, // 1.5x
            is_primary: true,
        },
        MonitorInfo {
            id: 1,
            name: "Left".into(),
            bounds: PhysicalRect::from_ltrb(-1920, 0, 0, 1080),
            dpi: 96, // 1.0x
            is_primary: false,
        },
    ];

    let (m_left, s_left) = find_monitor_for_point(-500, 400, &monitors);
    assert_eq!(m_left, monitors[1].bounds);
    assert!((s_left - 1.0).abs() < 1e-3);

    let bar = compute_dock_bar_rect(monitors[0].bounds, 1.5, 3, false);
    assert_eq!(bar.y, 0);
    assert!(((bar.x + bar.width as i32 / 2) - 1280).abs() <= 1);

    let cx0 = compute_tab_center_x(bar, 1.5, 0);
    let cx2 = compute_tab_center_x(bar, 1.5, 2);
    assert!(cx2 > cx0);

    // 预览图贴近左边缘时自动夹紧在显示器内
    let (px, py) = compute_dock_preview_pos(monitors[1].bounds, 1.0, -1910, 18, 400, 300, 12);
    assert!(px >= -1920);
    assert!(px + 400 <= 0);
    assert!(py >= 0);

    // 仅鼠标指针进入顶部居中胶囊区才触发吸附；屏幕左上角或下方位置均不触发
    assert!(is_cursor_in_top_capsule_zone(1280, 10, bar, 1.5));
    assert!(!is_cursor_in_top_capsule_zone(1280, 120, bar, 1.5));
    assert!(!is_cursor_in_top_capsule_zone(100, 10, bar, 1.5));
}
