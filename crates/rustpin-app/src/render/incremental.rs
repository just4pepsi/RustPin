//! 跨帧 11 图层增量脏区传播与局部重绘引擎。

use rustpin_core::{MonitorInfo, PhysicalPoint, PhysicalRect};

use crate::canvas::ShapeKind;
use crate::session::{
    ArrowHit, CaptureSession, DragMode, PolylineHit, PopupLayout, ShapeHit, ToolbarMenu,
    TopBadgeButton,
};

use super::color_picker::{collect_color_picker_bounds, draw_color_picker};
use super::compositor::*;
use super::dirty_rects::*;
use super::overlays::*;
use super::overlays::{collect_ocr_overlay_bounds, draw_ocr_overlay};
use super::shape_handles::*;
use super::style_bar::{collect_style_bar_bounds, draw_style_bar};
use super::surface::Surface;
use super::toolbar::{collect_toolbar_bounds, draw_toolbar};
use super::{MonitorCache, RenderOutput};

/// 增量脏区渲染入口：首帧执行全屏绘制并建立图层状态，后续帧仅更新高光差集与发生变更/被波及的叠加层，
/// 返回本帧需要绘制的 GDI 文本及局部 `BitBlt` 脏区列表，像素输出与全量渲染完全一致。
pub fn render_monitor_incremental(
    session: &CaptureSession,
    monitor: &MonitorInfo,
    cache: &MonitorCache,
    dst_bgra: &mut [u8],
    state: &mut MonitorRenderState,
) -> RenderOutput {
    let mb = monitor.bounds;
    let w = mb.width as usize;
    let h = mb.height as usize;
    let mon_local = PhysicalRect::new(0, 0, mb.width, mb.height);
    let scale = monitor.scale_factor().clamp(1.0, 3.0);

    let curr_highlight = session
        .active_highlight()
        .and_then(|s| s.intersect(&mb))
        .map(|s| PhysicalRect::new(s.x - mb.x, s.y - mb.y, s.width, s.height));

    let magnifier_rect = if session.show_magnifier() && mb.contains(session.cursor) {
        Some(magnifier_panel_rect(session, mb, scale))
    } else {
        None
    };

    let guide_layout = if session.show_shortcut_guide() && mb.contains(session.cursor) {
        compute_shortcut_guide_layout(session, mb, scale, magnifier_rect)
    } else {
        None
    };

    let mut curr_keys: [LayerKey; LAYER_COUNT] = std::array::from_fn(|_| LayerKey::None);
    let mut curr_rects: [Vec<PhysicalRect>; LAYER_COUNT] = std::array::from_fn(|_| Vec::new());

    // 0: 已捕获的独立系统光标层（垫在矢量标注下方，仅在开关开启且位于高亮区域内时绘制）
    let visible_cursor_clip = session.visible_cursor().and_then(|cursor| {
        let clip = session.active_highlight()?.intersect(&mb)?;
        let inter = cursor.bounds.intersect(&clip)?;
        Some((cursor, clip, inter))
    });
    if let Some((cursor, clip, inter)) = visible_cursor_clip {
        curr_keys[LAYER_CURSOR] = LayerKey::Cursor {
            bounds: cursor.bounds,
            clip_global: clip,
        };
        curr_rects[LAYER_CURSOR].push(PhysicalRect::new(
            inter.x - mb.x,
            inter.y - mb.y,
            inter.width,
            inter.height,
        ));
    }

    // 1: 标注画布层
    if let Some(sel) = session.selection {
        if session.canvas.has_renderables() {
            if let Some(inter) = sel.intersect(&mb) {
                let sel_local =
                    PhysicalRect::new(inter.x - mb.x, inter.y - mb.y, inter.width, inter.height);
                curr_keys[LAYER_CANVAS] = LayerKey::Canvas {
                    selection_local: sel_local,
                    fingerprint: session.canvas.render_fingerprint(),
                };
                curr_rects[LAYER_CANVAS].push(sel_local);
            }
        }
    }

    // 1: 悬浮线条轮廓提示层（垫在当前选中控点下方，避免遮挡活动控点）
    let hovered_line = session.hovered_line_outline();
    if let Some(ref line) = hovered_line {
        collect_hovered_line_bounds(
            line,
            mb,
            scale,
            mon_local,
            &mut curr_rects[LAYER_HOVER_LINE],
        );
        if !curr_rects[LAYER_HOVER_LINE].is_empty() {
            curr_keys[LAYER_HOVER_LINE] = LayerKey::HoveredLine(line.clone());
        }
    }

    // 1: 选区/吸附边框、8 点手柄、尺寸胶囊及圆角/持续刷新按钮层
    let region_target = session.region_frame();
    if let Some((rect, with_handles)) = region_target {
        let show_pill = session.size_editor.is_none() && !session.ocr_overlay.is_ready();
        let with_actions = with_handles && !session.quick_copy_mode;
        let popover_open = with_actions && show_pill && session.corner_radius_popover_open;
        let hovered_top_btn = session
            .hovered_top_badge
            .filter(|_| show_pill && with_handles);
        let refresh_held = with_actions && session.refresh_held;
        let show_refresh_tooltip = with_actions
            && show_pill
            && !refresh_held
            && hovered_top_btn == Some(TopBadgeButton::Refresh)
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
        curr_keys[LAYER_REGION] = LayerKey::Region {
            rect,
            with_handles,
            hovered_top_btn,
            show_pill,
            with_actions,
            corner_radius: if with_handles {
                session.capture_corner_radius
            } else {
                0
            },
            popover_open,
            refresh_held,
            refresh_spin_deg: if refresh_held {
                session.refresh_spin_deg
            } else {
                0
            },
            show_refresh_tooltip,
            corner_handle,
            hovering_corner_handle: hovering_corner,
            dragging_corner_handle: dragging_corner,
        };
        collect_region_frame_bounds(
            rect,
            mb,
            scale,
            with_handles,
            show_pill,
            with_actions,
            if with_handles {
                session.capture_corner_radius
            } else {
                0
            },
            popover_open,
            show_refresh_tooltip,
            corner_handle,
            hovering_corner,
            dragging_corner,
            &session.region_label(rect),
            mon_local,
            &mut curr_rects[LAYER_REGION],
        );
    }

    // 2: 活动图形缩放与圆角控点层 / 折线顶点控点层
    if session.selection.is_some() {
        if let Some((kind, rect, corner_radius)) = session.canvas.active_shape() {
            if rect.intersect(&mb).is_some() {
                let dragging = session.drag == DragMode::AdjustingCornerRadius;
                let hovering_corner = kind == ShapeKind::Rect
                    && (dragging
                        || session.hit_active_shape(session.cursor)
                            == Some(ShapeHit::CornerRadius));
                curr_keys[LAYER_SHAPE_HANDLES] = LayerKey::ShapeHandles {
                    kind,
                    rect,
                    corner_radius_bits: corner_radius.to_bits(),
                    dragging,
                    hovering_corner,
                };
                collect_active_shape_bounds(
                    session,
                    kind,
                    rect,
                    corner_radius,
                    mb,
                    scale,
                    mon_local,
                    &mut curr_rects[LAYER_SHAPE_HANDLES],
                );
            }
        } else if let Some(mrect) = session.canvas.active_mosaic_rect() {
            if mrect.intersect(&mb).is_some() {
                curr_keys[LAYER_SHAPE_HANDLES] = LayerKey::MosaicRectHandles { rect: mrect };
                collect_mosaic_rect_bounds(
                    mrect,
                    mb,
                    scale,
                    mon_local,
                    &mut curr_rects[LAYER_SHAPE_HANDLES],
                );
            }
        } else if let Some((start, end, control)) = session.canvas.active_arrow() {
            let hovering_curve = session.drag == DragMode::BendingArrow
                || session.hit_active_arrow(session.cursor) == Some(ArrowHit::CurveControl);
            curr_keys[LAYER_SHAPE_HANDLES] = LayerKey::ArrowHandles {
                start,
                end,
                control,
                hovering_curve,
            };
            collect_arrow_handle_bounds(
                start,
                end,
                control,
                mb,
                scale,
                mon_local,
                &mut curr_rects[LAYER_SHAPE_HANDLES],
            );
        } else if let Some(pd) = &session.canvas.polyline_draft {
            curr_keys[LAYER_SHAPE_HANDLES] = LayerKey::PolylineHandles {
                points: pd.points.clone(),
                controls: Vec::new(),
                is_draft: true,
                hovering_curve: None,
            };
            collect_polyline_handle_bounds(
                &pd.points,
                &[],
                true,
                mb,
                scale,
                mon_local,
                &mut curr_rects[LAYER_SHAPE_HANDLES],
            );
        } else if let Some((pts, ctrls)) = session.canvas.active_polyline_with_controls() {
            let hovering_curve = match session.drag {
                DragMode::BendingPolylineSegment { seg_index } => Some(seg_index),
                _ => match session.hit_active_polyline(session.cursor) {
                    Some(PolylineHit::CurveControl(idx)) => Some(idx),
                    _ => None,
                },
            };
            curr_keys[LAYER_SHAPE_HANDLES] = LayerKey::PolylineHandles {
                points: pts.to_vec(),
                controls: ctrls.to_vec(),
                is_draft: false,
                hovering_curve,
            };
            collect_polyline_handle_bounds(
                pts,
                ctrls,
                false,
                mb,
                scale,
                mon_local,
                &mut curr_rects[LAYER_SHAPE_HANDLES],
            );
        } else if let Some(trect) = session.canvas.active_text_box() {
            if trect.intersect(&mb).is_some() {
                curr_keys[LAYER_SHAPE_HANDLES] = LayerKey::TextBoxHandles {
                    rect: trect,
                    editing: session.canvas.editing_text.is_some(),
                };
                collect_text_box_bounds(
                    trect,
                    mb,
                    scale,
                    mon_local,
                    &mut curr_rects[LAYER_SHAPE_HANDLES],
                );
            }
        } else if let Some((center, size)) = session.canvas.active_step() {
            curr_keys[LAYER_SHAPE_HANDLES] = LayerKey::StepHandle { center, size };
            collect_step_handle_bounds(
                center,
                size,
                mb,
                scale,
                mon_local,
                &mut curr_rects[LAYER_SHAPE_HANDLES],
            );
        } else if let Some((center, diameter)) = session.eraser_brush_cursor() {
            curr_keys[LAYER_SHAPE_HANDLES] = LayerKey::EraserBrushCursor { center, diameter };
            collect_eraser_cursor_bounds(
                center,
                diameter,
                mb,
                scale,
                mon_local,
                &mut curr_rects[LAYER_SHAPE_HANDLES],
            );
        }
    }

    // 3: 主工具栏 + 悬浮气泡 / 下拉切换菜单层
    if session.selection.is_some() {
        if let Some(layout) = session.toolbar_layout() {
            if layout.bar_rect.intersect(&mb).is_some() {
                let (qr_text, qr_is_url, qr_index, qr_total, qr_copied) =
                    if session.toolbar_menu == ToolbarMenu::Qr {
                        session
                            .current_qr()
                            .map(|qr| {
                                (
                                    qr.text.clone(),
                                    qr.is_url,
                                    session.qr_index,
                                    session.qr_results.len(),
                                    session.qr_copied,
                                )
                            })
                            .unwrap_or_default()
                    } else {
                        Default::default()
                    };
                curr_keys[LAYER_TOOLBAR] = LayerKey::Toolbar {
                    bar_rect: layout.bar_rect,
                    active_tool: session.canvas.active_tool,
                    shape_group_tool: session.shape_group_tool,
                    pen_group_tool: session.pen_group_tool,
                    arrow_group_tool: session.arrow_group_tool,
                    text_group_tool: session.text_group_tool,
                    save_quick_mode: session.save_mode == crate::session::SaveMode::QuickSave,
                    toolbar_menu: session.toolbar_menu,
                    hovered_action: session.hovered_action,
                    can_undo: session.canvas.can_undo(),
                    whiteboard_mode: session.whiteboard_mode,
                    has_annotations: session.canvas.has_renderables(),
                    has_qr: layout.qr_button.is_some(),
                    qr_text,
                    qr_is_url,
                    qr_index,
                    qr_total,
                    qr_copied,
                    ocr_active: session.ocr_overlay.is_active(),
                };
                collect_toolbar_bounds(
                    session,
                    &layout,
                    mb,
                    scale,
                    mon_local,
                    &mut curr_rects[LAYER_TOOLBAR],
                );
            }
        }
    }

    // 4: 二级样式条 + 样式弹层
    if session.selection.is_some() {
        if let Some(tool) = session.canvas.active_tool {
            if let Some(layout) = session.style_bar_layout() {
                if layout.bar_rect.intersect(&mb).is_some() {
                    let pop = session.popup_layout();
                    let preset_hover_idx = match &pop {
                        Some(PopupLayout::Slider { presets, .. }) => presets
                            .iter()
                            .position(|&(_, _, pr)| pr.contains(session.cursor)),
                        _ => None,
                    };
                    let active_shape_max_r = session
                        .canvas
                        .active_shape()
                        .filter(|(k, _, _)| *k == ShapeKind::Rect)
                        .map(|(_, r, _)| (r.width.min(r.height) / 2).clamp(1, 200))
                        .unwrap_or(100);
                    let c = &session.canvas;
                    curr_keys[LAYER_STYLE_BAR] = LayerKey::StyleBar {
                        bar_rect: layout.bar_rect,
                        tool,
                        hovered_style: session.hovered_style,
                        popover: session.style_popover,
                        palette: c.palette,
                        color: c.active_display_color(),
                        thickness_bits: c.thickness.to_bits(),
                        shape_kind: c.shape_kind,
                        shape_filled: c.shape_filled,
                        shape_corner_radius: c.shape_corner_radius,
                        spotlight_opacity: c.spotlight_opacity,
                        spotlight_outlined: c.spotlight_outlined,
                        highlighter_mode: c.highlighter_mode,
                        highlighter_blend: c.highlighter_blend,
                        highlighter_color: c.highlighter_color,
                        highlighter_thickness: c.highlighter_thickness,
                        highlighter_palette: c.highlighter_palette,
                        line_style: c.line_style,
                        arrow_style: c.arrow_style,
                        text_size: c.text_size,
                        text_font: c.text_font.clone(),
                        text_bold: c.text_bold,
                        text_italic: c.text_italic,
                        text_outline: c.text_outline,
                        font_picker_state: session.font_picker.as_ref().map(|p| {
                            (
                                p.query.clone(),
                                p.select_all,
                                p.highlight_idx,
                                p.scroll_offset,
                                p.hovered_idx,
                            )
                        }),
                        font_scroll_dragging: matches!(
                            session.drag,
                            crate::session::DragMode::ScrollingFontList { .. }
                        ),
                        watermark_text: c.watermark_text.clone(),
                        watermark_size: c.watermark_size,
                        watermark_opacity: c.watermark_opacity,
                        watermark_angle: c.watermark_angle,
                        watermark_spacing: c.watermark_spacing,
                        editing_watermark: c.editing_watermark,
                        step_format: c.step_format,
                        step_size: c.step_size,
                        next_step: c.next_step,
                        mosaic_mode: c.mosaic_mode,
                        mosaic_effect: c.mosaic_effect,
                        mosaic_strength: c.mosaic_strength,
                        mosaic_brush_size: c.mosaic_brush_size,
                        eraser_mode: c.eraser_mode,
                        eraser_size: c.eraser_size,
                        preset_hover_idx,
                        active_shape_max_r,
                    };
                    collect_style_bar_bounds(
                        session,
                        &layout,
                        pop.as_ref(),
                        mb,
                        scale,
                        mon_local,
                        &mut curr_rects[LAYER_STYLE_BAR],
                    );
                }
            }
        }
    }

    // 5: 像素标尺层
    if session.show_ruler {
        if let Some(sel) = session.selection.and_then(|s| s.intersect(&mb)) {
            let sel_local = PhysicalRect::new(sel.x - mb.x, sel.y - mb.y, sel.width, sel.height);
            curr_keys[LAYER_RULER] = LayerKey::Ruler {
                selection_local: Some(sel_local),
                cursor_local: None,
            };
            collect_ruler_bounds(
                Some(sel_local),
                None,
                mb,
                scale,
                mon_local,
                &mut curr_rects[LAYER_RULER],
            );
        } else if mb.contains(session.cursor) {
            let cur_local = PhysicalPoint::new(session.cursor.x - mb.x, session.cursor.y - mb.y);
            curr_keys[LAYER_RULER] = LayerKey::Ruler {
                selection_local: None,
                cursor_local: Some(cur_local),
            };
            collect_ruler_bounds(
                None,
                Some(cur_local),
                mb,
                scale,
                mon_local,
                &mut curr_rects[LAYER_RULER],
            );
        }
    }

    // 6: 全局快捷键提示卡层
    if let Some(gl) = &guide_layout {
        curr_keys[LAYER_GUIDE] = LayerKey::Guide {
            panel_rect: gl.panel_rect,
            snap_window_only: session.snap_window_only,
        };
        if let Some(r) =
            shadow_bounds(gl.panel_rect, (4.0 * scale).round() as i32).intersect(&mon_local)
        {
            curr_rects[LAYER_GUIDE].push(r);
        }
    }

    // 7: 像素放大镜层
    if let Some(panel_rect) = magnifier_rect {
        curr_keys[LAYER_MAGNIFIER] = LayerKey::Magnifier {
            panel_rect,
            cursor: session.cursor,
            color_format: session.color_format,
        };
        if let Some(r) =
            shadow_bounds(panel_rect, (4.0 * scale).round() as i32).intersect(&mon_local)
        {
            curr_rects[LAYER_MAGNIFIER].push(r);
        }
    }

    // 8: 标注调色板浮窗层
    if let Some(picker) = &session.color_picker {
        if !picker.eyedropper_active && picker.layout().panel_rect.intersect(&mb).is_some() {
            curr_keys[LAYER_COLOR_PICKER] = LayerKey::ColorPicker {
                origin: picker.origin,
                hue_bits: picker.hue.to_bits(),
                sat_bits: picker.sat.to_bits(),
                val_bits: picker.val.to_bits(),
                alpha: picker.alpha,
                format: picker.format,
                format_menu_open: picker.format_menu_open,
                focus: picker.focus,
                color_text: picker.color_text.clone(),
                alpha_text: picker.alpha_text.clone(),
                select_all_pending: picker.select_all_pending,
                hovered: picker.hovered,
            };
            collect_color_picker_bounds(picker, mb, mon_local, &mut curr_rects[LAYER_COLOR_PICKER]);
        }
    }

    // 1: 原图 OCR / 翻译叠加层（扫描动画 + 可选中原文/译文卡片 + 迷你切换条）
    if session.ocr_overlay.is_active() {
        curr_keys[LAYER_OCR_OVERLAY] = LayerKey::OcrOverlay {
            revision: session.ocr_overlay.revision,
        };
        collect_ocr_overlay_bounds(
            &session.ocr_overlay,
            mb,
            scale,
            mon_local,
            &mut curr_rects[LAYER_OCR_OVERLAY],
        );
    }

    // 9: 选区尺寸与坐标内联编辑条
    if let Some(editor) = &session.size_editor {
        let panel_rect = editor.layout().panel_rect;
        if panel_rect.intersect(&mb).is_some() {
            curr_keys[LAYER_SIZE_EDITOR] = LayerKey::SizeEditor {
                panel_rect,
                w_text: editor.w_text.clone(),
                h_text: editor.h_text.clone(),
                x_text: editor.x_text.clone(),
                y_text: editor.y_text.clone(),
                focus: editor.focus,
                sel_anchor: editor.sel_anchor,
                caret: editor.caret,
                hovered: editor.hovered,
            };
            collect_size_editor_bounds(editor, mb, mon_local, &mut curr_rects[LAYER_SIZE_EDITOR]);
        }
    }

    // 首帧未初始化时执行一次全屏渲染并保存状态。
    if !state.initialized {
        let texts = render_monitor(session, monitor, cache, dst_bgra);
        state.initialized = true;
        state.prev_highlight = curr_highlight;
        state.prev_keys = curr_keys;
        state.prev_rects = curr_rects;
        return RenderOutput {
            texts,
            dirty_rects: vec![mon_local],
            full_redraw: true,
        };
    }

    // Step A: 计算底图高光区域差集（旧高光\新高光 恢复暗底，新高光\旧高光 恢复原图）。
    let mut dirty: Vec<PhysicalRect> = Vec::with_capacity(24);
    let mut to_veil = [PhysicalRect::default(); 4];
    let mut to_veil_len = 0usize;
    let mut to_raw = [PhysicalRect::default(); 4];
    let mut to_raw_len = 0usize;

    if state.prev_highlight != curr_highlight {
        match (state.prev_highlight, curr_highlight) {
            (Some(prev), Some(curr)) => {
                to_veil_len = rect_subtract_stack(prev, curr, &mut to_veil);
                to_raw_len = rect_subtract_stack(curr, prev, &mut to_raw);
            }
            (Some(prev), None) => {
                to_veil[0] = prev;
                to_veil_len = 1;
            }
            (None, Some(curr)) => {
                to_raw[0] = curr;
                to_raw_len = 1;
            }
            (None, None) => {}
        }
        for &r in &to_veil[..to_veil_len] {
            dirty.push(r);
        }
        for &r in &to_raw[..to_raw_len] {
            dirty.push(r);
        }
    }

    // Step B: 标记内容发生变化的图层，并通过不动点传播所有与脏区相交的未变图层，保证严格画家顺序。
    let mut redraw = [false; LAYER_COUNT];
    for i in 0..LAYER_COUNT {
        if curr_keys[i] != state.prev_keys[i] {
            redraw[i] = true;
            dirty.extend_from_slice(&state.prev_rects[i]);
            dirty.extend_from_slice(&curr_rects[i]);
        }
    }

    loop {
        let mut expanded = false;
        for i in 0..LAYER_COUNT {
            if redraw[i] || state.prev_rects[i].is_empty() {
                continue;
            }
            if rects_any_intersect(&state.prev_rects[i], &dirty) {
                redraw[i] = true;
                dirty.extend_from_slice(&state.prev_rects[i]);
                dirty.extend_from_slice(&curr_rects[i]);
                expanded = true;
            }
        }
        if !expanded {
            break;
        }
    }

    if dirty.is_empty() {
        return RenderOutput {
            texts: Vec::new(),
            dirty_rects: Vec::new(),
            full_redraw: false,
        };
    }

    // Step C: 先同步底图高光差集，再把所有待重绘图层的旧区域恢复为本帧干净底图。
    for &r in &to_veil[..to_veil_len] {
        copy_rect_from_slice(dst_bgra, &cache.veiled_bgra, w, r);
    }
    for &r in &to_raw[..to_raw_len] {
        copy_rect_from_snapshot(dst_bgra, &session.snapshot, cache, w, r);
    }
    for i in 0..LAYER_COUNT {
        if redraw[i] {
            for &r in &state.prev_rects[i] {
                restore_base_rect(dst_bgra, &session.snapshot, cache, w, curr_highlight, r);
            }
        }
    }

    // Step D: 按严格画家顺序 0..LAYER_COUNT 仅重绘标记为 redraw 的图层。
    let mut texts = Vec::with_capacity(8);

    if redraw[LAYER_CURSOR] {
        if let Some((cursor, clip, _)) = visible_cursor_clip {
            cursor.composite_onto_bgra(dst_bgra, w, h, PhysicalPoint::new(mb.x, mb.y), Some(clip));
        }
    }

    if redraw[LAYER_CANVAS] {
        if let Some(sel) = session.selection {
            if session.canvas.has_renderables() {
                session.render_annotations(dst_bgra, mb, sel);
            }
        }
    }

    let mut surface = Surface {
        width: w,
        height: h,
        bgra: dst_bgra,
    };

    if redraw[LAYER_HOVER_LINE] {
        if let Some(ref line) = hovered_line {
            draw_hovered_line_outline(&mut surface, line, mb, scale);
        }
    }

    if redraw[LAYER_REGION] {
        if let Some((rect, with_handles)) = region_target {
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
    }
    if redraw[LAYER_SHAPE_HANDLES] && session.selection.is_some() {
        draw_active_shape_handles(&mut surface, session, mb, scale, &mut texts);
    }
    if redraw[LAYER_TOOLBAR] && session.selection.is_some() {
        draw_toolbar(&mut surface, session, mb, scale, &mut texts);
    }
    if redraw[LAYER_STYLE_BAR] && session.selection.is_some() {
        draw_style_bar(&mut surface, session, mb, scale, &mut texts);
    }
    if redraw[LAYER_RULER] && session.show_ruler {
        draw_pixel_ruler(&mut surface, session, mb, scale, &mut texts);
    }
    if redraw[LAYER_GUIDE] {
        if let Some(gl) = &guide_layout {
            draw_shortcut_guide_with_layout(&mut surface, gl, scale, &mut texts);
        }
    }
    if redraw[LAYER_MAGNIFIER] {
        if let Some(panel_rect) = magnifier_rect {
            draw_magnifier(&mut surface, session, mb, panel_rect, scale, &mut texts);
        }
    }
    if redraw[LAYER_COLOR_PICKER] {
        if let Some(picker) = &session.color_picker {
            draw_color_picker(&mut surface, picker, mb, &mut texts);
        }
    }
    if redraw[LAYER_SIZE_EDITOR] {
        if let Some(editor) = &session.size_editor {
            draw_size_editor(&mut surface, editor, mb, &mut texts);
        }
    }
    if redraw[LAYER_OCR_OVERLAY] && session.ocr_overlay.is_active() {
        draw_ocr_overlay(
            &mut surface,
            &session.ocr_overlay,
            &session.snapshot,
            mb,
            scale,
            &mut texts,
        );
    }

    state.prev_highlight = curr_highlight;
    state.prev_keys = curr_keys;
    state.prev_rects = curr_rects;

    let dirty_rects = coalesce_dirty_rects(dirty, mon_local);
    let full_redraw = dirty_rects.len() == 1 && dirty_rects[0] == mon_local;

    RenderOutput {
        texts,
        dirty_rects,
        full_redraw,
    }
}
