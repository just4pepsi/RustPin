//! 截图会话公共枚举、布局 DTO 与拖拽/命中状态类型定义。

use rustpin_core::{PhysicalPoint, PhysicalRect};

use crate::canvas::{ArrowStyle, LineStyle, MosaicEffect, StepFormat, ToolKind};
pub(super) const HANDLE_HIT_RADIUS: i32 = 8;
pub(super) const MIN_SELECTION_PX: u32 = 2;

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
pub enum TextHit {
    LeftHandle,
    RightHandle,
    Border,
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
    CreatingTextBox {
        anchor: PhysicalPoint,
    },
    MovingText {
        origin_pos: PhysicalPoint,
        grab: PhysicalPoint,
    },
    ResizingText {
        is_left: bool,
        origin_rect: PhysicalRect,
    },
    MovingStep {
        origin_center: PhysicalPoint,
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
    ToggleWhiteboard,
    ClearCanvas,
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

    /// 演示画板顶部操作栏（精简演示高频工具：标注 + 白板切换/清空/撤销 + 贴图/保存/退出/复制）。
    pub const DEMO: [Self; 14] = [
        Self::Tool(ToolKind::Shape),
        Self::Tool(ToolKind::Pen),
        Self::Tool(ToolKind::Arrow),
        Self::Tool(ToolKind::Text),
        Self::Tool(ToolKind::Step),
        Self::Tool(ToolKind::Mosaic),
        Self::Tool(ToolKind::Eraser),
        Self::ToggleWhiteboard,
        Self::ClearCanvas,
        Self::Undo,
        Self::Pin,
        Self::Save,
        Self::Cancel,
        Self::Copy,
    ];

    /// 录屏实时标注操作栏（全套标注工具 + 清空/撤销 + 退出标注恢复穿透）。
    pub const RECORD_ANNOT: [Self; 10] = [
        Self::Tool(ToolKind::Shape),
        Self::Tool(ToolKind::Pen),
        Self::Tool(ToolKind::Arrow),
        Self::Tool(ToolKind::Text),
        Self::Tool(ToolKind::Step),
        Self::Tool(ToolKind::Mosaic),
        Self::Tool(ToolKind::Eraser),
        Self::ClearCanvas,
        Self::Undo,
        Self::Cancel,
    ];

    /// 动态读取当前用户自定义的系统快捷键，返回 `(按钮文案, 键帽切片)` 供工具栏悬浮提示使用。
    pub fn dynamic_tooltip_parts(&self) -> (&'static str, Vec<String>) {
        let sc = crate::config::current_system_shortcuts();
        let keycaps = |spec: &str| -> Vec<String> {
            rustpin_platform::format_hotkey_display(spec)
                .split('+')
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect()
        };
        let static_caps =
            |arr: &[&str]| -> Vec<String> { arr.iter().map(|s| (*s).to_string()).collect() };
        match self {
            Self::Tool(ToolKind::Shape) => ("形状", Vec::new()),
            Self::Tool(ToolKind::Pen) => ("画笔", Vec::new()),
            Self::Tool(ToolKind::Arrow) => ("箭头", static_caps(&["Shift", "3"])),
            Self::Tool(ToolKind::Polyline) => ("折线", static_caps(&["Shift", "2"])),
            Self::Tool(ToolKind::Text) => ("文本", static_caps(&["Shift", "8"])),
            Self::Tool(ToolKind::Watermark) => ("水印", static_caps(&["Shift", "-"])),
            Self::Tool(ToolKind::Step) => ("序列号", Vec::new()),
            Self::Tool(ToolKind::Mosaic) => ("马赛克", Vec::new()),
            Self::Tool(ToolKind::Eraser) => ("橡皮擦", Vec::new()),
            Self::ToggleArrowMenu => ("切换箭头 / 折线", Vec::new()),
            Self::ToggleTextMenu => ("切换文本 / 水印", Vec::new()),
            Self::SelectArrowGroupTool(_) | Self::SelectTextGroupTool(_) => ("", Vec::new()),
            Self::Undo => ("撤销", keycaps(&sc.undo)),
            Self::ToggleWhiteboard => ("切换白板 / 桌面画布", keycaps(&sc.toggle_whiteboard)),
            Self::ClearCanvas => ("清空画布", Vec::new()),
            Self::LongScreenshot => ("长截图", keycaps(&sc.long_screenshot)),
            Self::RecordScreen => ("录屏", keycaps(&sc.record_selection)),
            Self::CopyText => ("复制识别文字", keycaps(&sc.copy)),
            Self::Translate => ("翻译 / 贴字", keycaps(&sc.translate)),
            Self::QrCode => ("识别到二维码", Vec::new()),
            Self::QrCopy | Self::QrOpenUrl | Self::QrPrev | Self::QrNext => ("", Vec::new()),
            Self::Pin => ("贴图", keycaps(&sc.pin)),
            Self::Save => ("保存", keycaps(&sc.save)),
            Self::Cancel => ("取消", static_caps(&["Esc"])),
            Self::Copy => ("复制", static_caps(&["Enter"])),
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

impl StyleWidget {
    /// 返回二级样式条图标按钮的悬浮提示文案（自动弹出滑块的控件返回 `None`，避免与滑块弹层重叠）。
    pub const fn tooltip_label(self) -> Option<&'static str> {
        match self {
            Self::ShapeRect => Some("矩形"),
            Self::ShapeEllipse => Some("椭圆"),
            Self::ShapeFill => Some("填充"),
            Self::LineStylePill => Some("线条样式"),
            Self::ArrowStylePill => Some("箭头样式"),
            Self::TextBold => Some("加粗"),
            Self::TextItalic => Some("斜体"),
            Self::TextOutline => Some("文字描边"),
            Self::WatermarkAnglePill => Some("旋转角度"),
            Self::StepInc => Some("增大序号"),
            Self::StepDec => Some("减小序号"),
            Self::StepFormatPill => Some("序号格式"),
            Self::MosaicModeRect => Some("框选打码"),
            Self::MosaicModeBrush => Some("画笔涂抹"),
            Self::MosaicEffectPill => Some("打码效果"),
            Self::EraserModeRect => Some("框选擦除"),
            Self::EraserModeBrush => Some("画笔擦除"),
            Self::ActiveSwatch => Some("自定义颜色"),
            Self::ThicknessBtn
            | Self::CornerRadiusBtn
            | Self::FontSizeBtn
            | Self::WatermarkTextPill
            | Self::WatermarkOpacityBtn
            | Self::WatermarkSpacingBtn
            | Self::StepPreview
            | Self::StepSizeBtn
            | Self::InlineMosaicSlider
            | Self::ClearAllBtn
            | Self::ColorSwatch(_) => None,
        }
    }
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
        items: [(ArrowStyle, PhysicalRect); 8],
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
