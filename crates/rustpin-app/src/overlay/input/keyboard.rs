//! 截图蒙层全局系统快捷键、键盘按键与微调交互。

use rustpin_core::PhysicalPoint;
use rustpin_platform::{
    read_clipboard_content, write_text_to_clipboard, ClipboardContent, MouseButtonKey,
};

use crate::canvas::ToolKind;
use crate::config::{current_system_shortcuts, matches_system_key, matches_system_mouse};
use crate::session::{CaptureOutcome, ToolbarMenu};

use super::super::{set_cursor_pos, OverlayEffects, OverlayKey, OverlayShared};

impl OverlayShared {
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
                && !core.session.is_font_picker_open()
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
                && !core.session.is_font_picker_open()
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
            } else if let Some(outcome) = core.session.confirm_copy() {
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
        if hit(&sc.ocr) {
            self.activate_inline_ocr();
            return true;
        }
        if hit(&sc.translate) {
            self.activate_inline_translate();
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
        if hit(&sc.toggle_cursor) {
            if let Some((enabled, applied_now)) = core.session.toggle_cursor() {
                if applied_now {
                    self.mark_dirty();
                    let msg = if enabled {
                        "已显示鼠标光标（下次截图默认开启）"
                    } else {
                        "已隐藏鼠标光标（下次截图默认关闭）"
                    };
                    crate::toast::show_pill_success(msg.into());
                } else {
                    let msg = if enabled {
                        "已开启捕获鼠标光标，下次截图生效"
                    } else {
                        "已关闭捕获鼠标光标，下次截图生效"
                    };
                    crate::toast::show_pill_success(msg.into());
                }
            }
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

        // 字体搜索下拉框打开时优先拦截所有键盘输入（避免写入正在编辑的文字标注框）。
        if core.session.is_font_picker_open() {
            match key {
                OverlayKey::Escape => {
                    core.session.close_font_picker();
                    self.mark_dirty();
                }
                OverlayKey::Return => {
                    if let Some(fam) = core
                        .session
                        .font_picker
                        .as_ref()
                        .and_then(|p| p.confirm_highlighted())
                    {
                        core.session.canvas.set_text_font(fam);
                    }
                    core.session.close_font_picker();
                    self.mark_dirty();
                }
                OverlayKey::Up | OverlayKey::Down => {
                    let delta = if key == OverlayKey::Up { -1 } else { 1 };
                    let total = core
                        .session
                        .font_picker
                        .as_ref()
                        .map_or(0, |p| p.items().len());
                    if core
                        .session
                        .font_picker
                        .as_mut()
                        .is_some_and(|p| p.move_highlight(delta, total))
                    {
                        self.mark_dirty();
                    }
                }
                OverlayKey::PageUp | OverlayKey::PageDown => {
                    let step = crate::session::FONT_LIST_MAX_VISIBLE as i32;
                    let delta = if key == OverlayKey::PageUp {
                        -step
                    } else {
                        step
                    };
                    let total = core
                        .session
                        .font_picker
                        .as_ref()
                        .map_or(0, |p| p.items().len());
                    if core
                        .session
                        .font_picker
                        .as_mut()
                        .is_some_and(|p| p.move_highlight(delta, total))
                    {
                        self.mark_dirty();
                    }
                }
                OverlayKey::Backspace => {
                    if core
                        .session
                        .font_picker
                        .as_mut()
                        .is_some_and(|p| p.backspace())
                    {
                        self.mark_dirty();
                    }
                }
                OverlayKey::Char(ch) if ctrl_down && ch.eq_ignore_ascii_case(&'a') => {
                    if let Some(p) = core.session.font_picker.as_mut() {
                        p.select_all_query();
                        self.mark_dirty();
                    }
                }
                OverlayKey::Char(ch) if ctrl_down && ch.eq_ignore_ascii_case(&'v') => {
                    if let Ok(Some(ClipboardContent::Text(text))) = read_clipboard_content() {
                        if core
                            .session
                            .font_picker
                            .as_mut()
                            .is_some_and(|p| p.paste_text(&text))
                        {
                            self.mark_dirty();
                        }
                    }
                }
                OverlayKey::Char(ch)
                    if !ctrl_down
                        && core
                            .session
                            .font_picker
                            .as_mut()
                            .is_some_and(|p| p.push_char(ch)) =>
                {
                    self.mark_dirty();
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
            OverlayKey::Char('!' | '1')
                if shift_down && !ctrl_down && core.session.selection.is_some() =>
            {
                core.session.select_shape_group_tool(ToolKind::Shape);
                self.mark_dirty();
            }
            OverlayKey::Char(')' | '0')
                if shift_down && !ctrl_down && core.session.selection.is_some() =>
            {
                core.session.select_shape_group_tool(ToolKind::Spotlight);
                self.mark_dirty();
            }
            OverlayKey::Char('%' | '5')
                if shift_down && !ctrl_down && core.session.selection.is_some() =>
            {
                core.session.select_pen_group_tool(ToolKind::Pen);
                self.mark_dirty();
            }
            OverlayKey::Char('^' | '6')
                if shift_down && !ctrl_down && core.session.selection.is_some() =>
            {
                core.session.select_pen_group_tool(ToolKind::Highlighter);
                self.mark_dirty();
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
pub(super) fn is_history_shortcut_char(ch: char) -> bool {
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
