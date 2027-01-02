//! 画布渲染指纹、透明层/底图光栅化合成与标注哈希。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect, Rgba};

#[cfg(target_os = "windows")]
use super::d2d;
use super::draw::{
    draw_annotation, draw_highlighter, draw_mosaic_transparent_preview, draw_spotlight_mask,
    draw_spotlight_outlines, draw_styled_segment, draw_text_label, SpotlightHole, SpotlightOutline,
};
use super::*;

impl AnnotationCanvas {
    /// 当前画布是否存在任意需要渲染的已提交/草稿/编辑中标注。
    pub fn has_renderables(&self) -> bool {
        !self.items.is_empty()
            || self.draft.is_some()
            || self.polyline_draft.is_some()
            || self.editing_text.is_some()
            || self.text_draft_rect.is_some()
            || self.eraser_rect.is_some()
    }

    /// 计算当前可见标注内容的轻量指纹，供增量渲染器判断标注层是否发生变化。
    pub fn render_fingerprint(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.items.len().hash(&mut h);
        for item in &self.items {
            hash_annotation(item, &mut h);
        }
        self.draft.is_some().hash(&mut h);
        if let Some(d) = &self.draft {
            hash_annotation(d, &mut h);
        }
        self.polyline_draft.is_some().hash(&mut h);
        if let Some(pd) = &self.polyline_draft {
            pd.points.len().hash(&mut h);
            for p in &pd.points {
                (p.x, p.y).hash(&mut h);
            }
            (pd.preview.x, pd.preview.y).hash(&mut h);
            (pd.color.r, pd.color.g, pd.color.b, pd.color.a).hash(&mut h);
            pd.thickness.to_bits().hash(&mut h);
            (pd.line_style as u8).hash(&mut h);
        }
        self.editing_text.is_some().hash(&mut h);
        if let Some(e) = &self.editing_text {
            (
                e.pos.x,
                e.pos.y,
                e.max_width,
                e.fixed_width,
                e.font_size,
                e.bold,
                e.italic,
                e.outline,
                e.editing_index,
            )
                .hash(&mut h);
            e.font_family.hash(&mut h);
            (e.color.r, e.color.g, e.color.b, e.color.a).hash(&mut h);
            e.text.hash(&mut h);
        }
        if let Some(r) = self.text_draft_rect {
            (1u8, r.x, r.y, r.width, r.height).hash(&mut h);
        } else {
            0u8.hash(&mut h);
        }
        if let Some(r) = self.eraser_rect {
            (1u8, r.x, r.y, r.width, r.height).hash(&mut h);
        } else {
            0u8.hash(&mut h);
        }
        h.finish()
    }

    /// 将全部已提交与正在绘制的标注渲染到透明预乘 BGRA 分层缓冲（供录屏实时标注浮窗使用）。
    ///
    /// 保留逐像素预乘 alpha（透明背景不被写为 255），马赛克/高斯模糊在屏幕浮窗上渲染半透明磨砂预览，
    /// 实际录制视频帧仍通过 [`Self::render_onto`] 基于实时桌面画面执行真实像素打码。
    pub fn render_onto_transparent(
        &self,
        bgra: &mut [u8],
        width: usize,
        height: usize,
        origin: PhysicalPoint,
        clip: Option<PhysicalRect>,
        watermark_origin: Option<PhysicalPoint>,
    ) {
        let editing_idx = self.editing_text.as_ref().and_then(|e| e.editing_index);
        let (holes, outlines, sp_opacity) = self.collect_spotlights(editing_idx);
        let mut spotlight_drawn = false;
        for (idx, item) in self.items.iter().enumerate() {
            if Some(idx) == editing_idx {
                continue;
            }
            match item {
                Annotation::Spotlight { .. } => {
                    if !spotlight_drawn {
                        spotlight_drawn = true;
                        draw_spotlight_mask(
                            &holes, sp_opacity, bgra, width, height, origin, clip, true,
                        );
                        draw_spotlight_outlines(&outlines, bgra, width, height, origin, clip);
                    }
                }
                Annotation::Highlighter {
                    mode,
                    rect,
                    points,
                    color,
                    thickness,
                    blend,
                } => {
                    draw_highlighter(
                        *mode, *rect, points, *color, *thickness, *blend, bgra, width, height,
                        origin, clip, true,
                    );
                }
                Annotation::Mosaic {
                    mode,
                    rect,
                    points,
                    brush_radius,
                    effect,
                    strength,
                    cutouts,
                } => {
                    draw_mosaic_transparent_preview(
                        *mode,
                        *rect,
                        points,
                        *brush_radius,
                        *effect,
                        *strength,
                        cutouts,
                        bgra,
                        width,
                        height,
                        origin,
                        clip,
                    );
                }
                _ => draw_annotation(item, bgra, width, height, origin, clip, watermark_origin),
            }
        }
        if let Some(item) = &self.draft {
            match item {
                Annotation::Spotlight { .. } => {
                    if !spotlight_drawn {
                        draw_spotlight_mask(
                            &holes, sp_opacity, bgra, width, height, origin, clip, true,
                        );
                        draw_spotlight_outlines(&outlines, bgra, width, height, origin, clip);
                    }
                }
                Annotation::Highlighter {
                    mode,
                    rect,
                    points,
                    color,
                    thickness,
                    blend,
                } => {
                    draw_highlighter(
                        *mode, *rect, points, *color, *thickness, *blend, bgra, width, height,
                        origin, clip, true,
                    );
                }
                Annotation::Mosaic {
                    mode,
                    rect,
                    points,
                    brush_radius,
                    effect,
                    strength,
                    cutouts,
                } => {
                    draw_mosaic_transparent_preview(
                        *mode,
                        *rect,
                        points,
                        *brush_radius,
                        *effect,
                        *strength,
                        cutouts,
                        bgra,
                        width,
                        height,
                        origin,
                        clip,
                    );
                }
                _ => draw_annotation(item, bgra, width, height, origin, clip, watermark_origin),
            }
        }
        self.render_draft_overlays(bgra, width, height, origin, clip);
    }

    /// 将全部已提交与正在绘制的标注渲染到目标 BGRA 像素缓冲区。
    /// 优先使用 Direct2D 高精度解析抗锯齿与 DirectWrite 原生矢量文字合成，极端环境自动回退软件渲染。
    pub fn render_onto(
        &self,
        bgra: &mut [u8],
        width: usize,
        height: usize,
        origin: PhysicalPoint,
        clip: Option<PhysicalRect>,
        watermark_origin: Option<PhysicalPoint>,
    ) {
        #[cfg(target_os = "windows")]
        if d2d::render_canvas_d2d(self, bgra, width, height, origin, clip, watermark_origin) {
            return;
        }
        let editing_idx = self.editing_text.as_ref().and_then(|e| e.editing_index);
        let (holes, outlines, sp_opacity) = self.collect_spotlights(editing_idx);
        let mut spotlight_drawn = false;
        for (idx, item) in self.items.iter().enumerate() {
            if Some(idx) == editing_idx {
                continue;
            }
            if matches!(item, Annotation::Spotlight { .. }) {
                if !spotlight_drawn {
                    spotlight_drawn = true;
                    draw_spotlight_mask(
                        &holes, sp_opacity, bgra, width, height, origin, clip, false,
                    );
                    draw_spotlight_outlines(&outlines, bgra, width, height, origin, clip);
                }
                continue;
            }
            draw_annotation(item, bgra, width, height, origin, clip, watermark_origin);
        }
        if let Some(item) = &self.draft {
            if matches!(item, Annotation::Spotlight { .. }) {
                if !spotlight_drawn {
                    draw_spotlight_mask(
                        &holes, sp_opacity, bgra, width, height, origin, clip, false,
                    );
                    draw_spotlight_outlines(&outlines, bgra, width, height, origin, clip);
                }
            } else {
                draw_annotation(item, bgra, width, height, origin, clip, watermark_origin);
            }
        }
        self.render_draft_overlays(bgra, width, height, origin, clip);
    }

    fn collect_spotlights(
        &self,
        editing_idx: Option<usize>,
    ) -> (Vec<SpotlightHole>, Vec<SpotlightOutline>, u8) {
        let mut holes = Vec::new();
        let mut outlines = Vec::new();
        let mut opacity = self.spotlight_opacity;
        for item in self
            .items
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != editing_idx)
            .map(|(_, item)| item)
            .chain(self.draft.iter())
        {
            if let Annotation::Spotlight {
                kind,
                rect,
                opacity: op,
                outlined,
                thickness,
                color,
                corner_radius,
            } = item
            {
                if rect.width >= 2 && rect.height >= 2 {
                    holes.push(SpotlightHole {
                        kind: *kind,
                        rect: *rect,
                        corner_radius: *corner_radius,
                    });
                    opacity = *op;
                    if *outlined {
                        outlines.push(SpotlightOutline {
                            kind: *kind,
                            rect: *rect,
                            corner_radius: *corner_radius,
                            thickness: *thickness,
                            color: *color,
                        });
                    }
                }
            }
        }
        (holes, outlines, opacity)
    }

    fn render_draft_overlays(
        &self,
        bgra: &mut [u8],
        width: usize,
        height: usize,
        origin: PhysicalPoint,
        clip: Option<PhysicalRect>,
    ) {
        // 框选拖拽打码过程中实时绘制高对比度虚线引导框线（导出合成时 draft 为 None，不会写入成图）。
        if let Some(Annotation::Mosaic {
            mode: StrokeMode::Rect,
            rect,
            ..
        }) = &self.draft
        {
            if rect.width >= 2 && rect.height >= 2 {
                let tl = PhysicalPoint::new(rect.x, rect.y);
                let tr = PhysicalPoint::new(rect.right(), rect.y);
                let br = PhysicalPoint::new(rect.right(), rect.bottom());
                let bl = PhysicalPoint::new(rect.x, rect.bottom());
                let guide = Rgba {
                    a: 0xE6,
                    ..crate::theme::ACCENT
                };
                let p = draw_styled_segment(
                    tl,
                    tr,
                    guide,
                    1.6,
                    LineStyle::Dash,
                    0.0,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
                let p = draw_styled_segment(
                    tr,
                    br,
                    guide,
                    1.6,
                    LineStyle::Dash,
                    p,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
                let p = draw_styled_segment(
                    br,
                    bl,
                    guide,
                    1.6,
                    LineStyle::Dash,
                    p,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
                let _ = draw_styled_segment(
                    bl,
                    tl,
                    guide,
                    1.6,
                    LineStyle::Dash,
                    p,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
            }
        }
        if let Some(pd) = &self.polyline_draft {
            let mut phase = 0.0f32;
            for w in pd.points.windows(2) {
                phase = draw_styled_segment(
                    w[0],
                    w[1],
                    pd.color,
                    pd.thickness,
                    pd.line_style,
                    phase,
                    bgra,
                    width,
                    height,
                    origin,
                    clip,
                );
            }
            if let Some(&last) = pd.points.last() {
                if (pd.preview.x - last.x).abs() >= 2 || (pd.preview.y - last.y).abs() >= 2 {
                    let preview_color = Rgba::new(pd.color.r, pd.color.g, pd.color.b, 200);
                    let _ = draw_styled_segment(
                        last,
                        pd.preview,
                        preview_color,
                        pd.thickness,
                        pd.line_style,
                        phase,
                        bgra,
                        width,
                        height,
                        origin,
                        clip,
                    );
                }
            }
        }
        if let Some(edit) = &self.editing_text {
            let display = format!("{}|", edit.text);
            draw_text_label(
                edit.pos,
                edit.max_width,
                &display,
                edit.color,
                edit.font_size,
                &edit.font_family,
                edit.bold,
                edit.italic,
                edit.outline,
                bgra,
                width,
                height,
                origin,
                clip,
            );
        }
        if let Some(area) = self.eraser_rect {
            let tl = PhysicalPoint::new(area.x, area.y);
            let tr = PhysicalPoint::new(area.right(), area.y);
            let br = PhysicalPoint::new(area.right(), area.bottom());
            let bl = PhysicalPoint::new(area.x, area.bottom());
            let c = Rgba::new(0xFF, 0x3B, 0x30, 0xCC);
            draw_styled_segment(
                tl,
                tr,
                c,
                1.5,
                LineStyle::Dash,
                0.0,
                bgra,
                width,
                height,
                origin,
                clip,
            );
            draw_styled_segment(
                tr,
                br,
                c,
                1.5,
                LineStyle::Dash,
                0.0,
                bgra,
                width,
                height,
                origin,
                clip,
            );
            draw_styled_segment(
                br,
                bl,
                c,
                1.5,
                LineStyle::Dash,
                0.0,
                bgra,
                width,
                height,
                origin,
                clip,
            );
            draw_styled_segment(
                bl,
                tl,
                c,
                1.5,
                LineStyle::Dash,
                0.0,
                bgra,
                width,
                height,
                origin,
                clip,
            );
        }
    }

    /// 将标注合成到裁剪后的导出帧中。
    pub fn composite_onto_frame(&mut self, frame: &mut CapturedFrame) {
        self.commit_text();
        self.commit_polyline();
        if self.items.is_empty() {
            return;
        }
        let origin = PhysicalPoint::new(frame.bounds.x, frame.bounds.y);
        let w = frame.width() as usize;
        let h = frame.height() as usize;
        self.render_onto(&mut frame.bgra, w, h, origin, None, None);
    }
}

fn hash_annotation(item: &Annotation, h: &mut DefaultHasher) {
    match item {
        Annotation::Shape {
            kind,
            rect,
            color,
            thickness,
            line_style,
            filled,
            corner_radius,
        } => {
            0u8.hash(h);
            (*kind as u8).hash(h);
            (rect.x, rect.y, rect.width, rect.height).hash(h);
            (color.r, color.g, color.b, color.a).hash(h);
            thickness.to_bits().hash(h);
            (*line_style as u8).hash(h);
            filled.hash(h);
            corner_radius.to_bits().hash(h);
        }
        Annotation::Spotlight {
            kind,
            rect,
            opacity,
            outlined,
            thickness,
            color,
            corner_radius,
        } => {
            8u8.hash(h);
            (*kind as u8).hash(h);
            (rect.x, rect.y, rect.width, rect.height).hash(h);
            (opacity, outlined).hash(h);
            thickness.to_bits().hash(h);
            (color.r, color.g, color.b, color.a).hash(h);
            corner_radius.to_bits().hash(h);
        }
        Annotation::Highlighter {
            mode,
            rect,
            points,
            color,
            thickness,
            blend,
        } => {
            9u8.hash(h);
            (*mode as u8, *blend as u8).hash(h);
            (rect.x, rect.y, rect.width, rect.height).hash(h);
            points.len().hash(h);
            for p in points {
                (p.x, p.y).hash(h);
            }
            (color.r, color.g, color.b, color.a).hash(h);
            thickness.to_bits().hash(h);
        }
        Annotation::Arrow {
            start,
            end,
            control,
            color,
            thickness,
            style,
        } => {
            1u8.hash(h);
            (start.x, start.y, end.x, end.y).hash(h);
            control.map(|c| (c.x, c.y)).hash(h);
            (color.r, color.g, color.b, color.a).hash(h);
            thickness.to_bits().hash(h);
            (*style as u8).hash(h);
        }
        Annotation::Polyline {
            points,
            controls,
            color,
            thickness,
            line_style,
        } => {
            6u8.hash(h);
            points.len().hash(h);
            for p in points {
                (p.x, p.y).hash(h);
            }
            controls.len().hash(h);
            for c in controls {
                c.map(|pt| (pt.x, pt.y)).hash(h);
            }
            (color.r, color.g, color.b, color.a).hash(h);
            thickness.to_bits().hash(h);
            (*line_style as u8).hash(h);
        }
        Annotation::Pen {
            points,
            color,
            thickness,
            line_style,
        } => {
            2u8.hash(h);
            points.len().hash(h);
            for p in points {
                (p.x, p.y).hash(h);
            }
            (color.r, color.g, color.b, color.a).hash(h);
            thickness.to_bits().hash(h);
            (*line_style as u8).hash(h);
        }
        Annotation::Text {
            pos,
            max_width,
            fixed_width,
            text,
            color,
            font_size,
            font_family,
            bold,
            italic,
            outline,
        } => {
            3u8.hash(h);
            (
                pos.x,
                pos.y,
                max_width,
                fixed_width,
                font_size,
                bold,
                italic,
                outline,
            )
                .hash(h);
            font_family.hash(h);
            (color.r, color.g, color.b, color.a).hash(h);
            text.hash(h);
        }
        Annotation::Step {
            center,
            number,
            format,
            color,
            size,
        } => {
            4u8.hash(h);
            (center.x, center.y, number, *format as u8, size).hash(h);
            (color.r, color.g, color.b, color.a).hash(h);
        }
        Annotation::Mosaic {
            mode,
            rect,
            points,
            brush_radius,
            effect,
            strength,
            cutouts,
        } => {
            5u8.hash(h);
            (*mode as u8, *effect as u8, strength).hash(h);
            (rect.x, rect.y, rect.width, rect.height).hash(h);
            brush_radius.to_bits().hash(h);
            points.len().hash(h);
            for p in points {
                (p.x, p.y).hash(h);
            }
            cutouts.len().hash(h);
            for c in cutouts {
                match c {
                    MosaicCutout::Rect(r) => {
                        0u8.hash(h);
                        (r.x, r.y, r.width, r.height).hash(h);
                    }
                    MosaicCutout::Brush { points, radius } => {
                        1u8.hash(h);
                        radius.to_bits().hash(h);
                        points.len().hash(h);
                        for p in points {
                            (p.x, p.y).hash(h);
                        }
                    }
                }
            }
        }
        Annotation::Watermark {
            text,
            color,
            font_size,
            opacity,
            angle_deg,
            spacing,
            offset_x,
            offset_y,
        } => {
            7u8.hash(h);
            text.hash(h);
            (color.r, color.g, color.b, color.a).hash(h);
            (font_size, opacity, angle_deg, spacing, offset_x, offset_y).hash(h);
        }
    }
}
