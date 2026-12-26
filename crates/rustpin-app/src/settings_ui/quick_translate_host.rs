//! 快捷翻译（`Alt+C` 独立弹窗与「设置 → 翻译 → 快捷翻译」）多会话共享宿主模块。
//!
//! 职责：
//! - 统一维护持久化多会话翻译历史（`TranslateHistoryStore`）与内存中的进行中/失败对话轮次；
//! - 支持折叠/展开翻译历史侧栏、新建空白对话、切换历史会话、删除单条或整段会话以及清空全部历史；
//! - 驱动 `QuickTranslateWindow` 与 `SettingsWindow` 翻译页共用同一份会话与配置，任一端变更实时双向同步。

use std::cell::RefCell;
use std::rc::Rc;
use std::thread;

use rustpin_ocr::{
    language_display_label, normalize_language_code, translate_text_with_langs, TranslateError,
    TranslationConfig,
};
use rustpin_platform::{read_clipboard_content, write_text_to_clipboard, ClipboardContent};
use slint::{ComponentHandle, ModelRc, VecModel};
use tracing::error;

use crate::controller_bus::{self, ControllerMsg};
use crate::history::{format_entry_time, now_unix_and_offset};
use crate::theme;
use crate::translate_history::{
    format_lang_pair, summarize_sessions, TranslateHistoryEntry, TranslateHistoryStore,
};

use super::clipboard_popup_host::focus_topmost_window;
use super::settings_helpers::{build_lang_options_model, compute_popup_pos_near_cursor};
use super::{
    send_ui_cmd, sync_palette, Palette, QuickTranslateWindow, SettingsWindow, TranslateChatItem,
    TranslateSessionItem, UiCmd, SLINT_CTX,
};

const POPUP_LOGICAL_W: f32 = 600.0;
const POPUP_LOGICAL_H: f32 = 540.0;

#[derive(Debug, Clone)]
pub(super) struct ChatTurn {
    pub id: u64,
    pub session_id: u64,
    pub timestamp: u64,
    pub source_lang: String,
    pub target_lang: String,
    pub provider: String,
    pub source_text: String,
    pub result_text: String,
    pub loading: bool,
    pub is_error: bool,
    pub not_configured: bool,
}

impl ChatTurn {
    fn from_history(e: &TranslateHistoryEntry) -> Self {
        Self {
            id: e.id,
            session_id: e.session_id,
            timestamp: e.timestamp,
            source_lang: e.source_lang.clone(),
            target_lang: e.target_lang.clone(),
            provider: e.provider.clone(),
            source_text: e.source_text.clone(),
            result_text: e.translated_text.clone(),
            loading: false,
            is_error: false,
            not_configured: false,
        }
    }

    fn lang_pair_label(&self) -> String {
        format_lang_pair(&self.source_lang, &self.target_lang)
    }
}

pub(super) struct QuickTranslateState {
    pub store: TranslateHistoryStore,
    pub turns: Vec<ChatTurn>,
    /// 当前正在查看/发送的会话 ID；新建空白对话时分配新 ID（首条消息发送后即出现在历史侧栏）。
    pub active_session_id: u64,
    pub config: TranslationConfig,
    pub popup_source_lang: String,
    pub popup_target_lang: String,
    pub popup_search: String,
    pub popup_visible: bool,
    pub last_clipboard_text: String,
    pub settings_source_lang: String,
    pub settings_target_lang: String,
    pub settings_search: String,
}

impl Default for QuickTranslateState {
    fn default() -> Self {
        let store = TranslateHistoryStore::open_default();
        let turns: Vec<ChatTurn> = store.entries().iter().map(ChatTurn::from_history).collect();
        let active_session_id =
            latest_session_id(&turns).unwrap_or_else(|| store.allocate_session_id());
        Self {
            store,
            turns,
            active_session_id,
            config: TranslationConfig::default(),
            popup_source_lang: "auto".into(),
            popup_target_lang: "auto".into(),
            popup_search: String::new(),
            popup_visible: false,
            last_clipboard_text: String::new(),
            settings_source_lang: "auto".into(),
            settings_target_lang: "auto".into(),
            settings_search: String::new(),
        }
    }
}

fn latest_session_id(turns: &[ChatTurn]) -> Option<u64> {
    turns
        .iter()
        .max_by(|a, b| {
            a.timestamp
                .cmp(&b.timestamp)
                .then_with(|| a.session_id.cmp(&b.session_id))
        })
        .map(|t| t.session_id)
}

impl QuickTranslateState {
    fn ensure_store_path(&mut self) {
        let expected = TranslateHistoryStore::default_path();
        if self.store.path() != expected {
            self.store = TranslateHistoryStore::open(expected);
            self.turns = self
                .store
                .entries()
                .iter()
                .map(ChatTurn::from_history)
                .collect();
            self.active_session_id =
                latest_session_id(&self.turns).unwrap_or_else(|| self.store.allocate_session_id());
        }
    }

    fn allocate_turn_id(&self) -> (u64, u64) {
        let (store_id, ts) = self.store.allocate_id();
        let max_turn = self.turns.iter().map(|t| t.id).max().unwrap_or(0);
        (store_id.max(max_turn.saturating_add(1)), ts)
    }

    fn allocate_new_session_id(&self) -> u64 {
        let store_sid = self.store.allocate_session_id();
        let max_turn_sid = self.turns.iter().map(|t| t.session_id).max().unwrap_or(0);
        store_sid
            .max(max_turn_sid.saturating_add(1))
            .max(self.active_session_id.saturating_add(1))
    }

    fn current_session_has_turns(&self) -> bool {
        self.turns
            .iter()
            .any(|t| t.session_id == self.active_session_id)
    }

    fn any_loading_in_active_session(&self) -> bool {
        self.turns
            .iter()
            .any(|t| t.session_id == self.active_session_id && t.loading)
    }

    fn total_session_count(&self) -> usize {
        let mut sids: Vec<u64> = self.turns.iter().map(|t| t.session_id).collect();
        sids.sort_unstable();
        sids.dedup();
        sids.len()
    }

    fn build_sessions_model(&self, query: &str) -> ModelRc<TranslateSessionItem> {
        let summaries = summarize_sessions(
            self.turns.iter().map(|t| {
                (
                    t.session_id,
                    t.timestamp,
                    t.source_lang.as_str(),
                    t.target_lang.as_str(),
                    t.provider.as_str(),
                    t.source_text.as_str(),
                    t.result_text.as_str(),
                )
            }),
            query,
        );
        let (now_secs, offset_secs) = now_unix_and_offset();
        let items: Vec<TranslateSessionItem> = summaries
            .into_iter()
            .map(|s| {
                let time_str = format_entry_time(s.updated_at, now_secs, offset_secs);
                TranslateSessionItem {
                    id: s.session_id.to_string().into(),
                    title: s.title.into(),
                    meta_text: format!("{} 条 · {}", s.message_count, time_str).into(),
                    lang_pair_text: s.lang_pair.into(),
                    active: s.session_id == self.active_session_id,
                }
            })
            .collect();
        ModelRc::new(VecModel::from(items))
    }

    fn build_active_chat_model(&self) -> ModelRc<TranslateChatItem> {
        let (now_secs, offset_secs) = now_unix_and_offset();
        let items: Vec<TranslateChatItem> = self
            .turns
            .iter()
            .filter(|t| t.session_id == self.active_session_id)
            .map(|t| TranslateChatItem {
                id: t.id.to_string().into(),
                time_text: format_entry_time(t.timestamp, now_secs, offset_secs).into(),
                lang_pair_text: t.lang_pair_label().into(),
                provider_text: t.provider.clone().into(),
                source_text: t.source_text.clone().into(),
                result_text: t.result_text.clone().into(),
                loading: t.loading,
                is_error: t.is_error,
                not_configured: t.not_configured,
            })
            .collect();
        ModelRc::new(VecModel::from(items))
    }
}

fn sync_popup_view(win: &QuickTranslateWindow, st: &QuickTranslateState, scroll_bottom: bool) {
    win.set_provider_label(st.config.provider.display_name().into());
    win.set_source_lang_code(st.popup_source_lang.as_str().into());
    win.set_source_lang_label(language_display_label(&st.popup_source_lang, false).into());
    win.set_target_lang_code(st.popup_target_lang.as_str().into());
    win.set_target_lang_label(language_display_label(&st.popup_target_lang, true).into());
    win.set_sessions(st.build_sessions_model(&st.popup_search));
    win.set_messages(st.build_active_chat_model());
    win.set_total_session_count(st.total_session_count() as i32);
    win.set_busy(st.any_loading_in_active_session());
    if scroll_bottom {
        win.invoke_scroll_to_bottom();
    }
}

fn sync_settings_chat_view(win: &SettingsWindow, st: &QuickTranslateState, scroll_bottom: bool) {
    win.set_qt_source_lang_code(st.settings_source_lang.as_str().into());
    win.set_qt_source_lang_label(language_display_label(&st.settings_source_lang, false).into());
    win.set_qt_target_lang_code(st.settings_target_lang.as_str().into());
    win.set_qt_target_lang_label(language_display_label(&st.settings_target_lang, true).into());
    win.set_qt_sessions(st.build_sessions_model(&st.settings_search));
    win.set_qt_messages(st.build_active_chat_model());
    win.set_qt_total_session_count(st.total_session_count() as i32);
    win.set_qt_busy(st.any_loading_in_active_session());
    if scroll_bottom {
        win.set_qt_scroll_trigger(win.get_qt_scroll_trigger().wrapping_add(1));
    }
}

/// 将共享会话列表与当前对话流同步到所有已创建的快捷翻译界面（`Alt+C` 弹窗 + 设置中心翻译页）。
pub(super) fn sync_all_chat_views(scroll_bottom: bool) {
    let handles = SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let ctx = borrow.as_ref()?;
        Some((
            ctx.quick_translate_state.clone(),
            ctx.quick_translate_win.as_ref().and_then(|w| w.upgrade()),
            ctx.win.as_ref().and_then(|w| w.upgrade()),
        ))
    });
    let Some((st_rc, popup_win, settings_win)) = handles else {
        return;
    };
    let st = st_rc.borrow();
    if let Some(pw) = popup_win {
        sync_popup_view(&pw, &st, scroll_bottom);
    }
    if let Some(sw) = settings_win {
        sync_settings_chat_view(&sw, &st, scroll_bottom);
    }
}

fn start_new_session(st_rc: &Rc<RefCell<QuickTranslateState>>) {
    {
        let mut st = st_rc.borrow_mut();
        st.ensure_store_path();
        if st.current_session_has_turns() {
            st.active_session_id = st.allocate_new_session_id();
        }
    }
    sync_all_chat_views(true);
}

fn switch_active_session(st_rc: &Rc<RefCell<QuickTranslateState>>, sid_str: &str) {
    let Ok(sid) = sid_str.parse::<u64>() else {
        return;
    };
    {
        let mut st = st_rc.borrow_mut();
        if st.active_session_id == sid {
            return;
        }
        st.active_session_id = sid;
    }
    sync_all_chat_views(true);
}

fn delete_session_by_id(st_rc: &Rc<RefCell<QuickTranslateState>>, sid_str: &str) {
    let Ok(sid) = sid_str.parse::<u64>() else {
        return;
    };
    {
        let mut st = st_rc.borrow_mut();
        st.turns.retain(|t| t.session_id != sid);
        st.store.delete_session(sid);
        if st.active_session_id == sid {
            st.active_session_id =
                latest_session_id(&st.turns).unwrap_or_else(|| st.allocate_new_session_id());
        }
    }
    sync_all_chat_views(true);
}

fn spawn_turn_translation(
    st_rc: &Rc<RefCell<QuickTranslateState>>,
    config: TranslationConfig,
    source_lang: String,
    target_lang: String,
    source_text: String,
) {
    let trimmed = source_text.trim();
    if trimmed.is_empty() {
        return;
    }
    let text = trimmed.to_string();
    let provider_name = config.provider.display_name().to_string();
    let turn_id = {
        let mut st = st_rc.borrow_mut();
        st.ensure_store_path();
        st.config = config.clone();
        let (id, timestamp) = st.allocate_turn_id();
        let session_id = st.active_session_id;
        st.turns.push(ChatTurn {
            id,
            session_id,
            timestamp,
            source_lang: source_lang.clone(),
            target_lang: target_lang.clone(),
            provider: provider_name,
            source_text: text.clone(),
            result_text: String::new(),
            loading: true,
            is_error: false,
            not_configured: false,
        });
        id
    };
    sync_all_chat_views(true);

    thread::spawn(move || {
        let result = match translate_text_with_langs(&config, &text, &source_lang, &target_lang) {
            Ok(out) => Ok(out),
            Err(TranslateError::NotConfigured(msg)) => Err((msg, true)),
            Err(err) => Err((err.to_string(), false)),
        };
        send_ui_cmd(UiCmd::QuickTranslateDone { turn_id, result });
    });
}

fn retry_turn_by_id(
    st_rc: &Rc<RefCell<QuickTranslateState>>,
    config: TranslationConfig,
    id_str: &str,
) {
    let Ok(turn_id) = id_str.parse::<u64>() else {
        return;
    };
    let job = {
        let mut st = st_rc.borrow_mut();
        st.config = config.clone();
        let provider_name = config.provider.display_name().to_string();
        let Some(turn) = st.turns.iter_mut().find(|t| t.id == turn_id) else {
            return;
        };
        turn.loading = true;
        turn.is_error = false;
        turn.not_configured = false;
        turn.provider = provider_name;
        (
            turn.source_text.clone(),
            turn.source_lang.clone(),
            turn.target_lang.clone(),
        )
    };
    sync_all_chat_views(false);

    let (text, src, dst) = job;
    thread::spawn(move || {
        let result = match translate_text_with_langs(&config, &text, &src, &dst) {
            Ok(out) => Ok(out),
            Err(TranslateError::NotConfigured(msg)) => Err((msg, true)),
            Err(err) => Err((err.to_string(), false)),
        };
        send_ui_cmd(UiCmd::QuickTranslateDone { turn_id, result });
    });
}

fn copy_turn_field(
    st_rc: &Rc<RefCell<QuickTranslateState>>,
    id_str: &str,
    copy_result: bool,
) -> bool {
    let Ok(turn_id) = id_str.parse::<u64>() else {
        return false;
    };
    let text = {
        let st = st_rc.borrow();
        let Some(turn) = st.turns.iter().find(|t| t.id == turn_id) else {
            return false;
        };
        if copy_result {
            if turn.loading || turn.is_error || turn.result_text.trim().is_empty() {
                return false;
            }
            turn.result_text.clone()
        } else {
            turn.source_text.clone()
        }
    };
    write_text_to_clipboard(&text).is_ok()
}

fn turn_source_text(st_rc: &Rc<RefCell<QuickTranslateState>>, id_str: &str) -> Option<String> {
    let turn_id = id_str.parse::<u64>().ok()?;
    st_rc
        .borrow()
        .turns
        .iter()
        .find(|t| t.id == turn_id)
        .map(|t| t.source_text.clone())
}

fn delete_turn_by_id(st_rc: &Rc<RefCell<QuickTranslateState>>, id_str: &str) {
    let Ok(turn_id) = id_str.parse::<u64>() else {
        return;
    };
    {
        let mut st = st_rc.borrow_mut();
        st.turns.retain(|t| t.id != turn_id);
        st.store.delete(turn_id);
    }
    sync_all_chat_views(false);
}

fn clear_all_turns(st_rc: &Rc<RefCell<QuickTranslateState>>) {
    {
        let mut st = st_rc.borrow_mut();
        st.turns.clear();
        st.store.clear();
        st.last_clipboard_text.clear();
        st.active_session_id = st.allocate_new_session_id();
    }
    sync_all_chat_views(false);
}

fn ensure_quick_translate_window() -> Option<QuickTranslateWindow> {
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

/// 绑定设置中心「翻译 → 快捷翻译」工作台回调，与 `Alt+C` 弹窗共享多会话历史仓库与实时配置。
pub(super) fn bind_settings_quick_translate_callbacks(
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

/// 当用户在设置中心更改默认目标语言时，同步更新设置页快捷翻译工作台的默认目标语言。
pub(super) fn sync_settings_target_lang(code: &str) {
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
pub(super) fn open_quick_translate_on_slint_thread(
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
    super::apply_window_dark_titlebar(win.window(), dark);
    focus_topmost_window(win.window());

    if let Some((cfg, src, dst, text)) = auto_send_job {
        spawn_turn_translation(&st_rc, cfg, src, dst, text);
    } else {
        win.invoke_scroll_to_bottom();
        win.invoke_focus_input();
    }
}

pub(super) fn handle_quick_translate_done(turn_id: u64, result: Result<String, (String, bool)>) {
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

pub(super) fn sync_quick_translate_config_on_slint_thread(trans_cfg: TranslationConfig) {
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

pub(super) fn refresh_quick_translate_theme_on_slint_thread() {
    let dark = theme::is_dark();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            if let Some(w) = ctx.quick_translate_win.as_ref().and_then(|wk| wk.upgrade()) {
                w.set_dark_mode(dark);
                sync_palette(&w.global::<Palette>());
                super::apply_window_dark_titlebar(w.window(), dark);
            }
        }
    });
}
