//! Alt+C 独立快捷翻译弹窗创建与回调绑定。

use rustpin_ocr::{language_display_label, normalize_language_code};
use rustpin_platform::{read_clipboard_content, ClipboardContent};
use slint::ComponentHandle;
use tracing::error;

use crate::controller_bus::{self, ControllerMsg};

use crate::settings_ui::bridge::{QuickTranslateWindow, SLINT_CTX};
use crate::settings_ui::settings::settings_helpers::build_lang_options_model;

use super::state::*;

pub(super) fn ensure_quick_translate_window() -> Option<QuickTranslateWindow> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.quick_translate_win.as_ref()?.upgrade())
    });
    if let Some(w) = existing {
        return Some(w);
    }

    let win = match QuickTranslateWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 QuickTranslateWindow 失败: {err}");
            return None;
        }
    };

    let state_rc = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut().expect("SLINT_CTX initialized");
        ctx.quick_translate_win = Some(win.as_weak());
        ctx.quick_translate_state.clone()
    });

    win.set_source_lang_options(build_lang_options_model("", false));
    win.set_target_lang_options(build_lang_options_model("", true));

    {
        let st_rc = state_rc.clone();
        win.window().on_close_requested(move || {
            st_rc.borrow_mut().popup_visible = false;
            crate::memory::reclaim_after_transient_close();
            slint::CloseRequestResponse::HideWindow
        });
    }

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_escape_pressed(move || {
            st_rc.borrow_mut().popup_visible = false;
            if let Some(w) = weak.upgrade() {
                w.set_clear_confirming(false);
                let _ = w.hide();
            }
            crate::memory::reclaim_after_transient_close();
        });
    }

    {
        let weak = win.as_weak();
        win.on_source_lang_search_changed(move |query| {
            if let Some(w) = weak.upgrade() {
                w.set_source_lang_options(build_lang_options_model(query.as_str(), false));
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_source_lang_selected(move |code| {
            let norm = normalize_language_code(code.as_str());
            st_rc.borrow_mut().popup_source_lang = norm.to_string();
            if let Some(w) = weak.upgrade() {
                w.set_source_lang_code(norm.into());
                w.set_source_lang_label(language_display_label(norm, false).into());
            }
        });
    }
    {
        let weak = win.as_weak();
        win.on_target_lang_search_changed(move |query| {
            if let Some(w) = weak.upgrade() {
                w.set_target_lang_options(build_lang_options_model(query.as_str(), true));
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_target_lang_selected(move |code| {
            let norm = normalize_language_code(code.as_str());
            st_rc.borrow_mut().popup_target_lang = norm.to_string();
            if let Some(w) = weak.upgrade() {
                w.set_target_lang_code(norm.into());
                w.set_target_lang_label(language_display_label(norm, true).into());
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_swap_langs(move || {
            let (ns, nd) = {
                let mut st = st_rc.borrow_mut();
                let prev_src = normalize_language_code(&st.popup_source_lang);
                let prev_dst = normalize_language_code(&st.popup_target_lang);
                let ns = if prev_dst == "auto" { "auto" } else { prev_dst };
                let nd = if prev_src == "auto" { "auto" } else { prev_src };
                st.popup_source_lang = ns.to_string();
                st.popup_target_lang = nd.to_string();
                (ns, nd)
            };
            if let Some(w) = weak.upgrade() {
                w.set_source_lang_code(ns.into());
                w.set_source_lang_label(language_display_label(ns, false).into());
                w.set_target_lang_code(nd.into());
                w.set_target_lang_label(language_display_label(nd, true).into());
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_history_search_changed(move |query| {
            st_rc.borrow_mut().popup_search = query.to_string();
            if let Some(w) = weak.upgrade() {
                let st = st_rc.borrow();
                sync_popup_view(&w, &st, false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_new_session(move || {
            start_new_session(&st_rc);
            if let Some(w) = weak.upgrade() {
                w.set_status_text("".into());
                w.set_status_is_error(false);
                w.invoke_focus_input();
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_select_session(move |sid| {
            switch_active_session(&st_rc, sid.as_str());
            if let Some(w) = weak.upgrade() {
                w.set_status_text("".into());
                w.set_status_is_error(false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_delete_session(move |sid| {
            delete_session_by_id(&st_rc, sid.as_str());
            if let Some(w) = weak.upgrade() {
                w.set_status_text("已删除会话".into());
                w.set_status_is_error(false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_clear_history_confirmed(move || {
            clear_all_turns(&st_rc);
            if let Some(w) = weak.upgrade() {
                w.set_status_text("已清空翻译历史".into());
                w.set_status_is_error(false);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_send_message(move || {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let draft = w.get_draft_text().to_string();
            if draft.trim().is_empty() {
                return;
            }
            w.set_draft_text("".into());
            w.set_status_text("".into());
            w.set_status_is_error(false);
            let (cfg, src, dst) = {
                let st = st_rc.borrow();
                (
                    st.config.clone(),
                    st.popup_source_lang.clone(),
                    st.popup_target_lang.clone(),
                )
            };
            spawn_turn_translation(&st_rc, cfg, src, dst, draft);
        });
    }
    {
        let weak = win.as_weak();
        win.on_paste_into_draft(move || {
            let Some(w) = weak.upgrade() else {
                return;
            };
            match read_clipboard_content() {
                Ok(Some(ClipboardContent::Text(text))) if !text.trim().is_empty() => {
                    w.set_draft_text(text.into());
                    w.set_status_text("".into());
                    w.invoke_focus_input();
                }
                _ => {
                    w.set_status_text("剪贴板中没有文本".into());
                    w.set_status_is_error(true);
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_copy_message_source(move |id| {
            if copy_turn_field(&st_rc, id.as_str(), false) {
                if let Some(w) = weak.upgrade() {
                    w.set_status_text("已复制原文".into());
                    w.set_status_is_error(false);
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_copy_message_result(move |id| {
            if copy_turn_field(&st_rc, id.as_str(), true) {
                if let Some(w) = weak.upgrade() {
                    w.set_status_text("已复制译文".into());
                    w.set_status_is_error(false);
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_reuse_message_source(move |id| {
            if let Some(text) = turn_source_text(&st_rc, id.as_str()) {
                if let Some(w) = weak.upgrade() {
                    w.set_draft_text(text.into());
                    w.invoke_focus_input();
                }
            }
        });
    }
    {
        let st_rc = state_rc.clone();
        win.on_retry_message(move |id| {
            let cfg = st_rc.borrow().config.clone();
            retry_turn_by_id(&st_rc, cfg, id.as_str());
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc;
        win.on_delete_message(move |id| {
            delete_turn_by_id(&st_rc, id.as_str());
            if let Some(w) = weak.upgrade() {
                w.set_status_text("已删除该条记录".into());
                w.set_status_is_error(false);
            }
        });
    }

    win.on_open_translate_settings(|| {
        controller_bus::send(ControllerMsg::OpenTranslateSettings);
    });

    Some(win)
}
