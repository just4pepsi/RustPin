//! 蒙层指针输入、滚轮与键盘事件分发逻辑。

use rustpin_core::PhysicalPoint;
use rustpin_platform::{
    read_clipboard_content, write_text_to_clipboard, ClipboardContent, MouseButtonKey,
};

use crate::canvas::ToolKind;
use crate::config::{current_system_shortcuts, matches_system_key, matches_system_mouse};
use crate::session::{
    CaptureOutcome, DragMode, OcrChipAction, OcrOverlayMode, SizeEditorClickResult, StylePopover,
    ToolbarMenu, TopBadgeButton,
};

use super::{set_cursor_pos, OverlayEffects, OverlayKey, OverlayShared};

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
                    OcrChipAction::Close => {
                        self.cancel_ocr_overlay();
                        self.mark_dirty();
                    }
                }
                return self.take_effects();
            }
            if core.session.ocr_overlay.selection.contains(pt)
                || (core.session.ocr_overlay.mode == OcrOverlayMode::Translated
                    && core.session.ocr_overlay.hit_trans(pt).is_some())
            {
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
        if core.session.ocr_overlay.drag_anchor.is_some() {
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
            let step = if delta_y > 0.0 { 1 } else { -1 };
            let cursor = core.session.cursor;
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

    /// 尝试按用户配置的「系统快捷键」处理键盘事件（支持任意组合键与单键）；未命中返回 `None`。
    pub fn dispatch_system_key(
        &mut self,
        vk: u32,
        ctrl: bool,
        alt: bool,
        shift: bool,
    ) -> Option<OverlayEffects> {
        let can_dispatch = self.core.as_ref().is_some_and(|core| {
            core.session.color_picker.is_none()
                && core.session.size_editor.is_none()
                && !core.session.dragging_corner_slider
                && !core.session.refresh_held
                && !core.session.canvas.is_editing_text()
                && !core.session.canvas.is_drawing_polyline()
        });
        if !can_dispatch {
            return None;
        }
        let sc = current_system_shortcuts();
        let hit = |spec: &str| matches_system_key(spec, vk, ctrl, alt, shift);
        if self.execute_matched_system_shortcut(&sc, hit) {
            Some(self.take_effects())
        } else {
            None
        }
    }

    /// 尝试按用户配置的「系统快捷键」处理鼠标中键/侧键/扩展宏键事件。
    pub fn dispatch_system_mouse(
        &mut self,
        button: MouseButtonKey,
        ctrl: bool,
        alt: bool,
        shift: bool,
    ) -> OverlayEffects {
        let can_dispatch = self.core.as_ref().is_some_and(|core| {
            core.session.color_picker.is_none()
                && core.session.size_editor.is_none()
                && !core.session.dragging_corner_slider
                && !core.session.refresh_held
                && !core.session.canvas.is_editing_text()
                && !core.session.canvas.is_drawing_polyline()
        });
        if can_dispatch {
            let sc = current_system_shortcuts();
            let hit = |spec: &str| matches_system_mouse(spec, button, ctrl, alt, shift);
            let _ = self.execute_matched_system_shortcut(&sc, hit);
        }
        self.take_effects()
    }

    fn execute_matched_system_shortcut(
        &mut self,
        sc: &crate::config::SystemShortcuts,
        hit: impl Fn(&str) -> bool,
    ) -> bool {
        let Some(core) = &mut self.core else {
            return false;
        };
        if hit(&sc.undo) {
            if core.session.canvas.undo() {
                self.mark_dirty();
            }
            return true;
        }
        if hit(&sc.redo) {
            if core.session.canvas.redo() {
                self.mark_dirty();
            }
            return true;
        }
        if hit(&sc.copy) {
            if core.session.ocr_overlay.is_ready() {
                self.copy_ocr_overlay_text();
            } else if let Some(outcome) = core.session.confirm_copy_text() {
                self.finish(outcome);
            }
            return true;
        }
        if hit(&sc.save) {
            if let Some(outcome) = core.session.confirm_save() {
                self.finish(outcome);
            }
            return true;
        }
        if hit(&sc.pin) {
            if let Some(outcome) = core.session.confirm_pin() {
                self.finish(outcome);
            }
            return true;
        }
        if hit(&sc.select_all) {
            if core.session.ocr_overlay.is_ready() {
                core.session.ocr_overlay.select_all();
                self.mark_dirty();
            } else {
                core.session.select_all();
                if let Some(outcome) = core.session.finish_quick_copy_if_ready() {
                    self.finish(outcome);
                    return true;
                }
                self.schedule_qr_scan();
                self.mark_dirty();
            }
            return true;
        }
        if hit(&sc.toggle_snap) {
            if core.session.toggle_snap_mode() {
                self.mark_dirty();
            }
            return true;
        }
        if hit(&sc.repeat_selection) {
            if let Some(outcome) = core.session.repeat_last_selection() {
                self.finish(outcome);
            }
            return true;
        }
        if hit(&sc.restore_selection) {
            if core.session.restore_last_selection().is_some() {
                if let Some(outcome) = core.session.finish_quick_copy_if_ready() {
                    self.finish(outcome);
                    return true;
                }
                self.schedule_qr_scan();
                self.mark_dirty();
            }
            return true;
        }
        if hit(&sc.ruler) {
            core.session.toggle_ruler();
            self.mark_dirty();
            return true;
        }
        if hit(&sc.copy_color) {
            if let Some(outcome) = core.session.confirm_copy_color() {
                self.finish(outcome);
            }
            return true;
        }
        if hit(&sc.translate) {
            self.toggle_inline_ocr_translate();
            return true;
        }
        if hit(&sc.long_screenshot) {
            if let Some(outcome) = core.session.confirm_long_screenshot() {
                self.finish(outcome);
            }
            return true;
        }
        if hit(&sc.record_selection) {
            if let Some(outcome) = core.session.confirm_record_screen() {
                self.finish(outcome);
            }
            return true;
        }
        if core.session.demo_canvas_mode && hit(&sc.toggle_whiteboard) {
            core.session.toggle_whiteboard();
            self.mark_dirty();
            return true;
        }
        false
    }

    pub fn key_down(
        &mut self,
        key: OverlayKey,
        ctrl_down: bool,
        shift_down: bool,
    ) -> OverlayEffects {
        let Some(core) = &mut self.core else {
            return self.take_effects();
        };
        core.session.shift_down = shift_down;

        // 调色板弹窗打开时优先拦截键盘输入（吸管模式仅放行 Esc 与 Shift 切换颜色格式）。
        if core.session.color_picker.is_some() {
            if core.session.is_color_picker_eyedropper() {
                match key {
                    OverlayKey::Escape => {
                        if let Some(picker) = core.session.color_picker.as_mut() {
                            picker.eyedropper_active = false;
                        }
                        self.mark_dirty();
                    }
                    OverlayKey::Shift => {
                        core.session.toggle_color_format();
                        self.mark_dirty();
                    }
                    _ => {}
                }
                return self.take_effects();
            }
            match key {
                OverlayKey::Escape => {
                    let close_menu = core
                        .session
                        .color_picker
                        .as_ref()
                        .is_some_and(|p| p.format_menu_open);
                    if close_menu {
                        if let Some(picker) = core.session.color_picker.as_mut() {
                            picker.format_menu_open = false;
                        }
                    } else {
                        core.session.cancel_color_picker();
                    }
                    self.mark_dirty();
                }
                OverlayKey::Return => {
                    core.session.confirm_color_picker();
                    self.mark_dirty();
                }
                OverlayKey::Backspace => {
                    if core
                        .session
                        .color_picker
                        .as_mut()
                        .is_some_and(|p| p.backspace())
                    {
                        core.session.sync_color_picker_preview();
                        self.mark_dirty();
                    }
                }
                OverlayKey::Char(ch) if ctrl_down && ch.eq_ignore_ascii_case(&'a') => {
                    if let Some(picker) = core.session.color_picker.as_mut() {
                        picker.select_all_focused();
                        self.mark_dirty();
                    }
                }
                OverlayKey::Char(ch) if ctrl_down && ch.eq_ignore_ascii_case(&'v') => {
                    if let Ok(Some(ClipboardContent::Text(text))) = read_clipboard_content() {
                        if core
                            .session
                            .color_picker
                            .as_mut()
                            .is_some_and(|p| p.paste_text(&text))
                        {
                            core.session.sync_color_picker_preview();
                            self.mark_dirty();
                        }
                    }
                }
                OverlayKey::Char(ch) if !ctrl_down => {
                    if let Some(picker) = core.session.color_picker.as_mut() {
                        if picker.push_char(ch) {
                            core.session.sync_color_picker_preview();
                            self.mark_dirty();
                        }
                    }
                }
                _ => {}
            }
            return self.take_effects();
        }

        // 选区尺寸与坐标内联编辑条打开时优先拦截键盘输入。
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
            match key {
                OverlayKey::Escape => {
                    core.session.cancel_size_editor();
                    self.mark_dirty();
                }
                OverlayKey::Return => {
                    if core.session.confirm_size_editor() {
                        self.schedule_qr_scan();
                    }
                    self.mark_dirty();
                }
                OverlayKey::Tab => {
                    core.session.sync_size_editor_preview();
                    if let Some(ed) = core.session.size_editor.as_mut() {
                        ed.cycle_focus(shift_down);
                    }
                    self.mark_dirty();
                }
                OverlayKey::Backspace => {
                    if core
                        .session
                        .size_editor
                        .as_mut()
                        .is_some_and(|e| e.backspace())
                    {
                        self.mark_dirty();
                    }
                }
                OverlayKey::Delete => {
                    if core
                        .session
                        .size_editor
                        .as_mut()
                        .is_some_and(|e| e.delete())
                    {
                        self.mark_dirty();
                    }
                }
                OverlayKey::Left => {
                    if core
                        .session
                        .size_editor
                        .as_mut()
                        .is_some_and(|e| e.move_caret_left(shift_down))
                    {
                        self.mark_dirty();
                    }
                }
                OverlayKey::Right => {
                    if core
                        .session
                        .size_editor
                        .as_mut()
                        .is_some_and(|e| e.move_caret_right(shift_down))
                    {
                        self.mark_dirty();
                    }
                }
                OverlayKey::Home => {
                    if core
                        .session
                        .size_editor
                        .as_mut()
                        .is_some_and(|e| e.move_caret_home(shift_down))
                    {
                        self.mark_dirty();
                    }
                }
                OverlayKey::End => {
                    if core
                        .session
                        .size_editor
                        .as_mut()
                        .is_some_and(|e| e.move_caret_end(shift_down))
                    {
                        self.mark_dirty();
                    }
                }
                OverlayKey::Char(ch) if ctrl_down && ch.eq_ignore_ascii_case(&'a') => {
                    if let Some(ed) = core.session.size_editor.as_mut() {
                        ed.select_all();
                    }
                    self.mark_dirty();
                }
                OverlayKey::Char(ch) if ctrl_down && ch.eq_ignore_ascii_case(&'c') => {
                    if let Some(ed) = &core.session.size_editor {
                        let text = ed.copy_text();
                        if !text.is_empty() {
                            let _ = write_text_to_clipboard(&text);
                        }
                    }
                }
                OverlayKey::Char(ch) if ctrl_down && ch.eq_ignore_ascii_case(&'v') => {
                    if let Ok(Some(ClipboardContent::Text(text))) = read_clipboard_content() {
                        if core
                            .session
                            .size_editor
                            .as_mut()
                            .is_some_and(|e| e.paste_text(&text))
                        {
                            core.session.sync_size_editor_preview();
                            self.mark_dirty();
                        }
                    }
                }
                OverlayKey::Up => {
                    let step = if shift_down { 10 } else { 1 };
                    if core
                        .session
                        .size_editor
                        .as_mut()
                        .is_some_and(|e| e.step_focused(step))
                    {
                        core.session.sync_size_editor_preview();
                        self.mark_dirty();
                    }
                }
                OverlayKey::Down => {
                    let step = if shift_down { -10 } else { -1 };
                    if core
                        .session
                        .size_editor
                        .as_mut()
                        .is_some_and(|e| e.step_focused(step))
                    {
                        core.session.sync_size_editor_preview();
                        self.mark_dirty();
                    }
                }
                OverlayKey::Char(ch) if !ctrl_down => {
                    if let Some(ed) = core.session.size_editor.as_mut() {
                        if ed.push_char(ch) {
                            self.mark_dirty();
                        }
                    }
                }
                _ => {}
            }
            return self.take_effects();
        }

        // 正在输入文字时，屏蔽单键快捷键：Enter 换行、Esc / Ctrl+Enter 提交、Ctrl+V 粘贴。
        if core.session.canvas.is_editing_text() {
            match key {
                OverlayKey::Escape => {
                    core.session.canvas.commit_text();
                    self.mark_dirty();
                }
                OverlayKey::Return => {
                    if ctrl_down {
                        core.session.canvas.commit_text();
                        self.mark_dirty();
                    } else if core.session.canvas.push_text_char('\n') {
                        self.mark_dirty();
                    }
                }
                OverlayKey::Backspace => {
                    if core.session.canvas.push_text_char('\x08') {
                        self.mark_dirty();
                    }
                }
                OverlayKey::Char(ch) if ctrl_down && ch.eq_ignore_ascii_case(&'v') => {
                    if let Ok(Some(ClipboardContent::Text(text))) = read_clipboard_content() {
                        if core.session.canvas.paste_text(&text) {
                            self.mark_dirty();
                        }
                    }
                }
                OverlayKey::Char(ch) if !ctrl_down && core.session.canvas.push_text_char(ch) => {
                    self.mark_dirty();
                }
                _ => {}
            }
            return self.take_effects();
        }

        // 正在连续绘制折线时：Enter 结束提交、Esc 取消草稿、Backspace 撤回上一个折点。
        if core.session.canvas.is_drawing_polyline() {
            match key {
                OverlayKey::Escape => {
                    core.session.canvas.cancel_polyline();
                    self.mark_dirty();
                    return self.take_effects();
                }
                OverlayKey::Return => {
                    core.session.canvas.commit_polyline();
                    self.mark_dirty();
                    return self.take_effects();
                }
                OverlayKey::Backspace => {
                    core.session.canvas.pop_polyline_vertex();
                    self.mark_dirty();
                    return self.take_effects();
                }
                OverlayKey::Shift => {
                    let pt = core.session.cursor;
                    core.session.on_mouse_move(pt);
                    self.mark_dirty();
                    return self.take_effects();
                }
                _ => {}
            }
        }

        if core.pin_viewport.is_some() {
            let view = core
                .session
                .selection
                .expect("pin viewport has a selection");
            let (page_x, page_y) = (view.width as i32 * 9 / 10, view.height as i32 * 9 / 10);
            let (dx, dy) = match key {
                OverlayKey::PageUp => {
                    if shift_down {
                        (-page_x, 0)
                    } else {
                        (0, -page_y)
                    }
                }
                OverlayKey::PageDown => {
                    if shift_down {
                        (page_x, 0)
                    } else {
                        (0, page_y)
                    }
                }
                OverlayKey::Home => (i32::MIN, i32::MIN),
                OverlayKey::End => (i32::MAX, i32::MAX),
                _ => (0, 0),
            };
            if dx != 0 || dy != 0 {
                self.scroll_pin_view(dx, dy);
                return self.take_effects();
            }
        }

        // 非 Windows 平台经由 Slint `key_down` 进入时，同步优先匹配用户自定义系统快捷键。
        #[cfg(not(target_os = "windows"))]
        if let Some(vk) = overlay_key_to_vk(key) {
            if let Some(effects) = self.dispatch_system_key(vk, ctrl_down, false, shift_down) {
                return effects;
            }
        }

        let Some(core) = &mut self.core else {
            return self.take_effects();
        };

        match key {
            OverlayKey::Escape => {
                if core.session.ocr_overlay.is_active() {
                    self.cancel_ocr_overlay();
                    self.mark_dirty();
                } else if core.session.corner_radius_popover_open {
                    core.session.corner_radius_popover_open = false;
                    self.mark_dirty();
                } else if core.session.toolbar_menu != ToolbarMenu::None {
                    core.session.toolbar_menu = ToolbarMenu::None;
                    self.mark_dirty();
                } else {
                    self.finish(CaptureOutcome::Cancelled);
                }
            }
            OverlayKey::Char('@' | '2')
                if shift_down && !ctrl_down && core.session.selection.is_some() =>
            {
                core.session.select_arrow_group_tool(ToolKind::Polyline);
                self.mark_dirty();
            }
            OverlayKey::Char('#' | '3')
                if shift_down && !ctrl_down && core.session.selection.is_some() =>
            {
                core.session.select_arrow_group_tool(ToolKind::Arrow);
                self.mark_dirty();
            }
            OverlayKey::Char('*' | '8')
                if shift_down && !ctrl_down && core.session.selection.is_some() =>
            {
                core.session.select_text_group_tool(ToolKind::Text);
                self.mark_dirty();
            }
            OverlayKey::Char('_' | '-')
                if shift_down && !ctrl_down && core.session.selection.is_some() =>
            {
                core.session.select_text_group_tool(ToolKind::Watermark);
                self.mark_dirty();
            }
            OverlayKey::Return => {
                if let Some(outcome) = core.session.confirm_copy() {
                    self.finish(outcome);
                }
            }
            OverlayKey::Shift => {
                core.session.toggle_color_format();
                self.mark_dirty();
            }
            OverlayKey::Char(ch) if !ctrl_down && is_history_shortcut_char(ch) => {
                self.finish(CaptureOutcome::OpenHistory);
            }
            // WASD 逐像素微调光标位置，便于精准取色与对齐。
            OverlayKey::Char(ch) if !ctrl_down && ch.eq_ignore_ascii_case(&'w') => {
                self.nudge_cursor(0, -1);
            }
            OverlayKey::Char(ch) if !ctrl_down && ch.eq_ignore_ascii_case(&'s') => {
                self.nudge_cursor(0, 1);
            }
            OverlayKey::Char(ch) if !ctrl_down && ch.eq_ignore_ascii_case(&'a') => {
                self.nudge_cursor(-1, 0);
            }
            OverlayKey::Char(ch) if !ctrl_down && ch.eq_ignore_ascii_case(&'d') => {
                self.nudge_cursor(1, 0);
            }
            OverlayKey::Left => self.adjust_selection_by_key(-1, 0, ctrl_down, shift_down),
            OverlayKey::Right => self.adjust_selection_by_key(1, 0, ctrl_down, shift_down),
            OverlayKey::Up => self.adjust_selection_by_key(0, -1, ctrl_down, shift_down),
            OverlayKey::Down => self.adjust_selection_by_key(0, 1, ctrl_down, shift_down),
            _ => {}
        }
        self.take_effects()
    }

    pub fn key_up(&mut self, key: OverlayKey) -> bool {
        if key != OverlayKey::Shift {
            return false;
        }
        let Some(core) = &mut self.core else {
            return false;
        };
        if core.session.shift_down {
            core.session.shift_down = false;
            if core.session.canvas.is_drawing_polyline() {
                let pt = core.session.cursor;
                core.session.on_mouse_move(pt);
                self.mark_dirty();
                return true;
            }
        }
        false
    }

    fn nudge_cursor(&mut self, dx: i32, dy: i32) {
        let offset = self.pin_view_offset();
        let Some(core) = &mut self.core else {
            return;
        };
        let bounds = core.session.desktop_bounds();
        let nx = (core.session.cursor.x + dx).clamp(bounds.x, bounds.right() - 1);
        let ny = (core.session.cursor.y + dy).clamp(bounds.y, bounds.bottom() - 1);
        set_cursor_pos(nx - offset.x, ny - offset.y);
        core.session.on_mouse_move(PhysicalPoint::new(nx, ny));
        self.mark_dirty();
    }

    fn adjust_selection_by_key(&mut self, dx: i32, dy: i32, fast: bool, resize: bool) {
        let step = if fast { 10 } else { 1 };
        let has_sel = self.session().is_some_and(|s| s.selection.is_some());
        if has_sel {
            if let Some(session) = self.session_mut() {
                if resize {
                    session.resize_by(dx * step, dy * step);
                } else {
                    session.nudge(dx * step, dy * step);
                }
            }
            self.schedule_qr_scan();
            self.mark_dirty();
        } else {
            self.nudge_cursor(dx * step, dy * step);
        }
    }
}

/// 判断字符是否为截图蒙层触发「查看历史记录」的逗号/句号键（同时兼容中英文标点）。
fn is_history_shortcut_char(ch: char) -> bool {
    matches!(ch, ',' | '，' | '.' | '。' | '．')
}

#[cfg(not(target_os = "windows"))]
fn overlay_key_to_vk(key: OverlayKey) -> Option<u32> {
    match key {
        OverlayKey::Tab => Some(0x09),
        OverlayKey::F2 => Some(0x71),
        OverlayKey::Delete => Some(0x2E),
        OverlayKey::Home => Some(0x24),
        OverlayKey::End => Some(0x23),
        OverlayKey::PageUp => Some(0x21),
        OverlayKey::PageDown => Some(0x22),
        OverlayKey::Left => Some(0x25),
        OverlayKey::Up => Some(0x26),
        OverlayKey::Right => Some(0x27),
        OverlayKey::Down => Some(0x28),
        OverlayKey::Char(ch) => {
            if ch.is_ascii_alphanumeric() {
                Some(ch.to_ascii_uppercase() as u32)
            } else {
                match ch {
                    ' ' => Some(0x20),
                    ',' | '，' => Some(0xBC),
                    '.' | '。' | '．' => Some(0xBE),
                    '-' => Some(0xBD),
                    '=' => Some(0xBB),
                    '[' => Some(0xDB),
                    ']' => Some(0xDD),
                    ';' => Some(0xBA),
                    '\'' => Some(0xDE),
                    '`' | '~' => Some(0xC0),
                    '/' => Some(0xBF),
                    '\\' => Some(0xDC),
                    _ => None,
                }
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::is_history_shortcut_char;

    #[test]
    fn history_shortcut_accepts_english_and_chinese_punctuation() {
        for ch in [',', '，', '.', '。', '．'] {
            assert!(is_history_shortcut_char(ch), "expected {ch:?} to match");
        }
        for ch in ['<', '《', '>', '》', '、', 'a', ' '] {
            assert!(
                !is_history_shortcut_char(ch),
                "expected {ch:?} not to match"
            );
        }
    }
}
