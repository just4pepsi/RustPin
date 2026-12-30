//! 在 Slint 软件渲染器中检查实际显示区域，无需连接桌面或修改系统 DPI。

use std::rc::Rc;

use rustpin_core::{CapturedFrame, PhysicalRect, Rgba};
use slint::platform::{
    software_renderer::MinimalSoftwareWindow, Platform, WindowAdapter, WindowEvent,
};
use slint::ComponentHandle;

use super::{display, PinWindow};
use crate::pin::{PinPrefs, PinState};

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
