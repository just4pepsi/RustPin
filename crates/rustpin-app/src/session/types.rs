//! 截图会话公共枚举、布局 DTO 与拖拽/命中状态类型定义。

use rustpin_core::{PhysicalPoint, PhysicalRect};

use crate::canvas::{
    ArrowStyle, BlendMode, LineStyle, MosaicEffect, ShapeKind, StepFormat, ToolKind,
};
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
    SpotlightOpacity,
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

/// 二级编辑中鼠标悬浮命中的可编辑标注（箭头、折线/直线、矩形/椭圆）轮廓描述，用于绘制悬浮高亮提示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HoveredLine {
    Arrow {
        start: PhysicalPoint,
        end: PhysicalPoint,
        control: Option<PhysicalPoint>,
        thickness_bits: u32,
        is_active: bool,
    },
    Polyline {
        points: Vec<PhysicalPoint>,
        controls: Vec<Option<PhysicalPoint>>,
        thickness_bits: u32,
        is_active: bool,
    },
    Shape {
        kind: ShapeKind,
        rect: PhysicalRect,
        thickness_bits: u32,
        corner_radius_bits: u32,
        is_active: bool,
    },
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
    ScrollingFontList {
        grab_offset_y: i32,
    },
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
    ShapeGroup,
    PenGroup,
    ArrowGroup,
    TextGroup,
    SaveGroup,
    Qr,
}

/// 主工具栏「保存」组合按钮当前记住的默认动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveMode {
    /// 弹出系统另存为对话框。
    SaveAs,
    /// 直接保存到配置的默认保存目录（不弹窗）。
    QuickSave,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarAction {
    Tool(ToolKind),
    ToggleShapeMenu,
    TogglePenMenu,
    ToggleArrowMenu,
    ToggleTextMenu,
    ToggleSaveMenu,
    SelectShapeGroupTool(ToolKind),
    SelectPenGroupTool(ToolKind),
    SelectArrowGroupTool(ToolKind),
    SelectTextGroupTool(ToolKind),
    SelectSaveGroupMode(SaveMode),
    Undo,
    ToggleWhiteboard,
    ClearCanvas,
    LongScreenshot,
    RecordScreen,
    Ocr,
    Translate,
    QrCode,
    QrCopy,
    QrOpenUrl,
    QrPrev,
    QrNext,
    Pin,
    Save,
    QuickSave,
    Copy,
    Cancel,
}

impl ToolbarAction {
    /// 返回主工具栏按钮的悬浮提示文案与快捷键角标。
    pub const fn tooltip(self) -> Option<(&'static str, &'static [&'static str])> {
        match self {
            Self::Tool(ToolKind::Pen) => Some(("画笔", &[])),
            Self::Tool(ToolKind::Highlighter) => Some(("荧光笔", &[])),
            Self::Tool(ToolKind::Arrow) => Some(("箭头", &[])),
            Self::Tool(ToolKind::Polyline) => Some(("折线", &[])),
            Self::Tool(ToolKind::Shape) => Some(("几何图形", &[])),
            Self::Tool(ToolKind::Spotlight) => Some(("聚光灯", &[])),
            Self::Tool(ToolKind::Mosaic) => Some(("马赛克", &[])),
            Self::Tool(ToolKind::Eraser) => Some(("橡皮擦", &[])),
            Self::Tool(ToolKind::Text) => Some(("文本", &[])),
            Self::Tool(ToolKind::Watermark) => Some(("水印", &[])),
            Self::Tool(ToolKind::Step) => Some(("序号", &[])),
            Self::ToggleShapeMenu => Some(("切换几何图形 / 聚光灯", &[])),
            Self::TogglePenMenu => Some(("切换画笔 / 荧光笔", &[])),
            Self::ToggleArrowMenu => Some(("切换箭头 / 折线", &[])),
            Self::ToggleTextMenu => Some(("切换文本 / 水印", &[])),
            Self::ToggleSaveMenu => Some(("切换另存为 / 快速保存", &[])),
            Self::Undo => Some(("撤销", &["Ctrl", "Z"])),
            Self::ToggleWhiteboard => Some(("白板模式", &[])),
            Self::ClearCanvas => Some(("清空标注", &[])),
            Self::LongScreenshot => Some(("长截图", &[])),
            Self::RecordScreen => Some(("屏幕录制", &[])),
            Self::Ocr => Some(("识别文字", &["O"])),
            Self::Translate => Some(("翻译", &["T"])),
            Self::QrCode => Some(("二维码", &[])),
            Self::Pin => Some(("贴图", &[])),
            Self::Save => Some(("另存为", &["Ctrl", "S"])),
            Self::QuickSave => Some(("快速保存", &[])),
            Self::Copy => Some(("复制", &["Ctrl", "C"])),
            Self::Cancel => Some(("取消", &["Esc"])),
            Self::SelectShapeGroupTool(_)
            | Self::SelectPenGroupTool(_)
            | Self::SelectArrowGroupTool(_)
            | Self::SelectTextGroupTool(_)
            | Self::SelectSaveGroupMode(_)
            | Self::QrCopy
            | Self::QrOpenUrl
            | Self::QrPrev
            | Self::QrNext => None,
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
    pub buttons: Vec<ToolbarButton>,
    pub qr_button: Option<PhysicalRect>,
    pub shape_chevron_rect: Option<PhysicalRect>,
    pub pen_chevron_rect: Option<PhysicalRect>,
    pub arrow_chevron_rect: Option<PhysicalRect>,
    pub text_chevron_rect: Option<PhysicalRect>,
    pub save_chevron_rect: Option<PhysicalRect>,
    pub dividers: Vec<i32>,
}

pub struct ToolbarMenuLayout {
    pub kind: ToolbarMenu,
    pub rect: PhysicalRect,
    pub items: [(ToolKind, &'static str, &'static str, PhysicalRect); 2],
}

pub struct SaveMenuLayout {
    pub rect: PhysicalRect,
    pub items: [(SaveMode, &'static str, &'static str, PhysicalRect); 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StylePopover {
    None,
    LineStyle,
    ArrowStyle,
    FontFamily,
    StepFormat,
    MosaicEffect,
    BlendMode,
    Slider(SliderTarget),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleWidget {
    ShapeRect,
    ShapeEllipse,
    ShapeFill,
    SpotlightOutline,
    InlineSpotlightSlider,
    HighlighterModeRect,
    HighlighterModeBrush,
    BlendModePill,
    LineStylePill,
    ArrowStylePill,
    ThicknessBtn,
    CornerRadiusBtn,
    FontFamilyBtn,
    TextBold,
    TextItalic,
    TextOutline,
    FontSizeBtn,
    WatermarkTextPill,
    WatermarkOpacityBtn,
    WatermarkAnglePill,
    WatermarkSpacingBtn,
    WatermarkClearBtn,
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
            Self::SpotlightOutline => Some("描边"),
            Self::HighlighterModeRect => Some("矩形高亮"),
            Self::HighlighterModeBrush => Some("画笔涂抹"),
            Self::BlendModePill => Some("混合模式（正片叠底 / 常规）"),
            Self::LineStylePill => Some("线条样式"),
            Self::ArrowStylePill => Some("箭头样式"),
            Self::FontFamilyBtn => Some("字体（点击选择或输入搜索）"),
            Self::TextBold => Some("加粗"),
            Self::TextItalic => Some("斜体"),
            Self::TextOutline => Some("文字描边"),
            Self::WatermarkAnglePill => Some("旋转角度"),
            Self::WatermarkClearBtn => Some("关闭并移除水印"),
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
            | Self::InlineSpotlightSlider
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StyleAction {
    Widget(StyleWidget),
    SelectLineStyle(LineStyle),
    SelectArrowStyle(ArrowStyle),
    SelectFont(String),
    SelectStepFormat(StepFormat),
    SelectMosaicEffect(MosaicEffect),
    SelectBlendMode(BlendMode),
    SetCornerRadius(u32),
    SetCornerRadiusFull,
    DragSlider(SliderTarget),
    DragFontScroll,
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
    FontList {
        rect: PhysicalRect,
        scale: f32,
        /// `(绝对索引, family, display, row_rect)`
        items: Vec<(usize, String, String, PhysicalRect)>,
        scroll_offset: usize,
        total_count: usize,
        max_visible: usize,
        highlight_idx: usize,
        hovered_idx: Option<usize>,
    },
    StepFormats {
        rect: PhysicalRect,
        items: [(StepFormat, PhysicalRect); 5],
    },
    MosaicEffects {
        rect: PhysicalRect,
        items: [(MosaicEffect, PhysicalRect); 2],
    },
    BlendModes {
        rect: PhysicalRect,
        items: [(BlendMode, PhysicalRect); 2],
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
    QuickSaveImage(PhysicalRect),
    PinImage(PhysicalRect),
    PinTranslatedImage(PhysicalRect),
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
