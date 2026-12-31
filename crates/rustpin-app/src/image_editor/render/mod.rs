//! 图像编辑器自绘渲染与布局命中计算模块。

mod cache;
mod chrome;
mod layout;
mod overlays;
mod viewport;

pub use cache::{CompositeCache, EditorBackBuffer, RenderScope};
pub use layout::{compute_empty_layout, EditorControl, EditorLayout};

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use crate::floating_ui::{draw_tooltip_card, measure_tooltip};
use crate::icons::{draw_app_icon, draw_minimize_icon, draw_toolbar_icon_sized};
use crate::render::{draw_font_list_popup, Surface};
use crate::session::{FontPickerState, ToolbarAction};
use crate::text::{TextAlign, TextRun, TextStyle};
use crate::theme::{
    CONTROL_BORDER, DANGER_BTN_HOVER, TEXT_HINT, TEXT_MUTED, TOOLBAR_ACTIVE, TOOLBAR_BORDER,
    TOOLBAR_HOVER, TOOLBAR_ICON, WHITE,
};

use super::state::{EditorTool, ImageEditorDoc};
use cache::*;
use chrome::*;
use layout::*;
use overlays::*;
use viewport::*;

pub fn render_empty_editor_to_backbuffer(
    backbuffer: &mut EditorBackBuffer,
    layout: &EditorLayout,
    topmost: bool,
    hovered: Option<EditorControl>,
) {
    let w = layout.width;
    let h = layout.height;
    let s = layout.scale;
    if w <= 0 || h <= 0 || backbuffer.size() != (w, h) {
        return;
    }

    let canvas_rc = layout.canvas_rect;
    let canvas_r = 10.0 * s;
    let mut texts = Vec::with_capacity(8);

    {
        let mut surface = Surface::new(w as usize, h as usize, backbuffer.pixels_mut());
        surface.fill_rect(0, 0, w, h, WHITE);
        surface.fill_rect(
            canvas_rc.x,
            canvas_rc.y,
            canvas_rc.width as i32,
            canvas_rc.height as i32,
            CANVAS_BG,
        );
        draw_dotted_grid(&mut surface, canvas_rc, None, s);

        // 中央圆角引导卡片
        let card_w = (460.0 * s).round().min(canvas_rc.width as f32 - 48.0 * s) as i32;
        let card_h = (252.0 * s).round().min(canvas_rc.height as f32 - 48.0 * s) as i32;
        let card_x = canvas_rc.x + (canvas_rc.width as i32 - card_w) / 2;
        let card_y = canvas_rc.y + (canvas_rc.height as i32 - card_h) / 2;
        let card_rc = PhysicalRect::new(
            card_x,
            card_y,
            card_w.max(120) as u32,
            card_h.max(120) as u32,
        );
        let card_r = 14.0 * s;
        surface.draw_soft_shadow(card_rc, card_r, (4.0 * s).round() as i32);
        surface.fill_rounded_rect(card_rc, card_r, WHITE);
        surface.stroke_rounded_rect(card_rc, card_r, 1.5, CONTROL_BORDER);

        // 顶部柔和圆形徽标 + 导入图标
        let icon_bg_sz = (56.0 * s).round() as i32;
        let icon_bg_x = card_rc.x + (card_rc.width as i32 - icon_bg_sz) / 2;
        let icon_bg_y = card_rc.y + (34.0 * s).round() as i32;
        let icon_bg = PhysicalRect::new(icon_bg_x, icon_bg_y, icon_bg_sz as u32, icon_bg_sz as u32);
        surface.fill_rounded_rect(icon_bg, icon_bg_sz as f32 * 0.5, TOOLBAR_ACTIVE);
        draw_import_icon(
            &mut surface,
            icon_bg.x as f32 + icon_bg.width as f32 * 0.5,
            icon_bg.y as f32 + icon_bg.height as f32 * 0.5,
            24.0 * s,
            crate::theme::accent(),
        );

        let title_y = icon_bg.bottom() + (16.0 * s).round() as i32;
        texts.push(TextRun {
            x: card_rc.x + (20.0 * s).round() as i32,
            y: title_y,
            width: (card_rc.width as i32 - (40.0 * s).round() as i32).max(80),
            height: (26.0 * s).round() as i32,
            text: "拖入图片到此处开始编辑".into(),
            style: TextStyle::UiBodySemibold,
            align: TextAlign::Center,
            color: TOOLBAR_ICON,
        });

        let sub_y = title_y + (28.0 * s).round() as i32;
        texts.push(TextRun {
            x: card_rc.x + (20.0 * s).round() as i32,
            y: sub_y,
            width: (card_rc.width as i32 - (40.0 * s).round() as i32).max(80),
            height: (22.0 * s).round() as i32,
            text: "支持 PNG / JPG / BMP / GIF / WEBP · 条带裁切、裁剪与标注".into(),
            style: TextStyle::UiRegular,
            align: TextAlign::Center,
            color: TEXT_MUTED,
        });

        // 蓝色主按钮「导入图片」
        if let Some(btn_hit) = layout
            .hits
            .iter()
            .find(|h| h.id == EditorControl::ImportImage)
        {
            let hov = hovered == Some(EditorControl::ImportImage);
            let br = 8.0 * s;
            surface.fill_rounded_rect(
                btn_hit.rect,
                br,
                if hov {
                    crate::theme::accent_hover()
                } else {
                    crate::theme::accent()
                },
            );
            texts.push(TextRun {
                x: btn_hit.rect.x,
                y: btn_hit.rect.y,
                width: btn_hit.rect.width as i32,
                height: btn_hit.rect.height as i32,
                text: "导入图片".into(),
                style: TextStyle::UiBodySemibold,
                align: TextAlign::Center,
                color: WHITE,
            });
        }

        clip_rounded_corners_to_white(&mut surface, canvas_rc, canvas_r);
        surface.stroke_rounded_rect(canvas_rc, canvas_r, 1.0, TOOLBAR_BORDER);

        // 顶部标题栏
        let pad_x = (14.0 * s).round() as i32;
        let icon_sz = (22.0 * s).round() as i32;
        let icon_rect = PhysicalRect::new(
            pad_x,
            (layout.title_h - icon_sz) / 2,
            icon_sz as u32,
            icon_sz as u32,
        );
        draw_app_icon(&mut surface, icon_rect);
        let title_x = icon_rect.right() + (8.0 * s).round() as i32;
        let title_right = layout
            .hits
            .iter()
            .find(|h| h.id == EditorControl::ToggleTopmost)
            .map(|h| h.rect.x - (10.0 * s).round() as i32)
            .unwrap_or(w - 120);
        texts.push(TextRun {
            x: title_x,
            y: 0,
            width: (title_right - title_x).max(60),
            height: layout.title_h,
            text: "图像编辑 · 导入图片".into(),
            style: TextStyle::UiBodySemibold,
            align: TextAlign::LeftEllipsis,
            color: TOOLBAR_ICON,
        });

        let btn_r = 6.0 * s;
        let cap_icon_box = (15.0 * s).round();
        for hit in &layout.hits {
            let hov = hovered == Some(hit.id);
            let cx = hit.rect.x as f32 + hit.rect.width as f32 * 0.5;
            let cy = hit.rect.y as f32 + hit.rect.height as f32 * 0.5;
            match hit.id {
                EditorControl::ToggleTopmost => {
                    draw_small_btn_bg(&mut surface, hit.rect, topmost, hov, btn_r);
                    let fg = if topmost {
                        crate::theme::accent()
                    } else {
                        TOOLBAR_ICON
                    };
                    draw_toolbar_icon_sized(
                        &mut surface,
                        ToolbarAction::Pin,
                        cx,
                        cy,
                        cap_icon_box,
                        fg,
                    );
                }
                EditorControl::Minimize => {
                    draw_small_btn_bg(&mut surface, hit.rect, false, hov, btn_r);
                    draw_minimize_icon(&mut surface, cx, cy, cap_icon_box, TOOLBAR_ICON);
                }
                EditorControl::Close => {
                    let bg = if hov {
                        DANGER_BTN_HOVER
                    } else {
                        Rgba::new(0, 0, 0, 0)
                    };
                    if bg.a > 0 {
                        surface.fill_rounded_rect(hit.rect, btn_r, bg);
                    }
                    let fg = if hov { WHITE } else { TOOLBAR_ICON };
                    draw_toolbar_icon_sized(
                        &mut surface,
                        ToolbarAction::Cancel,
                        cx,
                        cy,
                        cap_icon_box,
                        fg,
                    );
                }
                _ => {}
            }
        }

        // 底部提示栏
        texts.push(TextRun {
            x: pad_x,
            y: h - layout.footer_h,
            width: (w - pad_x * 2).max(120),
            height: layout.footer_h,
            text: "等待导入图片 · 快捷键 Ctrl+O 打开本地图片，Esc 关闭窗口".into(),
            style: TextStyle::UiRegular,
            align: TextAlign::Center,
            color: TEXT_HINT,
        });
    }

    if !texts.is_empty() {
        crate::text_engine::draw_runs_bgra(
            backbuffer.pixels_mut(),
            w as usize,
            h as usize,
            s,
            &texts,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_editor_to_backbuffer(
    backbuffer: &mut EditorBackBuffer,
    layout: &EditorLayout,
    doc: &ImageEditorDoc,
    cache: &mut CompositeCache,
    topmost: bool,
    hovered: Option<EditorControl>,
    font_picker: Option<&FontPickerState>,
    cursor: PhysicalPoint,
    dragging_font_scroll: bool,
    scope: RenderScope,
) {
    let w = layout.width;
    let h = layout.height;
    let s = layout.scale;
    if w <= 0 || h <= 0 || backbuffer.size() != (w, h) {
        return;
    }

    let mut texts = Vec::with_capacity(16);
    {
        let mut surface = Surface::new(w as usize, h as usize, backbuffer.pixels_mut());
        rasterize_editor_pixels(
            &mut surface,
            layout,
            doc,
            cache,
            topmost,
            hovered,
            font_picker,
            cursor,
            dragging_font_scroll,
            scope,
            &mut texts,
        );
    }

    if !texts.is_empty() {
        crate::text_engine::draw_runs_bgra(
            backbuffer.pixels_mut(),
            w as usize,
            h as usize,
            s,
            &texts,
        );
    }

    if scope == RenderScope::Full && layout.font_popup.is_none() {
        let tooltip_target = hovered.and_then(|id| {
            let (label, keys) = id.tooltip_parts(topmost)?;
            let hit = layout.hits.iter().find(|h| h.id == id)?;
            Some((hit.rect, label, keys))
        });
        if let Some((btn_rc, label, keys)) = tooltip_target {
            let mut overlay_texts = Vec::with_capacity(4);
            {
                let mut surface = Surface::new(w as usize, h as usize, backbuffer.pixels_mut());
                let (tip_w, tip_h, _, _) = measure_tooltip(label, keys, s);
                let gap = (6.0 * s).round() as i32;
                let tx = (btn_rc.x + btn_rc.width as i32 / 2 - tip_w / 2)
                    .clamp(8, (w - tip_w - 8).max(8));
                let ty = if btn_rc.y - gap - tip_h >= 6 {
                    btn_rc.y - gap - tip_h
                } else {
                    (btn_rc.bottom() + gap).min((h - tip_h - 6).max(6))
                };
                let tip_rc = PhysicalRect::new(tx, ty, tip_w as u32, tip_h as u32);
                draw_tooltip_card(
                    &mut surface,
                    tip_rc,
                    label,
                    keys,
                    s,
                    true,
                    &mut overlay_texts,
                );
            }
            if !overlay_texts.is_empty() {
                crate::text_engine::draw_runs_bgra(
                    backbuffer.pixels_mut(),
                    w as usize,
                    h as usize,
                    s,
                    &overlay_texts,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rasterize_editor_pixels(
    surface: &mut Surface<'_>,
    layout: &EditorLayout,
    doc: &ImageEditorDoc,
    cache: &mut CompositeCache,
    topmost: bool,
    hovered: Option<EditorControl>,
    font_picker: Option<&FontPickerState>,
    cursor: PhysicalPoint,
    dragging_font_scroll: bool,
    scope: RenderScope,
    texts: &mut Vec<TextRun>,
) {
    let w = layout.width;
    let h = layout.height;
    let s = layout.scale;
    let canvas_rc = layout.canvas_rect;
    let canvas_r = 10.0 * s;

    match scope {
        RenderScope::Full => {
            surface.fill_rect(0, 0, w, h, WHITE);
        }
        RenderScope::CanvasOnly => {
            // 先用纯白清理画布框外缘 1px 描边环，防止重复抗锯齿叠加变深。
            let paint_rc = layout.canvas_paint_rect();
            for halo in rect_difference(paint_rc, canvas_rc).into_iter().flatten() {
                surface.fill_rect(halo.x, halo.y, halo.width as i32, halo.height as i32, WHITE);
            }
        }
    }

    // 1. 中央圆角点阵画布背景（跳过被不透明图像完全覆盖的内部区域，显著减少大窗过绘）
    let (sx, sy, sw, sh) = doc
        .viewport
        .image_screen_rect(canvas_rc, doc.width(), doc.height());
    let img_screen_rc = PhysicalRect::new(
        sx.floor() as i32,
        sy.floor() as i32,
        sw.ceil().max(1.0) as u32,
        sh.ceil().max(1.0) as u32,
    );
    let opaque_img_vis = viewport_opaque_rect(
        canvas_rc,
        surface.width() as i32,
        surface.height() as i32,
        sx,
        sy,
        sw,
        sh,
        doc.viewport.zoom,
        doc.width() as i32,
        doc.height() as i32,
    );

    if let Some(ov) = opaque_img_vis {
        for strip in rect_difference(canvas_rc, ov).into_iter().flatten() {
            surface.fill_rect(
                strip.x,
                strip.y,
                strip.width as i32,
                strip.height as i32,
                CANVAS_BG,
            );
        }
    } else {
        surface.fill_rect(
            canvas_rc.x,
            canvas_rc.y,
            canvas_rc.width as i32,
            canvas_rc.height as i32,
            CANVAS_BG,
        );
    }
    draw_dotted_grid(surface, canvas_rc, opaque_img_vis, s);

    // 2. 图像外投影（仅绘四周外露细条，跳过图像内部）与高质量缩放绘制
    draw_image_shadow_clipped(surface, img_screen_rc, canvas_rc, opaque_img_vis);
    blit_viewport_image(surface, doc, cache, canvas_rc, sx, sy, sw, sh);

    // 3. 条带裁切（红色半透明带 + 虚线边界）或框选裁剪遮罩
    if let Some(sel) = doc
        .strip
        .filter(|st| st.is_valid(doc.width(), doc.height()))
    {
        draw_strip_cut_overlay(
            surface,
            canvas_rc,
            sx,
            sy,
            sw,
            sh,
            doc.viewport.zoom,
            sel,
            s,
        );
    } else if let Some(rc) = doc.crop_rect.filter(|r| r.width >= 8 && r.height >= 8) {
        draw_rect_crop_overlay(surface, canvas_rc, img_screen_rc, doc, rc, s, texts);
    }
    if let Some(trect) = doc.canvas.active_text_box() {
        let zoom = doc.viewport.zoom;
        let tx0 = (sx + trect.x as f32 * zoom).round() as i32;
        let ty0 = (sy + trect.y as f32 * zoom).round() as i32;
        let tx1 = (sx + trect.right() as f32 * zoom).round() as i32;
        let ty1 = (sy + trect.bottom() as f32 * zoom).round() as i32;
        let screen_box = PhysicalRect::new(
            tx0,
            ty0,
            (tx1 - tx0).max(2) as u32,
            (ty1 - ty0).max(2) as u32,
        );
        if let Some(vis) = screen_box.intersect(&canvas_rc) {
            let dash = (5.0 * s).round().max(4.0) as i32;
            let gap = (4.0 * s).round().max(3.0) as i32;
            let thick = (1.5 * s).round().max(1.0) as i32;
            draw_dashed_hline(
                surface,
                vis.x,
                vis.right(),
                vis.y,
                thick,
                dash,
                gap,
                crate::theme::accent(),
            );
            draw_dashed_hline(
                surface,
                vis.x,
                vis.right(),
                (vis.bottom() - thick).max(vis.y),
                thick,
                dash,
                gap,
                crate::theme::accent(),
            );
            draw_dashed_vline(
                surface,
                vis.x,
                vis.y,
                vis.bottom(),
                thick,
                dash,
                gap,
                crate::theme::accent(),
            );
            draw_dashed_vline(
                surface,
                (vis.right() - thick).max(vis.x),
                vis.y,
                vis.bottom(),
                thick,
                dash,
                gap,
                crate::theme::accent(),
            );
        }
    }

    // 4. 清理画布四角外溢像素并描边圆角画布框
    clip_rounded_corners_to_white(surface, canvas_rc, canvas_r);
    surface.stroke_rounded_rect(canvas_rc, canvas_r, 1.0, TOOLBAR_BORDER);

    // 5. 悬浮白色圆角「裁剪」确认胶囊按钮
    if let Some(cut_hit) = layout
        .hits
        .iter()
        .find(|h| h.id == EditorControl::ConfirmCut)
    {
        let is_hov = hovered == Some(EditorControl::ConfirmCut);
        let pill_r = cut_hit.rect.height as f32 * 0.5;
        surface.draw_soft_shadow(cut_hit.rect, pill_r, (2.5 * s).round() as i32);
        surface.fill_rounded_rect(
            cut_hit.rect,
            pill_r,
            if is_hov { TOOLBAR_ACTIVE } else { WHITE },
        );
        surface.stroke_rounded_rect(
            cut_hit.rect,
            pill_r,
            1.0,
            if is_hov {
                crate::theme::accent()
            } else {
                TOOLBAR_BORDER
            },
        );
        texts.push(TextRun {
            x: cut_hit.rect.x,
            y: cut_hit.rect.y,
            width: cut_hit.rect.width as i32,
            height: cut_hit.rect.height as i32,
            text: "裁剪".into(),
            style: TextStyle::UiBodySemibold,
            align: TextAlign::Center,
            color: if is_hov {
                crate::theme::accent()
            } else {
                TOOLBAR_ICON
            },
        });
    }

    // 6. 悬浮二级选项条与字体下拉列表弹层（选中条带裁切或标注工具时展示）
    if let Some(bar_rc) = layout.style_bar_rect {
        match doc.active_tool {
            Some(EditorTool::StripCut) => {
                draw_strip_axis_bar(surface, bar_rc, layout, doc, hovered, texts);
            }
            Some(EditorTool::Annotate(kind)) => {
                draw_annotation_style_bar(
                    surface,
                    bar_rc,
                    layout,
                    doc,
                    kind,
                    hovered,
                    font_picker,
                    texts,
                );
            }
            Some(EditorTool::RectCrop) | None => {}
        }
    }
    if let Some(pop) = &layout.font_popup {
        let mb = PhysicalRect::new(0, 0, w.max(1) as u32, h.max(1) as u32);
        draw_font_list_popup(
            surface,
            &doc.canvas.text_font,
            mb,
            pop.scale,
            pop.rect,
            &pop.items,
            pop.scroll_offset,
            pop.total_count,
            pop.max_visible,
            pop.highlight_idx,
            pop.hovered_idx,
            cursor,
            dragging_font_scroll,
            texts,
        );
    }

    if scope == RenderScope::CanvasOnly {
        return;
    }

    // 7. 顶部自定义白底标题栏（绘制真实 RustPin 应用图标，与调色板和任务栏统一）
    let pad_x = (14.0 * s).round() as i32;
    let icon_sz = (22.0 * s).round() as i32;
    let icon_rect = PhysicalRect::new(
        pad_x,
        (layout.title_h - icon_sz) / 2,
        icon_sz as u32,
        icon_sz as u32,
    );
    draw_app_icon(surface, icon_rect);

    let title_x = icon_rect.right() + (8.0 * s).round() as i32;
    let title_right = layout
        .hits
        .iter()
        .find(|h| h.id == EditorControl::ToggleTopmost)
        .map(|h| h.rect.x - (10.0 * s).round() as i32)
        .unwrap_or(w - 120);
    texts.push(TextRun {
        x: title_x,
        y: 0,
        width: (title_right - title_x).max(60),
        height: layout.title_h,
        text: "图像编辑".into(),
        style: TextStyle::UiBodySemibold,
        align: TextAlign::LeftEllipsis,
        color: TOOLBAR_ICON,
    });

    // 8. 底部状态信息（缩放比例 + 图像像素尺寸）与工具栏分组分隔线
    let footer_y = h - layout.footer_h;
    let zoom_hit = layout
        .hits
        .iter()
        .find(|hit| hit.id == EditorControl::ZoomReset);
    if let Some(zh) = zoom_hit {
        let z_hov = hovered == Some(EditorControl::ZoomReset);
        if z_hov {
            surface.fill_rounded_rect(zh.rect, 6.0 * s, TOOLBAR_HOVER);
        }
        texts.push(TextRun {
            x: zh.rect.x,
            y: footer_y,
            width: zh.rect.width as i32,
            height: layout.footer_h,
            text: format!("缩放: {}%", doc.viewport.zoom_percent()),
            style: TextStyle::UiRegular,
            align: TextAlign::Center,
            color: if z_hov {
                crate::theme::accent()
            } else {
                TEXT_MUTED
            },
        });
        let dim_x = zh.rect.right() + (12.0 * s).round() as i32;
        texts.push(TextRun {
            x: dim_x,
            y: footer_y,
            width: (180.0 * s).round() as i32,
            height: layout.footer_h,
            text: format!("尺寸: {} x {}", doc.width(), doc.height()),
            style: TextStyle::UiRegular,
            align: TextAlign::Left,
            color: TEXT_MUTED,
        });
    }

    let div_y = footer_y + (13.0 * s).round() as i32;
    let div_h = (layout.footer_h - (26.0 * s).round() as i32).max(12);
    for &dx in &layout.dividers {
        surface.fill_rect(dx, div_y, 1, div_h, TOOLBAR_BORDER);
    }

    // 9. 绘制顶部窗口按钮与底部全部图标按钮
    draw_chrome_and_toolbar_buttons(surface, layout, doc, topmost, hovered);

    // 10. 无边框窗口细外边框（浅色桌面下边界更利落）
    surface.stroke_rounded_rect(
        PhysicalRect::new(0, 0, w as u32, h as u32),
        8.0 * s,
        1.0,
        TOOLBAR_BORDER,
    );
}
