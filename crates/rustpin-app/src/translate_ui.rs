//! 截图文字识别与翻译窗口模块（已迁移至 Slint 跨平台声明式 UI）。
//!
//! 视图与事件循环由 `ui/translate_window.slint` 与 `settings_ui` 常驻 Slint 线程驱动；
//! 本模块保留纯跨平台的选区几何、词/译文覆盖框计算、剪贴板拼接逻辑与对外接口。

use std::sync::atomic::{AtomicU64, Ordering};

use rustpin_core::{CapturedFrame, PhysicalRect};
use rustpin_ocr::{translate_with_config, OcrConfig, OcrLine, OcrResult, TranslationConfig};
use rustpin_platform::PlatformError;

static NEXT_TRANSLATE_ID: AtomicU64 = AtomicU64::new(1);

/// 归一化矩形（相对原图宽高 `0.0..=1.0`），确保在任意缩放比例与窗口尺寸下精确贴合原图。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct NormRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl NormRect {
    pub(crate) fn from_points(ax: f32, ay: f32, bx: f32, by: f32) -> Self {
        let x0 = ax.min(bx).clamp(0.0, 1.0);
        let y0 = ay.min(by).clamp(0.0, 1.0);
        let x1 = ax.max(bx).clamp(0.0, 1.0);
        let y1 = ay.max(by).clamp(0.0, 1.0);
        Self {
            x: x0,
            y: y0,
            w: (x1 - x0).max(0.0),
            h: (y1 - y0).max(0.0),
        }
    }

    pub(crate) fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    pub(crate) fn intersects(&self, other: &Self) -> bool {
        self.x < other.x + other.w
            && self.x + self.w > other.x
            && self.y < other.y + other.h
            && self.y + self.h > other.y
    }
}

pub(crate) struct SelectableWord {
    pub line_idx: usize,
    pub text: String,
    pub norm_bounds: NormRect,
}

pub(crate) struct OverlayBox {
    pub norm_bounds: NormRect,
    pub text: String,
    pub multiline: bool,
}

pub(crate) struct TranslationOutput {
    pub full_translated: String,
    pub line_translations: Vec<String>,
}

/// 单个识别/翻译窗口的纯跨平台业务状态（零 Win32 / Slint 依赖）。
pub(crate) struct TranslateState {
    pub frame_w: u32,
    pub frame_h: u32,
    pub translate_config: TranslationConfig,
    pub provider: String,
    pub ocr_loading: bool,
    pub trans_loading: bool,
    pub trans_failed: bool,
    pub loading_frame: u8,
    pub ocr_error: Option<String>,
    pub lines: Vec<OcrLine>,
    pub words: Vec<SelectableWord>,
    pub selected_words: Vec<bool>,
    pub selected_trans_lines: Vec<bool>,
    pub drag_anchor: Option<(f32, f32)>,
    pub drag_current: Option<(f32, f32)>,
    pub show_compare_pane: bool,
    pub show_translation_pane: bool,
    pub show_translation_overlay: bool,
    pub source_full_text: String,
    pub full_translated: String,
    pub line_translations: Vec<String>,
    pub toast: Option<&'static str>,
}

impl TranslateState {
    pub(crate) fn new(frame_w: u32, frame_h: u32, translate_config: TranslationConfig) -> Self {
        Self {
            frame_w: frame_w.max(1),
            frame_h: frame_h.max(1),
            translate_config,
            provider: String::new(),
            ocr_loading: true,
            trans_loading: false,
            trans_failed: false,
            loading_frame: 0,
            ocr_error: None,
            lines: Vec::new(),
            words: Vec::new(),
            selected_words: Vec::new(),
            selected_trans_lines: Vec::new(),
            drag_anchor: None,
            drag_current: None,
            show_compare_pane: true,
            show_translation_pane: false,
            show_translation_overlay: false,
            source_full_text: String::new(),
            full_translated: String::new(),
            line_translations: Vec::new(),
            toast: None,
        }
    }

    pub(crate) fn norm_rect(&self, r: PhysicalRect) -> NormRect {
        let fw = self.frame_w.max(1) as f32;
        let fh = self.frame_h.max(1) as f32;
        let x = (r.x as f32 / fw).clamp(0.0, 1.0);
        let y = (r.y as f32 / fh).clamp(0.0, 1.0);
        let w = (r.width as f32 / fw).clamp(0.0, 1.0 - x);
        let h = (r.height as f32 / fh).clamp(0.0, 1.0 - y);
        NormRect { x, y, w, h }
    }

    pub(crate) fn apply_ocr_result(&mut self, provider: String, result: Result<OcrResult, String>) {
        self.ocr_loading = false;
        self.provider = provider;
        match result {
            Ok(res) => {
                self.words.clear();
                for (line_idx, line) in res.lines.iter().enumerate() {
                    if !line.words.is_empty() {
                        for w_item in &line.words {
                            self.words.push(SelectableWord {
                                line_idx,
                                text: w_item.text.clone(),
                                norm_bounds: self.norm_rect(w_item.bounds),
                            });
                        }
                    } else if line.bounds.width > 0 && line.bounds.height > 0 {
                        self.words.push(SelectableWord {
                            line_idx,
                            text: line.text.clone(),
                            norm_bounds: self.norm_rect(line.bounds),
                        });
                    }
                }
                self.selected_words = vec![false; self.words.len()];
                self.source_full_text = res.full_text();
                self.lines = res.lines;
                self.ocr_error = None;
            }
            Err(err) => {
                self.ocr_error = Some(err);
            }
        }
    }

    pub(crate) fn apply_translation_result(&mut self, result: Result<TranslationOutput, String>) {
        self.trans_loading = false;
        match result {
            Ok(out) => {
                self.trans_failed = false;
                self.full_translated = out.full_translated;
                self.line_translations = out.line_translations;
            }
            Err(err) => {
                self.trans_failed = true;
                self.full_translated = format!("翻译失败：{err}");
                self.line_translations.clear();
            }
        }
        let box_count = self.overlay_trans_boxes().len();
        self.selected_trans_lines = vec![false; box_count];
    }

    pub(crate) fn needs_translation(&self) -> bool {
        !self.trans_loading
            && self.full_translated.is_empty()
            && !self.source_full_text.trim().is_empty()
    }

    pub(crate) fn has_words(&self) -> bool {
        !self.words.is_empty() || !self.source_full_text.trim().is_empty()
    }

    pub(crate) fn trans_overlay_active(&self) -> bool {
        self.show_translation_overlay
            && !self.trans_failed
            && !self.full_translated.trim().is_empty()
    }

    pub(crate) fn overlay_trans_boxes(&self) -> Vec<OverlayBox> {
        if !self.trans_overlay_active() {
            return Vec::new();
        }
        let has_line_boxes = self
            .lines
            .iter()
            .any(|l| l.bounds.width > 0 && l.bounds.height > 0);
        if has_line_boxes && self.line_translations.len() == self.lines.len() {
            let pad_x = 3.0 / self.frame_w.max(1) as f32;
            let pad_y = 2.0 / self.frame_h.max(1) as f32;
            self.lines
                .iter()
                .zip(&self.line_translations)
                .map(|(line, trans)| {
                    let nr = self.norm_rect(line.bounds);
                    let x = (nr.x - pad_x).max(0.0);
                    let y = (nr.y - pad_y).max(0.0);
                    let w = (nr.w + pad_x * 2.0).min(1.0 - x);
                    let h = (nr.h + pad_y * 2.0).min(1.0 - y);
                    OverlayBox {
                        norm_bounds: NormRect { x, y, w, h },
                        text: trans.clone(),
                        multiline: false,
                    }
                })
                .collect()
        } else {
            let mut min_x = 1.0f32;
            let mut min_y = 1.0f32;
            let mut max_x = 0.0f32;
            let mut max_y = 0.0f32;
            for line in &self.lines {
                if line.bounds.width > 0 && line.bounds.height > 0 {
                    let nr = self.norm_rect(line.bounds);
                    min_x = min_x.min(nr.x);
                    min_y = min_y.min(nr.y);
                    max_x = max_x.max(nr.x + nr.w);
                    max_y = max_y.max(nr.y + nr.h);
                }
            }
            let norm_bounds = if min_x < max_x && min_y < max_y {
                NormRect::from_points(min_x - 0.01, min_y - 0.01, max_x + 0.01, max_y + 0.01)
            } else {
                NormRect {
                    x: 0.04,
                    y: 0.04,
                    w: 0.92,
                    h: 0.92,
                }
            };
            let multiline = self.full_translated.contains('\n');
            vec![OverlayBox {
                norm_bounds,
                text: self.full_translated.clone(),
                multiline,
            }]
        }
    }

    fn hit_word(&self, nx: f32, ny: f32) -> Option<usize> {
        let pad_x = 2.0 / self.frame_w.max(1) as f32;
        let pad_y = 2.0 / self.frame_h.max(1) as f32;
        self.words.iter().enumerate().find_map(|(i, w)| {
            let padded = NormRect {
                x: (w.norm_bounds.x - pad_x).max(0.0),
                y: (w.norm_bounds.y - pad_y).max(0.0),
                w: (w.norm_bounds.w + pad_x * 2.0).min(1.0),
                h: (w.norm_bounds.h + pad_y * 2.0).min(1.0),
            };
            padded.contains(nx, ny).then_some(i)
        })
    }

    fn hit_trans_line(&self, nx: f32, ny: f32) -> Option<usize> {
        self.overlay_trans_boxes()
            .iter()
            .enumerate()
            .find_map(|(i, b)| b.norm_bounds.contains(nx, ny).then_some(i))
    }

    pub(crate) fn has_selection(&self) -> bool {
        if self.trans_overlay_active() {
            self.selected_trans_lines.iter().any(|&s| s)
        } else {
            self.selected_words.iter().any(|&s| s)
        }
    }

    pub(crate) fn selected_text(&self) -> String {
        if self.trans_overlay_active() {
            let boxes = self.overlay_trans_boxes();
            if boxes.is_empty() || !self.selected_trans_lines.iter().any(|&s| s) {
                return self.full_translated.clone();
            }
            return boxes
                .iter()
                .enumerate()
                .filter(|(i, _)| self.selected_trans_lines.get(*i).copied().unwrap_or(false))
                .map(|(_, b)| b.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
        }
        if self.words.is_empty() {
            return self.source_full_text.clone();
        }
        let any_sel = self.selected_words.iter().any(|&s| s);
        let mut out = String::new();
        let mut last_line: Option<usize> = None;
        let mut last_ascii = false;
        for (i, w) in self.words.iter().enumerate() {
            if any_sel && !self.selected_words.get(i).copied().unwrap_or(false) {
                continue;
            }
            if let Some(prev) = last_line {
                if prev != w.line_idx {
                    out.push('\n');
                } else {
                    let cur_ascii = w.text.chars().next().is_some_and(|c| c.is_ascii());
                    if last_ascii && cur_ascii {
                        out.push(' ');
                    }
                }
            }
            out.push_str(&w.text);
            last_line = Some(w.line_idx);
            last_ascii = w.text.chars().last().is_some_and(|c| c.is_ascii());
        }
        out
    }

    pub(crate) fn copy_toast_label(&self) -> &'static str {
        if self.trans_overlay_active() {
            if self.has_selection() {
                "已复制选中译文"
            } else {
                "已复制全部译文"
            }
        } else if self.has_selection() {
            "已复制选中文字"
        } else {
            "已复制全部原文"
        }
    }

    pub(crate) fn copy_button_label(&self) -> &'static str {
        if self.has_selection() {
            "复制选中"
        } else if self.trans_overlay_active() {
            "复制译文"
        } else {
            "复制全文"
        }
    }

    pub(crate) fn begin_drag(&mut self, nx: f32, ny: f32) {
        self.toast = None;
        if self.trans_overlay_active() {
            self.selected_trans_lines.fill(false);
        } else {
            self.selected_words.fill(false);
        }
        self.drag_anchor = Some((nx, ny));
        self.drag_current = Some((nx, ny));
        self.update_drag_selection();
    }

    pub(crate) fn move_drag(&mut self, nx: f32, ny: f32) {
        if self.drag_anchor.is_some() {
            self.drag_current = Some((nx, ny));
            self.update_drag_selection();
        }
    }

    pub(crate) fn end_drag(&mut self) {
        self.drag_anchor = None;
        self.drag_current = None;
    }

    pub(crate) fn drag_rect(&self) -> Option<NormRect> {
        let (a, b) = (self.drag_anchor?, self.drag_current?);
        let rc = NormRect::from_points(a.0, a.1, b.0, b.1);
        (rc.w > 0.005 || rc.h > 0.005).then_some(rc)
    }

    fn update_drag_selection(&mut self) {
        let (Some(a), Some(b)) = (self.drag_anchor, self.drag_current) else {
            return;
        };
        let drag_rc = NormRect::from_points(a.0, a.1, b.0, b.1);
        if self.trans_overlay_active() {
            let boxes = self.overlay_trans_boxes();
            let start_idx = boxes
                .iter()
                .position(|bx| bx.norm_bounds.contains(a.0, a.1));
            let end_idx = boxes
                .iter()
                .position(|bx| bx.norm_bounds.contains(b.0, b.1));
            let range = match (start_idx, end_idx) {
                (Some(i), Some(j)) => Some(i.min(j)..=i.max(j)),
                _ => None,
            };
            if self.selected_trans_lines.len() != boxes.len() {
                self.selected_trans_lines.resize(boxes.len(), false);
            }
            for (i, bx) in boxes.iter().enumerate() {
                let in_range = range.as_ref().is_some_and(|r| r.contains(&i));
                let in_box = bx.norm_bounds.intersects(&drag_rc);
                self.selected_trans_lines[i] = in_range || in_box;
            }
            return;
        }
        let start_idx = self.hit_word(a.0, a.1);
        let end_idx = self.hit_word(b.0, b.1);
        let range = match (start_idx, end_idx) {
            (Some(i), Some(j)) => Some(i.min(j)..=i.max(j)),
            _ => None,
        };
        for (i, sel) in self.selected_words.iter_mut().enumerate() {
            let in_range = range.as_ref().is_some_and(|r| r.contains(&i));
            let in_box = self.words[i].norm_bounds.intersects(&drag_rc);
            *sel = in_range || in_box;
        }
    }

    pub(crate) fn select_line_at(&mut self, nx: f32, ny: f32) {
        if self.trans_overlay_active() {
            if let Some(ti) = self.hit_trans_line(nx, ny) {
                let count = self.overlay_trans_boxes().len();
                self.selected_trans_lines = vec![false; count];
                if let Some(slot) = self.selected_trans_lines.get_mut(ti) {
                    *slot = true;
                }
                self.toast = None;
            }
        } else if let Some(wi) = self.hit_word(nx, ny) {
            let line_idx = self.words[wi].line_idx;
            for (i, sel) in self.selected_words.iter_mut().enumerate() {
                *sel = self.words[i].line_idx == line_idx;
            }
            self.toast = None;
        }
    }

    pub(crate) fn select_all(&mut self) {
        if self.trans_overlay_active() {
            let count = self.overlay_trans_boxes().len();
            self.selected_trans_lines = vec![true; count];
        } else {
            self.selected_words.fill(true);
        }
    }

    pub(crate) fn source_display_text(&self) -> String {
        if self.ocr_loading {
            "正在识别图中文字...".to_string()
        } else if let Some(err) = &self.ocr_error {
            format!(
                "识别失败：{err}\n\n排查建议：\n1. 打开托盘「设置中心 → 文字识别」\n2. 勾选「自动回退至 Windows 原生 OCR」或切换为其他 OCR 引擎"
            )
        } else if self.source_full_text.trim().is_empty() {
            "未在选区内识别到文字。".to_string()
        } else {
            self.source_full_text.clone()
        }
    }

    pub(crate) fn translated_display_text(&self) -> String {
        if self.trans_loading {
            "正在翻译...".to_string()
        } else if !self.full_translated.is_empty() {
            self.full_translated.clone()
        } else if self.ocr_error.is_some() {
            String::new()
        } else if !self.ocr_loading && self.source_full_text.trim().is_empty() {
            "请尝试放大选区或选择更清晰的文字区域。".to_string()
        } else {
            "等待翻译...".to_string()
        }
    }

    pub(crate) fn status_info(&self) -> (String, bool) {
        if self.ocr_loading {
            (
                format!(
                    "正在识别图中文字{}",
                    "·".repeat((self.loading_frame % 4 + 1) as usize)
                ),
                false,
            )
        } else if self.trans_loading {
            (
                format!(
                    "正在翻译{}",
                    "·".repeat((self.loading_frame % 4 + 1) as usize)
                ),
                false,
            )
        } else if let Some(err) = &self.ocr_error {
            (format!("识别失败：{err}"), true)
        } else if self.lines.is_empty() {
            ("未在截图中识别到文字".to_string(), false)
        } else if self.trans_overlay_active() {
            ("译文已覆盖 · 点击或拖拽译文块即可复制".to_string(), false)
        } else {
            (
                format!("已识别 {} 行 · 拖拽划选原图文字即可复制", self.lines.len()),
                false,
            )
        }
    }
}

/// 当主题模式或系统深浅色切换时，同步刷新所有已打开的文字识别/翻译窗口。
pub fn refresh_theme_if_open() {
    crate::settings_ui::refresh_translate_theme_if_open();
}

/// 返回当前处于打开状态的文字识别/翻译窗口数量。
pub fn active_count() -> usize {
    crate::settings_ui::translate_active_count()
}

/// 打开「左：原图划选复制 / 右：原文与译文对照栏」Slint 交互窗口。
pub fn spawn_translate_window(
    frame: CapturedFrame,
    ocr_config: OcrConfig,
    translate_config: TranslationConfig,
) -> Result<(), PlatformError> {
    let id = NEXT_TRANSLATE_ID.fetch_add(1, Ordering::Relaxed);
    crate::settings_ui::open_translate_window(crate::settings_ui::TranslateOpenRequest {
        id,
        frame,
        ocr_config,
        translate_config,
    })
}

/// 共用翻译执行器：供截图原图贴字覆盖层与翻译窗口复用。
/// 使用独立于 OCR 引擎的 [`TranslationConfig`]，失败时返回明确错误文本避免误缓存。
pub(crate) fn run_translation(
    translate_config: &TranslationConfig,
    full_text: &str,
) -> Result<TranslationOutput, String> {
    let full_translated =
        translate_with_config(translate_config, full_text).map_err(|e| e.to_string())?;
    let line_translations: Vec<String> = full_translated.lines().map(ToOwned::to_owned).collect();
    Ok(TranslationOutput {
        full_translated,
        line_translations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustpin_ocr::OcrWord;

    fn sample_ocr_result() -> OcrResult {
        OcrResult {
            lines: vec![
                OcrLine {
                    text: "Hello World".into(),
                    bounds: PhysicalRect::new(10, 20, 120, 20),
                    words: vec![
                        OcrWord {
                            text: "Hello".into(),
                            bounds: PhysicalRect::new(10, 20, 50, 20),
                        },
                        OcrWord {
                            text: "World".into(),
                            bounds: PhysicalRect::new(70, 20, 60, 20),
                        },
                    ],
                },
                OcrLine {
                    text: "你好世界".into(),
                    bounds: PhysicalRect::new(10, 60, 100, 24),
                    words: vec![],
                },
            ],
        }
    }

    #[test]
    fn drag_and_double_click_selection_join_text_cleanly() {
        let mut st = TranslateState::new(200, 100, TranslationConfig::default());
        st.apply_ocr_result("mock".into(), Ok(sample_ocr_result()));
        assert_eq!(st.words.len(), 3);
        assert_eq!(st.selected_text(), "Hello World\n你好世界");

        // 拖拽选中第一行两个词（自动补空格）
        st.begin_drag(0.06, 0.25);
        st.move_drag(0.60, 0.30);
        st.end_drag();
        assert_eq!(st.selected_text(), "Hello World");
        assert_eq!(st.copy_button_label(), "复制选中");

        // 双击第二行选中整行
        st.select_line_at(0.20, 0.70);
        assert_eq!(st.selected_text(), "你好世界");

        // 全选
        st.select_all();
        assert_eq!(st.selected_text(), "Hello World\n你好世界");
    }

    #[test]
    fn overlay_boxes_and_failed_translation_flags_work() {
        let mut st = TranslateState::new(200, 100, TranslationConfig::default());
        st.apply_ocr_result("mock".into(), Ok(sample_ocr_result()));
        st.show_translation_overlay = true;

        // 失败时不启用覆盖层，且允许重试
        st.apply_translation_result(Err("network timeout".into()));
        assert!(st.trans_failed);
        assert!(!st.trans_overlay_active());
        assert!(st.overlay_trans_boxes().is_empty());

        // 成功后生成逐行归一化覆盖框
        st.apply_translation_result(Ok(TranslationOutput {
            full_translated: "你好 世界\nHello World".into(),
            line_translations: vec!["你好 世界".into(), "Hello World".into()],
        }));
        assert!(!st.trans_failed);
        assert!(st.trans_overlay_active());
        let boxes = st.overlay_trans_boxes();
        assert_eq!(boxes.len(), 2);
        assert_eq!(st.selected_text(), "你好 世界\nHello World");
        st.select_line_at(0.20, 0.70);
        assert_eq!(st.selected_text(), "Hello World");
        assert_eq!(st.copy_toast_label(), "已复制选中译文");
    }
}
