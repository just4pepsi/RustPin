//! 二级样式条主栏控件渲染。

use rustpin_core::PhysicalRect;

use crate::canvas::{ShapeKind, StrokeMode, ToolKind};
use crate::floating_ui::{draw_tooltip_card, measure_tooltip};
use crate::icons::{
    draw_checkmark_icon, draw_corner_radius_icon, draw_mode_brush_icon, draw_mode_rect_icon,
    draw_opacity_icon, draw_shape_ellipse_icon, draw_shape_rect_icon, draw_spacing_icon,
    draw_text_bold_icon, draw_text_italic_icon, draw_text_outline_icon, draw_thickness_icon,
    draw_trash_icon,
};
use crate::session::{CaptureSession, SliderTarget, StylePopover, StyleWidget};
use crate::text::{TextAlign, TextRun, TextStyle};
use crate::theme::{DANGER, WHITE};

use super::super::color_picker::draw_swatch_checkerboard;
use super::super::primitives::{
    draw_arrow_style_preview, draw_chevron, draw_line_style_preview, draw_slider_track,
};
use super::super::surface::Surface;
use super::compute_style_tooltip_rect;
use super::popup::draw_style_popup;

pub(in crate::render) fn draw_style_bar(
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
                let disabled = session.canvas.active_tool == Some(ToolKind::Spotlight)
                    && !session.canvas.spotlight_outlined;
                let active = !disabled
                    && session.style_popover == StylePopover::Slider(SliderTarget::MainSize);
                let icon_color = if disabled {
                    crate::theme::palette().text_disabled
                } else if active || is_hovered {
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
                    if active || (!disabled && is_hovered) {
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
                    color: if disabled {
                        crate::theme::palette().text_disabled
                    } else if active {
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
            StyleWidget::FontFamilyBtn => {
                let fp = session
                    .is_font_picker_open()
                    .then_some(session.font_picker.as_ref())
                    .flatten();
                super::font_picker::draw_font_family_btn(
                    surface,
                    &session.canvas.text_font,
                    fp,
                    local,
                    cy,
                    scale,
                    is_hovered,
                    texts,
                );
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
            StyleWidget::InlineSpotlightSlider => {
                let label_w = (54.0 * scale).round() as i32;
                let value_w = (40.0 * scale).round() as i32;
                texts.push(TextRun {
                    x: local.x,
                    y: local.y,
                    width: label_w,
                    height: local.height as i32,
                    text: "不透明度".into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Left,
                    color: crate::theme::palette().text,
                });
                let track = PhysicalRect::new(
                    local.x + label_w + (2.0 * scale).round() as i32,
                    local.y,
                    (local.width as i32 - label_w - value_w - (4.0 * scale).round() as i32).max(20)
                        as u32,
                    local.height,
                );
                draw_slider_track(
                    surface,
                    track,
                    scale,
                    10,
                    95,
                    session.canvas.spotlight_opacity as u32,
                );
                texts.push(TextRun {
                    x: local.right() - value_w,
                    y: local.y,
                    width: value_w,
                    height: local.height as i32,
                    text: format!("{}%", session.canvas.spotlight_opacity),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: crate::theme::palette().text,
                });
            }
            StyleWidget::SpotlightOutline => {
                let outlined = session.canvas.spotlight_outlined;
                let box_sz = (15.0 * scale).round() as u32;
                let bx = local.x + (3.0 * scale).round() as i32;
                let by = local.y + (local.height as i32 - box_sz as i32) / 2;
                let box_rc = PhysicalRect::new(bx, by, box_sz, box_sz);
                if outlined {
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
                    text: "描边".into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Left,
                    color: crate::theme::palette().text,
                });
            }
            StyleWidget::HighlighterModeRect => {
                let active = session.canvas.highlighter_mode == StrokeMode::Rect;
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
            StyleWidget::HighlighterModeBrush => {
                let active = session.canvas.highlighter_mode == StrokeMode::Brush;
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
            StyleWidget::BlendModePill => {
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
                    text: session.canvas.highlighter_blend.label().into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: crate::theme::palette().text,
                });
                draw_chevron(
                    surface,
                    local.right() as f32 - 11.0 * scale,
                    cy,
                    scale,
                    session.style_popover == StylePopover::BlendMode,
                );
            }
            StyleWidget::WatermarkClearBtn => {
                if is_hovered {
                    surface.fill_rounded_rect(local, 6.0 * scale, crate::theme::palette().hover);
                }
                draw_trash_icon(
                    surface,
                    local.x as f32 + local.width as f32 * 0.5,
                    cy,
                    scale,
                    DANGER,
                );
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
                let color = if session.canvas.active_tool == Some(ToolKind::Highlighter) {
                    session.canvas.highlighter_palette[i]
                } else {
                    session.canvas.palette[i]
                };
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
