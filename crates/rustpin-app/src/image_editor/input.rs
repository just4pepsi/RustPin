//! 图像编辑器指针、滚轮与键盘输入事件处理。

use rustpin_core::PhysicalPoint;

use crate::canvas::ToolKind;

use super::render::{EditorControl, RenderScope};
use super::state::{CropHandle, EditorTool, StripAxisMode, StripOrientation};
use super::{DragAction, EditorAction, EditorCursor, EditorSession};

impl EditorSession {
    pub fn pointer_move(&mut self, pt: PhysicalPoint, shift: bool) {
        self.last_pointer = pt;
        if matches!(self.drag, DragAction::TitleDrag) {
            return;
        }
        if let DragAction::ScrollingFontList { .. } = self.drag {
            if self.update_drag(pt, shift) {
                self.mark_full_dirty();
            }
            return;
        }
        if !matches!(self.drag, DragAction::Idle) {
            if self.update_drag(pt, shift) {
                self.mark_canvas_dirty();
            }
            return;
        }
        let next_hov = self.layout.hit_test(pt).map(|h| h.id);
        let font_hov_changed = if let Some(picker) = self.font_picker.as_mut() {
            let next_idx = match next_hov {
                Some(EditorControl::FontListItem(idx)) => Some(idx),
                _ => None,
            };
            let ch = picker.hovered_idx != next_idx;
            picker.hovered_idx = next_idx;
            ch
        } else {
            false
        };
        if font_hov_changed {
            self.relayout();
            self.hovered = next_hov;
            self.hovered_handle = None;
            self.mark_full_dirty();
            return;
        }
        let next_handle =
            if !self.empty_mode && next_hov.is_none() && self.layout.canvas_rect.contains(pt) {
                match self.doc.active_tool {
                    Some(EditorTool::StripCut) => {
                        self.doc
                            .hit_strip_handle(pt, self.layout.canvas_rect, self.scale)
                    }
                    Some(EditorTool::RectCrop) => {
                        self.doc
                            .hit_crop_handle(pt, self.layout.canvas_rect, self.scale)
                    }
                    Some(EditorTool::Annotate(_)) | None => None,
                }
            } else {
                None
            };
        if next_hov != self.hovered {
            self.hovered = next_hov;
            self.hovered_handle = next_handle;
            self.mark_full_dirty();
        } else if next_handle != self.hovered_handle {
            self.hovered_handle = next_handle;
        }
    }

    pub fn pointer_leave(&mut self) {
        self.hovered_handle = None;
        if self.hovered.take().is_some() {
            self.mark_full_dirty();
        }
    }

    /// `button`: `0`=左键，`1`=右键，`2`=中键。
    pub fn pointer_down(&mut self, pt: PhysicalPoint, button: i32) -> EditorAction {
        self.last_pointer = pt;
        if button == 2 {
            if self.empty_mode {
                return EditorAction::None;
            }
            if self.layout.canvas_rect.contains(pt) {
                if self.hovered.take().is_some() {
                    self.mark_full_dirty();
                }
                self.drag = DragAction::Panning {
                    start_client: pt,
                    orig_pan_x: self.doc.viewport.pan_x,
                    orig_pan_y: self.doc.viewport.pan_y,
                };
            }
            return EditorAction::None;
        }
        if button != 0 {
            return EditorAction::None;
        }

        if let Some(hit) = self.layout.hit_test(pt) {
            let action = self.handle_control_click(hit.id);
            self.mark_full_dirty();
            return action;
        }

        if self.font_picker.is_some() {
            self.close_font_picker();
            self.mark_full_dirty();
            return EditorAction::None;
        }

        if self.layout.is_titlebar_drag_area(pt) {
            self.drag = DragAction::TitleDrag;
            return EditorAction::StartTitleDrag;
        }

        if self.empty_mode {
            return EditorAction::None;
        }
        if self.layout.canvas_rect.contains(pt) {
            let cleared_hover = self.hovered.take().is_some();
            let canvas_rc = self.layout.canvas_rect;
            match self.doc.active_tool {
                None => {
                    self.drag = DragAction::Panning {
                        start_client: pt,
                        orig_pan_x: self.doc.viewport.pan_x,
                        orig_pan_y: self.doc.viewport.pan_y,
                    };
                    if cleared_hover {
                        self.mark_full_dirty();
                    }
                }
                Some(tool) => {
                    let img_pt = self.doc.viewport.client_to_image_clamped(
                        pt,
                        canvas_rc,
                        self.doc.width(),
                        self.doc.height(),
                    );
                    match tool {
                        EditorTool::StripCut => {
                            if let (Some(h), Some(orig)) = (
                                self.doc.hit_strip_handle(pt, canvas_rc, self.scale),
                                self.doc.strip,
                            ) {
                                self.drag = DragAction::AdjustStrip {
                                    handle: h,
                                    orig,
                                    anchor_img: img_pt,
                                };
                            } else {
                                let had_existing = self.doc.strip.take().is_some();
                                let initial_orient = match self.doc.strip_axis {
                                    StripAxisMode::Row => Some(StripOrientation::Horizontal),
                                    StripAxisMode::Column => Some(StripOrientation::Vertical),
                                    StripAxisMode::Auto => None,
                                };
                                self.drag = DragAction::NewStrip {
                                    anchor_img: img_pt,
                                    anchor_client: pt,
                                    locked: initial_orient,
                                    had_existing,
                                };
                            }
                            self.sync_cut_confirm_button();
                            if cleared_hover {
                                self.mark_full_dirty();
                            } else {
                                self.mark_canvas_dirty();
                            }
                        }
                        EditorTool::RectCrop => {
                            if let (Some(h), Some(orig)) = (
                                self.doc.hit_crop_handle(pt, canvas_rc, self.scale),
                                self.doc.crop_rect,
                            ) {
                                self.drag = DragAction::AdjustCrop {
                                    handle: h,
                                    orig,
                                    anchor_img: img_pt,
                                };
                            } else {
                                self.doc.crop_rect = None;
                                self.drag = DragAction::NewCrop { anchor_img: img_pt };
                            }
                            self.sync_cut_confirm_button();
                            if cleared_hover {
                                self.mark_full_dirty();
                            } else {
                                self.mark_canvas_dirty();
                            }
                        }
                        EditorTool::Annotate(ToolKind::Text) => {
                            if self.doc.canvas.select_text_at(img_pt).is_none() {
                                if self.doc.canvas.editing_text.is_some() {
                                    self.doc.canvas.commit_text();
                                } else {
                                    let min_w = crate::canvas::TEXT_BOX_MIN_WIDTH as i32;
                                    let img_w = self.doc.width() as i32;
                                    let img_h = self.doc.height() as i32;
                                    let bx = img_pt.x.clamp(0, (img_w - min_w).max(0));
                                    let est_h = (self.doc.canvas.text_size as f32 * 1.32).ceil()
                                        as i32
                                        + crate::canvas::TEXT_BOX_PAD_Y * 2;
                                    let by =
                                        (img_pt.y - est_h / 2).clamp(0, (img_h - est_h).max(0));
                                    let avail_w = (img_w - bx).max(min_w) as u32;
                                    self.doc.canvas.begin_text_box(
                                        PhysicalPoint::new(bx, by),
                                        avail_w,
                                        false,
                                    );
                                }
                            }
                            self.mark_full_dirty();
                        }
                        EditorTool::Annotate(kind) => {
                            self.doc.canvas.begin_draw(img_pt);
                            if kind != ToolKind::Step {
                                self.drag = DragAction::Annotating { anchor_img: img_pt };
                            }
                            self.mark_full_dirty();
                        }
                    }
                }
            }
        }
        EditorAction::None
    }

    pub fn pointer_up(&mut self, button: i32) {
        if button == 1 {
            if self.doc.canvas.is_editing_text() {
                self.doc.canvas.commit_text();
                self.mark_full_dirty();
            } else if self.doc.cancel_pending_cut() {
                self.relayout();
                self.mark_full_dirty();
            }
            return;
        }
        if button == 2 {
            if matches!(self.drag, DragAction::Panning { .. }) {
                self.drag = DragAction::Idle;
            }
            return;
        }
        if !matches!(self.drag, DragAction::Idle) {
            match self.finish_drag() {
                Some(RenderScope::Full) => self.mark_full_dirty(),
                Some(RenderScope::CanvasOnly) => self.mark_canvas_dirty(),
                None => {}
            }
        }
    }

    pub fn double_click(&mut self, pt: PhysicalPoint) {
        if self.layout.hit_test(pt).is_none()
            && self.layout.canvas_rect.contains(pt)
            && self.doc.active_tool.is_none()
        {
            if (self.doc.viewport.zoom - 1.0).abs() < 0.02 {
                self.fit_to_canvas();
            } else {
                self.doc.viewport.reset_actual_size();
            }
            self.relayout();
            self.mark_full_dirty();
        }
    }

    pub fn scroll(&mut self, anchor: PhysicalPoint, delta_y_logical: f32, shift: bool) {
        if delta_y_logical.abs() < 0.01 {
            return;
        }
        if let Some(picker) = self.font_picker.as_mut() {
            let total = picker.items().len();
            let step = if delta_y_logical > 0.0 { -2 } else { 2 };
            if picker.scroll_by(step, total) {
                self.relayout();
                self.mark_full_dirty();
            }
            return;
        }
        if shift && matches!(self.doc.active_tool, Some(EditorTool::Annotate(_))) {
            if self
                .doc
                .canvas
                .adjust_thickness(if delta_y_logical > 0.0 { 1 } else { -1 })
            {
                if self.hovered.is_some() {
                    self.mark_full_dirty();
                } else {
                    self.mark_canvas_dirty();
                }
            }
            return;
        }
        let steps = (delta_y_logical.abs() / 30.0).clamp(0.25, 3.0);
        let factor = if delta_y_logical > 0.0 {
            1.12f32.powf(steps)
        } else {
            (1.0 / 1.12f32).powf(steps)
        };
        let canvas_rc = self.layout.canvas_rect;
        let center = if canvas_rc.contains(anchor) {
            anchor
        } else {
            PhysicalPoint::new(
                canvas_rc.x + canvas_rc.width as i32 / 2,
                canvas_rc.y + canvas_rc.height as i32 / 2,
            )
        };
        let (iw, ih) = (self.doc.width(), self.doc.height());
        if self
            .doc
            .viewport
            .zoom_around_point(factor, center, canvas_rc, iw, ih)
        {
            self.relayout();
            self.mark_full_dirty();
        }
    }

    /// 返回当前字体搜索框或文字标注编辑位置在编辑窗口客户区物理像素下的 `(x, y, height)`（供 IME 候选框定位）。
    pub fn ime_target(&self) -> Option<(i32, i32, u32)> {
        if self.font_picker.is_some() {
            if let Some(hit) = self
                .layout
                .hits
                .iter()
                .find(|h| h.id == EditorControl::StyleTextFont)
            {
                return Some((hit.rect.x, hit.rect.y, hit.rect.height));
            }
        }
        let edit = self.doc.canvas.editing_text.as_ref()?;
        let (sx, sy, _, _) = self.doc.viewport.image_screen_rect(
            self.layout.canvas_rect,
            self.doc.width(),
            self.doc.height(),
        );
        let px = (sx + edit.pos.x as f32 * self.doc.viewport.zoom).round() as i32;
        let py = (sy + edit.pos.y as f32 * self.doc.viewport.zoom).round() as i32;
        let h = (edit.font_size as f32 * self.doc.viewport.zoom)
            .round()
            .max(14.0) as u32;
        Some((px, py, h))
    }

    pub fn key_action(&mut self, text: &str, ctrl: bool, shift: bool) -> EditorAction {
        let mut dirty = false;
        let mut action = EditorAction::None;

        // 字体搜索下拉框打开时优先处理搜索与方向键选字输入。
        if self.font_picker.is_some() {
            if text == "\n" || text == "\r" {
                if let Some(fam) = self
                    .font_picker
                    .as_ref()
                    .and_then(|p| p.confirm_highlighted())
                {
                    self.doc.canvas.set_text_font(fam);
                    self.doc.persist_text_style();
                }
                self.close_font_picker();
                self.mark_full_dirty();
            } else if text == "\u{1b}" {
                self.close_font_picker();
                self.mark_full_dirty();
            } else if text == "\u{8}" {
                if self.font_picker.as_mut().is_some_and(|p| p.backspace()) {
                    self.relayout();
                    self.mark_full_dirty();
                }
            } else if text == "\u{f700}" || text == "\u{f701}" {
                let delta = if text == "\u{f700}" { -1 } else { 1 };
                let total = self.font_picker.as_ref().map_or(0, |p| p.items().len());
                if self
                    .font_picker
                    .as_mut()
                    .is_some_and(|p| p.move_highlight(delta, total))
                {
                    self.relayout();
                    self.mark_full_dirty();
                }
            } else if text == "\u{f72c}" || text == "\u{f72d}" {
                let step = crate::session::FONT_LIST_MAX_VISIBLE as i32;
                let delta = if text == "\u{f72c}" { -step } else { step };
                let total = self.font_picker.as_ref().map_or(0, |p| p.items().len());
                if self
                    .font_picker
                    .as_mut()
                    .is_some_and(|p| p.move_highlight(delta, total))
                {
                    self.relayout();
                    self.mark_full_dirty();
                }
            } else if ctrl && text.eq_ignore_ascii_case("a") {
                if let Some(p) = self.font_picker.as_mut() {
                    p.select_all_query();
                    self.relayout();
                    self.mark_full_dirty();
                }
            } else if ctrl && text.eq_ignore_ascii_case("v") {
                if let Ok(Some(rustpin_platform::ClipboardContent::Text(raw))) =
                    rustpin_platform::read_clipboard_content()
                {
                    if self
                        .font_picker
                        .as_mut()
                        .is_some_and(|p| p.paste_text(&raw))
                    {
                        self.relayout();
                        self.mark_full_dirty();
                    }
                }
            } else if !ctrl {
                let mut changed = false;
                if let Some(p) = self.font_picker.as_mut() {
                    for ch in text.chars() {
                        if p.push_char(ch) {
                            changed = true;
                        }
                    }
                }
                if changed {
                    self.relayout();
                    self.mark_full_dirty();
                }
            }
            return EditorAction::None;
        }

        // Slint 特殊按键字符编码：\n/\r=Enter, \u{1b}=Esc, \u{8}=Backspace
        if text == "\n" || text == "\r" {
            if self.doc.canvas.is_editing_text() {
                if ctrl {
                    self.doc.canvas.commit_text();
                } else {
                    self.doc.canvas.push_text_char('\n');
                }
                dirty = true;
            } else if self.doc.apply_pending_cut() {
                self.relayout();
                dirty = true;
            }
        } else if text == "\u{1b}" {
            if self.doc.canvas.is_editing_text() {
                self.doc.canvas.commit_text();
                dirty = true;
            } else if self.doc.cancel_pending_cut() {
                self.relayout();
                dirty = true;
            } else {
                action = EditorAction::Close;
            }
        } else if !self.doc.canvas.is_editing_text() {
            let mut handled = false;
            if let Some(vk) = editor_slint_key_to_vk(text) {
                let sc = crate::config::current_system_shortcuts();
                if crate::config::matches_system_key(&sc.undo, vk, ctrl, false, shift) {
                    if self.doc.undo() {
                        self.relayout();
                        dirty = true;
                    }
                    handled = true;
                } else if crate::config::matches_system_key(&sc.redo, vk, ctrl, false, shift) {
                    if self.doc.redo() {
                        self.relayout();
                        dirty = true;
                    }
                    handled = true;
                } else if !self.empty_mode
                    && crate::config::matches_system_key(&sc.copy, vk, ctrl, false, shift)
                {
                    action = EditorAction::Copy(self.doc.export_frame());
                    handled = true;
                } else if !self.empty_mode
                    && crate::config::matches_system_key(&sc.save, vk, ctrl, false, shift)
                {
                    action = EditorAction::Save(self.doc.export_frame());
                    handled = true;
                } else if !self.empty_mode
                    && crate::config::matches_system_key(
                        &crate::config::current_pin_hotkey(),
                        vk,
                        ctrl,
                        false,
                        shift,
                    )
                {
                    action = EditorAction::Pin(self.doc.export_frame());
                    handled = true;
                }
            }
            if !handled && ctrl {
                let lower = text.to_ascii_lowercase();
                if lower == "z" && shift {
                    if self.doc.redo() {
                        self.relayout();
                        dirty = true;
                    }
                } else if lower == "o" {
                    action = EditorAction::ImportImage;
                } else if lower == "0" {
                    self.fit_to_canvas();
                    self.relayout();
                    dirty = true;
                } else if lower == "1" {
                    self.doc.viewport.reset_actual_size();
                    self.relayout();
                    dirty = true;
                } else if lower == "=" || lower == "+" {
                    let rc = self.layout.canvas_rect;
                    let c =
                        PhysicalPoint::new(rc.x + rc.width as i32 / 2, rc.y + rc.height as i32 / 2);
                    let (iw, ih) = (self.doc.width(), self.doc.height());
                    if self.doc.viewport.zoom_around_point(1.2, c, rc, iw, ih) {
                        self.relayout();
                        dirty = true;
                    }
                } else if lower == "-" {
                    let rc = self.layout.canvas_rect;
                    let c =
                        PhysicalPoint::new(rc.x + rc.width as i32 / 2, rc.y + rc.height as i32 / 2);
                    let (iw, ih) = (self.doc.width(), self.doc.height());
                    if self
                        .doc
                        .viewport
                        .zoom_around_point(1.0 / 1.2, c, rc, iw, ih)
                    {
                        self.relayout();
                        dirty = true;
                    }
                }
            }
        } else {
            for ch in text.chars() {
                if self.doc.canvas.push_text_char(ch) {
                    dirty = true;
                }
            }
        }

        if dirty {
            self.mark_full_dirty();
        }
        action
    }
}

fn editor_slint_key_to_vk(key_text: &str) -> Option<u32> {
    let mut chars = key_text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    match ch {
        '\u{F704}'..='\u{F71B}' => Some(0x70 + (ch as u32) - 0xF704),
        '\u{F700}' => Some(0x26),
        '\u{F701}' => Some(0x28),
        '\u{F702}' => Some(0x25),
        '\u{F703}' => Some(0x27),
        '\u{F727}' => Some(0x2D),
        '\u{007F}' | '\u{F728}' => Some(0x2E),
        '\u{F729}' => Some(0x24),
        '\u{F72B}' => Some(0x23),
        '\u{F72C}' => Some(0x21),
        '\u{F72D}' => Some(0x22),
        '\t' => Some(0x09),
        ' ' => Some(0x20),
        c if c.is_ascii_alphanumeric() => Some(c.to_ascii_uppercase() as u32),
        '`' | '~' => Some(0xC0),
        ',' => Some(0xBC),
        '.' => Some(0xBE),
        '-' => Some(0xBD),
        '=' => Some(0xBB),
        '[' => Some(0xDB),
        ']' => Some(0xDD),
        ';' => Some(0xBA),
        '\'' => Some(0xDE),
        '/' => Some(0xBF),
        '\\' => Some(0xDC),
        _ => None,
    }
}

pub(super) fn cursor_for_handle(
    handle: CropHandle,
    strip_orient: Option<StripOrientation>,
) -> EditorCursor {
    match handle {
        CropHandle::StripStart | CropHandle::StripEnd => match strip_orient {
            Some(StripOrientation::Horizontal) => EditorCursor::SizeNS,
            _ => EditorCursor::SizeWE,
        },
        CropHandle::StripMove | CropHandle::Move => EditorCursor::SizeAll,
        CropHandle::Top | CropHandle::Bottom => EditorCursor::SizeNS,
        CropHandle::Left | CropHandle::Right => EditorCursor::SizeWE,
        CropHandle::TopLeft | CropHandle::BottomRight => EditorCursor::SizeNWSE,
        CropHandle::TopRight | CropHandle::BottomLeft => EditorCursor::SizeNESW,
    }
}
