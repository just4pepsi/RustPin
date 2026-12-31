//! 图像编辑器控件点击响应与拖拽状态更新。

use rustpin_core::{PhysicalPoint, PhysicalRect};

use crate::canvas::{MosaicEffect, ShapeKind, StrokeMode, ToolKind};
use crate::session::{font_list_scrollbar_rects, FontPickerState};

use super::render::{EditorControl, RenderScope};
use super::state::{CropHandle, StripAxisMode, StripOrientation, StripSelection};
use super::{DragAction, EditorAction, EditorSession};

impl EditorSession {
    pub(super) fn handle_control_click(&mut self, ctrl: EditorControl) -> EditorAction {
        match ctrl {
            EditorControl::ToggleTopmost => {
                self.topmost = !self.topmost;
                EditorAction::SetTopmost(self.topmost)
            }
            EditorControl::Minimize => EditorAction::Minimize,
            EditorControl::Close => EditorAction::Close,
            EditorControl::ImportImage => EditorAction::ImportImage,
            EditorControl::ZoomReset => {
                if (self.doc.viewport.zoom - 1.0).abs() < 0.02 {
                    self.fit_to_canvas();
                } else {
                    self.doc.viewport.reset_actual_size();
                }
                self.relayout();
                EditorAction::None
            }
            EditorControl::Tool(tool) => {
                self.font_picker = None;
                self.doc.toggle_tool(tool);
                self.relayout();
                EditorAction::None
            }
            EditorControl::Undo => {
                self.font_picker = None;
                if self.doc.undo() {
                    self.relayout();
                }
                EditorAction::None
            }
            EditorControl::Redo => {
                self.font_picker = None;
                if self.doc.redo() {
                    self.relayout();
                }
                EditorAction::None
            }
            EditorControl::ConfirmCut => {
                if self.doc.apply_pending_cut() {
                    self.relayout();
                }
                EditorAction::None
            }
            EditorControl::Pin => EditorAction::Pin(self.doc.export_frame()),
            EditorControl::Save => EditorAction::Save(self.doc.export_frame()),
            EditorControl::Copy => EditorAction::Copy(self.doc.export_frame()),
            EditorControl::StyleColor(idx) => {
                self.close_font_picker();
                if let Some(&c) = self.doc.canvas.palette.get(idx) {
                    self.doc.canvas.set_color(c);
                }
                EditorAction::None
            }
            EditorControl::StyleShapeRect => {
                self.doc.canvas.set_shape_kind(ShapeKind::Rect);
                EditorAction::None
            }
            EditorControl::StyleShapeEllipse => {
                self.doc.canvas.set_shape_kind(ShapeKind::Ellipse);
                EditorAction::None
            }
            EditorControl::StyleShapeFilled => {
                self.doc.canvas.toggle_shape_filled();
                EditorAction::None
            }
            EditorControl::StyleMosaicRect => {
                self.doc.canvas.mosaic_mode = StrokeMode::Rect;
                EditorAction::None
            }
            EditorControl::StyleMosaicBrush => {
                self.doc.canvas.mosaic_mode = StrokeMode::Brush;
                EditorAction::None
            }
            EditorControl::StyleMosaicPixelate => {
                self.doc.canvas.set_mosaic_effect(MosaicEffect::Pixelate);
                EditorAction::None
            }
            EditorControl::StyleMosaicBlur => {
                self.doc.canvas.set_mosaic_effect(MosaicEffect::Blur);
                EditorAction::None
            }
            EditorControl::StyleTextFont => {
                if let Some(picker) = self.font_picker.as_mut() {
                    picker.select_all_query();
                } else {
                    self.font_picker = Some(FontPickerState::open(&self.doc.canvas.text_font));
                    self.relayout();
                }
                EditorAction::None
            }
            EditorControl::FontListItem(abs_idx) => {
                if let Some(fam) = self
                    .font_picker
                    .as_ref()
                    .and_then(|p| p.items().get(abs_idx).map(|(f, _)| f.clone()))
                {
                    self.doc.canvas.set_text_font(fam);
                    self.doc.persist_text_style();
                }
                self.close_font_picker();
                EditorAction::None
            }
            EditorControl::FontListScroll => {
                if let Some(pop) = &self.layout.font_popup {
                    if let Some((hit_track, vis_thumb)) = font_list_scrollbar_rects(
                        pop.rect,
                        pop.scale,
                        pop.scroll_offset,
                        pop.total_count,
                        pop.max_visible,
                    ) {
                        let pt_y = self.last_pointer.y;
                        let grab_offset_y = if pt_y >= vis_thumb.y && pt_y < vis_thumb.bottom() {
                            pt_y - vis_thumb.y
                        } else {
                            vis_thumb.height as i32 / 2
                        };
                        self.drag = DragAction::ScrollingFontList { grab_offset_y };
                        let total = pop.total_count;
                        if let Some(picker) = self.font_picker.as_mut() {
                            picker.set_scroll_from_y(
                                pt_y,
                                hit_track.y,
                                hit_track.height as i32,
                                vis_thumb.height as i32,
                                grab_offset_y,
                                total,
                            );
                        }
                        self.relayout();
                    }
                }
                EditorAction::None
            }
            EditorControl::FontListBody => EditorAction::None,
            EditorControl::StyleTextBold => {
                self.close_font_picker();
                self.doc.canvas.toggle_text_bold();
                self.doc.persist_text_style();
                EditorAction::None
            }
            EditorControl::StyleTextItalic => {
                self.close_font_picker();
                self.doc.canvas.toggle_text_italic();
                self.doc.persist_text_style();
                EditorAction::None
            }
            EditorControl::StyleTextOutline => {
                self.close_font_picker();
                self.doc.canvas.toggle_text_outline();
                self.doc.persist_text_style();
                EditorAction::None
            }
            EditorControl::StyleSizeMinus => {
                self.close_font_picker();
                self.doc.canvas.adjust_thickness(-1);
                EditorAction::None
            }
            EditorControl::StyleSizePlus => {
                self.close_font_picker();
                self.doc.canvas.adjust_thickness(1);
                EditorAction::None
            }
            EditorControl::StyleStripAuto => {
                self.doc.set_strip_axis(StripAxisMode::Auto);
                self.relayout();
                EditorAction::None
            }
            EditorControl::StyleStripRow => {
                self.doc.set_strip_axis(StripAxisMode::Row);
                self.relayout();
                EditorAction::None
            }
            EditorControl::StyleStripColumn => {
                self.doc.set_strip_axis(StripAxisMode::Column);
                self.relayout();
                EditorAction::None
            }
        }
    }

    pub(super) fn update_drag(&mut self, pt: PhysicalPoint, shift: bool) -> bool {
        let canvas_rc = self.layout.canvas_rect;
        let img_w = self.doc.width() as i32;
        let img_h = self.doc.height() as i32;

        match self.drag {
            DragAction::Idle | DragAction::TitleDrag => false,
            DragAction::Panning {
                start_client,
                orig_pan_x,
                orig_pan_y,
            } => {
                let prev_x = self.doc.viewport.pan_x;
                let prev_y = self.doc.viewport.pan_y;
                self.doc.viewport.pan_x = orig_pan_x + (pt.x - start_client.x) as f32;
                self.doc.viewport.pan_y = orig_pan_y + (pt.y - start_client.y) as f32;
                let (iw, ih) = (self.doc.width(), self.doc.height());
                self.doc.viewport.clamp_pan(canvas_rc, iw, ih);
                if (self.doc.viewport.pan_x - prev_x).abs() < 1e-4
                    && (self.doc.viewport.pan_y - prev_y).abs() < 1e-4
                {
                    return false;
                }
                if self.doc.strip.is_some() || self.doc.crop_rect.is_some() {
                    self.layout.sync_cut_confirm_button(&self.doc);
                }
                true
            }
            DragAction::NewStrip {
                anchor_img,
                anchor_client,
                mut locked,
                had_existing,
            } => {
                let dx = (pt.x - anchor_client.x).abs();
                let dy = (pt.y - anchor_client.y).abs();
                if locked.is_none() && (dx >= 6 || dy >= 6) {
                    locked = Some(match self.doc.strip_axis {
                        StripAxisMode::Row => StripOrientation::Horizontal,
                        StripAxisMode::Column => StripOrientation::Vertical,
                        StripAxisMode::Auto => {
                            if dx >= dy {
                                StripOrientation::Vertical
                            } else {
                                StripOrientation::Horizontal
                            }
                        }
                    });
                    self.drag = DragAction::NewStrip {
                        anchor_img,
                        anchor_client,
                        locked,
                        had_existing,
                    };
                }
                if let Some(orientation) = locked {
                    let cur = self.doc.viewport.client_to_image_clamped(
                        pt,
                        canvas_rc,
                        self.doc.width(),
                        self.doc.height(),
                    );
                    let (start, end) = match orientation {
                        StripOrientation::Vertical => (anchor_img.x, cur.x),
                        StripOrientation::Horizontal => (anchor_img.y, cur.y),
                    };
                    let next = Some(StripSelection {
                        orientation,
                        start,
                        end,
                    });
                    if self.doc.strip == next {
                        return false;
                    }
                    self.doc.strip = next;
                    self.layout.sync_cut_confirm_button(&self.doc);
                    return true;
                }
                false
            }
            DragAction::AdjustStrip {
                handle,
                orig,
                anchor_img,
            } => {
                let cur = self.doc.viewport.client_to_image_clamped(
                    pt,
                    canvas_rc,
                    self.doc.width(),
                    self.doc.height(),
                );
                let (orig_a, orig_b) = orig.normalized();
                let limit = match orig.orientation {
                    StripOrientation::Vertical => img_w,
                    StripOrientation::Horizontal => img_h,
                };
                let delta = match orig.orientation {
                    StripOrientation::Vertical => cur.x - anchor_img.x,
                    StripOrientation::Horizontal => cur.y - anchor_img.y,
                };
                let (next_a, next_b) = match handle {
                    CropHandle::StripStart => ((orig_a + delta).clamp(0, orig_b - 4), orig_b),
                    CropHandle::StripEnd => (orig_a, (orig_b + delta).clamp(orig_a + 4, limit)),
                    CropHandle::StripMove => {
                        let span = orig_b - orig_a;
                        let a = (orig_a + delta).clamp(0, (limit - span).max(0));
                        (a, a + span)
                    }
                    _ => (orig_a, orig_b),
                };
                let next = Some(StripSelection {
                    orientation: orig.orientation,
                    start: next_a,
                    end: next_b,
                });
                if self.doc.strip == next {
                    return false;
                }
                self.doc.strip = next;
                self.layout.sync_cut_confirm_button(&self.doc);
                true
            }
            DragAction::NewCrop { anchor_img } => {
                let cur = self.doc.viewport.client_to_image_clamped(
                    pt,
                    canvas_rc,
                    self.doc.width(),
                    self.doc.height(),
                );
                let next = Some(PhysicalRect::from_points(anchor_img, cur));
                if self.doc.crop_rect == next {
                    return false;
                }
                self.doc.crop_rect = next;
                self.layout.sync_cut_confirm_button(&self.doc);
                true
            }
            DragAction::AdjustCrop {
                handle,
                orig,
                anchor_img,
            } => {
                let cur = self.doc.viewport.client_to_image_clamped(
                    pt,
                    canvas_rc,
                    self.doc.width(),
                    self.doc.height(),
                );
                let dx = cur.x - anchor_img.x;
                let dy = cur.y - anchor_img.y;
                let min_sz = 12;
                let mut l = orig.x;
                let mut t = orig.y;
                let mut r = orig.right();
                let mut b = orig.bottom();
                match handle {
                    CropHandle::Move => {
                        let w = orig.width as i32;
                        let h = orig.height as i32;
                        l = (orig.x + dx).clamp(0, (img_w - w).max(0));
                        t = (orig.y + dy).clamp(0, (img_h - h).max(0));
                        r = l + w;
                        b = t + h;
                    }
                    CropHandle::Left => l = (orig.x + dx).clamp(0, r - min_sz),
                    CropHandle::Right => r = (orig.right() + dx).clamp(l + min_sz, img_w),
                    CropHandle::Top => t = (orig.y + dy).clamp(0, b - min_sz),
                    CropHandle::Bottom => b = (orig.bottom() + dy).clamp(t + min_sz, img_h),
                    CropHandle::TopLeft => {
                        l = (orig.x + dx).clamp(0, r - min_sz);
                        t = (orig.y + dy).clamp(0, b - min_sz);
                    }
                    CropHandle::TopRight => {
                        r = (orig.right() + dx).clamp(l + min_sz, img_w);
                        t = (orig.y + dy).clamp(0, b - min_sz);
                    }
                    CropHandle::BottomRight => {
                        r = (orig.right() + dx).clamp(l + min_sz, img_w);
                        b = (orig.bottom() + dy).clamp(t + min_sz, img_h);
                    }
                    CropHandle::BottomLeft => {
                        l = (orig.x + dx).clamp(0, r - min_sz);
                        b = (orig.bottom() + dy).clamp(t + min_sz, img_h);
                    }
                    _ => {}
                }
                let next = Some(PhysicalRect::new(
                    l,
                    t,
                    (r - l).max(min_sz) as u32,
                    (b - t).max(min_sz) as u32,
                ));
                if self.doc.crop_rect == next {
                    return false;
                }
                self.doc.crop_rect = next;
                self.layout.sync_cut_confirm_button(&self.doc);
                true
            }
            DragAction::Annotating { anchor_img } => {
                let mut cur = self.doc.viewport.client_to_image_clamped(
                    pt,
                    canvas_rc,
                    self.doc.width(),
                    self.doc.height(),
                );
                if shift && self.doc.canvas.active_tool == Some(ToolKind::Arrow) {
                    cur = crate::canvas::snap_45_degrees(anchor_img, cur);
                }
                self.doc.canvas.update_draw(anchor_img, cur);
                true
            }
            DragAction::ScrollingFontList { grab_offset_y } => {
                let changed = if let Some(pop) = &self.layout.font_popup {
                    if let Some((hit_track, vis_thumb)) = font_list_scrollbar_rects(
                        pop.rect,
                        pop.scale,
                        pop.scroll_offset,
                        pop.total_count,
                        pop.max_visible,
                    ) {
                        let total = pop.total_count;
                        self.font_picker.as_mut().is_some_and(|picker| {
                            picker.set_scroll_from_y(
                                pt.y,
                                hit_track.y,
                                hit_track.height as i32,
                                vis_thumb.height as i32,
                                grab_offset_y,
                                total,
                            )
                        })
                    } else {
                        false
                    }
                } else {
                    false
                };
                if changed {
                    self.relayout();
                }
                changed
            }
        }
    }

    pub(super) fn finish_drag(&mut self) -> Option<RenderScope> {
        let scope = match self.drag {
            DragAction::Idle
            | DragAction::TitleDrag
            | DragAction::Panning { .. }
            | DragAction::ScrollingFontList { .. } => None,
            DragAction::Annotating { .. } => {
                self.doc.canvas.finish_draw();
                Some(RenderScope::Full)
            }
            DragAction::NewStrip {
                anchor_img,
                had_existing,
                ..
            } => {
                if !self
                    .doc
                    .strip
                    .is_some_and(|s| s.is_valid(self.doc.width(), self.doc.height()))
                {
                    self.doc.strip = None;
                    if !had_existing {
                        self.doc.select_default_strip_at(anchor_img);
                    }
                }
                self.layout.sync_cut_confirm_button(&self.doc);
                Some(RenderScope::CanvasOnly)
            }
            DragAction::NewCrop { .. } => {
                if !self
                    .doc
                    .crop_rect
                    .is_some_and(|r| r.width >= 8 && r.height >= 8)
                {
                    self.doc.crop_rect = None;
                }
                self.layout.sync_cut_confirm_button(&self.doc);
                Some(RenderScope::CanvasOnly)
            }
            DragAction::AdjustStrip { .. } | DragAction::AdjustCrop { .. } => None,
        };
        self.drag = DragAction::Idle;
        scope
    }
}
