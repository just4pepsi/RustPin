//! 截图会话交互状态机模块（与 Win32 窗口完全解耦）。

mod font_picker;
mod interaction;
mod layout;
mod ocr_overlay;
mod pickers;
#[cfg(test)]
mod tests;
mod types;

pub use font_picker::{
    font_list_popup_layout, font_list_scrollbar_rects, FontListLayout, FontPickerState,
    FONT_LIST_MAX_VISIBLE,
};
pub use ocr_overlay::{OcrChipAction, OcrOverlayMode, OcrOverlayState};
pub use types::*;

use rustpin_core::{CapturedCursor, CapturedFrame, MonitorInfo, PhysicalPoint, PhysicalRect};
use rustpin_platform::SnapWindow;

use crate::canvas::{AnnotationCanvas, ToolKind};
use crate::color_picker::ColorPickerState;
use crate::config::AnnotationPrefs;
use crate::size_editor::SizeEditorState;
/// 截图交互纯状态机（与 Win32 窗口解耦），统一在全局物理像素坐标系下处理框选、吸附与矢量标注。
pub struct CaptureSession {
    pub snapshot: CapturedFrame,
    pub monitors: Vec<MonitorInfo>,
    pub snap_windows: Vec<SnapWindow>,
    pub snap_window_only: bool,
    pub show_guide_enabled: bool,
    pub show_ruler: bool,
    /// 冻结桌面瞬间抓取的独立系统光标快照（不污染原始底图，供预览与导出按需无损合成）。
    pub captured_cursor: Option<CapturedCursor>,
    /// 当前截图会话是否显示并导出已捕获的系统光标。
    pub show_cursor: bool,
    /// 用户在本轮截图内通过快捷键切换后的全局 `capture_cursor` 目标值（退出或完成时持久化）。
    pub cursor_pref_next: Option<bool>,
    /// 一键框选直拷模式（默认 F4 触发）：框选/点选完区域立即复制到剪贴板并关闭，不弹出任何工具栏。
    pub quick_copy_mode: bool,
    /// 框选录屏模式（托盘「屏幕录制」或录屏快捷键触发）：框选完成立即进入录屏会话。
    pub record_select_mode: bool,
    /// 演示画板模式（托盘「演示画布」触发）：顶部居中操作栏、隐藏选区框、支持白板切换与一键清空。
    pub demo_canvas_mode: bool,
    /// 录屏实时标注模式：选区锁定为录制范围，不绘制选区框、缩放手柄与独立顶部工具栏（主标注按钮已融合进录屏一体双排浮动条）。
    pub record_annot_mode: bool,
    /// 外部融合浮动条（如 `RecordBarWindow`）的物理屏幕区域，用于锚定录屏标注二级样式条。
    pub external_bar_rect: Option<PhysicalRect>,
    /// 录屏实时标注模式下是否展开二级样式条（颜色/粗细/线型/填充/马赛克参数）。
    pub record_show_style_bar: bool,
    /// 演示画板是否处于纯白点阵白板模式（false 表示叠加在当前桌面画面上演示）。
    pub whiteboard_mode: bool,
    /// 演示画板底图切换版本号（用于触发增量渲染器全屏刷新底图）。
    pub demo_bg_epoch: u64,
    demo_desktop_snapshot: Option<CapturedFrame>,
    pub last_selection: Option<PhysicalRect>,
    pub snap_level: usize,
    pub hovered_snap: Option<PhysicalRect>,
    pub cursor: PhysicalPoint,
    pub selection: Option<PhysicalRect>,
    pub pin_image_bounds: Option<PhysicalRect>,
    pub drag: DragMode,
    pub color_format: ColorFormat,
    pub shape_group_tool: ToolKind,
    pub pen_group_tool: ToolKind,
    pub arrow_group_tool: ToolKind,
    pub text_group_tool: ToolKind,
    pub save_mode: SaveMode,
    pub toolbar_menu: ToolbarMenu,
    pub hovered_action: Option<ToolbarAction>,
    pub hovered_style: Option<StyleWidget>,
    pub style_popover: StylePopover,
    pub font_picker: Option<FontPickerState>,
    pub color_picker: Option<ColorPickerState>,
    pub size_editor: Option<SizeEditorState>,
    pub hovered_size_badge: bool,
    pub hovered_top_badge: Option<TopBadgeButton>,
    pub capture_corner_radius: u32,
    pub corner_radius_popover_open: bool,
    pub dragging_corner_slider: bool,
    pub hovered_selection_corner: bool,
    pub refresh_held: bool,
    pub refresh_spin_deg: u16,
    pub refresh_tooltip_visible: bool,
    pub qr_results: Vec<rustpin_ocr::QrDetection>,
    pub qr_index: usize,
    pub qr_copied: bool,
    pub ocr_overlay: OcrOverlayState,
    pub shift_down: bool,
    polyline_drag_origin: Vec<PhysicalPoint>,
    polyline_drag_controls: Vec<Option<PhysicalPoint>>,
    pub canvas: AnnotationCanvas,
}

impl CaptureSession {
    pub fn new(
        snapshot: CapturedFrame,
        monitors: Vec<MonitorInfo>,
        snap_windows: Vec<SnapWindow>,
        cursor: PhysicalPoint,
    ) -> Self {
        let mut session = Self {
            snapshot,
            monitors,
            snap_windows,
            snap_window_only: false,
            show_guide_enabled: true,
            show_ruler: false,
            captured_cursor: None,
            show_cursor: false,
            cursor_pref_next: None,
            quick_copy_mode: false,
            record_select_mode: false,
            demo_canvas_mode: false,
            record_annot_mode: false,
            external_bar_rect: None,
            record_show_style_bar: false,
            whiteboard_mode: false,
            demo_bg_epoch: 0,
            demo_desktop_snapshot: None,
            last_selection: None,
            snap_level: 0,
            hovered_snap: None,
            cursor,
            selection: None,
            pin_image_bounds: None,
            drag: DragMode::Idle,
            color_format: ColorFormat::Hex,
            shape_group_tool: ToolKind::Shape,
            pen_group_tool: ToolKind::Pen,
            arrow_group_tool: ToolKind::Arrow,
            text_group_tool: ToolKind::Text,
            save_mode: SaveMode::SaveAs,
            toolbar_menu: ToolbarMenu::None,
            hovered_action: None,
            hovered_style: None,
            style_popover: StylePopover::None,
            font_picker: None,
            color_picker: None,
            size_editor: None,
            hovered_size_badge: false,
            hovered_top_badge: None,
            capture_corner_radius: 0,
            corner_radius_popover_open: false,
            dragging_corner_slider: false,
            hovered_selection_corner: false,
            refresh_held: false,
            refresh_spin_deg: 0,
            refresh_tooltip_visible: false,
            qr_results: Vec::new(),
            qr_index: 0,
            qr_copied: false,
            ocr_overlay: OcrOverlayState::default(),
            shift_down: false,
            polyline_drag_origin: Vec::new(),
            polyline_drag_controls: Vec::new(),
            canvas: AnnotationCanvas::default(),
        };
        session.hovered_snap = session.find_snap_rect(cursor);
        session
    }

    pub fn active_highlight(&self) -> Option<PhysicalRect> {
        self.selection.or(self.hovered_snap)
    }

    pub fn region_frame(&self) -> Option<(PhysicalRect, bool)> {
        if self.demo_canvas_mode || self.record_annot_mode {
            return None;
        }
        self.selection
            .map(|rect| (rect, self.pin_image_bounds.is_none()))
            .or_else(|| self.hovered_snap.map(|rect| (rect, false)))
    }

    /// 在演示画板模式下切换「洁净点阵白板」与「原始桌面画面」，同时保留全部已有矢量标注。
    pub fn toggle_whiteboard(&mut self) {
        if !self.demo_canvas_mode {
            return;
        }
        if !self.whiteboard_mode {
            if self.demo_desktop_snapshot.is_none() {
                self.demo_desktop_snapshot = Some(self.snapshot.clone());
            }
            let target = self.selection.unwrap_or(self.snapshot.bounds);
            paint_whiteboard_region(&mut self.snapshot, target);
            self.whiteboard_mode = true;
        } else {
            if let Some(orig) = &self.demo_desktop_snapshot {
                self.snapshot.bgra.copy_from_slice(&orig.bgra);
            }
            self.whiteboard_mode = false;
        }
        self.demo_bg_epoch = self.demo_bg_epoch.wrapping_add(1);
    }

    pub fn region_label(&self, rect: PhysicalRect) -> String {
        let Some(image) = self.pin_image_bounds else {
            return format!("{} × {}", rect.width, rect.height);
        };
        let mut label = format!("{} × {}", image.width, image.height);
        if image.height > rect.height {
            label.push_str(&format!(
                "  ·  滚轮上下  ·  {}%",
                (rect.y - image.y) as i64 * 100 / (image.height - rect.height) as i64
            ));
        }
        if image.width > rect.width {
            label.push_str(&format!(
                "  ·  Shift + 滚轮左右  ·  {}%",
                (rect.x - image.x) as i64 * 100 / (image.width - rect.width) as i64
            ));
        }
        label
    }

    pub fn render_annotations(&self, dst: &mut [u8], monitor: PhysicalRect, view: PhysicalRect) {
        self.canvas.render_onto(
            dst,
            monitor.width as usize,
            monitor.height as usize,
            PhysicalPoint::new(monitor.x, monitor.y),
            Some(view),
            self.pin_image_bounds
                .map(|image| PhysicalPoint::new(image.x, image.y)),
        );
    }

    pub fn attach_snap_elements(&mut self, elements_by_window: Vec<Vec<PhysicalRect>>) {
        for (win, elems) in self.snap_windows.iter_mut().zip(elements_by_window) {
            win.elements = elems;
        }
        if self.selection.is_none() && matches!(self.drag, DragMode::Idle) {
            self.hovered_snap = self.find_snap_rect(self.cursor);
        }
    }

    /// 收集鼠标下最前方顶层窗口内所有包含该点的候选区域（按面积从小到大去重排列）。
    fn snap_candidates(&self, pt: PhysicalPoint) -> Vec<PhysicalRect> {
        let Some(win) = self.snap_windows.iter().find(|w| w.bounds.contains(pt)) else {
            return Vec::new();
        };
        if self.snap_window_only {
            return vec![win.bounds];
        }
        let mut rects: Vec<PhysicalRect> = win
            .elements
            .iter()
            .copied()
            .filter(|r| r.contains(pt))
            .collect();
        rects.push(win.bounds);
        rects.sort_by_key(|r| (r.width as u64) * (r.height as u64));
        rects.dedup();
        rects
    }

    /// 先按 Z 轴命中鼠标下最前方的顶层窗口，再按当前层级选取对应的 UI 元素或整窗区域。
    fn find_snap_rect(&self, pt: PhysicalPoint) -> Option<PhysicalRect> {
        // 默认层级 0（鼠标移动高频路径）直接零分配扫描最小面积命中区域。
        if self.snap_level == 0 {
            let win = self.snap_windows.iter().find(|w| w.bounds.contains(pt))?;
            if self.snap_window_only || win.elements.is_empty() {
                return Some(win.bounds);
            }
            let mut best = win.bounds;
            let mut best_area = (best.width as u64) * (best.height as u64);
            for &r in &win.elements {
                if r.contains(pt) {
                    let area = (r.width as u64) * (r.height as u64);
                    if area < best_area {
                        best = r;
                        best_area = area;
                    }
                }
            }
            return Some(best);
        }
        let candidates = self.snap_candidates(pt);
        if candidates.is_empty() {
            return None;
        }
        let idx = self.snap_level.min(candidates.len() - 1);
        Some(candidates[idx])
    }

    /// 滚轮切换当前光标下的上层（更大）或下层（更小）UI 元素吸附区域。
    pub fn cycle_snap_level(&mut self, delta: i32) -> bool {
        if self.selection.is_some() || !matches!(self.drag, DragMode::Idle) || self.snap_window_only
        {
            return false;
        }
        let candidates = self.snap_candidates(self.cursor);
        if candidates.len() <= 1 {
            return false;
        }
        let max_idx = candidates.len() - 1;
        let cur = self.snap_level.min(max_idx);
        let next = if delta > 0 {
            (cur + 1).min(max_idx)
        } else {
            cur.saturating_sub(1)
        };
        if next == cur && self.hovered_snap == Some(candidates[next]) {
            return false;
        }
        self.snap_level = next;
        self.hovered_snap = Some(candidates[next]);
        true
    }

    /// Tab 切换「仅检测顶层窗口」与「检测窗口内 UI 元素」模式。
    pub fn toggle_snap_mode(&mut self) -> bool {
        if self.selection.is_some() {
            return false;
        }
        self.snap_window_only = !self.snap_window_only;
        self.snap_level = 0;
        self.hovered_snap = self.find_snap_rect(self.cursor);
        true
    }

    /// 开关屏幕像素标尺与十字参考线。
    pub fn toggle_ruler(&mut self) {
        self.show_ruler = !self.show_ruler;
    }

    /// 切换鼠标光标显示状态并记录待持久化的下次截图默认状态。
    ///
    /// 返回 `Some((enabled, applied_now))`：`applied_now` 为 `true` 表示本次已捕获光标并即时显隐，
    /// 为 `false` 表示本次未抓光标（此前开关关闭），切换将在下次 F1 截图生效。
    pub fn toggle_cursor(&mut self) -> Option<(bool, bool)> {
        if self.pin_image_bounds.is_some() || self.record_select_mode || self.demo_canvas_mode {
            return None;
        }
        if self.captured_cursor.is_some() {
            self.show_cursor = !self.show_cursor;
            self.cursor_pref_next = Some(self.show_cursor);
            Some((self.show_cursor, true))
        } else {
            let next = !self.cursor_pref_next.unwrap_or(self.show_cursor);
            self.cursor_pref_next = Some(next);
            Some((next, false))
        }
    }

    /// 返回当前需要在蒙层预览中叠加显示的光标快照（仅在开关开启且与当前高亮区域相交时返回）。
    pub fn visible_cursor(&self) -> Option<&CapturedCursor> {
        if !self.show_cursor || self.pin_image_bounds.is_some() {
            return None;
        }
        let cursor = self.captured_cursor.as_ref()?;
        let area = self.active_highlight()?;
        cursor.bounds.intersect(&area)?;
        Some(cursor)
    }

    /// 恢复持久化的标注样式偏好（粗细、颜色、调色板、线型、字号、圆角、水印与工具组上次子项）。
    pub fn apply_annotation_prefs(&mut self, prefs: &AnnotationPrefs) {
        let c = &mut self.canvas;
        c.palette = prefs.palette;
        c.color = prefs.color;
        c.thickness = prefs.thickness.clamp(1, 100) as f32;
        c.shape_kind = prefs.shape_kind;
        c.shape_filled = prefs.shape_filled;
        c.shape_corner_radius = prefs.shape_corner_radius.min(200);
        c.line_style = prefs.line_style;
        c.arrow_style = prefs.arrow_style;
        c.text_size = prefs.text_size.clamp(12, 80);
        c.text_font = prefs.text_font.clone();
        c.text_bold = prefs.text_bold;
        c.text_italic = prefs.text_italic;
        c.text_outline = prefs.text_outline;
        c.step_format = prefs.step_format;
        c.step_size = prefs.step_size.clamp(18, 90);
        c.mosaic_mode = prefs.mosaic_mode;
        c.mosaic_effect = prefs.mosaic_effect;
        c.mosaic_strength = prefs.mosaic_strength.clamp(4, 48);
        c.mosaic_brush_size = prefs.mosaic_brush_size.clamp(6, 100);
        c.eraser_mode = prefs.eraser_mode;
        c.eraser_size = prefs.eraser_size.clamp(6, 100);
        if !prefs.watermark_text.trim().is_empty() {
            c.watermark_text = prefs.watermark_text.clone();
        }
        c.watermark_color = prefs.watermark_color;
        c.watermark_size = prefs.watermark_size.clamp(12, 64);
        c.watermark_opacity = prefs.watermark_opacity.clamp(5, 100);
        c.watermark_angle = prefs.watermark_angle;
        c.watermark_spacing = prefs.watermark_spacing.clamp(36, 240);
        self.shape_group_tool = if prefs.shape_group_spotlight {
            ToolKind::Spotlight
        } else {
            ToolKind::Shape
        };
        self.pen_group_tool = if prefs.pen_group_highlighter {
            ToolKind::Highlighter
        } else {
            ToolKind::Pen
        };
        c.spotlight_opacity = prefs.spotlight_opacity.clamp(10, 95);
        c.spotlight_outlined = prefs.spotlight_outlined;
        c.highlighter_color = prefs.highlighter_color;
        c.highlighter_mode = prefs.highlighter_mode;
        c.highlighter_blend = prefs.highlighter_blend;
        c.highlighter_thickness = prefs.highlighter_thickness.clamp(4, 100);
        self.arrow_group_tool = if prefs.arrow_group_polyline {
            ToolKind::Polyline
        } else {
            ToolKind::Arrow
        };
        self.text_group_tool = if prefs.text_group_watermark {
            ToolKind::Watermark
        } else {
            ToolKind::Text
        };
    }

    /// 导出本次截图会话后的标注样式偏好，供落盘复用。
    pub fn export_annotation_prefs(&self) -> AnnotationPrefs {
        let c = &self.canvas;
        AnnotationPrefs {
            palette: c.palette,
            color: c.color,
            thickness: c.thickness.round().clamp(1.0, 100.0) as u32,
            shape_kind: c.shape_kind,
            shape_filled: c.shape_filled,
            shape_corner_radius: c.shape_corner_radius,
            line_style: c.line_style,
            arrow_style: c.arrow_style,
            text_size: c.text_size,
            text_font: c.text_font.clone(),
            text_bold: c.text_bold,
            text_italic: c.text_italic,
            text_outline: c.text_outline,
            step_format: c.step_format,
            step_size: c.step_size,
            mosaic_mode: c.mosaic_mode,
            mosaic_effect: c.mosaic_effect,
            mosaic_strength: c.mosaic_strength,
            mosaic_brush_size: c.mosaic_brush_size,
            eraser_mode: c.eraser_mode,
            eraser_size: c.eraser_size,
            watermark_text: c.watermark_text.clone(),
            watermark_color: c.watermark_color,
            watermark_size: c.watermark_size,
            watermark_opacity: c.watermark_opacity,
            watermark_angle: c.watermark_angle,
            watermark_spacing: c.watermark_spacing,
            arrow_group_polyline: self.arrow_group_tool == ToolKind::Polyline,
            text_group_watermark: self.text_group_tool == ToolKind::Watermark,
            shape_group_spotlight: self.shape_group_tool == ToolKind::Spotlight,
            pen_group_highlighter: self.pen_group_tool == ToolKind::Highlighter,
            spotlight_opacity: c.spotlight_opacity,
            spotlight_outlined: c.spotlight_outlined,
            highlighter_color: c.highlighter_color,
            highlighter_mode: c.highlighter_mode,
            highlighter_blend: c.highlighter_blend,
            highlighter_thickness: c.highlighter_thickness,
        }
    }

    pub fn apply_preferences(
        &mut self,
        show_guide: bool,
        window_only: bool,
        last_selection: Option<PhysicalRect>,
    ) {
        self.show_guide_enabled = show_guide;
        self.snap_window_only = window_only;
        self.last_selection = last_selection;
        if self.selection.is_none() {
            self.hovered_snap = self.find_snap_rect(self.cursor);
        }
    }

    /// 恢复上一次成功截图的选区（自动裁剪至当前虚拟桌面边界内）。
    pub fn restore_last_selection(&mut self) -> Option<PhysicalRect> {
        if self.pin_image_bounds.is_some() {
            return None;
        }
        let clamped = self.last_selection?.intersect(&self.desktop_bounds())?;
        if clamped.width < MIN_SELECTION_PX || clamped.height < MIN_SELECTION_PX {
            return None;
        }
        self.selection = Some(clamped);
        self.hovered_snap = None;
        self.drag = DragMode::Idle;
        self.style_popover = StylePopover::None;
        self.clear_qr();
        self.hovered_action = self.hit_toolbar(self.cursor);
        Some(clamped)
    }

    /// 清空当前选区的二维码识别结果并自动收起二维码菜单。
    pub fn clear_qr(&mut self) {
        self.qr_results.clear();
        self.qr_index = 0;
        self.qr_copied = false;
        if self.toolbar_menu == ToolbarMenu::Qr {
            self.toolbar_menu = ToolbarMenu::None;
        }
    }

    /// 写入后台线程解码得到的二维码结果并刷新工具栏悬浮态。
    pub fn set_qr_results(&mut self, results: Vec<rustpin_ocr::QrDetection>) {
        self.qr_results = results;
        self.qr_index = 0;
        self.qr_copied = false;
        if self.qr_results.is_empty() && self.toolbar_menu == ToolbarMenu::Qr {
            self.toolbar_menu = ToolbarMenu::None;
        }
        self.hovered_action = self.hit_toolbar(self.cursor);
    }

    /// 返回当前展示的二维码识别项。
    pub fn current_qr(&self) -> Option<&rustpin_ocr::QrDetection> {
        self.qr_results.get(self.qr_index)
    }

    /// 在多枚二维码之间循环切换。
    pub fn step_qr(&mut self, delta: isize) {
        let len = self.qr_results.len();
        if len <= 1 {
            return;
        }
        let next = (self.qr_index as isize + delta).rem_euclid(len as isize) as usize;
        self.qr_index = next;
        self.qr_copied = false;
    }

    /// 一键框选直拷或框选录屏模式下，一旦选区确定立即产出结果（不展示工具栏与样式条）。
    pub fn finish_quick_copy_if_ready(&self) -> Option<CaptureOutcome> {
        if self.record_select_mode {
            self.selection.map(CaptureOutcome::RecordScreen)
        } else if self.quick_copy_mode {
            self.selection.map(CaptureOutcome::CopyImage)
        } else {
            None
        }
    }

    /// 立即按上次选区执行一次快速复制截图。
    pub fn repeat_last_selection(&mut self) -> Option<CaptureOutcome> {
        self.restore_last_selection().map(CaptureOutcome::CopyImage)
    }

    pub fn show_shortcut_guide(&self) -> bool {
        self.show_guide_enabled
            && self.color_picker.is_none()
            && self.size_editor.is_none()
            && self.canvas.active_tool.is_none()
            && !self.canvas.is_editing_text()
    }

    pub fn is_font_picker_open(&self) -> bool {
        self.style_popover == StylePopover::FontFamily && self.font_picker.is_some()
    }

    pub fn open_font_picker(&mut self) {
        self.toolbar_menu = ToolbarMenu::None;
        self.hovered_style = Some(StyleWidget::FontFamilyBtn);
        self.font_picker = Some(FontPickerState::open(&self.canvas.text_font));
        self.style_popover = StylePopover::FontFamily;
    }

    pub fn close_font_picker(&mut self) {
        if self.style_popover == StylePopover::FontFamily {
            self.style_popover = StylePopover::None;
        }
        self.font_picker = None;
    }

    pub fn desktop_bounds(&self) -> PhysicalRect {
        self.snapshot.bounds
    }

    pub fn is_color_picker_eyedropper(&self) -> bool {
        self.color_picker
            .as_ref()
            .is_some_and(|p| p.eyedropper_active)
    }
}

/// 将指定屏幕区域填充为洁净点阵白板（纯白底 + 24px 间距淡灰圆点网格，BGRA）。
fn paint_whiteboard_region(frame: &mut CapturedFrame, region: PhysicalRect) {
    let Some(inter) = region.intersect(&frame.bounds) else {
        return;
    };
    let stride = frame.width() as usize;
    let x0 = (inter.x - frame.bounds.x) as usize;
    let y0 = (inter.y - frame.bounds.y) as usize;
    let w = inter.width as usize;
    let h = inter.height as usize;

    // 淡灰圆点（#DCE3EC -> BGRA: 0xEC, 0xE3, 0xDC, 0xFF）与纯白底（#FFFFFF）
    const BG: [u8; 4] = [0xFF, 0xFF, 0xFF, 0xFF];
    const DOT: [u8; 4] = [0xEC, 0xE3, 0xDC, 0xFF];
    const GRID: usize = 24;

    for dy in 0..h {
        let row_off = (y0 + dy) * stride;
        let is_dot_y = (dy % GRID) == (GRID / 2) || (dy % GRID) == (GRID / 2 + 1);
        for dx in 0..w {
            let idx = (row_off + x0 + dx) * 4;
            let px = if is_dot_y && ((dx % GRID) == (GRID / 2) || (dx % GRID) == (GRID / 2 + 1)) {
                DOT
            } else {
                BG
            };
            frame.bgra[idx..idx + 4].copy_from_slice(&px);
        }
    }
}
