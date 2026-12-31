//! 截图蒙层内原图文字识别与翻译叠加状态机（零 Win32 依赖，原图与译文统一流式选字交互）。

use std::time::Instant;

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect};
use rustpin_ocr::OcrResult;

use crate::ocr_layout::{OcrTextFlow, TransCanvasLayout};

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
    PinOriginal,
    Close,
}

/// 浮动迷你操作条几何布局（全局物理坐标）。
#[derive(Debug, Clone)]
pub struct OcrChipBarLayout {
    pub bar_rect: PhysicalRect,
    pub buttons: Vec<(OcrChipAction, &'static str, PhysicalRect)>,
}

/// 截图蒙层原图 OCR / 翻译叠加完整状态。
#[derive(Debug, Clone)]
pub struct OcrOverlayState {
    pub mode: OcrOverlayMode,
    /// OCR 识别完成后是否自动接续翻译（区分「文字识别」与「翻译」入口）。
    pub auto_translate: bool,
    pub selection: PhysicalRect,
    /// 0.0..1.0 扫描动画相位，由墙钟时间驱动持续滚动。
    pub anim_phase: f32,
    scan_started: Option<Instant>,
    pub revision: u64,
    /// 原文流式逐字划选状态机。
    pub flow: OcrTextFlow,
    pub full_translated: String,
    pub line_translations: Vec<String>,
    /// 严格受限于选区边界的无边框连续译文布局。
    pub trans_layout: Option<TransCanvasLayout>,
    pub trans_scale: f32,
    /// 译文内容纵向滚动偏移（`0..=max_scroll_y`）。
    pub trans_scroll_y: i32,
    /// 译文模式下的流式逐字划选状态机（未滚动内容坐标，与原文 OCR 一致）。
    pub trans_flow: OcrTextFlow,
    pub hovered_chip: Option<OcrChipAction>,
}

impl Default for OcrOverlayState {
    fn default() -> Self {
        Self {
            mode: OcrOverlayMode::Hidden,
            auto_translate: false,
            selection: PhysicalRect::default(),
            anim_phase: 0.0,
            scan_started: None,
            revision: 0,
            flow: OcrTextFlow::default(),
            full_translated: String::new(),
            line_translations: Vec::new(),
            trans_layout: None,
            trans_scale: 1.0,
            trans_scroll_y: 0,
            trans_flow: OcrTextFlow::default(),
            hovered_chip: None,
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

    /// 是否处于「文字识别（OCR 原文）」激活态（供工具栏高亮）。
    pub fn is_ocr_active(&self) -> bool {
        self.mode == OcrOverlayMode::Source
            || (self.mode == OcrOverlayMode::LoadingOcr && !self.auto_translate)
    }

    /// 是否处于「翻译」激活态（供工具栏高亮）。
    pub fn is_translate_active(&self) -> bool {
        matches!(
            self.mode,
            OcrOverlayMode::Translated | OcrOverlayMode::LoadingTranslate
        ) || (self.mode == OcrOverlayMode::LoadingOcr && self.auto_translate)
    }

    pub fn is_dragging(&self) -> bool {
        self.flow.dragging || self.trans_flow.dragging
    }

    pub fn source_full_text(&self) -> &str {
        &self.flow.full_text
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

    pub fn begin_ocr(&mut self, selection: PhysicalRect, auto_translate: bool) {
        let rev = self.revision.wrapping_add(1);
        *self = Self {
            mode: OcrOverlayMode::LoadingOcr,
            auto_translate,
            selection,
            anim_phase: 0.0,
            scan_started: Some(Instant::now()),
            revision: rev,
            ..Self::default()
        };
    }

    pub fn apply_ocr_result(&mut self, res: OcrResult) -> bool {
        let origin = PhysicalPoint::new(self.selection.x, self.selection.y);
        let flow = OcrTextFlow::from_ocr_result(&res, origin);
        if flow.is_empty() {
            self.reset();
            return false;
        }
        self.flow = flow;
        self.full_translated.clear();
        self.line_translations.clear();
        self.trans_layout = None;
        self.trans_scroll_y = 0;
        self.trans_flow = OcrTextFlow::default();
        self.scan_started = None;
        self.mode = OcrOverlayMode::Source;
        self.bump_revision();
        true
    }

    pub fn begin_translate(&mut self) {
        self.mode = OcrOverlayMode::LoadingTranslate;
        self.anim_phase = 0.0;
        self.scan_started = Some(Instant::now());
        self.flow.clear_selection();
        self.flow.hovered_line = None;
        self.trans_flow.clear_selection();
        self.trans_scroll_y = 0;
        self.bump_revision();
    }

    pub fn apply_translation(
        &mut self,
        full_translated: String,
        line_translations: Vec<String>,
        snapshot: Option<&CapturedFrame>,
        scale: f32,
    ) {
        self.full_translated = full_translated;
        self.line_translations = line_translations;
        self.trans_scale = scale.clamp(1.0, 3.0);
        self.trans_scroll_y = 0;
        let line_bounds: Vec<PhysicalRect> = self.flow.lines.iter().map(|l| l.bounds).collect();
        self.trans_layout = TransCanvasLayout::build(
            self.selection,
            &line_bounds,
            &self.line_translations,
            &self.full_translated,
            snapshot,
            self.trans_scale,
        );
        self.trans_flow = self
            .trans_layout
            .as_ref()
            .map(OcrTextFlow::from_trans_canvas)
            .unwrap_or_default();
        self.scan_started = None;
        self.mode = OcrOverlayMode::Translated;
        self.bump_revision();
    }

    pub fn switch_to_source(&mut self) {
        if !self.flow.is_empty() {
            self.auto_translate = false;
            self.scan_started = None;
            self.mode = OcrOverlayMode::Source;
            self.trans_flow.dragging = false;
            self.bump_revision();
        }
    }

    pub fn switch_to_translated_if_cached(&mut self) -> bool {
        if !self.full_translated.trim().is_empty() && self.trans_layout.is_some() {
            self.mode = OcrOverlayMode::Translated;
            self.flow.hovered_line = None;
            self.flow.dragging = false;
            self.trans_flow.dragging = false;
            self.bump_revision();
            true
        } else {
            false
        }
    }

    /// 滚动译文内容（仅在译文超出选区高度时生效）。
    pub fn scroll_translated(&mut self, delta_y: i32) -> bool {
        if self.mode != OcrOverlayMode::Translated {
            return false;
        }
        let Some(layout) = &self.trans_layout else {
            return false;
        };
        if layout.max_scroll_y <= 0 || delta_y == 0 {
            return false;
        }
        let next = layout.clamp_scroll(self.trans_scroll_y.saturating_add(delta_y));
        if next != self.trans_scroll_y {
            self.trans_scroll_y = next;
            self.bump_revision();
            true
        } else {
            false
        }
    }

    /// 是否在译文模式且指针处于可滚动的选区内部。
    pub fn can_scroll_translated_at(&self, pt: PhysicalPoint) -> bool {
        self.mode == OcrOverlayMode::Translated
            && self.selection.contains(pt)
            && self
                .trans_layout
                .as_ref()
                .is_some_and(|l| l.max_scroll_y > 0)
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

    /// 将屏幕指针转换为当前激活文本流的内容坐标（译文模式下自动补偿滚动偏移）。
    fn to_flow_point(&self, pt: PhysicalPoint) -> PhysicalPoint {
        if self.mode == OcrOverlayMode::Translated {
            PhysicalPoint::new(pt.x, pt.y.saturating_add(self.trans_scroll_y))
        } else {
            pt
        }
    }

    /// 返回当前译文悬停行（已平移并裁剪到选区正文视口内）。
    pub fn visible_trans_hover_rect(&self) -> Option<PhysicalRect> {
        if self.mode != OcrOverlayMode::Translated || self.trans_flow.dragging {
            return None;
        }
        let layout = self.trans_layout.as_ref()?;
        let line = self.trans_flow.lines.get(self.trans_flow.hovered_line?)?;
        let shifted = line.bounds.translated(0, -self.trans_scroll_y);
        shifted.intersect(&layout.inner_rect())
    }

    /// 返回当前译文逐字选区高亮矩形（已平移并严格裁剪到选区正文视口内）。
    pub fn visible_trans_selection_rects(&self) -> Vec<PhysicalRect> {
        if self.mode != OcrOverlayMode::Translated {
            return Vec::new();
        }
        let Some(layout) = &self.trans_layout else {
            return Vec::new();
        };
        let clip = layout.inner_rect();
        self.trans_flow
            .selection_rects()
            .into_iter()
            .filter_map(|r| r.translated(0, -self.trans_scroll_y).intersect(&clip))
            .collect()
    }

    /// 返回当前译文划选末端竖直光标矩形（已平移并严格裁剪到选区正文视口内）。
    pub fn visible_trans_caret_rect(&self) -> Option<PhysicalRect> {
        if self.mode != OcrOverlayMode::Translated {
            return None;
        }
        let layout = self.trans_layout.as_ref()?;
        let caret = self.trans_flow.caret_rect()?;
        caret
            .translated(0, -self.trans_scroll_y)
            .intersect(&layout.inner_rect())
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
        let copy_label = if self.has_selection() {
            "复制选中"
        } else {
            "复制"
        };
        let copy_w = if self.has_selection() {
            (66.0 * s).round() as i32
        } else {
            (44.0 * s).round() as i32
        };

        let mut specs: Vec<(OcrChipAction, &'static str, i32)> = vec![
            (OcrChipAction::Source, "原文", (44.0 * s).round() as i32),
            (OcrChipAction::Translate, "译文", (44.0 * s).round() as i32),
            (OcrChipAction::Copy, copy_label, copy_w),
        ];
        if self.mode == OcrOverlayMode::Translated {
            specs.push((OcrChipAction::PinOriginal, "", btn_h));
        }
        specs.push((OcrChipAction::Close, "×", (28.0 * s).round() as i32));

        let buttons_w: i32 = specs.iter().map(|(_, _, w)| *w).sum();
        let total_w = pad_x * 2 + buttons_w + gap * (specs.len() as i32 - 1);
        let total_h = pad_y * 2 + btn_h;
        let margin = (12.0 * s).round() as i32;

        let top_anchor = self.selection.y;
        let x = self
            .selection
            .x
            .clamp(mb.x + 8, (mb.right() - total_w - 8).max(mb.x + 8));
        let y = if top_anchor - margin - total_h >= mb.y + 8 {
            top_anchor - margin - total_h
        } else {
            (top_anchor + margin).min((mb.bottom() - total_h - 8).max(mb.y + 8))
        };

        let by = y + pad_y;
        let mut cx = x + pad_x;
        let mut buttons = Vec::with_capacity(specs.len());
        for (act, label, w) in specs {
            buttons.push((
                act,
                label,
                PhysicalRect::new(cx, by, w as u32, btn_h as u32),
            ));
            cx += w + gap;
        }

        Some(OcrChipBarLayout {
            bar_rect: PhysicalRect::new(x, y, total_w as u32, total_h as u32),
            buttons,
        })
    }

    /// 计算在当前翻译浮层正上方贴出原图时的目标物理矩形（优先贴在悬浮条上方，触顶时自动避让）。
    pub fn pin_original_rect(&self, mb: PhysicalRect, scale: f32) -> PhysicalRect {
        let sel = self.selection;
        let s = scale.clamp(1.0, 3.0);
        let gap = (12.0 * s).round() as i32;
        let w = sel.width as i32;
        let h = sel.height as i32;
        let top_anchor = self
            .chip_bar_layout(mb, s)
            .map(|l| l.bar_rect.y)
            .unwrap_or(sel.y);
        let x_clamped = sel.x.clamp(mb.x + 8, (mb.right() - w - 8).max(mb.x + 8));

        let above_y = top_anchor - gap - h;
        let (tx, ty) = if above_y >= mb.y + 8 {
            (x_clamped, above_y)
        } else {
            let below_y = sel.bottom() + (64.0 * s).round() as i32;
            if below_y + h <= mb.bottom() - 8 {
                (x_clamped, below_y)
            } else if sel.right() + gap + w <= mb.right() - 8 {
                (
                    sel.right() + gap,
                    sel.y.clamp(mb.y + 8, (mb.bottom() - h - 8).max(mb.y + 8)),
                )
            } else if sel.x - gap - w >= mb.x + 8 {
                (
                    sel.x - gap - w,
                    sel.y.clamp(mb.y + 8, (mb.bottom() - h - 8).max(mb.y + 8)),
                )
            } else {
                (x_clamped, mb.y + 8)
            }
        };
        PhysicalRect::new(tx, ty, sel.width, sel.height)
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

    fn active_flow_mut(&mut self) -> &mut OcrTextFlow {
        if self.mode == OcrOverlayMode::Translated {
            &mut self.trans_flow
        } else {
            &mut self.flow
        }
    }

    pub fn update_hover(&mut self, pt: PhysicalPoint, mb: PhysicalRect, scale: f32) -> bool {
        if !self.is_ready() {
            return false;
        }
        let next_chip = self.hit_chip(pt, mb, scale);
        let mut changed = next_chip != self.hovered_chip;
        self.hovered_chip = next_chip;

        if next_chip.is_some() {
            if self.flow.hovered_line.take().is_some() {
                changed = true;
            }
            if self.trans_flow.hovered_line.take().is_some() {
                changed = true;
            }
        } else if self.mode == OcrOverlayMode::Translated {
            if self.flow.hovered_line.take().is_some() {
                changed = true;
            }
            let in_view = self
                .trans_layout
                .as_ref()
                .is_some_and(|l| l.inner_rect().contains(pt));
            let next_changed = if in_view {
                let fp = self.to_flow_point(pt);
                self.trans_flow.update_hover(fp)
            } else {
                self.trans_flow.hovered_line.take().is_some()
            };
            if next_changed {
                changed = true;
            }
        } else {
            if self.trans_flow.hovered_line.take().is_some() {
                changed = true;
            }
            if self.flow.update_hover(pt) {
                changed = true;
            }
        }

        if changed {
            self.bump_revision();
        }
        changed
    }

    pub fn begin_drag(&mut self, pt: PhysicalPoint) {
        if !self.is_ready() {
            return;
        }
        let fp = self.to_flow_point(pt);
        self.active_flow_mut().begin_drag(fp);
        self.bump_revision();
    }

    pub fn update_drag(&mut self, pt: PhysicalPoint) {
        if !self.is_dragging() {
            return;
        }
        let mut changed = false;
        if self.mode == OcrOverlayMode::Translated {
            if let Some(layout) = &self.trans_layout {
                if layout.max_scroll_y > 0 {
                    let clip = layout.inner_rect();
                    let delta = if pt.y > clip.bottom() {
                        (pt.y - clip.bottom()).clamp(4, 24)
                    } else if pt.y < clip.y {
                        (pt.y - clip.y).clamp(-24, -4)
                    } else {
                        0
                    };
                    if delta != 0 {
                        let next = layout.clamp_scroll(self.trans_scroll_y.saturating_add(delta));
                        if next != self.trans_scroll_y {
                            self.trans_scroll_y = next;
                            changed = true;
                        }
                    }
                }
            }
        }
        let fp = self.to_flow_point(pt);
        if self.active_flow_mut().update_drag(fp) {
            changed = true;
        }
        if changed {
            self.bump_revision();
        }
    }

    pub fn end_drag(&mut self) -> bool {
        if self.active_flow_mut().end_drag() {
            self.bump_revision();
            true
        } else {
            false
        }
    }

    pub fn double_click(&mut self, pt: PhysicalPoint) -> bool {
        if !self.is_ready() {
            return false;
        }
        let fp = self.to_flow_point(pt);
        if self.active_flow_mut().double_click(fp) {
            self.bump_revision();
            return true;
        }
        false
    }

    pub fn select_all(&mut self) -> bool {
        if self.is_ready() && self.active_flow_mut().select_all() {
            self.bump_revision();
            true
        } else {
            false
        }
    }

    pub fn has_selection(&self) -> bool {
        match self.mode {
            OcrOverlayMode::Translated => self.trans_flow.has_selection(),
            OcrOverlayMode::Source => self.flow.has_selection(),
            _ => false,
        }
    }

    pub fn selected_text(&self) -> String {
        if self.mode == OcrOverlayMode::Translated {
            return self.trans_flow.selected_text();
        }
        self.flow.selected_text()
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
