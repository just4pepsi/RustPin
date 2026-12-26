//! Alt+C 快捷翻译弹窗与设置页翻译工作台宿主入口。

mod popup;
mod settings_tab;
mod state;

use rustpin_ocr::{normalize_language_code, TranslationConfig};
use rustpin_platform::{read_clipboard_content, ClipboardContent};
use slint::ComponentHandle;

use crate::theme;
use crate::translate_history::TranslateHistoryEntry;

use crate::settings_ui::bridge::{sync_palette, Palette, SLINT_CTX};
use crate::settings_ui::hosts::clipboard_popup::focus_topmost_window;
use crate::settings_ui::settings::settings_helpers::compute_popup_pos_near_cursor;

const POPUP_LOGICAL_W: f32 = 600.0;
const POPUP_LOGICAL_H: f32 = 540.0;
use popup::ensure_quick_translate_window;
pub(in crate::settings_ui) use settings_tab::bind_settings_quick_translate_callbacks;
use state::{spawn_turn_translation, sync_popup_view};
pub(in crate::settings_ui) use state::{sync_all_chat_views, QuickTranslateState};

/// 当用户在设置中心更改默认目标语言时，同步更新设置页快捷翻译工作台的默认目标语言。
pub(in crate::settings_ui) fn sync_settings_target_lang(code: &str) {
    let norm = normalize_language_code(code).to_string();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            ctx.quick_translate_state.borrow_mut().settings_target_lang = norm;
        }
    });
}

/// 打开或前置 `Alt+C` 快捷翻译悬浮弹窗。
///
/// - 若 `prefill_text` 为 `Some`，直接以新对话轮次发送并翻译；
/// - 否则自动读取当前剪贴板文本，若非空且与上次不同则自动发起一轮翻译并追加到当前会话底部。
pub(in crate::settings_ui) fn open_quick_translate_on_slint_thread(
    trans_cfg: TranslationConfig,
    prefill_text: Option<String>,
) {
    let Some(win) = ensure_quick_translate_window() else {
        return;
    };
    let st_rc = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .expect("SLINT_CTX initialized")
            .quick_translate_state
            .clone()
    });

    let (was_visible, auto_send_job) = {
        let mut st = st_rc.borrow_mut();
        st.ensure_store_path();
        let was_vis = st.popup_visible;
        let cfg_target = normalize_language_code(&trans_cfg.target_lang).to_string();
        if !was_vis {
            st.popup_target_lang = cfg_target;
        }
        st.config = trans_cfg.clone();
        st.popup_visible = true;

        let mut auto_text: Option<String> = None;
        if let Some(text) = prefill_text {
            if !text.trim().is_empty() {
                auto_text = Some(text);
            }
        } else if let Ok(Some(ClipboardContent::Text(clip))) = read_clipboard_content() {
            if !clip.trim().is_empty() && clip != st.last_clipboard_text {
                st.last_clipboard_text = clip.clone();
                auto_text = Some(clip);
            }
        }
        sync_popup_view(&win, &st, true);
        let job = auto_text.map(|txt| {
            (
                trans_cfg,
                st.popup_source_lang.clone(),
                st.popup_target_lang.clone(),
                txt,
            )
        });
        (was_vis, job)
    };

    let dark = theme::is_dark();
    win.set_dark_mode(dark);
    sync_palette(&win.global::<Palette>());
    win.set_clear_confirming(false);
    if !was_visible {
        if let Some(pos) = compute_popup_pos_near_cursor(POPUP_LOGICAL_W, POPUP_LOGICAL_H) {
            win.window().set_position(slint::WindowPosition::Physical(
                slint::PhysicalPosition::new(pos.x, pos.y),
            ));
        }
    }
    let _ = win.show();
    crate::settings_ui::bridge::apply_window_dark_titlebar(win.window(), dark);
    focus_topmost_window(win.window());

    if let Some((cfg, src, dst, text)) = auto_send_job {
        spawn_turn_translation(&st_rc, cfg, src, dst, text);
    } else {
        win.invoke_scroll_to_bottom();
        win.invoke_focus_input();
    }
}

pub(in crate::settings_ui) fn handle_quick_translate_done(
    turn_id: u64,
    result: Result<String, (String, bool)>,
) {
    let st_rc = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|ctx| ctx.quick_translate_state.clone())
    });
    let Some(st_rc) = st_rc else {
        return;
    };
    {
        let mut st = st_rc.borrow_mut();
        let entry_to_save = if let Some(turn) = st.turns.iter_mut().find(|t| t.id == turn_id) {
            turn.loading = false;
            match result {
                Ok(translated) => {
                    turn.is_error = false;
                    turn.not_configured = false;
                    turn.result_text = translated.clone();
                    Some(TranslateHistoryEntry {
                        id: turn.id,
                        session_id: turn.session_id,
                        timestamp: turn.timestamp,
                        source_lang: turn.source_lang.clone(),
                        target_lang: turn.target_lang.clone(),
                        provider: turn.provider.clone(),
                        source_text: turn.source_text.clone(),
                        translated_text: translated,
                    })
                }
                Err((msg, not_cfg)) => {
                    turn.is_error = true;
                    turn.not_configured = not_cfg;
                    turn.result_text = msg;
                    None
                }
            }
        } else {
            None
        };
        if let Some(entry) = entry_to_save {
            st.store.upsert(entry);
        }
    }
    sync_all_chat_views(true);
}

pub(in crate::settings_ui) fn sync_quick_translate_config_on_slint_thread(
    trans_cfg: TranslationConfig,
) {
    let st_rc = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|ctx| ctx.quick_translate_state.clone())
    });
    let Some(st_rc) = st_rc else {
        return;
    };
    {
        let mut st = st_rc.borrow_mut();
        let old_cfg_target = normalize_language_code(&st.config.target_lang);
        let new_cfg_target = normalize_language_code(&trans_cfg.target_lang);
        if st.popup_target_lang == old_cfg_target || !st.popup_visible {
            st.popup_target_lang = new_cfg_target.to_string();
        }
        if st.settings_target_lang == old_cfg_target {
            st.settings_target_lang = new_cfg_target.to_string();
        }
        st.config = trans_cfg;
    }
    sync_all_chat_views(false);
}

pub(in crate::settings_ui) fn refresh_quick_translate_theme_on_slint_thread() {
    let dark = theme::is_dark();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            if let Some(w) = ctx.quick_translate_win.as_ref().and_then(|wk| wk.upgrade()) {
                w.set_dark_mode(dark);
                sync_palette(&w.global::<Palette>());
                crate::settings_ui::bridge::apply_window_dark_titlebar(w.window(), dark);
            }
        }
    });
}
