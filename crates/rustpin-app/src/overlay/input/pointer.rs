//! 截图蒙层指针按下/移动/抬起、双击、右键与滚轮交互。

use rustpin_core::PhysicalPoint;

use crate::session::{
    DragMode, OcrChipAction, SizeEditorClickResult, StylePopover, ToolbarMenu, TopBadgeButton,
};

use super::super::{OverlayEffects, OverlayShared};

impl OverlayShared {
    pub fn pointer_down(
        &mut self,
        monitor_index: usize,
        pt: PhysicalPoint,
        button: i32,
        shift_down: bool,
    ) -> OverlayEffects {
        if button != 0 {
            return self.take_effects();
        }
        let Some(core) = &mut self.core else {
            return self.take_effects();
        };
        core.session.shift_down = shift_down;
        if core.session.color_picker.is_some() {
            let _ = core.session.color_picker_left_down(pt);
            self.mark_dirty();
            return self.take_effects();
        }
        if core.session.dragging_corner_slider {
            core.session.dragging_corner_slider = false;
            self.mark_dirty();
            return self.take_effects();
        }
        if core.session.refresh_held {
            core.session.refresh_held = false;
            core.session.refresh_spin_deg = 0;
            self.stop_refresh_request = true;
            self.schedule_qr_scan();
            self.mark_dirty();
            return self.take_effects();
        }
        if core.session.size_editor.is_some() {
            let res = core.session.size_editor_left_down(pt);
            if matches!(res, SizeEditorClickResult::Confirmed { changed: true }) {
                self.schedule_qr_scan();
            }
            self.mark_dirty();
            return self.take_effects();
        }
        if core.session.toolbar_menu != ToolbarMenu::None {
            if let Some(action) = core.session.hit_toolbar(pt) {
                self.execute_toolbar_action(action);
                return self.take_effects();
            }
            if core.session.point_in_toolbar_menu(pt) {
                return self.take_effects();
            }
            core.session.toolbar_menu = ToolbarMenu::None;
        }
        if let Some(action) = core.session.hit_style_bar(pt) {
            core.session.trigger_style_action(action, pt);
            self.mark_dirty();
            return self.take_effects();
        }
        if core.session.is_font_picker_open() {
            core.session.close_font_picker();
            self.mark_dirty();
            return self.take_effects();
        }
        core.session.style_popover = StylePopover::None;
        if let Some(action) = core.session.hit_toolbar(pt) {
            self.execute_toolbar_action(action);
            return self.take_effects();
        }
        if core.session.ocr_overlay.is_ready() {
            let mb = core.session.monitors[monitor_index].bounds;
            let scale = core.session.monitors[monitor_index].scale_factor();
            if let Some(chip) = core.session.ocr_overlay.hit_chip(pt, mb, scale) {
                match chip {
                    OcrChipAction::Source => {
                        core.session.ocr_overlay.switch_to_source();
                        self.mark_dirty();
                    }
                    OcrChipAction::Translate => self.start_inline_translation(),
                    OcrChipAction::Copy => self.copy_ocr_overlay_text(),
                    OcrChipAction::PinOriginal => self.pin_original_above_overlay(monitor_index),
                    OcrChipAction::Close => {
                        self.cancel_ocr_overlay();
                        self.mark_dirty();
                    }
                }
                return self.take_effects();
            }
            if core.session.ocr_overlay.selection.contains(pt) {
                core.session.ocr_overlay.begin_drag(pt);
                self.mark_dirty();
                return self.take_effects();
            }
        }
        if core.session.ocr_overlay.is_loading() && core.session.ocr_overlay.selection.contains(pt)
        {
            return self.take_effects();
        }
        if core.session.corner_radius_popover_open {
            if core.session.hit_corner_radius_popover(pt) {
                core.session.dragging_corner_slider = true;
                let _ = core.session.set_capture_corner_radius_from_x(pt.x);
                self.mark_dirty();
                return self.take_effects();
            }
            if core
                .session
                .hit_top_badge(pt)
                .is_some_and(|(b, _)| b == TopBadgeButton::CornerRadius)
            {
                core.session.corner_radius_popover_open = false;
                self.mark_dirty();
                return self.take_effects();
            }
            core.session.corner_radius_popover_open = false;
        }
        if let Some((btn, rect)) = core.session.hit_top_badge(pt) {
            match btn {
                TopBadgeButton::Size => {
                    core.session.open_size_editor(rect);
                }
                TopBadgeButton::CornerRadius => {
                    core.session.toolbar_menu = ToolbarMenu::None;
                    core.session.style_popover = StylePopover::None;
                    core.session.color_picker = None;
                    core.session.corner_radius_popover_open = true;
                }
                TopBadgeButton::Refresh => {
                    core.session.toolbar_menu = ToolbarMenu::None;
                    core.session.style_popover = StylePopover::None;
                    core.session.refresh_held = true;
                    core.session.refresh_tooltip_visible = false;
                    core.session.refresh_spin_deg = 0;
                    self.start_refresh_request = true;
                }
            }
            self.mark_dirty();
            return self.take_effects();
        }
        core.session.on_left_down(pt);
        self.mark_dirty();
        self.take_effects()
    }

    pub fn pointer_move(
        &mut self,
        monitor_index: usize,
        pt: PhysicalPoint,
        shift_down: bool,
    ) -> OverlayEffects {
        let Some(core) = &mut self.core else {
            return self.take_effects();
        };
        if pt == core.session.cursor && shift_down == core.session.shift_down {
            return self.take_effects();
        }
        core.session.shift_down = shift_down;
        if core.session.dragging_corner_slider {
            core.session.cursor = pt;
            if core.session.set_capture_corner_radius_from_x(pt.x) {
                self.mark_dirty();
            }
            return self.take_effects();
        }
        if core.session.refresh_held {
            core.session.cursor = pt;
            return self.take_effects();
        }
        if core.session.ocr_overlay.is_dragging() {
            core.session.cursor = pt;
            core.session.ocr_overlay.update_drag(pt);
            self.mark_dirty();
            return self.take_effects();
        }
        if core.session.ocr_overlay.is_ready() {
            let mb = core.session.monitors[monitor_index].bounds;
            let scale = core.session.monitors[monitor_index].scale_factor();
            let _ = core.session.ocr_overlay.update_hover(pt, mb, scale);
            core.session.cursor = pt;
        }
        core.session.on_mouse_move(pt);
        self.mark_dirty();
        self.take_effects()
    }

    pub fn pointer_up(
        &mut self,
        pt: PhysicalPoint,
        button: i32,
        shift_down: bool,
    ) -> OverlayEffects {
        if button == 1 {
            return self.right_click();
        }
        if button != 0 {
            return self.take_effects();
        }
        let Some(core) = &mut self.core else {
            return self.take_effects();
        };
        if core.session.dragging_corner_slider {
            core.session.dragging_corner_slider = false;
            self.mark_dirty();
            return self.take_effects();
        }
        if core.session.refresh_held {
            core.session.refresh_held = false;
            core.session.refresh_spin_deg = 0;
            self.stop_refresh_request = true;
            self.schedule_qr_scan();
            self.mark_dirty();
            return self.take_effects();
        }
        if core.session.size_editor.is_some() {
            core.session.size_editor_left_up();
            self.mark_dirty();
            return self.take_effects();
        }
        if core.session.ocr_overlay.end_drag() {
            self.mark_dirty();
            return self.take_effects();
        }
        let prev_drag = core.session.drag;
        core.session.shift_down = shift_down;
        core.session.on_left_up(pt);
        if let Some(outcome) = core.session.finish_quick_copy_if_ready() {
            self.finish(outcome);
            return self.take_effects();
        }
        if matches!(
            prev_drag,
            DragMode::Creating { .. } | DragMode::Moving { .. } | DragMode::Resizing { .. }
        ) {
            self.schedule_qr_scan();
        }
        self.mark_dirty();
        self.take_effects()
    }

    pub fn double_click(&mut self, pt: PhysicalPoint) -> OverlayEffects {
        let Some(core) = &mut self.core else {
            return self.take_effects();
        };
        if core.session.color_picker.is_some() {
            let _ = core.session.color_picker_left_down(pt);
            self.mark_dirty();
            return self.take_effects();
        }
        if core.session.dragging_corner_slider {
            core.session.dragging_corner_slider = false;
            self.mark_dirty();
            return self.take_effects();
        }
        if core.session.refresh_held {
            core.session.refresh_held = false;
            core.session.refresh_spin_deg = 0;
            self.stop_refresh_request = true;
            self.schedule_qr_scan();
            self.mark_dirty();
            return self.take_effects();
        }
        if core.session.size_editor.is_some() {
            if let SizeEditorClickResult::Confirmed { changed: true } =
                core.session.size_editor_double_click(pt)
            {
                self.schedule_qr_scan();
            }
            self.mark_dirty();
            return self.take_effects();
        }
        if core.session.ocr_overlay.is_ready() && core.session.ocr_overlay.double_click(pt) {
            self.mark_dirty();
            return self.take_effects();
        }
        if let Some(outcome) = core.session.on_double_click(pt) {
            self.finish(outcome);
        } else {
            self.mark_dirty();
        }
        self.take_effects()
    }

    fn right_click(&mut self) -> OverlayEffects {
        let Some(core) = &mut self.core else {
            return self.take_effects();
        };
        if core.session.ocr_overlay.is_active() {
            self.cancel_ocr_overlay();
            self.mark_dirty();
            return self.take_effects();
        }
        if let Some(outcome) = core.session.on_right_click() {
            self.finish(outcome);
        } else {
            self.mark_dirty();
        }
        self.take_effects()
    }

    pub fn wheel_scroll(
        &mut self,
        delta_x: f32,
        delta_y: f32,
        ctrl_down: bool,
        shift_down: bool,
    ) -> OverlayEffects {
        if delta_x.abs() < f32::EPSILON && delta_y.abs() < f32::EPSILON {
            return self.take_effects();
        }
        let Some(core) = &mut self.core else {
            return self.take_effects();
        };
        if core.pin_viewport.is_some() && core.session.color_picker.is_none() && !ctrl_down {
            let scale = core.session.monitors[0].scale_factor().clamp(1.0, 3.0);
            if delta_x.abs() >= f32::EPSILON {
                let px = (delta_x * scale * 0.8).round() as i32;
                self.scroll_pin_view(-px, 0);
            }
            if delta_y.abs() >= f32::EPSILON {
                let py = (delta_y * scale * 0.8).round() as i32;
                if shift_down {
                    self.scroll_pin_view(-py, 0);
                } else {
                    self.scroll_pin_view(0, -py);
                }
            }
        } else if delta_y.abs() >= f32::EPSILON {
            let cursor = core.session.cursor;
            if core.session.ocr_overlay.can_scroll_translated_at(cursor) {
                let scale = core
                    .session
                    .monitors
                    .iter()
                    .find(|m| m.bounds.contains(cursor))
                    .or_else(|| core.session.monitors.first())
                    .map(|m| m.scale_factor().clamp(1.0, 3.0))
                    .unwrap_or(1.0);
                let px = (delta_y * scale * 0.5).round() as i32;
                let step_px = if px == 0 {
                    if delta_y > 0.0 {
                        (24.0 * scale).round() as i32
                    } else {
                        -(24.0 * scale).round() as i32
                    }
                } else {
                    px
                };
                if core.session.ocr_overlay.scroll_translated(-step_px) {
                    self.mark_dirty();
                }
                return self.take_effects();
            }
            let step = if delta_y > 0.0 { 1 } else { -1 };
            if core.session.is_font_picker_open() {
                let total = core
                    .session
                    .font_picker
                    .as_ref()
                    .map_or(0, |p| p.items().len());
                if core
                    .session
                    .font_picker
                    .as_mut()
                    .is_some_and(|p| p.scroll_by(-step * 2, total))
                {
                    self.mark_dirty();
                }
                return self.take_effects();
            }
            let on_corner = core
                .session
                .hit_top_badge(cursor)
                .is_some_and(|(b, _)| b == TopBadgeButton::CornerRadius)
                || core.session.hit_corner_radius_popover(cursor);
            if on_corner {
                let delta = if shift_down { step * 5 } else { step };
                if core.session.adjust_capture_corner_radius(delta) {
                    self.mark_dirty();
                }
            } else if core.session.handle_wheel(step) {
                self.mark_dirty();
            }
        }
        self.take_effects()
    }
}
