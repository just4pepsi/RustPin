//! 主工具栏、下拉切换菜单与二维码弹出卡片渲染及脏区收集。
//!
//! 对应的二级样式条、图形控点与复用矢量图元分别位于 [super::style_bar]、
//! [super::shape_handles] 与 [super::primitives]。

use rustpin_core::{PhysicalRect, Rgba};

use crate::floating_ui::{draw_tooltip_card, measure_tooltip};
use crate::icons::{
    draw_checkmark_icon, draw_chevron_icon, draw_external_link_icon, draw_toolbar_icon,
};
use crate::session::{CaptureSession, SaveMode, ToolbarAction, ToolbarMenu};
use crate::text::{measure_text_width, TextAlign, TextRun, TextStyle};
use crate::theme::{ToolbarTheme, SUCCESS_GREEN, SUCCESS_SOFT};

use super::primitives::draw_toolbar_grip;
use super::surface::Surface;
use super::{push_clamped, shadow_bounds};

/// 查找当前悬停主工具栏按钮的提示文案与按钮本地矩形。
fn hovered_toolbar_tooltip(
    session: &CaptureSession,
    layout: &crate::session::ToolbarLayout,
    mb: PhysicalRect,
) -> Option<((&'static str, &'static [&'static str]), PhysicalRect)> {
    if session.toolbar_menu != ToolbarMenu::None {
        return None;
    }
    let hovered = session.hovered_action?;
    let tip = hovered.tooltip()?;
    let rect = match hovered {
        ToolbarAction::QrCode => layout.qr_button?,
        ToolbarAction::ToggleShapeMenu => layout.shape_chevron_rect?,
        ToolbarAction::TogglePenMenu => layout.pen_chevron_rect?,
        ToolbarAction::ToggleArrowMenu => layout.arrow_chevron_rect?,
        ToolbarAction::ToggleTextMenu => layout.text_chevron_rect?,
        ToolbarAction::ToggleSaveMenu => layout.save_chevron_rect?,
        _ => layout.buttons.iter().find(|b| b.action == hovered)?.rect,
    };
    if rect.is_empty() {
        return None;
    }
    Some((
        tip,
        PhysicalRect::new(rect.x - mb.x, rect.y - mb.y, rect.width, rect.height),
    ))
}

/// 计算主工具栏悬浮提示气泡位置：优先避开二级样式条一侧弹出，触边自动翻转。
fn compute_toolbar_tooltip_rect(
    session: &CaptureSession,
    layout: &crate::session::ToolbarLayout,
    bar_local: PhysicalRect,
    item_local: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
    tip_size: (i32, i32),
) -> PhysicalRect {
    let (tip_w, tip_h) = tip_size;
    let theme = ToolbarTheme::for_scale(scale);
    let tip_x = (item_local.x + item_local.width as i32 / 2 - tip_w / 2)
        .clamp(8, (mb.width as i32 - tip_w - 8).max(8));
    let tip_gap = theme.tooltip_gap;
    let style_below = session
        .style_bar_layout()
        .is_some_and(|sb| sb.bar_rect.y >= layout.bar_rect.bottom());
    let below_y = bar_local.bottom() + tip_gap;
    let above_y = bar_local.y - tip_gap - tip_h;
    let tip_y = if style_below {
        if above_y >= 4 {
            above_y
        } else {
            below_y.min((mb.height as i32 - tip_h - 4).max(4))
        }
    } else if below_y + tip_h <= mb.height as i32 - 4 {
        below_y
    } else if above_y >= 4 {
        above_y
    } else {
        below_y.min((mb.height as i32 - tip_h - 4).max(4))
    };
    PhysicalRect::new(tip_x, tip_y, tip_w as u32, tip_h as u32)
}

pub(super) fn collect_toolbar_bounds(
    session: &CaptureSession,
    layout: &crate::session::ToolbarLayout,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let bar_local = PhysicalRect::new(
        layout.bar_rect.x - mb.x,
        layout.bar_rect.y - mb.y,
        layout.bar_rect.width,
        layout.bar_rect.height,
    );
    push_clamped(
        out,
        shadow_bounds(bar_local, (3.0 * scale).round() as i32),
        mon_local,
    );

    if let Some(menu) = session.toolbar_menu_layout() {
        let menu_local = PhysicalRect::new(
            menu.rect.x - mb.x,
            menu.rect.y - mb.y,
            menu.rect.width,
            menu.rect.height,
        );
        push_clamped(
            out,
            shadow_bounds(menu_local, (3.5 * scale).round() as i32),
            mon_local,
        );
        return;
    }

    if let Some(menu) = session.save_menu_layout() {
        let menu_local = PhysicalRect::new(
            menu.rect.x - mb.x,
            menu.rect.y - mb.y,
            menu.rect.width,
            menu.rect.height,
        );
        push_clamped(
            out,
            shadow_bounds(menu_local, (3.5 * scale).round() as i32),
            mon_local,
        );
        return;
    }

    if let Some(qr_menu) = session.qr_menu_layout() {
        let menu_local = PhysicalRect::new(
            qr_menu.rect.x - mb.x,
            qr_menu.rect.y - mb.y,
            qr_menu.rect.width,
            qr_menu.rect.height,
        );
        push_clamped(
            out,
            shadow_bounds(menu_local, (3.5 * scale).round() as i32),
            mon_local,
        );
        return;
    }

    if let Some(((label, keys), item_local)) = hovered_toolbar_tooltip(session, layout, mb) {
        let (tip_w, tip_h, _, _) = measure_tooltip(label, keys, scale);
        let tip_rect = compute_toolbar_tooltip_rect(
            session,
            layout,
            bar_local,
            item_local,
            mb,
            scale,
            (tip_w, tip_h),
        );
        push_clamped(
            out,
            shadow_bounds(tip_rect, (2.5 * scale).round() as i32),
            mon_local,
        );
    }
}

pub(super) fn draw_toolbar(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let Some(layout) = session.toolbar_layout() else {
        return;
    };
    let bar_global = layout.bar_rect;
    if bar_global.intersect(&mb).is_none() {
        return;
    }

    let bar_local = PhysicalRect::new(
        bar_global.x - mb.x,
        bar_global.y - mb.y,
        bar_global.width,
        bar_global.height,
    );
    let theme = ToolbarTheme::for_scale(scale);
    let radius = theme.bar_radius;
    let btn_radius = theme.btn_radius;

    surface.draw_soft_shadow(bar_local, radius, (3.0 * scale).round() as i32);
    surface.fill_rounded_rect(bar_local, radius, crate::theme::palette().toolbar_bg);
    surface.stroke_rounded_rect(
        bar_local,
        radius,
        theme.border_width,
        crate::theme::palette().border,
    );

    // 左侧 6 点抓手装饰（居中于 grip 槽位，与 Slint 工具栏保持一致）。
    let grip_cx = bar_local.x as f32 + theme.pad_x as f32 + theme.grip_w as f32 * 0.5;
    let grip_cy = bar_local.y as f32 + bar_local.height as f32 * 0.5;
    draw_toolbar_grip(surface, grip_cx, grip_cy, scale);

    // 工具分组竖向分隔线。
    let div_y = bar_local.y + (9.0 * scale).round() as i32;
    let div_h = (bar_local.height as i32 - (18.0 * scale).round() as i32).max(4);
    for &div_gx in &layout.dividers {
        surface.fill_rect(
            div_gx - mb.x,
            div_y,
            1,
            div_h,
            crate::theme::palette().border,
        );
    }

    for &btn in layout.buttons.iter().filter(|btn| !btn.rect.is_empty()) {
        let local = PhysicalRect::new(
            btn.rect.x - mb.x,
            btn.rect.y - mb.y,
            btn.rect.width,
            btn.rect.height,
        );
        let active = matches!(
            btn.action,
            ToolbarAction::Tool(t) if session.canvas.active_tool == Some(t)
        ) || (btn.action == ToolbarAction::Ocr && session.ocr_overlay.is_ocr_active())
            || (btn.action == ToolbarAction::Translate
                && session.ocr_overlay.is_translate_active())
            || (btn.action == ToolbarAction::ToggleWhiteboard && session.whiteboard_mode);
        let disabled = (btn.action == ToolbarAction::Undo && !session.canvas.can_undo())
            || (btn.action == ToolbarAction::ClearCanvas && !session.canvas.has_renderables());
        let hovered = session.hovered_action == Some(btn.action);

        if active {
            surface.fill_rounded_rect(local, btn_radius, crate::theme::palette().active);
        } else if hovered && !disabled {
            surface.fill_rounded_rect(local, btn_radius, crate::theme::palette().hover);
        }

        let icon_color = if active {
            crate::theme::palette().accent_text
        } else if disabled {
            crate::theme::palette().text_disabled
        } else {
            crate::theme::palette().text
        };
        let cx = local.x as f32 + local.width as f32 * 0.5;
        let cy = local.y as f32 + local.height as f32 * 0.5;
        draw_toolbar_icon(surface, btn.action, cx, cy, theme.icon_scale, icon_color);
    }

    // 检测到选区二维码时，在工具栏内动态渲染醒目的二维码图标按钮。
    if let Some(qr_rect) = layout.qr_button {
        let local = PhysicalRect::new(
            qr_rect.x - mb.x,
            qr_rect.y - mb.y,
            qr_rect.width,
            qr_rect.height,
        );
        let is_open = session.toolbar_menu == ToolbarMenu::Qr;
        let hovered = session.hovered_action == Some(ToolbarAction::QrCode);
        let bg = if is_open {
            crate::theme::palette().active
        } else if hovered {
            crate::theme::accent_soft()
        } else {
            Rgba {
                a: 0x1A,
                ..crate::theme::accent()
            }
        };
        surface.fill_rounded_rect(local, btn_radius, bg);
        draw_toolbar_icon(
            surface,
            ToolbarAction::QrCode,
            local.x as f32 + local.width as f32 * 0.5,
            local.y as f32 + local.height as f32 * 0.5,
            theme.icon_scale,
            crate::theme::palette().accent_text,
        );
    }

    // 几何图形/聚光灯、画笔/荧光笔、箭头/折线、文本/水印 与 保存/快速保存 组合下拉触发小三角按钮。
    for (chev_opt, menu_kind, toggle_action) in [
        (
            layout.shape_chevron_rect,
            ToolbarMenu::ShapeGroup,
            ToolbarAction::ToggleShapeMenu,
        ),
        (
            layout.pen_chevron_rect,
            ToolbarMenu::PenGroup,
            ToolbarAction::TogglePenMenu,
        ),
        (
            layout.arrow_chevron_rect,
            ToolbarMenu::ArrowGroup,
            ToolbarAction::ToggleArrowMenu,
        ),
        (
            layout.text_chevron_rect,
            ToolbarMenu::TextGroup,
            ToolbarAction::ToggleTextMenu,
        ),
        (
            layout.save_chevron_rect,
            ToolbarMenu::SaveGroup,
            ToolbarAction::ToggleSaveMenu,
        ),
    ] {
        let Some(chev_rect) = chev_opt else {
            continue;
        };
        let chev_local = PhysicalRect::new(
            chev_rect.x - mb.x,
            chev_rect.y - mb.y,
            chev_rect.width,
            chev_rect.height,
        );
        let is_open = session.toolbar_menu == menu_kind;
        let chev_hovered = session.hovered_action == Some(toggle_action);
        if is_open {
            surface.fill_rounded_rect(chev_local, btn_radius, crate::theme::palette().active);
        } else if chev_hovered {
            surface.fill_rounded_rect(chev_local, btn_radius, crate::theme::palette().hover);
        }
        draw_chevron_icon(
            surface,
            chev_local.x as f32 + chev_local.width as f32 * 0.5,
            chev_local.y as f32 + chev_local.height as f32 * 0.5,
            scale * 0.92,
            is_open,
            if is_open {
                crate::theme::palette().accent_text
            } else {
                crate::theme::palette().text_hint
            },
        );
    }

    // 打开下拉切换菜单时绘制白底圆角选项卡片（不再重叠按钮提示气泡）。
    if let Some(menu) = session.toolbar_menu_layout() {
        let menu_local = PhysicalRect::new(
            menu.rect.x - mb.x,
            menu.rect.y - mb.y,
            menu.rect.width,
            menu.rect.height,
        );
        let menu_radius = 12.0 * scale;
        surface.draw_soft_shadow(menu_local, menu_radius, (3.5 * scale).round() as i32);
        surface.fill_rounded_rect(menu_local, menu_radius, crate::theme::palette().toolbar_bg);
        surface.stroke_rounded_rect(
            menu_local,
            menu_radius,
            theme.border_width,
            crate::theme::palette().border,
        );

        let group_tool = match menu.kind {
            ToolbarMenu::ShapeGroup => session.shape_group_tool,
            ToolbarMenu::PenGroup => session.pen_group_tool,
            ToolbarMenu::ArrowGroup => session.arrow_group_tool,
            ToolbarMenu::TextGroup => session.text_group_tool,
            ToolbarMenu::None | ToolbarMenu::SaveGroup | ToolbarMenu::Qr => {
                session.arrow_group_tool
            }
        };
        for (kind, label, shortcut, gr) in menu.items {
            let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
            let is_active = session.canvas.active_tool == Some(kind)
                || (session.canvas.active_tool.is_none() && group_tool == kind);
            let is_hov = matches!(
                session.hovered_action,
                Some(
                    ToolbarAction::SelectShapeGroupTool(k)
                        | ToolbarAction::SelectPenGroupTool(k)
                        | ToolbarAction::SelectArrowGroupTool(k)
                        | ToolbarAction::SelectTextGroupTool(k)
                ) if k == kind
            );
            if is_active {
                surface.fill_rounded_rect(lr, 8.0 * scale, crate::theme::palette().active);
            } else if is_hov {
                surface.fill_rounded_rect(lr, 8.0 * scale, crate::theme::palette().hover);
            }

            let icon_color = if is_active {
                crate::theme::palette().accent_text
            } else {
                crate::theme::palette().text
            };
            let icon_cx = lr.x as f32 + 19.0 * scale;
            let icon_cy = lr.y as f32 + lr.height as f32 * 0.5;
            draw_toolbar_icon(
                surface,
                ToolbarAction::Tool(kind),
                icon_cx,
                icon_cy,
                theme.icon_scale * 0.94,
                icon_color,
            );

            let label_x = lr.x + (36.0 * scale).round() as i32;
            let shortcut_w = (54.0 * scale).round() as i32;
            let label_w = (lr.width as i32
                - (36.0 * scale).round() as i32
                - shortcut_w
                - (8.0 * scale).round() as i32)
                .max(32);
            texts.push(TextRun {
                x: label_x,
                y: lr.y,
                width: label_w,
                height: lr.height as i32,
                text: label.into(),
                style: TextStyle::UiRegular,
                align: TextAlign::Left,
                color: icon_color,
            });
            texts.push(TextRun {
                x: lr.right() - shortcut_w - (8.0 * scale).round() as i32,
                y: lr.y,
                width: shortcut_w,
                height: lr.height as i32,
                text: shortcut.into(),
                style: TextStyle::UiCaption,
                align: TextAlign::Center,
                color: crate::theme::palette().text_hint,
            });
        }
        return;
    }

    // 保存 / 快速保存 下拉切换菜单（白底圆角卡片，点击直接切换并执行对应保存）。
    if let Some(menu) = session.save_menu_layout() {
        let menu_local = PhysicalRect::new(
            menu.rect.x - mb.x,
            menu.rect.y - mb.y,
            menu.rect.width,
            menu.rect.height,
        );
        let menu_radius = 12.0 * scale;
        surface.draw_soft_shadow(menu_local, menu_radius, (3.5 * scale).round() as i32);
        surface.fill_rounded_rect(menu_local, menu_radius, crate::theme::palette().toolbar_bg);
        surface.stroke_rounded_rect(
            menu_local,
            menu_radius,
            theme.border_width,
            crate::theme::palette().border,
        );

        for (mode, label, shortcut, gr) in menu.items {
            let lr = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
            let is_active = session.save_mode == mode;
            let is_hov = session.hovered_action == Some(ToolbarAction::SelectSaveGroupMode(mode));
            if is_active {
                surface.fill_rounded_rect(lr, 8.0 * scale, crate::theme::palette().active);
            } else if is_hov {
                surface.fill_rounded_rect(lr, 8.0 * scale, crate::theme::palette().hover);
            }

            let icon_color = if is_active {
                crate::theme::palette().accent_text
            } else {
                crate::theme::palette().text
            };
            let action_icon = match mode {
                SaveMode::SaveAs => ToolbarAction::Save,
                SaveMode::QuickSave => ToolbarAction::QuickSave,
            };
            let icon_cx = lr.x as f32 + 19.0 * scale;
            let icon_cy = lr.y as f32 + lr.height as f32 * 0.5;
            draw_toolbar_icon(
                surface,
                action_icon,
                icon_cx,
                icon_cy,
                theme.icon_scale * 0.94,
                icon_color,
            );

            let label_x = lr.x + (36.0 * scale).round() as i32;
            let shortcut_w = if shortcut.is_empty() {
                0
            } else {
                (54.0 * scale).round() as i32
            };
            let label_w = (lr.width as i32
                - (36.0 * scale).round() as i32
                - shortcut_w
                - (8.0 * scale).round() as i32)
                .max(48);
            texts.push(TextRun {
                x: label_x,
                y: lr.y,
                width: label_w,
                height: lr.height as i32,
                text: label.into(),
                style: TextStyle::UiRegular,
                align: TextAlign::Left,
                color: icon_color,
            });
            if !shortcut.is_empty() {
                texts.push(TextRun {
                    x: lr.right() - shortcut_w - (8.0 * scale).round() as i32,
                    y: lr.y,
                    width: shortcut_w,
                    height: lr.height as i32,
                    text: shortcut.into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: crate::theme::palette().text_hint,
                });
            }
        }
        return;
    }

    // 点击工具栏二维码图标后弹出紧凑白底卡片菜单（内容预览 + 复制链接/内容 + 打开链接）。
    if let Some(qr_menu) = session.qr_menu_layout() {
        if let Some(qr) = session.current_qr() {
            let to_local =
                |r: PhysicalRect| PhysicalRect::new(r.x - mb.x, r.y - mb.y, r.width, r.height);
            let menu_local = to_local(qr_menu.rect);
            let menu_radius = 11.0 * scale;
            surface.draw_soft_shadow(menu_local, menu_radius, (3.5 * scale).round() as i32);
            surface.fill_rounded_rect(menu_local, menu_radius, crate::theme::palette().toolbar_bg);
            surface.stroke_rounded_rect(
                menu_local,
                menu_radius,
                theme.border_width,
                crate::theme::palette().border,
            );

            if let (Some(hr), Some(pr), Some(cr), Some(nr)) = (
                qr_menu.header_rect,
                qr_menu.prev_rect,
                qr_menu.count_rect,
                qr_menu.next_rect,
            ) {
                let hl = to_local(hr);
                let pl = to_local(pr);
                let cl = to_local(cr);
                let nl = to_local(nr);
                texts.push(TextRun {
                    x: hl.x + (2.0 * scale).round() as i32,
                    y: hl.y,
                    width: (pl.x - hl.x - 4).max(32),
                    height: hl.height as i32,
                    text: "识别到二维码".into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Left,
                    color: crate::theme::palette().text_hint,
                });
                let pager_r = 5.0 * scale;
                if session.hovered_action == Some(ToolbarAction::QrPrev) {
                    surface.fill_rounded_rect(pl, pager_r, crate::theme::palette().hover);
                }
                if session.hovered_action == Some(ToolbarAction::QrNext) {
                    surface.fill_rounded_rect(nl, pager_r, crate::theme::palette().hover);
                }
                texts.push(TextRun {
                    x: pl.x,
                    y: pl.y,
                    width: pl.width as i32,
                    height: pl.height as i32,
                    text: "‹".into(),
                    style: TextStyle::UiSemibold,
                    align: TextAlign::Center,
                    color: crate::theme::palette().text,
                });
                texts.push(TextRun {
                    x: cl.x,
                    y: cl.y,
                    width: cl.width as i32,
                    height: cl.height as i32,
                    text: format!("{}/{}", session.qr_index + 1, session.qr_results.len()),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: Rgba::new(0x64, 0x74, 0x8B, 0xFF),
                });
                texts.push(TextRun {
                    x: nl.x,
                    y: nl.y,
                    width: nl.width as i32,
                    height: nl.height as i32,
                    text: "›".into(),
                    style: TextStyle::UiSemibold,
                    align: TextAlign::Center,
                    color: crate::theme::palette().text,
                });
            }

            let box_l = to_local(qr_menu.preview_box);
            let txt_l = to_local(qr_menu.preview_text);
            surface.fill_rounded_rect(box_l, 7.0 * scale, Rgba::new(0xF8, 0xFA, 0xFC, 0xFF));
            surface.stroke_rounded_rect(box_l, 7.0 * scale, 1.0, Rgba::new(0xE2, 0xE8, 0xF0, 0xFF));
            let preview = truncate_single_line(
                &qr.text,
                (txt_l.width as f32 - 2.0).max(24.0),
                TextStyle::UiCaption,
                scale,
            );
            texts.push(TextRun {
                x: txt_l.x,
                y: txt_l.y,
                width: txt_l.width as i32,
                height: txt_l.height as i32,
                text: preview,
                style: TextStyle::UiCaption,
                align: TextAlign::Left,
                color: Rgba::new(0x33, 0x41, 0x55, 0xFF),
            });

            let row_r = 7.0 * scale;
            let icon_off_x = 17.0 * scale;
            let label_off_x = (33.0 * scale).round() as i32;

            // 操作行 1：复制链接 / 复制内容
            let copy_l = to_local(qr_menu.copy_rect);
            let copy_hov = session.hovered_action == Some(ToolbarAction::QrCopy);
            if session.qr_copied {
                surface.fill_rounded_rect(copy_l, row_r, SUCCESS_SOFT);
            } else if copy_hov {
                surface.fill_rounded_rect(copy_l, row_r, crate::theme::palette().hover);
            }
            let copy_icx = copy_l.x as f32 + icon_off_x;
            let copy_icy = copy_l.y as f32 + copy_l.height as f32 * 0.5;
            if session.qr_copied {
                draw_checkmark_icon(surface, copy_icx, copy_icy, 14.0 * scale, SUCCESS_GREEN);
            } else {
                draw_toolbar_icon(
                    surface,
                    ToolbarAction::Copy,
                    copy_icx,
                    copy_icy,
                    theme.icon_scale * 0.9,
                    crate::theme::palette().text,
                );
            }
            let (copy_text, copy_fg, copy_style) = if session.qr_copied {
                ("已复制", SUCCESS_GREEN, TextStyle::UiSemibold)
            } else if qr.is_url {
                (
                    "复制链接",
                    crate::theme::palette().text,
                    TextStyle::UiRegular,
                )
            } else {
                (
                    "复制内容",
                    crate::theme::palette().text,
                    TextStyle::UiRegular,
                )
            };
            texts.push(TextRun {
                x: copy_l.x + label_off_x,
                y: copy_l.y,
                width: (copy_l.width as i32 - label_off_x - (8.0 * scale).round() as i32).max(40),
                height: copy_l.height as i32,
                text: copy_text.into(),
                style: copy_style,
                align: TextAlign::Left,
                color: copy_fg,
            });

            // 操作行 2：打开链接（仅安全 http/https 链接显示）
            if let Some(open_r) = qr_menu.open_rect {
                let open_l = to_local(open_r);
                let open_hov = session.hovered_action == Some(ToolbarAction::QrOpenUrl);
                if open_hov {
                    surface.fill_rounded_rect(open_l, row_r, crate::theme::palette().active);
                }
                draw_external_link_icon(
                    surface,
                    open_l.x as f32 + icon_off_x,
                    open_l.y as f32 + open_l.height as f32 * 0.5,
                    16.0 * scale,
                    crate::theme::palette().accent_text,
                );
                texts.push(TextRun {
                    x: open_l.x + label_off_x,
                    y: open_l.y,
                    width: (open_l.width as i32 - label_off_x - (8.0 * scale).round() as i32)
                        .max(40),
                    height: open_l.height as i32,
                    text: "打开链接".into(),
                    style: TextStyle::UiRegular,
                    align: TextAlign::Left,
                    color: crate::theme::palette().accent_text,
                });
            }
        }
    }

    if let Some(((label, keys), item_local)) = hovered_toolbar_tooltip(session, &layout, mb) {
        let (tip_w, tip_h, _, _) = measure_tooltip(label, keys, scale);
        let tip_rect = compute_toolbar_tooltip_rect(
            session,
            &layout,
            bar_local,
            item_local,
            mb,
            scale,
            (tip_w, tip_h),
        );
        draw_tooltip_card(surface, tip_rect, label, keys, scale, true, texts);
    }
}

fn truncate_single_line(text: &str, max_width: f32, style: TextStyle, scale: f32) -> String {
    let single = text.replace(['\r', '\n', '\t'], " ");
    if measure_text_width(&single, style, scale) <= max_width {
        return single;
    }
    let ellipsis = "…";
    let ell_w = measure_text_width(ellipsis, style, scale);
    let budget = (max_width - ell_w).max(0.0);
    let mut out = String::new();
    for ch in single.chars() {
        out.push(ch);
        if measure_text_width(&out, style, scale) > budget {
            out.pop();
            break;
        }
    }
    out.push('…');
    out
}
