//! 截图蒙层内原图 OCR / 翻译叠加层渲染：扫描加载动画、流式选字高亮、
//! 严格限制在选区内的无边框可滚动译文画布与迷你切换操作条 `[ 原文 | 译文 | 复制 | 📌 | × ]`。

use rustpin_core::{CapturedFrame, PhysicalRect, Rgba};

use crate::floating_ui::{draw_tooltip_card, measure_tooltip};
use crate::icons::draw_toolbar_icon;
use crate::session::{OcrChipAction, OcrOverlayMode, OcrOverlayState, ToolbarAction};
use crate::text::{TextAlign, TextRun, TextStyle};
use crate::theme::{self, ACCENT};

use crate::render::surface::Surface;
use crate::render::{push_clamped, shadow_bounds};

pub(in crate::render) fn collect_ocr_overlay_bounds(
    ocr: &OcrOverlayState,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    if !ocr.is_active() {
        return;
    }
    if ocr.selection.intersect(&mb).is_some() {
        let local_sel = PhysicalRect::new(
            ocr.selection.x - mb.x,
            ocr.selection.y - mb.y,
            ocr.selection.width,
            ocr.selection.height,
        );
        push_clamped(out, shadow_bounds(local_sel, 8), mon_local);
    }
    if ocr.mode == OcrOverlayMode::Source {
        for r in ocr.flow.selection_rects() {
            if r.intersect(&mb).is_some() {
                let lr =
                    PhysicalRect::new(r.x - mb.x - 2, r.y - mb.y - 2, r.width + 4, r.height + 4);
                push_clamped(out, lr, mon_local);
            }
        }
        if let Some(c) = ocr.flow.caret_rect() {
            if c.intersect(&mb).is_some() {
                let lr =
                    PhysicalRect::new(c.x - mb.x - 2, c.y - mb.y - 2, c.width + 4, c.height + 4);
                push_clamped(out, lr, mon_local);
            }
        }
    }
    if let Some(layout) = ocr.chip_bar_layout(mb, scale) {
        let lr = PhysicalRect::new(
            layout.bar_rect.x - mb.x,
            layout.bar_rect.y - mb.y,
            layout.bar_rect.width,
            layout.bar_rect.height,
        );
        push_clamped(
            out,
            shadow_bounds(lr, (3.5 * scale).round() as i32),
            mon_local,
        );
        if ocr.hovered_chip == Some(OcrChipAction::PinOriginal) {
            if let Some((_, _, gr)) = layout
                .buttons
                .iter()
                .find(|(a, _, _)| *a == OcrChipAction::PinOriginal)
            {
                let item_l = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
                let tip_r = chip_tooltip_rect(lr, item_l, mb, scale);
                push_clamped(
                    out,
                    shadow_bounds(tip_r, (2.5 * scale).round() as i32),
                    mon_local,
                );
            }
        }
    }
}

fn chip_tooltip_rect(
    bar_l: PhysicalRect,
    item_l: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
) -> PhysicalRect {
    let (tip_w, tip_h, _, _) = measure_tooltip("贴原图", &[], scale);
    let gap = (6.0 * scale).round() as i32;
    let tip_x = (item_l.x + item_l.width as i32 / 2 - tip_w / 2)
        .clamp(8, (mb.width as i32 - tip_w - 8).max(8));
    let above_y = bar_l.y - gap - tip_h;
    let tip_y = if above_y >= 4 {
        above_y
    } else {
        (bar_l.bottom() + gap).min((mb.height as i32 - tip_h - 4).max(4))
    };
    PhysicalRect::new(tip_x, tip_y, tip_w as u32, tip_h as u32)
}

fn draw_stream_selection(
    surface: &mut Surface<'_>,
    mb: PhysicalRect,
    scale: f32,
    hover_rect: Option<PhysicalRect>,
    sel_rects: &[PhysicalRect],
    caret_rect: Option<PhysicalRect>,
) {
    // 保持画面清爽：不给未选中的文字画边框，仅在悬停行铺一层极柔和底色提示可划选。
    if let Some(hr) = hover_rect {
        if hr.intersect(&mb).is_some() {
            let lr = PhysicalRect::new(hr.x - mb.x, hr.y - mb.y, hr.width, hr.height);
            surface.fill_rounded_rect(lr, 2.0 * scale, Rgba { a: 0x16, ..ACCENT });
        }
    }
    let hl_radius = (2.0 * scale).min(4.0);
    for sr in sel_rects {
        if sr.intersect(&mb).is_none() {
            continue;
        }
        let lr = PhysicalRect::new(sr.x - mb.x, sr.y - mb.y, sr.width, sr.height);
        surface.fill_rounded_rect(lr, hl_radius, Rgba { a: 0x5E, ..ACCENT });
    }
    if let Some(caret) = caret_rect {
        if caret.intersect(&mb).is_some() {
            let caret_w = (1.5 * scale).round().max(1.0) as i32;
            surface.fill_rect(
                caret.x - mb.x,
                caret.y - mb.y,
                caret_w,
                caret.height as i32,
                Rgba { a: 0xEE, ..ACCENT },
            );
        }
    }
}

pub(in crate::render) fn draw_ocr_overlay(
    surface: &mut Surface<'_>,
    ocr: &OcrOverlayState,
    snapshot: &CapturedFrame,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    if !ocr.is_active() {
        return;
    }
    let pal = theme::palette();

    match ocr.mode {
        OcrOverlayMode::Hidden => return,
        OcrOverlayMode::LoadingOcr | OcrOverlayMode::LoadingTranslate => {
            if ocr.selection.intersect(&mb).is_none() {
                return;
            }
            let local_sel = PhysicalRect::new(
                ocr.selection.x - mb.x,
                ocr.selection.y - mb.y,
                ocr.selection.width,
                ocr.selection.height,
            );
            // 柔和遮罩
            surface.fill_rect(
                local_sel.x,
                local_sel.y,
                local_sel.width as i32,
                local_sel.height as i32,
                Rgba::new(0x0F, 0x17, 0x2A, 0x26),
            );
            // 连续循环滚动扫描光带
            let sel_h = local_sel.height.max(1) as i32;
            let trail_h = (56.0 * scale).round().max(18.0) as i32;
            let head = (ocr.anim_phase * sel_h as f32).round() as i32;
            for step in 0..trail_h {
                let rel_y = (head - step).rem_euclid(sel_h);
                let t = 1.0 - step as f32 / trail_h as f32;
                let a = (t * t * 115.0).round() as u8;
                if a == 0 {
                    continue;
                }
                surface.fill_rect(
                    local_sel.x,
                    local_sel.y + rel_y,
                    local_sel.width as i32,
                    1,
                    Rgba { a, ..ACCENT },
                );
            }
            let line_h = (2.0 * scale).round().max(2.0) as i32;
            for dy in 0..line_h {
                let rel_y = (head + dy).rem_euclid(sel_h);
                surface.fill_rect(
                    local_sel.x,
                    local_sel.y + rel_y,
                    local_sel.width as i32,
                    1,
                    ACCENT,
                );
            }
            return;
        }
        OcrOverlayMode::Source => {
            let hover_rect = if !ocr.flow.dragging {
                ocr.flow
                    .hovered_line
                    .and_then(|hi| ocr.flow.lines.get(hi).map(|l| l.bounds))
            } else {
                None
            };
            let sel_rects = ocr.flow.selection_rects();
            draw_stream_selection(
                surface,
                mb,
                scale,
                hover_rect,
                &sel_rects,
                ocr.flow.caret_rect(),
            );
        }
        OcrOverlayMode::Translated => {
            if let Some(layout) = &ocr.trans_layout {
                layout.draw_on_surface(
                    surface,
                    Some(snapshot),
                    mb,
                    ocr.trans_scroll_y,
                    scale,
                    true,
                );
            }
            let hover_rect = ocr.visible_trans_hover_rect();
            let sel_rects = ocr.visible_trans_selection_rects();
            draw_stream_selection(
                surface,
                mb,
                scale,
                hover_rect,
                &sel_rects,
                ocr.visible_trans_caret_rect(),
            );
        }
    }

    // 迷你操作条：[ 原文 | 译文 | 复制(选中) | 📌 | × ]
    if let Some(layout) = ocr.chip_bar_layout(mb, scale) {
        let bar_l = PhysicalRect::new(
            layout.bar_rect.x - mb.x,
            layout.bar_rect.y - mb.y,
            layout.bar_rect.width,
            layout.bar_rect.height,
        );
        let r = 8.0 * scale;
        surface.draw_soft_shadow(bar_l, r, (3.0 * scale).round() as i32);
        surface.fill_rounded_rect(bar_l, r, pal.toolbar_bg);
        surface.stroke_rounded_rect(bar_l, r, 1.0, pal.border);

        let mut pin_item_local: Option<PhysicalRect> = None;
        for (act, label, gr) in layout.buttons {
            let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
            let active = matches!(
                (act, ocr.mode),
                (OcrChipAction::Source, OcrOverlayMode::Source)
                    | (OcrChipAction::Translate, OcrOverlayMode::Translated)
            );
            let hovered = ocr.hovered_chip == Some(act);
            if active {
                surface.fill_rounded_rect(lr, 6.0 * scale, pal.active);
            } else if hovered {
                surface.fill_rounded_rect(lr, 6.0 * scale, pal.hover);
            }
            let fg = if active {
                ACCENT
            } else if act == OcrChipAction::Close && hovered {
                crate::theme::DANGER
            } else if act == OcrChipAction::PinOriginal && hovered {
                ACCENT
            } else {
                pal.text
            };
            if act == OcrChipAction::PinOriginal {
                pin_item_local = Some(lr);
                draw_toolbar_icon(
                    surface,
                    ToolbarAction::Pin,
                    lr.x as f32 + lr.width as f32 * 0.5,
                    lr.y as f32 + lr.height as f32 * 0.5,
                    scale * 0.85,
                    fg,
                );
            } else {
                texts.push(TextRun {
                    x: lr.x,
                    y: lr.y,
                    width: lr.width as i32,
                    height: lr.height as i32,
                    text: label.into(),
                    style: if active {
                        TextStyle::UiSemibold
                    } else {
                        TextStyle::UiCaption
                    },
                    align: TextAlign::Center,
                    color: fg,
                });
            }
        }
        if ocr.hovered_chip == Some(OcrChipAction::PinOriginal) {
            if let Some(item_l) = pin_item_local {
                let tip_r = chip_tooltip_rect(bar_l, item_l, mb, scale);
                draw_tooltip_card(surface, tip_r, "贴原图", &[], scale, true, texts);
            }
        }
    }
}
