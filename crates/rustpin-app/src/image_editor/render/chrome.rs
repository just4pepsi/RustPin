//! 图像编辑器标题栏、底部工具栏、条带轴向条与标注样式条绘制。

use rustpin_core::{PhysicalRect, Rgba};

use crate::canvas::{MosaicEffect, ShapeKind, StrokeMode, ToolKind};
use crate::floating_ui::toolbar_icon_color;
use crate::icons::{
    draw_crop_icon, draw_minimize_icon, draw_mode_brush_icon, draw_mode_rect_icon, draw_redo_icon,
    draw_shape_ellipse_icon, draw_shape_rect_icon, draw_strip_cut_icon, draw_text_bold_icon,
    draw_text_italic_icon, draw_text_outline_icon, draw_toolbar_icon_sized,
};
use crate::render::{draw_font_family_btn, Surface};
use crate::session::{FontPickerState, ToolbarAction};
use crate::text::{TextAlign, TextRun, TextStyle};
use crate::theme::{
    ToolbarTheme, CONTROL_BORDER, DANGER_BTN_HOVER, TEXT_HINT, TEXT_MUTED, TOOLBAR_ACTIVE,
    TOOLBAR_BG, TOOLBAR_BORDER, TOOLBAR_HOVER, TOOLBAR_ICON, TOOLBAR_ICON_DISABLED, WHITE,
};

use super::super::state::{EditorTool, ImageEditorDoc, StripAxisMode};
use super::layout::*;

pub(super) fn draw_import_icon(
    surface: &mut Surface<'_>,
    cx: f32,
    cy: f32,
    size: f32,
    color: Rgba,
) {
    let half = size * 0.42;
    let stroke = (size * 0.11).max(1.5);
    // 箭头竖干
    surface.draw_line_aa(cx, cy + half * 0.32, cx, cy - half * 0.85, stroke, color);
    // 箭头两翼
    surface.draw_line_aa(
        cx - half * 0.46,
        cy - half * 0.36,
        cx,
        cy - half * 0.85,
        stroke,
        color,
    );
    surface.draw_line_aa(
        cx + half * 0.46,
        cy - half * 0.36,
        cx,
        cy - half * 0.85,
        stroke,
        color,
    );
    // 底部 U 形托盘
    let tray_y = cy + half * 0.78;
    surface.draw_line_aa(
        cx - half * 0.78,
        cy + half * 0.25,
        cx - half * 0.78,
        tray_y,
        stroke,
        color,
    );
    surface.draw_line_aa(
        cx + half * 0.78,
        cy + half * 0.25,
        cx + half * 0.78,
        tray_y,
        stroke,
        color,
    );
    surface.draw_line_aa(
        cx - half * 0.78,
        tray_y,
        cx + half * 0.78,
        tray_y,
        stroke,
        color,
    );
}

pub(super) fn draw_strip_axis_bar(
    surface: &mut Surface<'_>,
    bar_rc: PhysicalRect,
    layout: &EditorLayout,
    doc: &ImageEditorDoc,
    hovered: Option<EditorControl>,
    texts: &mut Vec<TextRun>,
) {
    let s = layout.scale;
    let radius = bar_rc.height as f32 * 0.5;
    surface.draw_soft_shadow(bar_rc, radius, (2.5 * s).round() as i32);
    surface.fill_rounded_rect(bar_rc, radius, TOOLBAR_BG);
    surface.stroke_rounded_rect(bar_rc, radius, 1.0, TOOLBAR_BORDER);

    for hit in &layout.hits {
        let (label, active) = match hit.id {
            EditorControl::StyleStripAuto => ("自动", doc.strip_axis == StripAxisMode::Auto),
            EditorControl::StyleStripRow => ("裁剪行", doc.strip_axis == StripAxisMode::Row),
            EditorControl::StyleStripColumn => ("裁剪列", doc.strip_axis == StripAxisMode::Column),
            _ => continue,
        };
        let hov = hovered == Some(hit.id);
        let r = hit.rect.height as f32 * 0.5;
        draw_small_btn_bg(surface, hit.rect, active, hov, r);
        texts.push(TextRun {
            x: hit.rect.x,
            y: hit.rect.y,
            width: hit.rect.width as i32,
            height: hit.rect.height as i32,
            text: label.into(),
            style: TextStyle::UiCaption,
            align: TextAlign::Center,
            color: toolbar_icon_color(active, false),
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_annotation_style_bar(
    surface: &mut Surface<'_>,
    bar_rc: PhysicalRect,
    layout: &EditorLayout,
    doc: &ImageEditorDoc,
    kind: ToolKind,
    hovered: Option<EditorControl>,
    font_picker: Option<&FontPickerState>,
    texts: &mut Vec<TextRun>,
) {
    let s = layout.scale;
    let radius = 9.0 * s;
    surface.draw_soft_shadow(bar_rc, radius, (2.5 * s).round() as i32);
    surface.fill_rounded_rect(bar_rc, radius, TOOLBAR_BG);
    surface.stroke_rounded_rect(bar_rc, radius, 1.0, TOOLBAR_BORDER);

    let btn_r = 5.0 * s;
    let mut minus_rect = None;
    let mut plus_rect = None;

    for hit in &layout.hits {
        let hov = hovered == Some(hit.id);
        let cx = hit.rect.x as f32 + hit.rect.width as f32 * 0.5;
        let cy = hit.rect.y as f32 + hit.rect.height as f32 * 0.5;
        match hit.id {
            EditorControl::StyleColor(idx) => {
                let c = doc.canvas.palette[idx];
                let selected = doc.canvas.active_display_color() == c;
                let rad = hit.rect.width as f32 * 0.44;
                if selected {
                    surface.stroke_circle(cx, cy, rad + 2.0 * s, 1.6 * s, crate::theme::accent());
                } else if hov {
                    surface.stroke_circle(cx, cy, rad + 1.5 * s, 1.2 * s, TEXT_HINT);
                }
                surface.fill_circle(cx, cy, rad, c);
                if c == WHITE {
                    surface.stroke_circle(cx, cy, rad, 1.0, CONTROL_BORDER);
                }
            }
            EditorControl::StyleShapeRect => {
                let active = doc.canvas.shape_kind == ShapeKind::Rect;
                draw_small_btn_bg(surface, hit.rect, active, hov, btn_r);
                draw_shape_rect_icon(surface, cx, cy, s * 0.85, toolbar_icon_color(active, false));
            }
            EditorControl::StyleShapeEllipse => {
                let active = doc.canvas.shape_kind == ShapeKind::Ellipse;
                draw_small_btn_bg(surface, hit.rect, active, hov, btn_r);
                draw_shape_ellipse_icon(
                    surface,
                    cx,
                    cy,
                    s * 0.85,
                    toolbar_icon_color(active, false),
                );
            }
            EditorControl::StyleShapeFilled => {
                let active = doc.canvas.shape_filled;
                draw_small_btn_bg(surface, hit.rect, active, hov, btn_r);
                let sz = (11.0 * s).round() as u32;
                let sq = PhysicalRect::new(
                    (cx - sz as f32 * 0.5).round() as i32,
                    (cy - sz as f32 * 0.5).round() as i32,
                    sz,
                    sz,
                );
                let fg = toolbar_icon_color(active, false);
                if active {
                    surface.fill_rounded_rect(sq, 2.5 * s, fg);
                } else {
                    surface.stroke_rounded_rect(sq, 2.5 * s, 1.5 * s, fg);
                }
            }
            EditorControl::StyleMosaicRect => {
                let active = doc.canvas.mosaic_mode == StrokeMode::Rect;
                draw_small_btn_bg(surface, hit.rect, active, hov, btn_r);
                draw_mode_rect_icon(surface, cx, cy, s * 0.85, toolbar_icon_color(active, false));
            }
            EditorControl::StyleMosaicBrush => {
                let active = doc.canvas.mosaic_mode == StrokeMode::Brush;
                draw_small_btn_bg(surface, hit.rect, active, hov, btn_r);
                draw_mode_brush_icon(surface, cx, cy, s * 0.85, toolbar_icon_color(active, false));
            }
            EditorControl::StyleMosaicPixelate => {
                let active = doc.canvas.mosaic_effect == MosaicEffect::Pixelate;
                draw_small_btn_bg(surface, hit.rect, active, hov, btn_r);
                texts.push(TextRun {
                    x: hit.rect.x,
                    y: hit.rect.y,
                    width: hit.rect.width as i32,
                    height: hit.rect.height as i32,
                    text: "马赛克".into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: toolbar_icon_color(active, false),
                });
            }
            EditorControl::StyleMosaicBlur => {
                let active = doc.canvas.mosaic_effect == MosaicEffect::Blur;
                draw_small_btn_bg(surface, hit.rect, active, hov, btn_r);
                texts.push(TextRun {
                    x: hit.rect.x,
                    y: hit.rect.y,
                    width: hit.rect.width as i32,
                    height: hit.rect.height as i32,
                    text: "模糊".into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: toolbar_icon_color(active, false),
                });
            }
            EditorControl::StyleTextFont => {
                draw_font_family_btn(
                    surface,
                    &doc.canvas.text_font,
                    font_picker,
                    hit.rect,
                    cy,
                    s,
                    hov,
                    texts,
                );
            }
            EditorControl::StyleTextBold => {
                let active = doc.canvas.text_bold;
                draw_small_btn_bg(surface, hit.rect, active, hov, btn_r);
                draw_text_bold_icon(surface, cx, cy, s * 0.85, toolbar_icon_color(active, false));
            }
            EditorControl::StyleTextItalic => {
                let active = doc.canvas.text_italic;
                draw_small_btn_bg(surface, hit.rect, active, hov, btn_r);
                draw_text_italic_icon(surface, cx, cy, s * 0.85, toolbar_icon_color(active, false));
            }
            EditorControl::StyleTextOutline => {
                let active = doc.canvas.text_outline;
                draw_small_btn_bg(surface, hit.rect, active, hov, btn_r);
                draw_text_outline_icon(
                    surface,
                    cx,
                    cy,
                    s * 0.85,
                    toolbar_icon_color(active, false),
                );
            }
            EditorControl::StyleSizeMinus => {
                minus_rect = Some(hit.rect);
                draw_small_btn_bg(surface, hit.rect, false, hov, btn_r);
                surface.draw_line_aa(cx - 4.5 * s, cy, cx + 4.5 * s, cy, 1.6 * s, TOOLBAR_ICON);
            }
            EditorControl::StyleSizePlus => {
                plus_rect = Some(hit.rect);
                draw_small_btn_bg(surface, hit.rect, false, hov, btn_r);
                surface.draw_line_aa(cx - 4.5 * s, cy, cx + 4.5 * s, cy, 1.6 * s, TOOLBAR_ICON);
                surface.draw_line_aa(cx, cy - 4.5 * s, cx, cy + 4.5 * s, 1.6 * s, TOOLBAR_ICON);
            }
            _ => {}
        }
    }

    if let (Some(mr), Some(pr)) = (minus_rect, plus_rect) {
        let value = if kind == ToolKind::Mosaic {
            doc.canvas.mosaic_strength
        } else {
            doc.canvas.current_size_value()
        };
        texts.push(TextRun {
            x: mr.right(),
            y: bar_rc.y,
            width: (pr.x - mr.right()).max(20),
            height: bar_rc.height as i32,
            text: value.to_string(),
            style: TextStyle::UiSemibold,
            align: TextAlign::Center,
            color: TOOLBAR_ICON,
        });
    }
}

pub(super) fn draw_small_btn_bg(
    surface: &mut Surface<'_>,
    rc: PhysicalRect,
    active: bool,
    hovered: bool,
    radius: f32,
) {
    if active {
        surface.fill_rounded_rect(rc, radius, TOOLBAR_ACTIVE);
    } else if hovered {
        surface.fill_rounded_rect(rc, radius, TOOLBAR_HOVER);
    }
}

pub(super) fn draw_chrome_and_toolbar_buttons(
    surface: &mut Surface<'_>,
    layout: &EditorLayout,
    doc: &ImageEditorDoc,
    topmost: bool,
    hovered: Option<EditorControl>,
) {
    let s = layout.scale;
    let t = ToolbarTheme::for_scale(s);
    let btn_r = t.btn_radius;
    let icon_box = t.icon_size;
    let cap_icon_box = (t.icon_size * 0.875).round().max(10.0);

    for hit in &layout.hits {
        let hov = hovered == Some(hit.id);
        let cx = hit.rect.x as f32 + hit.rect.width as f32 * 0.5;
        let cy = hit.rect.y as f32 + hit.rect.height as f32 * 0.5;

        match hit.id {
            EditorControl::ToggleTopmost => {
                draw_small_btn_bg(surface, hit.rect, false, hov, btn_r);
                let fg = if topmost {
                    if hov {
                        crate::theme::accent_hover()
                    } else {
                        crate::theme::accent()
                    }
                } else if hov {
                    TOOLBAR_ICON
                } else {
                    TEXT_HINT
                };
                draw_toolbar_icon_sized(surface, ToolbarAction::Pin, cx, cy, cap_icon_box, fg);
            }
            EditorControl::Minimize => {
                draw_small_btn_bg(surface, hit.rect, false, hov, btn_r);
                draw_minimize_icon(
                    surface,
                    cx,
                    cy,
                    cap_icon_box,
                    if hov { TOOLBAR_ICON } else { TEXT_MUTED },
                );
            }
            EditorControl::Close => {
                if hov {
                    surface.fill_rounded_rect(hit.rect, btn_r, DANGER_BTN_HOVER);
                }
                let fg = if hov { WHITE } else { TEXT_MUTED };
                draw_toolbar_icon_sized(surface, ToolbarAction::Cancel, cx, cy, cap_icon_box, fg);
            }
            EditorControl::Tool(tool) => {
                let active = doc.active_tool == Some(tool);
                draw_small_btn_bg(surface, hit.rect, active, hov, btn_r);
                let fg = toolbar_icon_color(active, false);
                match tool {
                    EditorTool::StripCut => draw_strip_cut_icon(surface, cx, cy, icon_box, fg),
                    EditorTool::RectCrop => draw_crop_icon(surface, cx, cy, icon_box, fg),
                    EditorTool::Annotate(kind) => draw_toolbar_icon_sized(
                        surface,
                        ToolbarAction::Tool(kind),
                        cx,
                        cy,
                        icon_box,
                        fg,
                    ),
                }
            }
            EditorControl::Undo => {
                let disabled = !doc.can_undo();
                draw_small_btn_bg(surface, hit.rect, false, hov && !disabled, btn_r);
                let fg = if disabled {
                    TOOLBAR_ICON_DISABLED
                } else {
                    TOOLBAR_ICON
                };
                draw_toolbar_icon_sized(surface, ToolbarAction::Undo, cx, cy, icon_box, fg);
            }
            EditorControl::Redo => {
                let disabled = !doc.can_redo();
                draw_small_btn_bg(surface, hit.rect, false, hov && !disabled, btn_r);
                let fg = if disabled {
                    TOOLBAR_ICON_DISABLED
                } else {
                    TOOLBAR_ICON
                };
                draw_redo_icon(surface, cx, cy, icon_box, fg);
            }
            EditorControl::ImportImage => {
                draw_small_btn_bg(surface, hit.rect, false, hov, btn_r);
                draw_import_icon(
                    surface,
                    cx,
                    cy,
                    icon_box,
                    if hov {
                        crate::theme::accent()
                    } else {
                        TOOLBAR_ICON
                    },
                );
            }
            EditorControl::Pin => {
                draw_small_btn_bg(surface, hit.rect, false, hov, btn_r);
                draw_toolbar_icon_sized(
                    surface,
                    ToolbarAction::Pin,
                    cx,
                    cy,
                    icon_box,
                    TOOLBAR_ICON,
                );
            }
            EditorControl::Save => {
                draw_small_btn_bg(surface, hit.rect, false, hov, btn_r);
                draw_toolbar_icon_sized(
                    surface,
                    ToolbarAction::Save,
                    cx,
                    cy,
                    icon_box,
                    TOOLBAR_ICON,
                );
            }
            EditorControl::Copy => {
                draw_small_btn_bg(surface, hit.rect, false, hov, btn_r);
                draw_toolbar_icon_sized(
                    surface,
                    ToolbarAction::Copy,
                    cx,
                    cy,
                    icon_box,
                    if hov {
                        crate::theme::accent()
                    } else {
                        TOOLBAR_ICON
                    },
                );
            }
            _ => {}
        }
    }
}
