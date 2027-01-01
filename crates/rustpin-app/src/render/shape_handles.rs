//! 活动图形/马赛克/箭头/折线控点与橡皮擦准星渲染及脏区收集。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use crate::canvas::{quad_bezier_bounds, ShapeKind};
use crate::session::{
    ArrowHit, CaptureSession, DragMode, HoveredLine, PolylineHit, ResizeHandle, ShapeHit,
};
use crate::text::{measure_text_width, TextAlign, TextRun, TextStyle};
use crate::theme::{GLASS_BG, GLASS_BORDER, TEXT_PRIMARY, WHITE};

use super::primitives::draw_dashed_rect_outline;
use super::surface::Surface;
use super::{push_clamped, shadow_bounds};
#[allow(clippy::too_many_arguments)]
pub(super) fn collect_active_shape_bounds(
    session: &CaptureSession,
    kind: ShapeKind,
    rect: PhysicalRect,
    _corner_radius: f32,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let handle_sz = (7.2 * scale).round().max(6.0) as i32;
    let half = handle_sz / 2;
    let pad = 3;
    let side = (handle_sz + pad * 2) as u32;
    for handle in ResizeHandle::ALL {
        let hp = handle.position_on(rect);
        push_clamped(
            out,
            PhysicalRect::new(
                hp.x - mb.x - half - pad,
                hp.y - mb.y - half - pad,
                side,
                side,
            ),
            mon_local,
        );
    }

    if kind == ShapeKind::Rect {
        if let Some(cp) = session.active_shape_corner_handle() {
            let lx = cp.x - mb.x;
            let ly = cp.y - mb.y;
            let kpad = (8.2 * scale + 3.0).ceil() as i32;
            push_clamped(
                out,
                PhysicalRect::new(
                    lx - kpad,
                    ly - kpad,
                    (kpad * 2 + 1) as u32,
                    (kpad * 2 + 1) as u32,
                ),
                mon_local,
            );
            let dragging = session.drag == DragMode::AdjustingCornerRadius;
            let hovering = dragging
                || session.hit_active_shape(session.cursor) == Some(ShapeHit::CornerRadius);
            if hovering {
                let right_x = rect.right() - mb.x;
                let x0 = lx.min(right_x) - 3;
                let x1 = lx.max(right_x) + 3;
                let lh = (3.0 * scale).ceil().max(4.0) as i32;
                push_clamped(
                    out,
                    PhysicalRect::new(x0, ly - lh, (x1 - x0).max(1) as u32, (lh * 2 + 1) as u32),
                    mon_local,
                );
            }
            if dragging {
                let level = session.canvas.shape_corner_radius.min(100);
                let badge = format!("圆角 {level}");
                let bw = (measure_text_width(&badge, TextStyle::UiCaption, scale).ceil() as i32
                    + (16.0 * scale).round() as i32)
                    .max((72.0 * scale).round() as i32);
                let bh = (24.0 * scale).round() as i32;
                let bx = (lx - bw / 2).clamp(8, (mb.width as i32 - bw - 8).max(8));
                let by = (ly - bh - (12.0 * scale).round() as i32).max(8);
                let br = PhysicalRect::new(bx, by, bw as u32, bh as u32);
                push_clamped(
                    out,
                    shadow_bounds(br, (2.0 * scale).round() as i32),
                    mon_local,
                );
            }
        }
    }
}

pub(super) fn collect_mosaic_rect_bounds(
    rect: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let lx = rect.x - mb.x;
    let ly = rect.y - mb.y;
    let lw = rect.width as i32;
    let lh = rect.height as i32;
    let t = (2.0 * scale).ceil().max(2.0) as i32;
    // 4 条虚线框边条
    push_clamped(
        out,
        PhysicalRect::new(
            lx - t,
            ly - t,
            (lw + t * 2).max(0) as u32,
            (t * 2 + 1) as u32,
        ),
        mon_local,
    );
    push_clamped(
        out,
        PhysicalRect::new(
            lx - t,
            ly + lh - t,
            (lw + t * 2).max(0) as u32,
            (t * 2 + 1) as u32,
        ),
        mon_local,
    );
    push_clamped(
        out,
        PhysicalRect::new(
            lx - t,
            ly - t,
            (t * 2 + 1) as u32,
            (lh + t * 2).max(0) as u32,
        ),
        mon_local,
    );
    push_clamped(
        out,
        PhysicalRect::new(
            lx + lw - t,
            ly - t,
            (t * 2 + 1) as u32,
            (lh + t * 2).max(0) as u32,
        ),
        mon_local,
    );

    let handle_sz = (7.2 * scale).round().max(6.0) as i32;
    let half = handle_sz / 2;
    let pad = 3;
    let side = (handle_sz + pad * 2) as u32;
    for handle in ResizeHandle::ALL {
        let hp = handle.position_on(rect);
        push_clamped(
            out,
            PhysicalRect::new(
                hp.x - mb.x - half - pad,
                hp.y - mb.y - half - pad,
                side,
                side,
            ),
            mon_local,
        );
    }
}

pub(super) fn collect_arrow_handle_bounds(
    start: PhysicalPoint,
    end: PhysicalPoint,
    control: Option<PhysicalPoint>,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let end_pad = (5.0 * scale + 3.0).ceil() as i32;
    let end_side = (end_pad * 2 + 1) as u32;
    for pt in [start, end] {
        push_clamped(
            out,
            PhysicalRect::new(
                pt.x - mb.x - end_pad,
                pt.y - mb.y - end_pad,
                end_side,
                end_side,
            ),
            mon_local,
        );
    }
    let mid = crate::canvas::quad_bezier_midpoint(start, control, end);
    let curve_pad = (8.5 * scale + 3.0).ceil() as i32;
    let curve_side = (curve_pad * 2 + 1) as u32;
    push_clamped(
        out,
        PhysicalRect::new(
            mid.x - mb.x - curve_pad,
            mid.y - mb.y - curve_pad,
            curve_side,
            curve_side,
        ),
        mon_local,
    );
}

pub(super) fn collect_polyline_handle_bounds(
    points: &[PhysicalPoint],
    controls: &[Option<PhysicalPoint>],
    is_draft: bool,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let pad = (5.0 * scale + 3.0).ceil() as i32;
    let side = (pad * 2 + 1) as u32;
    for &pt in points {
        push_clamped(
            out,
            PhysicalRect::new(pt.x - mb.x - pad, pt.y - mb.y - pad, side, side),
            mon_local,
        );
    }
    if !is_draft {
        let curve_pad = (8.5 * scale + 3.0).ceil() as i32;
        let curve_side = (curve_pad * 2 + 1) as u32;
        for (seg_idx, w) in points.windows(2).enumerate() {
            let ctrl = controls.get(seg_idx).copied().flatten();
            let mid = crate::canvas::quad_bezier_midpoint(w[0], ctrl, w[1]);
            push_clamped(
                out,
                PhysicalRect::new(
                    mid.x - mb.x - curve_pad,
                    mid.y - mb.y - curve_pad,
                    curve_side,
                    curve_side,
                ),
                mon_local,
            );
        }
    }
}

fn eraser_crosshair_metrics(scale: f32) -> (f32, f32) {
    let gap = 1.5 * scale.clamp(1.0, 2.0);
    let arm = (3.5 * scale).round().max(3.0);
    (gap, arm)
}

pub(super) fn collect_text_box_bounds(
    rect: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let lx = rect.x - mb.x;
    let ly = rect.y - mb.y;
    let lw = rect.width as i32;
    let lh = rect.height as i32;
    let t = (2.5 * scale).ceil().max(3.0) as i32;
    // 4 条虚线框边条（含外缘对比描边余量）
    push_clamped(
        out,
        PhysicalRect::new(
            lx - t,
            ly - t,
            (lw + t * 2).max(0) as u32,
            (t * 2 + 1) as u32,
        ),
        mon_local,
    );
    push_clamped(
        out,
        PhysicalRect::new(
            lx - t,
            ly + lh - t,
            (lw + t * 2).max(0) as u32,
            (t * 2 + 1) as u32,
        ),
        mon_local,
    );
    push_clamped(
        out,
        PhysicalRect::new(
            lx - t,
            ly - t,
            (t * 2 + 1) as u32,
            (lh + t * 2).max(0) as u32,
        ),
        mon_local,
    );
    push_clamped(
        out,
        PhysicalRect::new(
            lx + lw - t,
            ly - t,
            (t * 2 + 1) as u32,
            (lh + t * 2).max(0) as u32,
        ),
        mon_local,
    );

    let handle_pad = (5.0 * scale + 3.0).ceil() as i32;
    let side = (handle_pad * 2 + 1) as u32;
    let mid_y = ly + lh / 2;
    push_clamped(
        out,
        PhysicalRect::new(lx - handle_pad, mid_y - handle_pad, side, side),
        mon_local,
    );
    push_clamped(
        out,
        PhysicalRect::new(lx + lw - handle_pad, mid_y - handle_pad, side, side),
        mon_local,
    );
}

pub(super) fn collect_step_handle_bounds(
    center: PhysicalPoint,
    size: u32,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let ext = (size as f32 * 0.5 + 7.0 * scale).ceil() as i32;
    let side = (ext * 2 + 1) as u32;
    push_clamped(
        out,
        PhysicalRect::new(center.x - mb.x - ext, center.y - mb.y - ext, side, side),
        mon_local,
    );
}

pub(super) fn collect_eraser_cursor_bounds(
    center: PhysicalPoint,
    diameter: u32,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let (gap, arm) = eraser_crosshair_metrics(scale);
    let extent = ((diameter as f32 * 0.5).max(3.0) + gap + arm).ceil() as i32 + 4;
    let side = (extent * 2 + 1) as u32;
    push_clamped(
        out,
        PhysicalRect::new(
            center.x - mb.x - extent,
            center.y - mb.y - extent,
            side,
            side,
        ),
        mon_local,
    );
}

/// 收集悬浮线条（未选中或线身悬浮高亮）的脏区包围盒，确保光标移入/移出零残影。
pub(super) fn collect_hovered_line_bounds(
    line: &HoveredLine,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let endpoint_pad = (6.0 * scale + 3.0).ceil() as i32;
    let expand_seg = |a: PhysicalPoint, b: PhysicalPoint, ctrl: Option<PhysicalPoint>, t: f32| {
        let raw = quad_bezier_bounds(a, ctrl, b);
        let pad = (t * 0.5 + 5.5 * scale + 3.0)
            .ceil()
            .max(endpoint_pad as f32) as i32;
        PhysicalRect::new(
            raw.x - mb.x - pad,
            raw.y - mb.y - pad,
            (raw.width as i32 + pad * 2).max(0) as u32,
            (raw.height as i32 + pad * 2).max(0) as u32,
        )
    };
    match line {
        HoveredLine::Arrow {
            start,
            end,
            control,
            thickness_bits,
            ..
        } => {
            let t = f32::from_bits(*thickness_bits);
            push_clamped(out, expand_seg(*start, *end, *control, t), mon_local);
        }
        HoveredLine::Polyline {
            points,
            controls,
            thickness_bits,
            ..
        } => {
            let t = f32::from_bits(*thickness_bits);
            for (seg_idx, w) in points.windows(2).enumerate() {
                let ctrl = controls.get(seg_idx).copied().flatten();
                push_clamped(out, expand_seg(w[0], w[1], ctrl, t), mon_local);
            }
        }
        HoveredLine::Shape {
            rect,
            thickness_bits,
            ..
        } => {
            let t = f32::from_bits(*thickness_bits);
            let pad = (t * 0.5 + 5.5 * scale + 3.0)
                .ceil()
                .max(endpoint_pad as f32) as i32;
            push_clamped(
                out,
                PhysicalRect::new(
                    rect.x - mb.x - pad,
                    rect.y - mb.y - pad,
                    (rect.width as i32 + pad * 2).max(0) as u32,
                    (rect.height as i32 + pad * 2).max(0) as u32,
                ),
                mon_local,
            );
        }
    }
}

fn draw_quad_bezier_aa(
    surface: &mut Surface<'_>,
    a: PhysicalPoint,
    ctrl: Option<PhysicalPoint>,
    b: PhysicalPoint,
    mb: PhysicalRect,
    width: f32,
    color: Rgba,
) {
    let ax = (a.x - mb.x) as f32;
    let ay = (a.y - mb.y) as f32;
    let bx = (b.x - mb.x) as f32;
    let by = (b.y - mb.y) as f32;
    let Some(c) = ctrl else {
        surface.draw_line_aa(ax, ay, bx, by, width, color);
        return;
    };
    let cx = (c.x - mb.x) as f32;
    let cy = (c.y - mb.y) as f32;
    let approx_len = (cx - ax).hypot(cy - ay) + (bx - cx).hypot(by - cy);
    let steps = (approx_len / 14.0).ceil().clamp(12.0, 48.0) as usize;
    let mut px = ax;
    let mut py = ay;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let inv = 1.0 - t;
        let nx = inv * inv * ax + 2.0 * inv * t * cx + t * t * bx;
        let ny = inv * inv * ay + 2.0 * inv * t * cy + t * t * by;
        surface.draw_line_aa(px, py, nx, ny, width, color);
        px = nx;
        py = ny;
    }
}

fn draw_ellipse_outline_aa(
    surface: &mut Surface<'_>,
    rect: PhysicalRect,
    mb: PhysicalRect,
    width: f32,
    color: Rgba,
) {
    let rx = (rect.width as f32 * 0.5).max(0.5);
    let ry = (rect.height as f32 * 0.5).max(0.5);
    let cx = (rect.x - mb.x) as f32 + rx;
    let cy = (rect.y - mb.y) as f32 + ry;
    let approx_perim = std::f32::consts::PI * (rx + ry);
    let steps = (approx_perim / 10.0).ceil().clamp(32.0, 96.0) as usize;
    let mut px = cx + rx;
    let mut py = cy;
    for i in 1..=steps {
        let angle = std::f32::consts::TAU * (i as f32 / steps as f32);
        let nx = cx + rx * angle.cos();
        let ny = cy + ry * angle.sin();
        surface.draw_line_aa(px, py, nx, ny, width, color);
        px = nx;
        py = ny;
    }
}

/// 居中绘制圆角矩形轮廓（`Surface::stroke_rounded_rect` 为向内描边，此处先按线宽半幅外扩对齐真实边界）。
fn draw_rounded_rect_centered(
    surface: &mut Surface<'_>,
    rect: PhysicalRect,
    mb: PhysicalRect,
    radius: f32,
    width: f32,
    color: Rgba,
) {
    let half = (width * 0.5).round() as i32;
    let outer = PhysicalRect::new(
        rect.x - mb.x - half,
        rect.y - mb.y - half,
        (rect.width as i32 + half * 2).max(1) as u32,
        (rect.height as i32 + half * 2).max(1) as u32,
    );
    let eff_r = radius + half as f32;
    surface.stroke_rounded_rect(outer, eff_r, width, color);
}

/// 绘制二级编辑中鼠标悬浮命中的可编辑标注轮廓提示（点击即可选中进入控点编辑）。
pub(super) fn draw_hovered_line_outline(
    surface: &mut Surface<'_>,
    line: &HoveredLine,
    mb: PhysicalRect,
    scale: f32,
) {
    let accent = crate::theme::accent();
    let halo_col = Rgba::new(accent.r, accent.g, accent.b, 92);
    let soft_halo_col = Rgba::new(accent.r, accent.g, accent.b, 64);
    let guide_col = Rgba::new(accent.r, accent.g, accent.b, 225);
    let endpoint_fill = Rgba::new(0xFF, 0xFF, 0xFF, 220);
    let endpoint_r = 3.6 * scale;
    let endpoint_stroke = (1.4 * scale).max(1.2);
    let guide_w = (1.6 * scale).max(1.4);

    match line {
        HoveredLine::Arrow {
            start,
            end,
            control,
            thickness_bits,
            is_active,
        } => {
            let t = f32::from_bits(*thickness_bits);
            let halo_w = (t + 8.0 * scale).max(10.0 * scale);
            draw_quad_bezier_aa(
                surface,
                *start,
                *control,
                *end,
                mb,
                halo_w,
                if *is_active { soft_halo_col } else { halo_col },
            );
            if !*is_active {
                draw_quad_bezier_aa(surface, *start, *control, *end, mb, guide_w, guide_col);
                for pt in [*start, *end] {
                    let lx = (pt.x - mb.x) as f32;
                    let ly = (pt.y - mb.y) as f32;
                    surface.fill_circle(lx, ly, endpoint_r, endpoint_fill);
                    surface.stroke_circle(lx, ly, endpoint_r, endpoint_stroke, guide_col);
                }
            }
        }
        HoveredLine::Polyline {
            points,
            controls,
            thickness_bits,
            is_active,
        } => {
            let t = f32::from_bits(*thickness_bits);
            let halo_w = (t + 8.0 * scale).max(10.0 * scale);
            let hc = if *is_active { soft_halo_col } else { halo_col };
            for (seg_idx, w) in points.windows(2).enumerate() {
                let ctrl = controls.get(seg_idx).copied().flatten();
                draw_quad_bezier_aa(surface, w[0], ctrl, w[1], mb, halo_w, hc);
            }
            if !*is_active {
                for (seg_idx, w) in points.windows(2).enumerate() {
                    let ctrl = controls.get(seg_idx).copied().flatten();
                    draw_quad_bezier_aa(surface, w[0], ctrl, w[1], mb, guide_w, guide_col);
                }
                for &pt in points {
                    let lx = (pt.x - mb.x) as f32;
                    let ly = (pt.y - mb.y) as f32;
                    surface.fill_circle(lx, ly, endpoint_r, endpoint_fill);
                    surface.stroke_circle(lx, ly, endpoint_r, endpoint_stroke, guide_col);
                }
            }
        }
        HoveredLine::Shape {
            kind,
            rect,
            thickness_bits,
            corner_radius_bits,
            is_active,
        } => {
            let t = f32::from_bits(*thickness_bits);
            let halo_w = (t + 8.0 * scale).max(10.0 * scale);
            let hc = if *is_active { soft_halo_col } else { halo_col };
            let max_r = rect.width.min(rect.height) as f32 * 0.5;
            let eff_r = f32::from_bits(*corner_radius_bits).clamp(0.0, max_r);
            match kind {
                ShapeKind::Rect => {
                    draw_rounded_rect_centered(surface, *rect, mb, eff_r, halo_w, hc);
                    if !*is_active {
                        draw_rounded_rect_centered(surface, *rect, mb, eff_r, guide_w, guide_col);
                        // 直角时标在 4 个角，圆角时按 45° 圆弧内缩，确保提示圆环始终贴合边框。
                        let inset = eff_r * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
                        let x0 = (rect.x - mb.x) as f32 + inset;
                        let y0 = (rect.y - mb.y) as f32 + inset;
                        let x1 = (rect.right() - mb.x) as f32 - inset;
                        let y1 = (rect.bottom() - mb.y) as f32 - inset;
                        for (lx, ly) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1)] {
                            surface.fill_circle(lx, ly, endpoint_r, endpoint_fill);
                            surface.stroke_circle(lx, ly, endpoint_r, endpoint_stroke, guide_col);
                        }
                    }
                }
                ShapeKind::Ellipse => {
                    draw_ellipse_outline_aa(surface, *rect, mb, halo_w, hc);
                    if !*is_active {
                        draw_ellipse_outline_aa(surface, *rect, mb, guide_w, guide_col);
                        let rx = rect.width as f32 * 0.5;
                        let ry = rect.height as f32 * 0.5;
                        let cx = (rect.x - mb.x) as f32 + rx;
                        let cy = (rect.y - mb.y) as f32 + ry;
                        for (lx, ly) in [(cx, cy - ry), (cx + rx, cy), (cx, cy + ry), (cx - rx, cy)]
                        {
                            surface.fill_circle(lx, ly, endpoint_r, endpoint_fill);
                            surface.stroke_circle(lx, ly, endpoint_r, endpoint_stroke, guide_col);
                        }
                    }
                }
            }
        }
    }
}

/// 绘制活动图形的 8 点方框缩放控点、矩形圆角控点，以及折线绘制/二次编辑时的顶点圆形控点。
pub(super) fn draw_active_shape_handles(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let Some((kind, rect, _corner_radius)) = session.canvas.active_shape() else {
        if let Some(mrect) = session.canvas.active_mosaic_rect() {
            if mrect.intersect(&mb).is_some() {
                draw_dashed_rect_outline(surface, mrect, mb, scale, crate::theme::accent());
                let handle_sz = (7.2 * scale).round().max(6.0) as i32;
                let half = handle_sz / 2;
                let fill = crate::theme::palette().active;
                let stroke = (1.3 * scale).max(1.2);
                for handle in ResizeHandle::ALL {
                    let hp = handle.position_on(mrect);
                    let hr = PhysicalRect::new(
                        hp.x - mb.x - half,
                        hp.y - mb.y - half,
                        handle_sz as u32,
                        handle_sz as u32,
                    );
                    surface.fill_rect(hr.x, hr.y, handle_sz, handle_sz, fill);
                    surface.stroke_rounded_rect(hr, 1.0, stroke, crate::theme::accent());
                }
            }
            return;
        }
        if let Some((start, end, control)) = session.canvas.active_arrow() {
            let r = 4.4 * scale;
            let stroke = (1.6 * scale).max(1.4);
            for pt in [start, end] {
                let lx = (pt.x - mb.x) as f32;
                let ly = (pt.y - mb.y) as f32;
                surface.fill_circle(lx, ly, r, WHITE);
                surface.stroke_circle(lx, ly, r, stroke, crate::theme::accent());
            }
            let mid = crate::canvas::quad_bezier_midpoint(start, control, end);
            let mx = (mid.x - mb.x) as f32;
            let my = (mid.y - mb.y) as f32;
            let curve_hot = session.drag == DragMode::BendingArrow
                || session.hit_active_arrow(session.cursor) == Some(ArrowHit::CurveControl);
            if curve_hot {
                surface.fill_circle(mx, my, 8.2 * scale, crate::theme::accent_soft());
            }
            surface.fill_circle(mx, my, 4.6 * scale, WHITE);
            surface.stroke_circle(mx, my, 4.6 * scale, stroke, crate::theme::accent());
            surface.fill_circle(mx, my, 1.7 * scale, crate::theme::accent());
            return;
        }
        if let Some(pd) = &session.canvas.polyline_draft {
            let r = 4.2 * scale;
            let stroke = (1.6 * scale).max(1.4);
            for &pt in &pd.points {
                let lx = (pt.x - mb.x) as f32;
                let ly = (pt.y - mb.y) as f32;
                surface.fill_circle(lx, ly, r, WHITE);
                surface.stroke_circle(lx, ly, r, stroke, crate::theme::accent());
            }
            return;
        }
        if let Some((pts, ctrls)) = session.canvas.active_polyline_with_controls() {
            let r = 4.2 * scale;
            let stroke = (1.6 * scale).max(1.4);
            for &pt in pts {
                let lx = (pt.x - mb.x) as f32;
                let ly = (pt.y - mb.y) as f32;
                surface.fill_circle(lx, ly, r, WHITE);
                surface.stroke_circle(lx, ly, r, stroke, crate::theme::accent());
            }
            let hovered_seg = match session.drag {
                DragMode::BendingPolylineSegment { seg_index } => Some(seg_index),
                _ => match session.hit_active_polyline(session.cursor) {
                    Some(PolylineHit::CurveControl(idx)) => Some(idx),
                    _ => None,
                },
            };
            for (seg_idx, w) in pts.windows(2).enumerate() {
                let ctrl = ctrls.get(seg_idx).copied().flatten();
                let mid = crate::canvas::quad_bezier_midpoint(w[0], ctrl, w[1]);
                let mx = (mid.x - mb.x) as f32;
                let my = (mid.y - mb.y) as f32;
                if hovered_seg == Some(seg_idx) {
                    surface.fill_circle(mx, my, 8.2 * scale, crate::theme::accent_soft());
                }
                surface.fill_circle(mx, my, 4.6 * scale, WHITE);
                surface.stroke_circle(mx, my, 4.6 * scale, stroke, crate::theme::accent());
                surface.fill_circle(mx, my, 1.7 * scale, crate::theme::accent());
            }
            return;
        }
        if let Some(trect) = session.canvas.active_text_box() {
            if trect.intersect(&mb).is_some() {
                // 编辑/选中态绘制高对比度虚线文本框 + 左右宽度调节控点（提交/导出后仅保留纯文字）。
                let outer = PhysicalRect::new(
                    trect.x - 1,
                    trect.y - 1,
                    trect.width.saturating_add(2),
                    trect.height.saturating_add(2),
                );
                draw_dashed_rect_outline(
                    surface,
                    outer,
                    mb,
                    scale,
                    Rgba::new(0xFF, 0xFF, 0xFF, 0xCC),
                );
                draw_dashed_rect_outline(surface, trect, mb, scale, crate::theme::accent());
                if session.canvas.editing_text.is_some() {
                    let r = 4.2 * scale;
                    let stroke = (1.5 * scale).max(1.3);
                    let mid_y = (trect.y - mb.y) as f32 + trect.height as f32 * 0.5;
                    for hx in [(trect.x - mb.x) as f32, (trect.right() - mb.x) as f32] {
                        surface.fill_circle(hx, mid_y, r, WHITE);
                        surface.stroke_circle(hx, mid_y, r, stroke, crate::theme::accent());
                    }
                }
            }
            return;
        }
        if let Some((center, size)) = session.canvas.active_step() {
            let cx = (center.x - mb.x) as f32;
            let cy = (center.y - mb.y) as f32;
            let ring_r = size as f32 * 0.5 + (4.0 * scale).max(3.0);
            surface.stroke_circle(
                cx,
                cy,
                ring_r,
                (1.6 * scale).max(1.4),
                crate::theme::accent(),
            );
            return;
        }
        if let Some((center, diameter)) = session.eraser_brush_cursor() {
            let cx = (center.x - mb.x) as f32;
            let cy = (center.y - mb.y) as f32;
            let r = (diameter as f32 * 0.5).max(3.0);
            let (gap, arm) = eraser_crosshair_metrics(scale);
            let halo = Rgba::new(0xFF, 0xFF, 0xFF, 0xE8);
            let ink = Rgba::new(0x1F, 0x23, 0x29, 0xE0);

            // 中间空心双环圆严格对应实际擦拭直径，四周向外延伸四条十字准星短线包裹圆环。
            let inner = r + gap;
            let outer = inner + arm;
            let arms = [
                (cx - outer, cy, cx - inner, cy),
                (cx + inner, cy, cx + outer, cy),
                (cx, cy - outer, cx, cy - inner),
                (cx, cy + inner, cx, cy + outer),
            ];
            for &(x0, y0, x1, y1) in &arms {
                surface.draw_line_aa(x0, y0, x1, y1, 2.8, halo);
            }
            for &(x0, y0, x1, y1) in &arms {
                surface.draw_line_aa(x0, y0, x1, y1, 1.2, ink);
            }
            surface.stroke_circle(cx, cy, r + 1.0, 1.4, halo);
            surface.stroke_circle(cx, cy, r, 1.2, ink);
        }
        return;
    };
    if rect.intersect(&mb).is_none() {
        return;
    }

    let handle_sz = (7.2 * scale).round().max(6.0) as i32;
    let half = handle_sz / 2;
    let fill = crate::theme::palette().active;
    let stroke = (1.3 * scale).max(1.2);
    for handle in ResizeHandle::ALL {
        let hp = handle.position_on(rect);
        let hr = PhysicalRect::new(
            hp.x - mb.x - half,
            hp.y - mb.y - half,
            handle_sz as u32,
            handle_sz as u32,
        );
        surface.fill_rect(hr.x, hr.y, handle_sz, handle_sz, fill);
        surface.stroke_rounded_rect(hr, 1.0, stroke, crate::theme::accent());
    }

    if kind == ShapeKind::Rect {
        if let Some(cp) = session.active_shape_corner_handle() {
            let lx = (cp.x - mb.x) as f32;
            let ly = (cp.y - mb.y) as f32;
            let dragging = session.drag == DragMode::AdjustingCornerRadius;
            let hovering = dragging
                || session.hit_active_shape(session.cursor) == Some(ShapeHit::CornerRadius);

            if hovering {
                let right_x = (rect.right() - mb.x) as f32;
                surface.draw_line_aa(
                    lx,
                    ly,
                    right_x,
                    ly,
                    (1.2 * scale).max(1.0),
                    crate::theme::accent_soft(),
                );
                surface.fill_circle(lx, ly, 8.2 * scale, crate::theme::accent_soft());
            }

            let knob_r = 4.8 * scale;
            surface.fill_circle(lx, ly, knob_r, WHITE);
            surface.stroke_circle(
                lx,
                ly,
                knob_r,
                (1.6 * scale).max(1.4),
                crate::theme::accent(),
            );
            surface.fill_circle(lx, ly, 1.7 * scale, crate::theme::accent());

            if dragging {
                let level = session.canvas.shape_corner_radius.min(100);
                let badge = format!("圆角 {level}");
                let bw = (measure_text_width(&badge, TextStyle::UiCaption, scale).ceil() as i32
                    + (16.0 * scale).round() as i32)
                    .max((72.0 * scale).round() as i32);
                let bh = (24.0 * scale).round() as i32;
                let bx = (lx.round() as i32 - bw / 2).clamp(8, (mb.width as i32 - bw - 8).max(8));
                let by = (ly.round() as i32 - bh - (12.0 * scale).round() as i32).max(8);
                let br = PhysicalRect::new(bx, by, bw as u32, bh as u32);
                surface.draw_soft_shadow(br, 6.0 * scale, (2.0 * scale).round() as i32);
                surface.fill_rounded_rect(br, 6.0 * scale, GLASS_BG);
                surface.stroke_rounded_rect(br, 6.0 * scale, 1.0, GLASS_BORDER);
                texts.push(TextRun {
                    x: br.x,
                    y: br.y,
                    width: bw,
                    height: bh,
                    text: badge,
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: TEXT_PRIMARY,
                });
            }
        }
    }
}
