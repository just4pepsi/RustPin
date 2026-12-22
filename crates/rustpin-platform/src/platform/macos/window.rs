//! macOS 顶层可见窗口枚举实现（复用跨平台 `xcap::Window`）。

use rustpin_core::PhysicalRect;
use xcap::Window;

use crate::traits::SnapWindow;

pub fn enumerate_visible_windows(virtual_bounds: PhysicalRect) -> Vec<SnapWindow> {
    let self_pid = std::process::id();
    let Ok(windows) = Window::all() else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(windows.len());
    for win in windows {
        if win.is_minimized().unwrap_or(true) {
            continue;
        }
        if win.pid().unwrap_or(0) == self_pid {
            continue;
        }
        let (Ok(x), Ok(y), Ok(w), Ok(h)) = (win.x(), win.y(), win.width(), win.height()) else {
            continue;
        };
        let raw = PhysicalRect::new(x, y, w, h);
        let Some(clipped) = virtual_bounds.intersect(&raw) else {
            continue;
        };
        if clipped.width >= 16 && clipped.height >= 16 {
            out.push(SnapWindow {
                handle: win.id().unwrap_or(0) as isize,
                bounds: clipped,
                elements: Vec::new(),
            });
        }
    }
    out
}
