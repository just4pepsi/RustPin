//! 本地历史记录仓库（无条数上限，支持分类、时间筛选与剪贴板去重）。
//!
//! 索引以原子写入的 TSV 维护在 `<DataDir>/history/index.tsv`：
//! - 图片（截图 / 贴图 / 剪切板图片）以 PNG 落盘并预生成轻量缩略图；
//! - 录屏记录仅引用外部成品路径（`.mp4` / `.gif`）并在仓库内保存首帧缩略图，
//!   删除或清空历史时**绝不删除**外部录屏成品文件；
//! - 剪切板文本将完整 UTF-8 内容保存至 `clip_<id>.txt`，并在索引中保留单行摘要。

pub(crate) mod translate;
pub(crate) mod ui;

#[cfg(test)]
mod tests;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect};
use rustpin_platform::{atomic_write_file, local_time_offset_secs};

use crate::config::AppConfig;

const THUMB_MAX_W: u32 = 320;
const THUMB_MAX_H: u32 = 200;
const TEXT_PREVIEW_CHARS: usize = 140;

/// 历史记录分类 tab。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryCategory {
    All,
    Screenshot,
    Recording,
    Pin,
    Clipboard,
}

impl HistoryCategory {
    pub const fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Screenshot,
            2 => Self::Recording,
            3 => Self::Pin,
            4 => Self::Clipboard,
            _ => Self::All,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Screenshot => "screenshot",
            Self::Recording => "recording",
            Self::Pin => "pin",
            Self::Clipboard => "clipboard",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "all" => Some(Self::All),
            "screenshot" => Some(Self::Screenshot),
            "recording" => Some(Self::Recording),
            "pin" => Some(Self::Pin),
            "clipboard" => Some(Self::Clipboard),
            _ => None,
        }
    }

    /// 兼容旧版 6 列索引中无 `category` 字段的历史数据。
    pub fn infer_from_legacy_kind(kind: &str) -> Self {
        if kind.contains("录屏") {
            Self::Recording
        } else if kind.contains("贴图") {
            Self::Pin
        } else if kind.contains("剪切板") || kind.contains("剪贴板") {
            Self::Clipboard
        } else {
            Self::Screenshot
        }
    }

    pub const fn matches(self, filter: Self) -> bool {
        match filter {
            // 「全部」仅展示截图工具自身数据（截图 / 录屏 / 贴图），不包含系统剪切板内容。
            Self::All => !matches!(self, Self::Clipboard),
            _ => (self as u8) == (filter as u8),
        }
    }
}

/// 时间范围筛选选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryTimeRange {
    All,
    Today,
    Last7Days,
    Last30Days,
}

impl HistoryTimeRange {
    pub const fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Today,
            2 => Self::Last7Days,
            3 => Self::Last30Days,
            _ => Self::All,
        }
    }

    pub fn matches(self, timestamp: u64, now_secs: u64, offset_secs: i64) -> bool {
        let local_now = now_secs as i64 + offset_secs;
        let today_day = local_now.div_euclid(86_400);
        let today_start_utc = (today_day * 86_400 - offset_secs).max(0) as u64;
        match self {
            Self::All => true,
            Self::Today => timestamp >= today_start_utc,
            Self::Last7Days => timestamp >= today_start_utc.saturating_sub(6 * 86_400),
            Self::Last30Days => timestamp >= today_start_utc.saturating_sub(29 * 86_400),
        }
    }
}

/// 历史条目载荷类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryPayloadKind {
    Image,
    Video,
    Text,
}

impl HistoryPayloadKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Text => "text",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "video" => Self::Video,
            "text" => Self::Text,
            _ => Self::Image,
        }
    }
}

/// 单条历史记录元数据。
#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub id: u64,
    pub timestamp: u64,
    pub width: u32,
    pub height: u32,
    pub category: HistoryCategory,
    pub payload: HistoryPayloadKind,
    pub kind: String,
    pub path: PathBuf,
    pub thumb_path: Option<PathBuf>,
    pub preview: String,
    pub content_hash: u64,
}

impl HistoryEntry {
    /// 返回面向用户展示的语义化内容类型标签（避免冗余的「复制 / 贴图 / 保存」动作词）。
    pub fn display_tag(&self) -> &'static str {
        match self.payload {
            HistoryPayloadKind::Image => {
                if self.category == HistoryCategory::Pin {
                    "贴图"
                } else {
                    "截图"
                }
            }
            HistoryPayloadKind::Video => {
                if self
                    .path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
                {
                    "GIF"
                } else {
                    "视频"
                }
            }
            HistoryPayloadKind::Text => {
                if is_likely_url(&self.preview) {
                    "链接"
                } else {
                    "文字"
                }
            }
        }
    }
}

/// 后台线程预编码完成的历史图像载荷，可直接提交至主线程 `HistoryStore` 落盘与入库。
pub struct PreparedHistoryImage {
    pub width: u32,
    pub height: u32,
    pub png_bytes: Vec<u8>,
    pub thumb_png: Option<Vec<u8>>,
}

impl PreparedHistoryImage {
    /// 在任意线程对原始 BGRA 帧执行一次性 PNG 编码与缩略图生成。
    pub fn from_frame(frame: &CapturedFrame) -> std::io::Result<Self> {
        let png_bytes = frame
            .encode_png()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let thumb_png = build_thumbnail_png(frame, THUMB_MAX_W, THUMB_MAX_H);
        Ok(Self {
            width: frame.width(),
            height: frame.height(),
            png_bytes,
            thumb_png,
        })
    }
}

/// 本地无上限历史记录仓库。
pub struct HistoryStore {
    root: PathBuf,
    entries: Vec<HistoryEntry>,
    last_clipboard_hash: Option<u64>,
}

impl HistoryStore {
    pub fn open_default() -> Self {
        Self::open(AppConfig::app_data_dir().join("history"))
    }

    pub fn open(root: PathBuf) -> Self {
        let mut store = Self {
            root,
            entries: Vec::new(),
            last_clipboard_hash: None,
        };
        store.reload();
        store
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    fn index_path(&self) -> PathBuf {
        self.root.join("index.tsv")
    }

    fn next_id(&self) -> (u64, u64) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let now_ms = now.as_millis() as u64;
        let max_existing = self.entries.iter().map(|e| e.id).max().unwrap_or(0);
        let id = now_ms.max(max_existing.saturating_add(1));
        (id, now.as_secs())
    }

    pub fn reload(&mut self) {
        self.entries.clear();
        self.last_clipboard_hash = None;
        let Ok(content) = fs::read_to_string(self.index_path()) else {
            return;
        };
        let mut any_remapped = false;
        for line in content.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            let entry = if parts.len() >= 11 {
                let (Ok(id), Ok(ts), Ok(w), Ok(h), Ok(hash)) = (
                    parts[0].parse::<u64>(),
                    parts[1].parse::<u64>(),
                    parts[2].parse::<u32>(),
                    parts[3].parse::<u32>(),
                    parts[9].parse::<u64>(),
                ) else {
                    continue;
                };
                let category = HistoryCategory::from_key(parts[4])
                    .unwrap_or_else(|| HistoryCategory::infer_from_legacy_kind(parts[6]));
                let payload = HistoryPayloadKind::from_key(parts[5]);
                let (path, remapped_p) = resolve_relocated_path(&self.root, parts[7], true);
                any_remapped |= remapped_p;
                let thumb_path = if parts[8].is_empty() {
                    None
                } else {
                    let (tp, remapped_t) = resolve_relocated_path(&self.root, parts[8], true);
                    any_remapped |= remapped_t;
                    tp.is_file().then_some(tp)
                };
                if !path.is_file() {
                    continue;
                }
                HistoryEntry {
                    id,
                    timestamp: ts,
                    width: w,
                    height: h,
                    category,
                    payload,
                    kind: unescape_tsv(parts[6]),
                    path,
                    thumb_path,
                    preview: unescape_tsv(parts[10]),
                    content_hash: hash,
                }
            } else if parts.len() >= 6 {
                // 兼容旧版 6 列索引（仅截图 PNG）。
                let (Ok(id), Ok(ts), Ok(w), Ok(h)) = (
                    parts[0].parse::<u64>(),
                    parts[1].parse::<u64>(),
                    parts[2].parse::<u32>(),
                    parts[3].parse::<u32>(),
                ) else {
                    continue;
                };
                let (path, remapped) = resolve_relocated_path(&self.root, parts[5], true);
                any_remapped |= remapped;
                if !path.is_file() {
                    continue;
                }
                let kind = parts[4].to_string();
                let category = HistoryCategory::infer_from_legacy_kind(&kind);
                HistoryEntry {
                    id,
                    timestamp: ts,
                    width: w,
                    height: h,
                    category,
                    payload: HistoryPayloadKind::Image,
                    kind,
                    path,
                    thumb_path: None,
                    preview: String::new(),
                    content_hash: 0,
                }
            } else {
                continue;
            };
            self.entries.push(entry);
        }
        self.last_clipboard_hash = self
            .entries
            .iter()
            .find(|e| e.category == HistoryCategory::Clipboard && e.content_hash != 0)
            .map(|e| e.content_hash);
        if any_remapped {
            self.save_index();
        }
    }

    fn save_index(&self) {
        let _ = fs::create_dir_all(&self.root);
        let mut out = String::with_capacity(self.entries.len() * 128);
        for e in &self.entries {
            let thumb = e
                .thumb_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                e.id,
                e.timestamp,
                e.width,
                e.height,
                e.category.key(),
                e.payload.key(),
                escape_tsv(&e.kind),
                e.path.display(),
                thumb,
                e.content_hash,
                escape_tsv(&e.preview),
            ));
        }
        let _ = atomic_write_file(&self.index_path(), out.as_bytes());
    }

    /// 归档一条图像记录（截图 / 贴图 / 长截图 / 剪切板图片），不限制保存条数。
    pub fn record_frame(
        &mut self,
        frame: &CapturedFrame,
        category: HistoryCategory,
        kind: &str,
    ) -> std::io::Result<HistoryEntry> {
        self.record_frame_internal(frame, category, kind, 0)
    }

    /// 归档已预编码完成的图像记录，避免主线程阻塞在 PNG 与缩略图编码上。
    pub fn record_prepared_image(
        &mut self,
        prepared: PreparedHistoryImage,
        category: HistoryCategory,
        kind: &str,
    ) -> std::io::Result<HistoryEntry> {
        self.record_prepared_internal(prepared, category, kind, 0)
    }

    /// 归档系统剪贴板捕获的图片（连续相同哈希自动去重）。
    pub fn record_clipboard_image(
        &mut self,
        frame: &CapturedFrame,
    ) -> std::io::Result<Option<HistoryEntry>> {
        let hash = hash_frame(frame);
        if self.last_clipboard_hash == Some(hash) {
            return Ok(None);
        }
        let entry =
            self.record_frame_internal(frame, HistoryCategory::Clipboard, "剪切板 · 图片", hash)?;
        self.last_clipboard_hash = Some(hash);
        Ok(Some(entry))
    }

    fn record_frame_internal(
        &mut self,
        frame: &CapturedFrame,
        category: HistoryCategory,
        kind: &str,
        content_hash: u64,
    ) -> std::io::Result<HistoryEntry> {
        let prepared = PreparedHistoryImage::from_frame(frame)?;
        self.record_prepared_internal(prepared, category, kind, content_hash)
    }

    fn record_prepared_internal(
        &mut self,
        prepared: PreparedHistoryImage,
        category: HistoryCategory,
        kind: &str,
        content_hash: u64,
    ) -> std::io::Result<HistoryEntry> {
        fs::create_dir_all(&self.root)?;
        let (id, ts) = self.next_id();
        let prefix = match category {
            HistoryCategory::Clipboard => "clip",
            HistoryCategory::Pin => "pin",
            _ => "shot",
        };
        let path = self.root.join(format!("{prefix}_{id}.png"));
        fs::write(&path, &prepared.png_bytes)?;

        let thumb_path = prepared.thumb_png.and_then(|bytes| {
            let tp = self.root.join(format!("thumb_{id}.png"));
            fs::write(&tp, bytes).ok().map(|()| tp)
        });

        let entry = HistoryEntry {
            id,
            timestamp: ts,
            width: prepared.width,
            height: prepared.height,
            category,
            payload: HistoryPayloadKind::Image,
            kind: kind.to_string(),
            path,
            thumb_path,
            preview: String::new(),
            content_hash,
        };
        self.entries.insert(0, entry.clone());
        self.save_index();
        Ok(entry)
    }

    /// 归档系统剪贴板捕获的文本（自动过滤空白并连续去重）。
    pub fn record_clipboard_text(&mut self, text: &str) -> std::io::Result<Option<HistoryEntry>> {
        if text.trim().is_empty() {
            return Ok(None);
        }
        let hash = fnv1a_bytes(text.as_bytes());
        if self.last_clipboard_hash == Some(hash) {
            return Ok(None);
        }
        fs::create_dir_all(&self.root)?;
        let (id, ts) = self.next_id();
        let path = self.root.join(format!("clip_{id}.txt"));
        fs::write(&path, text.as_bytes())?;

        let char_count = text.chars().count() as u32;
        let preview = make_text_preview(text, TEXT_PREVIEW_CHARS);
        let entry = HistoryEntry {
            id,
            timestamp: ts,
            width: char_count,
            height: 0,
            category: HistoryCategory::Clipboard,
            payload: HistoryPayloadKind::Text,
            kind: "剪切板 · 文本".to_string(),
            path,
            thumb_path: None,
            preview,
            content_hash: hash,
        };
        self.entries.insert(0, entry.clone());
        self.last_clipboard_hash = Some(hash);
        self.save_index();
        Ok(Some(entry))
    }

    /// 归档一条录屏成品记录（仅保存索引与仓库内首帧缩略图，不拷贝原视频）。
    pub fn record_video(
        &mut self,
        video_path: &Path,
        duration_ms: u64,
        bytes: u64,
        _frames: u32,
        thumbnail: Option<&(u32, u32, Vec<u8>)>,
    ) -> std::io::Result<HistoryEntry> {
        fs::create_dir_all(&self.root)?;
        let (id, ts) = self.next_id();
        let (w, h, thumb_path) = if let Some((tw, th, bgra)) = thumbnail {
            let tp = encode_bgra_thumbnail_png(*tw, *th, bgra, THUMB_MAX_W, THUMB_MAX_H).and_then(
                |png| {
                    let p = self.root.join(format!("thumb_{id}.png"));
                    fs::write(&p, png).ok().map(|()| p)
                },
            );
            (*tw, *th, tp)
        } else {
            (0, 0, None)
        };
        let is_gif = video_path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"));
        let kind = if is_gif {
            "录屏 · GIF"
        } else {
            "录屏 · MP4"
        };
        let preview = format!("{} · {}", format_duration(duration_ms), format_size(bytes));
        let entry = HistoryEntry {
            id,
            timestamp: ts,
            width: w,
            height: h,
            category: HistoryCategory::Recording,
            payload: HistoryPayloadKind::Video,
            kind: kind.to_string(),
            path: video_path.to_path_buf(),
            thumb_path,
            preview,
            content_hash: 0,
        };
        self.entries.insert(0, entry.clone());
        self.save_index();
        Ok(entry)
    }

    /// 删除单条记录（仅清理仓库内部文件，绝不删除外部录屏视频）。
    pub fn delete(&mut self, id: u64) {
        if let Some(pos) = self.entries.iter().position(|e| e.id == id) {
            let removed = self.entries.remove(pos);
            self.remove_entry_files(&removed);
            self.last_clipboard_hash = self
                .entries
                .iter()
                .find(|e| e.category == HistoryCategory::Clipboard && e.content_hash != 0)
                .map(|e| e.content_hash);
            self.save_index();
        }
    }

    /// 清空全部历史记录（仅清理仓库内部缓存文件，保留外部录屏成品）。
    pub fn clear(&mut self) {
        let removed = std::mem::take(&mut self.entries);
        for e in &removed {
            self.remove_entry_files(e);
        }
        self.last_clipboard_hash = None;
        self.save_index();
    }

    /// 按当前所在分类清空历史记录，返回实际删除条数。
    /// - `All`：清空全部记录（包含剪切板历史）；
    /// - 其余分类：仅清空该分类自身记录。
    ///
    /// 仅清理仓库内部缓存文件，绝不删除外部录屏视频或系统当前剪贴板。
    pub fn clear_category(&mut self, category: HistoryCategory) -> usize {
        if category == HistoryCategory::All {
            let count = self.entries.len();
            self.clear();
            return count;
        }
        let mut kept = Vec::with_capacity(self.entries.len());
        let mut removed = Vec::new();
        for entry in std::mem::take(&mut self.entries) {
            if entry.category == category {
                removed.push(entry);
            } else {
                kept.push(entry);
            }
        }
        for e in &removed {
            self.remove_entry_files(e);
        }
        self.entries = kept;
        if category == HistoryCategory::Clipboard {
            self.last_clipboard_hash = None;
        }
        if !removed.is_empty() {
            self.save_index();
        }
        removed.len()
    }

    fn remove_entry_files(&self, entry: &HistoryEntry) {
        remove_if_inside_root(&self.root, &entry.path);
        if let Some(tp) = &entry.thumb_path {
            remove_if_inside_root(&self.root, tp);
        }
    }

    /// 检查当前内存索引中是否存在已超过保留时长的历史记录。
    pub fn has_expired(&self, retention: crate::config::HistoryRetention) -> bool {
        let Some(days) = retention.days() else {
            return false;
        };
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let cutoff = now_secs.saturating_sub(days * 86_400);
        self.entries.iter().any(|e| e.timestamp < cutoff)
    }

    /// 按保留时长清理已过期的历史记录，返回实际清理的条数。
    ///
    /// 仅清理仓库内部缓存文件，绝不删除外部录屏成品。
    pub fn prune_expired(&mut self, retention: crate::config::HistoryRetention) -> usize {
        let Some(days) = retention.days() else {
            return 0;
        };
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.prune_older_than(now_secs.saturating_sub(days * 86_400))
    }

    /// 清理早于指定 Unix 时间戳（秒）的历史记录，返回实际清理的条数。
    pub fn prune_older_than(&mut self, cutoff_secs: u64) -> usize {
        if self.entries.is_empty() {
            return 0;
        }
        let mut kept = Vec::with_capacity(self.entries.len());
        let mut removed = Vec::new();
        for entry in std::mem::take(&mut self.entries) {
            if entry.timestamp < cutoff_secs {
                removed.push(entry);
            } else {
                kept.push(entry);
            }
        }
        if removed.is_empty() {
            self.entries = kept;
            return 0;
        }
        for e in &removed {
            self.remove_entry_files(e);
        }
        self.entries = kept;
        self.last_clipboard_hash = self
            .entries
            .iter()
            .find(|e| e.category == HistoryCategory::Clipboard && e.content_hash != 0)
            .map(|e| e.content_hash);
        self.save_index();
        removed.len()
    }

    /// 从历史 PNG 解码还原为 BGRA `CapturedFrame`（用于重新贴图/复制/另存为）。
    pub fn load_frame(path: &Path) -> Option<CapturedFrame> {
        let bytes = fs::read(path).ok()?;
        CapturedFrame::decode_png(PhysicalPoint::new(0, 0), &bytes)
    }

    /// 读取剪贴板文本条目的完整内容。
    pub fn load_text(path: &Path) -> Option<String> {
        fs::read_to_string(path).ok()
    }
}

/// 生成供 UI 列表展示的相对时间字符串（基于当前系统本地时区）。
pub fn format_entry_time(timestamp: u64, now_secs: u64, offset_secs: i64) -> String {
    let local_ts = timestamp as i64 + offset_secs;
    let local_now = now_secs as i64 + offset_secs;
    let entry_day = local_ts.div_euclid(86_400);
    let today_day = local_now.div_euclid(86_400);
    let tod = local_ts.rem_euclid(86_400);
    let hour = tod / 3_600;
    let minute = (tod % 3_600) / 60;
    if entry_day == today_day {
        format!("今天 {hour:02}:{minute:02}")
    } else if entry_day == today_day - 1 {
        format!("昨天 {hour:02}:{minute:02}")
    } else {
        let (y, m, d) = civil_from_days(entry_day);
        let (ny, _, _) = civil_from_days(today_day);
        if y == ny {
            format!("{m:02}-{d:02} {hour:02}:{minute:02}")
        } else {
            format!("{y:04}-{m:02}-{d:02} {hour:02}:{minute:02}")
        }
    }
}

pub fn now_unix_and_offset() -> (u64, i64) {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    (now_secs, local_time_offset_secs())
}

pub fn format_duration(ms: u64) -> String {
    let total = ms / 1000;
    format!("{:02}:{:02}", total / 60, total % 60)
}

pub fn format_size(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else {
        format!("{:.0} KB", (bytes as f64 / 1024.0).max(1.0))
    }
}

fn resolve_relocated_path(root: &Path, raw: &str, relocate_if_missing: bool) -> (PathBuf, bool) {
    let raw_path = PathBuf::from(raw);
    if raw_path.is_file() || !relocate_if_missing {
        return (raw_path, false);
    }
    if let Some(name) = raw_path.file_name() {
        let relocated = root.join(name);
        if relocated.is_file() {
            return (relocated, true);
        }
    }
    (raw_path, false)
}

fn remove_if_inside_root(root: &Path, path: &Path) {
    if path.starts_with(root) {
        let _ = fs::remove_file(path);
    }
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

/// 判断文本摘要是否为常见 URL 链接（用于卡片语义标签显示「链接」）。
pub fn is_likely_url(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        r
    } else if let Some(r) = lower.strip_prefix("ftp://") {
        r
    } else if let Some(r) = lower.strip_prefix("www.") {
        r
    } else {
        return false;
    };
    !rest.is_empty() && rest.contains('.')
}

/// 从 URL 链接中提取简洁域名（如 `github.com`），失败时返回 `None`。
pub fn extract_url_host(text: &str) -> Option<String> {
    if !is_likely_url(text) {
        return None;
    }
    let trimmed = text.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("HTTPS://"))
        .or_else(|| trimmed.strip_prefix("http://"))
        .or_else(|| trimmed.strip_prefix("HTTP://"))
        .or_else(|| trimmed.strip_prefix("ftp://"))
        .or_else(|| trimmed.strip_prefix("FTP://"))
        .unwrap_or(trimmed);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(without_scheme);
    let host = authority
        .strip_prefix("www.")
        .or_else(|| authority.strip_prefix("WWW."))
        .unwrap_or(authority);
    (!host.is_empty()).then(|| host.to_string())
}

fn make_text_preview(text: &str, max_chars: usize) -> String {
    let collapsed = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut preview: String = collapsed.chars().take(max_chars).collect();
    if collapsed.chars().count() > max_chars {
        preview.push('…');
    }
    preview
}

fn fnv1a_bytes(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in data {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    // 保证非零，方便区分“未计算哈希”的旧条目。
    if h == 0 {
        1
    } else {
        h
    }
}

fn hash_frame(frame: &CapturedFrame) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &v in &frame.width().to_le_bytes() {
        h ^= u64::from(v);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    for &v in &frame.height().to_le_bytes() {
        h ^= u64::from(v);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    let total_px = frame.bgra.len() / 4;
    let step_px = (total_px / 16_384).max(1);
    let step_bytes = step_px * 4;
    let mut off = 0usize;
    while off + 4 <= frame.bgra.len() {
        for &b in &frame.bgra[off..off + 4] {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        off += step_bytes;
    }
    if h == 0 {
        1
    } else {
        h
    }
}

fn build_thumbnail_png(frame: &CapturedFrame, max_w: u32, max_h: u32) -> Option<Vec<u8>> {
    encode_bgra_thumbnail_png(frame.width(), frame.height(), &frame.bgra, max_w, max_h)
}

fn encode_bgra_thumbnail_png(
    src_w: u32,
    src_h: u32,
    bgra: &[u8],
    max_w: u32,
    max_h: u32,
) -> Option<Vec<u8>> {
    let sw = src_w as usize;
    let sh = src_h as usize;
    if sw == 0 || sh == 0 || bgra.len() < sw * sh * 4 {
        return None;
    }
    let scale = (max_w as f32 / sw as f32)
        .min(max_h as f32 / sh as f32)
        .min(1.0);
    let tw = ((sw as f32 * scale).round() as usize).max(1);
    let th = ((sh as f32 * scale).round() as usize).max(1);
    let mut dst = vec![0u8; tw * th * 4];
    for ty in 0..th {
        let sy = (ty * sh / th).min(sh - 1);
        for tx in 0..tw {
            let sx = (tx * sw / tw).min(sw - 1);
            let s_off = (sy * sw + sx) * 4;
            let d_off = (ty * tw + tx) * 4;
            dst[d_off..d_off + 4].copy_from_slice(&bgra[s_off..s_off + 4]);
        }
    }
    let thumb = CapturedFrame::new(PhysicalRect::new(0, 0, tw as u32, th as u32), dst).ok()?;
    thumb.encode_png().ok()
}

/// Howard Hinnant 公历日期换算算法（Unix epoch 天数 -> 年/月/日）。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}
