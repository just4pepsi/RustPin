//! 截图蒙层内原图文字识别与翻译覆盖状态机（零 Win32 依赖，类似 PixPin 原图贴字交互）。

use std::time::Instant;

use rustpin_core::{PhysicalPoint, PhysicalRect};
use rustpin_ocr::OcrResult;

/// 原图 OCR / 翻译叠加层模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrOverlayMode {
    Hidden,
    LoadingOcr,
    LoadingTranslate,
    Source,
    Translated,
}

/// 浮动迷你操作条按钮标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrChipAction {
    Source,
    Translate,
    Copy,
    Close,
}

/// 浮动迷你操作条几何布局（全局物理坐标）。
#[derive(Debug, Clone)]
pub struct OcrChipBarLayout {
    pub bar_rect: PhysicalRect,
    pub buttons: [(OcrChipAction, &'static str, PhysicalRect); 4],
}

/// 已映射到全局桌面坐标系的 OCR 行。
#[derive(Debug, Clone)]
pub struct OcrOverlayLine {
    pub global_bounds: PhysicalRect,
}

/// 已映射到全局桌面坐标系的可选中词/块。
#[derive(Debug, Clone)]
pub struct OcrOverlayWord {
    pub line_idx: usize,
    pub text: String,
    pub global_bounds: PhysicalRect,
}

/// 截图蒙层原图 OCR / 翻译覆盖完整状态。
#[derive(Debug, Clone)]
pub struct OcrOverlayState {
    pub mode: OcrOverlayMode,
    pub selection: PhysicalRect,
    /// 0.0..1.0 扫描动画相位，由墙钟时间驱动持续滚动。
    pub anim_phase: f32,
    scan_started: Option<Instant>,
    pub revision: u64,
    pub lines: Vec<OcrOverlayLine>,
    pub words: Vec<OcrOverlayWord>,
    pub source_full_text: String,
    pub full_translated: String,
    pub line_translations: Vec<String>,
    pub selected_words: Vec<bool>,
    pub selected_trans: Vec<bool>,
    pub hovered_word: Option<usize>,
    pub hovered_trans: Option<usize>,
    pub hovered_chip: Option<OcrChipAction>,
    pub drag_anchor: Option<PhysicalPoint>,
    pub drag_current: Option<PhysicalPoint>,
}

impl Default for OcrOverlayState {
    fn default() -> Self {
        Self {
            mode: OcrOverlayMode::Hidden,
            selection: PhysicalRect::default(),
            anim_phase: 0.0,
            scan_started: None,
            revision: 0,
            lines: Vec::new(),
            words: Vec::new(),
            source_full_text: String::new(),
            full_translated: String::new(),
            line_translations: Vec::new(),
            selected_words: Vec::new(),
            selected_trans: Vec::new(),
            hovered_word: None,
            hovered_trans: None,
            hovered_chip: None,
            drag_anchor: None,
            drag_current: None,
        }
    }
}

impl OcrOverlayState {
    pub fn is_active(&self) -> bool {
        self.mode != OcrOverlayMode::Hidden
    }

    pub fn is_loading(&self) -> bool {
        matches!(
            self.mode,
            OcrOverlayMode::LoadingOcr | OcrOverlayMode::LoadingTranslate
        )
    }

    pub fn is_ready(&self) -> bool {
        matches!(
            self.mode,
            OcrOverlayMode::Source | OcrOverlayMode::Translated
        )
    }

    pub fn reset(&mut self) {
        let rev = self.revision.wrapping_add(1);
        *self = Self {
            revision: rev,
            ..Self::default()
        };
    }

    pub fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn begin_ocr(&mut self, selection: PhysicalRect) {
        let rev = self.revision.wrapping_add(1);
        *self = Self {
            mode: OcrOverlayMode::LoadingOcr,
            selection,
            anim_phase: 0.0,
            scan_started: Some(Instant::now()),
            revision: rev,
            ..Self::default()
        };
    }

    pub fn apply_ocr_result(&mut self, res: OcrResult) -> bool {
        let full = res.full_text();
        if full.trim().is_empty() {
            self.reset();
            return false;
        }
        let ox = self.selection.x;
        let oy = self.selection.y;
        self.lines.clear();
        self.words.clear();
        for (line_idx, line) in res.lines.into_iter().enumerate() {
            let line_bounds = if line.bounds.width > 0 && line.bounds.height > 0 {
                PhysicalRect::new(
                    ox + line.bounds.x,
                    oy + line.bounds.y,
                    line.bounds.width,
                    line.bounds.height,
                )
            } else {
                PhysicalRect::default()
            };
            if !line.words.is_empty() {
                for w in &line.words {
                    if w.bounds.width > 0 && w.bounds.height > 0 {
                        self.words.push(OcrOverlayWord {
                            line_idx,
                            text: w.text.clone(),
                            global_bounds: PhysicalRect::new(
                                ox + w.bounds.x,
                                oy + w.bounds.y,
                                w.bounds.width,
                                w.bounds.height,
                            ),
                        });
                    }
                }
            } else if line_bounds.width > 0 && line_bounds.height > 0 {
                self.words.push(OcrOverlayWord {
                    line_idx,
                    text: line.text.clone(),
                    global_bounds: line_bounds,
                });
            }
            self.lines.push(OcrOverlayLine {
                global_bounds: line_bounds,
            });
        }
        self.source_full_text = full;
        self.full_translated.clear();
        self.line_translations.clear();
        self.selected_words = vec![false; self.words.len()];
        self.selected_trans.clear();
        self.hovered_word = None;
        self.hovered_trans = None;
        self.drag_anchor = None;
        self.drag_current = None;
        self.scan_started = None;
        self.mode = OcrOverlayMode::Source;
        self.bump_revision();
        true
    }

    pub fn begin_translate(&mut self) {
        self.mode = OcrOverlayMode::LoadingTranslate;
        self.anim_phase = 0.0;
        self.scan_started = Some(Instant::now());
        self.drag_anchor = None;
        self.drag_current = None;
        self.hovered_word = None;
        self.hovered_trans = None;
        self.bump_revision();
    }

    pub fn apply_translation(&mut self, full_translated: String, line_translations: Vec<String>) {
        self.full_translated = full_translated;
        self.line_translations = line_translations;
        self.scan_started = None;
        self.mode = OcrOverlayMode::Translated;
        let box_count = self.trans_boxes().len();
        self.selected_trans = vec![false; box_count];
        self.hovered_trans = None;
        self.drag_anchor = None;
        self.drag_current = None;
        self.bump_revision();
    }

    pub fn switch_to_source(&mut self) {
        if !self.source_full_text.is_empty() {
            self.scan_started = None;
            self.mode = OcrOverlayMode::Source;
            self.drag_anchor = None;
            self.drag_current = None;
            self.hovered_trans = None;
            self.bump_revision();
        }
    }

    pub fn switch_to_translated_if_cached(&mut self) -> bool {
        if !self.full_translated.trim().is_empty() {
            self.mode = OcrOverlayMode::Translated;
            let box_count = self.trans_boxes().len();
            if self.selected_trans.len() != box_count {
                self.selected_trans = vec![false; box_count];
            }
            self.drag_anchor = None;
            self.drag_current = None;
            self.hovered_word = None;
            self.bump_revision();
            true
        } else {
            false
        }
    }

    /// 按真实墙钟时间推进连续循环滚动扫描动画（不受帧率波动或卡顿影响）。
    pub fn sync_anim(&mut self) {
        if !self.is_loading() {
            return;
        }
        let started = *self.scan_started.get_or_insert_with(Instant::now);
        const CYCLE_SECS: f32 = 1.15;
        self.anim_phase = (started.elapsed().as_secs_f32() / CYCLE_SECS).fract();
        self.bump_revision();
    }

    /// 返回译文覆盖模式下每个卡片的全局矩形与文本；行数不齐时自动回退为联合包围框卡片。
    pub fn trans_boxes(&self) -> Vec<(PhysicalRect, String)> {
        if self.full_translated.trim().is_empty() {
            return Vec::new();
        }
        let has_line_boxes = self
            .lines
            .iter()
            .any(|l| l.global_bounds.width > 0 && l.global_bounds.height > 0);
        if has_line_boxes && self.line_translations.len() == self.lines.len() {
            self.lines
                .iter()
                .zip(&self.line_translations)
                .map(|(line, trans)| {
                    let b = line.global_bounds;
                    let rc = PhysicalRect::new(
                        b.x - 3,
                        b.y - 2,
                        (b.width + 6).max(40),
                        (b.height + 4).max(22),
                    );
                    (rc, trans.clone())
                })
                .collect()
        } else {
            let mut min_x = i32::MAX;
            let mut min_y = i32::MAX;
            let mut max_x = i32::MIN;
            let mut max_y = i32::MIN;
            for line in &self.lines {
                let b = line.global_bounds;
                if b.width > 0 && b.height > 0 {
                    min_x = min_x.min(b.x);
                    min_y = min_y.min(b.y);
                    max_x = max_x.max(b.right());
                    max_y = max_y.max(b.bottom());
                }
            }
            let rc = if min_x < max_x && min_y < max_y {
                PhysicalRect::new(
                    min_x - 4,
                    min_y - 4,
                    ((max_x - min_x + 8) as u32).max(80),
                    ((max_y - min_y + 8) as u32).max(28),
                )
            } else {
                self.selection
            };
            vec![(rc, self.full_translated.clone())]
        }
    }

    pub fn chip_bar_layout(&self, mb: PhysicalRect, scale: f32) -> Option<OcrChipBarLayout> {
        if !self.is_ready() || self.selection.is_empty() {
            return None;
        }
        let s = scale.clamp(1.0, 3.0);
        let pad_x = (6.0 * s).round() as i32;
        let pad_y = (4.0 * s).round() as i32;
        let gap = (4.0 * s).round() as i32;
        let btn_h = (26.0 * s).round() as i32;
        let w_src = (44.0 * s).round() as i32;
        let w_trans = (44.0 * s).round() as i32;
        let w_copy = (44.0 * s).round() as i32;
        let w_close = (28.0 * s).round() as i32;
        let total_w = pad_x * 2 + w_src + w_trans + w_copy + w_close + gap * 3;
        let total_h = pad_y * 2 + btn_h;
        let margin = (8.0 * s).round() as i32;

        let x = self
            .selection
            .x
            .clamp(mb.x + 8, (mb.right() - total_w - 8).max(mb.x + 8));
        let y = if self.selection.y - margin - total_h >= mb.y + 8 {
            self.selection.y - margin - total_h
        } else {
            (self.selection.y + margin).min((mb.bottom() - total_h - 8).max(mb.y + 8))
        };

        let by = y + pad_y;
        let mut cx = x + pad_x;
        let r_src = PhysicalRect::new(cx, by, w_src as u32, btn_h as u32);
        cx += w_src + gap;
        let r_trans = PhysicalRect::new(cx, by, w_trans as u32, btn_h as u32);
        cx += w_trans + gap;
        let r_copy = PhysicalRect::new(cx, by, w_copy as u32, btn_h as u32);
        cx += w_copy + gap;
        let r_close = PhysicalRect::new(cx, by, w_close as u32, btn_h as u32);

        Some(OcrChipBarLayout {
            bar_rect: PhysicalRect::new(x, y, total_w as u32, total_h as u32),
            buttons: [
                (OcrChipAction::Source, "原文", r_src),
                (OcrChipAction::Translate, "译文", r_trans),
                (OcrChipAction::Copy, "复制", r_copy),
                (OcrChipAction::Close, "×", r_close),
            ],
        })
    }

    pub fn hit_chip(
        &self,
        pt: PhysicalPoint,
        mb: PhysicalRect,
        scale: f32,
    ) -> Option<OcrChipAction> {
        let layout = self.chip_bar_layout(mb, scale)?;
        layout
            .buttons
            .iter()
            .find(|(_, _, rc)| rc.contains(pt))
            .map(|(act, _, _)| *act)
    }

    pub fn hit_word(&self, pt: PhysicalPoint) -> Option<usize> {
        self.words.iter().enumerate().find_map(|(i, w)| {
            let b = w.global_bounds;
            PhysicalRect::new(b.x - 2, b.y - 2, b.width + 4, b.height + 4)
                .contains(pt)
                .then_some(i)
        })
    }

    pub fn hit_trans(&self, pt: PhysicalPoint) -> Option<usize> {
        self.trans_boxes()
            .into_iter()
            .enumerate()
            .find_map(|(i, (rc, _))| rc.contains(pt).then_some(i))
    }

    pub fn update_hover(&mut self, pt: PhysicalPoint, mb: PhysicalRect, scale: f32) -> bool {
        if !self.is_ready() {
            return false;
        }
        let next_chip = self.hit_chip(pt, mb, scale);
        let (next_word, next_trans) = if next_chip.is_some() {
            (None, None)
        } else if self.mode == OcrOverlayMode::Translated {
            (None, self.hit_trans(pt))
        } else {
            (self.hit_word(pt), None)
        };
        if next_chip != self.hovered_chip
            || next_word != self.hovered_word
            || next_trans != self.hovered_trans
        {
            self.hovered_chip = next_chip;
            self.hovered_word = next_word;
            self.hovered_trans = next_trans;
            self.bump_revision();
            true
        } else {
            false
        }
    }

    pub fn begin_drag(&mut self, pt: PhysicalPoint) {
        if !self.is_ready() {
            return;
        }
        if self.mode == OcrOverlayMode::Translated {
            self.selected_trans.fill(false);
        } else {
            self.selected_words.fill(false);
        }
        self.drag_anchor = Some(pt);
        self.drag_current = Some(pt);
        self.update_drag(pt);
    }

    pub fn update_drag(&mut self, pt: PhysicalPoint) {
        let Some(anchor) = self.drag_anchor else {
            return;
        };
        self.drag_current = Some(pt);
        let drag_rc = PhysicalRect::from_points(anchor, pt);
        if self.mode == OcrOverlayMode::Translated {
            let boxes = self.trans_boxes();
            if self.selected_trans.len() != boxes.len() {
                self.selected_trans.resize(boxes.len(), false);
            }
            let s_idx = boxes.iter().position(|(rc, _)| rc.contains(anchor));
            let e_idx = boxes.iter().position(|(rc, _)| rc.contains(pt));
            let range = match (s_idx, e_idx) {
                (Some(i), Some(j)) => Some(i.min(j)..=i.max(j)),
                _ => None,
            };
            for (i, (rc, _)) in boxes.iter().enumerate() {
                let in_range = range.as_ref().is_some_and(|r| r.contains(&i));
                let in_box = rc.intersect(&drag_rc).is_some();
                self.selected_trans[i] = in_range || in_box;
            }
        } else {
            let s_idx = self.hit_word(anchor);
            let e_idx = self.hit_word(pt);
            let range = match (s_idx, e_idx) {
                (Some(i), Some(j)) => Some(i.min(j)..=i.max(j)),
                _ => None,
            };
            for (i, sel) in self.selected_words.iter_mut().enumerate() {
                let in_range = range.as_ref().is_some_and(|r| r.contains(&i));
                let in_box = self.words[i].global_bounds.intersect(&drag_rc).is_some();
                *sel = in_range || in_box;
            }
        }
        self.bump_revision();
    }

    pub fn end_drag(&mut self) -> bool {
        if self.drag_anchor.take().is_some() {
            self.drag_current = None;
            self.bump_revision();
            true
        } else {
            false
        }
    }

    pub fn double_click(&mut self, pt: PhysicalPoint) -> bool {
        if self.mode == OcrOverlayMode::Translated {
            if let Some(ti) = self.hit_trans(pt) {
                let count = self.trans_boxes().len();
                self.selected_trans = vec![false; count];
                if let Some(slot) = self.selected_trans.get_mut(ti) {
                    *slot = true;
                }
                self.bump_revision();
                return true;
            }
        } else if self.mode == OcrOverlayMode::Source {
            if let Some(wi) = self.hit_word(pt) {
                let line_idx = self.words[wi].line_idx;
                for (i, sel) in self.selected_words.iter_mut().enumerate() {
                    *sel = self.words[i].line_idx == line_idx;
                }
                self.bump_revision();
                return true;
            }
        }
        false
    }

    pub fn select_all(&mut self) -> bool {
        match self.mode {
            OcrOverlayMode::Source => {
                self.selected_words.fill(true);
                self.bump_revision();
                true
            }
            OcrOverlayMode::Translated => {
                let count = self.trans_boxes().len();
                self.selected_trans = vec![true; count];
                self.bump_revision();
                true
            }
            _ => false,
        }
    }

    pub fn has_selection(&self) -> bool {
        match self.mode {
            OcrOverlayMode::Translated => self.selected_trans.iter().any(|&s| s),
            OcrOverlayMode::Source => self.selected_words.iter().any(|&s| s),
            _ => false,
        }
    }

    pub fn selected_text(&self) -> String {
        if self.mode == OcrOverlayMode::Translated {
            let boxes = self.trans_boxes();
            if boxes.is_empty() || !self.selected_trans.iter().any(|&s| s) {
                return self.full_translated.clone();
            }
            let picked: Vec<&str> = boxes
                .iter()
                .enumerate()
                .filter(|(i, _)| self.selected_trans.get(*i).copied().unwrap_or(false))
                .map(|(_, (_, t))| t.as_str())
                .collect();
            return picked.join("\n");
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

    pub fn copy_toast_label(&self) -> &'static str {
        if self.mode == OcrOverlayMode::Translated {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustpin_ocr::{OcrLine, OcrWord};

    fn sample_ocr_result() -> OcrResult {
        OcrResult {
            lines: vec![
                OcrLine {
                    text: "Hello World".into(),
                    bounds: PhysicalRect::new(10, 10, 120, 24),
                    words: vec![
                        OcrWord {
                            text: "Hello".into(),
                            bounds: PhysicalRect::new(10, 10, 50, 24),
                        },
                        OcrWord {
                            text: "World".into(),
                            bounds: PhysicalRect::new(70, 10, 60, 24),
                        },
                    ],
                },
                OcrLine {
                    text: "第二行".into(),
                    bounds: PhysicalRect::new(10, 44, 90, 24),
                    words: vec![],
                },
            ],
        }
    }

    #[test]
    fn ocr_source_and_translated_selection_and_fallback() {
        let mut st = OcrOverlayState::default();
        let sel = PhysicalRect::new(100, 200, 300, 150);
        st.begin_ocr(sel);
        assert!(st.is_loading());
        assert!(st.apply_ocr_result(sample_ocr_result()));
        assert_eq!(st.mode, OcrOverlayMode::Source);
        assert_eq!(st.words.len(), 3);
        assert_eq!(st.words[0].global_bounds.x, 110);
        assert_eq!(st.selected_text(), "Hello World\n第二行");

        st.begin_drag(PhysicalPoint::new(120, 220));
        st.end_drag();
        assert_eq!(st.selected_text(), "Hello");
        assert_eq!(st.copy_toast_label(), "已复制选中文字");

        // 行数对齐时逐行映射
        st.apply_translation(
            "你好世界\n第2行".into(),
            vec!["你好世界".into(), "第2行".into()],
        );
        assert_eq!(st.trans_boxes().len(), 2);
        st.double_click(PhysicalPoint::new(120, 255));
        assert_eq!(st.selected_text(), "第2行");
        assert_eq!(st.copy_toast_label(), "已复制选中译文");

        // 行数不齐时回退到联合包围框，不出现空白
        st.apply_translation("完整译文段落".into(), vec!["完整译文段落".into()]);
        let boxes = st.trans_boxes();
        assert_eq!(boxes.len(), 1);
        assert_eq!(boxes[0].1, "完整译文段落");
    }

    #[test]
    fn sync_anim_advances_phase_and_revision_while_loading() {
        let mut st = OcrOverlayState::default();
        st.begin_ocr(PhysicalRect::new(0, 0, 200, 100));
        let rev0 = st.revision;
        std::thread::sleep(std::time::Duration::from_millis(20));
        st.sync_anim();
        assert!(st.revision > rev0);
        assert!((0.0..1.0).contains(&st.anim_phase));
        assert!(st.anim_phase > 0.0);
    }
}
