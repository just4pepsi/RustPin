//! 二级样式条、滑块/列表弹层及指示箭头渲染与脏区收集。

use rustpin_core::PhysicalRect;

use crate::canvas::{ShapeKind, StrokeMode};
use crate::floating_ui::{draw_tooltip_card, measure_tooltip};
use crate::icons::{
    draw_checkmark_icon, draw_corner_radius_icon, draw_mode_brush_icon, draw_mode_rect_icon,
    draw_opacity_icon, draw_shape_ellipse_icon, draw_shape_rect_icon, draw_spacing_icon,
    draw_text_bold_icon, draw_text_italic_icon, draw_text_outline_icon, draw_thickness_icon,
};
use crate::session::{CaptureSession, PopupLayout, SliderTarget, StylePopover, StyleWidget};
use crate::text::{TextAlign, TextRun, TextStyle};
use crate::theme::{ToolbarTheme, DANGER, WHITE};

use super::color_picker::draw_swatch_checkerboard;
use super::primitives::{
    draw_arrow_style_preview, draw_chevron, draw_line_style_preview, draw_slider_track,
};
use super::surface::Surface;
use super::{push_clamped, shadow_bounds};
/// 计算二级样式条按钮的悬浮提示气泡位置：优先朝远离主工具栏一侧弹出，触边自动翻转。
fn compute_style_tooltip_rect(
    session: &CaptureSession,
    layout: &crate::session::StyleBarLayout,
    bar_local: PhysicalRect,
    item_local: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
    tip_size: (i32, i32),
) -> PhysicalRect {
    let (tip_w, tip_h) = tip_size;
    let theme = ToolbarTheme::for_scale(scale);
    let tip_x = (item_local.x + item_local.width as i32 / 2 - tip_w / 2)
        .clamp(8, (mb.width as i32 - tip_w - 8).max(8));
    let tip_gap = theme.tooltip_gap;
    let prefer_above = session
        .toolbar_layout()
        .is_some_and(|tb| tb.bar_rect.y >= layout.bar_rect.bottom());
    let below_y = bar_local.bottom() + tip_gap;
    let above_y = bar_local.y - tip_gap - tip_h;
    let tip_y = if prefer_above {
        if above_y >= 4 {
            above_y
        } else {
            below_y.min((mb.height as i32 - tip_h - 4).max(4))
        }
    } else if below_y + tip_h <= mb.height as i32 - 4 {
        below_y
    } else if above_y >= 4 {
        above_y
    } else {
        below_y.min((mb.height as i32 - tip_h - 4).max(4))
    };
    PhysicalRect::new(tip_x, tip_y, tip_w as u32, tip_h as u32)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_style_bar_bounds(
    session: &CaptureSession,
    layout: &crate::session::StyleBarLayout,
    popup: Option<&PopupLayout>,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let bar_local = PhysicalRect::new(
        layout.bar_rect.x - mb.x,
        layout.bar_rect.y - mb.y,
        layout.bar_rect.width,
        layout.bar_rect.height,
    );
    push_clamped(
        out,
        shadow_bounds(bar_local, (2.5 * scale).round() as i32),
        mon_local,
    );

    if let Some(pop) = popup {
        let (gr, extra_caret) = match pop {
            PopupLayout::LineStyles { rect, .. }
            | PopupLayout::ArrowStyles { rect, .. }
            | PopupLayout::StepFormats { rect, .. }
            | PopupLayout::MosaicEffects { rect, .. } => (*rect, 0),
            PopupLayout::Slider { rect, .. } => (*rect, (5.5 * scale).round().max(4.0) as i32 + 3),
        };
        let local_pop = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
        let mut sb = shadow_bounds(local_pop, (3.0 * scale).round() as i32);
        if extra_caret > 0 {
            sb = PhysicalRect::new(
                sb.x,
                sb.y - extra_caret,
                sb.width,
                sb.height + (extra_caret * 2) as u32,
            );
        }
        push_clamped(out, sb, mon_local);
        return;
    }

    if let Some(hovered_widget) = session.hovered_style {
        if let Some(label) = hovered_widget.tooltip_label() {
            if let Some(it) = layout.items.iter().find(|it| it.widget == hovered_widget) {
                let item_local = PhysicalRect::new(
                    it.rect.x - mb.x,
                    it.rect.y - mb.y,
                    it.rect.width,
                    it.rect.height,
                );
                let (tip_w, tip_h, _, _) = measure_tooltip(label, &[], scale);
                let tip_rect = compute_style_tooltip_rect(
                    session,
                    layout,
                    bar_local,
                    item_local,
                    mb,
                    scale,
                    (tip_w, tip_h),
                );
                push_clamped(
                    out,
                    shadow_bounds(tip_rect, (2.5 * scale).round() as i32),
                    mon_local,
                );
            }
        }
    }
}

pub(super) fn draw_style_bar(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let Some(layout) = session.style_bar_layout() else {
        return;
    };
    let bar_global = layout.bar_rect;
    if bar_global.intersect(&mb).is_none() {
        return;
    }

    let bar_local = PhysicalRect::new(
        bar_global.x - mb.x,
        bar_global.y - mb.y,
        bar_global.width,
        bar_global.height,
    );
    let radius = 10.0 * scale;
    let swatch_r = 7.0 * scale;

    surface.draw_soft_shadow(bar_local, radius, (2.5 * scale).round() as i32);
    surface.fill_rounded_rect(bar_local, radius, crate::theme::palette().toolbar_bg);
    surface.stroke_rounded_rect(bar_local, radius, 1.0, crate::theme::palette().border);

    let div_y = bar_local.y + (8.0 * scale).round() as i32;
    let div_h = (bar_local.height as i32 - (16.0 * scale).round() as i32).max(4);
    for &dx in &layout.dividers {
        surface.fill_rect(dx - mb.x, div_y, 1, div_h, crate::theme::palette().border);
    }

    let mut hovered_tip: Option<(&'static str, PhysicalRect)> = None;
    for item in &layout.items {
        let local = PhysicalRect::new(
            item.rect.x - mb.x,
            item.rect.y - mb.y,
            item.rect.width,
            item.rect.height,
        );
        let cx = local.x as f32 + local.width as f32 * 0.5;
        let cy = local.y as f32 + local.height as f32 * 0.5;
        let is_hovered = session.hovered_style == Some(item.widget);
        if is_hovered {
            if let Some(label) = item.widget.tooltip_label() {
                hovered_tip = Some((label, local));
            }
        }

        match item.widget {
            StyleWidget::ShapeRect => {
                let active = session.canvas.shape_kind == ShapeKind::Rect;
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, crate::theme::palette().active);
                    crate::theme::accent()
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(
                            local,
                            6.0 * scale,
                            crate::theme::palette().hover,
                        );
                    }
                    crate::theme::palette().text
                };
                draw_shape_rect_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::ShapeEllipse => {
                let active = session.canvas.shape_kind == ShapeKind::Ellipse;
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, crate::theme::palette().active);
                    crate::theme::accent()
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(
                            local,
                            6.0 * scale,
                            crate::theme::palette().hover,
                        );
                    }
                    crate::theme::palette().text
                };
                draw_shape_ellipse_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::ShapeFill => {
                let filled = session.canvas.shape_filled;
                let box_sz = (15.0 * scale).round() as u32;
                let bx = local.x + (3.0 * scale).round() as i32;
                let by = local.y + (local.height as i32 - box_sz as i32) / 2;
                let box_rc = PhysicalRect::new(bx, by, box_sz, box_sz);
                if filled {
                    surface.fill_rounded_rect(box_rc, 4.0 * scale, crate::theme::accent());
                    let mcx = bx as f32 + box_sz as f32 * 0.5;
                    let mcy = by as f32 + box_sz as f32 * 0.5;
                    draw_checkmark_icon(surface, mcx, mcy, box_sz as f32 * 0.85, WHITE);
                } else {
                    surface.stroke_rounded_rect(
                        box_rc,
                        4.0 * scale,
                        1.4 * scale,
                        crate::theme::palette().grip,
                    );
                }
                texts.push(TextRun {
                    x: bx + box_sz as i32 + (4.0 * scale).round() as i32,
                    y: local.y,
                    width: (local.width as i32 - box_sz as i32 - (6.0 * scale).round() as i32)
                        .max(20),
                    height: local.height as i32,
                    text: "填充".into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Left,
                    color: if filled {
                        crate::theme::accent()
                    } else {
                        crate::theme::palette().text
                    },
                });
            }
            StyleWidget::LineStylePill => {
                surface.fill_rounded_rect(
                    local,
                    local.height as f32 * 0.5,
                    crate::theme::palette().hover,
                );
                draw_line_style_preview(
                    surface,
                    local.x as f32 + 10.0 * scale,
                    local.right() as f32 - 22.0 * scale,
                    cy,
                    session.canvas.line_style,
                    (1.6 * scale).max(1.4),
                    crate::theme::palette().text,
                );
                draw_chevron(
                    surface,
                    local.right() as f32 - 12.0 * scale,
                    cy,
                    scale,
                    session.style_popover == StylePopover::LineStyle,
                );
            }
            StyleWidget::ArrowStylePill => {
                surface.fill_rounded_rect(
                    local,
                    local.height as f32 * 0.5,
                    crate::theme::palette().hover,
                );
                draw_arrow_style_preview(
                    surface,
                    local.x as f32 + 10.0 * scale,
                    local.right() as f32 - 22.0 * scale,
                    cy,
                    session.canvas.arrow_style,
                    (1.6 * scale).max(1.4),
                    crate::theme::palette().text,
                );
                draw_chevron(
                    surface,
                    local.right() as f32 - 12.0 * scale,
                    cy,
                    scale,
                    session.style_popover == StylePopover::ArrowStyle,
                );
            }
            StyleWidget::ThicknessBtn => {
                let active = session.style_popover == StylePopover::Slider(SliderTarget::MainSize);
                let icon_color = if active || is_hovered {
                    crate::theme::accent()
                } else {
                    crate::theme::palette().text
                };
                draw_thickness_icon(
                    surface,
                    local.x as f32 + 11.0 * scale,
                    cy,
                    scale,
                    icon_color,
                );
                let vx = local.x + (23.0 * scale).round() as i32;
                let vw = (local.width as i32 - (23.0 * scale).round() as i32).max(26);
                let vrc = PhysicalRect::new(vx, local.y, vw as u32, local.height);
                surface.fill_rounded_rect(
                    vrc,
                    6.0 * scale,
                    if active || is_hovered {
                        crate::theme::palette().active
                    } else {
                        crate::theme::palette().hover
                    },
                );
                texts.push(TextRun {
                    x: vrc.x,
                    y: vrc.y,
                    width: vrc.width as i32,
                    height: vrc.height as i32,
                    text: format!("{}", session.canvas.current_size_value()),
                    style: TextStyle::UiValue,
                    align: TextAlign::Center,
                    color: if active {
                        crate::theme::accent()
                    } else {
                        crate::theme::palette().text
                    },
                });
            }
            StyleWidget::CornerRadiusBtn => {
                let active =
                    session.style_popover == StylePopover::Slider(SliderTarget::CornerRadius);
                let icon_color = if active || is_hovered {
                    crate::theme::accent()
                } else {
                    crate::theme::palette().text
                };
                draw_corner_radius_icon(
                    surface,
                    local.x as f32 + 11.5 * scale,
                    cy,
                    scale,
                    icon_color,
                );
                let vx = local.x + (24.0 * scale).round() as i32;
                let vw = (local.width as i32 - (24.0 * scale).round() as i32).max(28);
                let vrc = PhysicalRect::new(vx, local.y, vw as u32, local.height);
                surface.fill_rounded_rect(
                    vrc,
                    6.0 * scale,
                    if active || is_hovered {
                        crate::theme::palette().active
                    } else {
                        crate::theme::palette().hover
                    },
                );
                texts.push(TextRun {
                    x: vrc.x,
                    y: vrc.y,
                    width: vrc.width as i32,
                    height: vrc.height as i32,
                    text: format!("{}", session.canvas.shape_corner_radius),
                    style: TextStyle::UiValue,
                    align: TextAlign::Center,
                    color: if active {
                        crate::theme::accent()
                    } else {
                        crate::theme::palette().text
                    },
                });
            }
            StyleWidget::TextBold => {
                let active = session.canvas.text_bold;
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, crate::theme::palette().active);
                    crate::theme::accent()
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(
                            local,
                            6.0 * scale,
                            crate::theme::palette().hover,
                        );
                    }
                    crate::theme::palette().text
                };
                draw_text_bold_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::TextItalic => {
                let active = session.canvas.text_italic;
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, crate::theme::palette().active);
                    crate::theme::accent()
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(
                            local,
                            6.0 * scale,
                            crate::theme::palette().hover,
                        );
                    }
                    crate::theme::palette().text
                };
                draw_text_italic_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::TextOutline => {
                let active = session.canvas.text_outline;
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, crate::theme::palette().active);
                    crate::theme::accent()
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(
                            local,
                            6.0 * scale,
                            crate::theme::palette().hover,
                        );
                    }
                    crate::theme::palette().text
                };
                draw_text_outline_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::FontSizeBtn => {
                let active = session.style_popover == StylePopover::Slider(SliderTarget::MainSize);
                surface.fill_rounded_rect(
                    local,
                    local.height as f32 * 0.5,
                    if active || is_hovered {
                        crate::theme::palette().active
                    } else {
                        crate::theme::palette().hover
                    },
                );
                texts.push(TextRun {
                    x: local.x + (4.0 * scale).round() as i32,
                    y: local.y,
                    width: (local.width as i32 - (22.0 * scale).round() as i32).max(24),
                    height: local.height as i32,
                    text: format!("{}", session.canvas.current_size_value()),
                    style: TextStyle::UiValue,
                    align: TextAlign::Center,
                    color: if active {
                        crate::theme::accent()
                    } else {
                        crate::theme::palette().text
                    },
                });
                draw_chevron(
                    surface,
                    local.right() as f32 - 11.0 * scale,
                    cy,
                    scale,
                    active,
                );
            }
            StyleWidget::WatermarkTextPill => {
                let editing = session.canvas.editing_watermark;
                surface.fill_rounded_rect(
                    local,
                    6.0 * scale,
                    if editing {
                        WHITE
                    } else if is_hovered {
                        crate::theme::palette().active
                    } else {
                        crate::theme::palette().hover
                    },
                );
                surface.stroke_rounded_rect(
                    local,
                    6.0 * scale,
                    if editing { 1.4 } else { 1.0 },
                    if editing {
                        crate::theme::accent()
                    } else {
                        crate::theme::palette().border
                    },
                );
                let display = if editing {
                    format!("{}|", session.canvas.watermark_text)
                } else if session.canvas.watermark_text.is_empty() {
                    "点击输入水印".into()
                } else {
                    session.canvas.watermark_text.clone()
                };
                texts.push(TextRun {
                    x: local.x + (8.0 * scale).round() as i32,
                    y: local.y,
                    width: (local.width as i32 - (16.0 * scale).round() as i32).max(24),
                    height: local.height as i32,
                    text: display,
                    style: TextStyle::UiCaption,
                    align: TextAlign::LeftEllipsis,
                    color: if session.canvas.watermark_text.is_empty() && !editing {
                        crate::theme::palette().text_hint
                    } else {
                        crate::theme::palette().text
                    },
                });
            }
            StyleWidget::WatermarkOpacityBtn => {
                let active =
                    session.style_popover == StylePopover::Slider(SliderTarget::WatermarkOpacity);
                let icon_color = if active || is_hovered {
                    crate::theme::accent()
                } else {
                    crate::theme::palette().text
                };
                draw_opacity_icon(
                    surface,
                    local.x as f32 + 11.0 * scale,
                    cy,
                    scale,
                    icon_color,
                );
                let vx = local.x + (23.0 * scale).round() as i32;
                let vw = (local.width as i32 - (23.0 * scale).round() as i32).max(28);
                let vrc = PhysicalRect::new(vx, local.y, vw as u32, local.height);
                surface.fill_rounded_rect(
                    vrc,
                    6.0 * scale,
                    if active || is_hovered {
                        crate::theme::palette().active
                    } else {
                        crate::theme::palette().hover
                    },
                );
                texts.push(TextRun {
                    x: vrc.x,
                    y: vrc.y,
                    width: vrc.width as i32,
                    height: vrc.height as i32,
                    text: format!("{}%", session.canvas.watermark_opacity),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: if active {
                        crate::theme::accent()
                    } else {
                        crate::theme::palette().text
                    },
                });
            }
            StyleWidget::WatermarkAnglePill => {
                surface.fill_rounded_rect(
                    local,
                    local.height as f32 * 0.5,
                    if is_hovered {
                        crate::theme::palette().active
                    } else {
                        crate::theme::palette().hover
                    },
                );
                texts.push(TextRun {
                    x: local.x,
                    y: local.y,
                    width: local.width as i32,
                    height: local.height as i32,
                    text: format!("{}°", session.canvas.watermark_angle),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: if is_hovered {
                        crate::theme::accent()
                    } else {
                        crate::theme::palette().text
                    },
                });
            }
            StyleWidget::WatermarkSpacingBtn => {
                let active =
                    session.style_popover == StylePopover::Slider(SliderTarget::WatermarkSpacing);
                let icon_color = if active || is_hovered {
                    crate::theme::accent()
                } else {
                    crate::theme::palette().text
                };
                draw_spacing_icon(
                    surface,
                    local.x as f32 + 11.0 * scale,
                    cy,
                    scale,
                    icon_color,
                );
                let vx = local.x + (23.0 * scale).round() as i32;
                let vw = (local.width as i32 - (23.0 * scale).round() as i32).max(26);
                let vrc = PhysicalRect::new(vx, local.y, vw as u32, local.height);
                surface.fill_rounded_rect(
                    vrc,
                    6.0 * scale,
                    if active || is_hovered {
                        crate::theme::palette().active
                    } else {
                        crate::theme::palette().hover
                    },
                );
                texts.push(TextRun {
                    x: vrc.x,
                    y: vrc.y,
                    width: vrc.width as i32,
                    height: vrc.height as i32,
                    text: format!("{}", session.canvas.watermark_spacing),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: if active {
                        crate::theme::accent()
                    } else {
                        crate::theme::palette().text
                    },
                });
            }
            StyleWidget::StepPreview => {
                surface.fill_circle(cx, cy, 12.0 * scale, crate::theme::palette().text);
                texts.push(TextRun {
                    x: local.x,
                    y: local.y,
                    width: local.width as i32,
                    height: local.height as i32,
                    text: session
                        .canvas
                        .step_format
                        .format_value(session.canvas.next_step),
                    style: TextStyle::UiValue,
                    align: TextAlign::Center,
                    color: WHITE,
                });
            }
            StyleWidget::StepInc => {
                if is_hovered {
                    surface.fill_rounded_rect(local, 5.0 * scale, crate::theme::palette().hover);
                }
                draw_chevron(surface, cx, cy, scale, true);
            }
            StyleWidget::StepDec => {
                if is_hovered {
                    surface.fill_rounded_rect(local, 5.0 * scale, crate::theme::palette().hover);
                }
                draw_chevron(surface, cx, cy, scale, false);
            }
            StyleWidget::StepFormatPill => {
                let open = session.style_popover == StylePopover::StepFormat;
                surface.fill_rounded_rect(
                    local,
                    local.height as f32 * 0.5,
                    if open || is_hovered {
                        crate::theme::palette().active
                    } else {
                        crate::theme::palette().hover
                    },
                );
                texts.push(TextRun {
                    x: local.x + (6.0 * scale).round() as i32,
                    y: local.y,
                    width: (local.width as i32 - (22.0 * scale).round() as i32).max(28),
                    height: local.height as i32,
                    text: session.canvas.step_format.preview_label().into(),
                    style: TextStyle::UiValue,
                    align: TextAlign::Center,
                    color: crate::theme::accent(),
                });
                draw_chevron(
                    surface,
                    local.right() as f32 - 10.0 * scale,
                    cy,
                    scale,
                    open,
                );
            }
            StyleWidget::StepSizeBtn => {
                let active = session.style_popover == StylePopover::Slider(SliderTarget::MainSize);
                let icon_color = if active || is_hovered {
                    crate::theme::accent()
                } else {
                    crate::theme::palette().text
                };
                draw_thickness_icon(
                    surface,
                    local.x as f32 + 11.0 * scale,
                    cy,
                    scale,
                    icon_color,
                );
                let vx = local.x + (23.0 * scale).round() as i32;
                let vw = (local.width as i32 - (23.0 * scale).round() as i32).max(26);
                let vrc = PhysicalRect::new(vx, local.y, vw as u32, local.height);
                surface.fill_rounded_rect(
                    vrc,
                    6.0 * scale,
                    if active || is_hovered {
                        crate::theme::palette().active
                    } else {
                        crate::theme::palette().hover
                    },
                );
                texts.push(TextRun {
                    x: vrc.x,
                    y: vrc.y,
                    width: vrc.width as i32,
                    height: vrc.height as i32,
                    text: format!("{}", session.canvas.step_size),
                    style: TextStyle::UiValue,
                    align: TextAlign::Center,
                    color: if active {
                        crate::theme::accent()
                    } else {
                        crate::theme::palette().text
                    },
                });
            }
            StyleWidget::MosaicModeRect | StyleWidget::EraserModeRect => {
                let active = match item.widget {
                    StyleWidget::MosaicModeRect => session.canvas.mosaic_mode == StrokeMode::Rect,
                    StyleWidget::EraserModeRect => session.canvas.eraser_mode == StrokeMode::Rect,
                    _ => false,
                };
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, crate::theme::palette().active);
                    crate::theme::accent()
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(
                            local,
                            6.0 * scale,
                            crate::theme::palette().hover,
                        );
                    }
                    crate::theme::palette().text
                };
                draw_mode_rect_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::MosaicModeBrush | StyleWidget::EraserModeBrush => {
                let active = match item.widget {
                    StyleWidget::MosaicModeBrush => session.canvas.mosaic_mode == StrokeMode::Brush,
                    StyleWidget::EraserModeBrush => session.canvas.eraser_mode == StrokeMode::Brush,
                    _ => false,
                };
                let c = if active {
                    surface.fill_rounded_rect(local, 6.0 * scale, crate::theme::palette().active);
                    crate::theme::accent()
                } else {
                    if is_hovered {
                        surface.fill_rounded_rect(
                            local,
                            6.0 * scale,
                            crate::theme::palette().hover,
                        );
                    }
                    crate::theme::palette().text
                };
                draw_mode_brush_icon(surface, cx, cy, scale, c);
            }
            StyleWidget::MosaicEffectPill => {
                surface.fill_rounded_rect(
                    local,
                    local.height as f32 * 0.5,
                    crate::theme::palette().hover,
                );
                texts.push(TextRun {
                    x: local.x + (8.0 * scale).round() as i32,
                    y: local.y,
                    width: (local.width as i32 - (24.0 * scale).round() as i32).max(28),
                    height: local.height as i32,
                    text: session.canvas.mosaic_effect.label().into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: crate::theme::palette().text,
                });
                draw_chevron(
                    surface,
                    local.right() as f32 - 11.0 * scale,
                    cy,
                    scale,
                    session.style_popover == StylePopover::MosaicEffect,
                );
            }
            StyleWidget::InlineMosaicSlider => {
                draw_slider_track(surface, local, scale, 4, 48, session.canvas.mosaic_strength);
            }
            StyleWidget::ClearAllBtn => {
                if is_hovered {
                    surface.fill_rounded_rect(local, 6.0 * scale, crate::theme::palette().hover);
                }
                texts.push(TextRun {
                    x: local.x,
                    y: local.y,
                    width: local.width as i32,
                    height: local.height as i32,
                    text: "全部清除".into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: DANGER,
                });
            }
            StyleWidget::ActiveSwatch => {
                let active_color = session.canvas.active_display_color();
                let pad = (3.0 * scale).round() as i32;
                let inner = PhysicalRect::new(
                    local.x + pad,
                    local.y + pad,
                    (local.width as i32 - pad * 2).max(4) as u32,
                    (local.height as i32 - pad * 2).max(4) as u32,
                );
                let inner_r = (swatch_r - 1.5 * scale).max(2.0);
                surface.stroke_rainbow_rounded_rect(
                    local,
                    swatch_r + 1.5 * scale,
                    (2.0 * scale).max(1.8),
                );
                if active_color.a < 255 {
                    draw_swatch_checkerboard(surface, inner, inner_r, scale);
                }
                surface.fill_rounded_rect(inner, inner_r, active_color);
                if active_color == WHITE
                    || (active_color.r > 240 && active_color.g > 240 && active_color.b > 240)
                {
                    surface.stroke_rounded_rect(
                        inner,
                        inner_r,
                        1.0,
                        crate::theme::palette().border,
                    );
                }
            }
            StyleWidget::ColorSwatch(i) => {
                let color = session.canvas.palette[i];
                if color.a < 255 {
                    draw_swatch_checkerboard(surface, local, swatch_r, scale);
                }
                surface.fill_rounded_rect(local, swatch_r, color);
                if color == WHITE || (color.r > 240 && color.g > 240 && color.b > 240) {
                    surface.stroke_rounded_rect(
                        local,
                        swatch_r,
                        1.0,
                        crate::theme::palette().border,
                    );
                }
                if session.canvas.active_display_color() == color {
                    surface.stroke_rounded_rect(
                        local,
                        swatch_r,
                        (1.8 * scale).max(1.5),
                        crate::theme::accent(),
                    );
                }
            }
        }
    }

    if session.style_popover == StylePopover::None {
        if let Some((label, item_local)) = hovered_tip {
            let (tip_w, tip_h, _, _) = measure_tooltip(label, &[], scale);
            let tip_rect = compute_style_tooltip_rect(
                session,
                &layout,
                bar_local,
                item_local,
                mb,
                scale,
                (tip_w, tip_h),
            );
            draw_tooltip_card(surface, tip_rect, label, &[], scale, true, texts);
        }
    }

    draw_style_popup(surface, session, mb, scale, texts);
}

fn draw_style_popup(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let Some(pop) = session.popup_layout() else {
        return;
    };
    let radius = 10.0 * scale;

    match pop {
        PopupLayout::LineStyles { rect, items } => {
            let local_pop =
                PhysicalRect::new(rect.x - mb.x, rect.y - mb.y, rect.width, rect.height);
            surface.draw_soft_shadow(local_pop, radius, (3.0 * scale).round() as i32);
            surface.fill_rounded_rect(local_pop, radius, crate::theme::palette().toolbar_bg);
            surface.stroke_rounded_rect(local_pop, radius, 1.0, crate::theme::palette().border);
            for (style, gr) in items {
                let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
                let sel = session.canvas.line_style == style;
                let lc = if sel {
                    surface.fill_rounded_rect(lr, 6.0 * scale, crate::theme::accent());
                    WHITE
                } else {
                    crate::theme::palette().text
                };
                draw_line_style_preview(
                    surface,
                    lr.x as f32 + 12.0 * scale,
                    lr.right() as f32 - 12.0 * scale,
                    lr.y as f32 + lr.height as f32 * 0.5,
                    style,
                    (1.8 * scale).max(1.6),
                    lc,
                );
            }
        }
        PopupLayout::ArrowStyles { rect, items } => {
            let local_pop =
                PhysicalRect::new(rect.x - mb.x, rect.y - mb.y, rect.width, rect.height);
            surface.draw_soft_shadow(local_pop, radius, (3.0 * scale).round() as i32);
            surface.fill_rounded_rect(local_pop, radius, crate::theme::palette().toolbar_bg);
            surface.stroke_rounded_rect(local_pop, radius, 1.0, crate::theme::palette().border);
            for (style, gr) in items {
                let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
                let sel = session.canvas.arrow_style == style;
                let lc = if sel {
                    surface.fill_rounded_rect(lr, 6.0 * scale, crate::theme::accent());
                    WHITE
                } else {
                    crate::theme::palette().text
                };
                draw_arrow_style_preview(
                    surface,
                    lr.x as f32 + 14.0 * scale,
                    lr.right() as f32 - 14.0 * scale,
                    lr.y as f32 + lr.height as f32 * 0.5,
                    style,
                    (1.7 * scale).max(1.5),
                    lc,
                );
            }
        }
        PopupLayout::StepFormats { rect, items } => {
            let local_pop =
                PhysicalRect::new(rect.x - mb.x, rect.y - mb.y, rect.width, rect.height);
            surface.draw_soft_shadow(local_pop, radius, (3.0 * scale).round() as i32);
            surface.fill_rounded_rect(local_pop, radius, crate::theme::palette().toolbar_bg);
            surface.stroke_rounded_rect(local_pop, radius, 1.0, crate::theme::palette().border);
            for (fmt, gr) in items {
                let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
                let sel = session.canvas.step_format == fmt;
                let tc = if sel {
                    surface.fill_rounded_rect(lr, 6.0 * scale, crate::theme::accent());
                    WHITE
                } else {
                    crate::theme::palette().text
                };
                texts.push(TextRun {
                    x: lr.x + (10.0 * scale).round() as i32,
                    y: lr.y,
                    width: lr.width as i32 - (10.0 * scale).round() as i32,
                    height: lr.height as i32,
                    text: fmt.preview_label().into(),
                    style: TextStyle::UiValue,
                    align: TextAlign::Left,
                    color: tc,
                });
            }
        }
        PopupLayout::MosaicEffects { rect, items } => {
            let local_pop =
                PhysicalRect::new(rect.x - mb.x, rect.y - mb.y, rect.width, rect.height);
            surface.draw_soft_shadow(local_pop, radius, (3.0 * scale).round() as i32);
            surface.fill_rounded_rect(local_pop, radius, crate::theme::palette().toolbar_bg);
            surface.stroke_rounded_rect(local_pop, radius, 1.0, crate::theme::palette().border);
            for (ef, gr) in items {
                let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
                let sel = session.canvas.mosaic_effect == ef;
                let tc = if sel {
                    surface.fill_rounded_rect(lr, 6.0 * scale, crate::theme::accent());
                    WHITE
                } else {
                    crate::theme::palette().text
                };
                texts.push(TextRun {
                    x: lr.x + (10.0 * scale).round() as i32,
                    y: lr.y,
                    width: lr.width as i32 - (10.0 * scale).round() as i32,
                    height: lr.height as i32,
                    text: ef.label().into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Left,
                    color: tc,
                });
            }
        }
        PopupLayout::Slider {
            target,
            rect,
            anchor_x,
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
        } => {
            let local_pop =
                PhysicalRect::new(rect.x - mb.x, rect.y - mb.y, rect.width, rect.height);
            surface.draw_soft_shadow(local_pop, radius, (3.0 * scale).round() as i32);
            surface.fill_rounded_rect(local_pop, radius, crate::theme::palette().toolbar_bg);
            surface.stroke_rounded_rect(local_pop, radius, 1.0, crate::theme::palette().border);
            draw_popover_caret(
                surface,
                local_pop,
                (anchor_x - mb.x) as f32,
                anchor_above,
                scale,
            );

            texts.push(TextRun {
                x: label_rect.x - mb.x,
                y: label_rect.y - mb.y,
                width: label_rect.width as i32,
                height: label_rect.height as i32,
                text: title.into(),
                style: TextStyle::UiCaption,
                align: TextAlign::Left,
                color: crate::theme::palette().text,
            });

            let local_track = PhysicalRect::new(
                track_rect.x - mb.x,
                track_rect.y - mb.y,
                track_rect.width,
                track_rect.height,
            );
            draw_slider_track(surface, local_track, scale, min, max, value);

            let display_val = if target == SliderTarget::CornerRadius {
                session.canvas.shape_corner_radius
            } else {
                value
            };
            texts.push(TextRun {
                x: value_rect.x - mb.x,
                y: value_rect.y - mb.y,
                width: value_rect.width as i32,
                height: value_rect.height as i32,
                text: format!("{display_val}"),
                style: TextStyle::UiValue,
                align: TextAlign::Center,
                color: crate::theme::palette().text,
            });

            if !presets.is_empty() {
                for (label, preset_val, gr) in presets {
                    let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
                    let is_active = match preset_val {
                        Some(v) => session.canvas.shape_corner_radius == v,
                        None => session.canvas.shape_corner_radius >= 100,
                    };
                    let is_hov = gr.contains(session.cursor);
                    let bg = if is_active {
                        crate::theme::accent()
                    } else if is_hov {
                        crate::theme::palette().active
                    } else {
                        crate::theme::palette().hover
                    };
                    let tc = if is_active {
                        WHITE
                    } else if is_hov {
                        crate::theme::accent()
                    } else {
                        crate::theme::palette().text
                    };
                    surface.fill_rounded_rect(lr, 6.0 * scale, bg);
                    texts.push(TextRun {
                        x: lr.x,
                        y: lr.y,
                        width: lr.width as i32,
                        height: lr.height as i32,
                        text: label.into(),
                        style: TextStyle::UiCaption,
                        align: TextAlign::Center,
                        color: tc,
                    });
                }
            }

            texts.push(TextRun {
                x: hint_rect.x - mb.x,
                y: hint_rect.y - mb.y,
                width: hint_rect.width as i32,
                height: hint_rect.height as i32,
                text: "也可以用滚轮调整。".into(),
                style: TextStyle::UiCaption,
                align: TextAlign::Left,
                color: crate::theme::palette().text_hint,
            });
        }
    }
}

/// 在二级样式弹窗顶部或底部绘制指向触发按钮的细边框小三角箭头。
fn draw_popover_caret(
    surface: &mut Surface<'_>,
    pop: PhysicalRect,
    anchor_x: f32,
    point_up: bool,
    scale: f32,
) {
    let tip_h = (5.5 * scale).round().max(4.0) as i32;
    let half_w = 5.5 * scale;
    let cx = anchor_x.clamp(
        pop.x as f32 + 14.0 * scale,
        (pop.right() as f32 - 14.0 * scale).max(pop.x as f32 + 14.0 * scale),
    );
    let base_y = if point_up { pop.y } else { pop.bottom() - 1 };
    let dir = if point_up { -1 } else { 1 };

    // 逐行填充三角内部（并覆盖底边 1px 边框以消除接缝）
    for step in 0..=tip_h {
        let frac = 1.0 - (step as f32 / tip_h as f32);
        let span = (half_w * frac).round() as i32;
        let y = base_y + dir * step;
        surface.fill_rect(
            cx.round() as i32 - span,
            y,
            (span * 2 + 1).max(1),
            1,
            crate::theme::palette().toolbar_bg,
        );
    }
    let tip_y = (base_y + dir * tip_h) as f32;
    surface.draw_line_aa(
        cx - half_w,
        base_y as f32,
        cx,
        tip_y,
        1.0,
        crate::theme::palette().border,
    );
    surface.draw_line_aa(
        cx + half_w,
        base_y as f32,
        cx,
        tip_y,
        1.0,
        crate::theme::palette().border,
    );
}
