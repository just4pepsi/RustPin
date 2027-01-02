//! 截图主图标工具栏、下拉菜单与二维码菜单布局及命中分发。

use rustpin_core::{PhysicalPoint, PhysicalRect};

use crate::canvas::ToolKind;
use crate::text::{measure_text_width, TextStyle};
use crate::theme::ToolbarTheme;

use super::super::{
    CaptureOutcome, CaptureSession, DragMode, QrMenuLayout, SaveMenuLayout, SaveMode, StylePopover,
    ToolbarAction, ToolbarButton, ToolbarLayout, ToolbarMenu, ToolbarMenuLayout,
};

impl CaptureSession {
    /// 选区完成后在选区下方生成主白色图标工具栏，触底时自动上翻；箭头/文本槽位附带下拉切换。
    pub fn toolbar_layout(&self) -> Option<ToolbarLayout> {
        if self.quick_copy_mode || self.record_select_mode || self.record_annot_mode {
            return None;
        }
        if !matches!(
            self.drag,
            DragMode::Idle
                | DragMode::Drawing { .. }
                | DragMode::MovingShape { .. }
                | DragMode::ResizingShape { .. }
                | DragMode::MovingMosaicRect { .. }
                | DragMode::ResizingMosaicRect { .. }
                | DragMode::MovingArrow { .. }
                | DragMode::MovingArrowEndpoint { .. }
                | DragMode::BendingArrow
                | DragMode::MovingPolylineVertex { .. }
                | DragMode::BendingPolylineSegment { .. }
                | DragMode::MovingPolyline { .. }
                | DragMode::CreatingTextBox { .. }
                | DragMode::MovingText { .. }
                | DragMode::ResizingText { .. }
                | DragMode::MovingStep { .. }
                | DragMode::MovingWatermark { .. }
                | DragMode::AdjustingCornerRadius
                | DragMode::AdjustingSelectionCornerRadius
                | DragMode::Sliding(_)
                | DragMode::ScrollingFontList { .. }
                | DragMode::MovingColorPicker { .. }
                | DragMode::ColorPickerSv
                | DragMode::ColorPickerHue
                | DragMode::ColorPickerAlpha
        ) {
            return None;
        }
        let sel = self.selection?;
        let anchor = PhysicalPoint::new(sel.right() - 1, sel.bottom() - 1);
        let monitor = self.monitor_for(anchor)?;
        let mb = monitor.bounds;
        let m = ToolbarTheme::for_scale(monitor.scale_factor());
        let div_w = m.divider_w;
        let chevron_w = m.chevron_w;
        let editing_pin = self.pin_image_bounds.is_some();
        let demo_mode = self.demo_canvas_mode;
        let has_qr = !demo_mode && !self.qr_results.is_empty();

        // 计算本次可见按钮列表（演示画板与主截图工具栏均支持用户自定义顺序与显隐）。
        let visible_actions: Vec<ToolbarAction> = if demo_mode {
            let mut list = crate::config::current_demo_toolbar_visible_actions();
            if list.is_empty() {
                list.push(ToolbarAction::Copy);
            }
            list
        } else {
            let mut list = crate::config::current_toolbar_visible_actions();
            if editing_pin {
                list.retain(|a| {
                    !matches!(
                        a,
                        ToolbarAction::LongScreenshot | ToolbarAction::RecordScreen
                    )
                });
            }
            if list.is_empty() {
                list.push(ToolbarAction::Copy);
            }
            list
        };

        // 计算分隔线位置索引（相邻可见按钮逻辑分组变化时自动插入分隔线）
        let mut divider_before: Vec<usize> = Vec::new();
        for i in 1..visible_actions.len() {
            let prev_g = crate::config::toolbar_action_group(visible_actions[i - 1]);
            let cur_g = crate::config::toolbar_action_group(visible_actions[i]);
            if prev_g != cur_g {
                divider_before.push(i);
            }
        }

        let chevron_count = visible_actions
            .iter()
            .filter(|a| {
                matches!(
                    a,
                    ToolbarAction::Tool(
                        ToolKind::Shape | ToolKind::Pen | ToolKind::Arrow | ToolKind::Text
                    ) | ToolbarAction::Save
                )
            })
            .count() as i32;
        let count = visible_actions.len() as i32 + i32::from(has_qr);
        let div_count = divider_before.len() as i32;
        let bar_w = m.pad_x * 2
            + m.grip_w
            + m.btn_size * count
            + chevron_w * chevron_count
            + m.gap * (count - 1).max(0)
            + div_w * div_count;
        let bar_h = m.bar_h;
        let margin = m.margin;

        let (bar_x, bar_y) = if demo_mode {
            // 演示画板操作栏居中置顶，类似腾讯文档演示画板布局。
            let cx = (mb.x + (mb.width as i32 - bar_w) / 2)
                .clamp(mb.x + 8, (mb.right() - bar_w - 8).max(mb.x + 8));
            let cy = mb.y + margin + (6.0 * monitor.scale_factor().clamp(1.0, 3.0)).round() as i32;
            (cx, cy)
        } else {
            let bx = (sel.right() - bar_w).clamp(mb.x + 8, (mb.right() - bar_w - 8).max(mb.x + 8));
            let by = if sel.bottom() + margin + bar_h + 8 <= mb.bottom() {
                sel.bottom() + margin
            } else if sel.y - margin - bar_h >= mb.y + 8 {
                sel.y - margin - bar_h
            } else {
                (sel.bottom() - margin - bar_h).max(mb.y + 8)
            };
            (bx, by)
        };

        let bar_rect = PhysicalRect::new(bar_x, bar_y, bar_w as u32, bar_h as u32);
        let mut buttons = Vec::with_capacity(visible_actions.len());
        let mut qr_button = None;
        let mut dividers = Vec::with_capacity(divider_before.len());
        let mut shape_chevron_rect = None;
        let mut pen_chevron_rect = None;
        let mut arrow_chevron_rect = None;
        let mut text_chevron_rect = None;
        let mut save_chevron_rect = None;

        let mut cx = bar_x + m.pad_x + m.grip_w;
        let by = bar_y + m.pad_y;
        for (i, &raw_action) in visible_actions.iter().enumerate() {
            if divider_before.contains(&i) {
                dividers.push(cx + div_w / 2);
                cx += div_w;
            }
            let action = match raw_action {
                ToolbarAction::Tool(ToolKind::Shape) => ToolbarAction::Tool(self.shape_group_tool),
                ToolbarAction::Tool(ToolKind::Pen) => ToolbarAction::Tool(self.pen_group_tool),
                ToolbarAction::Tool(ToolKind::Arrow) => ToolbarAction::Tool(self.arrow_group_tool),
                ToolbarAction::Tool(ToolKind::Text) => ToolbarAction::Tool(self.text_group_tool),
                ToolbarAction::Save if self.save_mode == SaveMode::QuickSave => {
                    ToolbarAction::QuickSave
                }
                other => other,
            };
            buttons.push(ToolbarButton {
                action,
                rect: PhysicalRect::new(cx, by, m.btn_size as u32, m.btn_size as u32),
            });
            cx += m.btn_size;
            if raw_action == ToolbarAction::Tool(ToolKind::Shape) {
                shape_chevron_rect = Some(PhysicalRect::new(
                    cx,
                    by,
                    chevron_w as u32,
                    m.btn_size as u32,
                ));
                cx += chevron_w;
            } else if raw_action == ToolbarAction::Tool(ToolKind::Pen) {
                pen_chevron_rect = Some(PhysicalRect::new(
                    cx,
                    by,
                    chevron_w as u32,
                    m.btn_size as u32,
                ));
                cx += chevron_w;
            } else if raw_action == ToolbarAction::Tool(ToolKind::Arrow) {
                arrow_chevron_rect = Some(PhysicalRect::new(
                    cx,
                    by,
                    chevron_w as u32,
                    m.btn_size as u32,
                ));
                cx += chevron_w;
            } else if raw_action == ToolbarAction::Tool(ToolKind::Text) {
                text_chevron_rect = Some(PhysicalRect::new(
                    cx,
                    by,
                    chevron_w as u32,
                    m.btn_size as u32,
                ));
                cx += chevron_w;
            } else if raw_action == ToolbarAction::Save {
                save_chevron_rect = Some(PhysicalRect::new(
                    cx,
                    by,
                    chevron_w as u32,
                    m.btn_size as u32,
                ));
                cx += chevron_w;
            }
            cx += m.gap;
            if raw_action == ToolbarAction::Translate && has_qr {
                qr_button = Some(PhysicalRect::new(
                    cx,
                    by,
                    m.btn_size as u32,
                    m.btn_size as u32,
                ));
                cx += m.btn_size + m.gap;
            }
        }
        // 若用户隐藏了翻译按钮，仍将二维码按钮追加到工具栏末尾，确保二维码识别入口不丢失。
        if has_qr && qr_button.is_none() {
            qr_button = Some(PhysicalRect::new(
                cx,
                by,
                m.btn_size as u32,
                m.btn_size as u32,
            ));
        }

        Some(ToolbarLayout {
            bar_rect,
            buttons,
            qr_button,
            shape_chevron_rect,
            pen_chevron_rect,
            arrow_chevron_rect,
            text_chevron_rect,
            save_chevron_rect,
            dividers,
        })
    }

    /// 几何图形/聚光灯、画笔/荧光笔、箭头/折线 或 文本/水印 组合按钮的悬浮下拉切换菜单。
    pub fn toolbar_menu_layout(&self) -> Option<ToolbarMenuLayout> {
        if !matches!(
            self.toolbar_menu,
            ToolbarMenu::ShapeGroup
                | ToolbarMenu::PenGroup
                | ToolbarMenu::ArrowGroup
                | ToolbarMenu::TextGroup
        ) {
            return None;
        }
        let bar = self.toolbar_layout()?;
        let monitor = self.monitor_for(PhysicalPoint::new(bar.bar_rect.x, bar.bar_rect.y))?;
        let mb = monitor.bounds;
        let scale = monitor.scale_factor().clamp(1.0, 3.0);

        let pad = (6.0 * scale).round() as i32;
        let row_h = (34.0 * scale).round() as i32;
        let row_gap = (2.0 * scale).round() as i32;
        let item_w = (166.0 * scale).round() as i32;
        let menu_w = item_w + pad * 2;
        let menu_h = pad * 2 + row_h * 2 + row_gap;
        let gap_y = (8.0 * scale).round() as i32;

        let anchor_btn = match self.toolbar_menu {
            ToolbarMenu::ShapeGroup => {
                bar.buttons
                    .iter()
                    .find(|b| {
                        matches!(
                            b.action,
                            ToolbarAction::Tool(ToolKind::Shape | ToolKind::Spotlight)
                        )
                    })?
                    .rect
            }
            ToolbarMenu::PenGroup => {
                bar.buttons
                    .iter()
                    .find(|b| {
                        matches!(
                            b.action,
                            ToolbarAction::Tool(ToolKind::Pen | ToolKind::Highlighter)
                        )
                    })?
                    .rect
            }
            ToolbarMenu::ArrowGroup => {
                bar.buttons
                    .iter()
                    .find(|b| {
                        matches!(
                            b.action,
                            ToolbarAction::Tool(ToolKind::Arrow | ToolKind::Polyline)
                        )
                    })?
                    .rect
            }
            ToolbarMenu::TextGroup => {
                bar.buttons
                    .iter()
                    .find(|b| {
                        matches!(
                            b.action,
                            ToolbarAction::Tool(ToolKind::Text | ToolKind::Watermark)
                        )
                    })?
                    .rect
            }
            ToolbarMenu::None | ToolbarMenu::SaveGroup | ToolbarMenu::Qr => return None,
        };
        let anchor_x = anchor_btn.x - (6.0 * scale).round() as i32;
        let mx = anchor_x.clamp(mb.x + 8, (mb.right() - menu_w - 8).max(mb.x + 8));
        let my = if bar.bar_rect.y - gap_y - menu_h >= mb.y + 8 {
            bar.bar_rect.y - gap_y - menu_h
        } else {
            (bar.bar_rect.bottom() + gap_y).min((mb.bottom() - menu_h - 8).max(mb.y + 8))
        };

        let r0 = PhysicalRect::new(mx + pad, my + pad, item_w as u32, row_h as u32);
        let r1 = PhysicalRect::new(
            mx + pad,
            my + pad + row_h + row_gap,
            item_w as u32,
            row_h as u32,
        );
        let items = match self.toolbar_menu {
            ToolbarMenu::ShapeGroup => [
                (ToolKind::Shape, "几何图形", "Shift+1", r0),
                (ToolKind::Spotlight, "聚光灯", "Shift+0", r1),
            ],
            ToolbarMenu::PenGroup => [
                (ToolKind::Pen, "画笔", "Shift+5", r0),
                (ToolKind::Highlighter, "荧光笔", "Shift+6", r1),
            ],
            ToolbarMenu::ArrowGroup => [
                (ToolKind::Arrow, "箭头", "Shift+3", r0),
                (ToolKind::Polyline, "折线", "Shift+2", r1),
            ],
            ToolbarMenu::TextGroup => [
                (ToolKind::Text, "文本", "Shift+8", r0),
                (ToolKind::Watermark, "水印", "Shift+-", r1),
            ],
            ToolbarMenu::None | ToolbarMenu::SaveGroup | ToolbarMenu::Qr => return None,
        };
        Some(ToolbarMenuLayout {
            kind: self.toolbar_menu,
            rect: PhysicalRect::new(mx, my, menu_w as u32, menu_h as u32),
            items,
        })
    }

    /// 保存 / 快速保存 组合按钮的悬浮下拉切换菜单（默认在工具栏上方弹出，空间不足时下翻）。
    pub fn save_menu_layout(&self) -> Option<SaveMenuLayout> {
        if self.toolbar_menu != ToolbarMenu::SaveGroup {
            return None;
        }
        let bar = self.toolbar_layout()?;
        let monitor = self.monitor_for(PhysicalPoint::new(bar.bar_rect.x, bar.bar_rect.y))?;
        let mb = monitor.bounds;
        let scale = monitor.scale_factor().clamp(1.0, 3.0);

        let pad = (6.0 * scale).round() as i32;
        let row_h = (34.0 * scale).round() as i32;
        let row_gap = (2.0 * scale).round() as i32;
        let item_w = (166.0 * scale).round() as i32;
        let menu_w = item_w + pad * 2;
        let menu_h = pad * 2 + row_h * 2 + row_gap;
        let gap_y = (8.0 * scale).round() as i32;

        let anchor_btn = bar
            .buttons
            .iter()
            .find(|b| matches!(b.action, ToolbarAction::Save | ToolbarAction::QuickSave))?
            .rect;
        let anchor_x = anchor_btn.x - (6.0 * scale).round() as i32;
        let mx = anchor_x.clamp(mb.x + 8, (mb.right() - menu_w - 8).max(mb.x + 8));
        let my = if bar.bar_rect.y - gap_y - menu_h >= mb.y + 8 {
            bar.bar_rect.y - gap_y - menu_h
        } else {
            (bar.bar_rect.bottom() + gap_y).min((mb.bottom() - menu_h - 8).max(mb.y + 8))
        };

        let r0 = PhysicalRect::new(mx + pad, my + pad, item_w as u32, row_h as u32);
        let r1 = PhysicalRect::new(
            mx + pad,
            my + pad + row_h + row_gap,
            item_w as u32,
            row_h as u32,
        );
        Some(SaveMenuLayout {
            rect: PhysicalRect::new(mx, my, menu_w as u32, menu_h as u32),
            items: [
                (SaveMode::SaveAs, "另存为", "Ctrl+S", r0),
                (SaveMode::QuickSave, "快速保存", "", r1),
            ],
        })
    }

    /// 工具栏二维码图标点击后弹出的紧凑悬浮卡片布局（默认在工具栏上方弹出，空间不足时下翻）。
    pub fn qr_menu_layout(&self) -> Option<QrMenuLayout> {
        if self.toolbar_menu != ToolbarMenu::Qr {
            return None;
        }
        let qr = self.current_qr()?;
        let bar = self.toolbar_layout()?;
        let qr_btn = bar.qr_button?;
        let monitor = self.monitor_for(PhysicalPoint::new(bar.bar_rect.x, bar.bar_rect.y))?;
        let mb = monitor.bounds;
        let scale = monitor.scale_factor().clamp(1.0, 3.0);

        let pad = (8.0 * scale).round() as i32;
        let gap = (6.0 * scale).round() as i32;
        let row_h = (32.0 * scale).round() as i32;
        let row_gap = (2.0 * scale).round() as i32;
        let preview_h = (30.0 * scale).round() as i32;
        let preview_pad_x = (8.0 * scale).round() as i32;
        let multi = self.qr_results.len() > 1;
        let hdr_h = if multi {
            (22.0 * scale).round() as i32
        } else {
            0
        };
        let can_open = qr.is_url && rustpin_ocr::is_safe_http_url(&qr.text);

        let sanitized = qr.text.replace(['\r', '\n', '\t'], " ");
        let raw_text_w =
            measure_text_width(&sanitized, TextStyle::UiCaption, scale).ceil() as i32 + 6;
        let min_w = (208.0 * scale).round() as i32;
        let max_w = ((288.0 * scale).round() as i32).min((mb.width as i32 - 16).max(180));
        let menu_w = (raw_text_w + pad * 2 + preview_pad_x * 2).clamp(min_w.min(max_w), max_w);
        let inner_w = (menu_w - pad * 2).max(120);

        let mut menu_h = pad * 2 + preview_h + gap + row_h;
        if multi {
            menu_h += hdr_h + (4.0 * scale).round() as i32;
        }
        if can_open {
            menu_h += row_gap + row_h;
        }

        let gap_y = (8.0 * scale).round() as i32;
        let anchor_cx = qr_btn.x + qr_btn.width as i32 / 2;
        let mx = (anchor_cx - menu_w / 2).clamp(mb.x + 8, (mb.right() - menu_w - 8).max(mb.x + 8));
        let my = if bar.bar_rect.y - gap_y - menu_h >= mb.y + 8 {
            bar.bar_rect.y - gap_y - menu_h
        } else {
            (bar.bar_rect.bottom() + gap_y).min((mb.bottom() - menu_h - 8).max(mb.y + 8))
        };

        let mut y = my + pad;
        let (header_rect, prev_rect, count_rect, next_rect) = if multi {
            let hr = PhysicalRect::new(mx + pad, y, inner_w as u32, hdr_h as u32);
            let pbtn_w = (20.0 * scale).round() as i32;
            let cnt_txt = format!("{}/{}", self.qr_index + 1, self.qr_results.len());
            let cnt_w = (measure_text_width(&cnt_txt, TextStyle::UiCaption, scale).ceil() as i32
                + (6.0 * scale).round() as i32)
                .max((26.0 * scale).round() as i32);
            let nr = PhysicalRect::new(hr.right() - pbtn_w, y, pbtn_w as u32, hdr_h as u32);
            let cr = PhysicalRect::new(nr.x - cnt_w, y, cnt_w as u32, hdr_h as u32);
            let pr = PhysicalRect::new(cr.x - pbtn_w, y, pbtn_w as u32, hdr_h as u32);
            y += hdr_h + (4.0 * scale).round() as i32;
            (Some(hr), Some(pr), Some(cr), Some(nr))
        } else {
            (None, None, None, None)
        };

        let preview_box = PhysicalRect::new(mx + pad, y, inner_w as u32, preview_h as u32);
        let preview_text = PhysicalRect::new(
            preview_box.x + preview_pad_x,
            preview_box.y,
            (inner_w - preview_pad_x * 2).max(32) as u32,
            preview_h as u32,
        );
        y += preview_h + gap;

        let copy_rect = PhysicalRect::new(mx + pad, y, inner_w as u32, row_h as u32);
        y += row_h + row_gap;
        let open_rect =
            can_open.then(|| PhysicalRect::new(mx + pad, y, inner_w as u32, row_h as u32));

        Some(QrMenuLayout {
            rect: PhysicalRect::new(mx, my, menu_w as u32, menu_h as u32),
            header_rect,
            prev_rect,
            count_rect,
            next_rect,
            preview_box,
            preview_text,
            copy_rect,
            open_rect,
        })
    }

    /// 判断光标是否位于任意已展开的工具栏悬浮菜单内部（用于阻断穿透到画布拖拽）。
    pub fn point_in_toolbar_menu(&self, pt: PhysicalPoint) -> bool {
        self.toolbar_menu_layout()
            .is_some_and(|m| m.rect.contains(pt))
            || self.save_menu_layout().is_some_and(|m| m.rect.contains(pt))
            || self.qr_menu_layout().is_some_and(|m| m.rect.contains(pt))
    }

    /// 切换几何图形/聚光灯工具组中的子工具并立即激活（供下拉菜单及 Shift+1 / Shift+0 快捷键调用）。
    pub fn select_shape_group_tool(&mut self, tool: ToolKind) {
        if !matches!(tool, ToolKind::Shape | ToolKind::Spotlight) {
            return;
        }
        self.shape_group_tool = tool;
        self.toolbar_menu = ToolbarMenu::None;
        self.style_popover = StylePopover::None;
        self.canvas.select_tool(tool);
    }

    /// 切换画笔/荧光笔工具组中的子工具并立即激活（供下拉菜单及 Shift+5 / Shift+6 快捷键调用）。
    pub fn select_pen_group_tool(&mut self, tool: ToolKind) {
        if !matches!(tool, ToolKind::Pen | ToolKind::Highlighter) {
            return;
        }
        self.pen_group_tool = tool;
        self.toolbar_menu = ToolbarMenu::None;
        self.style_popover = StylePopover::None;
        self.canvas.select_tool(tool);
    }

    /// 切换箭头/折线工具组中的子工具并立即激活（供下拉菜单及 Shift+2 / Shift+3 快捷键调用）。
    pub fn select_arrow_group_tool(&mut self, tool: ToolKind) {
        if !matches!(tool, ToolKind::Arrow | ToolKind::Polyline) {
            return;
        }
        self.arrow_group_tool = tool;
        self.toolbar_menu = ToolbarMenu::None;
        self.style_popover = StylePopover::None;
        self.canvas.select_tool(tool);
    }

    /// 切换文本/水印工具组中的子工具并立即激活（供下拉菜单及 Shift+8 / Shift+- 快捷键调用）。
    pub fn select_text_group_tool(&mut self, tool: ToolKind) {
        if !matches!(tool, ToolKind::Text | ToolKind::Watermark) {
            return;
        }
        self.text_group_tool = tool;
        self.toolbar_menu = ToolbarMenu::None;
        self.style_popover = StylePopover::None;
        self.canvas.select_tool(tool);
    }

    pub fn hit_toolbar(&self, pt: PhysicalPoint) -> Option<ToolbarAction> {
        if let Some(menu) = self.toolbar_menu_layout() {
            if let Some(&(kind, _, _, _)) = menu.items.iter().find(|(_, _, _, r)| r.contains(pt)) {
                return Some(match menu.kind {
                    ToolbarMenu::ShapeGroup => ToolbarAction::SelectShapeGroupTool(kind),
                    ToolbarMenu::PenGroup => ToolbarAction::SelectPenGroupTool(kind),
                    ToolbarMenu::ArrowGroup => ToolbarAction::SelectArrowGroupTool(kind),
                    ToolbarMenu::TextGroup => ToolbarAction::SelectTextGroupTool(kind),
                    ToolbarMenu::None | ToolbarMenu::SaveGroup | ToolbarMenu::Qr => return None,
                });
            }
        }
        if let Some(menu) = self.save_menu_layout() {
            if let Some(&(mode, _, _, _)) = menu.items.iter().find(|(_, _, _, r)| r.contains(pt)) {
                return Some(ToolbarAction::SelectSaveGroupMode(mode));
            }
        }
        if let Some(qr_menu) = self.qr_menu_layout() {
            if qr_menu.open_rect.is_some_and(|r| r.contains(pt)) {
                return Some(ToolbarAction::QrOpenUrl);
            }
            if qr_menu.copy_rect.contains(pt) {
                return Some(ToolbarAction::QrCopy);
            }
            if qr_menu.prev_rect.is_some_and(|r| r.contains(pt)) {
                return Some(ToolbarAction::QrPrev);
            }
            if qr_menu.next_rect.is_some_and(|r| r.contains(pt)) {
                return Some(ToolbarAction::QrNext);
            }
        }
        let layout = self.toolbar_layout()?;
        if layout.shape_chevron_rect.is_some_and(|r| r.contains(pt)) {
            return Some(ToolbarAction::ToggleShapeMenu);
        }
        if layout.pen_chevron_rect.is_some_and(|r| r.contains(pt)) {
            return Some(ToolbarAction::TogglePenMenu);
        }
        if layout.arrow_chevron_rect.is_some_and(|r| r.contains(pt)) {
            return Some(ToolbarAction::ToggleArrowMenu);
        }
        if layout.text_chevron_rect.is_some_and(|r| r.contains(pt)) {
            return Some(ToolbarAction::ToggleTextMenu);
        }
        if layout.save_chevron_rect.is_some_and(|r| r.contains(pt)) {
            return Some(ToolbarAction::ToggleSaveMenu);
        }
        if layout.qr_button.is_some_and(|r| r.contains(pt)) {
            return Some(ToolbarAction::QrCode);
        }
        layout
            .buttons
            .iter()
            .find(|b| b.rect.contains(pt))
            .map(|b| b.action)
    }

    pub fn trigger_toolbar(&mut self, action: ToolbarAction) -> Option<CaptureOutcome> {
        match action {
            ToolbarAction::ToggleShapeMenu => {
                self.toolbar_menu = if self.toolbar_menu == ToolbarMenu::ShapeGroup {
                    ToolbarMenu::None
                } else {
                    ToolbarMenu::ShapeGroup
                };
                self.style_popover = StylePopover::None;
                None
            }
            ToolbarAction::TogglePenMenu => {
                self.toolbar_menu = if self.toolbar_menu == ToolbarMenu::PenGroup {
                    ToolbarMenu::None
                } else {
                    ToolbarMenu::PenGroup
                };
                self.style_popover = StylePopover::None;
                None
            }
            ToolbarAction::ToggleArrowMenu => {
                self.toolbar_menu = if self.toolbar_menu == ToolbarMenu::ArrowGroup {
                    ToolbarMenu::None
                } else {
                    ToolbarMenu::ArrowGroup
                };
                self.style_popover = StylePopover::None;
                None
            }
            ToolbarAction::ToggleTextMenu => {
                self.toolbar_menu = if self.toolbar_menu == ToolbarMenu::TextGroup {
                    ToolbarMenu::None
                } else {
                    ToolbarMenu::TextGroup
                };
                self.style_popover = StylePopover::None;
                None
            }
            ToolbarAction::ToggleSaveMenu => {
                self.toolbar_menu = if self.toolbar_menu == ToolbarMenu::SaveGroup {
                    ToolbarMenu::None
                } else {
                    ToolbarMenu::SaveGroup
                };
                self.style_popover = StylePopover::None;
                None
            }
            ToolbarAction::QrCode => {
                if self.qr_results.is_empty() {
                    self.toolbar_menu = ToolbarMenu::None;
                } else {
                    self.toolbar_menu = if self.toolbar_menu == ToolbarMenu::Qr {
                        ToolbarMenu::None
                    } else {
                        ToolbarMenu::Qr
                    };
                }
                self.style_popover = StylePopover::None;
                None
            }
            ToolbarAction::QrPrev => {
                self.step_qr(-1);
                None
            }
            ToolbarAction::QrNext => {
                self.step_qr(1);
                None
            }
            ToolbarAction::QrCopy | ToolbarAction::QrOpenUrl => None,
            ToolbarAction::SelectShapeGroupTool(kind) => {
                self.select_shape_group_tool(kind);
                None
            }
            ToolbarAction::SelectPenGroupTool(kind) => {
                self.select_pen_group_tool(kind);
                None
            }
            ToolbarAction::SelectArrowGroupTool(kind) => {
                self.select_arrow_group_tool(kind);
                None
            }
            ToolbarAction::SelectTextGroupTool(kind) => {
                self.select_text_group_tool(kind);
                None
            }
            ToolbarAction::SelectSaveGroupMode(mode) => {
                // 选中保存方式后同步记住为下次默认，并直接执行该保存动作，避免多点一次。
                self.save_mode = mode;
                self.toolbar_menu = ToolbarMenu::None;
                match mode {
                    SaveMode::SaveAs => self.confirm_save(),
                    SaveMode::QuickSave => self.confirm_quick_save(),
                }
            }
            ToolbarAction::Tool(kind) => {
                self.toolbar_menu = ToolbarMenu::None;
                self.ocr_overlay.reset();
                self.canvas.toggle_tool(kind);
                self.style_popover = StylePopover::None;
                None
            }
            ToolbarAction::Undo => {
                self.toolbar_menu = ToolbarMenu::None;
                self.canvas.undo();
                None
            }
            ToolbarAction::ToggleWhiteboard => {
                self.toolbar_menu = ToolbarMenu::None;
                self.toggle_whiteboard();
                None
            }
            ToolbarAction::ClearCanvas => {
                self.toolbar_menu = ToolbarMenu::None;
                self.canvas.clear_annotations();
                None
            }
            ToolbarAction::LongScreenshot => {
                self.toolbar_menu = ToolbarMenu::None;
                self.selection.map(CaptureOutcome::LongScreenshot)
            }
            ToolbarAction::RecordScreen => {
                self.toolbar_menu = ToolbarMenu::None;
                self.selection.map(CaptureOutcome::RecordScreen)
            }
            ToolbarAction::Ocr | ToolbarAction::Translate => {
                self.toolbar_menu = ToolbarMenu::None;
                self.confirm_translate()
            }
            ToolbarAction::Pin => {
                self.toolbar_menu = ToolbarMenu::None;
                self.confirm_pin()
            }
            ToolbarAction::Save => {
                self.toolbar_menu = ToolbarMenu::None;
                self.confirm_save()
            }
            ToolbarAction::QuickSave => {
                self.toolbar_menu = ToolbarMenu::None;
                self.confirm_quick_save()
            }
            ToolbarAction::Copy => {
                self.toolbar_menu = ToolbarMenu::None;
                self.confirm_copy()
            }
            ToolbarAction::Cancel => Some(CaptureOutcome::Cancelled),
        }
    }
}
