//! 图像编辑器条带裁切、框选裁剪遮罩与圆角裁剪绘制。

use rustpin_core::{PhysicalRect, Rgba};

use crate::render::Surface;
use crate::text::{measure_text_width, TextAlign, TextRun, TextStyle};
use crate::theme::WHITE;

use super::super::state::{ImageEditorDoc, StripOrientation};
use super::layout::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_strip_cut_overlay(
    surface: &mut Surface<'_>,
    canvas_rc: PhysicalRect,
    sx: f32,
    sy: f32,
    sw: f32,
    sh: f32,
    zoom: f32,
    sel: super::super::state::StripSelection,
    scale: f32,
) {
    let (a, b) = sel.normalized();
    let dash_len = (5.0 * scale).round().max(4.0) as i32;
    let gap_len = (4.0 * scale).round().max(3.0) as i32;
    let thick = (1.5 * scale).round().max(1.0) as i32;

    match sel.orientation {
        StripOrientation::Vertical => {
            let x0 = (sx + a as f32 * zoom).round() as i32;
            let x1 = (sx + b as f32 * zoom).round() as i32;
            let y0 = sy.round() as i32;
            let y1 = (sy + sh).round() as i32;
            let band = PhysicalRect::new(x0, y0, (x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32);
            if let Some(vis) = band.intersect(&canvas_rc) {
                surface.fill_rect(
                    vis.x,
                    vis.y,
                    vis.width as i32,
                    vis.height as i32,
                    STRIP_FILL,
                );
                let cy0 = vis.y;
                let cy1 = vis.bottom();
                if x0 >= canvas_rc.x && x0 < canvas_rc.right() {
                    draw_dashed_vline(
                        surface,
                        x0,
                        cy0,
                        cy1,
                        thick,
                        dash_len,
                        gap_len,
                        STRIP_BORDER,
                    );
                }
                if x1 >= canvas_rc.x && x1 <= canvas_rc.right() {
                    draw_dashed_vline(
                        surface,
                        (x1 - thick).max(canvas_rc.x),
                        cy0,
                        cy1,
                        thick,
                        dash_len,
                        gap_len,
                        STRIP_BORDER,
                    );
                }
            }
        }
        StripOrientation::Horizontal => {
            let x0 = sx.round() as i32;
            let x1 = (sx + sw).round() as i32;
            let y0 = (sy + a as f32 * zoom).round() as i32;
            let y1 = (sy + b as f32 * zoom).round() as i32;
            let band = PhysicalRect::new(x0, y0, (x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32);
            if let Some(vis) = band.intersect(&canvas_rc) {
                surface.fill_rect(
                    vis.x,
                    vis.y,
                    vis.width as i32,
                    vis.height as i32,
                    STRIP_FILL,
                );
                let cx0 = vis.x;
                let cx1 = vis.right();
                if y0 >= canvas_rc.y && y0 < canvas_rc.bottom() {
                    draw_dashed_hline(
                        surface,
                        y0,
                        cx0,
                        cx1,
                        thick,
                        dash_len,
                        gap_len,
                        STRIP_BORDER,
                    );
                }
                if y1 >= canvas_rc.y && y1 <= canvas_rc.bottom() {
                    draw_dashed_hline(
                        surface,
                        (y1 - thick).max(canvas_rc.y),
                        cx0,
                        cx1,
                        thick,
                        dash_len,
                        gap_len,
                        STRIP_BORDER,
                    );
                }
            }
        }
    }
}

pub(super) fn draw_rect_crop_overlay(
    surface: &mut Surface<'_>,
    canvas_rc: PhysicalRect,
    img_screen_rc: PhysicalRect,
    doc: &ImageEditorDoc,
    crop: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let Some(img_vis) = img_screen_rc.intersect(&canvas_rc) else {
        return;
    };
    let (x0f, y0f) = doc.viewport.image_to_client(
        crop.x as f32,
        crop.y as f32,
        canvas_rc,
        doc.width(),
        doc.height(),
    );
    let (x1f, y1f) = doc.viewport.image_to_client(
        crop.right() as f32,
        crop.bottom() as f32,
        canvas_rc,
        doc.width(),
        doc.height(),
    );
    let cx0 = (x0f.round() as i32).clamp(img_vis.x, img_vis.right());
    let cy0 = (y0f.round() as i32).clamp(img_vis.y, img_vis.bottom());
    let cx1 = (x1f.round() as i32).clamp(cx0, img_vis.right());
    let cy1 = (y1f.round() as i32).clamp(cy0, img_vis.bottom());

    // 选区外四块暗色半透明遮罩
    surface.fill_rect(
        img_vis.x,
        img_vis.y,
        img_vis.width as i32,
        cy0 - img_vis.y,
        CROP_MASK,
    );
    surface.fill_rect(
        img_vis.x,
        cy1,
        img_vis.width as i32,
        img_vis.bottom() - cy1,
        CROP_MASK,
    );
    surface.fill_rect(img_vis.x, cy0, cx0 - img_vis.x, cy1 - cy0, CROP_MASK);
    surface.fill_rect(cx1, cy0, img_vis.right() - cx1, cy1 - cy0, CROP_MASK);

    // 选区主题色边框 + 8 个拖拽控点
    let thick = (1.6 * scale).round().max(1.0) as i32;
    surface.fill_rect(cx0, cy0, cx1 - cx0, thick, crate::theme::accent());
    surface.fill_rect(
        cx0,
        (cy1 - thick).max(cy0),
        cx1 - cx0,
        thick,
        crate::theme::accent(),
    );
    surface.fill_rect(cx0, cy0, thick, cy1 - cy0, crate::theme::accent());
    surface.fill_rect(
        (cx1 - thick).max(cx0),
        cy0,
        thick,
        cy1 - cy0,
        crate::theme::accent(),
    );

    let hr = (4.0 * scale).round() as i32;
    let mx = (cx0 + cx1) / 2;
    let my = (cy0 + cy1) / 2;
    for (hx, hy) in [
        (cx0, cy0),
        (mx, cy0),
        (cx1, cy0),
        (cx1, my),
        (cx1, cy1),
        (mx, cy1),
        (cx0, cy1),
        (cx0, my),
    ] {
        let box_rc = PhysicalRect::new(hx - hr, hy - hr, (hr * 2) as u32, (hr * 2) as u32);
        surface.fill_rounded_rect(box_rc, 2.0 * scale, WHITE);
        surface.stroke_rounded_rect(box_rc, 2.0 * scale, 1.2, crate::theme::accent());
    }

    // 选区左上角实时尺寸胶囊
    let badge_text = format!("{} × {}", crop.width, crop.height);
    let bw = measure_text_width(&badge_text, TextStyle::UiCaption, scale).ceil() as i32
        + (14.0 * scale).round() as i32;
    let bh = (22.0 * scale).round() as i32;
    let bx = cx0.clamp(
        canvas_rc.x + 6,
        (canvas_rc.right() - bw - 6).max(canvas_rc.x + 6),
    );
    let by = if cy0 - bh - 6 >= canvas_rc.y + 4 {
        cy0 - bh - 6
    } else {
        cy0 + 6
    };
    let badge_rc = PhysicalRect::new(bx, by, bw as u32, bh as u32);
    surface.fill_rounded_rect(badge_rc, 5.0 * scale, crate::theme::GLASS_BG);
    texts.push(TextRun {
        x: badge_rc.x,
        y: badge_rc.y,
        width: bw,
        height: bh,
        text: badge_text,
        style: TextStyle::UiCaption,
        align: TextAlign::Center,
        color: WHITE,
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_dashed_vline(
    surface: &mut Surface<'_>,
    x: i32,
    y0: i32,
    y1: i32,
    thick: i32,
    dash: i32,
    gap: i32,
    color: Rgba,
) {
    let mut y = y0;
    while y < y1 {
        let seg = (y + dash).min(y1) - y;
        surface.fill_rect(x, y, thick, seg, color);
        y += dash + gap;
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_dashed_hline(
    surface: &mut Surface<'_>,
    y: i32,
    x0: i32,
    x1: i32,
    thick: i32,
    dash: i32,
    gap: i32,
    color: Rgba,
) {
    let mut x = x0;
    while x < x1 {
        let seg = (x + dash).min(x1) - x;
        surface.fill_rect(x, y, seg, thick, color);
        x += dash + gap;
    }
}

/// 将画布四角圆弧之外溢出的缩放图像像素重新涂回纯白底，确保圆角画布框边缘严丝合缝。
pub(super) fn clip_rounded_corners_to_white(
    surface: &mut Surface<'_>,
    r: PhysicalRect,
    radius: f32,
) {
    let corner = (radius.ceil() as i32 + 1)
        .min(r.width as i32 / 2)
        .min(r.height as i32 / 2);
    if corner <= 0 {
        return;
    }
    let cx = r.x as f32 + r.width as f32 * 0.5;
    let cy = r.y as f32 + r.height as f32 * 0.5;
    let hx = r.width as f32 * 0.5 - radius;
    let hy = r.height as f32 * 0.5 - radius;

    for (y_range, x_range) in [
        (r.y..r.y + corner, r.x..r.x + corner),
        (r.y..r.y + corner, r.right() - corner..r.right()),
        (r.bottom() - corner..r.bottom(), r.x..r.x + corner),
        (
            r.bottom() - corner..r.bottom(),
            r.right() - corner..r.right(),
        ),
    ] {
        for py in y_range {
            let dy = (py as f32 + 0.5 - cy).abs() - hy;
            for px in x_range.clone() {
                let dx = (px as f32 + 0.5 - cx).abs() - hx;
                let ox = dx.max(0.0);
                let oy = dy.max(0.0);
                let dist = (ox * ox + oy * oy).sqrt() + dx.max(dy).min(0.0) - radius;
                let outside = (dist + 0.5).clamp(0.0, 1.0);
                if outside > 0.0 {
                    surface.blend_pixel(px, py, WHITE, outside);
                }
            }
        }
    }
}
