//! 二级样式条字体选择组合框（可内联搜索）与下拉列表弹层渲染。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use crate::session::{font_list_scrollbar_rects, FontPickerState};
use crate::text::{
    draw_font_preview_bgra, measure_text_width, resolve_font_display, TextAlign, TextRun, TextStyle,
};
use crate::theme::WHITE;

use super::super::primitives::draw_chevron;
use super::super::surface::Surface;

/// 绘制样式条中的字体组合框按钮：闭合态预览当前字体，展开态切换为内联搜索框（供截图与图片编辑共用）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_font_family_btn(
    surface: &mut Surface<'_>,
    current_font: &str,
    font_picker: Option<&FontPickerState>,
    local: PhysicalRect,
    cy: f32,
    scale: f32,
    is_hovered: bool,
    texts: &mut Vec<TextRun>,
) {
    let open = font_picker.is_some();
    let bg = if open {
        WHITE
    } else if is_hovered {
        crate::theme::palette().active
    } else {
        crate::theme::palette().hover
    };
    let border = if open {
        crate::theme::accent()
    } else {
        crate::theme::palette().border
    };
    surface.fill_rounded_rect(local, 6.0 * scale, bg);
    surface.stroke_rounded_rect(local, 6.0 * scale, if open { 1.4 } else { 1.0 }, border);

    let pad_l = (8.0 * scale).round() as i32;
    let chev_w = (20.0 * scale).round() as i32;
    let tx = local.x + pad_l;
    let tw = (local.width as i32 - pad_l - chev_w).max(20);
    let sw = surface.width();
    let sh = surface.height();

    if open {
        if let Some(picker) = font_picker {
            if picker.select_all && !picker.query.is_empty() {
                let text_w =
                    measure_text_width(&picker.query, TextStyle::UiCaption, scale).ceil() as i32;
                let hl_w = text_w.clamp(8, tw);
                let hl_h = (local.height as i32 - (8.0 * scale).round() as i32).max(12) as u32;
                let hl_y = local.y + (local.height as i32 - hl_h as i32) / 2;
                let sel_bg = Rgba::new(0x00, 0x78, 0xD4, 0x45);
                surface.fill_rounded_rect(
                    PhysicalRect::new(tx - 1, hl_y, (hl_w + 2) as u32, hl_h),
                    2.0 * scale,
                    sel_bg,
                );
                texts.push(TextRun {
                    x: tx,
                    y: local.y,
                    width: tw,
                    height: local.height as i32,
                    text: picker.query.clone(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::LeftEllipsis,
                    color: crate::theme::palette().text,
                });
            } else if picker.query.is_empty() {
                // 空输入态绘制竖线光标与淡色占位提示。
                let caret_h = (local.height as i32 - (10.0 * scale).round() as i32).max(10);
                let caret_y = local.y + (local.height as i32 - caret_h) / 2;
                surface.fill_rect(tx, caret_y, 1, caret_h, crate::theme::accent());
                texts.push(TextRun {
                    x: tx + (3.0 * scale).round() as i32,
                    y: local.y,
                    width: (tw - (3.0 * scale).round() as i32).max(12),
                    height: local.height as i32,
                    text: "搜索字体…".into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::LeftEllipsis,
                    color: crate::theme::palette().text_hint,
                });
            } else {
                let text_w =
                    measure_text_width(&picker.query, TextStyle::UiCaption, scale).ceil() as i32;
                texts.push(TextRun {
                    x: tx,
                    y: local.y,
                    width: tw,
                    height: local.height as i32,
                    text: picker.query.clone(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::LeftEllipsis,
                    color: crate::theme::palette().text,
                });
                let caret_x = tx + text_w.clamp(0, tw - 1) + 1;
                let caret_h = (local.height as i32 - (10.0 * scale).round() as i32).max(10);
                let caret_y = local.y + (local.height as i32 - caret_h) / 2;
                surface.fill_rect(caret_x, caret_y, 1, caret_h, crate::theme::accent());
            }
        }
    } else {
        let display = resolve_font_display(current_font);
        let fg = crate::theme::palette().text;
        draw_font_preview_bgra(
            surface.pixels_mut(),
            sw,
            sh,
            tx,
            local.y,
            tw,
            local.height as i32,
            &display,
            current_font,
            TextStyle::UiCaption,
            scale,
            fg,
        );
    }

    draw_chevron(
        surface,
        local.right() as f32 - 10.0 * scale,
        cy,
        scale,
        open,
    );
}

/// 绘制可滚动的字体选择下拉列表弹层（每项均以自身字体族实时预览，供截图与图片编辑共用）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_font_list_popup(
    surface: &mut Surface<'_>,
    current_family: &str,
    mb: PhysicalRect,
    scale: f32,
    rect: PhysicalRect,
    items: &[(usize, String, String, PhysicalRect)],
    scroll_offset: usize,
    total_count: usize,
    max_visible: usize,
    highlight_idx: usize,
    hovered_idx: Option<usize>,
    cursor: PhysicalPoint,
    dragging_scroll: bool,
    texts: &mut Vec<TextRun>,
) {
    let radius = 10.0 * scale;
    let local_pop = PhysicalRect::new(rect.x - mb.x, rect.y - mb.y, rect.width, rect.height);
    surface.draw_soft_shadow(local_pop, radius, (3.0 * scale).round() as i32);
    surface.fill_rounded_rect(local_pop, radius, crate::theme::palette().toolbar_bg);
    surface.stroke_rounded_rect(local_pop, radius, 1.0, crate::theme::palette().border);

    if items.is_empty() {
        texts.push(TextRun {
            x: local_pop.x + (10.0 * scale).round() as i32,
            y: local_pop.y + (8.0 * scale).round() as i32,
            width: (local_pop.width as i32 - (20.0 * scale).round() as i32).max(20),
            height: (local_pop.height as i32 - (16.0 * scale).round() as i32).max(20),
            text: "未找到匹配字体".into(),
            style: TextStyle::UiCaption,
            align: TextAlign::Center,
            color: crate::theme::palette().text_hint,
        });
        return;
    }

    let sw = surface.width();
    let sh = surface.height();
    let pad_l = (10.0 * scale).round() as i32;
    let pad_r = (10.0 * scale).round() as i32;

    for (abs_idx, family, display, gr) in items {
        let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
        let is_selected = if family.is_empty() {
            current_family.trim().is_empty()
        } else {
            family.eq_ignore_ascii_case(current_family.trim())
        };
        let is_hl = *abs_idx == highlight_idx;
        let is_hov = hovered_idx == Some(*abs_idx);

        let fg = if is_hl {
            surface.fill_rounded_rect(lr, 6.0 * scale, crate::theme::accent());
            WHITE
        } else if is_hov || is_selected {
            surface.fill_rounded_rect(lr, 6.0 * scale, crate::theme::palette().active);
            if is_selected {
                crate::theme::accent()
            } else {
                crate::theme::palette().text
            }
        } else {
            crate::theme::palette().text
        };

        let tx = lr.x + pad_l;
        let tw = (lr.width as i32 - pad_l - pad_r).max(24);
        draw_font_preview_bgra(
            surface.pixels_mut(),
            sw,
            sh,
            tx,
            lr.y,
            tw,
            lr.height as i32,
            display,
            family,
            TextStyle::UiCaption,
            scale,
            fg,
        );
    }

    // 超出一页时在右侧绘制纤细圆角滚动条指示器（与命中检测共用同一套几何坐标）。
    if let Some((hit_track, vis_thumb)) =
        font_list_scrollbar_rects(rect, scale, scroll_offset, total_count, max_visible)
    {
        let thumb_hov = dragging_scroll || hit_track.contains(cursor);
        let thumb_local = PhysicalRect::new(
            vis_thumb.x - mb.x,
            vis_thumb.y - mb.y,
            vis_thumb.width,
            vis_thumb.height,
        );
        let thumb_color = if dragging_scroll {
            crate::theme::accent()
        } else if thumb_hov {
            crate::theme::palette().text_hint
        } else {
            crate::theme::palette().grip
        };
        surface.fill_rounded_rect(thumb_local, vis_thumb.width as f32 * 0.5, thumb_color);
    }
}
