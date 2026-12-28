//! 像素放大镜、屏幕标尺与尺寸编辑器渲染。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use crate::icons::draw_checkmark_icon;
use crate::session::CaptureSession;
use crate::size_editor::{SizeEditorHit, SizeEditorState};
use crate::text::{measure_text_width, TextAlign, TextRun, TextStyle};
use crate::theme::{
    GLASS_BG, GLASS_BORDER, GLASS_DIVIDER, TEXT_HINT, TEXT_PRIMARY, TEXT_SECONDARY, TOOLBAR_BG,
    TOOLBAR_BORDER, TOOLBAR_ICON, WHITE,
};

use super::super::surface::Surface;
use super::super::{push_clamped, shadow_bounds};
use super::region::expand_rect;

pub(in crate::render) fn collect_ruler_bounds(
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

pub(in crate::render) fn magnifier_panel_rect(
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

pub(in crate::render) fn draw_magnifier(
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
pub(in crate::render) fn draw_pixel_ruler(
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

pub(in crate::render) fn collect_size_editor_bounds(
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

pub(in crate::render) fn draw_size_editor(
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
