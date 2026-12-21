//! 截图蒙层内原图 OCR / 翻译叠加层渲染：PixPin 风格扫描加载动画、原图文字块框选高亮、
//! 译文覆盖卡片与迷你切换操作条 `[ 原文 | 译文 | 复制 | × ]`。

use rustpin_core::{PhysicalRect, Rgba};

use crate::session::{OcrChipAction, OcrOverlayMode, OcrOverlayState};
use crate::text::{TextAlign, TextRun, TextStyle};
use crate::theme::{self, ACCENT};

use super::surface::Surface;
use super::{push_clamped, shadow_bounds};

pub(super) fn collect_ocr_overlay_bounds(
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
    if ocr.mode == OcrOverlayMode::Translated {
        for (rc, _) in ocr.trans_boxes() {
            if rc.intersect(&mb).is_some() {
                let lr = PhysicalRect::new(
                    rc.x - mb.x - 2,
                    rc.y - mb.y - 2,
                    rc.width + 4,
                    rc.height + 4,
                );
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
    }
}

pub(super) fn draw_ocr_overlay(
    surface: &mut Surface<'_>,
    ocr: &OcrOverlayState,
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
                Rgba::new(0x0F, 0x17, 0x2A, 0x38),
            );
            // PixPin 风格垂直扫描光带 + 高亮扫描线
            let sel_h = local_sel.height.max(1) as f32;
            let scan_y = local_sel.y + (ocr.anim_phase * sel_h).round() as i32;
            let trail_h = (52.0 * scale).round().max(16.0) as i32;
            for step in 0..trail_h {
                let py = scan_y - step;
                if py < local_sel.y || py >= local_sel.bottom() {
                    continue;
                }
                let t = 1.0 - step as f32 / trail_h as f32;
                let a = (t * t * 92.0).round() as u8;
                if a == 0 {
                    continue;
                }
                surface.fill_rect(
                    local_sel.x,
                    py,
                    local_sel.width as i32,
                    1,
                    Rgba { a, ..ACCENT },
                );
            }
            let line_h = (2.0 * scale).round().max(2.0) as i32;
            if scan_y >= local_sel.y && scan_y < local_sel.bottom() {
                surface.fill_rect(local_sel.x, scan_y, local_sel.width as i32, line_h, ACCENT);
            }
            // 居中状态胶囊
            let label = if ocr.mode == OcrOverlayMode::LoadingOcr {
                "正在识别文字…"
            } else {
                "正在翻译…"
            };
            let pill_w = (128.0 * scale).round() as i32;
            let pill_h = (32.0 * scale).round() as i32;
            let px = local_sel.x + (local_sel.width as i32 - pill_w) / 2;
            let py = local_sel.y + (local_sel.height as i32 - pill_h) / 2;
            let pill = PhysicalRect::new(px, py, pill_w as u32, pill_h as u32);
            surface.draw_soft_shadow(pill, pill_h as f32 * 0.5, (3.0 * scale).round() as i32);
            surface.fill_rounded_rect(
                pill,
                pill_h as f32 * 0.5,
                Rgba {
                    a: 0xF2,
                    ..pal.surface
                },
            );
            surface.stroke_rounded_rect(pill, pill_h as f32 * 0.5, 1.0, pal.border);
            texts.push(TextRun {
                x: pill.x,
                y: pill.y,
                width: pill_w,
                height: pill_h,
                text: label.into(),
                style: TextStyle::UiSemibold,
                align: TextAlign::Center,
                color: pal.text,
            });
            return;
        }
        OcrOverlayMode::Source => {
            for (i, word) in ocr.words.iter().enumerate() {
                if word.global_bounds.intersect(&mb).is_none() {
                    continue;
                }
                let lr = PhysicalRect::new(
                    word.global_bounds.x - mb.x,
                    word.global_bounds.y - mb.y,
                    word.global_bounds.width,
                    word.global_bounds.height,
                );
                let is_sel = ocr.selected_words.get(i).copied().unwrap_or(false);
                let is_hov = ocr.hovered_word == Some(i);
                if is_sel {
                    surface.fill_rounded_rect(lr, 3.0 * scale, Rgba { a: 0x62, ..ACCENT });
                    surface.stroke_rounded_rect(lr, 3.0 * scale, 1.0, Rgba { a: 0xB8, ..ACCENT });
                } else if is_hov {
                    surface.fill_rounded_rect(lr, 3.0 * scale, Rgba { a: 0x26, ..ACCENT });
                    surface.stroke_rounded_rect(lr, 3.0 * scale, 1.0, Rgba { a: 0x99, ..ACCENT });
                } else {
                    surface.stroke_rounded_rect(lr, 3.0 * scale, 1.0, Rgba { a: 0x44, ..ACCENT });
                }
            }
        }
        OcrOverlayMode::Translated => {
            let boxes = ocr.trans_boxes();
            let multi = boxes.len() > 1;
            for (i, (rc, trans)) in boxes.iter().enumerate() {
                if rc.intersect(&mb).is_none() {
                    continue;
                }
                let lr = PhysicalRect::new(rc.x - mb.x, rc.y - mb.y, rc.width, rc.height);
                let is_sel = ocr.selected_trans.get(i).copied().unwrap_or(false);
                let is_hov = ocr.hovered_trans == Some(i);
                let fill = if is_sel {
                    Rgba {
                        a: 0xEE,
                        r: (pal.surface.r as u16 * 3 / 4 + ACCENT.r as u16 / 4) as u8,
                        g: (pal.surface.g as u16 * 3 / 4 + ACCENT.g as u16 / 4) as u8,
                        b: (pal.surface.b as u16 * 3 / 4 + ACCENT.b as u16 / 4) as u8,
                    }
                } else {
                    Rgba {
                        a: 0xF2,
                        ..pal.surface
                    }
                };
                let border = if is_sel || is_hov { ACCENT } else { pal.border };
                surface.fill_rounded_rect(lr, 4.0 * scale, fill);
                surface.stroke_rounded_rect(lr, 4.0 * scale, 1.0, border);
                texts.push(TextRun {
                    x: lr.x + (5.0 * scale).round() as i32,
                    y: lr.y,
                    width: (lr.width as i32 - (10.0 * scale).round() as i32).max(18),
                    height: lr.height as i32,
                    text: trans.clone(),
                    style: TextStyle::UiSemibold,
                    align: if !multi && trans.contains('\n') {
                        TextAlign::Left
                    } else {
                        TextAlign::LeftEllipsis
                    },
                    color: pal.text,
                });
            }
        }
    }

    // 拖拽框选橡皮筋
    if let (Some(a), Some(b)) = (ocr.drag_anchor, ocr.drag_current) {
        let drag_rc = PhysicalRect::from_points(a, b);
        if (drag_rc.width > 3 || drag_rc.height > 3) && drag_rc.intersect(&mb).is_some() {
            let lr = PhysicalRect::new(
                drag_rc.x - mb.x,
                drag_rc.y - mb.y,
                drag_rc.width,
                drag_rc.height,
            );
            surface.stroke_rounded_rect(lr, 2.0, 1.0, ACCENT);
        }
    }

    // 迷你操作条：[ 原文 | 译文 | 复制 | × ]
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
            } else {
                pal.text
            };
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
}
