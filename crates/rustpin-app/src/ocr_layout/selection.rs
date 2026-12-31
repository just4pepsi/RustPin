//! 流式逐字划选引擎：
//!
//! - 按视觉阅读顺序整理 OCR 行，并将每行拆分为逐字符水平区间（有词框时基于词框精准切分，无词框时按字宽权重切分）；
//! - 拖拽时从锚点字符到焦点字符连续划选，输出每行一条平滑高亮矩形与竖直光标位置，彻底取代生硬的拉框选择；
//! - 同时服务于全局物理坐标的截图内联 OCR 浮层与归一化 `0..1` 坐标的独立 `TranslateWindow`。

use rustpin_core::{PhysicalPoint, PhysicalRect};
use rustpin_ocr::{OcrLine, OcrResult};

/// 文本流中的字符边界位置（`col` 取值 `0..=line.chars.len()`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TextPos {
    pub line: usize,
    pub col: usize,
}

/// 单字符在所属行内的水平物理区间。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TextCharSpan {
    pub ch: char,
    pub x0: i32,
    pub x1: i32,
}

/// 已映射到目标坐标系（全局屏幕或图片局部）的单行字符布局。
#[derive(Debug, Clone)]
pub(crate) struct TextLineLayout {
    pub bounds: PhysicalRect,
    pub chars: Vec<TextCharSpan>,
    /// 该行是否因软换行衔接至下一行（复制时不插入额外 `\n`）。
    pub soft_wrapped: bool,
}

/// 面向全屏截图浮层与翻译窗口复用的流式选字状态机。
#[derive(Debug, Clone, Default)]
pub(crate) struct OcrTextFlow {
    pub lines: Vec<TextLineLayout>,
    pub full_text: String,
    pub anchor: Option<TextPos>,
    pub focus: Option<TextPos>,
    pub dragging: bool,
    pub hovered_line: Option<usize>,
}

impl OcrTextFlow {
    /// 从 [`OcrResult`] 构建按阅读顺序排列的字符流布局；`origin` 为选区左上角偏移（翻译窗口传 `(0, 0)`）。
    pub(crate) fn from_ocr_result(res: &OcrResult, origin: PhysicalPoint) -> Self {
        let mut raw_lines: Vec<OcrLine> = res
            .lines
            .iter()
            .filter(|l| !l.text.trim().is_empty())
            .cloned()
            .collect();
        sort_lines_reading_order(&mut raw_lines);

        let mut lines = Vec::with_capacity(raw_lines.len());
        let mut full_parts = Vec::with_capacity(raw_lines.len());
        for line in raw_lines {
            let trimmed = line.text.trim().to_string();
            full_parts.push(trimmed.clone());
            let bounds = compute_line_global_bounds(&line, origin);
            let chars = build_line_chars(&line, bounds, origin);
            lines.push(TextLineLayout {
                bounds,
                chars,
                soft_wrapped: false,
            });
        }

        Self {
            lines,
            full_text: full_parts.join("\n"),
            anchor: None,
            focus: None,
            dragging: false,
            hovered_line: None,
        }
    }

    /// 从原位无边框译文布局构建流式逐字划选状态机（坐标空间为未滚动内容坐标，按原图位置逐块对齐）。
    pub(crate) fn from_trans_canvas(canvas: &super::TransCanvasLayout) -> Self {
        let mut lines = Vec::new();
        for blk in &canvas.blocks {
            let base_x = blk.rect.x;
            let base_y = blk.text_origin_y();
            let wrapped = crate::text_engine::layout_multiline_lines(
                &blk.text,
                blk.rect.width.max(16) as f32,
                blk.font_px,
                false,
            );
            let last_idx = wrapped.len().saturating_sub(1);
            for (idx, wl) in wrapped.into_iter().enumerate() {
                let lx0 = base_x + wl.x;
                let ly0 = base_y + wl.y;
                let lw = wl.width.max(2) as u32;
                let lh = wl.height.max(12) as u32;
                let bounds = PhysicalRect::new(lx0, ly0, lw, lh);
                let mut chars = Vec::new();
                push_subdivided_chars(&mut chars, &wl.text, lx0, lx0 + lw as i32);
                lines.push(TextLineLayout {
                    bounds,
                    chars,
                    soft_wrapped: idx < last_idx && wl.soft_wrapped,
                });
            }
        }
        Self {
            lines,
            full_text: canvas.full_text.clone(),
            anchor: None,
            focus: None,
            dragging: false,
            hovered_line: None,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.full_text.trim().is_empty()
    }

    pub(crate) fn has_positioned_lines(&self) -> bool {
        self.lines
            .iter()
            .any(|l| !l.chars.is_empty() && l.bounds.width > 0 && l.bounds.height > 0)
    }

    /// 返回规范化后的有序选区 `(start, end)`；无有效非空选区时返回 `None`。
    pub(crate) fn selection_range(&self) -> Option<(TextPos, TextPos)> {
        let (a, b) = (self.anchor?, self.focus?);
        if a == b {
            None
        } else if a < b {
            Some((a, b))
        } else {
            Some((b, a))
        }
    }

    pub(crate) fn has_selection(&self) -> bool {
        self.selection_range().is_some()
    }

    pub(crate) fn clear_selection(&mut self) {
        self.anchor = None;
        self.focus = None;
        self.dragging = false;
    }

    /// 将屏幕/图片上的指针坐标映射为最近的字符边界位置（类似浏览器 / 微信 OCR 的流式光标定位）。
    pub(crate) fn hit_test_caret(&self, pt: PhysicalPoint) -> Option<TextPos> {
        let positioned: Vec<(usize, &TextLineLayout)> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| !l.chars.is_empty() && l.bounds.width > 0 && l.bounds.height > 0)
            .collect();
        if positioned.is_empty() {
            return None;
        }

        // 优先匹配垂直落在该行扩展高度带内的行（同行多列时选水平距离最近者）。
        let mut best_line_idx: Option<usize> = None;
        let mut best_in_band_dx = i32::MAX;
        for &(idx, line) in &positioned {
            let b = line.bounds;
            let pad_y = ((b.height as f32) * 0.28).round().clamp(4.0, 14.0) as i32;
            if pt.y >= b.y - pad_y && pt.y <= b.bottom() + pad_y {
                let dx = if pt.x < b.x {
                    b.x - pt.x
                } else if pt.x > b.right() {
                    pt.x - b.right()
                } else {
                    0
                };
                if dx < best_in_band_dx {
                    best_in_band_dx = dx;
                    best_line_idx = Some(idx);
                }
            }
        }

        // 若指针落在行间空白或上下边缘外，选垂直距离最近的行（并按首尾自然吸附）。
        let line_idx = if let Some(idx) = best_line_idx {
            idx
        } else {
            let mut best_idx = positioned[0].0;
            let mut best_score = i64::MAX;
            for &(idx, line) in &positioned {
                let b = line.bounds;
                let dy = if pt.y < b.y {
                    (b.y - pt.y) as i64
                } else if pt.y > b.bottom() {
                    (pt.y - b.bottom()) as i64
                } else {
                    0
                };
                let dx = if pt.x < b.x {
                    (b.x - pt.x) as i64
                } else if pt.x > b.right() {
                    (pt.x - b.right()) as i64
                } else {
                    0
                };
                let score = dy * 4 + dx;
                if score < best_score {
                    best_score = score;
                    best_idx = idx;
                }
            }
            best_idx
        };

        let line = &self.lines[line_idx];
        let col = caret_col_in_line(line, pt.x);
        Some(TextPos {
            line: line_idx,
            col,
        })
    }

    /// 命中指针正下方的文字行（用于柔和悬停高亮与双击整行选中）。
    pub(crate) fn hit_line(&self, pt: PhysicalPoint) -> Option<usize> {
        self.lines.iter().enumerate().find_map(|(i, l)| {
            if l.chars.is_empty() || l.bounds.width == 0 || l.bounds.height == 0 {
                return None;
            }
            let pad = 4;
            let expanded = PhysicalRect::new(
                l.bounds.x - pad,
                l.bounds.y - pad,
                l.bounds.width + (pad * 2) as u32,
                l.bounds.height + (pad * 2) as u32,
            );
            expanded.contains(pt).then_some(i)
        })
    }

    pub(crate) fn update_hover(&mut self, pt: PhysicalPoint) -> bool {
        let next = self.hit_line(pt);
        if next != self.hovered_line {
            self.hovered_line = next;
            true
        } else {
            false
        }
    }

    pub(crate) fn begin_drag(&mut self, pt: PhysicalPoint) -> bool {
        if let Some(pos) = self.hit_test_caret(pt) {
            self.anchor = Some(pos);
            self.focus = Some(pos);
            self.dragging = true;
            true
        } else {
            let had = self.has_selection();
            self.clear_selection();
            had
        }
    }

    pub(crate) fn update_drag(&mut self, pt: PhysicalPoint) -> bool {
        if !self.dragging {
            return false;
        }
        let Some(pos) = self.hit_test_caret(pt) else {
            return false;
        };
        if self.focus != Some(pos) {
            self.focus = Some(pos);
            true
        } else {
            false
        }
    }

    pub(crate) fn end_drag(&mut self) -> bool {
        if !self.dragging {
            return false;
        }
        self.dragging = false;
        // 若仅单击未拖动（起止字符重合），清除光标选区，保持画布清爽。
        if self.anchor == self.focus {
            self.anchor = None;
            self.focus = None;
        }
        true
    }

    /// 双击命中行时选中整行文字。
    pub(crate) fn double_click(&mut self, pt: PhysicalPoint) -> bool {
        let Some(line_idx) = self.hit_line(pt) else {
            return false;
        };
        let len = self.lines[line_idx].chars.len();
        if len == 0 {
            return false;
        }
        self.anchor = Some(TextPos {
            line: line_idx,
            col: 0,
        });
        self.focus = Some(TextPos {
            line: line_idx,
            col: len,
        });
        self.dragging = false;
        true
    }

    /// 全选所有已定位行。
    pub(crate) fn select_all(&mut self) -> bool {
        let first = self.lines.iter().position(|l| !l.chars.is_empty());
        let last = self.lines.iter().rposition(|l| !l.chars.is_empty());
        match (first, last) {
            (Some(f), Some(l)) => {
                self.anchor = Some(TextPos { line: f, col: 0 });
                self.focus = Some(TextPos {
                    line: l,
                    col: self.lines[l].chars.len(),
                });
                self.dragging = false;
                true
            }
            _ => false,
        }
    }

    /// 返回当前选区在每一行上的平滑连续高亮矩形列表（每行最多 1 个合并矩形，避免碎框感）。
    pub(crate) fn selection_rects(&self) -> Vec<PhysicalRect> {
        let Some((start, end)) = self.selection_range() else {
            return Vec::new();
        };
        let mut rects = Vec::with_capacity(end.line - start.line + 1);
        for line_idx in start.line..=end.line {
            let Some(line) = self.lines.get(line_idx) else {
                continue;
            };
            if line.chars.is_empty() || line.bounds.height == 0 {
                continue;
            }
            let c0 = if line_idx == start.line {
                start.col.min(line.chars.len())
            } else {
                0
            };
            let c1 = if line_idx == end.line {
                end.col.min(line.chars.len())
            } else {
                line.chars.len()
            };
            if c1 <= c0 {
                continue;
            }
            let x0 = line.chars[c0].x0;
            let x1 = line.chars[c1 - 1].x1.max(x0 + 2);
            rects.push(PhysicalRect::new(
                x0,
                line.bounds.y,
                (x1 - x0) as u32,
                line.bounds.height,
            ));
        }
        rects
    }

    /// 返回当前焦点字符边缘处的竖直光标矩形。
    pub(crate) fn caret_rect(&self) -> Option<PhysicalRect> {
        let focus = self.focus?;
        if !self.dragging && !self.has_selection() {
            return None;
        }
        let line = self.lines.get(focus.line)?;
        if line.chars.is_empty() || line.bounds.height == 0 {
            return None;
        }
        let x = if focus.col == 0 {
            line.chars[0].x0
        } else if focus.col >= line.chars.len() {
            line.chars[line.chars.len() - 1].x1
        } else {
            line.chars[focus.col].x0
        };
        Some(PhysicalRect::new(x, line.bounds.y, 2, line.bounds.height))
    }

    /// 提取当前精确选中的子串；未选中任何字符时返回全文。
    pub(crate) fn selected_text(&self) -> String {
        let Some((start, end)) = self.selection_range() else {
            return self.full_text.clone();
        };
        let mut out = String::new();
        let mut prev_soft_wrapped = false;
        let mut any_emitted = false;
        for line_idx in start.line..=end.line {
            let Some(line) = self.lines.get(line_idx) else {
                continue;
            };
            if line.chars.is_empty() {
                continue;
            }
            let c0 = if line_idx == start.line {
                start.col.min(line.chars.len())
            } else {
                0
            };
            let c1 = if line_idx == end.line {
                end.col.min(line.chars.len())
            } else {
                line.chars.len()
            };
            if c1 > c0 {
                if any_emitted && !prev_soft_wrapped {
                    out.push('\n');
                }
                for c in &line.chars[c0..c1] {
                    out.push(c.ch);
                }
                any_emitted = true;
                prev_soft_wrapped = line.soft_wrapped && c1 == line.chars.len();
            }
        }
        if !any_emitted {
            self.full_text.clone()
        } else {
            out
        }
    }
}

/// 按视觉阅读顺序对 OCR 行排序：纵向显著重叠的行视为同一视觉行并按 `x` 从左到右排，否则按 `y` 从上到下排。
fn sort_lines_reading_order(lines: &mut [OcrLine]) {
    if lines.len() <= 1 {
        return;
    }
    let has_any_bounds = lines
        .iter()
        .any(|l| l.bounds.width > 0 && l.bounds.height > 0);
    if !has_any_bounds {
        return;
    }
    lines.sort_by(|a, b| {
        let ba = a.bounds;
        let bb = b.bounds;
        let overlap_y = (ba.bottom().min(bb.bottom()) - ba.y.max(bb.y)).max(0);
        let min_h = ba.height.min(bb.height).max(1) as i32;
        if overlap_y * 100 >= min_h * 45 {
            ba.x.cmp(&bb.x).then_with(|| ba.y.cmp(&bb.y))
        } else {
            ba.y.cmp(&bb.y).then_with(|| ba.x.cmp(&bb.x))
        }
    });
}

fn compute_line_global_bounds(line: &OcrLine, origin: PhysicalPoint) -> PhysicalRect {
    if line.bounds.width > 0 && line.bounds.height > 0 {
        return PhysicalRect::new(
            origin.x + line.bounds.x,
            origin.y + line.bounds.y,
            line.bounds.width,
            line.bounds.height,
        );
    }
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_r = i32::MIN;
    let mut max_b = i32::MIN;
    for w in &line.words {
        if w.bounds.width > 0 && w.bounds.height > 0 {
            min_x = min_x.min(w.bounds.x);
            min_y = min_y.min(w.bounds.y);
            max_r = max_r.max(w.bounds.right());
            max_b = max_b.max(w.bounds.bottom());
        }
    }
    if min_x < max_r && min_y < max_b {
        PhysicalRect::new(
            origin.x + min_x,
            origin.y + min_y,
            (max_r - min_x).max(1) as u32,
            (max_b - min_y).max(1) as u32,
        )
    } else {
        PhysicalRect::default()
    }
}

fn build_line_chars(
    line: &OcrLine,
    line_bounds: PhysicalRect,
    origin: PhysicalPoint,
) -> Vec<TextCharSpan> {
    if line_bounds.width == 0 || line_bounds.height == 0 {
        return Vec::new();
    }
    let trimmed = line.text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let mut valid_words: Vec<&rustpin_ocr::OcrWord> = line
        .words
        .iter()
        .filter(|w| !w.text.is_empty() && w.bounds.width > 0 && w.bounds.height > 0)
        .collect();

    if !valid_words.is_empty() {
        valid_words.sort_by_key(|w| w.bounds.x);
        if let Some(aligned) = align_line_text_with_words(trimmed, &valid_words, origin) {
            return aligned;
        }
    }

    let mut out = Vec::new();
    push_subdivided_chars(&mut out, trimmed, line_bounds.x, line_bounds.right());
    out
}

/// 以权威行文本 `trimmed` 为准，将其字符与有序词/字框逐一对齐。
///
/// 避免直接拼接词框时对逐字符输出（如本地 MMMojo OCR 的单数字/单字母框）误插空格，
/// 同时精确保留 `trimmed` 中真实存在的空格位置及其对应水平区间。
fn align_line_text_with_words(
    trimmed: &str,
    valid_words: &[&rustpin_ocr::OcrWord],
    origin: PhysicalPoint,
) -> Option<Vec<TextCharSpan>> {
    let mut word_chars: Vec<TextCharSpan> = Vec::new();
    let mut tmp = Vec::new();
    for w in valid_words {
        tmp.clear();
        let wx0 = origin.x + w.bounds.x;
        let wx1 = (origin.x + w.bounds.right()).max(wx0 + 1);
        push_subdivided_chars(&mut tmp, &w.text, wx0, wx1);
        for span in tmp.drain(..) {
            if !span.ch.is_whitespace() {
                word_chars.push(span);
            }
        }
    }

    let expected_count = trimmed.chars().filter(|c| !c.is_whitespace()).count();
    if expected_count == 0 || word_chars.len() != expected_count {
        return None;
    }

    let mut out: Vec<TextCharSpan> = Vec::with_capacity(trimmed.chars().count());
    let mut wi = 0usize;
    let mut pending_spaces = 0usize;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            pending_spaces += 1;
            continue;
        }
        let span = word_chars[wi];
        if span.ch != ch {
            return None;
        }
        wi += 1;
        if pending_spaces > 0 {
            if let Some(prev_x1) = out.last().map(|p| p.x1) {
                push_space_spans(&mut out, pending_spaces, prev_x1, span.x0);
            }
            pending_spaces = 0;
        }
        out.push(span);
    }

    (!out.is_empty()).then_some(out)
}

fn push_space_spans(out: &mut Vec<TextCharSpan>, count: usize, x0: i32, x1: i32) {
    let sx0 = x0.min(x1);
    let sx1 = x0.max(x1).max(sx0 + 1);
    if count == 1 {
        out.push(TextCharSpan {
            ch: ' ',
            x0: sx0,
            x1: sx1,
        });
        return;
    }
    let span_w = (sx1 - sx0) as f32;
    for i in 0..count {
        let cx0 = sx0 + (span_w * (i as f32 / count as f32)).round() as i32;
        let cx1 = if i + 1 == count {
            sx1
        } else {
            sx0 + (span_w * ((i + 1) as f32 / count as f32)).round() as i32
        };
        out.push(TextCharSpan {
            ch: ' ',
            x0: cx0,
            x1: cx1.max(cx0 + 1),
        });
    }
}

/// 将一段文本按视觉字宽权重切分为连续字符水平区间，保证无间隙且严格覆盖 `[x0, x1]`。
fn push_subdivided_chars(out: &mut Vec<TextCharSpan>, text: &str, x0: i32, x1: i32) {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return;
    }
    let span_w = (x1 - x0).max(1) as f32;
    if chars.len() == 1 {
        out.push(TextCharSpan {
            ch: chars[0],
            x0,
            x1: x1.max(x0 + 1),
        });
        return;
    }
    let total_w: f32 = chars
        .iter()
        .map(|&c| char_width_weight(c))
        .sum::<f32>()
        .max(0.1);
    let mut acc = 0.0f32;
    for (idx, &ch) in chars.iter().enumerate() {
        let cx0 = x0 + (span_w * (acc / total_w)).round() as i32;
        acc += char_width_weight(ch);
        let cx1 = if idx + 1 == chars.len() {
            x1
        } else {
            x0 + (span_w * (acc / total_w)).round() as i32
        };
        out.push(TextCharSpan {
            ch,
            x0: cx0,
            x1: cx1.max(cx0 + 1),
        });
    }
}

fn char_width_weight(ch: char) -> f32 {
    match ch {
        ' ' => 0.32,
        'i' | 'l' | 'I' | '!' | '|' | '.' | ',' | ':' | ';' | '\'' | '`' => 0.34,
        'f' | 'j' | 'r' | 't' | '(' | ')' | '[' | ']' | '{' | '}' | '-' | '/' | '\\' => 0.44,
        'm' | 'w' | 'M' | 'W' | '@' | '%' | '#' => 0.78,
        c if c.is_ascii() => 0.56,
        _ => 1.0,
    }
}

fn caret_col_in_line(line: &TextLineLayout, x: i32) -> usize {
    for (i, ch) in line.chars.iter().enumerate() {
        let mid = (ch.x0 + ch.x1) / 2;
        if x < mid {
            return i;
        }
    }
    line.chars.len()
}
