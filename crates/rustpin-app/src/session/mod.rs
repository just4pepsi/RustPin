//! 截图会话交互状态机模块（与 Win32 窗口完全解耦）。
//!
//! 职责划分：
//! - mod.rs：在全局物理像素坐标系下维护选区框选、窗口/UI 元素吸附层级、拖拽状态机、
//!   标注样式持久化恢复/导出以及键盘与滚轮快捷键响应；
//! - [layout]：负责 DPI 自适应的主工具栏、下拉菜单、各工具专属二级样式条与
//!   悬浮滑块/下拉弹层的动态布局、命中检测及点击触发。

mod layout;
mod ocr_overlay;

pub use ocr_overlay::{OcrChipAction, OcrOverlayMode, OcrOverlayState};
use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalPoint, PhysicalRect, Rgba};
use rustpin_platform::SnapWindow;

use crate::canvas::{
    AnnotationCanvas, ArrowStyle, LineStyle, MosaicEffect, ShapeKind, StepFormat, StrokeMode,
    ToolKind,
};
use crate::color_picker::{ColorPickerState, PickerFocus, PickerHit};
use crate::config::AnnotationPrefs;
use crate::size_editor::{SizeEditorHit, SizeEditorState};

const HANDLE_HIT_RADIUS: i32 = 8;
const MIN_SELECTION_PX: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorFormat {
    Hex,
    Rgb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

impl ResizeHandle {
    pub const ALL: [Self; 8] = [
        Self::TopLeft,
        Self::Top,
        Self::TopRight,
        Self::Right,
        Self::BottomRight,
        Self::Bottom,
        Self::BottomLeft,
        Self::Left,
    ];

    pub fn position_on(&self, r: PhysicalRect) -> PhysicalPoint {
        let mid_x = r.x + (r.width as i32) / 2;
        let mid_y = r.y + (r.height as i32) / 2;
        match self {
            Self::TopLeft => PhysicalPoint::new(r.x, r.y),
            Self::Top => PhysicalPoint::new(mid_x, r.y),
            Self::TopRight => PhysicalPoint::new(r.right(), r.y),
            Self::Right => PhysicalPoint::new(r.right(), mid_y),
            Self::BottomRight => PhysicalPoint::new(r.right(), r.bottom()),
            Self::Bottom => PhysicalPoint::new(mid_x, r.bottom()),
            Self::BottomLeft => PhysicalPoint::new(r.x, r.bottom()),
            Self::Left => PhysicalPoint::new(r.x, mid_y),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitTarget {
    Outside,
    Inside,
    Handle(ResizeHandle),
}

/// 选区顶部尺寸条上的可交互按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopBadgeButton {
    Size,
    CornerRadius,
    Refresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliderTarget {
    MainSize,
    CornerRadius,
    MosaicStrength,
    WatermarkOpacity,
    WatermarkSpacing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeHit {
    CornerRadius,
    Handle(ResizeHandle),
    Inside,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrowHit {
    Start,
    End,
    CurveControl,
    Shaft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolylineHit {
    Vertex(usize),
    CurveControl(usize),
    Segment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragMode {
    Idle,
    Creating {
        anchor: PhysicalPoint,
        snap_candidate: Option<PhysicalRect>,
    },
    Moving {
        origin: PhysicalRect,
        grab: PhysicalPoint,
    },
    Resizing {
        handle: ResizeHandle,
        origin: PhysicalRect,
    },
    Drawing {
        anchor: PhysicalPoint,
    },
    MovingShape {
        origin: PhysicalRect,
        grab: PhysicalPoint,
    },
    ResizingShape {
        handle: ResizeHandle,
        origin: PhysicalRect,
    },
    MovingMosaicRect {
        origin: PhysicalRect,
        grab: PhysicalPoint,
    },
    ResizingMosaicRect {
        handle: ResizeHandle,
        origin: PhysicalRect,
    },
    MovingArrow {
        origin_start: PhysicalPoint,
        origin_end: PhysicalPoint,
        origin_control: Option<PhysicalPoint>,
        grab: PhysicalPoint,
    },
    MovingArrowEndpoint {
        is_end: bool,
        origin_start: PhysicalPoint,
        origin_end: PhysicalPoint,
        origin_control: Option<PhysicalPoint>,
    },
    BendingArrow,
    MovingPolylineVertex {
        index: usize,
    },
    BendingPolylineSegment {
        seg_index: usize,
    },
    MovingPolyline {
        grab: PhysicalPoint,
    },
    MovingWatermark {
        origin_offset: (i32, i32),
        grab: PhysicalPoint,
    },
    AdjustingCornerRadius,
    AdjustingSelectionCornerRadius,
    Sliding(SliderTarget),
    MovingColorPicker {
        origin: PhysicalPoint,
        grab: PhysicalPoint,
    },
    ColorPickerSv,
    ColorPickerHue,
    ColorPickerAlpha,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarMenu {
    None,
    ArrowGroup,
    TextGroup,
    Qr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarAction {
    Tool(ToolKind),
    ToggleArrowMenu,
    ToggleTextMenu,
    SelectArrowGroupTool(ToolKind),
    SelectTextGroupTool(ToolKind),
    Undo,
    LongScreenshot,
    RecordScreen,
    CopyText,
    Translate,
    QrCode,
    QrCopy,
    QrOpenUrl,
    QrPrev,
    QrNext,
    Pin,
    Save,
    Copy,
    Cancel,
}

impl ToolbarAction {
    pub const ALL: [Self; 16] = [
        Self::Tool(ToolKind::Shape),
        Self::Tool(ToolKind::Pen),
        Self::Tool(ToolKind::Arrow),
        Self::Tool(ToolKind::Text),
        Self::Tool(ToolKind::Step),
        Self::Tool(ToolKind::Mosaic),
        Self::Tool(ToolKind::Eraser),
        Self::Undo,
        Self::LongScreenshot,
        Self::RecordScreen,
        Self::CopyText,
        Self::Translate,
        Self::Pin,
        Self::Save,
        Self::Cancel,
        Self::Copy,
    ];

    pub const fn tooltip_parts(&self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Tool(ToolKind::Shape) => ("形状", &[]),
            Self::Tool(ToolKind::Pen) => ("画笔", &[]),
            Self::Tool(ToolKind::Arrow) => ("箭头", &["Shift", "3"]),
            Self::Tool(ToolKind::Polyline) => ("折线", &["Shift", "2"]),
            Self::Tool(ToolKind::Text) => ("文本", &["Shift", "8"]),
            Self::Tool(ToolKind::Watermark) => ("水印", &["Shift", "-"]),
            Self::Tool(ToolKind::Step) => ("序列号", &[]),
            Self::Tool(ToolKind::Mosaic) => ("马赛克", &[]),
            Self::Tool(ToolKind::Eraser) => ("橡皮擦", &[]),
            Self::ToggleArrowMenu => ("切换箭头 / 折线", &[]),
            Self::ToggleTextMenu => ("切换文本 / 水印", &[]),
            Self::SelectArrowGroupTool(_) | Self::SelectTextGroupTool(_) => ("", &[]),
            Self::Undo => ("撤销", &["Ctrl", "Z"]),
            Self::LongScreenshot => ("长截图", &["L"]),
            Self::RecordScreen => ("录屏", &["G"]),
            Self::CopyText => ("复制识别文字", &["Ctrl", "C"]),
            Self::Translate => ("翻译 / 贴字", &["T"]),
            Self::QrCode => ("识别到二维码", &[]),
            Self::QrCopy | Self::QrOpenUrl | Self::QrPrev | Self::QrNext => ("", &[]),
            Self::Pin => ("贴图", &["F2"]),
            Self::Save => ("保存", &["Ctrl", "S"]),
            Self::Cancel => ("取消", &["Esc"]),
            Self::Copy => ("复制", &["Enter"]),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolbarButton {
    pub action: ToolbarAction,
    pub rect: PhysicalRect,
}

pub struct ToolbarLayout {
    pub bar_rect: PhysicalRect,
    pub buttons: [ToolbarButton; 16],
    pub qr_button: Option<PhysicalRect>,
    pub arrow_chevron_rect: PhysicalRect,
    pub text_chevron_rect: PhysicalRect,
    pub dividers: [i32; 2],
}

pub struct ToolbarMenuLayout {
    pub kind: ToolbarMenu,
    pub rect: PhysicalRect,
    pub items: [(ToolKind, &'static str, &'static str, PhysicalRect); 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StylePopover {
    None,
    LineStyle,
    ArrowStyle,
    StepFormat,
    MosaicEffect,
    Slider(SliderTarget),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleWidget {
    ShapeRect,
    ShapeEllipse,
    ShapeFill,
    LineStylePill,
    ArrowStylePill,
    ThicknessBtn,
    CornerRadiusBtn,
    TextBold,
    TextItalic,
    TextOutline,
    FontSizeBtn,
    WatermarkTextPill,
    WatermarkOpacityBtn,
    WatermarkAnglePill,
    WatermarkSpacingBtn,
    StepPreview,
    StepInc,
    StepDec,
    StepFormatPill,
    StepSizeBtn,
    MosaicModeRect,
    MosaicModeBrush,
    EraserModeRect,
    EraserModeBrush,
    MosaicEffectPill,
    InlineMosaicSlider,
    ClearAllBtn,
    ActiveSwatch,
    ColorSwatch(usize),
}

#[derive(Debug, Clone, Copy)]
pub struct StyleItem {
    pub widget: StyleWidget,
    pub rect: PhysicalRect,
}

pub struct StyleBarLayout {
    pub bar_rect: PhysicalRect,
    pub items: Vec<StyleItem>,
    pub dividers: Vec<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleAction {
    Widget(StyleWidget),
    SelectLineStyle(LineStyle),
    SelectArrowStyle(ArrowStyle),
    SelectStepFormat(StepFormat),
    SelectMosaicEffect(MosaicEffect),
    SetCornerRadius(u32),
    SetCornerRadiusFull,
    DragSlider(SliderTarget),
}

pub enum PopupLayout {
    LineStyles {
        rect: PhysicalRect,
        items: [(LineStyle, PhysicalRect); 5],
    },
    ArrowStyles {
        rect: PhysicalRect,
        items: [(ArrowStyle, PhysicalRect); 7],
    },
    StepFormats {
        rect: PhysicalRect,
        items: [(StepFormat, PhysicalRect); 5],
    },
    MosaicEffects {
        rect: PhysicalRect,
        items: [(MosaicEffect, PhysicalRect); 2],
    },
    Slider {
        target: SliderTarget,
        rect: PhysicalRect,
        anchor_x: i32,
        anchor_above: bool,
        label_rect: PhysicalRect,
        track_rect: PhysicalRect,
        value_rect: PhysicalRect,
        presets: Vec<(&'static str, Option<u32>, PhysicalRect)>,
        hint_rect: PhysicalRect,
        title: &'static str,
        min: u32,
        max: u32,
        value: u32,
    },
}

/// 工具栏二维码图标点击后弹出的紧凑悬浮卡片布局。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMenuLayout {
    pub rect: PhysicalRect,
    pub header_rect: Option<PhysicalRect>,
    pub prev_rect: Option<PhysicalRect>,
    pub count_rect: Option<PhysicalRect>,
    pub next_rect: Option<PhysicalRect>,
    pub preview_box: PhysicalRect,
    pub preview_text: PhysicalRect,
    pub copy_rect: PhysicalRect,
    pub open_rect: Option<PhysicalRect>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureOutcome {
    CopyImage(PhysicalRect),
    SaveImage(PhysicalRect),
    PinImage(PhysicalRect),
    CopyText(PhysicalRect),
    TranslateImage(PhysicalRect),
    LongScreenshot(PhysicalRect),
    RecordScreen(PhysicalRect),
    CopyColor(String),
    OpenHistory,
    Cancelled,
}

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

/// 选区尺寸内联编辑条左键点击结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeEditorClickResult {
    /// 点击已聚焦输入框内部落光标并开始拖拽选字（调用方应 `SetCapture`）。
    DragText,
    /// 点击未聚焦输入框（全选）或空白面板体，无选区提交。
    Handled,
    /// 点击确认按钮或面板外部，已提交并关闭编辑条；`changed` 表示选区相较打开前发生变更。
    Confirmed { changed: bool },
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
        self.selection
            .map(|rect| (rect, self.pin_image_bounds.is_none()))
            .or_else(|| self.hovered_snap.map(|rect| (rect, false)))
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

    /// 一键框选直拷模式下，一旦选区确定立即产出复制结果（不展示工具栏与样式条）。
    pub fn finish_quick_copy_if_ready(&self) -> Option<CaptureOutcome> {
        if self.quick_copy_mode {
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

    pub fn hit_test(&self, pt: PhysicalPoint) -> HitTarget {
        let Some(sel) = self.selection else {
            return HitTarget::Outside;
        };

        if self.pin_image_bounds.is_none() {
            for handle in ResizeHandle::ALL {
                let hp = handle.position_on(sel);
                if (pt.x - hp.x).abs() <= HANDLE_HIT_RADIUS
                    && (pt.y - hp.y).abs() <= HANDLE_HIT_RADIUS
                {
                    return HitTarget::Handle(handle);
                }
            }
        }

        if sel.contains(pt) {
            HitTarget::Inside
        } else {
            HitTarget::Outside
        }
    }

    /// 统一处理滚轮交互：未框选时切换吸附层级；悬停圆角滑块时调圆角；其余情况调画笔/边框粗细。
    pub fn handle_wheel(&mut self, delta: i32) -> bool {
        if self.color_picker.is_some() {
            return self.color_picker_wheel(delta);
        }
        if let Some(ed) = self.size_editor.as_mut() {
            let target_field = match ed.hovered {
                Some(SizeEditorHit::Field(field)) => Some(field),
                _ => Some(ed.focus),
            };
            if let Some(field) = target_field {
                ed.focus = field;
                if ed.step_focused(delta) {
                    self.sync_size_editor_preview();
                    return true;
                }
            }
            return false;
        }
        if self.selection.is_none() {
            return self.cycle_snap_level(delta);
        }
        if self.style_popover == StylePopover::Slider(SliderTarget::CornerRadius)
            || self.hovered_style == Some(StyleWidget::CornerRadiusBtn)
        {
            return self.canvas.adjust_corner_radius(delta);
        }
        if self.style_popover == StylePopover::Slider(SliderTarget::WatermarkOpacity)
            || self.hovered_style == Some(StyleWidget::WatermarkOpacityBtn)
        {
            let next = (self.canvas.watermark_opacity as i32 + delta * 5).clamp(5, 100) as u32;
            let changed = next as u8 != self.canvas.watermark_opacity;
            if changed {
                self.canvas.set_watermark_opacity(next);
            }
            return changed;
        }
        if self.style_popover == StylePopover::Slider(SliderTarget::WatermarkSpacing)
            || self.hovered_style == Some(StyleWidget::WatermarkSpacingBtn)
        {
            let next = (self.canvas.watermark_spacing as i32 + delta * 12).clamp(36, 240) as u32;
            let changed = next != self.canvas.watermark_spacing;
            if changed {
                self.canvas.set_watermark_spacing(next);
            }
            return changed;
        }
        self.canvas.adjust_thickness(delta)
    }

    /// 返回当前截图选区右上角内侧的可拖动圆角控点坐标（与矩形标注圆角控点视觉一致）。
    pub fn selection_corner_handle(&self) -> Option<PhysicalPoint> {
        if self.quick_copy_mode
            || self.pin_image_bounds.is_some()
            || self.canvas.active_tool.is_some()
            || self.size_editor.is_some()
            || self.color_picker.is_some()
            || self.ocr_overlay.is_active()
        {
            return None;
        }
        let sel = self.selection?;
        if sel.width < 32 || sel.height < 32 {
            return None;
        }
        let scale = self
            .monitor_for(PhysicalPoint::new(sel.x, sel.y))
            .map(|m| m.scale_factor().clamp(1.0, 3.0))
            .unwrap_or(1.0);
        let max_r = (sel.width.min(sel.height) as f32 * 0.5).max(1.0);
        let eff_r = (self.capture_corner_radius as f32 * 2.0).min(max_r);
        let min_inset = (13.0 * scale).min(sel.width as f32 * 0.35);
        let hx = (sel.right() as f32 - eff_r.max(min_inset))
            .max(sel.x as f32 + sel.width as f32 * 0.5)
            .round() as i32;
        let hy = (sel.y as f32 + (13.0 * scale).min(sel.height as f32 * 0.35)).round() as i32;
        Some(PhysicalPoint::new(hx, hy))
    }

    /// 命中检测截图选区右上角的圆角拖拽控点。
    pub fn hit_selection_corner_handle(&self, pt: PhysicalPoint) -> bool {
        let Some(cp) = self.selection_corner_handle() else {
            return false;
        };
        let dx = pt.x - cp.x;
        let dy = pt.y - cp.y;
        dx * dx + dy * dy <= 10 * 10
    }

    /// 返回当前活动矩形右上角内侧的画布圆角拖拽控点坐标（矩形过小时不显示）。
    pub fn active_shape_corner_handle(&self) -> Option<PhysicalPoint> {
        let (kind, rect, corner_radius) = self.canvas.active_shape()?;
        if kind != ShapeKind::Rect || rect.width < 32 || rect.height < 32 {
            return None;
        }
        let scale = self
            .monitor_for(PhysicalPoint::new(rect.x, rect.y))
            .map(|m| m.scale_factor().clamp(1.0, 3.0))
            .unwrap_or(1.0);
        let max_r = (rect.width.min(rect.height) as f32 * 0.5).max(1.0);
        let eff_r = corner_radius.min(max_r);
        let min_inset = (13.0 * scale).min(rect.width as f32 * 0.35);
        let hx = (rect.right() as f32 - eff_r.max(min_inset))
            .max(rect.x as f32 + rect.width as f32 * 0.5)
            .round() as i32;
        let hy = (rect.y as f32 + (13.0 * scale).min(rect.height as f32 * 0.35)).round() as i32;
        Some(PhysicalPoint::new(hx, hy))
    }

    /// 命中检测当前活动图形的圆角控点、8 方向缩放控点或图形内部移动区域。
    pub fn hit_active_shape(&self, pt: PhysicalPoint) -> Option<ShapeHit> {
        if self.pin_image_bounds.is_some() && self.hit_test(pt) == HitTarget::Outside {
            return None;
        }
        let (_, rect, _) = self.canvas.active_shape()?;
        if let Some(cp) = self.active_shape_corner_handle() {
            let dx = pt.x - cp.x;
            let dy = pt.y - cp.y;
            if dx * dx + dy * dy <= 10 * 10 {
                return Some(ShapeHit::CornerRadius);
            }
        }
        for handle in ResizeHandle::ALL {
            let hp = handle.position_on(rect);
            if (pt.x - hp.x).abs() <= HANDLE_HIT_RADIUS && (pt.y - hp.y).abs() <= HANDLE_HIT_RADIUS
            {
                return Some(ShapeHit::Handle(handle));
            }
        }
        rect.contains(pt).then_some(ShapeHit::Inside)
    }

    /// 命中检测当前活动框选马赛克的 8 方向缩放控点或矩形内部移动区域。
    pub fn hit_active_mosaic_rect(&self, pt: PhysicalPoint) -> Option<ShapeHit> {
        if self.pin_image_bounds.is_some() && self.hit_test(pt) == HitTarget::Outside {
            return None;
        }
        let rect = self.canvas.active_mosaic_rect()?;
        for handle in ResizeHandle::ALL {
            let hp = handle.position_on(rect);
            if (pt.x - hp.x).abs() <= HANDLE_HIT_RADIUS && (pt.y - hp.y).abs() <= HANDLE_HIT_RADIUS
            {
                return Some(ShapeHit::Handle(handle));
            }
        }
        rect.contains(pt).then_some(ShapeHit::Inside)
    }

    /// 命中检测当前活动箭头的起点、终点、中点曲线控点或箭身主体。
    pub fn hit_active_arrow(&self, pt: PhysicalPoint) -> Option<ArrowHit> {
        if self.pin_image_bounds.is_some() && self.hit_test(pt) == HitTarget::Outside {
            return None;
        }
        let (start, end, control) = self.canvas.active_arrow()?;
        if (pt.x - start.x).abs() <= HANDLE_HIT_RADIUS
            && (pt.y - start.y).abs() <= HANDLE_HIT_RADIUS
        {
            return Some(ArrowHit::Start);
        }
        if (pt.x - end.x).abs() <= HANDLE_HIT_RADIUS && (pt.y - end.y).abs() <= HANDLE_HIT_RADIUS {
            return Some(ArrowHit::End);
        }
        let mid = crate::canvas::quad_bezier_midpoint(start, control, end);
        let dx = pt.x - mid.x;
        let dy = pt.y - mid.y;
        if dx * dx + dy * dy <= 10 * 10 {
            return Some(ArrowHit::CurveControl);
        }
        let tol = (self.canvas.thickness * 0.5 + 8.0).max(10.0);
        if crate::canvas::dist_to_quad_bezier(pt, start, control, end) <= tol {
            return Some(ArrowHit::Shaft);
        }
        None
    }

    /// 命中检测当前活动折线的顶点控点、线段中点弯曲控点或线段主体（供二次拖拽微调折点/拉弯/整体移动）。
    pub fn hit_active_polyline(&self, pt: PhysicalPoint) -> Option<PolylineHit> {
        if self.pin_image_bounds.is_some() && self.hit_test(pt) == HitTarget::Outside {
            return None;
        }
        let (pts, controls) = self.canvas.active_polyline_with_controls()?;
        for (i, &v) in pts.iter().enumerate() {
            if (pt.x - v.x).abs() <= HANDLE_HIT_RADIUS && (pt.y - v.y).abs() <= HANDLE_HIT_RADIUS {
                return Some(PolylineHit::Vertex(i));
            }
        }
        for (seg_idx, w) in pts.windows(2).enumerate() {
            let ctrl = controls.get(seg_idx).copied().flatten();
            let mid = crate::canvas::quad_bezier_midpoint(w[0], ctrl, w[1]);
            let dx = pt.x - mid.x;
            let dy = pt.y - mid.y;
            if dx * dx + dy * dy <= 10 * 10 {
                return Some(PolylineHit::CurveControl(seg_idx));
            }
        }
        let tol = (self.canvas.thickness * 0.5 + 6.0).max(9.0);
        for (seg_idx, w) in pts.windows(2).enumerate() {
            let ctrl = controls.get(seg_idx).copied().flatten();
            if crate::canvas::dist_to_quad_bezier(pt, w[0], ctrl, w[1]) <= tol {
                return Some(PolylineHit::Segment);
            }
        }
        None
    }

    pub fn on_left_down(&mut self, pt: PhysicalPoint) {
        self.cursor = pt;
        self.toolbar_menu = ToolbarMenu::None;
        if self.pin_image_bounds.is_some() && self.hit_test(pt) == HitTarget::Outside {
            return;
        }
        if self.hit_selection_corner_handle(pt) {
            self.drag = DragMode::AdjustingSelectionCornerRadius;
            return;
        }
        if self.canvas.active_tool == Some(ToolKind::Shape) {
            if let Some((_, shape_rect, _)) = self.canvas.active_shape() {
                if let Some(hit) = self.hit_active_shape(pt) {
                    match hit {
                        ShapeHit::CornerRadius => {
                            self.drag = DragMode::AdjustingCornerRadius;
                        }
                        ShapeHit::Handle(handle) => {
                            self.drag = DragMode::ResizingShape {
                                handle,
                                origin: shape_rect,
                            };
                        }
                        ShapeHit::Inside => {
                            self.drag = DragMode::MovingShape {
                                origin: shape_rect,
                                grab: pt,
                            };
                        }
                    }
                    return;
                }
            }
            if let Some(shape_rect) = self.canvas.select_shape_at(pt) {
                self.drag = DragMode::MovingShape {
                    origin: shape_rect,
                    grab: pt,
                };
                return;
            }
        }
        if self.canvas.active_tool == Some(ToolKind::Arrow) {
            if let Some((start, end, control)) = self.canvas.active_arrow() {
                if let Some(hit) = self.hit_active_arrow(pt) {
                    match hit {
                        ArrowHit::Start => {
                            self.drag = DragMode::MovingArrowEndpoint {
                                is_end: false,
                                origin_start: start,
                                origin_end: end,
                                origin_control: control,
                            };
                        }
                        ArrowHit::End => {
                            self.drag = DragMode::MovingArrowEndpoint {
                                is_end: true,
                                origin_start: start,
                                origin_end: end,
                                origin_control: control,
                            };
                        }
                        ArrowHit::CurveControl => {
                            self.drag = DragMode::BendingArrow;
                        }
                        ArrowHit::Shaft => {
                            self.drag = DragMode::MovingArrow {
                                origin_start: start,
                                origin_end: end,
                                origin_control: control,
                                grab: pt,
                            };
                        }
                    }
                    return;
                }
            }
            if let Some((start, end, control)) = self.canvas.select_arrow_at(pt) {
                self.drag = DragMode::MovingArrow {
                    origin_start: start,
                    origin_end: end,
                    origin_control: control,
                    grab: pt,
                };
                return;
            }
        }
        if self.canvas.active_tool == Some(ToolKind::Mosaic)
            && self.canvas.mosaic_mode == StrokeMode::Rect
        {
            if let Some(mosaic_rect) = self.canvas.active_mosaic_rect() {
                if let Some(hit) = self.hit_active_mosaic_rect(pt) {
                    match hit {
                        ShapeHit::Handle(handle) => {
                            self.drag = DragMode::ResizingMosaicRect {
                                handle,
                                origin: mosaic_rect,
                            };
                        }
                        ShapeHit::Inside | ShapeHit::CornerRadius => {
                            self.drag = DragMode::MovingMosaicRect {
                                origin: mosaic_rect,
                                grab: pt,
                            };
                        }
                    }
                    return;
                }
            }
            if let Some(mosaic_rect) = self.canvas.select_mosaic_rect_at(pt) {
                self.drag = DragMode::MovingMosaicRect {
                    origin: mosaic_rect,
                    grab: pt,
                };
                return;
            }
        }
        if self.canvas.active_tool == Some(ToolKind::Polyline) && !self.canvas.is_drawing_polyline()
        {
            if let Some(hit) = self.hit_active_polyline(pt) {
                match hit {
                    PolylineHit::Vertex(index) => {
                        self.drag = DragMode::MovingPolylineVertex { index };
                    }
                    PolylineHit::CurveControl(seg_index) => {
                        self.drag = DragMode::BendingPolylineSegment { seg_index };
                    }
                    PolylineHit::Segment => {
                        if let Some((pts, ctrls)) = self.canvas.active_polyline_with_controls() {
                            self.polyline_drag_origin = pts.to_vec();
                            self.polyline_drag_controls = ctrls.to_vec();
                            self.drag = DragMode::MovingPolyline { grab: pt };
                        }
                    }
                }
                return;
            }
            if self.canvas.select_polyline_at(pt) {
                if let Some((pts, ctrls)) = self.canvas.active_polyline_with_controls() {
                    self.polyline_drag_origin = pts.to_vec();
                    self.polyline_drag_controls = ctrls.to_vec();
                    self.drag = DragMode::MovingPolyline { grab: pt };
                }
                return;
            }
        }

        match self.hit_test(pt) {
            HitTarget::Handle(handle) => {
                if let Some(origin) = self.selection {
                    self.clear_qr();
                    self.drag = DragMode::Resizing { handle, origin };
                }
            }
            HitTarget::Inside => {
                if self.canvas.active_tool == Some(ToolKind::Watermark) {
                    self.canvas.commit_text();
                    self.canvas.ensure_watermark();
                    self.drag = DragMode::MovingWatermark {
                        origin_offset: self.canvas.current_watermark_offset(),
                        grab: pt,
                    };
                } else if self.canvas.active_tool == Some(ToolKind::Polyline) {
                    self.canvas.click_polyline_point(pt, self.shift_down);
                    self.drag = DragMode::Drawing { anchor: pt };
                } else if self.canvas.active_tool.is_some() {
                    self.canvas.begin_draw(pt);
                    self.drag = DragMode::Drawing { anchor: pt };
                } else if self.pin_image_bounds.is_none() {
                    if let Some(origin) = self.selection {
                        self.clear_qr();
                        self.drag = DragMode::Moving { origin, grab: pt };
                    }
                }
            }
            HitTarget::Outside => {
                if self.canvas.is_drawing_polyline() {
                    self.canvas.commit_polyline();
                    return;
                }
                let snap_candidate = if self.selection.is_none() {
                    self.hovered_snap.or_else(|| self.find_snap_rect(pt))
                } else {
                    None
                };
                self.clear_qr();
                self.selection = None;
                self.hovered_snap = snap_candidate;
                self.drag = DragMode::Creating {
                    anchor: pt,
                    snap_candidate,
                };
            }
        }
    }

    pub fn on_mouse_move(&mut self, pt: PhysicalPoint) {
        self.cursor = pt;
        let bounds = self.desktop_bounds();

        match self.drag {
            DragMode::Idle => {
                if let Some(picker) = self.color_picker.as_mut() {
                    if !picker.eyedropper_active {
                        picker.hovered = picker.hit_test(pt);
                    }
                    return;
                }
                if let Some(ed) = self.size_editor.as_mut() {
                    if ed.dragging_text {
                        let _ = ed.on_mouse_drag(pt);
                    } else {
                        ed.hovered = ed.hit_test(pt);
                    }
                    return;
                }
                if self.selection.is_none() {
                    self.snap_level = 0;
                    self.hovered_snap = self.find_snap_rect(pt);
                    self.hovered_action = None;
                    self.hovered_style = None;
                    self.hovered_top_badge = None;
                    self.hovered_selection_corner = false;
                    self.refresh_tooltip_visible = false;
                    self.hovered_size_badge = false;
                } else {
                    self.hovered_snap = None;
                    self.hovered_action = self.hit_toolbar(pt);
                    self.hovered_top_badge = self.hit_top_badge(pt).map(|(b, _)| b);
                    self.hovered_selection_corner = self.hit_selection_corner_handle(pt);
                    if self.hovered_top_badge != Some(TopBadgeButton::Refresh) {
                        self.refresh_tooltip_visible = false;
                    }
                    self.hovered_size_badge = self.hovered_top_badge == Some(TopBadgeButton::Size);
                    self.update_style_hover(pt);
                    if self.canvas.is_drawing_polyline() {
                        let clamp = self.selection.unwrap_or(bounds);
                        let clamped = PhysicalPoint::new(
                            pt.x.clamp(clamp.x, clamp.right() - 1),
                            pt.y.clamp(clamp.y, clamp.bottom() - 1),
                        );
                        self.canvas
                            .update_polyline_preview(clamped, self.shift_down);
                    }
                }
            }
            DragMode::Creating { anchor, .. } => {
                if (pt.x - anchor.x).abs() >= 3 || (pt.y - anchor.y).abs() >= 3 {
                    self.hovered_snap = None;
                    let raw = PhysicalRect::from_points(anchor, pt);
                    self.selection = raw.intersect(&bounds);
                }
            }
            DragMode::Moving { origin, grab } => {
                let moved = origin.translated(pt.x - grab.x, pt.y - grab.y);
                self.selection = Some(moved.clamp_within(&bounds));
            }
            DragMode::Resizing { handle, origin } => {
                let resized = resize_rect(origin, handle, pt);
                self.selection = resized.intersect(&bounds);
            }
            DragMode::Drawing { anchor } => {
                if self.canvas.active_tool == Some(ToolKind::Polyline) {
                    let clamp = self.selection.unwrap_or(bounds);
                    let clamped = PhysicalPoint::new(
                        pt.x.clamp(clamp.x, clamp.right() - 1),
                        pt.y.clamp(clamp.y, clamp.bottom() - 1),
                    );
                    self.canvas
                        .update_polyline_preview(clamped, self.shift_down);
                } else {
                    let target = if let Some(view) =
                        self.selection.filter(|_| self.pin_image_bounds.is_some())
                    {
                        PhysicalPoint::new(
                            pt.x.clamp(view.x, view.right() - 1),
                            pt.y.clamp(view.y, view.bottom() - 1),
                        )
                    } else {
                        pt
                    };
                    self.canvas.update_draw(anchor, target);
                }
            }
            DragMode::MovingShape { origin, grab } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                let moved = origin
                    .translated(pt.x - grab.x, pt.y - grab.y)
                    .clamp_within(&clamp_bounds);
                self.canvas.update_active_shape_rect(moved);
            }
            DragMode::ResizingShape { handle, origin } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                if let Some(resized) = resize_rect(origin, handle, pt).intersect(&clamp_bounds) {
                    if resized.width >= 8 && resized.height >= 8 {
                        self.canvas.update_active_shape_rect(resized);
                    }
                }
            }
            DragMode::MovingMosaicRect { origin, grab } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                let moved = origin
                    .translated(pt.x - grab.x, pt.y - grab.y)
                    .clamp_within(&clamp_bounds);
                self.canvas.update_active_mosaic_rect(moved);
            }
            DragMode::ResizingMosaicRect { handle, origin } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                if let Some(resized) = resize_rect(origin, handle, pt).intersect(&clamp_bounds) {
                    if resized.width >= 8 && resized.height >= 8 {
                        self.canvas.update_active_mosaic_rect(resized);
                    }
                }
            }
            DragMode::MovingArrow {
                origin_start,
                origin_end,
                origin_control,
                grab,
            } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                let min_x = origin_start.x.min(origin_end.x);
                let max_x = origin_start.x.max(origin_end.x);
                let min_y = origin_start.y.min(origin_end.y);
                let max_y = origin_start.y.max(origin_end.y);
                let dx = (pt.x - grab.x)
                    .clamp(clamp_bounds.x - min_x, (clamp_bounds.right() - 1) - max_x);
                let dy = (pt.y - grab.y)
                    .clamp(clamp_bounds.y - min_y, (clamp_bounds.bottom() - 1) - max_y);
                let next_start = PhysicalPoint::new(origin_start.x + dx, origin_start.y + dy);
                let next_end = PhysicalPoint::new(origin_end.x + dx, origin_end.y + dy);
                let next_ctrl = origin_control.map(|c| PhysicalPoint::new(c.x + dx, c.y + dy));
                self.canvas
                    .update_active_arrow(next_start, next_end, next_ctrl);
            }
            DragMode::MovingArrowEndpoint {
                is_end,
                origin_start,
                origin_end,
                origin_control,
            } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                let mut target = PhysicalPoint::new(
                    pt.x.clamp(clamp_bounds.x, clamp_bounds.right() - 1),
                    pt.y.clamp(clamp_bounds.y, clamp_bounds.bottom() - 1),
                );
                let fixed = if is_end { origin_start } else { origin_end };
                if self.shift_down {
                    let snapped = crate::canvas::snap_45_degrees(fixed, target);
                    target = PhysicalPoint::new(
                        snapped.x.clamp(clamp_bounds.x, clamp_bounds.right() - 1),
                        snapped.y.clamp(clamp_bounds.y, clamp_bounds.bottom() - 1),
                    );
                }
                let (next_start, next_end, dx, dy) = if is_end {
                    (
                        origin_start,
                        target,
                        target.x - origin_end.x,
                        target.y - origin_end.y,
                    )
                } else {
                    (
                        target,
                        origin_end,
                        target.x - origin_start.x,
                        target.y - origin_start.y,
                    )
                };
                let next_ctrl =
                    origin_control.map(|c| PhysicalPoint::new(c.x + dx / 2, c.y + dy / 2));
                self.canvas
                    .update_active_arrow(next_start, next_end, next_ctrl);
            }
            DragMode::BendingArrow => {
                if let Some((start, end, _)) = self.canvas.active_arrow() {
                    let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                    let target = PhysicalPoint::new(
                        pt.x.clamp(clamp_bounds.x, clamp_bounds.right() - 1),
                        pt.y.clamp(clamp_bounds.y, clamp_bounds.bottom() - 1),
                    );
                    let next_ctrl = crate::canvas::quad_control_from_midpoint(start, target, end);
                    self.canvas.update_active_arrow(start, end, next_ctrl);
                }
            }
            DragMode::MovingPolylineVertex { index } => {
                let clamp = self.selection.unwrap_or(bounds);
                let mut target = PhysicalPoint::new(
                    pt.x.clamp(clamp.x, clamp.right() - 1),
                    pt.y.clamp(clamp.y, clamp.bottom() - 1),
                );
                if self.shift_down {
                    if let Some(pts) = self.canvas.active_polyline() {
                        let neighbor = if index > 0 {
                            pts.get(index - 1).copied()
                        } else {
                            pts.get(1).copied()
                        };
                        if let Some(anchor) = neighbor {
                            let snapped = crate::canvas::snap_45_degrees(anchor, target);
                            target = PhysicalPoint::new(
                                snapped.x.clamp(clamp.x, clamp.right() - 1),
                                snapped.y.clamp(clamp.y, clamp.bottom() - 1),
                            );
                        }
                    }
                }
                self.canvas.update_active_polyline_vertex(index, target);
            }
            DragMode::BendingPolylineSegment { seg_index } => {
                if let Some(pts) = self.canvas.active_polyline() {
                    if let (Some(&a), Some(&b)) = (pts.get(seg_index), pts.get(seg_index + 1)) {
                        let clamp_bounds =
                            self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                        let target = PhysicalPoint::new(
                            pt.x.clamp(clamp_bounds.x, clamp_bounds.right() - 1),
                            pt.y.clamp(clamp_bounds.y, clamp_bounds.bottom() - 1),
                        );
                        let next_ctrl = crate::canvas::quad_control_from_midpoint(a, target, b);
                        self.canvas
                            .update_active_polyline_curve(seg_index, next_ctrl);
                    }
                }
            }
            DragMode::MovingPolyline { grab } => {
                let clamp_bounds = self.pin_image_bounds.or(self.selection).unwrap_or(bounds);
                self.canvas.translate_active_polyline(
                    &self.polyline_drag_origin,
                    &self.polyline_drag_controls,
                    pt.x - grab.x,
                    pt.y - grab.y,
                    clamp_bounds,
                );
            }
            DragMode::MovingWatermark {
                origin_offset,
                grab,
            } => {
                self.canvas
                    .shift_watermark_offset(origin_offset, pt.x - grab.x, pt.y - grab.y);
            }
            DragMode::AdjustingCornerRadius => {
                if let Some((ShapeKind::Rect, rect, _)) = self.canvas.active_shape() {
                    let max_box_r = (rect.width.min(rect.height) as f32 * 0.5).max(1.0);
                    let max_drag_px = max_box_r.min(200.0);
                    let px = (rect.right() - pt.x) as f32;
                    let level = if px >= max_drag_px - 0.5 {
                        100
                    } else {
                        ((px.max(0.0) * 0.5).round() as u32).min(100)
                    };
                    self.canvas.set_corner_radius(level);
                }
            }
            DragMode::AdjustingSelectionCornerRadius => {
                if let Some(sel) = self.selection {
                    let max_box_r = (sel.width.min(sel.height) as f32 * 0.5).max(1.0);
                    let max_drag_px = max_box_r.min(200.0);
                    let px = (sel.right() - pt.x) as f32;
                    let level = if px >= max_drag_px - 0.5 {
                        100
                    } else {
                        ((px.max(0.0) * 0.5).round() as u32).min(100)
                    };
                    self.capture_corner_radius = level;
                }
            }
            DragMode::Sliding(target) => {
                self.update_slider_from_x(target, pt.x);
            }
            DragMode::MovingColorPicker { origin, grab } => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.move_to(
                        PhysicalPoint::new(origin.x + pt.x - grab.x, origin.y + pt.y - grab.y),
                        bounds,
                    );
                }
            }
            DragMode::ColorPickerSv => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.update_sv_from_point(pt);
                }
                self.sync_color_picker_preview();
            }
            DragMode::ColorPickerHue => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.update_hue_from_x(pt.x);
                }
                self.sync_color_picker_preview();
            }
            DragMode::ColorPickerAlpha => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.update_alpha_from_x(pt.x);
                }
                self.sync_color_picker_preview();
            }
        }
    }

    pub fn on_left_up(&mut self, pt: PhysicalPoint) {
        let drag = self.drag;
        self.on_mouse_move(pt);
        self.drag = DragMode::Idle;

        if matches!(
            drag,
            DragMode::Sliding(_)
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
                | DragMode::MovingWatermark { .. }
                | DragMode::AdjustingCornerRadius
                | DragMode::AdjustingSelectionCornerRadius
                | DragMode::MovingColorPicker { .. }
                | DragMode::ColorPickerSv
                | DragMode::ColorPickerHue
                | DragMode::ColorPickerAlpha
        ) {
            return;
        }
        if matches!(drag, DragMode::Drawing { .. }) {
            if self.canvas.active_tool == Some(ToolKind::Polyline) {
                let clamp = self.selection.unwrap_or_else(|| self.desktop_bounds());
                let clamped = PhysicalPoint::new(
                    pt.x.clamp(clamp.x, clamp.right() - 1),
                    pt.y.clamp(clamp.y, clamp.bottom() - 1),
                );
                self.canvas.release_polyline_drag(clamped, self.shift_down);
            } else {
                self.canvas.finish_draw();
            }
            return;
        }

        if let DragMode::Creating {
            anchor,
            snap_candidate,
        } = drag
        {
            if (pt.x - anchor.x).abs() < 3 && (pt.y - anchor.y).abs() < 3 {
                if let Some(snapped) = snap_candidate {
                    self.selection = Some(snapped);
                    self.hovered_snap = None;
                    self.hovered_action = self.hit_toolbar(pt);
                    return;
                }
            }
            if let Some(shape_rect) = self.canvas.select_shape_at(pt) {
                self.drag = DragMode::MovingShape {
                    origin: shape_rect,
                    grab: pt,
                };
                return;
            }
        }
        if self.canvas.active_tool == Some(ToolKind::Arrow) {
            if let Some((start, end, control)) = self.canvas.active_arrow() {
                if let Some(hit) = self.hit_active_arrow(pt) {
                    match hit {
                        ArrowHit::Start => {
                            self.drag = DragMode::MovingArrowEndpoint {
                                is_end: false,
                                origin_start: start,
                                origin_end: end,
                                origin_control: control,
                            };
                        }
                        ArrowHit::End => {
                            self.drag = DragMode::MovingArrowEndpoint {
                                is_end: true,
                                origin_start: start,
                                origin_end: end,
                                origin_control: control,
                            };
                        }
                        ArrowHit::CurveControl => {
                            self.drag = DragMode::BendingArrow;
                        }
                        ArrowHit::Shaft => {
                            self.drag = DragMode::MovingArrow {
                                origin_start: start,
                                origin_end: end,
                                origin_control: control,
                                grab: pt,
                            };
                        }
                    }
                    return;
                }
            }
            if let Some((start, end, control)) = self.canvas.select_arrow_at(pt) {
                self.drag = DragMode::MovingArrow {
                    origin_start: start,
                    origin_end: end,
                    origin_control: control,
                    grab: pt,
                };
                return;
            }
        }

        if let Some(sel) = self.selection.filter(|_| self.pin_image_bounds.is_none()) {
            if sel.width < MIN_SELECTION_PX || sel.height < MIN_SELECTION_PX {
                self.selection = None;
                self.hovered_snap = self.find_snap_rect(pt);
            }
        }
    }

    // 激活标注工具时右键先结束折线/文字或退出工具；已有选区时清空选区；无选区时直接取消本次截图。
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
        } else if self.pin_image_bounds.is_some() {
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

fn resize_rect(origin: PhysicalRect, handle: ResizeHandle, pt: PhysicalPoint) -> PhysicalRect {
    let mut left = origin.x;
    let mut top = origin.y;
    let mut right = origin.right();
    let mut bottom = origin.bottom();

    match handle {
        ResizeHandle::TopLeft => {
            left = pt.x;
            top = pt.y;
        }
        ResizeHandle::Top => top = pt.y,
        ResizeHandle::TopRight => {
            right = pt.x;
            top = pt.y;
        }
        ResizeHandle::Right => right = pt.x,
        ResizeHandle::BottomRight => {
            right = pt.x;
            bottom = pt.y;
        }
        ResizeHandle::Bottom => bottom = pt.y,
        ResizeHandle::BottomLeft => {
            left = pt.x;
            bottom = pt.y;
        }
        ResizeHandle::Left => left = pt.x,
    }

    PhysicalRect::from_points(
        PhysicalPoint::new(left, top),
        PhysicalPoint::new(right, bottom),
    )
}
