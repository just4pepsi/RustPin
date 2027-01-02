//! 矢量标注软件光栅化引擎调度入口。

mod arrows;
mod emphasis;
mod mosaic;
mod shapes;
mod text;
mod watermark;

pub(super) use emphasis::{
    draw_highlighter, draw_spotlight_mask, draw_spotlight_outlines, SpotlightHole, SpotlightOutline,
};
pub(super) use mosaic::{draw_mosaic_annotation, draw_mosaic_transparent_preview};
pub use shapes::{
    dist_to_quad_bezier, quad_bezier_bounds, quad_bezier_midpoint, quad_control_from_midpoint,
    snap_45_degrees,
};
pub(super) use shapes::{dist_to_segment, draw_styled_segment, to_alpha, to_chinese, to_roman};
pub(super) use text::draw_text_label;
pub(super) use watermark::draw_watermark_tile;

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use super::{Annotation, ShapeKind, WHITE};
use arrows::draw_arrow;
use mosaic::fill_circle_clipped;
use shapes::{draw_ellipse, draw_polyline_with_curves, draw_shape_rect};
use text::draw_centered_gdi_text;

pub(super) fn draw_annotation(
    item: &Annotation,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
    watermark_origin: Option<PhysicalPoint>,
) {
    match item {
        Annotation::Mosaic {
            mode,
            rect,
            points,
            brush_radius,
            effect,
            strength,
            cutouts,
        } => {
            draw_mosaic_annotation(
                *mode,
                *rect,
                points,
                *brush_radius,
                *effect,
                *strength,
                cutouts,
                bgra,
                width,
                height,
                origin,
                clip,
            );
        }
        Annotation::Shape {
            kind,
            rect,
            color,
            thickness,
            line_style,
            filled,
            corner_radius,
        } => match kind {
            ShapeKind::Rect => draw_shape_rect(
                *rect,
                *color,
                *thickness,
                *line_style,
                *filled,
                *corner_radius,
                bgra,
                width,
                height,
                origin,
                clip,
            ),
            ShapeKind::Ellipse => draw_ellipse(
                *rect,
                *color,
                *thickness,
                *line_style,
                *filled,
                bgra,
                width,
                height,
                origin,
                clip,
            ),
        },
        Annotation::Spotlight { .. } => {}
        Annotation::Arrow {
            start,
            end,
            control,
            color,
            thickness,
            style,
        } => {
            draw_arrow(
                *start, *end, *control, *color, *thickness, *style, bgra, width, height, origin,
                clip,
            );
        }
        Annotation::Polyline {
            points,
            controls,
            color,
            thickness,
            line_style,
        } => {
            draw_polyline_with_curves(
                points,
                controls,
                *color,
                *thickness,
                *line_style,
                bgra,
                width,
                height,
                origin,
                clip,
            );
        }
        Annotation::Pen {
            points,
            color,
            thickness,
            line_style,
        } => {
            let mut phase = 0.0f32;
            for seg in points.windows(2) {
                phase = draw_styled_segment(
                    seg[0],
                    seg[1],
                    *color,
                    *thickness,
                    *line_style,
                    phase,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
            }
        }
        Annotation::Highlighter {
            mode,
            rect,
            points,
            color,
            thickness,
            blend,
        } => {
            draw_highlighter(
                *mode, *rect, points, *color, *thickness, *blend, bgra, width, height, origin,
                clip, false,
            );
        }
        Annotation::Text {
            pos,
            max_width,
            text,
            color,
            font_size,
            font_family,
            bold,
            italic,
            outline,
            ..
        } => {
            draw_text_label(
                *pos,
                *max_width,
                text,
                *color,
                *font_size,
                font_family,
                *bold,
                *italic,
                *outline,
                bgra,
                width,
                height,
                origin,
                clip,
            );
        }
        Annotation::Step {
            center,
            number,
            format,
            color,
            size,
        } => {
            let radius = *size as f32 * 0.5;
            let cx = (center.x - origin.x) as f32;
            let cy = (center.y - origin.y) as f32;
            let border = (radius * 0.12).clamp(2.0, 4.0);
            fill_circle_clipped(
                bgra,
                width,
                height,
                cx,
                cy,
                radius + border,
                WHITE,
                clip,
                origin,
            );
            fill_circle_clipped(bgra, width, height, cx, cy, radius, *color, clip, origin);
            let label = format.format_value(*number);
            let text_color = if *color == WHITE {
                Rgba::new(0x1F, 0x23, 0x29, 0xFF)
            } else {
                WHITE
            };
            draw_centered_gdi_text(
                *center, &label, *size, text_color, bgra, width, height, origin, clip,
            );
        }
        Annotation::Watermark {
            text,
            color,
            font_size,
            opacity,
            angle_deg,
            spacing,
            offset_x,
            offset_y,
        } => {
            draw_watermark_tile(
                text,
                *color,
                *font_size,
                *opacity,
                *angle_deg,
                *spacing,
                *offset_x,
                *offset_y,
                bgra,
                width,
                height,
                origin,
                clip,
                watermark_origin,
            );
        }
    }
}
