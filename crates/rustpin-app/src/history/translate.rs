//! 快捷翻译多会话对话历史持久化仓库。
//!
//! 职责：
//! - 将对话式快捷翻译的成功记录按 `session_id` 归组并以原子写入的 TSV 持久化到 `<DataDir>/translate_history.tsv`；
//! - 支持新建对话会话、按会话浏览/切换、按关键词检索历史会话（原文/译文/语言/引擎）、单条/整会话删除与清空；
//! - 兼容旧版 7 列格式（无 `session_id` 时平滑归入会话 `1`）；
//! - 供 `Alt+C` 独立快捷翻译弹窗与「设置中心 → 翻译 → 快捷翻译」共享同一份历史数据。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rustpin_ocr::language_display_label;
use rustpin_platform::atomic_write_file;

use crate::config::AppConfig;

/// 最多保留的历史对话条数，兼顾回顾深度与启动加载速度。
const MAX_HISTORY_ENTRIES: usize = 400;
const SESSION_TITLE_MAX_CHARS: usize = 26;

/// 单条已持久化的翻译对话记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateHistoryEntry {
    pub id: u64,
    pub session_id: u64,
    pub timestamp: u64,
    pub source_lang: String,
    pub target_lang: String,
    pub provider: String,
    pub source_text: String,
    pub translated_text: String,
}

/// 翻译历史侧栏中展示的单个会话摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateSessionSummary {
    pub session_id: u64,
    pub title: String,
    pub updated_at: u64,
    pub message_count: usize,
    pub lang_pair: String,
}

/// 生成对话气泡顶部显示的语言方向标签（如 `自动检测 → 英语`）。
pub fn format_lang_pair(source_lang: &str, target_lang: &str) -> String {
    format!(
        "{} → {}",
        language_display_label(source_lang, false),
        language_display_label(target_lang, true)
    )
}

/// 按关键词模糊匹配原文、译文、语言方向或翻译服务名称。
pub fn matches_translate_query(
    source_text: &str,
    result_text: &str,
    provider: &str,
    source_lang: &str,
    target_lang: &str,
    query_lower: &str,
) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    source_text.to_lowercase().contains(query_lower)
        || result_text.to_lowercase().contains(query_lower)
        || provider.to_lowercase().contains(query_lower)
        || format_lang_pair(source_lang, target_lang)
            .to_lowercase()
            .contains(query_lower)
}

/// 生成单行会话标题摘要（折叠换行并按字符数截断）。
pub fn make_session_title(source_text: &str) -> String {
    let collapsed = source_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        return "新翻译".into();
    }
    let mut title: String = collapsed.chars().take(SESSION_TITLE_MAX_CHARS).collect();
    if collapsed.chars().count() > SESSION_TITLE_MAX_CHARS {
        title.push('…');
    }
    title
}

/// 翻译历史本地仓库（按从旧到新的对话顺序存储，支持多会话分组）。
pub struct TranslateHistoryStore {
    path: PathBuf,
    entries: Vec<TranslateHistoryEntry>,
}

impl TranslateHistoryStore {
    pub fn open_default() -> Self {
        Self::open(Self::default_path())
    }

    pub fn default_path() -> PathBuf {
        AppConfig::app_data_dir().join("translate_history.tsv")
    }

    pub fn open(path: PathBuf) -> Self {
        let mut store = Self {
            path,
            entries: Vec::new(),
        };
        store.reload();
        store
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn entries(&self) -> &[TranslateHistoryEntry] {
        &self.entries
    }

    pub fn reload(&mut self) {
        self.entries.clear();
        let Ok(content) = fs::read_to_string(&self.path) else {
            return;
        };
        for line in content.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 8 {
                let (Ok(id), Ok(session_id), Ok(timestamp)) = (
                    parts[0].parse::<u64>(),
                    parts[1].parse::<u64>(),
                    parts[2].parse::<u64>(),
                ) else {
                    continue;
                };
                self.entries.push(TranslateHistoryEntry {
                    id,
                    session_id: session_id.max(1),
                    timestamp,
                    source_lang: unescape_tsv(parts[3]),
                    target_lang: unescape_tsv(parts[4]),
                    provider: unescape_tsv(parts[5]),
                    source_text: unescape_tsv(parts[6]),
                    translated_text: unescape_tsv(parts[7]),
                });
            } else if parts.len() >= 7 {
                // 兼容旧版 7 列索引（无 session_id 列时统一归入会话 1）。
                let (Ok(id), Ok(timestamp)) = (parts[0].parse::<u64>(), parts[1].parse::<u64>())
                else {
                    continue;
                };
                self.entries.push(TranslateHistoryEntry {
                    id,
                    session_id: 1,
                    timestamp,
                    source_lang: unescape_tsv(parts[2]),
                    target_lang: unescape_tsv(parts[3]),
                    provider: unescape_tsv(parts[4]),
                    source_text: unescape_tsv(parts[5]),
                    translated_text: unescape_tsv(parts[6]),
                });
            }
        }
        if self.entries.len() > MAX_HISTORY_ENTRIES {
            let drain_n = self.entries.len() - MAX_HISTORY_ENTRIES;
            self.entries.drain(0..drain_n);
        }
    }

    /// 分配一个单调递增的新记录 ID（毫秒时间戳保底递增）。
    pub fn allocate_id(&self) -> (u64, u64) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let now_ms = now.as_millis() as u64;
        let max_existing = self.entries.iter().map(|e| e.id).max().unwrap_or(0);
        (now_ms.max(max_existing.saturating_add(1)), now.as_secs())
    }

    /// 分配一个新的唯一会话 ID。
    pub fn allocate_session_id(&self) -> u64 {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let max_existing = self.entries.iter().map(|e| e.session_id).max().unwrap_or(0);
        now_ms.max(max_existing.saturating_add(1))
    }

    /// 按会话分组生成历史列表（最近更新的会话排在最前，支持按关键词筛选）。
    #[allow(dead_code)]
    pub fn sessions(&self, query: &str) -> Vec<TranslateSessionSummary> {
        summarize_sessions(
            self.entries.iter().map(|e| {
                (
                    e.session_id,
                    e.timestamp,
                    e.source_lang.as_str(),
                    e.target_lang.as_str(),
                    e.provider.as_str(),
                    e.source_text.as_str(),
                    e.translated_text.as_str(),
                )
            }),
            query,
        )
    }

    /// 写入或更新一条成功的翻译记录并落盘。
    pub fn upsert(&mut self, entry: TranslateHistoryEntry) {
        if let Some(existing) = self.entries.iter_mut().find(|e| e.id == entry.id) {
            *existing = entry;
        } else {
            self.entries.push(entry);
            if self.entries.len() > MAX_HISTORY_ENTRIES {
                let drain_n = self.entries.len() - MAX_HISTORY_ENTRIES;
                self.entries.drain(0..drain_n);
            }
        }
        self.save();
    }

    pub fn delete(&mut self, id: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        if self.entries.len() != before {
            self.save();
            true
        } else {
            false
        }
    }

    /// 删除整个会话的全部持久化记录。
    pub fn delete_session(&mut self, session_id: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.session_id != session_id);
        if self.entries.len() != before {
            self.save();
            true
        } else {
            false
        }
    }

    pub fn clear(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        self.entries.clear();
        self.save();
    }

    fn save(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut out = String::with_capacity(self.entries.len() * 140);
        for e in &self.entries {
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                e.id,
                e.session_id,
                e.timestamp,
                escape_tsv(&e.source_lang),
                escape_tsv(&e.target_lang),
                escape_tsv(&e.provider),
                escape_tsv(&e.source_text),
                escape_tsv(&e.translated_text),
            ));
        }
        let _ = atomic_write_file(&self.path, out.as_bytes());
    }
}

/// 将任意有序消息流按 `session_id` 聚合成最近更新优先的会话列表（支持按关键词过滤）。
pub fn summarize_sessions<'a>(
    items: impl Iterator<Item = (u64, u64, &'a str, &'a str, &'a str, &'a str, &'a str)>,
    query: &str,
) -> Vec<TranslateSessionSummary> {
    let q = query.trim().to_lowercase();
    struct Acc {
        title: String,
        updated_at: u64,
        count: usize,
        lang_pair: String,
        matched: bool,
    }
    let mut map: BTreeMap<u64, Acc> = BTreeMap::new();
    for (sid, ts, src_lang, dst_lang, provider, src_text, res_text) in items {
        let hit = matches_translate_query(src_text, res_text, provider, src_lang, dst_lang, &q);
        let entry = map.entry(sid).or_insert_with(|| Acc {
            title: make_session_title(src_text),
            updated_at: ts,
            count: 0,
            lang_pair: format_lang_pair(src_lang, dst_lang),
            matched: false,
        });
        entry.count += 1;
        if ts >= entry.updated_at {
            entry.updated_at = ts;
            entry.lang_pair = format_lang_pair(src_lang, dst_lang);
        }
        entry.matched |= hit;
    }
    let mut list: Vec<TranslateSessionSummary> = map
        .into_iter()
        .filter(|(_, acc)| acc.matched)
        .map(|(session_id, acc)| TranslateSessionSummary {
            session_id,
            title: acc.title,
            updated_at: acc.updated_at,
            message_count: acc.count,
            lang_pair: acc.lang_pair,
        })
        .collect();
    list.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| b.session_id.cmp(&a.session_id))
    });
    list
}

fn escape_tsv(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

fn unescape_tsv(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('n') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translate_history_roundtrips_sessions_multiline_and_filters() {
        let dir =
            std::env::temp_dir().join(format!("rustpin-trans-hist-test-{}", std::process::id()));
        let path = dir.join("translate_history.tsv");
        let _ = fs::remove_dir_all(&dir);

        let mut store = TranslateHistoryStore::open(path.clone());
        let s1 = store.allocate_session_id();
        let (id1, ts1) = store.allocate_id();
        store.upsert(TranslateHistoryEntry {
            id: id1,
            session_id: s1,
            timestamp: ts1,
            source_lang: "auto".into(),
            target_lang: "en".into(),
            provider: "AI 翻译".into(),
            source_text: "第一行\n第二行\t带制表符".into(),
            translated_text: "Line 1\nLine 2\twith tab".into(),
        });

        let s2 = s1 + 1;
        let (id2, ts2) = store.allocate_id();
        assert!(id2 > id1);
        store.upsert(TranslateHistoryEntry {
            id: id2,
            session_id: s2,
            timestamp: ts2 + 10,
            source_lang: "en".into(),
            target_lang: "ja".into(),
            provider: "DeepL".into(),
            source_text: "Good morning".into(),
            translated_text: "おはようございます".into(),
        });

        let reloaded = TranslateHistoryStore::open(path.clone());
        assert_eq!(reloaded.entries().len(), 2);
        assert_eq!(reloaded.entries()[0].session_id, s1);
        assert_eq!(
            reloaded.entries()[0].source_text,
            "第一行\n第二行\t带制表符"
        );
        assert_eq!(
            reloaded.entries()[0].translated_text,
            "Line 1\nLine 2\twith tab"
        );

        let all_sessions = reloaded.sessions("");
        assert_eq!(all_sessions.len(), 2);
        assert_eq!(all_sessions[0].session_id, s2);
        assert_eq!(all_sessions[0].title, "Good morning");
        assert_eq!(all_sessions[1].session_id, s1);

        let filtered = reloaded.sessions("日语");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].session_id, s2);

        let mut mutable = reloaded;
        assert!(mutable.delete_session(s2));
        assert_eq!(mutable.entries().len(), 1);
        assert!(mutable.delete(id1));
        assert!(mutable.entries().is_empty());

        // 验证旧版 7 列格式向后兼容
        let legacy = "100\t1700000000\tauto\ten\tAI 翻译\t你好\tHello\n";
        fs::write(&path, legacy).unwrap();
        let migrated = TranslateHistoryStore::open(path);
        assert_eq!(migrated.entries().len(), 1);
        assert_eq!(migrated.entries()[0].session_id, 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
