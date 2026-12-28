//! 快捷翻译多会话状态模型与历史持久化。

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
    language_display_label, translate_text_with_langs, TranslateError, TranslationConfig,
};
use rustpin_platform::write_text_to_clipboard;
use slint::{ModelRc, VecModel};

use crate::history::{format_entry_time, now_unix_and_offset};
use crate::translate_history::{
    format_lang_pair, summarize_sessions, TranslateHistoryEntry, TranslateHistoryStore,
};

use crate::settings_ui::bridge::{
    send_ui_cmd, QuickTranslateWindow, SettingsWindow, TranslateChatItem, TranslateSessionItem,
    UiCmd, SLINT_CTX,
};

#[derive(Debug, Clone)]
pub(in crate::settings_ui) struct ChatTurn {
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

pub(in crate::settings_ui) struct QuickTranslateState {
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
    pub(super) fn ensure_store_path(&mut self) {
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

pub(super) fn sync_popup_view(
    win: &QuickTranslateWindow,
    st: &QuickTranslateState,
    scroll_bottom: bool,
) {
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

pub(super) fn sync_settings_chat_view(
    win: &SettingsWindow,
    st: &QuickTranslateState,
    scroll_bottom: bool,
) {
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
pub(in crate::settings_ui) fn sync_all_chat_views(scroll_bottom: bool) {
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

pub(super) fn start_new_session(st_rc: &Rc<RefCell<QuickTranslateState>>) {
    {
        let mut st = st_rc.borrow_mut();
        st.ensure_store_path();
        if st.current_session_has_turns() {
            st.active_session_id = st.allocate_new_session_id();
        }
    }
    sync_all_chat_views(true);
}

pub(super) fn switch_active_session(st_rc: &Rc<RefCell<QuickTranslateState>>, sid_str: &str) {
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

pub(super) fn delete_session_by_id(st_rc: &Rc<RefCell<QuickTranslateState>>, sid_str: &str) {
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

pub(super) fn spawn_turn_translation(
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

pub(super) fn retry_turn_by_id(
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

pub(super) fn copy_turn_field(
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

pub(super) fn turn_source_text(
    st_rc: &Rc<RefCell<QuickTranslateState>>,
    id_str: &str,
) -> Option<String> {
    let turn_id = id_str.parse::<u64>().ok()?;
    st_rc
        .borrow()
        .turns
        .iter()
        .find(|t| t.id == turn_id)
        .map(|t| t.source_text.clone())
}

pub(super) fn delete_turn_by_id(st_rc: &Rc<RefCell<QuickTranslateState>>, id_str: &str) {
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

pub(super) fn clear_all_turns(st_rc: &Rc<RefCell<QuickTranslateState>>) {
    {
        let mut st = st_rc.borrow_mut();
        st.turns.clear();
        st.store.clear();
        st.last_clipboard_text.clear();
        st.active_session_id = st.allocate_new_session_id();
    }
    sync_all_chat_views(false);
}
