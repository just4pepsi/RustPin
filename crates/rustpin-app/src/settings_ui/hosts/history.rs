//! 设置中心历史记录页宿主模块。
//!
//! 负责历史条目筛选、缩略图缓存、列表属性同步以及与 `SettingsWindow` 绑定的全部历史记录回调。

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::Ordering;

use slint::ComponentHandle;
use tracing::error;

use crate::controller_bus::{self, ControllerMsg};

use crate::settings_ui::bridge::{HistoryItem, SettingsWindow, HISTORY_OPEN, SLINT_CTX};

pub(in crate::settings_ui) fn frame_to_slint_thumb(
    frame: &rustpin_core::CapturedFrame,
    max_w: usize,
    max_h: usize,
) -> slint::Image {
    let sw = frame.width() as usize;
    let sh = frame.height() as usize;
    let ratio = (max_w as f32 / sw.max(1) as f32)
        .min(max_h as f32 / sh.max(1) as f32)
        .min(1.0);
    let tw = ((sw as f32 * ratio).round() as usize).max(1);
    let th = ((sh as f32 * ratio).round() as usize).max(1);
    let mut rgba = vec![0u8; tw * th * 4];
    for y in 0..th {
        let sy = (y * sh / th).min(sh.saturating_sub(1));
        let src_row = sy * sw * 4;
        let dst_row = y * tw * 4;
        for x in 0..tw {
            let sx = (x * sw / tw).min(sw.saturating_sub(1));
            let s_off = src_row + sx * 4;
            let d_off = dst_row + x * 4;
            rgba[d_off] = frame.bgra[s_off + 2];
            rgba[d_off + 1] = frame.bgra[s_off + 1];
            rgba[d_off + 2] = frame.bgra[s_off];
            rgba[d_off + 3] = frame.bgra[s_off + 3];
        }
    }
    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
        &rgba, tw as u32, th as u32,
    );
    slint::Image::from_rgba8(buf)
}

#[derive(Clone)]
struct HistoryCtxHandles {
    store: std::rc::Rc<RefCell<crate::history::HistoryStore>>,
    category: std::rc::Rc<RefCell<crate::history::HistoryCategory>>,
    time_range: std::rc::Rc<RefCell<crate::history::HistoryTimeRange>>,
    search: std::rc::Rc<RefCell<String>>,
    filtered_ids: std::rc::Rc<RefCell<Vec<u64>>>,
    selected: std::rc::Rc<RefCell<Option<u64>>>,
    thumb_cache: std::rc::Rc<RefCell<HashMap<u64, slint::Image>>>,
}

fn history_ctx_handles() -> Option<HistoryCtxHandles> {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let ctx = borrow.as_ref()?;
        Some(HistoryCtxHandles {
            store: ctx.history_store.clone(),
            category: ctx.history_category.clone(),
            time_range: ctx.history_time_range.clone(),
            search: ctx.history_search.clone(),
            filtered_ids: ctx.history_filtered_ids.clone(),
            selected: ctx.history_selected.clone(),
            thumb_cache: ctx.history_thumb_cache.clone(),
        })
    })
}

fn history_payload_code(payload: crate::history::HistoryPayloadKind) -> i32 {
    match payload {
        crate::history::HistoryPayloadKind::Image => 0,
        crate::history::HistoryPayloadKind::Video => 1,
        crate::history::HistoryPayloadKind::Text => 2,
    }
}

pub(in crate::settings_ui) fn history_entry_meta_text(
    entry: &crate::history::HistoryEntry,
) -> String {
    match entry.payload {
        crate::history::HistoryPayloadKind::Image => format!("{} × {}", entry.width, entry.height),
        crate::history::HistoryPayloadKind::Video => {
            if !entry.preview.is_empty() {
                entry.preview.clone()
            } else {
                format!("{} × {}", entry.width, entry.height)
            }
        }
        crate::history::HistoryPayloadKind::Text => {
            crate::history::extract_url_host(&entry.preview)
                .unwrap_or_else(|| format!("{} 字", entry.width))
        }
    }
}

fn history_entry_matches_query(
    entry: &crate::history::HistoryEntry,
    query_lower: &str,
    time_text: &str,
) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    entry.display_tag().to_lowercase().contains(query_lower)
        || entry.kind.to_lowercase().contains(query_lower)
        || entry.preview.to_lowercase().contains(query_lower)
        || time_text.to_lowercase().contains(query_lower)
        || entry
            .path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().to_lowercase().contains(query_lower))
}

fn load_history_thumb(
    entry: &crate::history::HistoryEntry,
    cache: &mut HashMap<u64, slint::Image>,
) -> (slint::Image, bool) {
    if entry.payload == crate::history::HistoryPayloadKind::Text {
        return (slint::Image::default(), false);
    }
    if let Some(img) = cache.get(&entry.id) {
        return (img.clone(), true);
    }
    let source = entry.thumb_path.as_deref().or_else(|| {
        (entry.payload == crate::history::HistoryPayloadKind::Image).then_some(entry.path.as_path())
    });
    let Some(path) = source else {
        return (slint::Image::default(), false);
    };
    let Some(frame) = crate::history::HistoryStore::load_frame(path) else {
        return (slint::Image::default(), false);
    };
    let img = frame_to_slint_thumb(&frame, 320, 200);
    cache.insert(entry.id, img.clone());
    (img, true)
}

fn sync_history_page(win: &SettingsWindow, h: &HistoryCtxHandles, reload_from_disk: bool) {
    let mut store = h.store.borrow_mut();
    let mut cache = h.thumb_cache.borrow_mut();
    if reload_from_disk {
        let expected_root = crate::config::AppConfig::app_data_dir().join("history");
        if store.root() != expected_root {
            *store = crate::history::HistoryStore::open(expected_root);
            cache.clear();
        } else {
            store.reload();
        }
        let alive: std::collections::HashSet<u64> = store.entries().iter().map(|e| e.id).collect();
        cache.retain(|id, _| alive.contains(id));
    }

    let category = *h.category.borrow();
    let time_range = *h.time_range.borrow();
    let search_raw = h.search.borrow().clone();
    let query_lower = search_raw.trim().to_lowercase();
    let (now_secs, offset_secs) = crate::history::now_unix_and_offset();
    let total = store.entries().len();

    let mut filtered_ids = h.filtered_ids.borrow_mut();
    filtered_ids.clear();

    let mut tab_total = 0usize;
    let mut model = Vec::new();
    for entry in store.entries() {
        if !entry.category.matches(category) {
            continue;
        }
        tab_total += 1;
        if !time_range.matches(entry.timestamp, now_secs, offset_secs) {
            continue;
        }
        let time_text = crate::history::format_entry_time(entry.timestamp, now_secs, offset_secs);
        if !history_entry_matches_query(entry, &query_lower, &time_text) {
            continue;
        }
        filtered_ids.push(entry.id);
        let (thumb, has_thumb) = load_history_thumb(entry, &mut cache);
        model.push(HistoryItem {
            id: entry.id.to_string().into(),
            category: entry.category as i32,
            payload: history_payload_code(entry.payload),
            kind: entry.display_tag().into(),
            time_text: time_text.into(),
            meta_text: history_entry_meta_text(entry).into(),
            preview_text: entry.preview.clone().into(),
            thumb,
            has_thumb,
        });
    }

    let mut sel = h.selected.borrow_mut();
    let sel_pos = sel
        .and_then(|id| filtered_ids.iter().position(|&eid| eid == id))
        .or_else(|| (!filtered_ids.is_empty()).then_some(0));
    *sel = sel_pos.and_then(|p| filtered_ids.get(p).copied());
    let sel_idx = sel_pos.map_or(-1, |p| p as i32);

    let shown = filtered_ids.len();
    let count_text = if shown == tab_total {
        format!("共 {shown} 条")
    } else {
        format!("{shown} / {tab_total} 条")
    };
    let clear_count = if category == crate::history::HistoryCategory::All {
        total
    } else {
        tab_total
    };
    win.set_history_items(slint::ModelRc::new(slint::VecModel::from(model)));
    win.set_history_category_index(category as i32);
    win.set_history_time_range_index(time_range as i32);
    win.set_history_search_text(search_raw.into());
    win.set_history_selected_index(sel_idx);
    win.set_history_total_count(total as i32);
    win.set_history_clear_count(clear_count as i32);
    win.set_history_count_text(count_text.into());
}

pub(in crate::settings_ui) fn sync_history_page_for_win(
    win: &SettingsWindow,
    reload_from_disk: bool,
) {
    if let Some(h) = history_ctx_handles() {
        sync_history_page(win, &h, reload_from_disk);
    }
}

pub(in crate::settings_ui) fn select_history_category_for_win(
    win: &SettingsWindow,
    category: crate::history::HistoryCategory,
    reload_from_disk: bool,
) {
    if let Some(h) = history_ctx_handles() {
        *h.category.borrow_mut() = category;
        *h.selected.borrow_mut() = None;
        sync_history_page(win, &h, reload_from_disk);
    }
}

fn history_entry_at_index(h: &HistoryCtxHandles, idx: i32) -> Option<crate::history::HistoryEntry> {
    let id = (idx >= 0)
        .then(|| h.filtered_ids.borrow().get(idx as usize).copied())
        .flatten()?;
    *h.selected.borrow_mut() = Some(id);
    h.store
        .borrow()
        .entries()
        .iter()
        .find(|e| e.id == id)
        .cloned()
}

fn perform_history_pin(win: &SettingsWindow, entry: &crate::history::HistoryEntry) {
    match entry.payload {
        crate::history::HistoryPayloadKind::Image => {
            if let Some(frame) = crate::history::HistoryStore::load_frame(&entry.path) {
                controller_bus::send(ControllerMsg::HistoryPin(frame));
                crate::settings_ui::bridge::show_settings_notice(win, "已重新贴图", false);
            }
        }
        crate::history::HistoryPayloadKind::Text => {
            if let Some(text) = crate::history::HistoryStore::load_text(&entry.path) {
                controller_bus::send(ControllerMsg::HistoryPinText(text));
                crate::settings_ui::bridge::show_settings_notice(win, "已贴图剪切板文本", false);
            }
        }
        crate::history::HistoryPayloadKind::Video => {}
    }
}

fn perform_history_copy(win: &SettingsWindow, entry: &crate::history::HistoryEntry) {
    match entry.payload {
        crate::history::HistoryPayloadKind::Image => {
            let Some(frame) = crate::history::HistoryStore::load_frame(&entry.path) else {
                return;
            };
            match rustpin_platform::write_image_to_clipboard(&frame) {
                Ok(()) => crate::toast::show_pill_success("已复制图片到剪贴板".into()),
                Err(err) => error!("failed to copy history image: {err}"),
            }
        }
        crate::history::HistoryPayloadKind::Video => {
            if crate::record_result::copy_file_to_clipboard(&entry.path) {
                crate::toast::show_pill_success("已复制视频文件到剪贴板".into());
            } else {
                crate::settings_ui::bridge::show_settings_notice(win, "复制视频文件失败", true);
            }
        }
        crate::history::HistoryPayloadKind::Text => {
            let Some(text) = crate::history::HistoryStore::load_text(&entry.path) else {
                return;
            };
            match rustpin_platform::write_text_to_clipboard(&text) {
                Ok(()) => crate::toast::show_pill_success("已复制文本到剪贴板".into()),
                Err(err) => error!("failed to copy history text: {err}"),
            }
        }
    }
}

pub(in crate::settings_ui) fn bind_history_callbacks(
    win: &SettingsWindow,
    state: &std::rc::Rc<RefCell<crate::config::AppConfig>>,
) {
    let Some(h) = history_ctx_handles() else {
        return;
    };
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_tab_changed(move |tab| {
            let is_hist = tab == crate::settings_ui::TAB_HISTORY;
            HISTORY_OPEN.store(is_hist, Ordering::SeqCst);
            if let Some(w) = weak.upgrade() {
                w.set_history_clear_confirm_open(false);
                w.set_history_filter_popover_open(false);
                if is_hist {
                    sync_history_page(&w, &handles, true);
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_category_changed(move |idx| {
            *handles.category.borrow_mut() = crate::history::HistoryCategory::from_index(idx);
            *handles.selected.borrow_mut() = None;
            if let Some(w) = weak.upgrade() {
                sync_history_page(&w, &handles, false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_time_range_changed(move |idx| {
            *handles.time_range.borrow_mut() = crate::history::HistoryTimeRange::from_index(idx);
            *handles.selected.borrow_mut() = None;
            if let Some(w) = weak.upgrade() {
                sync_history_page(&w, &handles, false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        let st = state.clone();
        win.on_history_retention_changed(move |idx| {
            let retention = crate::config::HistoryRetention::from_index(idx);
            let cloned = {
                let mut cfg = st.borrow_mut();
                cfg.history_retention = retention.as_key().into();
                cfg.clone()
            };
            crate::settings_ui::bridge::request_save(cloned);

            let pruned = {
                let mut store = handles.store.borrow_mut();
                store.reload();
                let removed = store.prune_expired(retention);
                let alive: std::collections::HashSet<u64> =
                    store.entries().iter().map(|e| e.id).collect();
                handles
                    .thumb_cache
                    .borrow_mut()
                    .retain(|id, _| alive.contains(id));
                removed
            };
            if pruned > 0 {
                *handles.selected.borrow_mut() = None;
                crate::settings_ui::refresh_clipboard_popup_if_open();
            }
            if let Some(w) = weak.upgrade() {
                w.set_history_retention_index(retention.to_index());
                sync_history_page(&w, &handles, false);
                let notice = if pruned > 0 {
                    format!(
                        "保存时间已设为{}，已清理 {pruned} 条过期记录",
                        retention.label()
                    )
                } else {
                    format!("保存时间已设为{}", retention.label())
                };
                crate::settings_ui::bridge::show_settings_notice(&w, notice, false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_search_changed(move |text| {
            *handles.search.borrow_mut() = text.to_string();
            *handles.selected.borrow_mut() = None;
            if let Some(w) = weak.upgrade() {
                sync_history_page(&w, &handles, false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_activate_item(move |idx| {
            let (Some(w), Some(entry)) = (weak.upgrade(), history_entry_at_index(&handles, idx))
            else {
                return;
            };
            match entry.payload {
                crate::history::HistoryPayloadKind::Image => perform_history_pin(&w, &entry),
                crate::history::HistoryPayloadKind::Video => {
                    crate::record_result::play_external(&entry.path);
                }
                crate::history::HistoryPayloadKind::Text => perform_history_copy(&w, &entry),
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_pin_item(move |idx| {
            if let (Some(w), Some(entry)) = (weak.upgrade(), history_entry_at_index(&handles, idx))
            {
                perform_history_pin(&w, &entry);
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_copy_item(move |idx| {
            if let (Some(w), Some(entry)) = (weak.upgrade(), history_entry_at_index(&handles, idx))
            {
                perform_history_copy(&w, &entry);
            }
        });
    }
    {
        let handles = h.clone();
        win.on_history_save_item(move |idx| {
            let Some(entry) = history_entry_at_index(&handles, idx) else {
                return;
            };
            if entry.payload != crate::history::HistoryPayloadKind::Image {
                return;
            }
            let Some(frame) = crate::history::HistoryStore::load_frame(&entry.path) else {
                return;
            };
            if let Err(err) =
                rustpin_platform::save_png_with_dialog(rustpin_platform::WindowHandle::NONE, &frame)
            {
                error!("failed to save history image: {err}");
            }
        });
    }
    {
        let handles = h.clone();
        win.on_history_play_item(move |idx| {
            let Some(entry) = history_entry_at_index(&handles, idx) else {
                return;
            };
            if entry.payload == crate::history::HistoryPayloadKind::Video {
                crate::record_result::play_external(&entry.path);
            }
        });
    }
    {
        let handles = h.clone();
        win.on_history_reveal_item(move |idx| {
            let Some(entry) = history_entry_at_index(&handles, idx) else {
                return;
            };
            crate::record_result::reveal_in_explorer(&entry.path);
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_delete_item(move |idx| {
            let id_opt = (idx >= 0)
                .then(|| handles.filtered_ids.borrow().get(idx as usize).copied())
                .flatten();
            let Some(id) = id_opt else {
                return;
            };
            handles.store.borrow_mut().delete(id);
            handles.thumb_cache.borrow_mut().remove(&id);
            *handles.selected.borrow_mut() = None;
            if let Some(w) = weak.upgrade() {
                sync_history_page(&w, &handles, false);
                crate::settings_ui::bridge::show_settings_notice(&w, "已删除该条记录", false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h.clone();
        win.on_history_refresh_clicked(move || {
            if let Some(w) = weak.upgrade() {
                sync_history_page(&w, &handles, true);
                crate::settings_ui::bridge::show_settings_notice(&w, "已刷新历史列表", false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let handles = h;
        win.on_history_confirm_clear_all(move || {
            let category = *handles.category.borrow();
            let notice = {
                let mut store = handles.store.borrow_mut();
                let removed = store.clear_category(category);
                let alive: std::collections::HashSet<u64> =
                    store.entries().iter().map(|e| e.id).collect();
                handles
                    .thumb_cache
                    .borrow_mut()
                    .retain(|id, _| alive.contains(id));
                match category {
                    crate::history::HistoryCategory::All => {
                        format!("已清空全部 {removed} 条历史记录")
                    }
                    crate::history::HistoryCategory::Screenshot => {
                        format!("已清空 {removed} 条截图记录")
                    }
                    crate::history::HistoryCategory::Recording => {
                        format!("已清空 {removed} 条录屏记录")
                    }
                    crate::history::HistoryCategory::Pin => {
                        format!("已清空 {removed} 条贴图记录")
                    }
                    crate::history::HistoryCategory::Clipboard => {
                        format!("已清空 {removed} 条剪切板记录")
                    }
                }
            };
            *handles.selected.borrow_mut() = None;
            if let Some(w) = weak.upgrade() {
                w.set_history_clear_confirm_open(false);
                sync_history_page(&w, &handles, false);
                crate::settings_ui::bridge::show_settings_notice(&w, notice, false);
            }
        });
    }
}

pub(in crate::settings_ui) fn refresh_history_on_slint_thread() {
    let win = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.win.as_ref()?.upgrade())
    });
    if let Some(w) = win {
        if w.get_active_tab() == crate::settings_ui::TAB_HISTORY {
            sync_history_page_for_win(&w, true);
        }
    }
}
