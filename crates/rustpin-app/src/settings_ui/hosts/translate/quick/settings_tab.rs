//! 设置中心内嵌快捷翻译工作台回调绑定。

use std::cell::RefCell;
use std::rc::Rc;

use rustpin_ocr::{language_display_label, normalize_language_code};
use rustpin_platform::{read_clipboard_content, ClipboardContent};
use slint::ComponentHandle;

use crate::settings_ui::bridge::{SettingsWindow, SLINT_CTX};
use crate::settings_ui::settings::settings_helpers::build_lang_options_model;

use super::state::*;

pub(in crate::settings_ui) fn bind_settings_quick_translate_callbacks(
    win: &SettingsWindow,
    app_state: Rc<RefCell<crate::config::AppConfig>>,
) {
    let Some(st_rc) = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|ctx| ctx.quick_translate_state.clone())
    }) else {
        return;
    };

    {
        let mut st = st_rc.borrow_mut();
        st.ensure_store_path();
        let cfg = app_state.borrow();
        st.config = cfg.to_translation_config();
        st.settings_target_lang = normalize_language_code(&cfg.translation_target_lang).to_string();
        sync_settings_chat_view(win, &st, true);
    }

    {
        let weak = win.as_weak();
        let st_rc = st_rc.clone();
        let app_st = app_state.clone();
        win.on_qt_sub_tab_changed(move |idx| {
            if idx == 1 {
                let mut st = st_rc.borrow_mut();
                st.ensure_store_path();
                st.config = app_st.borrow().to_translation_config();
                if let Some(w) = weak.upgrade() {
                    sync_settings_chat_view(&w, &st, true);
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        win.on_qt_source_lang_search_changed(move |query| {
            if let Some(w) = weak.upgrade() {
                w.set_qt_source_lang_options(build_lang_options_model(query.as_str(), false));
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = st_rc.clone();
        win.on_qt_source_lang_selected(move |code| {
            let norm = normalize_language_code(code.as_str());
            st_rc.borrow_mut().settings_source_lang = norm.to_string();
            if let Some(w) = weak.upgrade() {
                w.set_qt_source_lang_code(norm.into());
                w.set_qt_source_lang_label(language_display_label(norm, false).into());
            }
        });
    }
    {
        let weak = win.as_weak();
        win.on_qt_target_lang_search_changed(move |query| {
            if let Some(w) = weak.upgrade() {
                w.set_qt_target_lang_options(build_lang_options_model(query.as_str(), true));
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = st_rc.clone();
        win.on_qt_target_lang_selected(move |code| {
            let norm = normalize_language_code(code.as_str());
            st_rc.borrow_mut().settings_target_lang = norm.to_string();
            if let Some(w) = weak.upgrade() {
                w.set_qt_target_lang_code(norm.into());
                w.set_qt_target_lang_label(language_display_label(norm, true).into());
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = st_rc.clone();
        win.on_qt_swap_langs(move || {
            let (ns, nd) = {
                let mut st = st_rc.borrow_mut();
                let prev_src = normalize_language_code(&st.settings_source_lang);
                let prev_dst = normalize_language_code(&st.settings_target_lang);
                let ns = if prev_dst == "auto" { "auto" } else { prev_dst };
                let nd = if prev_src == "auto" { "auto" } else { prev_src };
                st.settings_source_lang = ns.to_string();
                st.settings_target_lang = nd.to_string();
                (ns, nd)
            };
            if let Some(w) = weak.upgrade() {
                w.set_qt_source_lang_code(ns.into());
                w.set_qt_source_lang_label(language_display_label(ns, false).into());
                w.set_qt_target_lang_code(nd.into());
                w.set_qt_target_lang_label(language_display_label(nd, true).into());
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = st_rc.clone();
        win.on_qt_history_search_changed(move |query| {
            st_rc.borrow_mut().settings_search = query.to_string();
            if let Some(w) = weak.upgrade() {
                let st = st_rc.borrow();
                sync_settings_chat_view(&w, &st, false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = st_rc.clone();
        win.on_qt_new_session(move || {
            start_new_session(&st_rc);
            if let Some(w) = weak.upgrade() {
                w.set_qt_status("".into());
                w.set_qt_is_error(false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = st_rc.clone();
        win.on_qt_select_session(move |sid| {
            switch_active_session(&st_rc, sid.as_str());
            if let Some(w) = weak.upgrade() {
                w.set_qt_status("".into());
                w.set_qt_is_error(false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = st_rc.clone();
        win.on_qt_delete_session(move |sid| {
            delete_session_by_id(&st_rc, sid.as_str());
            if let Some(w) = weak.upgrade() {
                w.set_qt_status("已删除会话".into());
                w.set_qt_is_error(false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = st_rc.clone();
        win.on_qt_clear_history_confirmed(move || {
            clear_all_turns(&st_rc);
            if let Some(w) = weak.upgrade() {
                w.set_qt_status("已清空翻译历史".into());
                w.set_qt_is_error(false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = st_rc.clone();
        let app_st = app_state.clone();
        win.on_qt_send_message(move || {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let draft = w.get_qt_draft_text().to_string();
            if draft.trim().is_empty() {
                return;
            }
            w.set_qt_draft_text("".into());
            w.set_qt_status("".into());
            w.set_qt_is_error(false);
            let cfg = app_st.borrow().to_translation_config();
            let (src, dst) = {
                let st = st_rc.borrow();
                (
                    st.settings_source_lang.clone(),
                    st.settings_target_lang.clone(),
                )
            };
            spawn_turn_translation(&st_rc, cfg, src, dst, draft);
        });
    }
    {
        let weak = win.as_weak();
        win.on_qt_paste_into_draft(move || {
            let Some(w) = weak.upgrade() else {
                return;
            };
            match read_clipboard_content() {
                Ok(Some(ClipboardContent::Text(text))) if !text.trim().is_empty() => {
                    w.set_qt_draft_text(text.into());
                    w.set_qt_status("".into());
                    w.set_qt_is_error(false);
                }
                _ => {
                    w.set_qt_status("剪贴板中没有文本".into());
                    w.set_qt_is_error(true);
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = st_rc.clone();
        win.on_qt_copy_message_source(move |id| {
            if copy_turn_field(&st_rc, id.as_str(), false) {
                if let Some(w) = weak.upgrade() {
                    w.set_qt_status("已复制原文".into());
                    w.set_qt_is_error(false);
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = st_rc.clone();
        win.on_qt_copy_message_result(move |id| {
            if copy_turn_field(&st_rc, id.as_str(), true) {
                if let Some(w) = weak.upgrade() {
                    w.set_qt_status("已复制译文".into());
                    w.set_qt_is_error(false);
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = st_rc.clone();
        win.on_qt_reuse_message_source(move |id| {
            if let Some(text) = turn_source_text(&st_rc, id.as_str()) {
                if let Some(w) = weak.upgrade() {
                    w.set_qt_draft_text(text.into());
                }
            }
        });
    }
    {
        let st_rc = st_rc.clone();
        let app_st = app_state;
        win.on_qt_retry_message(move |id| {
            let cfg = app_st.borrow().to_translation_config();
            retry_turn_by_id(&st_rc, cfg, id.as_str());
        });
    }
    {
        let weak = win.as_weak();
        win.on_qt_delete_message(move |id| {
            delete_turn_by_id(&st_rc, id.as_str());
            if let Some(w) = weak.upgrade() {
                w.set_qt_status("已删除该条记录".into());
                w.set_qt_is_error(false);
            }
        });
    }
}
