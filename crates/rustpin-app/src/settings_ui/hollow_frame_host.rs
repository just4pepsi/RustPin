//! Slint 镂空选区四边边框宿主模块。
//!
//! 用 4 条 3px 宽/高的无边框置顶 [`HollowEdgeWindow`] 围住选区外沿：
//! 选区内部完全没有窗口覆盖，点击、滚轮与抓屏 100% 直达底层目标窗口，天然跨平台且避免 Win10 `WDA_EXCLUDEFROMCAPTURE` 黑框问题。

use rustpin_core::{PhysicalRect, Rgba};

use super::*;

const EDGE_THICKNESS: i32 = 3;

pub(super) struct HollowFrameSlot {
    edges: [slint::Weak<HollowEdgeWindow>; 4],
}

impl HollowFrameSlot {
    fn hide_all(&self) {
        for weak in &self.edges {
            if let Some(w) = weak.upgrade() {
                let _ = w.hide();
            }
        }
    }

    fn set_color(&self, color: Rgba) {
        let c = Color::from_argb_u8(color.a, color.r, color.g, color.b);
        for weak in &self.edges {
            if let Some(w) = weak.upgrade() {
                w.set_edge_color(c);
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub(super) fn apply_passthrough_noactivate_styles(title: &str, exclude_capture: bool) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongW, SetWindowLongW, GWL_EXSTYLE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };
    let Some(hwnd_raw) = pin_host::find_pin_hwnd(title) else {
        return false;
    };
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let next = (ex | WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0)
            & !WS_EX_APPWINDOW.0;
        if next != ex {
            SetWindowLongW(hwnd, GWL_EXSTYLE, next as i32);
        }
    }
    if exclude_capture {
        crate::floating_ui::exclude_window_from_capture(hwnd)
    } else {
        false
    }
}

#[cfg(not(target_os = "windows"))]
pub(super) fn apply_passthrough_noactivate_styles(_title: &str, _exclude_capture: bool) -> bool {
    false
}

fn edge_rects(rect: PhysicalRect) -> [(i32, i32, u32, u32); 4] {
    let p = EDGE_THICKNESS;
    let w = rect.width as i32;
    let h = rect.height as i32;
    [
        // 顶边（含四角）
        (rect.x - p, rect.y - p, (w + p * 2).max(1) as u32, p as u32),
        // 底边（含四角）
        (
            rect.x - p,
            rect.bottom(),
            (w + p * 2).max(1) as u32,
            p as u32,
        ),
        // 左边
        (rect.x - p, rect.y, p as u32, h.max(1) as u32),
        // 右边
        (rect.right(), rect.y, p as u32, h.max(1) as u32),
    ]
}

pub(super) fn show_hollow_frame_on_slint_thread(id: u64, rect: PhysicalRect, color: Rgba) {
    hide_hollow_frame_on_slint_thread(id);
    if rect.is_empty() {
        return;
    }
    let c = Color::from_argb_u8(color.a, color.r, color.g, color.b);
    let rects = edge_rects(rect);
    let mut created: Vec<(String, HollowEdgeWindow)> = Vec::with_capacity(4);
    for (idx, (x, y, w, h)) in rects.into_iter().enumerate() {
        let win = match HollowEdgeWindow::new() {
            Ok(win) => win,
            Err(err) => {
                error!("创建 HollowEdgeWindow 失败 (edge {idx}): {err}");
                for (_, prev) in created {
                    let _ = prev.hide();
                }
                return;
            }
        };
        let title = format!("RustPin.HollowEdge#{id}-{idx}");
        win.set_win_title(title.clone().into());
        win.set_edge_color(c);
        win.window()
            .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(w, h)));
        win.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(x, y),
        ));
        created.push((title, win));
    }

    let edges = [
        created[0].1.as_weak(),
        created[1].1.as_weak(),
        created[2].1.as_weak(),
        created[3].1.as_weak(),
    ];
    for (title, win) in created {
        if let Err(err) = win.show() {
            error!("显示 HollowEdgeWindow 失败: {err}");
            continue;
        }
        let _ = apply_passthrough_noactivate_styles(&title, false);
    }

    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.hollow_frames.insert(id, HollowFrameSlot { edges });
        }
    });
}

pub(super) fn set_hollow_frame_color_on_slint_thread(id: u64, color: Rgba) {
    SLINT_CTX.with(|slot| {
        if let Some(frame) = slot
            .borrow()
            .as_ref()
            .and_then(|ctx| ctx.hollow_frames.get(&id))
        {
            frame.set_color(color);
        }
    });
}

pub(super) fn hide_hollow_frame_on_slint_thread(id: u64) {
    let removed = SLINT_CTX.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.hollow_frames.remove(&id))
    });
    if let Some(frame) = removed {
        frame.hide_all();
    }
}
