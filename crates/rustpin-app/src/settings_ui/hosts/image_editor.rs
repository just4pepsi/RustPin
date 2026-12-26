//! Slint 独立图像编辑窗口宿主模块。

use crate::image_editor::{decode_local_image, EditorAction, EditorSession};
use crate::settings_ui::bridge::*;
use rustpin_platform::{pick_file_dialog, WindowHandle};

const IMAGE_OPEN_FILTER: &str = "图片文件 (*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp;*.tif;*.tiff)\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp;*.tif;*.tiff\0所有文件 (*.*)\0*.*\0\0";

fn load_image_path_into_editor(id: u64, path: &std::path::Path) {
    let frame = match decode_local_image(path) {
        Ok(f) => f,
        Err(err) => {
            warn!(path = %path.display(), "导入图片失败: {err}");
            crate::toast::show_pill_error(format!("无法打开图片：{err}"));
            return;
        }
    };
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else { return };
        let Some(entry) = ctx.image_editor_wins.get(&id) else {
            return;
        };
        let Some(w) = entry.win.upgrade() else { return };
        let mut st = entry.session.borrow_mut();
        st.load_frame(frame);
        present_editor_frame(&w, &mut st);
    });
}

#[cfg(target_os = "windows")]
mod drop_target {
    use std::path::PathBuf;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{
        DefSubclassProc, DragAcceptFiles, DragFinish, DragQueryFileW, RemoveWindowSubclass,
        SetWindowSubclass, HDROP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{WM_DROPFILES, WM_NCDESTROY};

    const SUBCLASS_ID: usize = 0x5250_494D;

    unsafe extern "system" fn subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        uid: usize,
        ref_data: usize,
    ) -> LRESULT {
        if msg == WM_DROPFILES {
            let hdrop = HDROP(wparam.0 as *mut _);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            let mut picked: Option<PathBuf> = None;
            if count > 0 {
                let len = DragQueryFileW(hdrop, 0, None) as usize;
                if len > 0 {
                    let mut buf = vec![0u16; len + 1];
                    let written = DragQueryFileW(hdrop, 0, Some(&mut buf)) as usize;
                    if written > 0 {
                        picked = Some(PathBuf::from(String::from_utf16_lossy(&buf[..written])));
                    }
                }
            }
            DragFinish(hdrop);
            if let Some(path) = picked {
                let editor_id = ref_data as u64;
                let _ = slint::invoke_from_event_loop(move || {
                    super::load_image_path_into_editor(editor_id, &path);
                });
            }
            return LRESULT(0);
        }
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), uid);
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }

    pub(in crate::settings_ui) fn install(win: &slint::Window, editor_id: u64) {
        let Some(raw) = crate::settings_ui::bridge::native_hwnd(win) else {
            return;
        };
        let hwnd = HWND(raw as *mut _);
        unsafe {
            DragAcceptFiles(hwnd, true);
            let _ = SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, editor_id as usize);
        }
    }
}

pub(in crate::settings_ui) struct ImageEditorSlot {
    #[allow(dead_code)]
    win: slint::Weak<ImageEditorWindow>,
    #[allow(dead_code)]
    session: std::rc::Rc<RefCell<EditorSession>>,
}

fn present_editor_frame(win: &ImageEditorWindow, session: &mut EditorSession) {
    if let Some((w, h, bgra)) = session.render_if_dirty() {
        win.set_frame_image(bgra_to_slint_image(w, h, bgra));
    }
    let cursor = session.cursor() as i32;
    if win.get_cursor_kind() != cursor {
        win.set_cursor_kind(cursor);
    }
    let was_ime = win.get_ime_active();
    match session.ime_target() {
        Some((px, py, ph)) => {
            let s = win.window().scale_factor().max(1.0);
            win.set_ime_x(px as f32 / s);
            win.set_ime_y(py as f32 / s);
            win.set_ime_height(ph as f32 / s);
            if !was_ime {
                win.set_ime_active(true);
                win.invoke_sync_ime_focus();
            }
        }
        None => {
            if was_ime {
                win.set_ime_active(false);
                win.invoke_sync_ime_focus();
            }
        }
    }
}

fn logical_to_phys(win: &ImageEditorWindow, lx: f32, ly: f32) -> rustpin_core::PhysicalPoint {
    let s = win.window().scale_factor().max(1.0);
    rustpin_core::PhysicalPoint::new((lx * s).round() as i32, (ly * s).round() as i32)
}

fn initial_editor_geometry() -> (i32, i32, i32, i32, f32) {
    if let Ok(monitors) = rustpin_platform::enumerate_monitors() {
        if let Some(primary) = monitors.iter().find(|d| d.is_primary).or(monitors.first()) {
            let b = primary.bounds;
            let s = primary.scale_factor().clamp(1.0, 3.0);
            let work_w = (b.width as i32).max(800);
            let work_h = (b.height as i32).max(600);
            let ideal_w = ((work_w as f32 * 0.72).round() as i32)
                .clamp((860.0 * s).round() as i32, (work_w - 64).max(760));
            let ideal_h = ((work_h as f32 * 0.80).round() as i32)
                .clamp((620.0 * s).round() as i32, (work_h - 64).max(540));
            let win_w = ideal_w.min(work_w - 32).max(720);
            let win_h = ideal_h.min(work_h - 32).max(480);
            let x = b.x + (work_w - win_w) / 2;
            let y = b.y + (work_h - win_h) / 2;
            return (x, y, win_w, win_h, s);
        }
    }
    (120, 80, 1024, 700, 1.0)
}

fn close_editor_slot(id: u64, win: &ImageEditorWindow) {
    win.window().hide().ok();
    let removed = SLINT_CTX.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.image_editor_wins.remove(&id))
    });
    if removed.is_some() {
        crate::image_editor::register_closed();
    }
}

fn handle_editor_action(id: u64, win: &ImageEditorWindow, action: EditorAction) {
    match action {
        EditorAction::None | EditorAction::StartTitleDrag => {}
        EditorAction::Close => close_editor_slot(id, win),
        EditorAction::Minimize => {
            win.window().set_minimized(true);
        }
        EditorAction::SetTopmost(topmost) => {
            win.set_topmost(topmost);
        }
        EditorAction::ImportImage => {
            // 模态文件对话框会运行嵌套消息循环，调用前不应持有任何 RefCell 借用。
            let owner = {
                #[cfg(target_os = "windows")]
                {
                    native_hwnd(win.window()).map_or(WindowHandle::NONE, WindowHandle::new)
                }
                #[cfg(not(target_os = "windows"))]
                {
                    WindowHandle::NONE
                }
            };
            if let Some(path) = pick_file_dialog(owner, "选择要编辑的图片", IMAGE_OPEN_FILTER, None)
            {
                load_image_path_into_editor(id, &path);
            }
        }
        other => {
            crate::image_editor::execute_export_action(other);
        }
    }
}

pub(in crate::settings_ui) fn open_image_editor_on_slint_thread(
    frame: Option<rustpin_core::CapturedFrame>,
) {
    let win = match ImageEditorWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 ImageEditorWindow 失败: {err}");
            return;
        }
    };

    let (x, y, win_w, win_h, scale) = initial_editor_geometry();
    let id = crate::image_editor::register_open();
    let sess_inner = match frame {
        Some(f) => EditorSession::new(f, win_w, win_h, scale),
        None => EditorSession::new_empty(win_w, win_h, scale),
    };
    let session = std::rc::Rc::new(RefCell::new(sess_inner));
    let drag_anchor = std::rc::Rc::new(RefCell::new(None::<(f32, f32)>));
    let flush_timer = std::rc::Rc::new(slint::Timer::default());
    let render_pending = std::rc::Rc::new(std::cell::Cell::new(false));

    win.set_win_title("RustPin 图像编辑".into());
    win.set_topmost(true);
    win.window()
        .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
            win_w as u32,
            win_h as u32,
        )));
    win.window().set_position(slint::WindowPosition::Physical(
        slint::PhysicalPosition::new(x, y),
    ));
    present_editor_frame(&win, &mut session.borrow_mut());

    // 尺寸变化
    {
        let weak = win.as_weak();
        let sess = session.clone();
        win.on_viewport_resized(move |lw, lh| {
            let Some(w) = weak.upgrade() else { return };
            let s = w.window().scale_factor().max(1.0);
            let pw = (lw * s).round().max(1.0) as i32;
            let ph = (lh * s).round().max(1.0) as i32;
            let mut st = sess.borrow_mut();
            st.resize(pw, ph, s);
            present_editor_frame(&w, &mut st);
        });
    }

    // 鼠标移动（含标题栏拖拽；画布拖动/标注通过零延迟单次定时器合并高频指针事件，避免重复整窗渲染与上传）
    {
        let weak = win.as_weak();
        let sess = session.clone();
        let anchor = drag_anchor.clone();
        let timer = flush_timer.clone();
        let pending = render_pending.clone();
        win.on_pointer_moved(move |lx, ly, shift| {
            let Some(w) = weak.upgrade() else { return };
            let title_dragging = sess.borrow().is_title_dragging();
            if title_dragging {
                if let Some((ax, ay)) = *anchor.borrow() {
                    let s = w.window().scale_factor().max(1.0);
                    let dx = ((lx - ax) * s).round() as i32;
                    let dy = ((ly - ay) * s).round() as i32;
                    if dx != 0 || dy != 0 {
                        let cur = w.window().position();
                        w.window().set_position(slint::WindowPosition::Physical(
                            slint::PhysicalPosition::new(cur.x + dx, cur.y + dy),
                        ));
                    }
                }
                return;
            }
            let pt = logical_to_phys(&w, lx, ly);
            {
                let mut st = sess.borrow_mut();
                st.pointer_move(pt, shift);
                let cursor = st.cursor() as i32;
                if w.get_cursor_kind() != cursor {
                    w.set_cursor_kind(cursor);
                }
            }
            if !pending.replace(true) {
                let w_tick = weak.clone();
                let sess_tick = sess.clone();
                let pending_tick = pending.clone();
                timer.start(
                    slint::TimerMode::SingleShot,
                    std::time::Duration::ZERO,
                    move || {
                        pending_tick.set(false);
                        if let Some(w) = w_tick.upgrade() {
                            present_editor_frame(&w, &mut sess_tick.borrow_mut());
                        }
                    },
                );
            }
        });
    }

    // 鼠标按下
    {
        let weak = win.as_weak();
        let sess = session.clone();
        let anchor = drag_anchor.clone();
        let timer = flush_timer.clone();
        let pending = render_pending.clone();
        win.on_pointer_down(move |lx, ly, button, _shift| {
            let Some(w) = weak.upgrade() else { return };
            timer.stop();
            pending.set(false);
            let pt = logical_to_phys(&w, lx, ly);
            let action = {
                let mut st = sess.borrow_mut();
                let act = st.pointer_down(pt, button);
                present_editor_frame(&w, &mut st);
                act
            };
            if matches!(action, EditorAction::StartTitleDrag) {
                *anchor.borrow_mut() = Some((lx, ly));
            }
            handle_editor_action(id, &w, action);
        });
    }

    // 鼠标释放
    {
        let weak = win.as_weak();
        let sess = session.clone();
        let anchor = drag_anchor.clone();
        let timer = flush_timer.clone();
        let pending = render_pending.clone();
        win.on_pointer_up(move |_lx, _ly, button| {
            let Some(w) = weak.upgrade() else { return };
            timer.stop();
            pending.set(false);
            *anchor.borrow_mut() = None;
            let mut st = sess.borrow_mut();
            st.pointer_up(button);
            present_editor_frame(&w, &mut st);
        });
    }

    // 鼠标移出
    {
        let weak = win.as_weak();
        let sess = session.clone();
        let timer = flush_timer.clone();
        let pending = render_pending.clone();
        win.on_pointer_exited(move || {
            let Some(w) = weak.upgrade() else { return };
            timer.stop();
            pending.set(false);
            let mut st = sess.borrow_mut();
            st.pointer_leave();
            present_editor_frame(&w, &mut st);
        });
    }

    // 双击画布
    {
        let weak = win.as_weak();
        let sess = session.clone();
        win.on_pointer_double_clicked(move |lx, ly| {
            let Some(w) = weak.upgrade() else { return };
            let pt = logical_to_phys(&w, lx, ly);
            let mut st = sess.borrow_mut();
            st.double_click(pt);
            present_editor_frame(&w, &mut st);
        });
    }

    // 滚轮缩放 / Shift+滚轮调粗细
    {
        let weak = win.as_weak();
        let sess = session.clone();
        win.on_wheel_scrolled(move |lx, ly, delta_y, shift| {
            let Some(w) = weak.upgrade() else { return };
            let pt = logical_to_phys(&w, lx, ly);
            let mut st = sess.borrow_mut();
            st.scroll(pt, delta_y, shift);
            present_editor_frame(&w, &mut st);
        });
    }

    // 键盘快捷键与文本标注输入
    {
        let weak = win.as_weak();
        let sess = session.clone();
        win.on_key_action(move |text, ctrl, shift| {
            let Some(w) = weak.upgrade() else { return };
            let action = {
                let mut st = sess.borrow_mut();
                let act = st.key_action(text.as_str(), ctrl, shift);
                present_editor_frame(&w, &mut st);
                act
            };
            handle_editor_action(id, &w, action);
        });
    }
    {
        let weak = win.as_weak();
        let sess = session.clone();
        win.on_ime_text_committed(move |text| {
            let Some(w) = weak.upgrade() else { return };
            let mut st = sess.borrow_mut();
            let _ = st.key_action(text.as_str(), false, false);
            present_editor_frame(&w, &mut st);
        });
    }

    // 无边框四边与四角拖拽缩放（mask: 1=L 2=R 4=T 8=B）
    {
        let weak = win.as_weak();
        let sess = session.clone();
        win.on_edge_drag_delta(move |mask, dlx, dly| {
            let Some(w) = weak.upgrade() else { return };
            let s = w.window().scale_factor().max(1.0);
            let dx = (dlx * s).round() as i32;
            let dy = (dly * s).round() as i32;
            if dx == 0 && dy == 0 {
                return;
            }
            let min_w = (720.0 * s).round() as i32;
            let min_h = (480.0 * s).round() as i32;
            let cur_pos = w.window().position();
            let cur_sz = w.window().size();
            let mut nx = cur_pos.x;
            let mut ny = cur_pos.y;
            let mut nw = cur_sz.width as i32;
            let mut nh = cur_sz.height as i32;

            if (mask & 1) != 0 {
                let clamped = (nw - dx).max(min_w);
                nx += nw - clamped;
                nw = clamped;
            }
            if (mask & 2) != 0 {
                nw = (nw + dx).max(min_w);
            }
            if (mask & 4) != 0 {
                let clamped = (nh - dy).max(min_h);
                ny += nh - clamped;
                nh = clamped;
            }
            if (mask & 8) != 0 {
                nh = (nh + dy).max(min_h);
            }

            if nx != cur_pos.x || ny != cur_pos.y {
                w.window().set_position(slint::WindowPosition::Physical(
                    slint::PhysicalPosition::new(nx, ny),
                ));
            }
            if nw != cur_sz.width as i32 || nh != cur_sz.height as i32 {
                w.window()
                    .set_size(slint::WindowSize::Physical(slint::PhysicalSize::new(
                        nw as u32, nh as u32,
                    )));
                let mut st = sess.borrow_mut();
                st.resize(nw, nh, s);
                present_editor_frame(&w, &mut st);
            }
        });
    }

    // 窗口关闭
    {
        let weak = win.as_weak();
        win.window().on_close_requested(move || {
            if let Some(w) = weak.upgrade() {
                close_editor_slot(id, &w);
            }
            slint::CloseRequestResponse::HideWindow
        });
    }

    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.image_editor_wins
                .insert(id, ImageEditorSlot { win: weak, session });
        }
    });

    if let Err(err) = win.show() {
        error!("显示 ImageEditorWindow 失败: {err}");
        close_editor_slot(id, &win);
    } else {
        #[cfg(target_os = "windows")]
        drop_target::install(win.window(), id);
    }
}
