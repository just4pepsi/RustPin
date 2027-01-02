//! 截图会话调色板、尺寸编辑器、放大镜与右键/双击/键盘微调确认动作。

use rustpin_core::{MonitorInfo, PhysicalPoint, PhysicalRect, Rgba};

use super::*;
use crate::color_picker::{ColorPickerState, PickerFocus, PickerHit};
use crate::size_editor::{SizeEditorHit, SizeEditorState};

impl CaptureSession {
    /// 打开调色板弹窗（点击已选中色块或左侧彩虹当前色块时触发）。
    pub fn open_color_picker(&mut self, target_swatch: Option<usize>, anchor_rect: PhysicalRect) {
        let mon = self
            .monitor_for(PhysicalPoint::new(anchor_rect.x, anchor_rect.y))
            .cloned();
        let (mb, scale) = mon
            .map(|m| (m.bounds, m.scale_factor().clamp(1.0, 3.0)))
            .unwrap_or_else(|| (self.desktop_bounds(), 1.0));
        let initial = self.canvas.active_display_color();
        self.toolbar_menu = ToolbarMenu::None;
        self.style_popover = StylePopover::None;
        self.hovered_action = None;
        self.hovered_style = None;
        self.color_picker = Some(ColorPickerState::open(
            initial,
            target_swatch,
            anchor_rect,
            mb,
            scale,
        ));
    }

    /// 打开选区左上角尺寸/坐标精确编辑弹层。
    pub fn open_size_editor(&mut self, anchor_rect: PhysicalRect) {
        if self.pin_image_bounds.is_some() {
            return;
        }
        let Some(sel) = self.selection else {
            return;
        };
        let mon = self
            .monitor_for(PhysicalPoint::new(anchor_rect.x, anchor_rect.y))
            .cloned();
        let (mb, scale) = mon
            .map(|m| (m.bounds, m.scale_factor().clamp(1.0, 3.0)))
            .unwrap_or_else(|| (self.desktop_bounds(), 1.0));
        self.toolbar_menu = ToolbarMenu::None;
        self.style_popover = StylePopover::None;
        self.color_picker = None;
        self.hovered_action = None;
        self.hovered_style = None;
        self.size_editor = Some(SizeEditorState::open(sel, anchor_rect, mb, scale));
    }

    /// 将当前内联尺寸编辑条中的有效数值实时同步预览到选区矩形（不关闭编辑条）。
    pub fn sync_size_editor_preview(&mut self) -> bool {
        let Some(editor) = &self.size_editor else {
            return false;
        };
        let next = editor.resolve_rect(editor.original_selection, self.desktop_bounds());
        let changed = self.selection != Some(next);
        if changed {
            self.selection = Some(next);
        }
        changed
    }

    /// 确认尺寸/坐标编辑并关闭内联编辑条，返回选区相较打开前是否发生有效变更。
    pub fn confirm_size_editor(&mut self) -> bool {
        let Some(editor) = self.size_editor.take() else {
            return false;
        };
        let next = editor.resolve_rect(editor.original_selection, self.desktop_bounds());
        let changed = next != editor.original_selection;
        if changed {
            self.clear_qr();
        }
        self.selection = Some(next);
        self.hovered_top_badge = self.hit_top_badge(self.cursor).map(|(b, _)| b);
        self.hovered_size_badge = self.hovered_top_badge == Some(TopBadgeButton::Size);
        changed
    }

    /// 取消尺寸/坐标编辑：回滚至打开编辑条前的原始选区并关闭编辑条。
    pub fn cancel_size_editor(&mut self) {
        if let Some(editor) = self.size_editor.take() {
            self.selection = Some(editor.original_selection);
        }
        self.hovered_top_badge = self.hit_top_badge(self.cursor).map(|(b, _)| b);
        self.hovered_size_badge = self.hovered_top_badge == Some(TopBadgeButton::Size);
    }

    /// 处理尺寸内联编辑条打开时的左键按下事件。
    pub fn size_editor_left_down(&mut self, pt: PhysicalPoint) -> SizeEditorClickResult {
        self.cursor = pt;
        let hit = self.size_editor.as_ref().and_then(|e| e.hit_test(pt));
        match hit {
            Some(SizeEditorHit::Field(field)) => {
                let switching = self.size_editor.as_ref().is_some_and(|e| e.focus != field);
                if switching {
                    self.sync_size_editor_preview();
                }
                let dragging = self
                    .size_editor
                    .as_mut()
                    .is_some_and(|ed| ed.on_field_mouse_down(field, pt.x));
                if dragging {
                    SizeEditorClickResult::DragText
                } else {
                    SizeEditorClickResult::Handled
                }
            }
            Some(SizeEditorHit::ConfirmBtn) | None => SizeEditorClickResult::Confirmed {
                changed: self.confirm_size_editor(),
            },
            Some(SizeEditorHit::PanelBody) => SizeEditorClickResult::Handled,
        }
    }

    /// 处理尺寸内联编辑条打开时的左键双击事件：命中输入框则直接全选其文本。
    pub fn size_editor_double_click(&mut self, pt: PhysicalPoint) -> SizeEditorClickResult {
        self.cursor = pt;
        let hit = self.size_editor.as_ref().and_then(|e| e.hit_test(pt));
        match hit {
            Some(SizeEditorHit::Field(field)) => {
                if let Some(ed) = self.size_editor.as_mut() {
                    ed.on_field_double_click(field);
                }
                SizeEditorClickResult::Handled
            }
            Some(SizeEditorHit::ConfirmBtn) | None => SizeEditorClickResult::Confirmed {
                changed: self.confirm_size_editor(),
            },
            Some(SizeEditorHit::PanelBody) => SizeEditorClickResult::Handled,
        }
    }

    /// 结束尺寸编辑框内的鼠标拖拽选字。
    pub fn size_editor_left_up(&mut self) {
        if let Some(ed) = self.size_editor.as_mut() {
            ed.stop_dragging_text();
        }
    }

    /// 将调色板当前实时选色同步预览到画布及刚绘制的活动标注上。
    pub fn sync_color_picker_preview(&mut self) {
        if let Some(picker) = &self.color_picker {
            self.canvas.set_color(picker.current_rgba());
        }
    }

    /// 确认调色板选色：写入目标快捷色块（如有）并关闭弹窗。
    pub fn confirm_color_picker(&mut self) {
        let Some(mut picker) = self.color_picker.take() else {
            return;
        };
        picker.commit_text_inputs();
        let final_color = picker.current_rgba();
        if let Some(idx) = picker.target_swatch {
            if let Some(slot) = self.canvas.palette.get_mut(idx) {
                *slot = final_color;
            }
        }
        self.canvas.set_color(final_color);
        self.drag = DragMode::Idle;
    }

    /// 取消调色板选色：回滚至打开前的原始颜色并关闭弹窗。
    pub fn cancel_color_picker(&mut self) {
        if let Some(picker) = self.color_picker.take() {
            self.canvas.set_color(picker.original_color);
        }
        self.drag = DragMode::Idle;
    }

    /// 处理调色板打开期间的鼠标左键按下事件，返回是否需要 Win32 鼠标捕获（拖拽滑块/标题栏）。
    pub fn color_picker_left_down(&mut self, pt: PhysicalPoint) -> bool {
        self.cursor = pt;
        if self.is_color_picker_eyedropper() {
            if let Some(sampled) = self.snapshot.pixel_at_global(pt) {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.set_sampled_rgb(sampled);
                }
                self.sync_color_picker_preview();
            } else if let Some(picker) = self.color_picker.as_mut() {
                picker.eyedropper_active = false;
            }
            return false;
        }

        let hit = self.color_picker.as_ref().and_then(|p| p.hit_test(pt));
        match hit {
            Some(PickerHit::TitleBar) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.blur_inputs();
                    picker.format_menu_open = false;
                    self.drag = DragMode::MovingColorPicker {
                        origin: picker.origin,
                        grab: pt,
                    };
                    return true;
                }
                false
            }
            Some(PickerHit::CloseBtn | PickerHit::CancelBtn) => {
                self.cancel_color_picker();
                false
            }
            Some(PickerHit::ConfirmBtn) => {
                self.confirm_color_picker();
                false
            }
            Some(PickerHit::SvBox) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.format_menu_open = false;
                    picker.update_sv_from_point(pt);
                }
                self.sync_color_picker_preview();
                self.drag = DragMode::ColorPickerSv;
                true
            }
            Some(PickerHit::HueTrack) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.format_menu_open = false;
                    picker.update_hue_from_x(pt.x);
                }
                self.sync_color_picker_preview();
                self.drag = DragMode::ColorPickerHue;
                true
            }
            Some(PickerHit::AlphaTrack) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.format_menu_open = false;
                    picker.update_alpha_from_x(pt.x);
                }
                self.sync_color_picker_preview();
                self.drag = DragMode::ColorPickerAlpha;
                true
            }
            Some(PickerHit::EyedropperBtn) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.blur_inputs();
                    picker.format_menu_open = false;
                    picker.eyedropper_active = true;
                    picker.hovered = None;
                }
                false
            }
            Some(PickerHit::FormatBtn) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.blur_inputs();
                    picker.format_menu_open = !picker.format_menu_open;
                }
                false
            }
            Some(PickerHit::FormatMenuItem(fmt)) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.set_format(fmt);
                }
                false
            }
            Some(PickerHit::ColorInput) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.focus_input(PickerFocus::ColorInput);
                }
                false
            }
            Some(PickerHit::AlphaInput) => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.focus_input(PickerFocus::AlphaInput);
                }
                false
            }
            Some(PickerHit::PanelBody) | None => {
                if let Some(picker) = self.color_picker.as_mut() {
                    picker.blur_inputs();
                    picker.format_menu_open = false;
                }
                false
            }
        }
    }

    pub fn color_picker_wheel(&mut self, delta: i32) -> bool {
        let Some(picker) = self.color_picker.as_mut() else {
            return false;
        };
        if picker.eyedropper_active {
            return false;
        }
        match picker.hovered {
            Some(PickerHit::AlphaTrack | PickerHit::AlphaInput) => {
                let next = (picker.alpha_percent() as i32 + delta * 5).clamp(0, 100) as u32;
                picker.set_alpha_percent(next);
                self.sync_color_picker_preview();
                true
            }
            Some(PickerHit::HueTrack) => {
                picker.hue = (picker.hue + delta as f32 * 5.0).rem_euclid(360.0);
                picker.sync_text_from_hsva();
                self.sync_color_picker_preview();
                true
            }
            _ => false,
        }
    }

    pub fn show_magnifier(&self) -> bool {
        if self.is_color_picker_eyedropper() {
            return true;
        }
        if self.color_picker.is_some()
            || self.size_editor.is_some()
            || self.pin_image_bounds.is_some()
            || self.demo_canvas_mode
            || self.record_annot_mode
        {
            return false;
        }
        !matches!(
            self.drag,
            DragMode::Moving { .. }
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
                | DragMode::Sliding(_)
                | DragMode::ScrollingFontList { .. }
                | DragMode::MovingColorPicker { .. }
                | DragMode::ColorPickerSv
                | DragMode::ColorPickerHue
                | DragMode::ColorPickerAlpha
        ) && self.hovered_action.is_none()
            && self.hovered_top_badge.is_none()
            && !self.corner_radius_popover_open
            && self.toolbar_menu == ToolbarMenu::None
            && self.canvas.active_tool.is_none()
    }

    pub(super) fn monitor_for(&self, pt: PhysicalPoint) -> Option<&MonitorInfo> {
        self.monitors
            .iter()
            .find(|m| m.bounds.contains(pt))
            .or_else(|| self.monitors.first())
    }

    pub fn current_color(&self) -> Option<Rgba> {
        self.snapshot.pixel_at_global(self.cursor)
    }

    pub fn formatted_color(&self) -> Option<String> {
        let c = self.current_color()?;
        Some(match self.color_format {
            ColorFormat::Hex => c.to_hex(),
            ColorFormat::Rgb => c.to_rgb_string(),
        })
    }

    pub fn toggle_color_format(&mut self) {
        self.color_format = match self.color_format {
            ColorFormat::Hex => ColorFormat::Rgb,
            ColorFormat::Rgb => ColorFormat::Hex,
        };
    }

    pub fn on_right_click(&mut self) -> Option<CaptureOutcome> {
        if self.ocr_overlay.is_active() {
            self.ocr_overlay.reset();
            return None;
        }
        if let Some(picker) = self.color_picker.as_mut() {
            if picker.eyedropper_active {
                picker.eyedropper_active = false;
                return None;
            }
            if picker.format_menu_open {
                picker.format_menu_open = false;
                return None;
            }
            self.cancel_color_picker();
            return None;
        }
        if self.size_editor.is_some() {
            self.cancel_size_editor();
            return None;
        }
        if self.toolbar_menu != ToolbarMenu::None {
            self.toolbar_menu = ToolbarMenu::None;
            return None;
        }
        if self.style_popover != StylePopover::None {
            self.style_popover = StylePopover::None;
            return None;
        }
        if self.canvas.is_editing_text() {
            self.canvas.commit_text();
            return None;
        }
        if self.canvas.is_drawing_polyline() {
            self.canvas.commit_polyline();
            self.drag = DragMode::Idle;
            return None;
        }
        if self.canvas.active_tool.is_some() {
            self.canvas.active_tool = None;
            self.canvas.draft = None;
            self.drag = DragMode::Idle;
            None
        } else if self.pin_image_bounds.is_some() || self.record_annot_mode {
            Some(CaptureOutcome::Cancelled)
        } else if self.selection.is_some() {
            self.selection = None;
            self.clear_qr();
            self.canvas.clear();
            self.drag = DragMode::Idle;
            self.hovered_action = None;
            self.hovered_snap = self.find_snap_rect(self.cursor);
            None
        } else {
            Some(CaptureOutcome::Cancelled)
        }
    }

    pub fn on_double_click(&mut self, pt: PhysicalPoint) -> Option<CaptureOutcome> {
        if self.canvas.is_drawing_polyline() {
            self.canvas.commit_polyline();
            self.drag = DragMode::Idle;
            return None;
        }
        if self.demo_canvas_mode || self.record_annot_mode {
            return None;
        }
        let sel = self.selection?;
        if !sel.contains(pt) {
            return None;
        }
        if let Some(tool) = self.canvas.active_tool {
            let allow_copy = match tool {
                ToolKind::Shape | ToolKind::Spotlight => {
                    self.hit_active_shape(pt).is_none() && !self.canvas.has_shape_at(pt)
                }
                ToolKind::Arrow => {
                    self.hit_active_arrow(pt).is_none() && !self.canvas.has_arrow_at(pt)
                }
                ToolKind::Mosaic => {
                    self.canvas.mosaic_mode == crate::canvas::StrokeMode::Rect
                        && self.hit_active_mosaic_rect(pt).is_none()
                        && !self.canvas.has_mosaic_rect_at(pt)
                }
                ToolKind::Pen | ToolKind::Highlighter | ToolKind::Watermark => true,
                ToolKind::Eraser => self.canvas.eraser_mode == crate::canvas::StrokeMode::Rect,
                ToolKind::Text => {
                    if self.canvas.has_text_at(pt) {
                        false
                    } else if let Some(edit) = &self.canvas.editing_text {
                        if edit.editing_index.is_none() && edit.text.trim().is_empty() {
                            // 清除双击第一击在空白处新建的空文本框，随后正常复制截图。
                            self.canvas.editing_text = None;
                            true
                        } else {
                            false
                        }
                    } else {
                        true
                    }
                }
                // 序号连点用于快速打标，折线双击用于收尾，避免误触发复制退出。
                ToolKind::Step | ToolKind::Polyline => false,
            };
            if !allow_copy {
                return None;
            }
        }
        Some(CaptureOutcome::CopyImage(
            self.pin_image_bounds.unwrap_or(sel),
        ))
    }

    pub fn nudge(&mut self, dx: i32, dy: i32) {
        if self.pin_image_bounds.is_some() {
            return;
        }
        if let Some(sel) = self.selection {
            self.clear_qr();
            self.selection = Some(sel.translated(dx, dy).clamp_within(&self.desktop_bounds()));
        }
    }

    pub fn resize_by(&mut self, dw: i32, dh: i32) {
        if self.pin_image_bounds.is_some() {
            return;
        }
        let Some(sel) = self.selection else {
            return;
        };
        let bounds = self.desktop_bounds();
        let max_w = (bounds.right() - sel.x).max(MIN_SELECTION_PX as i32);
        let max_h = (bounds.bottom() - sel.y).max(MIN_SELECTION_PX as i32);
        let new_w = (sel.width as i32 + dw).clamp(MIN_SELECTION_PX as i32, max_w) as u32;
        let new_h = (sel.height as i32 + dh).clamp(MIN_SELECTION_PX as i32, max_h) as u32;
        self.clear_qr();
        self.selection = Some(PhysicalRect::new(sel.x, sel.y, new_w, new_h));
    }

    pub fn select_all(&mut self) {
        if self.pin_image_bounds.is_some() {
            return;
        }
        self.clear_qr();
        self.selection = Some(self.desktop_bounds());
        self.drag = DragMode::Idle;
    }

    fn target_rect_or_desktop(&self) -> PhysicalRect {
        self.pin_image_bounds
            .or(self.selection)
            .or(self.hovered_snap)
            .unwrap_or_else(|| self.desktop_bounds())
    }

    pub fn confirm_copy(&self) -> Option<CaptureOutcome> {
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::CopyImage(rect))
    }

    pub fn confirm_save(&self) -> Option<CaptureOutcome> {
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::SaveImage(rect))
    }

    pub fn confirm_quick_save(&self) -> Option<CaptureOutcome> {
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::QuickSaveImage(rect))
    }

    pub fn confirm_pin(&self) -> Option<CaptureOutcome> {
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::PinImage(rect))
    }

    pub fn confirm_translate(&self) -> Option<CaptureOutcome> {
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::TranslateImage(rect))
    }

    pub fn confirm_long_screenshot(&self) -> Option<CaptureOutcome> {
        if self.pin_image_bounds.is_some() {
            return None;
        }
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::LongScreenshot(rect))
    }

    pub fn confirm_record_screen(&self) -> Option<CaptureOutcome> {
        if self.pin_image_bounds.is_some() {
            return None;
        }
        let rect = self.target_rect_or_desktop();
        (!rect.is_empty()).then_some(CaptureOutcome::RecordScreen(rect))
    }

    pub fn confirm_copy_color(&self) -> Option<CaptureOutcome> {
        self.formatted_color().map(CaptureOutcome::CopyColor)
    }
}
