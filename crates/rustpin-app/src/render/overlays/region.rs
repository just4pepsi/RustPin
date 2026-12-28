//! 选区外框、手柄、顶部尺寸栏与圆角调节弹层渲染。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use crate::floating_ui::{draw_tooltip_card, measure_tooltip};
use crate::icons::{draw_corner_radius_icon, draw_refresh_icon};
use crate::session::{ResizeHandle, TopBadgeButton};
use crate::text::{measure_text_width, TextAlign, TextRun, TextStyle};
use crate::theme::{
    CONTRAST_OUTLINE, GLASS_BG, GLASS_BORDER, GLASS_DIVIDER, TEXT_PRIMARY, TEXT_SECONDARY, WHITE,
};

use super::super::surface::Surface;
use super::super::{push_clamped, shadow_bounds};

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
            + (8.0 * scale).round() as i32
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
pub(in crate::render) fn collect_region_frame_bounds(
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
pub(in crate::render) fn draw_region_frame(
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
                    let btn_w = cr.height as i32;
                    let icx = cr.x as f32 + btn_w as f32 * 0.46;
                    let icy = cr.y as f32 + cr.height as f32 * 0.5;
                    draw_corner_radius_icon(surface, icx, icy, scale, icon_col);
                    let tx = cr.x + btn_w - (1.0 * scale).round() as i32;
                    texts.push(TextRun {
                        x: tx,
                        y: cr.y,
                        width: (cr.right() - tx - (4.0 * scale).round() as i32).max(10),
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

pub(super) fn expand_rect(r: PhysicalRect, pad: i32) -> PhysicalRect {
    PhysicalRect::new(
        r.x - pad,
        r.y - pad,
        (r.width as i32 + pad * 2).max(0) as u32,
        (r.height as i32 + pad * 2).max(0) as u32,
    )
}
