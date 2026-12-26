//! 截图蒙层辅助视图渲染：选区边框与尺寸胶囊、自动避让快捷键提示卡、像素放大镜与屏幕标尺。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use crate::floating_ui::{draw_tooltip_card, measure_tooltip};
use crate::icons::{draw_checkmark_icon, draw_corner_radius_icon, draw_refresh_icon};
use crate::session::{CaptureSession, ResizeHandle, TopBadgeButton};
use crate::size_editor::{SizeEditorHit, SizeEditorState};
use crate::text::{measure_text_width, TextAlign, TextRun, TextStyle};
use crate::theme::{
    CONTRAST_OUTLINE, GLASS_BG, GLASS_BORDER, GLASS_DIVIDER, TEXT_HINT, TEXT_PRIMARY,
    TEXT_SECONDARY, TOOLBAR_BG, TOOLBAR_BORDER, TOOLBAR_ICON, WHITE,
};

use super::surface::Surface;
use super::{push_clamped, shadow_bounds};

/// 选区顶部尺寸与快捷按钮栏（`[ W × H ] [ ╭╮ ] [ ↻ ]`）在显示器局部坐标系下的精确几何。
#[derive(Debug, Clone, Copy)]
pub(crate) struct TopBadgeLayout {
    pub(crate) size_rect: PhysicalRect,
    pub(crate) corner_rect: Option<PhysicalRect>,
    pub(crate) refresh_rect: Option<PhysicalRect>,
}

/// 顶部圆角快捷滑块弹层在显示器局部坐标系下的精确几何。
#[derive(Debug, Clone, Copy)]
pub(crate) struct CornerRadiusPopoverLayout {
    pub(crate) panel_rect: PhysicalRect,
    pub(crate) track_rect: PhysicalRect,
    pub(crate) label_rect: PhysicalRect,
    pub(crate) value_rect: PhysicalRect,
    pub(crate) max_radius: u32,
}

/// 计算选区顶部「宽 × 高」及右侧「圆角」「按住刷新」按钮条在单块显示器局部坐标系下的布局。
pub(crate) fn compute_top_badge_layout(
    sel: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
    label: &str,
    with_actions: bool,
    corner_radius: u32,
) -> Option<TopBadgeLayout> {
    let lx = sel.x - mb.x;
    let ly = sel.y - mb.y;
    let lw = sel.width as i32;
    let lh = sel.height as i32;
    if lx + lw <= 0 || lx >= mb.width as i32 || ly + lh <= 0 || ly >= mb.height as i32 {
        return None;
    }
    let pill_w = measure_text_width(label, TextStyle::UiSemibold, scale).ceil() as i32
        + (20.0 * scale).round() as i32;
    let pill_h = (26.0 * scale).round() as i32;
    let gap_y = (10.0 * scale).round() as i32;
    let gap_x = (4.0 * scale).round() as i32;
    let btn_w = pill_h;
    let corner_w = if corner_radius > 0 {
        let val = corner_radius.to_string();
        btn_w
            + measure_text_width(&val, TextStyle::UiSemibold, scale).ceil() as i32
            + (4.0 * scale).round() as i32
    } else {
        btn_w
    };
    let total_w = if with_actions {
        pill_w + gap_x + corner_w + gap_x + btn_w
    } else {
        pill_w
    };
    let start_x = lx.clamp(8, (mb.width as i32 - total_w - 8).max(8));
    let pill_y = if ly - pill_h - gap_y >= 8 {
        ly - pill_h - gap_y
    } else {
        ly + gap_y
    };
    let size_rect = PhysicalRect::new(start_x, pill_y, pill_w as u32, pill_h as u32);
    let (corner_rect, refresh_rect) = if with_actions {
        let cx = start_x + pill_w + gap_x;
        let rx = cx + corner_w + gap_x;
        (
            Some(PhysicalRect::new(
                cx,
                pill_y,
                corner_w as u32,
                pill_h as u32,
            )),
            Some(PhysicalRect::new(rx, pill_y, btn_w as u32, pill_h as u32)),
        )
    } else {
        (None, None)
    };
    Some(TopBadgeLayout {
        size_rect,
        corner_rect,
        refresh_rect,
    })
}

/// 计算圆角按钮对应的紧凑滑块弹层位置（默认弹出在按钮上方，贴顶时自动下翻；显示 0-100 档位，对应 0-200px 像素圆角）。
pub(crate) fn compute_corner_radius_popover_layout(
    _sel: PhysicalRect,
    anchor_local: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
) -> CornerRadiusPopoverLayout {
    let max_radius = 100;
    let panel_w = (190.0 * scale).round() as i32;
    let panel_h = (32.0 * scale).round() as i32;
    let pad_x = (10.0 * scale).round() as i32;
    let label_w = (30.0 * scale).round() as i32;
    let val_w = (30.0 * scale).round() as i32;
    let gap = (6.0 * scale).round() as i32;

    let px = (anchor_local.x).clamp(8, (mb.width as i32 - panel_w - 8).max(8));
    let py = if anchor_local.y - panel_h - gap >= 8 {
        anchor_local.y - panel_h - gap
    } else {
        (anchor_local.bottom() + gap).min((mb.height as i32 - panel_h - 8).max(8))
    };

    let track_x = px + pad_x + label_w + gap;
    let track_w = (panel_w - pad_x * 2 - label_w - val_w - gap * 2).max(40);
    let track_h = (18.0 * scale).round() as i32;
    let track_y = py + (panel_h - track_h) / 2;

    CornerRadiusPopoverLayout {
        panel_rect: PhysicalRect::new(px, py, panel_w as u32, panel_h as u32),
        track_rect: PhysicalRect::new(track_x, track_y, track_w as u32, track_h as u32),
        label_rect: PhysicalRect::new(px + pad_x, py, label_w as u32, panel_h as u32),
        value_rect: PhysicalRect::new(track_x + track_w + gap, py, val_w as u32, panel_h as u32),
        max_radius,
    }
}

fn refresh_tooltip_rect(anchor: PhysicalRect, mb: PhysicalRect, scale: f32) -> PhysicalRect {
    let (tip_w, tip_h, _, _) = measure_tooltip("实时刷新", &[], scale);
    let gap = (6.0 * scale).round() as i32;
    let tx = (anchor.x + anchor.width as i32 / 2 - tip_w / 2)
        .clamp(8, (mb.width as i32 - tip_w - 8).max(8));
    let ty = if anchor.y - gap - tip_h >= 6 {
        anchor.y - gap - tip_h
    } else {
        (anchor.bottom() + gap).min((mb.height as i32 - tip_h - 6).max(6))
    };
    PhysicalRect::new(tx, ty, tip_w as u32, tip_h as u32)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_region_frame_bounds(
    sel: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
    with_handles: bool,
    show_pill: bool,
    with_actions: bool,
    corner_radius: u32,
    popover_open: bool,
    show_refresh_tooltip: bool,
    corner_handle: Option<PhysicalPoint>,
    hovering_corner_handle: bool,
    dragging_corner_handle: bool,
    label: &str,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let lx = sel.x - mb.x;
    let ly = sel.y - mb.y;
    let lw = sel.width as i32;
    let lh = sel.height as i32;
    let border = if with_handles {
        (1.5 * scale).round().max(1.0) as i32
    } else {
        (2.0 * scale).round().max(2.0) as i32
    };
    let t = border + 2;

    // 4 条边框细条（不覆盖选区内部）
    push_clamped(
        out,
        PhysicalRect::new(lx - t, ly - t, (lw + t * 2).max(0) as u32, (t + 1) as u32),
        mon_local,
    );
    push_clamped(
        out,
        PhysicalRect::new(
            lx - t,
            ly + lh - 1,
            (lw + t * 2).max(0) as u32,
            (t + 1) as u32,
        ),
        mon_local,
    );
    push_clamped(
        out,
        PhysicalRect::new(lx - t, ly, (t + 1) as u32, lh.max(0) as u32),
        mon_local,
    );
    push_clamped(
        out,
        PhysicalRect::new(lx + lw - 1, ly, (t + 1) as u32, lh.max(0) as u32),
        mon_local,
    );

    if with_handles && corner_radius > 0 {
        let eff_r = (corner_radius as f32 * 2.0)
            .min(lw as f32 * 0.5)
            .min(lh as f32 * 0.5);
        let c = (eff_r.ceil() as i32 + t)
            .min(lw / 2 + t)
            .min(lh / 2 + t)
            .max(0);
        let side = c as u32;
        if side > 0 {
            push_clamped(
                out,
                PhysicalRect::new(lx - t, ly - t, side, side),
                mon_local,
            );
            push_clamped(
                out,
                PhysicalRect::new(lx + lw - c + t, ly - t, side, side),
                mon_local,
            );
            push_clamped(
                out,
                PhysicalRect::new(lx - t, ly + lh - c + t, side, side),
                mon_local,
            );
            push_clamped(
                out,
                PhysicalRect::new(lx + lw - c + t, ly + lh - c + t, side, side),
                mon_local,
            );
        }
    }

    if with_handles {
        let handle_r = 4.2 * scale;
        let pad = (handle_r + scale + 3.0).ceil() as i32;
        let side = (pad * 2 + 1) as u32;
        for handle in ResizeHandle::ALL {
            let hp = handle.position_on(sel);
            push_clamped(
                out,
                PhysicalRect::new(hp.x - mb.x - pad, hp.y - mb.y - pad, side, side),
                mon_local,
            );
        }
    }

    if show_pill {
        if let Some(layout) =
            compute_top_badge_layout(sel, mb, scale, label, with_actions, corner_radius)
        {
            let sh = (2.0 * scale).round() as i32;
            push_clamped(out, shadow_bounds(layout.size_rect, sh), mon_local);
            if let Some(cr) = layout.corner_rect {
                push_clamped(out, shadow_bounds(cr, sh), mon_local);
                if popover_open {
                    let pop = compute_corner_radius_popover_layout(sel, cr, mb, scale);
                    push_clamped(out, shadow_bounds(pop.panel_rect, sh), mon_local);
                }
            }
            if let Some(rr) = layout.refresh_rect {
                push_clamped(out, shadow_bounds(rr, sh), mon_local);
                if show_refresh_tooltip {
                    let tip_rect = refresh_tooltip_rect(rr, mb, scale);
                    push_clamped(out, shadow_bounds(tip_rect, sh), mon_local);
                }
            }
        }
    }

    if let Some(cp) = corner_handle {
        let h_lx = cp.x - mb.x;
        let h_ly = cp.y - mb.y;
        let kpad = (8.2 * scale + 3.0).ceil() as i32;
        push_clamped(
            out,
            PhysicalRect::new(
                h_lx - kpad,
                h_ly - kpad,
                (kpad * 2 + 1) as u32,
                (kpad * 2 + 1) as u32,
            ),
            mon_local,
        );
        if hovering_corner_handle || dragging_corner_handle {
            let right_x = sel.right() - mb.x;
            let x0 = h_lx.min(right_x) - 3;
            let x1 = h_lx.max(right_x) + 3;
            let guide_h = (3.0 * scale).ceil().max(4.0) as i32;
            push_clamped(
                out,
                PhysicalRect::new(
                    x0,
                    h_ly - guide_h,
                    (x1 - x0).max(1) as u32,
                    (guide_h * 2 + 1) as u32,
                ),
                mon_local,
            );
        }
        if dragging_corner_handle {
            let badge = format!("圆角 {}", corner_radius.min(100));
            let bw = (measure_text_width(&badge, TextStyle::UiCaption, scale).ceil() as i32
                + (16.0 * scale).round() as i32)
                .max((72.0 * scale).round() as i32);
            let bh = (24.0 * scale).round() as i32;
            let bx = (h_lx - bw / 2).clamp(8, (mb.width as i32 - bw - 8).max(8));
            let by = (h_ly - bh - (12.0 * scale).round() as i32).max(8);
            let br = PhysicalRect::new(bx, by, bw as u32, bh as u32);
            push_clamped(
                out,
                shadow_bounds(br, (2.0 * scale).round() as i32),
                mon_local,
            );
        }
    }
}

pub(super) fn collect_ruler_bounds(
    sel_local: Option<PhysicalRect>,
    cursor_local: Option<PhysicalPoint>,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let mw = mb.width as i32;
    let mh = mb.height as i32;
    let strip = (20.0 * scale).round() as i32;

    if let Some(sel) = sel_local {
        let sx = sel.x;
        let sy = sel.y;
        let sw = sel.width as i32;
        let sh = sel.height as i32;
        let top_y = if sy >= strip + 4 {
            sy - strip - 2
        } else {
            sy + 2
        };
        push_clamped(
            out,
            PhysicalRect::new(
                sx - 2,
                top_y - 2,
                (sw + 6).max(0) as u32,
                (strip + 4) as u32,
            ),
            mon_local,
        );
        let left_x = if sx >= strip + 4 {
            sx - strip - 2
        } else {
            sx + 2
        };
        push_clamped(
            out,
            PhysicalRect::new(
                left_x - 2,
                sy - 2,
                (strip + 4) as u32,
                (sh + 6).max(0) as u32,
            ),
            mon_local,
        );
    } else if let Some(cur) = cursor_local {
        push_clamped(
            out,
            PhysicalRect::new(0, 0, mw as u32, (strip + 2) as u32),
            mon_local,
        );
        push_clamped(
            out,
            PhysicalRect::new(0, strip, (strip + 2) as u32, (mh - strip).max(0) as u32),
            mon_local,
        );
        push_clamped(
            out,
            PhysicalRect::new(0, cur.y - 2, mw as u32, 5),
            mon_local,
        );
        push_clamped(
            out,
            PhysicalRect::new(cur.x - 2, 0, 5, mh as u32),
            mon_local,
        );
    }
}

/// 将选区四角圆角外被裁除的像素按与蒙层压暗底图一致的亮度（138/256）进行抗锯齿遮暗预览。
fn dim_rounded_selection_corners(surface: &mut Surface<'_>, sel_local: PhysicalRect, radius: f32) {
    let sw = surface.width() as i32;
    let sh = surface.height() as i32;
    let w = sel_local.width as i32;
    let h = sel_local.height as i32;
    if w <= 0 || h <= 0 || radius < 0.5 {
        return;
    }
    let corner = (radius.ceil() as i32).min(w / 2).min(h / 2);
    if corner <= 0 {
        return;
    }
    let cx = sel_local.x as f32 + sel_local.width as f32 * 0.5;
    let cy = sel_local.y as f32 + sel_local.height as f32 * 0.5;
    let hx = sel_local.width as f32 * 0.5 - radius;
    let hy = sel_local.height as f32 * 0.5 - radius;

    let ys = [
        sel_local.y..sel_local.y + corner,
        sel_local.bottom() - corner..sel_local.bottom(),
    ];
    let xs = [
        sel_local.x..sel_local.x + corner,
        sel_local.right() - corner..sel_local.right(),
    ];
    for y_band in ys {
        let y0 = y_band.start.max(0);
        let y1 = y_band.end.min(sh);
        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - hy;
            let row_off = py as usize * surface.width();
            for x_band in &xs {
                let x0 = x_band.start.max(0);
                let x1 = x_band.end.min(sw);
                for px in x0..x1 {
                    let dx = (px as f32 + 0.5 - cx).abs() - hx;
                    let ox = dx.max(0.0);
                    let oy = dy.max(0.0);
                    let dist = (ox * ox + oy * oy).sqrt() + dx.max(dy).min(0.0) - radius;
                    let outside = (dist + 0.5).clamp(0.0, 1.0);
                    if outside <= 0.001 {
                        continue;
                    }
                    // 目标倍率 138/256 ≈ 0.539，与 rustpin_core::darken_bgra_region 完全一致
                    let factor = 1.0 - outside * (1.0 - 138.0 / 256.0);
                    let idx = (row_off + px as usize) * 4;
                    let buf = surface.pixels_mut();
                    buf[idx] = (buf[idx] as f32 * factor).round().clamp(0.0, 255.0) as u8;
                    buf[idx + 1] = (buf[idx + 1] as f32 * factor).round().clamp(0.0, 255.0) as u8;
                    buf[idx + 2] = (buf[idx + 2] as f32 * factor).round().clamp(0.0, 255.0) as u8;
                    buf[idx + 3] = 255;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_region_frame(
    surface: &mut Surface<'_>,
    sel: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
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
    label: &str,
    texts: &mut Vec<TextRun>,
) {
    let lx = sel.x - mb.x;
    let ly = sel.y - mb.y;
    let lw = sel.width as i32;
    let lh = sel.height as i32;
    let border = if with_handles {
        (1.5 * scale).round().max(1.0) as i32
    } else {
        (2.0 * scale).round().max(2.0) as i32
    };

    let eff_r = if with_handles && corner_radius > 0 {
        (corner_radius as f32 * 2.0)
            .min(lw as f32 * 0.5)
            .min(lh as f32 * 0.5)
    } else {
        0.0
    };

    if eff_r >= 0.5 {
        let sel_local = PhysicalRect::new(lx, ly, lw.max(0) as u32, lh.max(0) as u32);
        dim_rounded_selection_corners(surface, sel_local, eff_r);
        let outer = PhysicalRect::new(
            lx - border - 1,
            ly - border - 1,
            (lw + (border + 1) * 2).max(0) as u32,
            (lh + (border + 1) * 2).max(0) as u32,
        );
        surface.stroke_rounded_rect(outer, eff_r + border as f32 + 1.0, 1.0, CONTRAST_OUTLINE);
        let inner = PhysicalRect::new(
            lx - border,
            ly - border,
            (lw + border * 2).max(0) as u32,
            (lh + border * 2).max(0) as u32,
        );
        surface.stroke_rounded_rect(
            inner,
            eff_r + border as f32,
            border as f32,
            crate::theme::accent(),
        );
    } else {
        surface.stroke_rect(
            lx - border - 1,
            ly - border - 1,
            lw + (border + 1) * 2,
            lh + (border + 1) * 2,
            1,
            CONTRAST_OUTLINE,
        );
        surface.stroke_rect(
            lx - border,
            ly - border,
            lw + border * 2,
            lh + border * 2,
            border,
            crate::theme::accent(),
        );
    }

    if with_handles {
        let handle_r = 4.2 * scale;
        for handle in ResizeHandle::ALL {
            let hp = handle.position_on(sel);
            let hx = (hp.x - mb.x) as f32;
            let hy = (hp.y - mb.y) as f32;
            surface.fill_circle(hx, hy + scale, handle_r + 1.0, Rgba::new(0, 0, 0, 90));
            surface.fill_circle(hx, hy, handle_r, WHITE);
            surface.stroke_circle(hx, hy, handle_r, 1.5 * scale, crate::theme::accent());
        }
    }

    if show_pill {
        if let Some(layout) =
            compute_top_badge_layout(sel, mb, scale, label, with_actions, corner_radius)
        {
            let radius = 6.0 * scale;
            let sh = (2.0 * scale).round() as i32;
            let size_hi = with_handles && hovered_top_btn == Some(TopBadgeButton::Size);
            surface.draw_soft_shadow(layout.size_rect, radius, sh);
            surface.fill_rounded_rect(layout.size_rect, radius, GLASS_BG);
            surface.stroke_rounded_rect(
                layout.size_rect,
                radius,
                if size_hi { 1.5 } else { 1.0 },
                if size_hi {
                    crate::theme::accent()
                } else {
                    GLASS_BORDER
                },
            );
            texts.push(TextRun {
                x: layout.size_rect.x,
                y: layout.size_rect.y,
                width: layout.size_rect.width as i32,
                height: layout.size_rect.height as i32,
                text: label.to_owned(),
                style: TextStyle::UiSemibold,
                align: TextAlign::Center,
                color: TEXT_PRIMARY,
            });

            if let Some(cr) = layout.corner_rect {
                let active = popover_open || corner_radius > 0;
                let hi = hovered_top_btn == Some(TopBadgeButton::CornerRadius) || active;
                surface.draw_soft_shadow(cr, radius, sh);
                surface.fill_rounded_rect(
                    cr,
                    radius,
                    if active {
                        crate::theme::accent_soft()
                    } else {
                        GLASS_BG
                    },
                );
                surface.stroke_rounded_rect(
                    cr,
                    radius,
                    if hi { 1.5 } else { 1.0 },
                    if hi {
                        crate::theme::accent()
                    } else {
                        GLASS_BORDER
                    },
                );
                let icon_col = if active || hovered_top_btn == Some(TopBadgeButton::CornerRadius) {
                    crate::theme::accent()
                } else {
                    TEXT_PRIMARY
                };
                if corner_radius > 0 {
                    let icx = cr.x as f32 + cr.height as f32 * 0.5;
                    let icy = cr.y as f32 + cr.height as f32 * 0.5;
                    draw_corner_radius_icon(surface, icx, icy, scale, icon_col);
                    let tx = cr.x + (cr.height as i32) - (4.0 * scale).round() as i32;
                    texts.push(TextRun {
                        x: tx,
                        y: cr.y,
                        width: (cr.right() - tx - (4.0 * scale).round() as i32).max(8),
                        height: cr.height as i32,
                        text: corner_radius.to_string(),
                        style: TextStyle::UiSemibold,
                        align: TextAlign::Center,
                        color: crate::theme::accent(),
                    });
                } else {
                    draw_corner_radius_icon(
                        surface,
                        cr.x as f32 + cr.width as f32 * 0.5,
                        cr.y as f32 + cr.height as f32 * 0.5,
                        scale,
                        icon_col,
                    );
                }

                if popover_open {
                    let pop = compute_corner_radius_popover_layout(sel, cr, mb, scale);
                    let pr = 7.0 * scale;
                    surface.draw_soft_shadow(pop.panel_rect, pr, sh);
                    surface.fill_rounded_rect(pop.panel_rect, pr, GLASS_BG);
                    surface.stroke_rounded_rect(pop.panel_rect, pr, 1.0, GLASS_BORDER);

                    texts.push(TextRun {
                        x: pop.label_rect.x,
                        y: pop.label_rect.y,
                        width: pop.label_rect.width as i32,
                        height: pop.label_rect.height as i32,
                        text: "圆角".into(),
                        style: TextStyle::UiRegular,
                        align: TextAlign::Center,
                        color: TEXT_SECONDARY,
                    });

                    let bar_h = (4.0 * scale).round().max(3.0) as i32;
                    let bar_y = pop.track_rect.y + (pop.track_rect.height as i32 - bar_h) / 2;
                    let bar_rect = PhysicalRect::new(
                        pop.track_rect.x,
                        bar_y,
                        pop.track_rect.width,
                        bar_h as u32,
                    );
                    surface.fill_rounded_rect(bar_rect, bar_h as f32 * 0.5, GLASS_DIVIDER);

                    let ratio = if pop.max_radius > 0 {
                        (corner_radius.min(pop.max_radius) as f32 / pop.max_radius as f32)
                            .clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let fill_w = (pop.track_rect.width as f32 * ratio).round() as i32;
                    if fill_w > 0 {
                        let fill_rect = PhysicalRect::new(
                            pop.track_rect.x,
                            bar_y,
                            fill_w.max(bar_h) as u32,
                            bar_h as u32,
                        );
                        surface.fill_rounded_rect(
                            fill_rect,
                            bar_h as f32 * 0.5,
                            crate::theme::accent(),
                        );
                    }
                    let knob_x = pop.track_rect.x as f32 + pop.track_rect.width as f32 * ratio;
                    let knob_y = pop.track_rect.y as f32 + pop.track_rect.height as f32 * 0.5;
                    let knob_r = 5.5 * scale;
                    surface.fill_circle(
                        knob_x,
                        knob_y + 0.8 * scale,
                        knob_r + 0.8,
                        Rgba::new(0, 0, 0, 60),
                    );
                    surface.fill_circle(knob_x, knob_y, knob_r, WHITE);
                    surface.stroke_circle(
                        knob_x,
                        knob_y,
                        knob_r,
                        1.4 * scale,
                        crate::theme::accent(),
                    );

                    texts.push(TextRun {
                        x: pop.value_rect.x,
                        y: pop.value_rect.y,
                        width: pop.value_rect.width as i32,
                        height: pop.value_rect.height as i32,
                        text: corner_radius.to_string(),
                        style: TextStyle::UiSemibold,
                        align: TextAlign::Center,
                        color: TEXT_PRIMARY,
                    });
                }
            }

            if let Some(rr) = layout.refresh_rect {
                let hi = hovered_top_btn == Some(TopBadgeButton::Refresh) || refresh_held;
                surface.draw_soft_shadow(rr, radius, sh);
                surface.fill_rounded_rect(
                    rr,
                    radius,
                    if refresh_held {
                        crate::theme::accent()
                    } else {
                        GLASS_BG
                    },
                );
                surface.stroke_rounded_rect(
                    rr,
                    radius,
                    if hi { 1.5 } else { 1.0 },
                    if hi {
                        crate::theme::accent()
                    } else {
                        GLASS_BORDER
                    },
                );
                let icon_col = if refresh_held {
                    WHITE
                } else if hi {
                    crate::theme::accent()
                } else {
                    TEXT_PRIMARY
                };
                let angle = if refresh_held {
                    f32::from(refresh_spin_deg)
                } else {
                    0.0
                };
                draw_refresh_icon(
                    surface,
                    rr.x as f32 + rr.width as f32 * 0.5,
                    rr.y as f32 + rr.height as f32 * 0.5,
                    scale,
                    angle,
                    icon_col,
                );
                if show_refresh_tooltip && !refresh_held {
                    let tip_rect = refresh_tooltip_rect(rr, mb, scale);
                    draw_tooltip_card(surface, tip_rect, "实时刷新", &[], scale, true, texts);
                }
            }
        }
    }

    if let Some(cp) = corner_handle {
        let hx = (cp.x - mb.x) as f32;
        let hy = (cp.y - mb.y) as f32;
        if hovering_corner_handle || dragging_corner_handle {
            let right_x = (sel.right() - mb.x) as f32;
            surface.draw_line_aa(
                hx,
                hy,
                right_x,
                hy,
                (1.2 * scale).max(1.0),
                crate::theme::accent_soft(),
            );
            surface.fill_circle(hx, hy, 8.2 * scale, crate::theme::accent_soft());
        }
        let knob_r = 4.8 * scale;
        surface.fill_circle(hx, hy, knob_r, WHITE);
        surface.stroke_circle(
            hx,
            hy,
            knob_r,
            (1.6 * scale).max(1.4),
            crate::theme::accent(),
        );
        surface.fill_circle(hx, hy, 1.7 * scale, crate::theme::accent());
        if dragging_corner_handle {
            let badge = format!("圆角 {}", corner_radius.min(100));
            let bw = (measure_text_width(&badge, TextStyle::UiCaption, scale).ceil() as i32
                + (16.0 * scale).round() as i32)
                .max((72.0 * scale).round() as i32);
            let bh = (24.0 * scale).round() as i32;
            let bx = (hx.round() as i32 - bw / 2).clamp(8, (mb.width as i32 - bw - 8).max(8));
            let by = (hy.round() as i32 - bh - (12.0 * scale).round() as i32).max(8);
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

fn expand_rect(r: PhysicalRect, pad: i32) -> PhysicalRect {
    PhysicalRect::new(
        r.x - pad,
        r.y - pad,
        (r.width as i32 + pad * 2).max(0) as u32,
        (r.height as i32 + pad * 2).max(0) as u32,
    )
}

/// 计算全局快捷键提示卡的避让位置：默认贴左下角，光标或选区靠近时自动移至左上角（再到右侧）。
fn compute_shortcut_guide_rect(
    mon_w: i32,
    mon_h: i32,
    cursor_local: PhysicalPoint,
    avoid_rects: &[PhysicalRect],
    panel_w: i32,
    panel_h: i32,
    scale: f32,
) -> Option<PhysicalRect> {
    let margin = (18.0 * scale).round() as i32;
    if panel_w + margin * 2 > mon_w || panel_h + margin * 2 > mon_h {
        return None;
    }

    let cursor_pad = (28.0 * scale).round() as i32;
    let rect_pad = (10.0 * scale).round() as i32;
    let pw = panel_w as u32;
    let ph = panel_h as u32;

    let candidates = [
        // 1. 默认左下角
        PhysicalRect::new(margin, mon_h - margin - panel_h, pw, ph),
        // 2. 光标/选区靠近左下角时自动上移至左上角
        PhysicalRect::new(margin, margin, pw, ph),
        // 3. 左侧均被遮挡时依次回退至右下角、右上角
        PhysicalRect::new(mon_w - margin - panel_w, mon_h - margin - panel_h, pw, ph),
        PhysicalRect::new(mon_w - margin - panel_w, margin, pw, ph),
    ];

    candidates.into_iter().find(|&cand| {
        let cursor_zone = expand_rect(cand, cursor_pad);
        if cursor_zone.contains(cursor_local) {
            return false;
        }
        let rect_zone = expand_rect(cand, rect_pad);
        avoid_rects.iter().all(|r| rect_zone.intersect(r).is_none())
    })
}

pub(super) struct ShortcutGuideLayout {
    pub(super) panel_rect: PhysicalRect,
    rows: Vec<(String, &'static str)>,
    pill_widths: Vec<i32>,
    pad_x: i32,
    pad_y: i32,
    row_h: i32,
    row_gap: i32,
    pill_h: i32,
    pill_radius: f32,
    col_gap: i32,
    key_col_w: i32,
    desc_col_w: i32,
}

fn join_pair_labels(a: &str, b: &str) -> String {
    let da = rustpin_platform::format_hotkey_display(a);
    let db = rustpin_platform::format_hotkey_display(b);
    match (da.is_empty(), db.is_empty()) {
        (false, false) => format!("{da} / {db}"),
        (false, true) => da,
        (true, false) => db,
        (true, true) => String::new(),
    }
}

pub(super) fn compute_shortcut_guide_layout(
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    magnifier_rect: Option<PhysicalRect>,
) -> Option<ShortcutGuideLayout> {
    let tab_desc = if session.snap_window_only {
        "切换检测窗口或元素（仅窗口）"
    } else {
        "切换检测窗口或元素"
    };
    let sc = crate::config::current_system_shortcuts();
    let mut rows: Vec<(String, &'static str)> = Vec::with_capacity(13);
    rows.push(("W / A / S / D".into(), "移动鼠标光标"));
    rows.push(("鼠标滚轮".into(), "选择上层或下层 UI 元素"));
    let snap_lbl = rustpin_platform::format_hotkey_display(&sc.toggle_snap);
    if !snap_lbl.is_empty() {
        rows.push((snap_lbl, tab_desc));
    }
    rows.push((", / .".into(), "查看历史记录"));
    let sel_lbl = join_pair_labels(&sc.restore_selection, &sc.repeat_selection);
    if !sel_lbl.is_empty() {
        rows.push((sel_lbl, "恢复 / 重复上次选区"));
    }
    let ruler_lbl = rustpin_platform::format_hotkey_display(&sc.ruler);
    if !ruler_lbl.is_empty() {
        rows.push((ruler_lbl, "开关屏幕像素标尺"));
    }
    let color_lbl = rustpin_platform::format_hotkey_display(&sc.copy_color);
    let color_pair = if color_lbl.is_empty() {
        "Shift".to_string()
    } else {
        format!("Shift / {color_lbl}")
    };
    rows.push((color_pair, "切换色值格式 / 复制色值"));
    rows.push(("方向键".into(), "微调选区（Shift 调大小）"));
    let all_lbl = rustpin_platform::format_hotkey_display(&sc.select_all);
    if !all_lbl.is_empty() {
        rows.push((all_lbl, "全屏选中"));
    }
    let lg_lbl = join_pair_labels(&sc.long_screenshot, &sc.record_selection);
    if !lg_lbl.is_empty() {
        rows.push((lg_lbl, "长截图 / 录制视频"));
    }
    let trans_lbl = rustpin_platform::format_hotkey_display(&sc.translate);
    if !trans_lbl.is_empty() {
        rows.push((trans_lbl, "识别翻译区域文字"));
    }
    let pin_lbl = rustpin_platform::format_hotkey_display(&sc.pin);
    if !pin_lbl.is_empty() {
        rows.push((pin_lbl, "贴图"));
    }
    rows.push(("Esc / 右键".into(), "取消选区或退出"));

    let pad_x = (16.0 * scale).round() as i32;
    let pad_y = (14.0 * scale).round() as i32;
    let row_h = (25.0 * scale).round() as i32;
    let row_gap = (8.0 * scale).round() as i32;
    let pill_h = (23.0 * scale).round() as i32;
    let pill_pad_x = (9.0 * scale).round() as i32;
    let pill_min_w = (26.0 * scale).round() as i32;
    let pill_radius = 6.0 * scale;
    let col_gap = (12.0 * scale).round() as i32;

    let mut pill_widths = vec![0i32; rows.len()];
    let mut key_col_w = 0i32;
    let mut desc_col_w = 0i32;
    for (i, (key, desc)) in rows.iter().enumerate() {
        let kw = (measure_text_width(key, TextStyle::UiSemibold, scale).ceil() as i32
            + pill_pad_x * 2)
            .max(pill_min_w);
        let dw = measure_text_width(desc, TextStyle::UiRegular, scale).ceil() as i32
            + (6.0 * scale).round() as i32;
        pill_widths[i] = kw;
        key_col_w = key_col_w.max(kw);
        desc_col_w = desc_col_w.max(dw);
    }

    let panel_w = pad_x * 2 + key_col_w + col_gap + desc_col_w;
    let panel_h = pad_y * 2 + rows.len() as i32 * row_h + (rows.len() as i32 - 1) * row_gap;

    let mut avoid = Vec::with_capacity(3);
    if let Some(sel) = session.selection.and_then(|s| s.intersect(&mb)) {
        avoid.push(PhysicalRect::new(
            sel.x - mb.x,
            sel.y - mb.y,
            sel.width,
            sel.height,
        ));
    }
    if let Some(bar) = session
        .toolbar_layout()
        .and_then(|l| l.bar_rect.intersect(&mb))
    {
        avoid.push(PhysicalRect::new(
            bar.x - mb.x,
            bar.y - mb.y,
            bar.width,
            bar.height,
        ));
    }
    if let Some(mag) = magnifier_rect {
        avoid.push(mag);
    }

    let cursor_local = PhysicalPoint::new(session.cursor.x - mb.x, session.cursor.y - mb.y);
    let panel_rect = compute_shortcut_guide_rect(
        mb.width as i32,
        mb.height as i32,
        cursor_local,
        &avoid,
        panel_w,
        panel_h,
        scale,
    )?;

    Some(ShortcutGuideLayout {
        panel_rect,
        rows,
        pill_widths,
        pad_x,
        pad_y,
        row_h,
        row_gap,
        pill_h,
        pill_radius,
        col_gap,
        key_col_w,
        desc_col_w,
    })
}

pub(super) fn draw_shortcut_guide(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    magnifier_rect: Option<PhysicalRect>,
    texts: &mut Vec<TextRun>,
) {
    if let Some(gl) = compute_shortcut_guide_layout(session, mb, scale, magnifier_rect) {
        draw_shortcut_guide_with_layout(surface, &gl, scale, texts);
    }
}

pub(super) fn draw_shortcut_guide_with_layout(
    surface: &mut Surface<'_>,
    gl: &ShortcutGuideLayout,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let panel_rect = gl.panel_rect;
    let radius = 12.0 * scale;
    let card_bg = crate::theme::GLASS_BG;
    let keycap_bg = crate::theme::PANEL_CANVAS_BG;

    surface.draw_soft_shadow(panel_rect, radius, (4.0 * scale).round() as i32);
    surface.fill_rounded_rect(panel_rect, radius, card_bg);
    surface.stroke_rounded_rect(panel_rect, radius, 1.0, GLASS_BORDER);

    let key_col_right = panel_rect.x + gl.pad_x + gl.key_col_w;
    let desc_x = key_col_right + gl.col_gap;
    let mut y = panel_rect.y + gl.pad_y;

    for (i, (key, desc)) in gl.rows.iter().enumerate() {
        let kw = gl.pill_widths[i];
        let pill_rect = PhysicalRect::new(
            key_col_right - kw,
            y + (gl.row_h - gl.pill_h) / 2,
            kw as u32,
            gl.pill_h as u32,
        );
        surface.fill_rounded_rect(pill_rect, gl.pill_radius, keycap_bg);

        texts.push(TextRun {
            x: pill_rect.x,
            y: pill_rect.y,
            width: kw,
            height: gl.pill_h,
            text: key.clone(),
            style: TextStyle::UiSemibold,
            align: TextAlign::Center,
            color: TOOLBAR_ICON,
        });
        texts.push(TextRun {
            x: desc_x,
            y,
            width: gl.desc_col_w,
            height: gl.row_h,
            text: (*desc).into(),
            style: TextStyle::UiRegular,
            align: TextAlign::Left,
            color: TEXT_PRIMARY,
        });
        y += gl.row_h + gl.row_gap;
    }
}

pub(super) fn magnifier_panel_rect(
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
) -> PhysicalRect {
    const GRID: i32 = 11;
    let pad = (10.0 * scale).round() as i32;
    let cell = (13.0 * scale).round() as i32;
    let loupe_size = GRID * cell;
    let panel_w = (loupe_size + pad * 2).max((196.0 * scale).round() as i32);
    let info_h = (76.0 * scale).round() as i32;
    let panel_h = pad + loupe_size + info_h;

    let cx = session.cursor.x - mb.x;
    let cy = session.cursor.y - mb.y;
    let offset = (20.0 * scale).round() as i32;

    let px = if cx + offset + panel_w + 8 <= mb.width as i32 {
        cx + offset
    } else {
        (cx - offset - panel_w).max(8)
    };
    let py = if cy + offset + panel_h + 8 <= mb.height as i32 {
        cy + offset
    } else {
        (cy - offset - panel_h).max(8)
    };
    PhysicalRect::new(px, py, panel_w as u32, panel_h as u32)
}

pub(super) fn draw_magnifier(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    _mb: PhysicalRect,
    panel_rect: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    const GRID: i32 = 11;
    const HALF_GRID: i32 = GRID / 2;

    let pad = (10.0 * scale).round() as i32;
    let cell = (13.0 * scale).round() as i32;
    let loupe_size = GRID * cell;
    let panel_w = panel_rect.width as i32;
    let px = panel_rect.x;
    let py = panel_rect.y;
    let radius = 10.0 * scale;

    surface.draw_soft_shadow(panel_rect, radius, (4.0 * scale).round() as i32);
    surface.fill_rounded_rect(panel_rect, radius, GLASS_BG);

    let loupe_x = px + (panel_w - loupe_size) / 2;
    let loupe_y = py + pad;

    for gy in -HALF_GRID..=HALF_GRID {
        for gx in -HALF_GRID..=HALF_GRID {
            let sample_pt = PhysicalPoint::new(session.cursor.x + gx, session.cursor.y + gy);
            let sample = session
                .snapshot
                .pixel_at_global(sample_pt)
                .unwrap_or(Rgba::new(0, 0, 0, 255));
            let cell_x = loupe_x + (gx + HALF_GRID) * cell;
            let cell_y = loupe_y + (gy + HALF_GRID) * cell;
            surface.fill_rect(cell_x, cell_y, cell, cell, sample);
        }
    }

    let grid_color = Rgba::new(255, 255, 255, 22);
    for i in 1..GRID {
        surface.fill_rect(loupe_x + i * cell, loupe_y, 1, loupe_size, grid_color);
        surface.fill_rect(loupe_x, loupe_y + i * cell, loupe_size, 1, grid_color);
    }

    let center_x = loupe_x + HALF_GRID * cell;
    let center_y = loupe_y + HALF_GRID * cell;
    let mid_x = center_x + cell / 2;
    let mid_y = center_y + cell / 2;
    surface.fill_rect(
        loupe_x,
        mid_y,
        center_x - loupe_x,
        1,
        crate::theme::accent_soft(),
    );
    surface.fill_rect(
        center_x + cell,
        mid_y,
        loupe_x + loupe_size - (center_x + cell),
        1,
        crate::theme::accent_soft(),
    );
    surface.fill_rect(
        mid_x,
        loupe_y,
        1,
        center_y - loupe_y,
        crate::theme::accent_soft(),
    );
    surface.fill_rect(
        mid_x,
        center_y + cell,
        1,
        loupe_y + loupe_size - (center_y + cell),
        crate::theme::accent_soft(),
    );

    surface.stroke_rect(
        center_x,
        center_y,
        cell,
        cell,
        (1.5 * scale).round().max(1.0) as i32,
        crate::theme::accent(),
    );
    surface.stroke_rect(loupe_x, loupe_y, loupe_size, loupe_size, 1, GLASS_BORDER);
    surface.stroke_rounded_rect(panel_rect, radius, 1.0, GLASS_BORDER);

    let info_top = loupe_y + loupe_size + (8.0 * scale).round() as i32;
    let color = session.current_color().unwrap_or_default();
    let color_str = session.formatted_color().unwrap_or_default();

    let swatch_r = 6.5 * scale;
    let swatch_cx = (px + pad) as f32 + swatch_r;
    let swatch_cy = info_top as f32 + 10.0 * scale;
    surface.fill_circle(swatch_cx, swatch_cy, swatch_r, color);
    surface.stroke_circle(
        swatch_cx,
        swatch_cy,
        swatch_r,
        1.0,
        Rgba::new(255, 255, 255, 160),
    );

    let text_x = px + pad + (swatch_r * 2.0 + 8.0 * scale).round() as i32;
    let text_w = panel_w - (text_x - px) - pad;
    texts.push(TextRun {
        x: text_x,
        y: info_top,
        width: text_w,
        height: (20.0 * scale).round() as i32,
        text: color_str,
        style: TextStyle::MonoSemibold,
        align: TextAlign::Left,
        color: TEXT_PRIMARY,
    });

    let coord_y = info_top + (20.0 * scale).round() as i32;
    texts.push(TextRun {
        x: px + pad,
        y: coord_y,
        width: panel_w - pad * 2,
        height: (18.0 * scale).round() as i32,
        text: format!("POS  {}, {}", session.cursor.x, session.cursor.y),
        style: TextStyle::MonoRegular,
        align: TextAlign::Left,
        color: TEXT_SECONDARY,
    });

    let div_y = coord_y + (21.0 * scale).round() as i32;
    surface.fill_rect(px + pad, div_y, panel_w - pad * 2, 1, GLASS_DIVIDER);

    texts.push(TextRun {
        x: px + pad,
        y: div_y + (4.0 * scale).round() as i32,
        width: panel_w - pad * 2,
        height: (16.0 * scale).round() as i32,
        text: "Shift 切换 · C 取色 · Ctrl+S 保存".into(),
        style: TextStyle::UiCaption,
        align: TextAlign::Center,
        color: TEXT_HINT,
    });
}

/// 屏幕像素标尺：未框选时绘制全屏十字测距线与顶/左侧像素刻度条；框选后沿选区上/左边缘标出相对像素刻度。
pub(super) fn draw_pixel_ruler(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let mw = mb.width as i32;
    let mh = mb.height as i32;
    let strip = (20.0 * scale).round() as i32;
    let bg = crate::theme::GLASS_BG;
    let tick_minor = Rgba::new(203, 213, 225, 165);
    let tick_major = Rgba::new(248, 250, 252, 240);
    let guide_line = Rgba {
        a: 175,
        ..crate::theme::accent()
    };

    if let Some(sel) = session.selection.and_then(|s| s.intersect(&mb)) {
        let sx = sel.x - mb.x;
        let sy = sel.y - mb.y;
        let sw = sel.width as i32;
        let sh = sel.height as i32;

        // 顶部水平像素标尺条
        let top_y = if sy >= strip + 4 {
            sy - strip - 2
        } else {
            sy + 2
        };
        surface.fill_rect(sx, top_y, sw, strip, bg);
        let mut x = 0;
        while x <= sw {
            let major = x % 100 == 0;
            let mid = x % 50 == 0;
            let len = if major {
                (10.0 * scale).round() as i32
            } else if mid {
                (7.0 * scale).round() as i32
            } else {
                (4.0 * scale).round() as i32
            };
            surface.fill_rect(
                sx + x,
                top_y + strip - len,
                1,
                len,
                if major { tick_major } else { tick_minor },
            );
            if major && x + 28 < sw {
                texts.push(TextRun {
                    x: sx + x + 3,
                    y: top_y + 1,
                    width: (36.0 * scale).round() as i32,
                    height: (12.0 * scale).round() as i32,
                    text: x.to_string(),
                    style: TextStyle::MonoRegular,
                    align: TextAlign::Left,
                    color: TEXT_PRIMARY,
                });
            }
            x += 10;
        }

        // 左侧垂直像素标尺条
        let left_x = if sx >= strip + 4 {
            sx - strip - 2
        } else {
            sx + 2
        };
        surface.fill_rect(left_x, sy, strip, sh, bg);
        let mut y = 0;
        while y <= sh {
            let major = y % 100 == 0;
            let mid = y % 50 == 0;
            let len = if major {
                (10.0 * scale).round() as i32
            } else if mid {
                (7.0 * scale).round() as i32
            } else {
                (4.0 * scale).round() as i32
            };
            surface.fill_rect(
                left_x + strip - len,
                sy + y,
                len,
                1,
                if major { tick_major } else { tick_minor },
            );
            if major && y > 0 && y + 14 < sh {
                texts.push(TextRun {
                    x: left_x + 1,
                    y: sy + y + 2,
                    width: strip - 2,
                    height: (12.0 * scale).round() as i32,
                    text: y.to_string(),
                    style: TextStyle::MonoRegular,
                    align: TextAlign::Left,
                    color: TEXT_PRIMARY,
                });
            }
            y += 10;
        }
    } else if mb.contains(session.cursor) {
        let cx = session.cursor.x - mb.x;
        let cy = session.cursor.y - mb.y;

        // 全屏十字准星测距参考线
        surface.fill_rect(0, cy, mw, 1, guide_line);
        surface.fill_rect(cx, 0, 1, mh, guide_line);

        // 屏幕顶部与左侧全局像素标尺
        surface.fill_rect(0, 0, mw, strip, bg);
        surface.fill_rect(0, strip, strip, (mh - strip).max(0), bg);
        let mut x = 0;
        while x < mw {
            let major = x % 100 == 0;
            let mid = x % 50 == 0;
            let len = if major {
                (10.0 * scale).round() as i32
            } else if mid {
                (7.0 * scale).round() as i32
            } else {
                (4.0 * scale).round() as i32
            };
            surface.fill_rect(
                x,
                strip - len,
                1,
                len,
                if major { tick_major } else { tick_minor },
            );
            if major && x > 0 && x + 36 < mw {
                texts.push(TextRun {
                    x: x + 3,
                    y: 1,
                    width: (36.0 * scale).round() as i32,
                    height: (12.0 * scale).round() as i32,
                    text: x.to_string(),
                    style: TextStyle::MonoRegular,
                    align: TextAlign::Left,
                    color: TEXT_PRIMARY,
                });
            }
            x += 10;
        }
        let mut y = 0;
        while y < mh {
            let major = y % 100 == 0;
            let mid = y % 50 == 0;
            let len = if major {
                (10.0 * scale).round() as i32
            } else if mid {
                (7.0 * scale).round() as i32
            } else {
                (4.0 * scale).round() as i32
            };
            surface.fill_rect(
                strip - len,
                y,
                len,
                1,
                if major { tick_major } else { tick_minor },
            );
            y += 10;
        }
        // 高亮当前光标在标尺上的投影刻度
        surface.fill_rect(cx - 1, 0, 3, strip, crate::theme::accent());
        surface.fill_rect(0, cy - 1, strip, 3, crate::theme::accent());
    }
}

pub(super) fn collect_size_editor_bounds(
    editor: &SizeEditorState,
    mb: PhysicalRect,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let pr = editor.layout().panel_rect;
    let local = PhysicalRect::new(pr.x - mb.x, pr.y - mb.y, pr.width, pr.height);
    push_clamped(
        out,
        shadow_bounds(local, (4.0 * editor.scale).round() as i32),
        mon_local,
    );
}

pub(super) fn draw_size_editor(
    surface: &mut Surface<'_>,
    editor: &SizeEditorState,
    mb: PhysicalRect,
    texts: &mut Vec<TextRun>,
) {
    let layout = editor.layout();
    if layout.panel_rect.intersect(&mb).is_none() {
        return;
    }
    let s = editor.scale;
    let to_local = |r: PhysicalRect| PhysicalRect::new(r.x - mb.x, r.y - mb.y, r.width, r.height);
    let panel = to_local(layout.panel_rect);
    let radius = 9.0 * s;

    surface.draw_soft_shadow(panel, radius, (4.0 * s).round() as i32);
    surface.fill_rounded_rect(panel, radius, TOOLBAR_BG);
    surface.stroke_rounded_rect(panel, radius, 1.0, TOOLBAR_BORDER);

    // W × H 中间的乘号
    let times_l = to_local(layout.times_rect);
    texts.push(TextRun {
        x: times_l.x,
        y: times_l.y,
        width: times_l.width as i32,
        height: times_l.height as i32,
        text: "×".into(),
        style: TextStyle::UiRegular,
        align: TextAlign::Center,
        color: Rgba::new(0x94, 0xA3, 0xB8, 0xFF),
    });

    // 宽高组与坐标组之间的细竖分割线
    let div_pad_y = (8.0 * s).round() as i32;
    surface.fill_rect(
        layout.divider_x - mb.x,
        panel.y + div_pad_y,
        1,
        (panel.height as i32 - div_pad_y * 2).max(4),
        TOOLBAR_BORDER,
    );

    let input_r = 5.5 * s;
    let sel_pad_y = (4.0 * s).round() as i32;
    let caret_pad_y = (5.0 * s).round() as i32;
    let caret_w = (1.5 * s).round().max(1.0) as i32;

    for fl in layout.fields {
        let field = fl.field;
        let box_l = to_local(fl.box_rect);
        let pref_l = to_local(fl.prefix_rect);
        let text_l = to_local(fl.text_rect);
        let focused = editor.focus == field;
        let hovered = editor.hovered == Some(SizeEditorHit::Field(field));

        if focused {
            surface.stroke_rounded_rect(
                expand_rect(box_l, 1),
                input_r + 1.0,
                2.0,
                Rgba {
                    a: 0x36,
                    ..crate::theme::accent()
                },
            );
            surface.fill_rounded_rect(box_l, input_r, WHITE);
            surface.stroke_rounded_rect(box_l, input_r, 1.5, crate::theme::accent());
        } else {
            let bg = if hovered {
                Rgba::new(0xE8, 0xEE, 0xF5, 0xFF)
            } else {
                Rgba::new(0xF1, 0xF5, 0xF9, 0xFF)
            };
            let border = if hovered {
                Rgba::new(0xCB, 0xD5, 0xE1, 0xFF)
            } else {
                Rgba::new(0xE2, 0xE8, 0xF0, 0xFF)
            };
            surface.fill_rounded_rect(box_l, input_r, bg);
            surface.stroke_rounded_rect(box_l, input_r, 1.0, border);
        }

        // 左侧内嵌字母标签（W / H / X / Y）
        texts.push(TextRun {
            x: pref_l.x,
            y: pref_l.y,
            width: pref_l.width as i32,
            height: pref_l.height as i32,
            text: field.prefix().into(),
            style: TextStyle::UiCaption,
            align: TextAlign::Center,
            color: if focused {
                crate::theme::accent()
            } else {
                Rgba::new(0x64, 0x74, 0x8B, 0xFF)
            },
        });

        let raw = editor.field_text(field);
        let tx = text_l.x;
        let ty = text_l.y;
        let tw = text_l.width as i32;
        let th = text_l.height as i32;

        if focused {
            let (sel_start, sel_end) = editor.selection_range();
            if sel_start < sel_end {
                let x0 = tx
                    + measure_text_width(&raw[..sel_start], TextStyle::MonoRegular, s).round()
                        as i32;
                let x1 = tx
                    + measure_text_width(&raw[..sel_end], TextStyle::MonoRegular, s).round() as i32;
                let hl_x0 = (x0 - 1).max(tx - 1);
                let hl_x1 = (x1 + 1).min(text_l.right() + 1);
                let hl_rect = PhysicalRect::new(
                    hl_x0,
                    box_l.y + sel_pad_y,
                    (hl_x1 - hl_x0).max(2) as u32,
                    (box_l.height as i32 - sel_pad_y * 2).max(4) as u32,
                );
                surface.fill_rounded_rect(hl_rect, 3.0 * s, crate::theme::accent());

                if sel_start > 0 {
                    texts.push(TextRun {
                        x: tx,
                        y: ty,
                        width: (x0 - tx + 4).max(4),
                        height: th,
                        text: raw[..sel_start].to_owned(),
                        style: TextStyle::MonoRegular,
                        align: TextAlign::Left,
                        color: TOOLBAR_ICON,
                    });
                }
                texts.push(TextRun {
                    x: x0,
                    y: ty,
                    width: (text_l.right() - x0 + 4).max(4),
                    height: th,
                    text: raw[sel_start..sel_end].to_owned(),
                    style: TextStyle::MonoRegular,
                    align: TextAlign::Left,
                    color: WHITE,
                });
                if sel_end < raw.len() {
                    texts.push(TextRun {
                        x: x1,
                        y: ty,
                        width: (text_l.right() - x1 + 4).max(4),
                        height: th,
                        text: raw[sel_end..].to_owned(),
                        style: TextStyle::MonoRegular,
                        align: TextAlign::Left,
                        color: TOOLBAR_ICON,
                    });
                }
            } else {
                if !raw.is_empty() {
                    texts.push(TextRun {
                        x: tx,
                        y: ty,
                        width: tw,
                        height: th,
                        text: raw.to_owned(),
                        style: TextStyle::MonoRegular,
                        align: TextAlign::Left,
                        color: TOOLBAR_ICON,
                    });
                }
                let caret_x = (tx
                    + measure_text_width(&raw[..sel_start], TextStyle::MonoRegular, s).round()
                        as i32)
                    .min(text_l.right());
                surface.fill_rect(
                    caret_x,
                    box_l.y + caret_pad_y,
                    caret_w,
                    (box_l.height as i32 - caret_pad_y * 2).max(6),
                    crate::theme::accent(),
                );
            }
        } else if !raw.is_empty() {
            texts.push(TextRun {
                x: tx,
                y: ty,
                width: tw,
                height: th,
                text: raw.to_owned(),
                style: TextStyle::MonoRegular,
                align: TextAlign::Left,
                color: TOOLBAR_ICON,
            });
        }
    }

    // 右侧紧凑确认 ✓ 按钮
    let confirm_l = to_local(layout.confirm_rect);
    let confirm_hov = editor.hovered == Some(SizeEditorHit::ConfirmBtn);
    let (confirm_bg, confirm_fg) = if confirm_hov {
        (crate::theme::accent(), WHITE)
    } else {
        (crate::theme::accent_soft(), crate::theme::accent())
    };
    surface.fill_rounded_rect(confirm_l, input_r, confirm_bg);
    draw_checkmark_icon(
        surface,
        confirm_l.x as f32 + confirm_l.width as f32 * 0.5,
        confirm_l.y as f32 + confirm_l.height as f32 * 0.5,
        14.0 * s,
        confirm_fg,
    );
}
