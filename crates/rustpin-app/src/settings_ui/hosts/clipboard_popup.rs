//! `Alt+V` 快捷剪贴板弹窗（`ClipboardPopupWindow`）宿主模块。
//!
//! 职责：
//! - 复用 `SlintUiCtx` 中的 `HistoryStore` 与缩略图缓存，仅展示 `HistoryCategory::Clipboard` 条目；
//! - 唤起前记录系统当前前台窗口句柄，点击或回车选中条目后写入剪贴板、隐藏弹窗并自动向原窗口粘贴（`Ctrl+V`）；
//! - 支持关键词实时检索、类型筛选（全部 / 文字 / 图片）、上下方向键选择、贴图、删除及一键送入快捷翻译。

use std::cell::RefCell;
use std::rc::Rc;

use rustpin_platform::{write_image_to_clipboard, write_text_to_clipboard};
use slint::{ComponentHandle, ModelRc, VecModel};
use tracing::{error, warn};

use crate::controller_bus::{self, ControllerMsg};
use crate::history::{HistoryCategory, HistoryEntry, HistoryPayloadKind, HistoryStore};
use crate::theme;

use crate::settings_ui::bridge::{
    sync_palette, ClipboardPopupItem, ClipboardPopupWindow, Palette, SLINT_CTX,
};
use crate::settings_ui::hosts::history::{
    frame_to_slint_thumb, history_entry_meta_text, refresh_history_on_slint_thread,
};
use crate::settings_ui::settings::settings_helpers::compute_popup_pos_near_cursor;

const POPUP_LOGICAL_W: f32 = 420.0;
const POPUP_LOGICAL_H: f32 = 540.0;

#[derive(Default)]
pub(in crate::settings_ui) struct ClipboardPopupState {
    pub filter_index: i32, // 0全部 1文字 2图片
    pub search: String,
    pub filtered_ids: Vec<u64>,
    pub selected_index: i32,
    pub visible: bool,
    pub prev_foreground_hwnd: Option<isize>,
}

fn ensure_clipboard_popup_window() -> Option<ClipboardPopupWindow> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.clipboard_popup_win.as_ref()?.upgrade())
    });
    if let Some(w) = existing {
        return Some(w);
    }

    let win = match ClipboardPopupWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 ClipboardPopupWindow 失败: {err}");
            return None;
        }
    };

    let (state_rc, store_rc, cache_rc) = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut().expect("SLINT_CTX initialized");
        ctx.clipboard_popup_win = Some(win.as_weak());
        (
            ctx.clipboard_popup_state.clone(),
            ctx.history_store.clone(),
            ctx.history_thumb_cache.clone(),
        )
    });

    // 关闭按钮仅隐藏并释放瞬态内存，保留单 Slint 线程复用
    {
        let st_rc = state_rc.clone();
        win.window().on_close_requested(move || {
            let prev = {
                let mut st = st_rc.borrow_mut();
                st.visible = false;
                st.prev_foreground_hwnd.take()
            };
            restore_foreground_window(prev);
            crate::memory::reclaim_after_transient_close();
            slint::CloseRequestResponse::HideWindow
        });
    }

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_escape_pressed(move || {
            hide_popup_and_restore(&weak, &st_rc, true);
        });
    }

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        let store = store_rc.clone();
        let cache = cache_rc.clone();
        win.on_search_changed(move |text| {
            {
                let mut st = st_rc.borrow_mut();
                st.search = text.to_string();
                st.selected_index = 0;
            }
            if let Some(w) = weak.upgrade() {
                w.set_toast_text("".into());
                sync_clipboard_popup_ui(&w, &st_rc, &store, &cache, false);
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        let store = store_rc.clone();
        let cache = cache_rc.clone();
        win.on_filter_changed(move |idx| {
            {
                let mut st = st_rc.borrow_mut();
                st.filter_index = idx;
                st.selected_index = 0;
            }
            if let Some(w) = weak.upgrade() {
                w.set_toast_text("".into());
                sync_clipboard_popup_ui(&w, &st_rc, &store, &cache, false);
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_move_selection(move |delta| {
            let next_idx = {
                let mut st = st_rc.borrow_mut();
                let len = st.filtered_ids.len() as i32;
                if len == 0 {
                    st.selected_index = -1;
                    -1
                } else {
                    let cur = st.selected_index.clamp(0, len - 1);
                    let next = (cur + delta).rem_euclid(len);
                    st.selected_index = next;
                    next
                }
            };
            if let Some(w) = weak.upgrade() {
                w.set_selected_index(next_idx);
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        let store = store_rc.clone();
        win.on_paste_selected(move || {
            let idx = st_rc.borrow().selected_index;
            if idx >= 0 {
                paste_entry_at(&weak, &st_rc, &store, idx);
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        let store = store_rc.clone();
        win.on_paste_item(move |idx| {
            paste_entry_at(&weak, &st_rc, &store, idx);
        });
    }

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        let store = store_rc.clone();
        win.on_copy_item(move |idx| {
            let Some(entry) = entry_at_index(&st_rc, &store, idx) else {
                return;
            };
            if write_entry_to_clipboard(&entry) {
                if let Some(w) = weak.upgrade() {
                    w.set_toast_text("已复制".into());
                }
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        let store = store_rc.clone();
        win.on_translate_item(move |idx| {
            let Some(entry) = entry_at_index(&st_rc, &store, idx) else {
                return;
            };
            if entry.payload != HistoryPayloadKind::Text {
                return;
            }
            if let Some(text) = HistoryStore::load_text(&entry.path) {
                hide_popup_and_restore(&weak, &st_rc, false);
                controller_bus::send(ControllerMsg::OpenQuickTranslateText(text));
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        let store = store_rc.clone();
        win.on_pin_item(move |idx| {
            let Some(entry) = entry_at_index(&st_rc, &store, idx) else {
                return;
            };
            match entry.payload {
                HistoryPayloadKind::Image => {
                    if let Some(frame) = HistoryStore::load_frame(&entry.path) {
                        hide_popup_and_restore(&weak, &st_rc, false);
                        controller_bus::send(ControllerMsg::HistoryPin(frame));
                    }
                }
                HistoryPayloadKind::Text => {
                    if let Some(text) = HistoryStore::load_text(&entry.path) {
                        hide_popup_and_restore(&weak, &st_rc, false);
                        controller_bus::send(ControllerMsg::HistoryPinText(text));
                    }
                }
                HistoryPayloadKind::Video => {}
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        let store = store_rc.clone();
        let cache = cache_rc.clone();
        win.on_delete_item(move |idx| {
            let id_opt = (idx >= 0)
                .then(|| st_rc.borrow().filtered_ids.get(idx as usize).copied())
                .flatten();
            let Some(id) = id_opt else {
                return;
            };
            store.borrow_mut().delete(id);
            cache.borrow_mut().remove(&id);
            if let Some(w) = weak.upgrade() {
                w.set_toast_text("已删除".into());
                sync_clipboard_popup_ui(&w, &st_rc, &store, &cache, false);
            }
            refresh_history_on_slint_thread();
        });
    }

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        let store = store_rc.clone();
        let cache = cache_rc.clone();
        win.on_refresh_clicked(move || {
            if let Some(w) = weak.upgrade() {
                w.set_toast_text("已刷新".into());
                sync_clipboard_popup_ui(&w, &st_rc, &store, &cache, true);
            }
        });
    }

    {
        let weak = win.as_weak();
        let st_rc = state_rc;
        win.on_open_all_history(move || {
            hide_popup_and_restore(&weak, &st_rc, false);
            controller_bus::send(ControllerMsg::OpenClipboardHistorySettings);
        });
    }

    Some(win)
}

fn entry_at_index(
    st_rc: &Rc<RefCell<ClipboardPopupState>>,
    store_rc: &Rc<RefCell<HistoryStore>>,
    idx: i32,
) -> Option<HistoryEntry> {
    let id = (idx >= 0)
        .then(|| st_rc.borrow().filtered_ids.get(idx as usize).copied())
        .flatten()?;
    store_rc
        .borrow()
        .entries()
        .iter()
        .find(|e| e.id == id)
        .cloned()
}

fn write_entry_to_clipboard(entry: &HistoryEntry) -> bool {
    match entry.payload {
        HistoryPayloadKind::Image => {
            let Some(frame) = HistoryStore::load_frame(&entry.path) else {
                return false;
            };
            if let Err(err) = write_image_to_clipboard(&frame) {
                warn!("clipboard popup write image failed: {err}");
                return false;
            }
            true
        }
        HistoryPayloadKind::Text => {
            let Some(text) = HistoryStore::load_text(&entry.path) else {
                return false;
            };
            if let Err(err) = write_text_to_clipboard(&text) {
                warn!("clipboard popup write text failed: {err}");
                return false;
            }
            true
        }
        HistoryPayloadKind::Video => false,
    }
}

fn paste_entry_at(
    weak: &slint::Weak<ClipboardPopupWindow>,
    st_rc: &Rc<RefCell<ClipboardPopupState>>,
    store_rc: &Rc<RefCell<HistoryStore>>,
    idx: i32,
) {
    let Some(entry) = entry_at_index(st_rc, store_rc, idx) else {
        return;
    };
    if !write_entry_to_clipboard(&entry) {
        return;
    }
    let prev = {
        let mut st = st_rc.borrow_mut();
        st.visible = false;
        st.prev_foreground_hwnd.take()
    };
    if let Some(w) = weak.upgrade() {
        let _ = w.hide();
    }
    crate::memory::reclaim_after_transient_close();
    if !paste_into_previous_window(prev) {
        crate::toast::show_pill_success("已复制到剪贴板".into());
    }
}

fn hide_popup_and_restore(
    weak: &slint::Weak<ClipboardPopupWindow>,
    st_rc: &Rc<RefCell<ClipboardPopupState>>,
    restore_focus: bool,
) {
    let prev = {
        let mut st = st_rc.borrow_mut();
        st.visible = false;
        st.prev_foreground_hwnd.take()
    };
    if let Some(w) = weak.upgrade() {
        let _ = w.hide();
    }
    if restore_focus {
        restore_foreground_window(prev);
    }
    crate::memory::reclaim_after_transient_close();
}

fn sync_clipboard_popup_ui(
    win: &ClipboardPopupWindow,
    st_rc: &Rc<RefCell<ClipboardPopupState>>,
    store_rc: &Rc<RefCell<HistoryStore>>,
    cache_rc: &Rc<RefCell<std::collections::HashMap<u64, slint::Image>>>,
    reload_from_disk: bool,
) {
    let mut store = store_rc.borrow_mut();
    let mut cache = cache_rc.borrow_mut();
    if reload_from_disk {
        let expected_root = crate::config::AppConfig::app_data_dir().join("history");
        if store.root() != expected_root {
            *store = HistoryStore::open(expected_root);
            cache.clear();
        } else {
            store.reload();
        }
        let alive: std::collections::HashSet<u64> = store.entries().iter().map(|e| e.id).collect();
        cache.retain(|id, _| alive.contains(id));
    }

    let mut st = st_rc.borrow_mut();
    let query_lower = st.search.trim().to_lowercase();
    let filter_index = st.filter_index;
    let (now_secs, offset_secs) = crate::history::now_unix_and_offset();

    st.filtered_ids.clear();
    let mut total_clip = 0usize;
    let mut model = Vec::new();
    for entry in store.entries() {
        if entry.category != HistoryCategory::Clipboard {
            continue;
        }
        total_clip += 1;
        match filter_index {
            1 if entry.payload != HistoryPayloadKind::Text => continue,
            2 if entry.payload != HistoryPayloadKind::Image => continue,
            _ => {}
        }
        let time_text = crate::history::format_entry_time(entry.timestamp, now_secs, offset_secs);
        if !query_lower.is_empty()
            && !entry.preview.to_lowercase().contains(&query_lower)
            && !entry.display_tag().to_lowercase().contains(&query_lower)
            && !time_text.to_lowercase().contains(&query_lower)
        {
            continue;
        }

        let (thumb, has_thumb) = if entry.payload == HistoryPayloadKind::Image {
            if let Some(img) = cache.get(&entry.id) {
                (img.clone(), true)
            } else {
                let src = entry.thumb_path.as_deref().unwrap_or(entry.path.as_path());
                if let Some(frame) = HistoryStore::load_frame(src) {
                    let img = frame_to_slint_thumb(&frame, 320, 200);
                    cache.insert(entry.id, img.clone());
                    (img, true)
                } else {
                    (slint::Image::default(), false)
                }
            }
        } else {
            (slint::Image::default(), false)
        };

        let kind_label = if entry.payload == HistoryPayloadKind::Image {
            "图片"
        } else {
            entry.display_tag()
        };
        st.filtered_ids.push(entry.id);
        model.push(ClipboardPopupItem {
            id: entry.id.to_string().into(),
            payload: if entry.payload == HistoryPayloadKind::Image {
                0
            } else {
                2
            },
            kind: kind_label.into(),
            time_text: time_text.into(),
            meta_text: history_entry_meta_text(entry).into(),
            preview_text: entry.preview.clone().into(),
            thumb,
            has_thumb,
        });
    }

    let shown = st.filtered_ids.len();
    st.selected_index = if shown == 0 {
        -1
    } else {
        st.selected_index.clamp(0, shown as i32 - 1)
    };
    let count_text = if shown == total_clip {
        format!("共 {shown} 条")
    } else {
        format!("{shown} / {total_clip} 条")
    };

    win.set_items(ModelRc::new(VecModel::from(model)));
    win.set_selected_index(st.selected_index);
    win.set_filter_index(st.filter_index);
    win.set_search_text(st.search.clone().into());
    win.set_count_text(count_text.into());
}

/// 切换 `Alt+V` 剪贴板弹窗显示状态（已打开则关闭并还原原窗口焦点，否则贴近鼠标打开）。
pub(in crate::settings_ui) fn toggle_clipboard_popup_on_slint_thread() {
    let already_visible = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|ctx| ctx.clipboard_popup_state.borrow().visible)
    });
    if already_visible {
        SLINT_CTX.with(|slot| {
            let borrow = slot.borrow();
            if let Some(ctx) = borrow.as_ref() {
                if let Some(weak) = ctx.clipboard_popup_win.as_ref() {
                    hide_popup_and_restore(weak, &ctx.clipboard_popup_state, true);
                }
            }
        });
        return;
    }

    // 必须在创建/激活弹窗之前捕获当前前台窗口句柄，以便后续一键自动粘贴。
    let prev_hwnd = capture_foreground_hwnd();
    let Some(win) = ensure_clipboard_popup_window() else {
        return;
    };

    let (st_rc, store_rc, cache_rc) = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let ctx = borrow.as_ref().expect("SLINT_CTX initialized");
        (
            ctx.clipboard_popup_state.clone(),
            ctx.history_store.clone(),
            ctx.history_thumb_cache.clone(),
        )
    });

    let own_hwnd = window_raw_hwnd(win.window());
    {
        let mut st = st_rc.borrow_mut();
        st.search.clear();
        st.selected_index = 0;
        st.visible = true;
        st.prev_foreground_hwnd = prev_hwnd.filter(|&h| Some(h) != own_hwnd);
    }

    let dark = theme::is_dark();
    win.set_dark_mode(dark);
    sync_palette(&win.global::<Palette>());
    win.set_toast_text("".into());
    sync_clipboard_popup_ui(&win, &st_rc, &store_rc, &cache_rc, true);

    if let Some(pos) = compute_popup_pos_near_cursor(POPUP_LOGICAL_W, POPUP_LOGICAL_H) {
        win.window().set_position(slint::WindowPosition::Physical(
            slint::PhysicalPosition::new(pos.x, pos.y),
        ));
    }
    let _ = win.show();
    crate::settings_ui::bridge::apply_window_dark_titlebar(win.window(), dark);
    focus_topmost_window(win.window());
    win.invoke_focus_search();
}

pub(in crate::settings_ui) fn refresh_clipboard_popup_if_open_on_slint_thread() {
    let handles = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let ctx = borrow.as_ref()?;
        if !ctx.clipboard_popup_state.borrow().visible {
            return None;
        }
        let win = ctx.clipboard_popup_win.as_ref()?.upgrade()?;
        Some((
            win,
            ctx.clipboard_popup_state.clone(),
            ctx.history_store.clone(),
            ctx.history_thumb_cache.clone(),
        ))
    });
    if let Some((win, st_rc, store_rc, cache_rc)) = handles {
        sync_clipboard_popup_ui(&win, &st_rc, &store_rc, &cache_rc, true);
    }
}

pub(in crate::settings_ui) fn refresh_clipboard_popup_theme_on_slint_thread() {
    let dark = theme::is_dark();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            if let Some(w) = ctx.clipboard_popup_win.as_ref().and_then(|wk| wk.upgrade()) {
                w.set_dark_mode(dark);
                sync_palette(&w.global::<Palette>());
                crate::settings_ui::bridge::apply_window_dark_titlebar(w.window(), dark);
            }
        }
    });
}

fn window_raw_hwnd(win: &slint::Window) -> Option<isize> {
    #[cfg(target_os = "windows")]
    {
        crate::settings_ui::bridge::native_hwnd(win)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = win;
        None
    }
}

fn capture_foreground_hwnd() -> Option<isize> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let hwnd = unsafe { GetForegroundWindow() };
        (!hwnd.0.is_null()).then_some(hwnd.0 as isize)
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

fn restore_foreground_window(prev: Option<isize>) {
    #[cfg(target_os = "windows")]
    if let Some(raw) = prev {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow};
        let hwnd = HWND(raw as *mut _);
        unsafe {
            if IsWindow(hwnd).as_bool() {
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = prev;
    }
}

/// 将目标弹窗置顶并激活前台焦点，确保用户呼出热键后可直接打字搜索或按 Esc 关闭。
pub(in crate::settings_ui) fn focus_topmost_window(win: &slint::Window) {
    #[cfg(target_os = "windows")]
    if let Some(raw) = crate::settings_ui::bridge::native_hwnd(win) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            BringWindowToTop, SetForegroundWindow, SetWindowPos, HWND_TOPMOST, SWP_NOMOVE,
            SWP_NOSIZE, SWP_SHOWWINDOW,
        };
        let hwnd = HWND(raw as *mut _);
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = win;
    }
}

/// 隐藏弹窗后恢复原前台窗口并模拟一次 `Ctrl+V` 自动粘贴；无可用目标窗口时返回 `false`。
fn paste_into_previous_window(prev: Option<isize>) -> bool {
    #[cfg(target_os = "windows")]
    {
        let Some(raw) = prev else {
            return false;
        };
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::IsWindow;
        if !unsafe { IsWindow(HWND(raw as *mut _)).as_bool() } {
            return false;
        }
        std::thread::spawn(move || {
            use std::mem::size_of;
            use windows::Win32::UI::Input::KeyboardAndMouse::{
                SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
                VIRTUAL_KEY, VK_CONTROL,
            };
            use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;

            std::thread::sleep(std::time::Duration::from_millis(45));
            let target = HWND(raw as *mut _);
            unsafe {
                if !IsWindow(target).as_bool() {
                    return;
                }
                let _ = SetForegroundWindow(target);
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
            let mk = |vk: VIRTUAL_KEY, key_up: bool| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        dwFlags: if key_up {
                            KEYEVENTF_KEYUP
                        } else {
                            Default::default()
                        },
                        ..Default::default()
                    },
                },
            };
            let inputs = [
                mk(VK_CONTROL, false),
                mk(VIRTUAL_KEY(b'V' as u16), false),
                mk(VIRTUAL_KEY(b'V' as u16), true),
                mk(VK_CONTROL, true),
            ];
            unsafe {
                let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
            }
        });
        true
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = prev;
        false
    }
}
