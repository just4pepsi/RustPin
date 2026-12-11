use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalPoint, PhysicalRect, Rgba};
use rustpin_platform::SnapWindow;

use crate::canvas::{
    AnnotationCanvas, ArrowStyle, LineStyle, MosaicEffect, ShapeKind, StepFormat, StrokeMode,
    ToolKind, COLOR_PALETTE,
};
use crate::theme::ToolbarTheme;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliderTarget {
    MainSize,
    CornerRadius,
    MosaicStrength,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeHit {
    CornerRadius,
    Handle(ResizeHandle),
    Inside,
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
    AdjustingCornerRadius,
    Sliding(SliderTarget),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarAction {
    Tool(ToolKind),
    Undo,
    LongScreenshot,
    RecordScreen,
    Translate,
    Pin,
    Save,
    Copy,
    Cancel,
}

impl ToolbarAction {
    pub const ALL: [Self; 15] = [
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
            Self::Tool(ToolKind::Arrow) => ("箭头", &[]),
            Self::Tool(ToolKind::Text) => ("文字", &[]),
            Self::Tool(ToolKind::Step) => ("序列号", &[]),
            Self::Tool(ToolKind::Mosaic) => ("马赛克", &[]),
            Self::Tool(ToolKind::Eraser) => ("橡皮擦", &[]),
            Self::Undo => ("撤销", &["Ctrl", "Z"]),
            Self::LongScreenshot => ("长截图", &["L"]),
            Self::RecordScreen => ("录屏", &["G"]),
            Self::Translate => ("翻译", &["T"]),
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
    pub buttons: [ToolbarButton; 15],
    pub dividers: [i32; 2],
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
    StepPreview,
    StepInc,
    StepDec,
    StepFormatPill,
    StepSizeBtn,
    ModeRect,
    ModeBrush,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureOutcome {
    CopyImage(PhysicalRect),
    SaveImage(PhysicalRect),
    PinImage(PhysicalRect),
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
    pub last_selection: Option<PhysicalRect>,
    pub snap_level: usize,
    pub hovered_snap: Option<PhysicalRect>,
    pub cursor: PhysicalPoint,
    pub selection: Option<PhysicalRect>,
    pub drag: DragMode,
    pub color_format: ColorFormat,
    pub hovered_action: Option<ToolbarAction>,
    pub hovered_style: Option<StyleWidget>,
    pub style_popover: StylePopover,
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
            last_selection: None,
            snap_level: 0,
            hovered_snap: None,
            cursor,
            selection: None,
            drag: DragMode::Idle,
            color_format: ColorFormat::Hex,
            hovered_action: None,
            hovered_style: None,
            style_popover: StylePopover::None,
            canvas: AnnotationCanvas::default(),
        };
        session.hovered_snap = session.find_snap_rect(cursor);
        session
    }

    pub fn active_highlight(&self) -> Option<PhysicalRect> {
        self.selection.or(self.hovered_snap)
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
        let clamped = self.last_selection?.intersect(&self.desktop_bounds())?;
        if clamped.width < MIN_SELECTION_PX || clamped.height < MIN_SELECTION_PX {
            return None;
        }
        self.selection = Some(clamped);
        self.hovered_snap = None;
        self.drag = DragMode::Idle;
        self.style_popover = StylePopover::None;
        self.hovered_action = self.hit_toolbar(self.cursor);
        Some(clamped)
    }

    /// 立即按上次选区执行一次快速复制截图。
    pub fn repeat_last_selection(&mut self) -> Option<CaptureOutcome> {
        self.restore_last_selection().map(CaptureOutcome::CopyImage)
    }

    pub fn show_shortcut_guide(&self) -> bool {
        self.show_guide_enabled
            && self.canvas.active_tool.is_none()
            && !self.canvas.is_editing_text()
    }

    pub fn desktop_bounds(&self) -> PhysicalRect {
        self.snapshot.bounds
    }

    pub fn show_magnifier(&self) -> bool {
        !matches!(
            self.drag,
            DragMode::Moving { .. }
                | DragMode::Drawing { .. }
                | DragMode::MovingShape { .. }
                | DragMode::ResizingShape { .. }
                | DragMode::AdjustingCornerRadius
                | DragMode::Sliding(_)
        ) && self.hovered_action.is_none()
            && self.canvas.active_tool.is_none()
    }

    fn monitor_for(&self, pt: PhysicalPoint) -> Option<&MonitorInfo> {
        self.monitors
            .iter()
            .find(|m| m.bounds.contains(pt))
            .or_else(|| self.monitors.first())
    }

    /// 选区完成后在选区下方生成主白色图标工具栏，触底时自动上翻。
    pub fn toolbar_layout(&self) -> Option<ToolbarLayout> {
        if !matches!(
            self.drag,
            DragMode::Idle
                | DragMode::Drawing { .. }
                | DragMode::MovingShape { .. }
                | DragMode::ResizingShape { .. }
                | DragMode::AdjustingCornerRadius
                | DragMode::Sliding(_)
        ) {
            return None;
        }
        let sel = self.selection?;
        let anchor = PhysicalPoint::new(sel.right() - 1, sel.bottom() - 1);
        let monitor = self.monitor_for(anchor)?;
        let mb = monitor.bounds;
        let m = ToolbarTheme::for_scale(monitor.scale_factor());
        let div_w = m.divider_w;
        let count = ToolbarAction::ALL.len() as i32;
        let bar_w = m.pad_x * 2 + m.grip_w + m.btn_size * count + m.gap * (count - 1) + div_w * 2;
        let bar_h = m.bar_h;
        let margin = m.margin;

        let bar_x = (sel.right() - bar_w).clamp(mb.x + 8, (mb.right() - bar_w - 8).max(mb.x + 8));
        let bar_y = if sel.bottom() + margin + bar_h + 8 <= mb.bottom() {
            sel.bottom() + margin
        } else if sel.y - margin - bar_h >= mb.y + 8 {
            sel.y - margin - bar_h
        } else {
            (sel.bottom() - margin - bar_h).max(mb.y + 8)
        };

        let bar_rect = PhysicalRect::new(bar_x, bar_y, bar_w as u32, bar_h as u32);
        let mut buttons = [ToolbarButton {
            action: ToolbarAction::Pin,
            rect: PhysicalRect::default(),
        }; 15];
        let mut dividers = [0i32; 2];

        let mut cx = bar_x + m.pad_x + m.grip_w;
        let by = bar_y + m.pad_y;
        for (i, &action) in ToolbarAction::ALL.iter().enumerate() {
            if i == 7 {
                dividers[0] = cx + div_w / 2;
                cx += div_w;
            } else if i == 8 {
                dividers[1] = cx + div_w / 2;
                cx += div_w;
            }
            buttons[i] = ToolbarButton {
                action,
                rect: PhysicalRect::new(cx, by, m.btn_size as u32, m.btn_size as u32),
            };
            cx += m.btn_size + m.gap;
        }

        Some(ToolbarLayout {
            bar_rect,
            buttons,
            dividers,
        })
    }

    /// 根据当前激活的标注工具动态生成专属二级样式条。
    pub fn style_bar_layout(&self) -> Option<StyleBarLayout> {
        let tool = self.canvas.active_tool?;
        let main = self.toolbar_layout()?;
        let sel = self.selection?;
        let anchor = PhysicalPoint::new(sel.right() - 1, sel.bottom() - 1);
        let monitor = self.monitor_for(anchor)?;
        let mb = monitor.bounds;
        let scale = monitor.scale_factor().clamp(1.0, 3.0);

        let pad_x = (10.0 * scale).round() as i32;
        let pad_y = (7.0 * scale).round() as i32;
        let gap = (5.0 * scale).round() as i32;
        let div_w = (12.0 * scale).round() as i32;
        let h = (30.0 * scale).round() as i32;
        let sq = h;

        let mut specs: Vec<Option<(StyleWidget, i32)>> = Vec::with_capacity(16);
        let push_colors = |specs: &mut Vec<Option<(StyleWidget, i32)>>| {
            specs.push(Some((StyleWidget::ActiveSwatch, sq)));
            specs.push(None);
            for i in 0..6 {
                specs.push(Some((StyleWidget::ColorSwatch(i), sq)));
            }
        };

        match tool {
            ToolKind::Shape => {
                specs.push(Some((StyleWidget::ShapeRect, sq)));
                specs.push(Some((StyleWidget::ShapeEllipse, sq)));
                specs.push(None);
                specs.push(Some((
                    StyleWidget::ShapeFill,
                    (62.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::LineStylePill,
                    (74.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::ThicknessBtn,
                    (64.0 * scale).round() as i32,
                )));
                if self.canvas.shape_kind == ShapeKind::Rect {
                    specs.push(Some((
                        StyleWidget::CornerRadiusBtn,
                        (68.0 * scale).round() as i32,
                    )));
                }
                specs.push(None);
                push_colors(&mut specs);
            }
            ToolKind::Pen => {
                specs.push(Some((
                    StyleWidget::LineStylePill,
                    (74.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::ThicknessBtn,
                    (64.0 * scale).round() as i32,
                )));
                specs.push(None);
                push_colors(&mut specs);
            }
            ToolKind::Arrow => {
                specs.push(Some((
                    StyleWidget::ArrowStylePill,
                    (82.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::ThicknessBtn,
                    (64.0 * scale).round() as i32,
                )));
                specs.push(None);
                push_colors(&mut specs);
            }
            ToolKind::Text => {
                specs.push(Some((StyleWidget::TextBold, sq)));
                specs.push(Some((StyleWidget::TextItalic, sq)));
                specs.push(Some((StyleWidget::TextOutline, sq)));
                specs.push(None);
                specs.push(Some((
                    StyleWidget::FontSizeBtn,
                    (72.0 * scale).round() as i32,
                )));
                specs.push(None);
                push_colors(&mut specs);
            }
            ToolKind::Step => {
                specs.push(Some((StyleWidget::StepPreview, sq)));
                specs.push(Some((StyleWidget::StepInc, (18.0 * scale).round() as i32)));
                specs.push(Some((StyleWidget::StepDec, (18.0 * scale).round() as i32)));
                specs.push(None);
                specs.push(Some((
                    StyleWidget::StepFormatPill,
                    (88.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::StepSizeBtn,
                    (64.0 * scale).round() as i32,
                )));
                specs.push(None);
                push_colors(&mut specs);
            }
            ToolKind::Mosaic => {
                specs.push(Some((StyleWidget::ModeRect, sq)));
                specs.push(Some((StyleWidget::ModeBrush, sq)));
                specs.push(Some((
                    StyleWidget::ThicknessBtn,
                    (64.0 * scale).round() as i32,
                )));
                specs.push(None);
                specs.push(Some((
                    StyleWidget::MosaicEffectPill,
                    (92.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::InlineMosaicSlider,
                    (116.0 * scale).round() as i32,
                )));
            }
            ToolKind::Eraser => {
                specs.push(Some((StyleWidget::ModeRect, sq)));
                specs.push(Some((StyleWidget::ModeBrush, sq)));
                specs.push(Some((
                    StyleWidget::ThicknessBtn,
                    (64.0 * scale).round() as i32,
                )));
                specs.push(None);
                specs.push(Some((
                    StyleWidget::ClearAllBtn,
                    (88.0 * scale).round() as i32,
                )));
            }
        }

        let mut content_w = 0i32;
        for (idx, entry) in specs.iter().enumerate() {
            match entry {
                Some((_, w)) => {
                    content_w += *w;
                    if idx + 1 < specs.len() && specs[idx + 1].is_some() {
                        content_w += gap;
                    }
                }
                None => content_w += div_w,
            }
        }

        let bar_w = pad_x * 2 + content_w;
        let bar_h = pad_y * 2 + h;
        let gap_y = (6.0 * scale).round() as i32;
        let bar_x = main
            .bar_rect
            .x
            .clamp(mb.x + 8, (mb.right() - bar_w - 8).max(mb.x + 8));
        let bar_y = if main.bar_rect.bottom() + gap_y + bar_h + 8 <= mb.bottom() {
            main.bar_rect.bottom() + gap_y
        } else {
            (main.bar_rect.y - gap_y - bar_h).max(mb.y + 8)
        };

        let mut items = Vec::with_capacity(specs.len());
        let mut dividers = Vec::new();
        let mut cx = bar_x + pad_x;
        let by = bar_y + pad_y;

        for (idx, entry) in specs.iter().enumerate() {
            match entry {
                Some((widget, w)) => {
                    items.push(StyleItem {
                        widget: *widget,
                        rect: PhysicalRect::new(cx, by, *w as u32, h as u32),
                    });
                    cx += *w;
                    if idx + 1 < specs.len() && specs[idx + 1].is_some() {
                        cx += gap;
                    }
                }
                None => {
                    dividers.push(cx + div_w / 2);
                    cx += div_w;
                }
            }
        }

        Some(StyleBarLayout {
            bar_rect: PhysicalRect::new(bar_x, bar_y, bar_w as u32, bar_h as u32),
            items,
            dividers,
        })
    }

    pub fn popup_layout(&self) -> Option<PopupLayout> {
        if self.style_popover == StylePopover::None {
            return None;
        }
        let bar = self.style_bar_layout()?;
        let mon = self.monitor_for(PhysicalPoint::new(bar.bar_rect.x, bar.bar_rect.y))?;
        let mb = mon.bounds;
        let scale = mon.scale_factor().clamp(1.0, 3.0);
        let gap_y = (6.0 * scale).round() as i32;

        let anchor_x = |w: StyleWidget| {
            bar.items
                .iter()
                .find(|it| it.widget == w)
                .map(|it| it.rect.x)
                .unwrap_or(bar.bar_rect.x)
        };
        let place = |ax: i32, pw: i32, ph: i32| -> (i32, i32) {
            let px = ax.clamp(mb.x + 8, (mb.right() - pw - 8).max(mb.x + 8));
            let py = if bar.bar_rect.bottom() + gap_y + ph + 8 <= mb.bottom() {
                bar.bar_rect.bottom() + gap_y
            } else {
                (bar.bar_rect.y - gap_y - ph).max(mb.y + 8)
            };
            (px, py)
        };

        match self.style_popover {
            StylePopover::None => None,
            StylePopover::LineStyle => {
                let pad = (6.0 * scale).round() as i32;
                let iw = (132.0 * scale).round() as i32;
                let ih = (28.0 * scale).round() as i32;
                let pw = iw + pad * 2;
                let ph = ih * 5 + pad * 2;
                let (px, py) = place(anchor_x(StyleWidget::LineStylePill), pw, ph);
                let mut items = [(LineStyle::Solid, PhysicalRect::default()); 5];
                for (i, &st) in LineStyle::ALL.iter().enumerate() {
                    items[i] = (
                        st,
                        PhysicalRect::new(px + pad, py + pad + i as i32 * ih, iw as u32, ih as u32),
                    );
                }
                Some(PopupLayout::LineStyles {
                    rect: PhysicalRect::new(px, py, pw as u32, ph as u32),
                    items,
                })
            }
            StylePopover::ArrowStyle => {
                let pad = (6.0 * scale).round() as i32;
                let iw = (138.0 * scale).round() as i32;
                let ih = (28.0 * scale).round() as i32;
                let pw = iw + pad * 2;
                let ph = ih * 7 + pad * 2;
                let (px, py) = place(anchor_x(StyleWidget::ArrowStylePill), pw, ph);
                let mut items = [(ArrowStyle::OpenSingle, PhysicalRect::default()); 7];
                for (i, &st) in ArrowStyle::ALL.iter().enumerate() {
                    items[i] = (
                        st,
                        PhysicalRect::new(px + pad, py + pad + i as i32 * ih, iw as u32, ih as u32),
                    );
                }
                Some(PopupLayout::ArrowStyles {
                    rect: PhysicalRect::new(px, py, pw as u32, ph as u32),
                    items,
                })
            }
            StylePopover::StepFormat => {
                let pad = (6.0 * scale).round() as i32;
                let iw = (96.0 * scale).round() as i32;
                let ih = (28.0 * scale).round() as i32;
                let pw = iw + pad * 2;
                let ph = ih * 5 + pad * 2;
                let (px, py) = place(anchor_x(StyleWidget::StepFormatPill), pw, ph);
                let mut items = [(StepFormat::Arabic, PhysicalRect::default()); 5];
                for (i, &fmt) in StepFormat::ALL.iter().enumerate() {
                    items[i] = (
                        fmt,
                        PhysicalRect::new(px + pad, py + pad + i as i32 * ih, iw as u32, ih as u32),
                    );
                }
                Some(PopupLayout::StepFormats {
                    rect: PhysicalRect::new(px, py, pw as u32, ph as u32),
                    items,
                })
            }
            StylePopover::MosaicEffect => {
                let pad = (6.0 * scale).round() as i32;
                let iw = (108.0 * scale).round() as i32;
                let ih = (28.0 * scale).round() as i32;
                let pw = iw + pad * 2;
                let ph = ih * 2 + pad * 2;
                let (px, py) = place(anchor_x(StyleWidget::MosaicEffectPill), pw, ph);
                let mut items = [(MosaicEffect::Pixelate, PhysicalRect::default()); 2];
                for (i, &ef) in MosaicEffect::ALL.iter().enumerate() {
                    items[i] = (
                        ef,
                        PhysicalRect::new(px + pad, py + pad + i as i32 * ih, iw as u32, ih as u32),
                    );
                }
                Some(PopupLayout::MosaicEffects {
                    rect: PhysicalRect::new(px, py, pw as u32, ph as u32),
                    items,
                })
            }
            StylePopover::Slider(target) => {
                let (title, min, max, value, anchor_widget) = match target {
                    SliderTarget::CornerRadius => (
                        "圆角",
                        0,
                        100,
                        self.canvas.shape_corner_radius.min(100),
                        StyleWidget::CornerRadiusBtn,
                    ),
                    SliderTarget::MosaicStrength => (
                        "强度",
                        4,
                        48,
                        self.canvas.mosaic_strength,
                        StyleWidget::InlineMosaicSlider,
                    ),
                    SliderTarget::MainSize => match self.canvas.active_tool {
                        Some(ToolKind::Text) => (
                            "字号",
                            12,
                            80,
                            self.canvas.text_size,
                            StyleWidget::FontSizeBtn,
                        ),
                        Some(ToolKind::Step) => (
                            "大小",
                            18,
                            90,
                            self.canvas.step_size,
                            StyleWidget::StepSizeBtn,
                        ),
                        Some(ToolKind::Mosaic) => (
                            "画笔",
                            6,
                            100,
                            self.canvas.mosaic_brush_size,
                            StyleWidget::ThicknessBtn,
                        ),
                        Some(ToolKind::Eraser) => (
                            "橡皮",
                            6,
                            100,
                            self.canvas.eraser_size,
                            StyleWidget::ThicknessBtn,
                        ),
                        Some(ToolKind::Shape) => (
                            "边框",
                            1,
                            100,
                            self.canvas.thickness.round() as u32,
                            StyleWidget::ThicknessBtn,
                        ),
                        Some(ToolKind::Arrow) => (
                            "箭头",
                            1,
                            100,
                            self.canvas.thickness.round() as u32,
                            StyleWidget::ThicknessBtn,
                        ),
                        _ => (
                            "画笔",
                            1,
                            100,
                            self.canvas.thickness.round() as u32,
                            StyleWidget::ThicknessBtn,
                        ),
                    },
                };

                let pad_x = (14.0 * scale).round() as i32;
                let pad_y = (10.0 * scale).round() as i32;
                let row_h = (24.0 * scale).round() as i32;
                let preset_h = (24.0 * scale).round() as i32;
                let has_presets = target == SliderTarget::CornerRadius;
                let preset_block_h = if has_presets {
                    (8.0 * scale).round() as i32 + preset_h
                } else {
                    0
                };
                let hint_h = (20.0 * scale).round() as i32;
                let label_w = (42.0 * scale).round() as i32;
                let track_w = (126.0 * scale).round() as i32;
                let val_w = (36.0 * scale).round() as i32;
                let pw = pad_x * 2 + label_w + track_w + val_w + (16.0 * scale).round() as i32;
                let ph = pad_y * 2 + row_h + preset_block_h + (6.0 * scale).round() as i32 + hint_h;
                let trig_cx = bar
                    .items
                    .iter()
                    .find(|it| it.widget == anchor_widget)
                    .map(|it| it.rect.x + it.rect.width as i32 / 2)
                    .unwrap_or(bar.bar_rect.x + bar.bar_rect.width as i32 / 2);
                let (px, py) = place(trig_cx - pw / 2, pw, ph);
                let anchor_above = py >= bar.bar_rect.bottom();

                let row_y = py + pad_y;
                let label_rect = PhysicalRect::new(px + pad_x, row_y, label_w as u32, row_h as u32);
                let track_rect = PhysicalRect::new(
                    label_rect.right() + (8.0 * scale).round() as i32,
                    row_y,
                    track_w as u32,
                    row_h as u32,
                );
                let value_rect = PhysicalRect::new(
                    track_rect.right() + (8.0 * scale).round() as i32,
                    row_y,
                    val_w as u32,
                    row_h as u32,
                );

                let mut presets = Vec::new();
                if has_presets {
                    let chip_gap = (6.0 * scale).round() as i32;
                    let inner_w = pw - pad_x * 2;
                    let chip_w = (inner_w - chip_gap * 3) / 4;
                    let cy = row_y + row_h + (8.0 * scale).round() as i32;
                    let defs = [
                        ("直角", Some(0)),
                        ("8", Some(8)),
                        ("24", Some(24)),
                        ("胶囊", None),
                    ];
                    for (i, (label, val)) in defs.into_iter().enumerate() {
                        let cx = px + pad_x + i as i32 * (chip_w + chip_gap);
                        presets.push((
                            label,
                            val,
                            PhysicalRect::new(cx, cy, chip_w.max(24) as u32, preset_h as u32),
                        ));
                    }
                }

                let hint_rect = PhysicalRect::new(
                    px + pad_x,
                    row_y + row_h + preset_block_h + (6.0 * scale).round() as i32,
                    (pw - pad_x * 2) as u32,
                    hint_h as u32,
                );

                Some(PopupLayout::Slider {
                    target,
                    rect: PhysicalRect::new(px, py, pw as u32, ph as u32),
                    anchor_x: trig_cx,
                    anchor_above,
                    label_rect,
                    track_rect,
                    value_rect,
                    presets,
                    hint_rect,
                    title,
                    min,
                    max,
                    value,
                })
            }
        }
    }

    pub fn update_slider_from_x(&mut self, target: SliderTarget, x: i32) {
        if target == SliderTarget::MosaicStrength {
            if let Some(bar) = self.style_bar_layout() {
                if let Some(item) = bar
                    .items
                    .iter()
                    .find(|it| it.widget == StyleWidget::InlineMosaicSlider)
                {
                    let t =
                        ((x - item.rect.x) as f32 / item.rect.width.max(1) as f32).clamp(0.0, 1.0);
                    let val = (4.0 + t * 44.0).round() as u32;
                    self.canvas.set_mosaic_strength(val);
                    return;
                }
            }
        }
        if let Some(PopupLayout::Slider {
            track_rect,
            min,
            max,
            ..
        }) = self.popup_layout()
        {
            let t = ((x - track_rect.x) as f32 / track_rect.width.max(1) as f32).clamp(0.0, 1.0);
            let value = min as f32 + t * (max - min) as f32;
            match target {
                SliderTarget::CornerRadius => self.canvas.set_corner_radius(value.round() as u32),
                SliderTarget::MainSize => self.canvas.set_thickness_value(value),
                SliderTarget::MosaicStrength => {
                    self.canvas.set_mosaic_strength(value.round() as u32)
                }
            }
        }
    }

    pub fn hit_style_bar(&self, pt: PhysicalPoint) -> Option<StyleAction> {
        if let Some(pop) = self.popup_layout() {
            match pop {
                PopupLayout::LineStyles { items, .. } => {
                    if let Some((st, _)) = items.iter().find(|(_, r)| r.contains(pt)) {
                        return Some(StyleAction::SelectLineStyle(*st));
                    }
                }
                PopupLayout::ArrowStyles { items, .. } => {
                    if let Some((st, _)) = items.iter().find(|(_, r)| r.contains(pt)) {
                        return Some(StyleAction::SelectArrowStyle(*st));
                    }
                }
                PopupLayout::StepFormats { items, .. } => {
                    if let Some((fmt, _)) = items.iter().find(|(_, r)| r.contains(pt)) {
                        return Some(StyleAction::SelectStepFormat(*fmt));
                    }
                }
                PopupLayout::MosaicEffects { items, .. } => {
                    if let Some((ef, _)) = items.iter().find(|(_, r)| r.contains(pt)) {
                        return Some(StyleAction::SelectMosaicEffect(*ef));
                    }
                }
                PopupLayout::Slider {
                    target,
                    track_rect,
                    presets,
                    ..
                } => {
                    for &(_, val, pr) in &presets {
                        if pr.contains(pt) {
                            return Some(match val {
                                Some(v) => StyleAction::SetCornerRadius(v),
                                None => StyleAction::SetCornerRadiusFull,
                            });
                        }
                    }
                    let expanded_track = PhysicalRect::new(
                        track_rect.x - 4,
                        track_rect.y - 4,
                        track_rect.width + 8,
                        track_rect.height + 8,
                    );
                    if expanded_track.contains(pt) {
                        return Some(StyleAction::DragSlider(target));
                    }
                }
            }
        }

        let bar = self.style_bar_layout()?;
        let hit = bar.items.iter().find(|it| it.rect.contains(pt))?;
        if hit.widget == StyleWidget::InlineMosaicSlider {
            return Some(StyleAction::DragSlider(SliderTarget::MosaicStrength));
        }
        if hit.widget == StyleWidget::ActiveSwatch || hit.widget == StyleWidget::StepPreview {
            return None;
        }
        Some(StyleAction::Widget(hit.widget))
    }

    pub fn trigger_style_action(&mut self, action: StyleAction, pt: PhysicalPoint) {
        let toggle_pop = |cur: &mut StylePopover, next: StylePopover| {
            *cur = if *cur == next {
                StylePopover::None
            } else {
                next
            };
        };

        match action {
            StyleAction::SelectLineStyle(st) => {
                self.canvas.set_line_style(st);
                self.style_popover = StylePopover::None;
            }
            StyleAction::SelectArrowStyle(st) => {
                self.canvas.set_arrow_style(st);
                self.style_popover = StylePopover::None;
            }
            StyleAction::SelectStepFormat(fmt) => {
                self.canvas.set_step_format(fmt);
                self.style_popover = StylePopover::None;
            }
            StyleAction::SelectMosaicEffect(ef) => {
                self.canvas.set_mosaic_effect(ef);
                self.style_popover = StylePopover::None;
            }
            StyleAction::SetCornerRadius(v) => {
                self.canvas.set_corner_radius(v);
            }
            StyleAction::SetCornerRadiusFull => {
                self.canvas.set_corner_radius_full();
            }
            StyleAction::DragSlider(target) => {
                self.drag = DragMode::Sliding(target);
                self.update_slider_from_x(target, pt.x);
            }
            StyleAction::Widget(w) => match w {
                StyleWidget::ShapeRect => {
                    self.canvas.set_shape_kind(ShapeKind::Rect);
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::ShapeEllipse => {
                    self.canvas.set_shape_kind(ShapeKind::Ellipse);
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::ShapeFill => self.canvas.toggle_shape_filled(),
                StyleWidget::LineStylePill => {
                    toggle_pop(&mut self.style_popover, StylePopover::LineStyle)
                }
                StyleWidget::ArrowStylePill => {
                    toggle_pop(&mut self.style_popover, StylePopover::ArrowStyle)
                }
                StyleWidget::ThicknessBtn | StyleWidget::FontSizeBtn | StyleWidget::StepSizeBtn => {
                    toggle_pop(
                        &mut self.style_popover,
                        StylePopover::Slider(SliderTarget::MainSize),
                    )
                }
                StyleWidget::CornerRadiusBtn => toggle_pop(
                    &mut self.style_popover,
                    StylePopover::Slider(SliderTarget::CornerRadius),
                ),
                StyleWidget::TextBold => self.canvas.toggle_text_bold(),
                StyleWidget::TextItalic => self.canvas.toggle_text_italic(),
                StyleWidget::TextOutline => self.canvas.toggle_text_outline(),
                StyleWidget::StepInc => self.canvas.adjust_next_step(1),
                StyleWidget::StepDec => self.canvas.adjust_next_step(-1),
                StyleWidget::StepFormatPill => {
                    toggle_pop(&mut self.style_popover, StylePopover::StepFormat)
                }
                StyleWidget::ModeRect => {
                    if self.canvas.active_tool == Some(ToolKind::Mosaic) {
                        self.canvas.mosaic_mode = StrokeMode::Rect;
                    } else if self.canvas.active_tool == Some(ToolKind::Eraser) {
                        self.canvas.eraser_mode = StrokeMode::Rect;
                    }
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::ModeBrush => {
                    if self.canvas.active_tool == Some(ToolKind::Mosaic) {
                        self.canvas.mosaic_mode = StrokeMode::Brush;
                    } else if self.canvas.active_tool == Some(ToolKind::Eraser) {
                        self.canvas.eraser_mode = StrokeMode::Brush;
                    }
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::MosaicEffectPill => {
                    toggle_pop(&mut self.style_popover, StylePopover::MosaicEffect)
                }
                StyleWidget::ClearAllBtn => {
                    self.canvas.clear_annotations();
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::ColorSwatch(i) => {
                    if let Some(&c) = COLOR_PALETTE.get(i) {
                        self.canvas.set_color(c);
                    }
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::InlineMosaicSlider
                | StyleWidget::ActiveSwatch
                | StyleWidget::StepPreview => {}
            },
        }
    }

    pub fn hit_toolbar(&self, pt: PhysicalPoint) -> Option<ToolbarAction> {
        let layout = self.toolbar_layout()?;
        layout
            .buttons
            .iter()
            .find(|b| b.rect.contains(pt))
            .map(|b| b.action)
    }

    pub fn trigger_toolbar(&mut self, action: ToolbarAction) -> Option<CaptureOutcome> {
        match action {
            ToolbarAction::Tool(kind) => {
                self.canvas.toggle_tool(kind);
                self.style_popover = StylePopover::None;
                None
            }
            ToolbarAction::Undo => {
                self.canvas.undo();
                None
            }
            ToolbarAction::LongScreenshot => self.selection.map(CaptureOutcome::LongScreenshot),
            ToolbarAction::RecordScreen => self.selection.map(CaptureOutcome::RecordScreen),
            ToolbarAction::Translate => self.selection.map(CaptureOutcome::TranslateImage),
            ToolbarAction::Pin => self.confirm_pin(),
            ToolbarAction::Save => self.confirm_save(),
            ToolbarAction::Copy => self.confirm_copy(),
            ToolbarAction::Cancel => Some(CaptureOutcome::Cancelled),
        }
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

        for handle in ResizeHandle::ALL {
            let hp = handle.position_on(sel);
            if (pt.x - hp.x).abs() <= HANDLE_HIT_RADIUS && (pt.y - hp.y).abs() <= HANDLE_HIT_RADIUS
            {
                return HitTarget::Handle(handle);
            }
        }

        if sel.contains(pt) {
            HitTarget::Inside
        } else {
            HitTarget::Outside
        }
    }

    /// 更新二级样式条悬浮状态，并在悬浮到粗细/圆角/字号/大小按钮时自动弹出滑块，离开安全区后自动收起。
    fn update_style_hover(&mut self, pt: PhysicalPoint) {
        let Some(bar) = self.style_bar_layout() else {
            self.hovered_style = None;
            return;
        };
        let hovered = bar
            .items
            .iter()
            .find(|it| it.rect.contains(pt))
            .map(|it| it.widget);
        self.hovered_style = hovered;

        match hovered {
            Some(
                StyleWidget::ThicknessBtn | StyleWidget::FontSizeBtn | StyleWidget::StepSizeBtn,
            ) => {
                self.style_popover = StylePopover::Slider(SliderTarget::MainSize);
                return;
            }
            Some(StyleWidget::CornerRadiusBtn) => {
                self.style_popover = StylePopover::Slider(SliderTarget::CornerRadius);
                return;
            }
            _ => {}
        }

        if let StylePopover::Slider(target) = self.style_popover {
            let trigger_rect = bar.items.iter().find_map(|it| {
                let matched = match target {
                    SliderTarget::CornerRadius => it.widget == StyleWidget::CornerRadiusBtn,
                    SliderTarget::MainSize => matches!(
                        it.widget,
                        StyleWidget::ThicknessBtn
                            | StyleWidget::FontSizeBtn
                            | StyleWidget::StepSizeBtn
                    ),
                    SliderTarget::MosaicStrength => it.widget == StyleWidget::InlineMosaicSlider,
                };
                matched.then_some(it.rect)
            });

            let keep_open =
                if let Some(PopupLayout::Slider { rect: pop_rect, .. }) = self.popup_layout() {
                    if pop_rect.contains(pt) {
                        true
                    } else if let Some(trig) = trigger_rect {
                        // 连接按钮与弹层的垂直过渡区，避免鼠标从按钮移向滑块途中误关闭
                        let bx0 = trig.x.min(pop_rect.x);
                        let bx1 = trig.right().max(pop_rect.right());
                        let by0 = trig.y.min(pop_rect.y);
                        let by1 = trig.bottom().max(pop_rect.bottom());
                        pt.x >= bx0 && pt.x < bx1 && pt.y >= by0 && pt.y < by1
                    } else {
                        false
                    }
                } else {
                    false
                };

            if !keep_open {
                self.style_popover = StylePopover::None;
            }
        }
    }

    /// 统一处理滚轮交互：未框选时切换吸附层级；悬停圆角滑块时调圆角；其余情况调画笔/边框粗细。
    pub fn handle_wheel(&mut self, delta: i32) -> bool {
        if self.selection.is_none() {
            return self.cycle_snap_level(delta);
        }
        if self.style_popover == StylePopover::Slider(SliderTarget::CornerRadius)
            || self.hovered_style == Some(StyleWidget::CornerRadiusBtn)
        {
            return self.canvas.adjust_corner_radius(delta);
        }
        self.canvas.adjust_thickness(delta)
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

    pub fn on_left_down(&mut self, pt: PhysicalPoint) {
        self.cursor = pt;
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
        }

        match self.hit_test(pt) {
            HitTarget::Handle(handle) => {
                if let Some(origin) = self.selection {
                    self.drag = DragMode::Resizing { handle, origin };
                }
            }
            HitTarget::Inside => {
                if self.canvas.active_tool.is_some() {
                    self.canvas.begin_draw(pt);
                    self.drag = DragMode::Drawing { anchor: pt };
                } else if let Some(origin) = self.selection {
                    self.drag = DragMode::Moving { origin, grab: pt };
                }
            }
            HitTarget::Outside => {
                let snap_candidate = if self.selection.is_none() {
                    self.hovered_snap.or_else(|| self.find_snap_rect(pt))
                } else {
                    None
                };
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
                if self.selection.is_none() {
                    self.snap_level = 0;
                    self.hovered_snap = self.find_snap_rect(pt);
                    self.hovered_action = None;
                    self.hovered_style = None;
                } else {
                    self.hovered_snap = None;
                    self.hovered_action = self.hit_toolbar(pt);
                    self.update_style_hover(pt);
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
                self.canvas.update_draw(anchor, pt);
            }
            DragMode::MovingShape { origin, grab } => {
                let clamp_bounds = self.selection.unwrap_or(bounds);
                let moved = origin
                    .translated(pt.x - grab.x, pt.y - grab.y)
                    .clamp_within(&clamp_bounds);
                self.canvas.update_active_shape_rect(moved);
            }
            DragMode::ResizingShape { handle, origin } => {
                let clamp_bounds = self.selection.unwrap_or(bounds);
                if let Some(resized) = resize_rect(origin, handle, pt).intersect(&clamp_bounds) {
                    if resized.width >= 8 && resized.height >= 8 {
                        self.canvas.update_active_shape_rect(resized);
                    }
                }
            }
            DragMode::AdjustingCornerRadius => {
                if let Some((ShapeKind::Rect, rect, _)) = self.canvas.active_shape() {
                    let max_r = (rect.width.min(rect.height) / 2).min(200) as i32;
                    let new_r = (rect.right() - pt.x).clamp(0, max_r) as u32;
                    self.canvas.set_corner_radius(new_r);
                }
            }
            DragMode::Sliding(target) => {
                self.update_slider_from_x(target, pt.x);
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
                | DragMode::AdjustingCornerRadius
        ) {
            return;
        }
        if matches!(drag, DragMode::Drawing { .. }) {
            self.canvas.finish_draw();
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
        }

        if let Some(sel) = self.selection {
            if sel.width < MIN_SELECTION_PX || sel.height < MIN_SELECTION_PX {
                self.selection = None;
                self.hovered_snap = self.find_snap_rect(pt);
            }
        }
    }

    // 激活标注工具时右键先退出工具；已有选区时清空选区；无选区时直接取消本次截图。
    pub fn on_right_click(&mut self) -> Option<CaptureOutcome> {
        if self.style_popover != StylePopover::None {
            self.style_popover = StylePopover::None;
            return None;
        }
        if self.canvas.is_editing_text() {
            self.canvas.commit_text();
            return None;
        }
        if self.canvas.active_tool.is_some() {
            self.canvas.active_tool = None;
            self.canvas.draft = None;
            self.drag = DragMode::Idle;
            None
        } else if self.selection.is_some() {
            self.selection = None;
            self.canvas.clear();
            self.drag = DragMode::Idle;
            self.hovered_action = None;
            self.hovered_snap = self.find_snap_rect(self.cursor);
            None
        } else {
            Some(CaptureOutcome::Cancelled)
        }
    }

    pub fn on_double_click(&self, pt: PhysicalPoint) -> Option<CaptureOutcome> {
        if self.canvas.active_tool.is_some() {
            return None;
        }
        let sel = self.selection?;
        sel.contains(pt).then_some(CaptureOutcome::CopyImage(sel))
    }

    pub fn nudge(&mut self, dx: i32, dy: i32) {
        if let Some(sel) = self.selection {
            self.selection = Some(sel.translated(dx, dy).clamp_within(&self.desktop_bounds()));
        }
    }

    pub fn resize_by(&mut self, dw: i32, dh: i32) {
        let Some(sel) = self.selection else {
            return;
        };
        let bounds = self.desktop_bounds();
        let max_w = (bounds.right() - sel.x).max(MIN_SELECTION_PX as i32);
        let max_h = (bounds.bottom() - sel.y).max(MIN_SELECTION_PX as i32);
        let new_w = (sel.width as i32 + dw).clamp(MIN_SELECTION_PX as i32, max_w) as u32;
        let new_h = (sel.height as i32 + dh).clamp(MIN_SELECTION_PX as i32, max_h) as u32;
        self.selection = Some(PhysicalRect::new(sel.x, sel.y, new_w, new_h));
    }

    pub fn select_all(&mut self) {
        self.selection = Some(self.desktop_bounds());
        self.drag = DragMode::Idle;
    }

    fn target_rect_or_desktop(&self) -> PhysicalRect {
        self.selection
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

    pub fn confirm_translate(&self) -> Option<CaptureOutcome> {
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::TranslateImage(rect))
    }

    pub fn confirm_long_screenshot(&self) -> Option<CaptureOutcome> {
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::LongScreenshot(rect))
    }

    pub fn confirm_record_screen(&self) -> Option<CaptureOutcome> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn test_session() -> CaptureSession {
        let bounds = PhysicalRect::new(0, 0, 1920, 1080);
        let frame = CapturedFrame::new(bounds, vec![0x80; 1920 * 1080 * 4]).unwrap();
        let monitor = MonitorInfo {
            id: 0,
            name: "DISPLAY1".into(),
            bounds,
            dpi: 96,
            is_primary: true,
        };
        CaptureSession::new(
            frame,
            vec![monitor],
            vec![SnapWindow {
                hwnd: 1,
                bounds: PhysicalRect::new(200, 200, 600, 400),
                elements: vec![
                    PhysicalRect::new(200, 200, 180, 400),
                    PhysicalRect::new(380, 200, 420, 400),
                ],
            }],
            PhysicalPoint::new(100, 100),
        )
    }

    #[test]
    fn click_snaps_smallest_ui_element() {
        let mut s = test_session();
        s.on_mouse_move(PhysicalPoint::new(250, 300));
        assert_eq!(s.hovered_snap, Some(PhysicalRect::new(200, 200, 180, 400)));

        s.on_mouse_move(PhysicalPoint::new(500, 300));
        assert_eq!(s.hovered_snap, Some(PhysicalRect::new(380, 200, 420, 400)));

        s.on_left_down(PhysicalPoint::new(500, 300));
        s.on_left_up(PhysicalPoint::new(500, 300));
        assert_eq!(s.selection, Some(PhysicalRect::new(380, 200, 420, 400)));
        assert_eq!(s.hovered_snap, None);
    }

    #[test]
    fn create_move_and_resize_selection() {
        let mut s = test_session();

        s.on_left_down(PhysicalPoint::new(100, 100));
        s.on_mouse_move(PhysicalPoint::new(300, 250));
        s.on_left_up(PhysicalPoint::new(300, 250));
        assert_eq!(s.selection, Some(PhysicalRect::new(100, 100, 200, 150)));

        s.on_left_down(PhysicalPoint::new(150, 150));
        s.on_mouse_move(PhysicalPoint::new(200, 170));
        s.on_left_up(PhysicalPoint::new(200, 170));
        assert_eq!(s.selection, Some(PhysicalRect::new(150, 120, 200, 150)));

        s.on_left_down(PhysicalPoint::new(350, 270));
        s.on_mouse_move(PhysicalPoint::new(400, 300));
        s.on_left_up(PhysicalPoint::new(400, 300));
        assert_eq!(s.selection, Some(PhysicalRect::new(150, 120, 250, 180)));
    }

    #[test]
    fn right_click_clears_first_then_cancels() {
        let mut s = test_session();
        s.selection = Some(PhysicalRect::new(10, 10, 100, 100));

        assert_eq!(s.on_right_click(), None);
        assert_eq!(s.selection, None);
        assert_eq!(s.on_right_click(), Some(CaptureOutcome::Cancelled));
    }

    #[test]
    fn wheel_cycles_snap_hierarchy_and_tab_toggles_window_mode() {
        let mut s = test_session();
        s.on_mouse_move(PhysicalPoint::new(250, 300));
        // 默认先吸附最小子元素
        assert_eq!(s.hovered_snap, Some(PhysicalRect::new(200, 200, 180, 400)));

        // 向上滚动切换到上层整窗
        assert!(s.cycle_snap_level(1));
        assert_eq!(s.hovered_snap, Some(PhysicalRect::new(200, 200, 600, 400)));

        // 向下滚动回到子元素
        assert!(s.cycle_snap_level(-1));
        assert_eq!(s.hovered_snap, Some(PhysicalRect::new(200, 200, 180, 400)));

        // Tab 切换仅窗口检测模式
        assert!(s.toggle_snap_mode());
        assert!(s.snap_window_only);
        assert_eq!(s.hovered_snap, Some(PhysicalRect::new(200, 200, 600, 400)));
    }

    #[test]
    fn drag_on_canvas_corner_handle_and_wheel_adjust_radius() {
        let mut s = test_session();
        s.selection = Some(PhysicalRect::new(100, 100, 800, 600));
        s.canvas.toggle_tool(ToolKind::Shape);

        // 画一个 300x160 矩形
        s.on_left_down(PhysicalPoint::new(200, 200));
        s.on_mouse_move(PhysicalPoint::new(500, 360));
        s.on_left_up(PhysicalPoint::new(500, 360));

        let handle = s.active_shape_corner_handle().expect("corner handle");
        assert_eq!(s.hit_active_shape(handle), Some(ShapeHit::CornerRadius));

        // 拖拽圆角控点向左 60px，应同步更新矩形圆角
        s.on_left_down(handle);
        assert_eq!(s.drag, DragMode::AdjustingCornerRadius);
        s.on_mouse_move(PhysicalPoint::new(500 - 60, handle.y));
        s.on_left_up(PhysicalPoint::new(500 - 60, handle.y));
        assert_eq!(s.canvas.shape_corner_radius, 60);

        // 悬停圆角按钮时滚轮应调整圆角而非线宽
        s.hovered_style = Some(StyleWidget::CornerRadiusBtn);
        assert!(s.handle_wheel(1));
        assert!(s.canvas.shape_corner_radius > 60);
    }

    #[test]
    fn restore_and_repeat_last_selection_clamps_to_desktop() {
        let mut s = test_session();
        assert_eq!(s.restore_last_selection(), None);

        // 超出屏幕右边界的历史选区应自动裁剪到桌面范围内
        s.apply_preferences(true, false, Some(PhysicalRect::new(1700, 100, 400, 300)));
        let restored = s.restore_last_selection().unwrap();
        assert_eq!(restored, PhysicalRect::new(1700, 100, 220, 300));
        assert_eq!(s.selection, Some(restored));
        assert_eq!(s.hovered_snap, None);

        assert_eq!(
            s.repeat_last_selection(),
            Some(CaptureOutcome::CopyImage(restored))
        );
    }
}
