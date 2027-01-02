//! 二级标注样式条布局、命中检测、动作触发与悬浮状态更新。

use rustpin_core::{PhysicalPoint, PhysicalRect};

use crate::canvas::{ShapeKind, StrokeMode, ToolKind};

use super::super::{
    CaptureSession, DragMode, PopupLayout, SliderTarget, StyleAction, StyleBarLayout, StyleItem,
    StylePopover, StyleWidget,
};

impl CaptureSession {
    /// 根据当前激活的标注工具动态生成专属二级样式条。
    pub fn style_bar_layout(&self) -> Option<StyleBarLayout> {
        let tool = self.canvas.active_tool?;
        let sel = self.selection?;
        let anchor_bar = if self.record_annot_mode {
            if !self.record_show_style_bar {
                return None;
            }
            self.external_bar_rect
                .filter(|r| !r.is_empty())
                .unwrap_or_else(|| PhysicalRect::new(sel.x, sel.bottom(), sel.width, 1))
        } else {
            self.toolbar_layout()?.bar_rect
        };
        let anchor = PhysicalPoint::new(sel.right() - 1, sel.bottom() - 1);
        let monitor = self.monitor_for(anchor)?;
        let mb = monitor.bounds;
        let scale = monitor.scale_factor().clamp(1.0, 3.0);

        let pad_x = (10.0 * scale).round() as i32;
        let pad_y = (7.0 * scale).round() as i32;
        let gap = (5.0 * scale).round() as i32;
        let div_w = (12.0 * scale).round() as i32;
        let h = (30.0 * scale).round() as i32;
        let sq = h;

        let mut specs: Vec<Option<(StyleWidget, i32)>> = Vec::with_capacity(16);
        let push_colors = |specs: &mut Vec<Option<(StyleWidget, i32)>>| {
            specs.push(Some((StyleWidget::ActiveSwatch, sq)));
            specs.push(None);
            for i in 0..6 {
                specs.push(Some((StyleWidget::ColorSwatch(i), sq)));
            }
        };

        match tool {
            ToolKind::Shape => {
                specs.push(Some((StyleWidget::ShapeRect, sq)));
                specs.push(Some((StyleWidget::ShapeEllipse, sq)));
                specs.push(None);
                specs.push(Some((
                    StyleWidget::ShapeFill,
                    (62.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::LineStylePill,
                    (74.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::ThicknessBtn,
                    (64.0 * scale).round() as i32,
                )));
                if self.canvas.shape_kind == ShapeKind::Rect {
                    specs.push(Some((
                        StyleWidget::CornerRadiusBtn,
                        (68.0 * scale).round() as i32,
                    )));
                }
                specs.push(None);
                push_colors(&mut specs);
            }
            ToolKind::Spotlight => {
                specs.push(Some((StyleWidget::ShapeRect, sq)));
                specs.push(Some((StyleWidget::ShapeEllipse, sq)));
                specs.push(None);
                specs.push(Some((
                    StyleWidget::InlineSpotlightSlider,
                    (206.0 * scale).round() as i32,
                )));
                specs.push(None);
                specs.push(Some((
                    StyleWidget::SpotlightOutline,
                    (62.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::ThicknessBtn,
                    (64.0 * scale).round() as i32,
                )));
            }
            ToolKind::Pen | ToolKind::Polyline => {
                specs.push(Some((
                    StyleWidget::LineStylePill,
                    (74.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::ThicknessBtn,
                    (64.0 * scale).round() as i32,
                )));
                specs.push(None);
                push_colors(&mut specs);
            }
            ToolKind::Highlighter => {
                specs.push(Some((StyleWidget::HighlighterModeRect, sq)));
                specs.push(Some((StyleWidget::HighlighterModeBrush, sq)));
                specs.push(Some((
                    StyleWidget::ThicknessBtn,
                    (64.0 * scale).round() as i32,
                )));
                specs.push(None);
                specs.push(Some((
                    StyleWidget::BlendModePill,
                    (92.0 * scale).round() as i32,
                )));
                push_colors(&mut specs);
            }
            ToolKind::Arrow => {
                specs.push(Some((
                    StyleWidget::ArrowStylePill,
                    (82.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::ThicknessBtn,
                    (64.0 * scale).round() as i32,
                )));
                specs.push(None);
                push_colors(&mut specs);
            }
            ToolKind::Text => {
                specs.push(Some((
                    StyleWidget::FontFamilyBtn,
                    (144.0 * scale).round() as i32,
                )));
                specs.push(Some((StyleWidget::TextBold, sq)));
                specs.push(Some((StyleWidget::TextItalic, sq)));
                specs.push(Some((StyleWidget::TextOutline, sq)));
                specs.push(None);
                specs.push(Some((
                    StyleWidget::FontSizeBtn,
                    (72.0 * scale).round() as i32,
                )));
                specs.push(None);
                push_colors(&mut specs);
            }
            ToolKind::Watermark => {
                specs.push(Some((
                    StyleWidget::WatermarkTextPill,
                    (126.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::FontSizeBtn,
                    (64.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::WatermarkOpacityBtn,
                    (70.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::WatermarkAnglePill,
                    (52.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::WatermarkSpacingBtn,
                    (64.0 * scale).round() as i32,
                )));
                specs.push(None);
                push_colors(&mut specs);
                specs.push(None);
                specs.push(Some((StyleWidget::WatermarkClearBtn, sq)));
            }
            ToolKind::Step => {
                specs.push(Some((StyleWidget::StepPreview, sq)));
                specs.push(Some((StyleWidget::StepInc, (18.0 * scale).round() as i32)));
                specs.push(Some((StyleWidget::StepDec, (18.0 * scale).round() as i32)));
                specs.push(None);
                specs.push(Some((
                    StyleWidget::StepFormatPill,
                    (88.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::StepSizeBtn,
                    (64.0 * scale).round() as i32,
                )));
                specs.push(None);
                push_colors(&mut specs);
            }
            ToolKind::Mosaic => {
                specs.push(Some((StyleWidget::MosaicModeRect, sq)));
                specs.push(Some((StyleWidget::MosaicModeBrush, sq)));
                specs.push(Some((
                    StyleWidget::ThicknessBtn,
                    (64.0 * scale).round() as i32,
                )));
                specs.push(None);
                specs.push(Some((
                    StyleWidget::MosaicEffectPill,
                    (92.0 * scale).round() as i32,
                )));
                specs.push(Some((
                    StyleWidget::InlineMosaicSlider,
                    (116.0 * scale).round() as i32,
                )));
            }
            ToolKind::Eraser => {
                specs.push(Some((StyleWidget::EraserModeRect, sq)));
                specs.push(Some((StyleWidget::EraserModeBrush, sq)));
                specs.push(Some((
                    StyleWidget::ThicknessBtn,
                    (64.0 * scale).round() as i32,
                )));
                specs.push(None);
                specs.push(Some((
                    StyleWidget::ClearAllBtn,
                    (88.0 * scale).round() as i32,
                )));
            }
        }

        let mut content_w = 0i32;
        for (idx, entry) in specs.iter().enumerate() {
            match entry {
                Some((_, w)) => {
                    content_w += *w;
                    if idx + 1 < specs.len() && specs[idx + 1].is_some() {
                        content_w += gap;
                    }
                }
                None => content_w += div_w,
            }
        }

        let bar_w = pad_x * 2 + content_w;
        let bar_h = pad_y * 2 + h;
        let gap_y = if self.record_annot_mode {
            // 外部 Slint 录屏条窗口已包含约 5px 透明阴影边距，这里仅补 2px 缝隙即可形成均匀间距。
            (2.0 * scale).round() as i32
        } else {
            (6.0 * scale).round() as i32
        };
        let preferred_x = if self.demo_canvas_mode || self.record_annot_mode {
            anchor_bar.x + anchor_bar.width as i32 / 2 - bar_w / 2
        } else {
            anchor_bar.x
        };
        let bar_x = preferred_x.clamp(mb.x + 8, (mb.right() - bar_w - 8).max(mb.x + 8));
        let bar_y = if self.record_annot_mode && anchor_bar.bottom() <= sel.y + 4 {
            // 录屏条位于选区上方时，样式条优先向选区外（上方）展开。
            if anchor_bar.y - gap_y - bar_h >= mb.y + 8 {
                anchor_bar.y - gap_y - bar_h
            } else {
                (anchor_bar.bottom() + gap_y).min((mb.bottom() - bar_h - 8).max(mb.y + 8))
            }
        } else if anchor_bar.bottom() + gap_y + bar_h + 8 <= mb.bottom() {
            anchor_bar.bottom() + gap_y
        } else {
            (anchor_bar.y - gap_y - bar_h).max(mb.y + 8)
        };

        let mut items = Vec::with_capacity(specs.len());
        let mut dividers = Vec::new();
        let mut cx = bar_x + pad_x;
        let by = bar_y + pad_y;

        for (idx, entry) in specs.iter().enumerate() {
            match entry {
                Some((widget, w)) => {
                    items.push(StyleItem {
                        widget: *widget,
                        rect: PhysicalRect::new(cx, by, *w as u32, h as u32),
                    });
                    cx += *w;
                    if idx + 1 < specs.len() && specs[idx + 1].is_some() {
                        cx += gap;
                    }
                }
                None => {
                    dividers.push(cx + div_w / 2);
                    cx += div_w;
                }
            }
        }

        Some(StyleBarLayout {
            bar_rect: PhysicalRect::new(bar_x, bar_y, bar_w as u32, bar_h as u32),
            items,
            dividers,
        })
    }

    /// 根据拖拽中的指针 Y 坐标更新字体下拉列表滚动偏移。
    pub(in crate::session) fn update_font_scroll_from_y(
        &mut self,
        pointer_y: i32,
        grab_offset_y: i32,
    ) {
        if let Some(PopupLayout::FontList {
            rect,
            scale,
            scroll_offset,
            total_count,
            max_visible,
            ..
        }) = self.popup_layout()
        {
            if let Some((hit_track, vis_thumb)) = crate::session::font_list_scrollbar_rects(
                rect,
                scale,
                scroll_offset,
                total_count,
                max_visible,
            ) {
                if let Some(picker) = self.font_picker.as_mut() {
                    picker.set_scroll_from_y(
                        pointer_y,
                        hit_track.y,
                        hit_track.height as i32,
                        vis_thumb.height as i32,
                        grab_offset_y,
                        total_count,
                    );
                }
            }
        }
    }

    pub fn update_slider_from_x(&mut self, target: SliderTarget, x: i32) {
        if target == SliderTarget::SpotlightOpacity {
            if let Some(bar) = self.style_bar_layout() {
                if let Some(item) = bar
                    .items
                    .iter()
                    .find(|it| it.widget == StyleWidget::InlineSpotlightSlider)
                {
                    let scale = self
                        .monitor_for(PhysicalPoint::new(item.rect.x, item.rect.y))
                        .map_or(1.0, |m| m.scale_factor().clamp(1.0, 3.0));
                    let track_x = item.rect.x + (56.0 * scale).round() as i32;
                    let track_w = (item.rect.width as i32
                        - (56.0 * scale).round() as i32
                        - (42.0 * scale).round() as i32)
                        .max(1);
                    let t = ((x - track_x) as f32 / track_w as f32).clamp(0.0, 1.0);
                    let val = (10.0 + t * 85.0).round() as u32;
                    self.canvas.set_spotlight_opacity(val);
                    return;
                }
            }
        }
        if target == SliderTarget::MosaicStrength {
            if let Some(bar) = self.style_bar_layout() {
                if let Some(item) = bar
                    .items
                    .iter()
                    .find(|it| it.widget == StyleWidget::InlineMosaicSlider)
                {
                    let t =
                        ((x - item.rect.x) as f32 / item.rect.width.max(1) as f32).clamp(0.0, 1.0);
                    let val = (4.0 + t * 44.0).round() as u32;
                    self.canvas.set_mosaic_strength(val);
                    return;
                }
            }
        }
        if let Some(PopupLayout::Slider {
            track_rect,
            min,
            max,
            ..
        }) = self.popup_layout()
        {
            let t = ((x - track_rect.x) as f32 / track_rect.width.max(1) as f32).clamp(0.0, 1.0);
            let value = min as f32 + t * (max - min) as f32;
            match target {
                SliderTarget::CornerRadius => self.canvas.set_corner_radius(value.round() as u32),
                SliderTarget::MainSize => self.canvas.set_thickness_value(value),
                SliderTarget::MosaicStrength => {
                    self.canvas.set_mosaic_strength(value.round() as u32)
                }
                SliderTarget::SpotlightOpacity => {
                    self.canvas.set_spotlight_opacity(value.round() as u32)
                }
                SliderTarget::WatermarkOpacity => {
                    self.canvas.set_watermark_opacity(value.round() as u32)
                }
                SliderTarget::WatermarkSpacing => {
                    self.canvas.set_watermark_spacing(value.round() as u32)
                }
            }
        }
    }

    pub fn hit_style_bar(&self, pt: PhysicalPoint) -> Option<StyleAction> {
        if let Some(pop) = self.popup_layout() {
            match pop {
                PopupLayout::LineStyles { items, .. } => {
                    if let Some((st, _)) = items.iter().find(|(_, r)| r.contains(pt)) {
                        return Some(StyleAction::SelectLineStyle(*st));
                    }
                }
                PopupLayout::ArrowStyles { items, .. } => {
                    if let Some((st, _)) = items.iter().find(|(_, r)| r.contains(pt)) {
                        return Some(StyleAction::SelectArrowStyle(*st));
                    }
                }
                PopupLayout::FontList {
                    rect,
                    scale,
                    items,
                    scroll_offset,
                    total_count,
                    max_visible,
                    ..
                } => {
                    if let Some((hit_track, _)) = crate::session::font_list_scrollbar_rects(
                        rect,
                        scale,
                        scroll_offset,
                        total_count,
                        max_visible,
                    ) {
                        if hit_track.contains(pt) {
                            return Some(StyleAction::DragFontScroll);
                        }
                    }
                    if let Some((_, fam, _, _)) = items.iter().find(|(_, _, _, r)| r.contains(pt)) {
                        return Some(StyleAction::SelectFont(fam.clone()));
                    }
                }
                PopupLayout::StepFormats { items, .. } => {
                    if let Some((fmt, _)) = items.iter().find(|(_, r)| r.contains(pt)) {
                        return Some(StyleAction::SelectStepFormat(*fmt));
                    }
                }
                PopupLayout::MosaicEffects { items, .. } => {
                    if let Some((ef, _)) = items.iter().find(|(_, r)| r.contains(pt)) {
                        return Some(StyleAction::SelectMosaicEffect(*ef));
                    }
                }
                PopupLayout::BlendModes { items, .. } => {
                    if let Some((bm, _)) = items.iter().find(|(_, r)| r.contains(pt)) {
                        return Some(StyleAction::SelectBlendMode(*bm));
                    }
                }
                PopupLayout::Slider {
                    target,
                    track_rect,
                    presets,
                    ..
                } => {
                    for &(_, val, pr) in &presets {
                        if pr.contains(pt) {
                            return Some(match val {
                                Some(v) => StyleAction::SetCornerRadius(v),
                                None => StyleAction::SetCornerRadiusFull,
                            });
                        }
                    }
                    let expanded_track = PhysicalRect::new(
                        track_rect.x - 4,
                        track_rect.y - 4,
                        track_rect.width + 8,
                        track_rect.height + 8,
                    );
                    if expanded_track.contains(pt) {
                        return Some(StyleAction::DragSlider(target));
                    }
                }
            }
        }

        let bar = self.style_bar_layout()?;
        let hit = bar.items.iter().find(|it| it.rect.contains(pt))?;
        if hit.widget == StyleWidget::InlineMosaicSlider {
            return Some(StyleAction::DragSlider(SliderTarget::MosaicStrength));
        }
        if hit.widget == StyleWidget::InlineSpotlightSlider {
            return Some(StyleAction::DragSlider(SliderTarget::SpotlightOpacity));
        }
        if hit.widget == StyleWidget::ThicknessBtn
            && self.canvas.active_tool == Some(ToolKind::Spotlight)
            && !self.canvas.spotlight_outlined
        {
            return None;
        }
        if hit.widget == StyleWidget::StepPreview {
            return None;
        }
        Some(StyleAction::Widget(hit.widget))
    }

    pub fn trigger_style_action(&mut self, action: StyleAction, pt: PhysicalPoint) {
        let toggle_pop = |cur: &mut StylePopover, next: StylePopover| {
            *cur = if *cur == next {
                StylePopover::None
            } else {
                next
            };
        };

        match action {
            StyleAction::SelectLineStyle(st) => {
                self.canvas.set_line_style(st);
                self.style_popover = StylePopover::None;
            }
            StyleAction::SelectArrowStyle(st) => {
                self.canvas.set_arrow_style(st);
                self.style_popover = StylePopover::None;
            }
            StyleAction::SelectFont(family) => {
                self.canvas.set_text_font(family);
                self.close_font_picker();
            }
            StyleAction::SelectStepFormat(fmt) => {
                self.canvas.set_step_format(fmt);
                self.style_popover = StylePopover::None;
            }
            StyleAction::SelectMosaicEffect(ef) => {
                self.canvas.set_mosaic_effect(ef);
                self.style_popover = StylePopover::None;
            }
            StyleAction::SelectBlendMode(bm) => {
                self.canvas.set_highlighter_blend(bm);
                self.style_popover = StylePopover::None;
            }
            StyleAction::SetCornerRadius(v) => {
                self.canvas.set_corner_radius(v);
            }
            StyleAction::SetCornerRadiusFull => {
                self.canvas.set_corner_radius_full();
            }
            StyleAction::DragSlider(target) => {
                self.drag = DragMode::Sliding(target);
                self.update_slider_from_x(target, pt.x);
            }
            StyleAction::DragFontScroll => {
                if let Some(PopupLayout::FontList {
                    rect,
                    scale,
                    scroll_offset,
                    total_count,
                    max_visible,
                    ..
                }) = self.popup_layout()
                {
                    if let Some((hit_track, vis_thumb)) = crate::session::font_list_scrollbar_rects(
                        rect,
                        scale,
                        scroll_offset,
                        total_count,
                        max_visible,
                    ) {
                        let grab_offset_y = if pt.y >= vis_thumb.y && pt.y < vis_thumb.bottom() {
                            pt.y - vis_thumb.y
                        } else {
                            vis_thumb.height as i32 / 2
                        };
                        self.drag = DragMode::ScrollingFontList { grab_offset_y };
                        if let Some(picker) = self.font_picker.as_mut() {
                            picker.set_scroll_from_y(
                                pt.y,
                                hit_track.y,
                                hit_track.height as i32,
                                vis_thumb.height as i32,
                                grab_offset_y,
                                total_count,
                            );
                        }
                    }
                }
            }
            StyleAction::Widget(w) => match w {
                StyleWidget::ShapeRect => {
                    self.canvas.set_shape_kind(ShapeKind::Rect);
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::ShapeEllipse => {
                    self.canvas.set_shape_kind(ShapeKind::Ellipse);
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::ShapeFill => self.canvas.toggle_shape_filled(),
                StyleWidget::SpotlightOutline => self.canvas.toggle_spotlight_outlined(),
                StyleWidget::HighlighterModeRect => {
                    self.canvas.set_highlighter_mode(StrokeMode::Rect);
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::HighlighterModeBrush => {
                    self.canvas.set_highlighter_mode(StrokeMode::Brush);
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::BlendModePill => {
                    toggle_pop(&mut self.style_popover, StylePopover::BlendMode)
                }
                StyleWidget::LineStylePill => {
                    toggle_pop(&mut self.style_popover, StylePopover::LineStyle)
                }
                StyleWidget::ArrowStylePill => {
                    toggle_pop(&mut self.style_popover, StylePopover::ArrowStyle)
                }
                StyleWidget::ThicknessBtn | StyleWidget::FontSizeBtn | StyleWidget::StepSizeBtn => {
                    self.close_font_picker();
                    // 悬浮已自动展开滑块，点击按钮时保持展开而非立即收起，便于用户点击或滚轮微调。
                    self.style_popover = StylePopover::Slider(SliderTarget::MainSize);
                }
                StyleWidget::CornerRadiusBtn => toggle_pop(
                    &mut self.style_popover,
                    StylePopover::Slider(SliderTarget::CornerRadius),
                ),
                StyleWidget::FontFamilyBtn => {
                    if self.is_font_picker_open() {
                        if let Some(p) = self.font_picker.as_mut() {
                            p.select_all_query();
                        }
                    } else {
                        self.open_font_picker();
                    }
                }
                StyleWidget::TextBold => {
                    self.close_font_picker();
                    self.canvas.toggle_text_bold();
                }
                StyleWidget::TextItalic => {
                    self.close_font_picker();
                    self.canvas.toggle_text_italic();
                }
                StyleWidget::TextOutline => {
                    self.close_font_picker();
                    self.canvas.toggle_text_outline();
                }
                StyleWidget::WatermarkTextPill => {
                    self.canvas.ensure_watermark();
                    self.canvas.editing_watermark = !self.canvas.editing_watermark;
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::WatermarkOpacityBtn => toggle_pop(
                    &mut self.style_popover,
                    StylePopover::Slider(SliderTarget::WatermarkOpacity),
                ),
                StyleWidget::WatermarkAnglePill => {
                    self.canvas.cycle_watermark_angle();
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::WatermarkSpacingBtn => toggle_pop(
                    &mut self.style_popover,
                    StylePopover::Slider(SliderTarget::WatermarkSpacing),
                ),
                StyleWidget::WatermarkClearBtn => {
                    self.canvas.remove_watermark();
                    self.canvas.active_tool = None;
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::StepInc => self.canvas.adjust_next_step(1),
                StyleWidget::StepDec => self.canvas.adjust_next_step(-1),
                StyleWidget::StepFormatPill => {
                    toggle_pop(&mut self.style_popover, StylePopover::StepFormat)
                }
                StyleWidget::MosaicModeRect => {
                    self.canvas.mosaic_mode = StrokeMode::Rect;
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::MosaicModeBrush => {
                    self.canvas.mosaic_mode = StrokeMode::Brush;
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::EraserModeRect => {
                    self.canvas.eraser_mode = StrokeMode::Rect;
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::EraserModeBrush => {
                    self.canvas.eraser_mode = StrokeMode::Brush;
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::MosaicEffectPill => {
                    toggle_pop(&mut self.style_popover, StylePopover::MosaicEffect)
                }
                StyleWidget::ClearAllBtn => {
                    self.canvas.clear_annotations();
                    self.style_popover = StylePopover::None;
                }
                StyleWidget::ActiveSwatch => {
                    let cur = self.canvas.active_display_color();
                    let pal = if self.canvas.active_tool == Some(ToolKind::Highlighter) {
                        &self.canvas.highlighter_palette
                    } else {
                        &self.canvas.palette
                    };
                    let matched = pal.iter().position(|&c| c == cur);
                    let anchor = self
                        .style_bar_layout()
                        .and_then(|bar| {
                            bar.items
                                .iter()
                                .find(|it| it.widget == StyleWidget::ActiveSwatch)
                                .map(|it| it.rect)
                        })
                        .unwrap_or_else(|| PhysicalRect::new(pt.x, pt.y, 28, 28));
                    self.open_color_picker(matched, anchor);
                }
                StyleWidget::ColorSwatch(i) => {
                    let is_hl = self.canvas.active_tool == Some(ToolKind::Highlighter);
                    let swatch_opt = if is_hl {
                        self.canvas.highlighter_palette.get(i).copied()
                    } else {
                        self.canvas.palette.get(i).copied()
                    };
                    if let Some(c) = swatch_opt {
                        if self.canvas.active_display_color() == c {
                            let anchor = self
                                .style_bar_layout()
                                .and_then(|bar| {
                                    bar.items
                                        .iter()
                                        .find(|it| it.widget == StyleWidget::ColorSwatch(i))
                                        .map(|it| it.rect)
                                })
                                .unwrap_or_else(|| PhysicalRect::new(pt.x, pt.y, 28, 28));
                            self.open_color_picker(Some(i), anchor);
                        } else {
                            self.canvas.set_color(c);
                            self.style_popover = StylePopover::None;
                        }
                    }
                }
                StyleWidget::InlineMosaicSlider
                | StyleWidget::InlineSpotlightSlider
                | StyleWidget::StepPreview => {}
            },
        }
    }

    /// 更新二级样式条悬浮状态，并在悬浮到粗细/圆角/字号/大小按钮时自动弹出滑块，离开安全区后自动收起。
    pub(in crate::session) fn update_style_hover(&mut self, pt: PhysicalPoint) {
        let Some(bar) = self.style_bar_layout() else {
            self.hovered_style = None;
            return;
        };
        let hovered = bar
            .items
            .iter()
            .find(|it| it.rect.contains(pt))
            .map(|it| it.widget);
        self.hovered_style = hovered;

        if self.is_font_picker_open() {
            let next_hov = if let Some(PopupLayout::FontList {
                rect,
                scale,
                items,
                scroll_offset,
                total_count,
                max_visible,
                ..
            }) = self.popup_layout()
            {
                let on_scrollbar = crate::session::font_list_scrollbar_rects(
                    rect,
                    scale,
                    scroll_offset,
                    total_count,
                    max_visible,
                )
                .is_some_and(|(hit_track, _)| hit_track.contains(pt));
                if on_scrollbar {
                    None
                } else {
                    items
                        .iter()
                        .find(|(_, _, _, r)| r.contains(pt))
                        .map(|(abs_idx, _, _, _)| *abs_idx)
                }
            } else {
                None
            };
            if let Some(picker) = self.font_picker.as_mut() {
                picker.hovered_idx = next_hov;
            }
            return;
        }

        match hovered {
            Some(
                StyleWidget::ThicknessBtn | StyleWidget::FontSizeBtn | StyleWidget::StepSizeBtn,
            ) => {
                if self.canvas.active_tool == Some(ToolKind::Spotlight)
                    && !self.canvas.spotlight_outlined
                {
                    return;
                }
                self.style_popover = StylePopover::Slider(SliderTarget::MainSize);
                return;
            }
            Some(StyleWidget::CornerRadiusBtn) => {
                self.style_popover = StylePopover::Slider(SliderTarget::CornerRadius);
                return;
            }
            Some(StyleWidget::WatermarkOpacityBtn) => {
                self.style_popover = StylePopover::Slider(SliderTarget::WatermarkOpacity);
                return;
            }
            Some(StyleWidget::WatermarkSpacingBtn) => {
                self.style_popover = StylePopover::Slider(SliderTarget::WatermarkSpacing);
                return;
            }
            _ => {}
        }

        if let StylePopover::Slider(target) = self.style_popover {
            let trigger_rect = bar.items.iter().find_map(|it| {
                let matched = match target {
                    SliderTarget::CornerRadius => it.widget == StyleWidget::CornerRadiusBtn,
                    SliderTarget::MainSize => matches!(
                        it.widget,
                        StyleWidget::ThicknessBtn
                            | StyleWidget::FontSizeBtn
                            | StyleWidget::StepSizeBtn
                    ),
                    SliderTarget::MosaicStrength => it.widget == StyleWidget::InlineMosaicSlider,
                    SliderTarget::SpotlightOpacity => {
                        it.widget == StyleWidget::InlineSpotlightSlider
                    }
                    SliderTarget::WatermarkOpacity => it.widget == StyleWidget::WatermarkOpacityBtn,
                    SliderTarget::WatermarkSpacing => it.widget == StyleWidget::WatermarkSpacingBtn,
                };
                matched.then_some(it.rect)
            });

            let keep_open =
                if let Some(PopupLayout::Slider { rect: pop_rect, .. }) = self.popup_layout() {
                    if pop_rect.contains(pt) {
                        true
                    } else if let Some(trig) = trigger_rect {
                        // 连接按钮与弹层的垂直过渡区，避免鼠标从按钮移向滑块途中误关闭
                        let bx0 = trig.x.min(pop_rect.x);
                        let bx1 = trig.right().max(pop_rect.right());
                        let by0 = trig.y.min(pop_rect.y);
                        let by1 = trig.bottom().max(pop_rect.bottom());
                        pt.x >= bx0 && pt.x < bx1 && pt.y >= by0 && pt.y < by1
                    } else {
                        false
                    }
                } else {
                    false
                };

            if !keep_open {
                self.style_popover = StylePopover::None;
            }
        }
    }

    /// 当激活画笔模式橡皮擦且光标位于选区画布内（未悬停工具栏/样式条/弹层）时，返回预览圆环 `(中心点, 直径)`。
    pub fn eraser_brush_cursor(&self) -> Option<(PhysicalPoint, u32)> {
        if self.canvas.active_tool != Some(ToolKind::Eraser)
            || self.canvas.eraser_mode != StrokeMode::Brush
            || self.color_picker.is_some()
            || self.size_editor.is_some()
            || !matches!(self.drag, DragMode::Idle | DragMode::Drawing { .. })
        {
            return None;
        }
        let sel = self.selection?;
        if !sel.contains(self.cursor) {
            return None;
        }
        if self.drag == DragMode::Idle {
            let on_ui = self.hovered_action.is_some()
                || self.hovered_style.is_some()
                || self.point_in_toolbar_menu(self.cursor)
                || self.hit_toolbar(self.cursor).is_some()
                || self.hit_style_bar(self.cursor).is_some()
                || self
                    .style_bar_layout()
                    .is_some_and(|b| b.bar_rect.contains(self.cursor))
                || self.popup_layout().is_some_and(|p| match p {
                    PopupLayout::LineStyles { rect, .. }
                    | PopupLayout::ArrowStyles { rect, .. }
                    | PopupLayout::FontList { rect, .. }
                    | PopupLayout::StepFormats { rect, .. }
                    | PopupLayout::MosaicEffects { rect, .. }
                    | PopupLayout::BlendModes { rect, .. }
                    | PopupLayout::Slider { rect, .. } => rect.contains(self.cursor),
                });
            if on_ui {
                return None;
            }
        }
        Some((self.cursor, self.canvas.eraser_size))
    }
}
