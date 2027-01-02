//! 多图层状态追踪与全量渲染入口。

use rustpin_core::{MonitorInfo, PhysicalPoint, PhysicalRect, Rgba};

use crate::canvas::{
    ArrowStyle, BlendMode, LineStyle, MosaicEffect, ShapeKind, StepFormat, StrokeMode, ToolKind,
};
use crate::color_picker::{PickerColorFormat, PickerFocus, PickerHit};
use crate::session::{
    CaptureSession, ColorFormat, DragMode, HoveredLine, StylePopover, StyleWidget, ToolbarAction,
    ToolbarMenu, TopBadgeButton,
};
use crate::size_editor::{SizeEditorHit, SizeField};
use crate::text::TextRun;

use super::color_picker::draw_color_picker;
use super::dirty_rects::*;
use super::overlays::draw_ocr_overlay;
use super::overlays::*;
use super::shape_handles::*;
use super::style_bar::draw_style_bar;
use super::surface::Surface;
use super::toolbar::draw_toolbar;
use super::MonitorCache;

pub(super) const LAYER_COUNT: usize = 13;
pub(super) const LAYER_CURSOR: usize = 0;
pub(super) const LAYER_CANVAS: usize = 1;
pub(super) const LAYER_HOVER_LINE: usize = 2;
pub(super) const LAYER_OCR_OVERLAY: usize = 3;
pub(super) const LAYER_REGION: usize = 4;
pub(super) const LAYER_SHAPE_HANDLES: usize = 5;
pub(super) const LAYER_TOOLBAR: usize = 6;
pub(super) const LAYER_STYLE_BAR: usize = 7;
pub(super) const LAYER_RULER: usize = 8;
pub(super) const LAYER_GUIDE: usize = 9;
pub(super) const LAYER_MAGNIFIER: usize = 10;
pub(super) const LAYER_COLOR_PICKER: usize = 11;
pub(super) const LAYER_SIZE_EDITOR: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LayerKey {
    None,
    Cursor {
        bounds: PhysicalRect,
        clip_global: PhysicalRect,
    },
    Canvas {
        selection_local: PhysicalRect,
        fingerprint: u64,
    },
    HoveredLine(HoveredLine),
    OcrOverlay {
        revision: u64,
    },
    Region {
        rect: PhysicalRect,
        with_handles: bool,
        hovered_top_btn: Option<TopBadgeButton>,
        show_pill: bool,
        with_actions: bool,
        corner_radius: u32,
        popover_open: bool,
        refresh_held: bool,
        refresh_spin_deg: u16,
        show_refresh_tooltip: bool,
        corner_handle: Option<PhysicalPoint>,
        hovering_corner_handle: bool,
        dragging_corner_handle: bool,
    },
    ShapeHandles {
        kind: ShapeKind,
        rect: PhysicalRect,
        corner_radius_bits: u32,
        dragging: bool,
        hovering_corner: bool,
    },
    MosaicRectHandles {
        rect: PhysicalRect,
    },
    ArrowHandles {
        start: PhysicalPoint,
        end: PhysicalPoint,
        control: Option<PhysicalPoint>,
        hovering_curve: bool,
    },
    PolylineHandles {
        points: Vec<PhysicalPoint>,
        controls: Vec<Option<PhysicalPoint>>,
        is_draft: bool,
        hovering_curve: Option<usize>,
    },
    TextBoxHandles {
        rect: PhysicalRect,
        editing: bool,
    },
    StepHandle {
        center: PhysicalPoint,
        size: u32,
    },
    EraserBrushCursor {
        center: PhysicalPoint,
        diameter: u32,
    },
    Toolbar {
        bar_rect: PhysicalRect,
        active_tool: Option<ToolKind>,
        shape_group_tool: ToolKind,
        pen_group_tool: ToolKind,
        arrow_group_tool: ToolKind,
        text_group_tool: ToolKind,
        save_quick_mode: bool,
        toolbar_menu: ToolbarMenu,
        hovered_action: Option<ToolbarAction>,
        can_undo: bool,
        whiteboard_mode: bool,
        has_annotations: bool,
        has_qr: bool,
        qr_text: String,
        qr_is_url: bool,
        qr_index: usize,
        qr_total: usize,
        qr_copied: bool,
        ocr_active: bool,
    },
    StyleBar {
        bar_rect: PhysicalRect,
        tool: ToolKind,
        hovered_style: Option<StyleWidget>,
        popover: StylePopover,
        palette: [Rgba; 6],
        color: Rgba,
        thickness_bits: u32,
        shape_kind: ShapeKind,
        shape_filled: bool,
        shape_corner_radius: u32,
        spotlight_opacity: u8,
        spotlight_outlined: bool,
        highlighter_mode: StrokeMode,
        highlighter_blend: BlendMode,
        highlighter_color: Rgba,
        highlighter_thickness: u32,
        highlighter_palette: [Rgba; 6],
        line_style: LineStyle,
        arrow_style: ArrowStyle,
        text_size: u32,
        text_font: String,
        text_bold: bool,
        text_italic: bool,
        text_outline: bool,
        font_picker_state: Option<(String, bool, usize, usize, Option<usize>)>,
        font_scroll_dragging: bool,
        watermark_text: String,
        watermark_size: u32,
        watermark_opacity: u8,
        watermark_angle: i32,
        watermark_spacing: u32,
        editing_watermark: bool,
        step_format: StepFormat,
        step_size: u32,
        next_step: u32,
        mosaic_mode: StrokeMode,
        mosaic_effect: MosaicEffect,
        mosaic_strength: u32,
        mosaic_brush_size: u32,
        eraser_mode: StrokeMode,
        eraser_size: u32,
        preset_hover_idx: Option<usize>,
        active_shape_max_r: u32,
    },
    Ruler {
        selection_local: Option<PhysicalRect>,
        cursor_local: Option<PhysicalPoint>,
    },
    Guide {
        panel_rect: PhysicalRect,
        snap_window_only: bool,
    },
    Magnifier {
        panel_rect: PhysicalRect,
        cursor: PhysicalPoint,
        color_format: ColorFormat,
    },
    ColorPicker {
        origin: PhysicalPoint,
        hue_bits: u32,
        sat_bits: u32,
        val_bits: u32,
        alpha: u8,
        format: PickerColorFormat,
        format_menu_open: bool,
        focus: PickerFocus,
        color_text: String,
        alpha_text: String,
        select_all_pending: bool,
        hovered: Option<PickerHit>,
    },
    SizeEditor {
        panel_rect: PhysicalRect,
        w_text: String,
        h_text: String,
        x_text: String,
        y_text: String,
        focus: SizeField,
        sel_anchor: usize,
        caret: usize,
        hovered: Option<SizeEditorHit>,
    },
}

/// 单块显示器的跨帧增量渲染状态：记录上一帧高光区域与各叠加层的外包矩形和内容指纹，
/// 仅恢复与重绘真正变化或被波及的区域，消除高分屏选区拖拽时的全屏拷贝与全屏 BitBlt 掉帧。
pub struct MonitorRenderState {
    pub(super) initialized: bool,
    pub(super) prev_highlight: Option<PhysicalRect>,
    pub(super) prev_keys: [LayerKey; LAYER_COUNT],
    pub(super) prev_rects: [Vec<PhysicalRect>; LAYER_COUNT],
}

impl Default for MonitorRenderState {
    fn default() -> Self {
        Self {
            initialized: false,
            prev_highlight: None,
            prev_keys: std::array::from_fn(|_| LayerKey::None),
            prev_rects: std::array::from_fn(|_| Vec::new()),
        }
    }
}

pub fn render_monitor(
    session: &CaptureSession,
    monitor: &MonitorInfo,
    cache: &MonitorCache,
    dst_bgra: &mut [u8],
) -> Vec<TextRun> {
    let mb = monitor.bounds;
    let w = mb.width as usize;
    let h = mb.height as usize;
    let scale = monitor.scale_factor().clamp(1.0, 3.0);

    blit_cached_background(session, mb, cache, dst_bgra);

    if let (Some(cursor), Some(highlight)) = (session.visible_cursor(), session.active_highlight())
    {
        if let Some(clip) = highlight.intersect(&mb) {
            cursor.composite_onto_bgra(dst_bgra, w, h, PhysicalPoint::new(mb.x, mb.y), Some(clip));
        }
    }

    if let Some(sel) = session.selection {
        session.render_annotations(dst_bgra, mb, sel);
    }

    let mut surface = Surface {
        width: w,
        height: h,
        bgra: dst_bgra,
    };
    let mut texts = Vec::with_capacity(5);

    if let Some(line) = session.hovered_line_outline() {
        draw_hovered_line_outline(&mut surface, &line, mb, scale);
    }

    if let Some((rect, with_handles)) = session.region_frame() {
        let show_pill = session.size_editor.is_none() && !session.ocr_overlay.is_ready();
        let with_actions = with_handles && !session.quick_copy_mode;
        let show_refresh_tooltip = with_actions
            && show_pill
            && !session.refresh_held
            && session.hovered_top_badge == Some(TopBadgeButton::Refresh)
            && session.refresh_tooltip_visible;
        let dragging_corner = session.drag == DragMode::AdjustingSelectionCornerRadius;
        let show_corner_handle = dragging_corner || session.hovered_selection_corner;
        let corner_handle = if with_handles && show_corner_handle {
            session.selection_corner_handle()
        } else {
            None
        };
        let hovering_corner = corner_handle.is_some()
            && (dragging_corner || session.hit_selection_corner_handle(session.cursor));
        draw_region_frame(
            &mut surface,
            rect,
            mb,
            scale,
            with_handles,
            session
                .hovered_top_badge
                .filter(|_| show_pill && with_handles),
            show_pill,
            with_actions,
            session.capture_corner_radius,
            with_actions && session.corner_radius_popover_open,
            with_actions && session.refresh_held,
            session.refresh_spin_deg,
            show_refresh_tooltip,
            corner_handle,
            hovering_corner,
            dragging_corner,
            &session.region_label(rect),
            &mut texts,
        );
    }
    if session.selection.is_some() {
        draw_active_shape_handles(&mut surface, session, mb, scale, &mut texts);
        draw_toolbar(&mut surface, session, mb, scale, &mut texts);
        draw_style_bar(&mut surface, session, mb, scale, &mut texts);
    }

    if session.show_ruler {
        draw_pixel_ruler(&mut surface, session, mb, scale, &mut texts);
    }

    let magnifier_rect = if session.show_magnifier() && mb.contains(session.cursor) {
        Some(magnifier_panel_rect(session, mb, scale))
    } else {
        None
    };

    if session.show_shortcut_guide() && mb.contains(session.cursor) {
        draw_shortcut_guide(&mut surface, session, mb, scale, magnifier_rect, &mut texts);
    }

    if let Some(panel_rect) = magnifier_rect {
        draw_magnifier(&mut surface, session, mb, panel_rect, scale, &mut texts);
    }

    if let Some(picker) = &session.color_picker {
        draw_color_picker(&mut surface, picker, mb, &mut texts);
    }

    if let Some(editor) = &session.size_editor {
        draw_size_editor(&mut surface, editor, mb, &mut texts);
    }
    if session.ocr_overlay.is_active() {
        draw_ocr_overlay(
            &mut surface,
            &session.ocr_overlay,
            &session.snapshot,
            mb,
            scale,
            &mut texts,
        );
    }

    texts
}
