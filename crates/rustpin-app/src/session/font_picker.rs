//! 样式条内联可搜索字体下拉框状态与纯逻辑辅助（Word / WPS 交互风格）。

use rustpin_core::PhysicalRect;

use crate::text::{list_system_fonts, resolve_font_display, SystemFont};

/// 下拉列表单页最多可见条目数。
pub const FONT_LIST_MAX_VISIBLE: usize = 9;

/// 字体下拉弹层的完整几何布局（供截图/贴图样式条与独立图像编辑器复用）。
#[derive(Debug, Clone)]
pub struct FontListLayout {
    pub rect: PhysicalRect,
    pub scale: f32,
    /// `(绝对索引, family, display, row_rect)`
    pub items: Vec<(usize, String, String, PhysicalRect)>,
    pub scroll_offset: usize,
    pub total_count: usize,
    pub max_visible: usize,
    pub highlight_idx: usize,
    pub hovered_idx: Option<usize>,
}

/// 根据锚点矩形、可用边界与 `FontPickerState` 计算字体下拉弹层与每一行的纯布局。
pub fn font_list_popup_layout(
    anchor_rect: PhysicalRect,
    bounds: PhysicalRect,
    scale: f32,
    picker: &FontPickerState,
) -> FontListLayout {
    let all_items = picker.items();
    let total_count = all_items.len();
    let max_visible = FONT_LIST_MAX_VISIBLE;
    let visible_count = total_count.min(max_visible).max(1);
    let scroll_offset = picker
        .scroll_offset
        .min(total_count.saturating_sub(max_visible));
    let pad = (6.0 * scale).round() as i32;
    let ih = (28.0 * scale).round() as i32;
    let base_row_w = (224.0 * scale).round() as i32;
    // 超出一页时在右侧单独预留滚动条通道，避免高亮行背景与滚动条滑块重叠。
    let scroll_gutter = if total_count > max_visible {
        (12.0 * scale).round() as i32
    } else {
        0
    };
    let pw = base_row_w + scroll_gutter + pad * 2;
    let ph = if all_items.is_empty() {
        (46.0 * scale).round() as i32
    } else {
        ih * visible_count as i32 + pad * 2
    };
    let gap_y = (6.0 * scale).round() as i32;
    let px = anchor_rect
        .x
        .clamp(bounds.x + 8, (bounds.right() - pw - 8).max(bounds.x + 8));
    let py = if anchor_rect.bottom() + gap_y + ph + 8 <= bounds.bottom() {
        anchor_rect.bottom() + gap_y
    } else {
        (anchor_rect.y - gap_y - ph).max(bounds.y + 8)
    };
    let row_w = base_row_w.max(24) as u32;
    let items = all_items
        .into_iter()
        .enumerate()
        .skip(scroll_offset)
        .take(max_visible)
        .enumerate()
        .map(|(row, (abs_idx, (fam, disp)))| {
            (
                abs_idx,
                fam,
                disp,
                PhysicalRect::new(px + pad, py + pad + row as i32 * ih, row_w, ih as u32),
            )
        })
        .collect();
    FontListLayout {
        rect: PhysicalRect::new(px, py, pw as u32, ph as u32),
        scale,
        items,
        scroll_offset,
        total_count,
        max_visible,
        highlight_idx: picker.highlight_idx.min(total_count.saturating_sub(1)),
        hovered_idx: picker.hovered_idx,
    }
}

/// 计算字体下拉框右侧滚动条的「命中轨道」与「视觉滑块」矩形（返回 `None` 表示无需滚动条）。
///
/// 命中轨道略宽于视觉滑块（约 14px vs 4px），便于鼠标直接拖拽和点击轨道跳转；
/// 渲染与命中检测共用同一函数，保证位置严格对齐。
pub fn font_list_scrollbar_rects(
    pop_rect: PhysicalRect,
    scale: f32,
    scroll_offset: usize,
    total_count: usize,
    max_visible: usize,
) -> Option<(PhysicalRect, PhysicalRect)> {
    if total_count <= max_visible || max_visible == 0 {
        return None;
    }
    let track_pad_y = (8.0 * scale).round() as i32;
    let vis_w = (4.0 * scale).round().max(3.0) as i32;
    let hit_w = (14.0 * scale).round().max(12.0) as i32;
    let vis_x = pop_rect.right() - vis_w - (5.0 * scale).round() as i32;
    let hit_x = (pop_rect.right() - hit_w).max(pop_rect.x);
    let track_y = pop_rect.y + track_pad_y;
    let track_h = (pop_rect.height as i32 - track_pad_y * 2).max(16);
    let ratio = (max_visible as f32 / total_count as f32).clamp(0.12, 1.0);
    let thumb_h =
        ((track_h as f32 * ratio).round() as i32).clamp((18.0 * scale).round() as i32, track_h);
    let max_scroll = (total_count - max_visible).max(1) as f32;
    let clamped_offset = scroll_offset.min(total_count - max_visible);
    let pos_ratio = (clamped_offset as f32 / max_scroll).clamp(0.0, 1.0);
    let thumb_y = track_y + ((track_h - thumb_h) as f32 * pos_ratio).round() as i32;

    let hit_track = PhysicalRect::new(hit_x, track_y, hit_w as u32, track_h as u32);
    let vis_thumb = PhysicalRect::new(vis_x, thumb_y, vis_w as u32, thumb_h as u32);
    Some((hit_track, vis_thumb))
}

/// 可搜索字体下拉框状态：
/// - 打开时默认全选当前字体名（`select_all = true`），列表展示全部字体并滚动高亮当前项；
/// - 首次键入任意字符或退格立即替换选区并实时过滤；
/// - 支持方向键导航、回车确认、Esc 取消与滚轮翻页。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontPickerState {
    pub query: String,
    pub select_all: bool,
    pub highlight_idx: usize,
    pub scroll_offset: usize,
    pub hovered_idx: Option<usize>,
}

impl FontPickerState {
    /// 根据当前生效的字体族名初始化下拉框状态，并自动滚动到当前选中项。
    pub fn open(current_family: &str) -> Self {
        let display = resolve_font_display(current_family);
        let mut st = Self {
            query: display,
            select_all: true,
            highlight_idx: 0,
            scroll_offset: 0,
            hovered_idx: None,
        };
        let items = st.items();
        let target = if current_family.trim().is_empty() {
            Some(0)
        } else {
            items
                .iter()
                .position(|(fam, _)| fam.eq_ignore_ascii_case(current_family.trim()))
        };
        if let Some(idx) = target {
            st.highlight_idx = idx;
            st.ensure_visible(idx, items.len());
        }
        st
    }

    /// 返回当前实际用于过滤列表的关键字（全选初始态视为空过滤，展示完整字体清单）。
    pub fn effective_query(&self) -> &str {
        if self.select_all {
            ""
        } else {
            self.query.trim()
        }
    }

    /// 基于给定系统字体集合构建过滤后的 `(family, display)` 选项列表（首项可选为默认字体）。
    pub fn items_from(&self, fonts: &[SystemFont]) -> Vec<(String, String)> {
        build_filtered_font_items(fonts, self.effective_query())
    }

    /// 构建当前系统字体集合对应的过滤后选项列表。
    pub fn items(&self) -> Vec<(String, String)> {
        self.items_from(list_system_fonts())
    }

    /// 向搜索框输入字符（全选态下替换原文本）。
    pub fn push_char(&mut self, ch: char) -> bool {
        if ch.is_control() {
            return false;
        }
        if self.select_all {
            self.query.clear();
            self.select_all = false;
        }
        if self.query.chars().count() >= 64 {
            return false;
        }
        self.query.push(ch);
        self.reset_cursor_to_top();
        true
    }

    /// 退格删除搜索框字符（全选态下清空）。
    pub fn backspace(&mut self) -> bool {
        if self.select_all {
            let had = !self.query.is_empty();
            self.query.clear();
            self.select_all = false;
            self.reset_cursor_to_top();
            return had;
        }
        let popped = self.query.pop().is_some();
        if popped {
            self.reset_cursor_to_top();
        }
        popped
    }

    /// 全选搜索框当前文本（Ctrl+A）。
    pub fn select_all_query(&mut self) {
        if !self.query.is_empty() {
            self.select_all = true;
        }
    }

    /// 粘贴纯文本到搜索框（自动过滤换行与控制字符）。
    pub fn paste_text(&mut self, raw: &str) -> bool {
        let cleaned: String = raw.chars().filter(|c| !c.is_control()).take(64).collect();
        if cleaned.is_empty() {
            return false;
        }
        if self.select_all {
            self.query.clear();
            self.select_all = false;
        }
        let remain = 64usize.saturating_sub(self.query.chars().count());
        if remain == 0 {
            return false;
        }
        self.query.extend(cleaned.chars().take(remain));
        self.reset_cursor_to_top();
        true
    }

    /// 上下方向键或翻页键移动当前高亮项并自动滚动使其可见。
    pub fn move_highlight(&mut self, delta: i32, total: usize) -> bool {
        if total == 0 {
            return false;
        }
        let cur = self.highlight_idx.min(total - 1) as i32;
        let next = (cur + delta).clamp(0, total as i32 - 1) as usize;
        if next == self.highlight_idx && self.highlight_idx < total {
            return false;
        }
        self.highlight_idx = next;
        self.ensure_visible(next, total);
        true
    }

    /// 鼠标滚轮滚动可见窗口（不强行改变键盘高亮项）。
    pub fn scroll_by(&mut self, delta: i32, total: usize) -> bool {
        let max_scroll = total.saturating_sub(FONT_LIST_MAX_VISIBLE);
        if max_scroll == 0 {
            return false;
        }
        let next = (self.scroll_offset as i32 + delta).clamp(0, max_scroll as i32) as usize;
        if next != self.scroll_offset {
            self.scroll_offset = next;
            true
        } else {
            false
        }
    }

    /// 根据当前滚动条拖拽位置更新 `scroll_offset`（线性映射至 `[0, max_scroll]`）。
    pub fn set_scroll_from_y(
        &mut self,
        pointer_y: i32,
        track_y: i32,
        track_h: i32,
        thumb_h: i32,
        grab_offset_y: i32,
        total: usize,
    ) -> bool {
        let max_scroll = total.saturating_sub(FONT_LIST_MAX_VISIBLE);
        if max_scroll == 0 {
            return false;
        }
        let usable = (track_h - thumb_h).max(1) as f32;
        let ratio = ((pointer_y - grab_offset_y - track_y) as f32 / usable).clamp(0.0, 1.0);
        let next = (ratio * max_scroll as f32).round() as usize;
        if next != self.scroll_offset {
            self.scroll_offset = next;
            true
        } else {
            false
        }
    }

    /// 返回当前高亮项对应的标准字体家族名（空列表返回 `None`）。
    pub fn confirm_highlighted(&self) -> Option<String> {
        let items = self.items();
        items
            .get(self.highlight_idx.min(items.len().saturating_sub(1)))
            .map(|(fam, _)| fam.clone())
    }

    /// 根据当前列表总长度将 `idx` 滚动进可见区域。
    pub fn ensure_visible(&mut self, idx: usize, total: usize) {
        let max_scroll = total.saturating_sub(FONT_LIST_MAX_VISIBLE);
        if idx < self.scroll_offset {
            self.scroll_offset = idx;
        } else if idx >= self.scroll_offset + FONT_LIST_MAX_VISIBLE {
            self.scroll_offset = (idx + 1).saturating_sub(FONT_LIST_MAX_VISIBLE);
        }
        self.scroll_offset = self.scroll_offset.min(max_scroll);
    }

    fn reset_cursor_to_top(&mut self) {
        self.highlight_idx = 0;
        self.scroll_offset = 0;
        self.hovered_idx = None;
    }
}

/// 纯函数：按搜索词过滤字体列表并在匹配时于首行插入「默认字体」恢复项。
pub fn build_filtered_font_items(fonts: &[SystemFont], query: &str) -> Vec<(String, String)> {
    let q = query.trim();
    let ql = q.to_lowercase();
    let mut out = Vec::with_capacity(fonts.len() + 1);
    let default_name = crate::theme::FONT_UI_FAMILY;
    if q.is_empty()
        || "默认字体".contains(&ql)
        || default_name.to_lowercase().contains(&ql)
        || "微软雅黑".contains(&ql)
    {
        out.push((String::new(), "默认字体".to_string()));
    }
    for f in fonts {
        if q.is_empty()
            || f.display.to_lowercase().contains(&ql)
            || f.family.to_lowercase().contains(&ql)
        {
            out.push((f.family.clone(), f.display.clone()));
        }
    }
    out
}
