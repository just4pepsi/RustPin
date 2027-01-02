//! 样式弹层、顶部尺寸/圆角按钮栏及桌面帧刷新布局辅助。

use rustpin_core::{PhysicalPoint, PhysicalRect};

use crate::canvas::{ArrowStyle, BlendMode, LineStyle, MosaicEffect, StepFormat, ToolKind};

use super::super::{
    CaptureSession, DragMode, PopupLayout, SliderTarget, StylePopover, StyleWidget,
};

impl CaptureSession {
    pub fn popup_layout(&self) -> Option<PopupLayout> {
        if self.style_popover == StylePopover::None {
            return None;
        }
        let bar = self.style_bar_layout()?;
        let mon = self.monitor_for(PhysicalPoint::new(bar.bar_rect.x, bar.bar_rect.y))?;
        let mb = mon.bounds;
        let scale = mon.scale_factor().clamp(1.0, 3.0);
        let gap_y = (6.0 * scale).round() as i32;

        let anchor_x = |w: StyleWidget| {
            bar.items
                .iter()
                .find(|it| it.widget == w)
                .map(|it| it.rect.x)
                .unwrap_or(bar.bar_rect.x)
        };
        let place = |ax: i32, pw: i32, ph: i32| -> (i32, i32) {
            let px = ax.clamp(mb.x + 8, (mb.right() - pw - 8).max(mb.x + 8));
            let py = if bar.bar_rect.bottom() + gap_y + ph + 8 <= mb.bottom() {
                bar.bar_rect.bottom() + gap_y
            } else {
                (bar.bar_rect.y - gap_y - ph).max(mb.y + 8)
            };
            (px, py)
        };

        match self.style_popover {
            StylePopover::None => None,
            StylePopover::LineStyle => {
                let pad = (6.0 * scale).round() as i32;
                let iw = (132.0 * scale).round() as i32;
                let ih = (28.0 * scale).round() as i32;
                let pw = iw + pad * 2;
                let ph = ih * 5 + pad * 2;
                let (px, py) = place(anchor_x(StyleWidget::LineStylePill), pw, ph);
                let mut items = [(LineStyle::Solid, PhysicalRect::default()); 5];
                for (i, &st) in LineStyle::ALL.iter().enumerate() {
                    items[i] = (
                        st,
                        PhysicalRect::new(px + pad, py + pad + i as i32 * ih, iw as u32, ih as u32),
                    );
                }
                Some(PopupLayout::LineStyles {
                    rect: PhysicalRect::new(px, py, pw as u32, ph as u32),
                    items,
                })
            }
            StylePopover::ArrowStyle => {
                let pad = (6.0 * scale).round() as i32;
                let iw = (138.0 * scale).round() as i32;
                let ih = (28.0 * scale).round() as i32;
                let pw = iw + pad * 2;
                let ph = ih * ArrowStyle::ALL.len() as i32 + pad * 2;
                let (px, py) = place(anchor_x(StyleWidget::ArrowStylePill), pw, ph);
                let mut items = [(ArrowStyle::OpenSingle, PhysicalRect::default()); 8];
                for (i, &st) in ArrowStyle::ALL.iter().enumerate() {
                    items[i] = (
                        st,
                        PhysicalRect::new(px + pad, py + pad + i as i32 * ih, iw as u32, ih as u32),
                    );
                }
                Some(PopupLayout::ArrowStyles {
                    rect: PhysicalRect::new(px, py, pw as u32, ph as u32),
                    items,
                })
            }
            StylePopover::FontFamily => {
                let picker = self.font_picker.as_ref()?;
                let btn_rect = bar
                    .items
                    .iter()
                    .find(|it| it.widget == StyleWidget::FontFamilyBtn)
                    .map(|it| it.rect)
                    .unwrap_or(bar.bar_rect);
                let layout = super::super::font_list_popup_layout(btn_rect, mb, scale, picker);
                Some(PopupLayout::FontList {
                    rect: layout.rect,
                    scale: layout.scale,
                    items: layout.items,
                    scroll_offset: layout.scroll_offset,
                    total_count: layout.total_count,
                    max_visible: layout.max_visible,
                    highlight_idx: layout.highlight_idx,
                    hovered_idx: layout.hovered_idx,
                })
            }
            StylePopover::StepFormat => {
                let pad = (6.0 * scale).round() as i32;
                let iw = (96.0 * scale).round() as i32;
                let ih = (28.0 * scale).round() as i32;
                let pw = iw + pad * 2;
                let ph = ih * 5 + pad * 2;
                let (px, py) = place(anchor_x(StyleWidget::StepFormatPill), pw, ph);
                let mut items = [(StepFormat::Arabic, PhysicalRect::default()); 5];
                for (i, &fmt) in StepFormat::ALL.iter().enumerate() {
                    items[i] = (
                        fmt,
                        PhysicalRect::new(px + pad, py + pad + i as i32 * ih, iw as u32, ih as u32),
                    );
                }
                Some(PopupLayout::StepFormats {
                    rect: PhysicalRect::new(px, py, pw as u32, ph as u32),
                    items,
                })
            }
            StylePopover::BlendMode => {
                let pad = (6.0 * scale).round() as i32;
                let iw = (108.0 * scale).round() as i32;
                let ih = (28.0 * scale).round() as i32;
                let pw = iw + pad * 2;
                let ph = ih * 2 + pad * 2;
                let (px, py) = place(anchor_x(StyleWidget::BlendModePill), pw, ph);
                let mut items = [(BlendMode::Multiply, PhysicalRect::default()); 2];
                for (i, &bm) in BlendMode::ALL.iter().enumerate() {
                    items[i] = (
                        bm,
                        PhysicalRect::new(px + pad, py + pad + i as i32 * ih, iw as u32, ih as u32),
                    );
                }
                Some(PopupLayout::BlendModes {
                    rect: PhysicalRect::new(px, py, pw as u32, ph as u32),
                    items,
                })
            }
            StylePopover::MosaicEffect => {
                let pad = (6.0 * scale).round() as i32;
                let iw = (108.0 * scale).round() as i32;
                let ih = (28.0 * scale).round() as i32;
                let pw = iw + pad * 2;
                let ph = ih * 2 + pad * 2;
                let (px, py) = place(anchor_x(StyleWidget::MosaicEffectPill), pw, ph);
                let mut items = [(MosaicEffect::Pixelate, PhysicalRect::default()); 2];
                for (i, &ef) in MosaicEffect::ALL.iter().enumerate() {
                    items[i] = (
                        ef,
                        PhysicalRect::new(px + pad, py + pad + i as i32 * ih, iw as u32, ih as u32),
                    );
                }
                Some(PopupLayout::MosaicEffects {
                    rect: PhysicalRect::new(px, py, pw as u32, ph as u32),
                    items,
                })
            }
            StylePopover::Slider(target) => {
                let (title, min, max, value, anchor_widget) = match target {
                    SliderTarget::CornerRadius => (
                        "圆角",
                        0,
                        100,
                        self.canvas.shape_corner_radius.min(100),
                        StyleWidget::CornerRadiusBtn,
                    ),
                    SliderTarget::MosaicStrength => (
                        "强度",
                        4,
                        48,
                        self.canvas.mosaic_strength,
                        StyleWidget::InlineMosaicSlider,
                    ),
                    SliderTarget::SpotlightOpacity => (
                        "不透明",
                        10,
                        95,
                        self.canvas.spotlight_opacity as u32,
                        StyleWidget::InlineSpotlightSlider,
                    ),
                    SliderTarget::WatermarkOpacity => (
                        "透明",
                        5,
                        100,
                        self.canvas.watermark_opacity as u32,
                        StyleWidget::WatermarkOpacityBtn,
                    ),
                    SliderTarget::WatermarkSpacing => (
                        "间距",
                        36,
                        240,
                        self.canvas.watermark_spacing,
                        StyleWidget::WatermarkSpacingBtn,
                    ),
                    SliderTarget::MainSize => match self.canvas.active_tool {
                        Some(ToolKind::Text) => (
                            "字号",
                            12,
                            80,
                            self.canvas.text_size,
                            StyleWidget::FontSizeBtn,
                        ),
                        Some(ToolKind::Watermark) => (
                            "字号",
                            12,
                            64,
                            self.canvas.watermark_size,
                            StyleWidget::FontSizeBtn,
                        ),
                        Some(ToolKind::Step) => (
                            "大小",
                            18,
                            90,
                            self.canvas.step_size,
                            StyleWidget::StepSizeBtn,
                        ),
                        Some(ToolKind::Mosaic) => (
                            "画笔",
                            6,
                            100,
                            self.canvas.mosaic_brush_size,
                            StyleWidget::ThicknessBtn,
                        ),
                        Some(ToolKind::Eraser) => (
                            "橡皮",
                            6,
                            100,
                            self.canvas.eraser_size,
                            StyleWidget::ThicknessBtn,
                        ),
                        Some(ToolKind::Highlighter) => (
                            "粗细",
                            4,
                            100,
                            self.canvas.highlighter_thickness,
                            StyleWidget::ThicknessBtn,
                        ),
                        Some(ToolKind::Shape) => (
                            "边框",
                            1,
                            100,
                            self.canvas.thickness.round() as u32,
                            StyleWidget::ThicknessBtn,
                        ),
                        Some(ToolKind::Arrow) => (
                            "箭头",
                            1,
                            100,
                            self.canvas.thickness.round() as u32,
                            StyleWidget::ThicknessBtn,
                        ),
                        Some(ToolKind::Polyline) => (
                            "折线",
                            1,
                            100,
                            self.canvas.thickness.round() as u32,
                            StyleWidget::ThicknessBtn,
                        ),
                        _ => (
                            "画笔",
                            1,
                            100,
                            self.canvas.thickness.round() as u32,
                            StyleWidget::ThicknessBtn,
                        ),
                    },
                };

                let pad_x = (14.0 * scale).round() as i32;
                let pad_y = (10.0 * scale).round() as i32;
                let row_h = (24.0 * scale).round() as i32;
                let preset_h = (24.0 * scale).round() as i32;
                let has_presets = target == SliderTarget::CornerRadius;
                let preset_block_h = if has_presets {
                    (8.0 * scale).round() as i32 + preset_h
                } else {
                    0
                };
                let hint_h = (20.0 * scale).round() as i32;
                let label_w = (42.0 * scale).round() as i32;
                let track_w = (126.0 * scale).round() as i32;
                let val_w = (36.0 * scale).round() as i32;
                let pw = pad_x * 2 + label_w + track_w + val_w + (16.0 * scale).round() as i32;
                let ph = pad_y * 2 + row_h + preset_block_h + (6.0 * scale).round() as i32 + hint_h;
                let trig_cx = bar
                    .items
                    .iter()
                    .find(|it| it.widget == anchor_widget)
                    .map(|it| it.rect.x + it.rect.width as i32 / 2)
                    .unwrap_or(bar.bar_rect.x + bar.bar_rect.width as i32 / 2);
                let (px, py) = place(trig_cx - pw / 2, pw, ph);
                let anchor_above = py >= bar.bar_rect.bottom();

                let row_y = py + pad_y;
                let label_rect = PhysicalRect::new(px + pad_x, row_y, label_w as u32, row_h as u32);
                let track_rect = PhysicalRect::new(
                    label_rect.right() + (8.0 * scale).round() as i32,
                    row_y,
                    track_w as u32,
                    row_h as u32,
                );
                let value_rect = PhysicalRect::new(
                    track_rect.right() + (8.0 * scale).round() as i32,
                    row_y,
                    val_w as u32,
                    row_h as u32,
                );

                let mut presets = Vec::new();
                if has_presets {
                    let chip_gap = (6.0 * scale).round() as i32;
                    let inner_w = pw - pad_x * 2;
                    let chip_w = (inner_w - chip_gap * 3) / 4;
                    let cy = row_y + row_h + (8.0 * scale).round() as i32;
                    let defs = [
                        ("直角", Some(0)),
                        ("8", Some(8)),
                        ("24", Some(24)),
                        ("胶囊", None),
                    ];
                    for (i, (label, val)) in defs.into_iter().enumerate() {
                        let cx = px + pad_x + i as i32 * (chip_w + chip_gap);
                        presets.push((
                            label,
                            val,
                            PhysicalRect::new(cx, cy, chip_w.max(24) as u32, preset_h as u32),
                        ));
                    }
                }

                let hint_rect = PhysicalRect::new(
                    px + pad_x,
                    row_y + row_h + preset_block_h + (6.0 * scale).round() as i32,
                    (pw - pad_x * 2) as u32,
                    hint_h as u32,
                );

                Some(PopupLayout::Slider {
                    target,
                    rect: PhysicalRect::new(px, py, pw as u32, ph as u32),
                    anchor_x: trig_cx,
                    anchor_above,
                    label_rect,
                    track_rect,
                    value_rect,
                    presets,
                    hint_rect,
                    title,
                    min,
                    max,
                    value,
                })
            }
        }
    }

    /// 命中测试选区顶部 `[ 宽 × 高 ] [ ╭╮ ] [ ↻ ]` 栏上的各个按钮。
    pub fn hit_top_badge(
        &self,
        pt: PhysicalPoint,
    ) -> Option<(super::super::TopBadgeButton, PhysicalRect)> {
        if self.quick_copy_mode
            || self.record_select_mode
            || self.pin_image_bounds.is_some()
            || self.drag != DragMode::Idle
            || self.color_picker.is_some()
            || self.size_editor.is_some()
            || self.ocr_overlay.is_ready()
        {
            return None;
        }
        let sel = self.selection?;
        let mon = self.monitor_for(pt)?;
        let mb = mon.bounds;
        let scale = mon.scale_factor().clamp(1.0, 3.0);
        let label = self.region_label(sel);
        let layout = crate::render::compute_top_badge_layout(
            sel,
            mb,
            scale,
            &label,
            true,
            self.capture_corner_radius,
        )?;
        let to_global =
            |r: PhysicalRect| PhysicalRect::new(mb.x + r.x, mb.y + r.y, r.width, r.height);
        let size_g = to_global(layout.size_rect);
        if size_g.contains(pt) {
            return Some((super::super::TopBadgeButton::Size, size_g));
        }
        if let Some(cr) = layout.corner_rect {
            let corner_g = to_global(cr);
            if corner_g.contains(pt) {
                return Some((super::super::TopBadgeButton::CornerRadius, corner_g));
            }
        }
        if let Some(rr) = layout.refresh_rect {
            let refresh_g = to_global(rr);
            if refresh_g.contains(pt) {
                return Some((super::super::TopBadgeButton::Refresh, refresh_g));
            }
        }
        None
    }

    /// 圆角档位上限（0-100 档，对应导出与预览中的 0-200px 物理像素圆角）。
    pub fn max_capture_corner_radius(&self) -> u32 {
        100
    }

    /// 计算当前圆角滑块弹层在显示器全局坐标下的布局。
    pub(crate) fn corner_radius_popover_global(&self) -> Option<(PhysicalRect, PhysicalRect, u32)> {
        if !self.corner_radius_popover_open
            || self.quick_copy_mode
            || self.record_select_mode
            || self.pin_image_bounds.is_some()
            || self.size_editor.is_some()
        {
            return None;
        }
        let sel = self.selection?;
        let mon = self.monitor_for(PhysicalPoint::new(sel.x, sel.y))?;
        let mb = mon.bounds;
        let scale = mon.scale_factor().clamp(1.0, 3.0);
        let label = self.region_label(sel);
        let top = crate::render::compute_top_badge_layout(
            sel,
            mb,
            scale,
            &label,
            true,
            self.capture_corner_radius,
        )?;
        let anchor = top.corner_rect?;
        let pop = crate::render::compute_corner_radius_popover_layout(sel, anchor, mb, scale);
        let to_global =
            |r: PhysicalRect| PhysicalRect::new(mb.x + r.x, mb.y + r.y, r.width, r.height);
        Some((
            to_global(pop.panel_rect),
            to_global(pop.track_rect),
            pop.max_radius,
        ))
    }

    /// 判断点是否落在圆角滑块弹层内。
    pub fn hit_corner_radius_popover(&self, pt: PhysicalPoint) -> bool {
        self.corner_radius_popover_global()
            .is_some_and(|(panel, _, _)| panel.contains(pt))
    }

    /// 根据滑块点击/拖拽的全局 X 坐标更新截图圆角半径，返回数值是否发生变化。
    pub fn set_capture_corner_radius_from_x(&mut self, pt_x: i32) -> bool {
        let Some((_, track, max_r)) = self.corner_radius_popover_global() else {
            return false;
        };
        if max_r == 0 || track.width == 0 {
            return false;
        }
        let ratio = ((pt_x - track.x) as f32 / track.width as f32).clamp(0.0, 1.0);
        let next = (ratio * max_r as f32).round() as u32;
        if next != self.capture_corner_radius {
            self.capture_corner_radius = next;
            true
        } else {
            false
        }
    }

    /// 按增量步长调整截图圆角半径（供鼠标滚轮快速调节）。
    pub fn adjust_capture_corner_radius(&mut self, delta: i32) -> bool {
        let max_r = self.max_capture_corner_radius() as i32;
        let next = (self.capture_corner_radius as i32 + delta).clamp(0, max_r) as u32;
        if next != self.capture_corner_radius {
            self.capture_corner_radius = next;
            true
        } else {
            false
        }
    }

    /// 替换为最新抓取的桌面底图（保留当前选区、圆角、工具栏与所有标注）。
    pub fn refresh_snapshot(&mut self, snapshot: rustpin_core::CapturedFrame) {
        if snapshot.bounds == self.snapshot.bounds {
            self.snapshot = snapshot;
        }
    }
}
