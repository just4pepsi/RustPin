//! 截图会话交互状态机模块（与 Win32 窗口完全解耦）。
//!
//! 职责划分：
//! - mod.rs：在全局物理像素坐标系下维护 [CaptureSession] 核心状态、吸附层级、
//!   标注样式持久化恢复/导出以及键盘与确认动作；
//! - [`types`]：全部公共枚举、拖拽模式、命中枚举与工具栏/样式栏布局 DTO（统一重导出）；
//! - interaction：指针命中测试、滚轮调节及拖拽状态机推进；
//! - layout：DPI 自适应的主工具栏、下拉菜单、二级样式条与悬浮弹层动态布局；
//! - [ocr_overlay]：原图翻译/OCR 悬浮层状态。

mod interaction;
mod layout;
mod ocr_overlay;
mod types;

pub use ocr_overlay::{OcrChipAction, OcrOverlayMode, OcrOverlayState};
pub use types::*;

use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalPoint, PhysicalRect, Rgba};
use rustpin_platform::SnapWindow;

use crate::canvas::{AnnotationCanvas, ToolKind};
use crate::color_picker::{ColorPickerState, PickerFocus, PickerHit};
use crate::config::AnnotationPrefs;
use crate::size_editor::{SizeEditorHit, SizeEditorState};
/// 截图交互纯状态机（与 Win32 窗口解耦），统一在全局物理像素坐标系下处理框选、吸附与矢量标注。
pub struct CaptureSession {
    pub snapshot: CapturedFrame,
    pub monitors: Vec<MonitorInfo>,
    pub snap_windows: Vec<SnapWindow>,
    pub snap_window_only: bool,
    pub show_guide_enabled: bool,
    pub show_ruler: bool,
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
    pub arrow_group_tool: ToolKind,
    pub text_group_tool: ToolKind,
    pub toolbar_menu: ToolbarMenu,
    pub hovered_action: Option<ToolbarAction>,
    pub hovered_style: Option<StyleWidget>,
    pub style_popover: StylePopover,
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
            arrow_group_tool: ToolKind::Arrow,
            text_group_tool: ToolKind::Text,
            toolbar_menu: ToolbarMenu::None,
            hovered_action: None,
            hovered_style: None,
            style_popover: StylePopover::None,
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

    pub fn desktop_bounds(&self) -> PhysicalRect {
        self.snapshot.bounds
    }

    pub fn is_color_picker_eyedropper(&self) -> bool {
        self.color_picker
            .as_ref()
            .is_some_and(|p| p.eyedropper_active)
    }

    /// 打开调色板弹窗（点击已选中色块或左侧彩虹当前色块时触发）。
    pub fn open_color_picker(&mut self, target_swatch: Option<usize>, anchor_rect: PhysicalRect) {
        let mon = self
            .monitor_for(PhysicalPoint::new(anchor_rect.x, anchor_rect.y))
            .cloned();
        let (mb, scale) = mon
            .map(|m| (m.bounds, m.scale_factor().clamp(1.0, 3.0)))
            .unwrap_or_else(|| (self.desktop_bounds(), 1.0));
        let initial = self.canvas.active_display_color();
        self.toolbar_menu = ToolbarMenu::None;
        self.style_popover = StylePopover::None;
        self.hovered_action = None;
        self.hovered_style = None;
        self.color_picker = Some(ColorPickerState::open(
            initial,
            target_swatch,
            anchor_rect,
            mb,
            scale,
        ));
    }

    /// 打开选区左上角尺寸/坐标精确编辑弹层。
    pub fn open_size_editor(&mut self, anchor_rect: PhysicalRect) {
        if self.pin_image_bounds.is_some() {
            return;
        }
        let Some(sel) = self.selection else {
            return;
        };
        let mon = self
            .monitor_for(PhysicalPoint::new(anchor_rect.x, anchor_rect.y))
            .cloned();
        let (mb, scale) = mon
            .map(|m| (m.bounds, m.scale_factor().clamp(1.0, 3.0)))
            .unwrap_or_else(|| (self.desktop_bounds(), 1.0));
        self.toolbar_menu = ToolbarMenu::None;
        self.style_popover = StylePopover::None;
        self.color_picker = None;
        self.hovered_action = None;
        self.hovered_style = None;
        self.size_editor = Some(SizeEditorState::open(sel, anchor_rect, mb, scale));
    }

    /// 将当前内联尺寸编辑条中的有效数值实时同步预览到选区矩形（不关闭编辑条）。
    pub fn sync_size_editor_preview(&mut self) -> bool {
        let Some(editor) = &self.size_editor else {
            return false;
        };
        let next = editor.resolve_rect(editor.original_selection, self.desktop_bounds());
        let changed = self.selection != Some(next);
        if changed {
            self.selection = Some(next);
        }
        changed
    }

    /// 确认尺寸/坐标编辑并关闭内联编辑条，返回选区相较打开前是否发生有效变更。
    pub fn confirm_size_editor(&mut self) -> bool {
        let Some(editor) = self.size_editor.take() else {
            return false;
        };
        let next = editor.resolve_rect(editor.original_selection, self.desktop_bounds());
        let changed = next != editor.original_selection;
        if changed {
            self.clear_qr();
        }
        self.selection = Some(next);
        self.hovered_top_badge = self.hit_top_badge(self.cursor).map(|(b, _)| b);
        self.hovered_size_badge = self.hovered_top_badge == Some(TopBadgeButton::Size);
        changed
    }

    /// 取消尺寸/坐标编辑：回滚至打开编辑条前的原始选区并关闭编辑条。
    pub fn cancel_size_editor(&mut self) {
        if let Some(editor) = self.size_editor.take() {
            self.selection = Some(editor.original_selection);
        }
        self.hovered_top_badge = self.hit_top_badge(self.cursor).map(|(b, _)| b);
        self.hovered_size_badge = self.hovered_top_badge == Some(TopBadgeButton::Size);
    }

    /// 处理尺寸内联编辑条打开时的左键按下事件。
    pub fn size_editor_left_down(&mut self, pt: PhysicalPoint) -> SizeEditorClickResult {
        self.cursor = pt;
        let hit = self.size_editor.as_ref().and_then(|e| e.hit_test(pt));
        match hit {
            Some(SizeEditorHit::Field(field)) => {
                let switching = self.size_editor.as_ref().is_some_and(|e| e.focus != field);
                if switching {
                    self.sync_size_editor_preview();
                }
                let dragging = self
                    .size_editor
                    .as_mut()
                    .is_some_and(|ed| ed.on_field_mouse_down(field, pt.x));
                if dragging {
                    SizeEditorClickResult::DragText
                } else {
                    SizeEditorClickResult::Handled
                }
            }
            Some(SizeEditorHit::ConfirmBtn) | None => SizeEditorClickResult::Confirmed {
                changed: self.confirm_size_editor(),
            },
            Some(SizeEditorHit::PanelBody) => SizeEditorClickResult::Handled,
        }
    }

    /// 处理尺寸内联编辑条打开时的左键双击事件：命中输入框则直接全选其文本。
    pub fn size_editor_double_click(&mut self, pt: PhysicalPoint) -> SizeEditorClickResult {
        self.cursor = pt;
        let hit = self.size_editor.as_ref().and_then(|e| e.hit_test(pt));
        match hit {
            Some(SizeEditorHit::Field(field)) => {
                if let Some(ed) = self.size_editor.as_mut() {
                    ed.on_field_double_click(field);
                }
                SizeEditorClickResult::Handled
            }
            Some(SizeEditorHit::ConfirmBtn) | None => SizeEditorClickResult::Confirmed {
                changed: self.confirm_size_editor(),
            },
            Some(SizeEditorHit::PanelBody) => SizeEditorClickResult::Handled,
        }
    }

    /// 结束尺寸编辑框内的鼠标拖拽选字。
    pub fn size_editor_left_up(&mut self) {
        if let Some(ed) = self.size_editor.as_mut() {
            ed.stop_dragging_text();
        }
    }

    /// 将调色板当前实时选色同步预览到画布及刚绘制的活动标注上。
    pub fn sync_color_picker_preview(&mut self) {
        if let Some(picker) = &self.color_picker {
            self.canvas.set_color(picker.current_rgba());
        }
    }

    /// 确认调色板选色：写入目标快捷色块（如有）并关闭弹窗。
    pub fn confirm_color_picker(&mut self) {
        let Some(mut picker) = self.color_picker.take() else {
            return;
        };
        picker.commit_text_inputs();
        let final_color = picker.current_rgba();
        if let Some(idx) = picker.target_swatch {
            if let Some(slot) = self.canvas.palette.get_mut(idx) {
                *slot = final_color;
            }
        }
        self.canvas.set_color(final_color);
        self.drag = DragMode::Idle;
    }

    /// 取消调色板选色：回滚至打开前的原始颜色并关闭弹窗。
    pub fn cancel_color_picker(&mut self) {
        if let Some(picker) = self.color_picker.take() {
            self.canvas.set_color(picker.original_color);
        }
        self.drag = DragMode::Idle;
    }

    /// 处理调色板打开期间的鼠标左键按下事件，返回是否需要 Win32 鼠标捕获（拖拽滑块/标题栏）。
    pub fn color_picker_left_down(&mut self, pt: PhysicalPoint) -> bool {
        self.cursor = pt;
        if self.is_color_picker_eyedropper() {
            if let Some(sampled) = self.snapshot.pixel_at_global(pt) {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.set_sampled_rgb(sampled);
                }
                self.sync_color_picker_preview();
            } else if let Some(picker) = self.color_picker.as_mut() {
                picker.eyedropper_active = false;
            }
            return false;
        }

        let hit = self.color_picker.as_ref().and_then(|p| p.hit_test(pt));
        match hit {
            Some(PickerHit::TitleBar) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.blur_inputs();
                    picker.format_menu_open = false;
                    self.drag = DragMode::MovingColorPicker {
                        origin: picker.origin,
                        grab: pt,
                    };
                    return true;
                }
                false
            }
            Some(PickerHit::CloseBtn | PickerHit::CancelBtn) => {
                self.cancel_color_picker();
                false
            }
            Some(PickerHit::ConfirmBtn) => {
                self.confirm_color_picker();
                false
            }
            Some(PickerHit::SvBox) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.format_menu_open = false;
                    picker.update_sv_from_point(pt);
                }
                self.sync_color_picker_preview();
                self.drag = DragMode::ColorPickerSv;
                true
            }
            Some(PickerHit::HueTrack) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.format_menu_open = false;
                    picker.update_hue_from_x(pt.x);
                }
                self.sync_color_picker_preview();
                self.drag = DragMode::ColorPickerHue;
                true
            }
            Some(PickerHit::AlphaTrack) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.format_menu_open = false;
                    picker.update_alpha_from_x(pt.x);
                }
                self.sync_color_picker_preview();
                self.drag = DragMode::ColorPickerAlpha;
                true
            }
            Some(PickerHit::EyedropperBtn) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.blur_inputs();
                    picker.format_menu_open = false;
                    picker.eyedropper_active = true;
                    picker.hovered = None;
                }
                false
            }
            Some(PickerHit::FormatBtn) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.blur_inputs();
                    picker.format_menu_open = !picker.format_menu_open;
                }
                false
            }
            Some(PickerHit::FormatMenuItem(fmt)) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.set_format(fmt);
                }
                false
            }
            Some(PickerHit::ColorInput) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.focus_input(PickerFocus::ColorInput);
                }
                false
            }
            Some(PickerHit::AlphaInput) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.focus_input(PickerFocus::AlphaInput);
                }
                false
            }
            Some(PickerHit::PanelBody) | None => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.blur_inputs();
                    picker.format_menu_open = false;
                }
                false
            }
        }
    }

    pub fn color_picker_wheel(&mut self, delta: i32) -> bool {
        let Some(picker) = self.color_picker.as_mut() else {
            return false;
        };
        if picker.eyedropper_active {
            return false;
        }
        match picker.hovered {
            Some(PickerHit::AlphaTrack | PickerHit::AlphaInput) => {
                let next = (picker.alpha_percent() as i32 + delta * 5).clamp(0, 100) as u32;
                picker.set_alpha_percent(next);
                self.sync_color_picker_preview();
                true
            }
            Some(PickerHit::HueTrack) => {
                picker.hue = (picker.hue + delta as f32 * 5.0).rem_euclid(360.0);
                picker.sync_text_from_hsva();
                self.sync_color_picker_preview();
                true
            }
            _ => false,
        }
    }

    pub fn show_magnifier(&self) -> bool {
        if self.is_color_picker_eyedropper() {
            return true;
        }
        if self.color_picker.is_some()
            || self.size_editor.is_some()
            || self.pin_image_bounds.is_some()
            || self.demo_canvas_mode
            || self.record_annot_mode
        {
            return false;
        }
        !matches!(
            self.drag,
            DragMode::Moving { .. }
                | DragMode::Drawing { .. }
                | DragMode::MovingShape { .. }
                | DragMode::ResizingShape { .. }
                | DragMode::MovingMosaicRect { .. }
                | DragMode::ResizingMosaicRect { .. }
                | DragMode::MovingArrow { .. }
                | DragMode::MovingArrowEndpoint { .. }
                | DragMode::BendingArrow
                | DragMode::MovingPolylineVertex { .. }
                | DragMode::BendingPolylineSegment { .. }
                | DragMode::MovingPolyline { .. }
                | DragMode::CreatingTextBox { .. }
                | DragMode::MovingText { .. }
                | DragMode::ResizingText { .. }
                | DragMode::MovingStep { .. }
                | DragMode::MovingWatermark { .. }
                | DragMode::AdjustingCornerRadius
                | DragMode::Sliding(_)
                | DragMode::MovingColorPicker { .. }
                | DragMode::ColorPickerSv
                | DragMode::ColorPickerHue
                | DragMode::ColorPickerAlpha
        ) && self.hovered_action.is_none()
            && self.hovered_top_badge.is_none()
            && !self.corner_radius_popover_open
            && self.toolbar_menu == ToolbarMenu::None
            && self.canvas.active_tool.is_none()
    }

    fn monitor_for(&self, pt: PhysicalPoint) -> Option<&MonitorInfo> {
        self.monitors
            .iter()
            .find(|m| m.bounds.contains(pt))
            .or_else(|| self.monitors.first())
    }

    pub fn current_color(&self) -> Option<Rgba> {
        self.snapshot.pixel_at_global(self.cursor)
    }

    pub fn formatted_color(&self) -> Option<String> {
        let c = self.current_color()?;
        Some(match self.color_format {
            ColorFormat::Hex => c.to_hex(),
            ColorFormat::Rgb => c.to_rgb_string(),
        })
    }

    pub fn toggle_color_format(&mut self) {
        self.color_format = match self.color_format {
            ColorFormat::Hex => ColorFormat::Rgb,
            ColorFormat::Rgb => ColorFormat::Hex,
        };
    }

    pub fn on_right_click(&mut self) -> Option<CaptureOutcome> {
        if self.ocr_overlay.is_active() {
            self.ocr_overlay.reset();
            return None;
        }
        if let Some(picker) = self.color_picker.as_mut() {
            if picker.eyedropper_active {
                picker.eyedropper_active = false;
                return None;
            }
            if picker.format_menu_open {
                picker.format_menu_open = false;
                return None;
            }
            self.cancel_color_picker();
            return None;
        }
        if self.size_editor.is_some() {
            self.cancel_size_editor();
            return None;
        }
        if self.toolbar_menu != ToolbarMenu::None {
            self.toolbar_menu = ToolbarMenu::None;
            return None;
        }
        if self.style_popover != StylePopover::None {
            self.style_popover = StylePopover::None;
            return None;
        }
        if self.canvas.is_editing_text() {
            self.canvas.commit_text();
            return None;
        }
        if self.canvas.is_drawing_polyline() {
            self.canvas.commit_polyline();
            self.drag = DragMode::Idle;
            return None;
        }
        if self.canvas.active_tool.is_some() {
            self.canvas.active_tool = None;
            self.canvas.draft = None;
            self.drag = DragMode::Idle;
            None
        } else if self.pin_image_bounds.is_some() || self.record_annot_mode {
            Some(CaptureOutcome::Cancelled)
        } else if self.selection.is_some() {
            self.selection = None;
            self.clear_qr();
            self.canvas.clear();
            self.drag = DragMode::Idle;
            self.hovered_action = None;
            self.hovered_snap = self.find_snap_rect(self.cursor);
            None
        } else {
            Some(CaptureOutcome::Cancelled)
        }
    }

    pub fn on_double_click(&mut self, pt: PhysicalPoint) -> Option<CaptureOutcome> {
        if self.canvas.is_drawing_polyline() {
            self.canvas.commit_polyline();
            self.drag = DragMode::Idle;
            return None;
        }
        if self.canvas.active_tool.is_some() {
            return None;
        }
        let sel = self.selection?;
        sel.contains(pt).then_some(CaptureOutcome::CopyImage(
            self.pin_image_bounds.unwrap_or(sel),
        ))
    }

    pub fn nudge(&mut self, dx: i32, dy: i32) {
        if self.pin_image_bounds.is_some() {
            return;
        }
        if let Some(sel) = self.selection {
            self.clear_qr();
            self.selection = Some(sel.translated(dx, dy).clamp_within(&self.desktop_bounds()));
        }
    }

    pub fn resize_by(&mut self, dw: i32, dh: i32) {
        if self.pin_image_bounds.is_some() {
            return;
        }
        let Some(sel) = self.selection else {
            return;
        };
        let bounds = self.desktop_bounds();
        let max_w = (bounds.right() - sel.x).max(MIN_SELECTION_PX as i32);
        let max_h = (bounds.bottom() - sel.y).max(MIN_SELECTION_PX as i32);
        let new_w = (sel.width as i32 + dw).clamp(MIN_SELECTION_PX as i32, max_w) as u32;
        let new_h = (sel.height as i32 + dh).clamp(MIN_SELECTION_PX as i32, max_h) as u32;
        self.clear_qr();
        self.selection = Some(PhysicalRect::new(sel.x, sel.y, new_w, new_h));
    }

    pub fn select_all(&mut self) {
        if self.pin_image_bounds.is_some() {
            return;
        }
        self.clear_qr();
        self.selection = Some(self.desktop_bounds());
        self.drag = DragMode::Idle;
    }

    fn target_rect_or_desktop(&self) -> PhysicalRect {
        self.pin_image_bounds
            .or(self.selection)
            .or(self.hovered_snap)
            .unwrap_or_else(|| self.desktop_bounds())
    }

    pub fn confirm_copy(&self) -> Option<CaptureOutcome> {
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::CopyImage(rect))
    }

    pub fn confirm_save(&self) -> Option<CaptureOutcome> {
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::SaveImage(rect))
    }

    pub fn confirm_pin(&self) -> Option<CaptureOutcome> {
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::PinImage(rect))
    }

    pub fn confirm_copy_text(&self) -> Option<CaptureOutcome> {
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::CopyText(rect))
    }

    pub fn confirm_translate(&self) -> Option<CaptureOutcome> {
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::TranslateImage(rect))
    }

    pub fn confirm_long_screenshot(&self) -> Option<CaptureOutcome> {
        if self.pin_image_bounds.is_some() {
            return None;
        }
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::LongScreenshot(rect))
    }

    pub fn confirm_record_screen(&self) -> Option<CaptureOutcome> {
        if self.pin_image_bounds.is_some() {
            return None;
        }
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::RecordScreen(rect))
    }

    pub fn confirm_copy_color(&self) -> Option<CaptureOutcome> {
        self.formatted_color().map(CaptureOutcome::CopyColor)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_demo_session() -> CaptureSession {
        let bounds = PhysicalRect::new(0, 0, 1920, 1080);
        let bgra = vec![0x33u8; 1920 * 1080 * 4];
        let frame = CapturedFrame::new(bounds, bgra).unwrap();
        let monitor = MonitorInfo {
            id: 0,
            name: "PRIMARY".into(),
            bounds,
            dpi: 96,
            is_primary: true,
        };
        let mut session = CaptureSession::new(
            frame,
            vec![monitor],
            Vec::new(),
            PhysicalPoint::new(100, 100),
        );
        session.demo_canvas_mode = true;
        session.selection = Some(bounds);
        session.canvas.active_tool = Some(ToolKind::Pen);
        session
    }

    #[test]
    fn demo_canvas_places_toolbar_at_top_center_and_hides_region_frame() {
        let session = dummy_demo_session();
        assert!(session.region_frame().is_none());
        let bar = session.toolbar_layout().expect("demo toolbar present");
        assert!(bar.bar_rect.y < 60, "toolbar should sit at top of monitor");
        let center_x = bar.bar_rect.x + bar.bar_rect.width as i32 / 2;
        assert!(
            (center_x - 960).abs() <= 2,
            "toolbar should be horizontally centered"
        );
    }

    #[test]
    fn demo_canvas_whiteboard_toggles_background_and_restores_desktop() {
        let mut session = dummy_demo_session();
        assert!(!session.whiteboard_mode);
        assert_eq!(&session.snapshot.bgra[0..4], &[0x33, 0x33, 0x33, 0x33]);

        session.toggle_whiteboard();
        assert!(session.whiteboard_mode);
        assert_eq!(session.demo_bg_epoch, 1);
        assert_eq!(&session.snapshot.bgra[0..4], &[0xFF, 0xFF, 0xFF, 0xFF]);

        session.toggle_whiteboard();
        assert!(!session.whiteboard_mode);
        assert_eq!(session.demo_bg_epoch, 2);
        assert_eq!(&session.snapshot.bgra[0..4], &[0x33, 0x33, 0x33, 0x33]);
    }

    #[test]
    fn record_annot_mode_anchors_style_bar_to_external_bar_and_keeps_selection_on_exit() {
        let bounds = PhysicalRect::new(0, 0, 1920, 1080);
        let sel = PhysicalRect::new(200, 200, 1280, 720);
        let frame = CapturedFrame {
            bounds,
            bgra: Vec::new(),
        };
        let monitor = MonitorInfo {
            id: 0,
            name: "PRIMARY".into(),
            bounds,
            dpi: 96,
            is_primary: true,
        };
        let mut session = CaptureSession::new(
            frame,
            vec![monitor],
            Vec::new(),
            PhysicalPoint::new(400, 400),
        );
        session.record_annot_mode = true;
        session.selection = Some(sel);
        session.canvas.active_tool = Some(ToolKind::Pen);

        assert!(session.region_frame().is_none());
        // 录屏标注按钮已融合进一体双排录屏控制条，不再渲染独立顶部标注工具栏。
        assert!(session.toolbar_layout().is_none());
        assert!(session.style_bar_layout().is_none());

        // 开启样式条后应紧贴一体录屏控制条下方居中锚定。
        let ext_bar = PhysicalRect::new(620, 930, 460, 84);
        session.external_bar_rect = Some(ext_bar);
        session.record_show_style_bar = true;
        let sb = session
            .style_bar_layout()
            .expect("record style bar anchored to external bar");
        assert!(
            sb.bar_rect.y >= ext_bar.bottom() || sb.bar_rect.bottom() <= ext_bar.y,
            "style bar should not overlap external record bar"
        );

        // 先取消激活工具，再右键退出标注态，但仍保留选区与已画标注。
        assert_eq!(session.on_right_click(), None);
        assert!(session.canvas.active_tool.is_none());
        assert_eq!(session.on_right_click(), Some(CaptureOutcome::Cancelled));
        assert_eq!(session.selection, Some(sel));
    }

    #[test]
    fn text_box_auto_wraps_at_selection_edge_and_supports_enter_newline() {
        let mut session = dummy_demo_session();
        session.selection = Some(PhysicalRect::new(100, 100, 320, 300));
        session.canvas.select_tool(ToolKind::Text);
        session.canvas.text_size = 28;

        // 单击选区右侧附近创建文本框，可用宽度受选区右边界约束。
        session.on_left_down(PhysicalPoint::new(260, 160));
        session.on_left_up(PhysicalPoint::new(260, 160));
        let (max_width, initial_box) = {
            let edit_init = session
                .canvas
                .editing_text
                .as_ref()
                .expect("text edit opened");
            assert!(!edit_init.fixed_width);
            assert!(edit_init.max_width <= 160);
            (edit_init.max_width, edit_init.box_rect())
        };

        // 连续输入长文本，超出框选右边界后自动换行并增高，同时宽度不越界。
        for ch in "这是一段很长很长的自动换行测试文本ABCDEFGHIJKLMNOPQRSTUVWXYZ".chars()
        {
            assert!(session.canvas.push_text_char(ch));
        }
        let wrapped_box = session.canvas.editing_text.as_ref().unwrap().box_rect();
        assert!(
            wrapped_box.width <= max_width,
            "wrapped box width {} exceeded max_width {}",
            wrapped_box.width,
            max_width
        );
        assert!(
            wrapped_box.height > initial_box.height + 20,
            "expected wrapped text box height {} > initial {}",
            wrapped_box.height,
            initial_box.height
        );

        // Enter 插入手动换行而非直接提交。
        let before_nl = wrapped_box.height;
        assert!(session.canvas.push_text_char('\n'));
        assert!(session.canvas.editing_text.is_some());
        let after_nl = session
            .canvas
            .editing_text
            .as_ref()
            .unwrap()
            .box_rect()
            .height;
        assert!(after_nl > before_nl);

        // 提交后虚线编辑框消失，仅保留文字图元。
        session.canvas.commit_text();
        assert!(session.canvas.active_text_box().is_none());
        assert_eq!(session.canvas.items.len(), 1);
    }

    #[test]
    fn mode_scoped_secondary_editing_isolates_text_arrow_and_shape() {
        let mut session = dummy_demo_session();
        session.selection = Some(PhysicalRect::new(0, 0, 1200, 800));

        // 1. 放一个矩形、两个箭头、两个文本框。
        session.canvas.select_tool(ToolKind::Shape);
        session.on_left_down(PhysicalPoint::new(50, 50));
        session.on_mouse_move(PhysicalPoint::new(200, 180));
        session.on_left_up(PhysicalPoint::new(200, 180));

        session.canvas.select_tool(ToolKind::Arrow);
        session.on_left_down(PhysicalPoint::new(300, 100));
        session.on_mouse_move(PhysicalPoint::new(500, 100));
        session.on_left_up(PhysicalPoint::new(500, 100));
        assert_eq!(session.drag, DragMode::Idle);

        session.on_left_down(PhysicalPoint::new(300, 220));
        session.on_mouse_move(PhysicalPoint::new(500, 220));
        session.on_left_up(PhysicalPoint::new(500, 220));
        assert_eq!(session.drag, DragMode::Idle);

        session.canvas.select_tool(ToolKind::Text);
        session.canvas.text_size = 26;
        session.canvas.text_bold = false;
        session.canvas.text_italic = false;
        session
            .canvas
            .begin_text_box(PhysicalPoint::new(600, 100), 260, true);
        for ch in "第一行文字\n第二行文字".chars() {
            session.canvas.push_text_char(ch);
        }
        session.canvas.commit_text();

        // 2. 文本模式下点击矩形与箭头，不能选中或移动它们；点击文本框可以选中并拖动二次编辑。
        let shape_before = match &session.canvas.items[0] {
            crate::canvas::Annotation::Shape { rect, .. } => *rect,
            _ => panic!("expected shape"),
        };
        session.on_left_down(PhysicalPoint::new(50, 100));
        session.on_mouse_move(PhysicalPoint::new(100, 150));
        session.on_left_up(PhysicalPoint::new(100, 150));
        // 刚刚拖拽新建了空文本框，先提交（空文本丢弃）。
        session.canvas.commit_text();
        let shape_after = match &session.canvas.items[0] {
            crate::canvas::Annotation::Shape { rect, .. } => *rect,
            _ => panic!("expected shape"),
        };
        assert_eq!(shape_before, shape_after, "Text mode must not move shapes");

        // 点击已有文本框内部 -> 选中并拖动二次编辑。
        session.on_left_down(PhysicalPoint::new(640, 120));
        assert!(matches!(session.drag, DragMode::MovingText { .. }));
        session.on_mouse_move(PhysicalPoint::new(690, 170));
        session.on_left_up(PhysicalPoint::new(690, 170));
        assert_eq!(session.drag, DragMode::Idle);
        let edited = session
            .canvas
            .editing_text
            .as_ref()
            .expect("text selected for re-edit");
        assert_eq!(edited.pos, PhysicalPoint::new(650, 150));

        // 切换粗体/斜体作用于整个文本框（且不偏移坐标），提交后持久化回原图元。
        session.canvas.toggle_text_bold();
        session.canvas.toggle_text_italic();
        let edited_styled = session.canvas.editing_text.as_ref().unwrap();
        assert!(edited_styled.bold && edited_styled.italic);
        assert_eq!(edited_styled.pos, PhysicalPoint::new(650, 150));
        session.canvas.commit_text();
        match &session.canvas.items[3] {
            crate::canvas::Annotation::Text {
                pos,
                bold,
                italic,
                text,
                ..
            } => {
                assert_eq!(*pos, PhysicalPoint::new(650, 150));
                assert!(*bold && *italic);
                assert_eq!(text, "第一行文字\n第二行文字");
            }
            _ => panic!("expected updated text annotation"),
        }

        // 3. 箭头模式下点击第一支箭头可重新选中并拖动，点击文本框不会拖动文本框。
        session.canvas.select_tool(ToolKind::Arrow);
        session.on_left_down(PhysicalPoint::new(400, 100));
        assert!(matches!(session.drag, DragMode::MovingArrow { .. }));
        session.on_mouse_move(PhysicalPoint::new(420, 130));
        session.on_left_up(PhysicalPoint::new(420, 130));
        assert_eq!(
            session.drag,
            DragMode::Idle,
            "mouse up must return drag to Idle"
        );
        match &session.canvas.items[1] {
            crate::canvas::Annotation::Arrow { start, end, .. } => {
                assert_eq!(*start, PhysicalPoint::new(320, 130));
                assert_eq!(*end, PhysicalPoint::new(520, 130));
            }
            _ => panic!("expected moved arrow"),
        }

        // 4. 校验粗体/斜体/描边样式按钮提示文案已配置。
        assert_eq!(StyleWidget::TextBold.tooltip_label(), Some("加粗"));
        assert_eq!(StyleWidget::TextItalic.tooltip_label(), Some("斜体"));
        assert_eq!(StyleWidget::TextOutline.tooltip_label(), Some("文字描边"));
    }

    #[test]
    fn text_bold_and_italic_render_distinctly_for_entire_box() {
        fn render_text_ink(bold: bool, italic: bool) -> (f64, f64, f64) {
            let mut canvas = AnnotationCanvas::default();
            canvas.items.push(crate::canvas::Annotation::Text {
                pos: PhysicalPoint::new(20, 20),
                max_width: 300,
                fixed_width: true,
                text: "测试文字\nAbc123".into(),
                color: Rgba::new(0x00, 0x00, 0x00, 0xFF),
                font_size: 36,
                bold,
                italic,
                outline: false,
            });
            let (w, h) = (360usize, 180usize);
            let mut bgra = vec![0xFFu8; w * h * 4];
            canvas.render_onto(&mut bgra, w, h, PhysicalPoint::new(0, 0), None, None);
            let mut total_ink = 0.0f64;
            let mut top_sum_x = 0.0f64;
            let mut top_w = 0.0f64;
            let mut bot_sum_x = 0.0f64;
            let mut bot_w = 0.0f64;
            for y in 0..h {
                for x in 0..w {
                    let ink = (255.0 - bgra[(y * w + x) * 4] as f64) / 255.0;
                    if ink > 0.05 {
                        total_ink += ink;
                        // 取第一行文字上下半部计算质心横向偏移，验证斜体向右倾斜。
                        if (26..42).contains(&y) {
                            top_sum_x += x as f64 * ink;
                            top_w += ink;
                        } else if (48..64).contains(&y) {
                            bot_sum_x += x as f64 * ink;
                            bot_w += ink;
                        }
                    }
                }
            }
            let top_cx = if top_w > 0.0 { top_sum_x / top_w } else { 0.0 };
            let bot_cx = if bot_w > 0.0 { bot_sum_x / bot_w } else { 0.0 };
            (total_ink, top_cx, bot_cx)
        }

        let (norm_ink, norm_top, norm_bot) = render_text_ink(false, false);
        let (bold_ink, _, _) = render_text_ink(true, false);
        let (_, ital_top, ital_bot) = render_text_ink(false, true);

        assert!(
            bold_ink > norm_ink * 1.15,
            "bold ink ({bold_ink:.1}) should be visibly heavier than normal ({norm_ink:.1})"
        );
        let norm_slant = norm_top - norm_bot;
        let ital_slant = ital_top - ital_bot;
        assert!(
            ital_slant > norm_slant + 2.0,
            "italic top-vs-bottom x shift ({ital_slant:.2}) should lean right vs normal ({norm_slant:.2})"
        );

        // 同时验证 Parley + Swash 软件光栅化路径的粗体与斜体。
        let (m_norm, _, _, _, _) = crate::text::rasterize_text_mask_wrapped(
            "测试Abc",
            36,
            false,
            false,
            Some(280.0),
            false,
        )
        .unwrap();
        let (m_bold, _, _, _, _) = crate::text::rasterize_text_mask_wrapped(
            "测试Abc",
            36,
            true,
            false,
            Some(280.0),
            false,
        )
        .unwrap();
        let (m_ital, iw, ih, _, _) = crate::text::rasterize_text_mask_wrapped(
            "测试Abc",
            36,
            false,
            true,
            Some(280.0),
            false,
        )
        .unwrap();
        let sum_norm: u64 = m_norm.iter().map(|&v| v as u64).sum();
        let sum_bold: u64 = m_bold.iter().map(|&v| v as u64).sum();
        assert!(
            sum_bold > sum_norm * 115 / 100,
            "Parley bold ink ({sum_bold}) should exceed normal ({sum_norm})"
        );
        assert!(
            iw > 0 && ih > 0 && m_ital != m_norm,
            "Parley italic mask should differ from normal"
        );
    }
}
