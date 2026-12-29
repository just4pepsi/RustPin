//! 原位无边框译文排版、局部背景无缝擦除与内部滚动渲染引擎。
//!
//! 视觉与交互设计：
//! - **保留原图与原排版位置**：保留原始截图画面，仅按每个 OCR 识别行的原始 `(x, y)` 位置，用局部背景色无缝擦除原文并就地绘制译文，不把译文挤成一坨；
//! - **无边框、无输入框覆盖感**：不画任何圆角卡片边框或描边，视觉融入原图；
//! - **严格约束在选区/原图内，超出部分内部滚动**：译文宽度绝不越出选区右边界，长英文自动换行并向下顺次避让防重叠；若超出选区底边则严格裁剪并支持滚轮纵向滚动。

use rustpin_core::{CapturedFrame, PhysicalRect, Rgba};

use crate::render::Surface;
use crate::text_engine::{draw_multiline_text_bgra_clipped, measure_multiline_text};

/// 单个按原图位置就地排版的无边框译文块。
#[derive(Debug, Clone)]
pub(crate) struct TransBlockLayout {
    /// 原文擦除区域（局部背景色无缝覆盖原文像素）。
    pub erase_rect: PhysicalRect,
    /// 译文实际绘制区域（未滚动坐标空间，保持原 `(x, y)` 位置，宽度严格受限于选区）。
    pub rect: PhysicalRect,
    pub text: String,
    pub font_px: f32,
    /// 采样自该行外圈的局部不透明背景色（无边框融入原图）。
    pub bg_color: Rgba,
    /// 按局部背景亮度自动匹配的高对比度文字色。
    pub fg_color: Rgba,
    pub single_line: bool,
}

impl TransBlockLayout {
    /// 返回该译文块在未滚动坐标空间中的文本起始 `y`（单行垂直居中，多行顶对齐）。
    pub(crate) fn text_origin_y(&self) -> i32 {
        if self.single_line {
            let (_, measured_h) = measure_multiline_text(
                &self.text,
                self.rect.width.max(16) as f32,
                self.font_px,
                false,
            );
            self.rect.y + ((self.rect.height as i32 - measured_h).max(0) / 2)
        } else {
            self.rect.y
        }
    }
}

/// 严格约束在选区 / 图像边界内的原位无边框译文布局（支持超出部分内部滚动）。
#[derive(Debug, Clone)]
pub(crate) struct TransCanvasLayout {
    /// 外部硬裁剪边界（截图浮层为 `selection` 全局坐标，独立窗口为 `(0, 0, frame_w, frame_h)`）。
    pub rect: PhysicalRect,
    /// 按原图位置就地排版的全部无边框译文块（未滚动坐标空间）。
    pub blocks: Vec<TransBlockLayout>,
    /// 全部译文拼接文本（未选字时复制全文）。
    pub full_text: String,
    /// 向下滚动露出原图底边以下时的过渡填充背景色。
    pub ext_bg_color: Rgba,
    /// 右侧滚动条滑块颜色。
    pub scrollbar_color: Rgba,
    /// 完整内容高度（`>= rect.height`）。
    pub content_height: i32,
    /// 最大纵向滚动偏移（`0` 表示无需滚动）。
    pub max_scroll_y: i32,
}

impl TransCanvasLayout {
    /// 按原图 OCR 行位置构建严格受限于 `selection` 的无边框译文布局。
    pub(crate) fn build(
        selection: PhysicalRect,
        line_bounds: &[PhysicalRect],
        line_translations: &[String],
        full_translated: &str,
        snapshot: Option<&CapturedFrame>,
        scale: f32,
    ) -> Option<Self> {
        let trimmed_full = full_translated.trim();
        if trimmed_full.is_empty() || selection.width == 0 || selection.height == 0 {
            return None;
        }
        let s = scale.clamp(1.0, 3.0);
        let pad_x = (4.0 * s).round().max(2.0) as i32;
        let pad_y = (3.0 * s).round().max(2.0) as i32;
        let gap = (4.0 * s).round().max(3.0) as i32;
        let scrollbar_reserve = (8.0 * s).round().max(6.0) as i32;

        let has_line_boxes = line_bounds.iter().any(|b| b.width > 0 && b.height > 0);
        let raw_items: Vec<(PhysicalRect, String)> =
            if has_line_boxes && line_translations.len() == line_bounds.len() {
                line_bounds
                    .iter()
                    .zip(line_translations)
                    .filter_map(|(&b, t)| {
                        let txt = t.trim();
                        if b.width == 0 || b.height == 0 || txt.is_empty() {
                            return None;
                        }
                        let clamped = b.intersect(&selection)?;
                        Some((clamped, txt.to_string()))
                    })
                    .collect()
            } else {
                let union = union_line_bounds(line_bounds)
                    .and_then(|u| u.intersect(&selection))
                    .unwrap_or(selection);
                vec![(union, trimmed_full.to_string())]
            };

        if raw_items.is_empty() {
            return None;
        }

        let right_limit = (selection.right() - scrollbar_reserve).max(selection.x + 24);
        let mut blocks = Vec::with_capacity(raw_items.len());

        for (idx, (orig, text)) in raw_items.iter().enumerate() {
            let base_font = ((orig.height as f32) * 0.72).clamp(11.0 * s, 22.0 * s);
            let min_font = (base_font * 0.80).max(10.5 * s);

            // 同行右侧若有其他识别块，限制在相邻块左侧，保留原图多列排版格式。
            let mut max_right = right_limit;
            for (j, (other, _)) in raw_items.iter().enumerate() {
                if j == idx {
                    continue;
                }
                let overlap_y = (orig.bottom().min(other.bottom()) - orig.y.max(other.y)).max(0);
                let min_h = orig.height.min(other.height).max(1) as i32;
                if overlap_y * 100 >= min_h * 40 && other.x >= orig.x {
                    let candidate = other.x - gap;
                    if candidate > orig.x + 24 {
                        max_right = max_right.min(candidate);
                    }
                }
            }
            let x = orig.x.clamp(selection.x + pad_x, right_limit - 16);
            let avail_w = (max_right - x).max(24);
            let orig_w = (orig.width as i32).min(avail_w).max(24);
            let orig_h = (orig.height as i32).max((base_font * 1.25).ceil() as i32);

            let (chosen_w, chosen_h, chosen_font, single_line) =
                fit_block_in_width(text, orig_w, orig_h, avail_w, base_font, min_font);

            let erase_rect =
                PhysicalRect::new(orig.x - 2, orig.y - 2, orig.width + 4, orig.height + 4)
                    .intersect(&selection)
                    .unwrap_or(*orig);

            let (bg_color, fg_color) = sample_local_colors(snapshot, *orig);

            blocks.push(TransBlockLayout {
                erase_rect,
                rect: PhysicalRect::new(
                    x,
                    orig.y,
                    chosen_w.max(16) as u32,
                    chosen_h.max(14) as u32,
                ),
                text: text.clone(),
                font_px: chosen_font,
                bg_color,
                fg_color,
                single_line,
            });
        }

        // 仅在纵向发生重叠时向下顺次微推，未重叠的行严格保持原始 y 坐标与行间距。
        blocks.sort_by(|a, b| {
            a.rect
                .y
                .cmp(&b.rect.y)
                .then_with(|| a.rect.x.cmp(&b.rect.x))
        });
        for i in 1..blocks.len() {
            let cur = blocks[i].rect;
            let mut target_y = cur.y;
            for prev in &blocks[..i] {
                let p = prev.rect;
                let horiz_overlap = cur.x < p.right() + 2 && cur.right() + 2 > p.x;
                if horiz_overlap && target_y < p.bottom() + gap {
                    target_y = p.bottom() + gap;
                }
            }
            blocks[i].rect.y = target_y;
        }

        let max_bottom = blocks
            .iter()
            .map(|b| b.rect.bottom() + pad_y)
            .max()
            .unwrap_or(selection.bottom());
        let content_height = (max_bottom - selection.y).max(selection.height as i32);
        let max_scroll_y = (content_height - selection.height as i32).max(0);

        let (ext_bg_color, scrollbar_color) =
            sample_canvas_chrome_colors(snapshot, selection, &blocks);

        Some(Self {
            rect: selection,
            blocks,
            full_text: trimmed_full.to_string(),
            ext_bg_color,
            scrollbar_color,
            content_height,
            max_scroll_y,
        })
    }

    /// 选区裁剪视口（用于严格裁剪文字、选区高亮条与竖直光标）。
    pub(crate) fn inner_rect(&self) -> PhysicalRect {
        self.rect
    }

    #[inline]
    pub(crate) fn clamp_scroll(&self, scroll_y: i32) -> i32 {
        scroll_y.clamp(0, self.max_scroll_y)
    }

    /// 返回当前滚动位置对应的右侧纤细滚动条滑块矩形（无需滚动时返回 `None`）。
    pub(crate) fn scrollbar_thumb(&self, scroll_y: i32, scale: f32) -> Option<PhysicalRect> {
        if self.max_scroll_y <= 0 {
            return None;
        }
        let s = scale.clamp(1.0, 3.0);
        let track_pad = (4.0 * s).round().max(2.0) as i32;
        let track_h = (self.rect.height as i32 - track_pad * 2).max(12);
        let ratio = (self.rect.height as f32 / self.content_height.max(1) as f32).clamp(0.08, 1.0);
        let thumb_h = ((track_h as f32 * ratio).round() as i32)
            .max((18.0 * s).round() as i32)
            .min(track_h);
        let t = (self.clamp_scroll(scroll_y) as f32 / self.max_scroll_y as f32).clamp(0.0, 1.0);
        let thumb_y = self.rect.y + track_pad + ((track_h - thumb_h) as f32 * t).round() as i32;
        let thumb_w = (3.5 * s).round().max(3.0) as u32;
        let thumb_x = self.rect.right() - thumb_w as i32 - (2.0 * s).round().max(2.0) as i32;
        Some(PhysicalRect::new(thumb_x, thumb_y, thumb_w, thumb_h as u32))
    }

    /// 在 `Surface` 上绘制原位无边框译文（保留原图其余区域，严格裁剪在 `self.rect` 内并支持滚动）。
    pub(crate) fn draw_on_surface(
        &self,
        surface: &mut Surface<'_>,
        snapshot: Option<&CapturedFrame>,
        origin: PhysicalRect,
        scroll_y: i32,
        scale: f32,
        show_scrollbar: bool,
    ) {
        let Some(vis_clip) = self.rect.intersect(&origin) else {
            return;
        };
        let clamped = self.clamp_scroll(scroll_y);

        // 当向下滚动时，同步将选区内的原图底图向上平移，底边以下露出区域用底色自然衔接。
        if clamped > 0 {
            blit_scrolled_base(
                surface,
                snapshot,
                self.rect,
                vis_clip,
                origin,
                clamped,
                self.ext_bg_color,
            );
        }

        // 第一遍：按每个识别行原位置无痕擦除原图文字（纯色无缝填充，零边框）。
        for blk in &self.blocks {
            let shifted_erase = blk.erase_rect.translated(0, -clamped);
            if let Some(vis) = shifted_erase.intersect(&vis_clip) {
                surface.fill_rect(
                    vis.x - origin.x,
                    vis.y - origin.y,
                    vis.width as i32,
                    vis.height as i32,
                    blk.bg_color,
                );
            }
        }

        // 第二遍：在每个译文块的实际位置铺设无边框局部底色并绘制严格裁剪的译文。
        for blk in &self.blocks {
            let shifted_rect = blk.rect.translated(0, -clamped);
            let Some(vis) = shifted_rect.intersect(&vis_clip) else {
                continue;
            };
            surface.fill_rect(
                vis.x - origin.x,
                vis.y - origin.y,
                vis.width as i32,
                vis.height as i32,
                blk.bg_color,
            );
            let text_y = blk.text_origin_y() - clamped;
            let layout_rect = PhysicalRect::new(
                blk.rect.x - origin.x,
                text_y - origin.y,
                blk.rect.width.max(16),
                blk.rect.height.max(12),
            );
            let clip_rect =
                PhysicalRect::new(vis.x - origin.x, vis.y - origin.y, vis.width, vis.height);
            let (buf_w, buf_h) = (surface.width(), surface.height());
            draw_multiline_text_bgra_clipped(
                surface.pixels_mut(),
                buf_w,
                buf_h,
                layout_rect,
                clip_rect,
                &blk.text,
                blk.font_px,
                false,
                blk.fg_color,
            );
        }

        if show_scrollbar {
            if let Some(thumb) = self.scrollbar_thumb(clamped, scale) {
                if let Some(vis_thumb) = thumb.intersect(&origin) {
                    let tlr = PhysicalRect::new(
                        vis_thumb.x - origin.x,
                        vis_thumb.y - origin.y,
                        vis_thumb.width,
                        vis_thumb.height,
                    );
                    surface.fill_rounded_rect(tlr, tlr.width as f32 * 0.5, self.scrollbar_color);
                }
            }
        }
    }

    /// 渲染完整高度的原位无边框译文帧（保留原图，供独立 `TranslateWindow` 在原图框内 `ScrollView` 滚动）。
    pub(crate) fn render_full_image(&self, base_frame: &CapturedFrame) -> CapturedFrame {
        let out_w = self.rect.width.max(1);
        let out_h = self.content_height.max(self.rect.height as i32).max(1) as u32;
        let mut bgra = vec![0u8; out_w as usize * out_h as usize * 4];
        for px in bgra.as_chunks_mut::<4>().0 {
            px[0] = self.ext_bg_color.b;
            px[1] = self.ext_bg_color.g;
            px[2] = self.ext_bg_color.r;
            px[3] = 0xFF;
        }
        // 将原图像素拷贝到顶部区域，保持原图界面与排版结构。
        let copy_w = (base_frame.width().min(out_w)) as usize;
        let copy_h = (base_frame.height().min(out_h)) as usize;
        let src_stride = base_frame.width() as usize * 4;
        let dst_stride = out_w as usize * 4;
        let row_bytes = copy_w * 4;
        for row in 0..copy_h {
            let s0 = row * src_stride;
            let d0 = row * dst_stride;
            if s0 + row_bytes <= base_frame.bgra.len() && d0 + row_bytes <= bgra.len() {
                bgra[d0..d0 + row_bytes].copy_from_slice(&base_frame.bgra[s0..s0 + row_bytes]);
            }
        }

        let full_bounds = PhysicalRect::new(self.rect.x, self.rect.y, out_w, out_h);
        let mut surface = Surface::new(out_w as usize, out_h as usize, &mut bgra);
        for blk in &self.blocks {
            if let Some(vis) = blk.erase_rect.intersect(&full_bounds) {
                surface.fill_rect(
                    vis.x - full_bounds.x,
                    vis.y - full_bounds.y,
                    vis.width as i32,
                    vis.height as i32,
                    blk.bg_color,
                );
            }
        }
        for blk in &self.blocks {
            let Some(vis) = blk.rect.intersect(&full_bounds) else {
                continue;
            };
            surface.fill_rect(
                vis.x - full_bounds.x,
                vis.y - full_bounds.y,
                vis.width as i32,
                vis.height as i32,
                blk.bg_color,
            );
            let layout_rect = PhysicalRect::new(
                blk.rect.x - full_bounds.x,
                blk.text_origin_y() - full_bounds.y,
                blk.rect.width.max(16),
                blk.rect.height.max(12),
            );
            let clip_rect = PhysicalRect::new(
                vis.x - full_bounds.x,
                vis.y - full_bounds.y,
                vis.width,
                vis.height,
            );
            let (buf_w, buf_h) = (surface.width(), surface.height());
            draw_multiline_text_bgra_clipped(
                surface.pixels_mut(),
                buf_w,
                buf_h,
                layout_rect,
                clip_rect,
                &blk.text,
                blk.font_px,
                false,
                blk.fg_color,
            );
        }

        CapturedFrame {
            bounds: PhysicalRect::new(0, 0, out_w, out_h),
            bgra,
        }
    }

    /// 将当前可见滚动窗口内的原位译文合成到原图帧上（严格保持原图尺寸，绝不向外扩张）。
    pub(crate) fn composite_onto_frame(
        &self,
        base_frame: &CapturedFrame,
        scroll_y: i32,
        scale: f32,
    ) -> CapturedFrame {
        let mut out = base_frame.clone();
        let w = out.width() as usize;
        let h = out.height() as usize;
        if w == 0 || h == 0 {
            return out;
        }
        let bounds = out.bounds;
        let mut surface = Surface::new(w, h, &mut out.bgra);
        self.draw_on_surface(
            &mut surface,
            Some(base_frame),
            bounds,
            scroll_y,
            scale,
            false,
        );
        out
    }
}

/// 向下滚动时同步搬移选区内的原始截图底图，底部超出原图高度的条带以背景色自然衔接。
fn blit_scrolled_base(
    surface: &mut Surface<'_>,
    snapshot: Option<&CapturedFrame>,
    sel: PhysicalRect,
    vis_clip: PhysicalRect,
    origin: PhysicalRect,
    scroll_y: i32,
    ext_bg: Rgba,
) {
    let dst_x0 = vis_clip.x - origin.x;
    let dst_y0 = vis_clip.y - origin.y;
    surface.fill_rect(
        dst_x0,
        dst_y0,
        vis_clip.width as i32,
        vis_clip.height as i32,
        ext_bg,
    );
    let Some(frame) = snapshot else {
        return;
    };
    let fw = frame.width() as i32;
    let fh = frame.height() as i32;
    if fw <= 0 || fh <= 0 {
        return;
    }
    let buf_w = surface.width() as i32;
    let buf_h = surface.height() as i32;
    let dst_bgra = surface.pixels_mut();
    for gy in vis_clip.y..vis_clip.bottom() {
        let src_gy = gy + scroll_y;
        if src_gy < sel.y || src_gy >= sel.bottom() {
            continue;
        }
        let sy = src_gy - frame.bounds.y;
        let dy = gy - origin.y;
        if sy < 0 || sy >= fh || dy < 0 || dy >= buf_h {
            continue;
        }
        let gx0 = vis_clip.x.max(frame.bounds.x).max(origin.x);
        let gx1 = vis_clip
            .right()
            .min(frame.bounds.right())
            .min(origin.x + buf_w);
        if gx1 <= gx0 {
            continue;
        }
        let sx0 = (gx0 - frame.bounds.x) as usize;
        let dx0 = (gx0 - origin.x) as usize;
        let bytes = (gx1 - gx0) as usize * 4;
        let s_off = (sy as usize * fw as usize + sx0) * 4;
        let d_off = (dy as usize * buf_w as usize + dx0) * 4;
        if s_off + bytes <= frame.bgra.len() && d_off + bytes <= dst_bgra.len() {
            dst_bgra[d_off..d_off + bytes].copy_from_slice(&frame.bgra[s_off..s_off + bytes]);
        }
    }
}

/// 在严格不超过 `avail_w` 的前提下排版单块译文：优先单行，超宽则温和缩字号或自动换行展开高度。
fn fit_block_in_width(
    text: &str,
    orig_w: i32,
    orig_h: i32,
    avail_w: i32,
    base_font: f32,
    min_font: f32,
) -> (i32, i32, f32, bool) {
    if !text.contains('\n') {
        let (nat_w, nat_h) = measure_multiline_text(text, 8192.0, base_font, false);
        if nat_w <= orig_w {
            return (orig_w, orig_h.max(nat_h), base_font, true);
        }
        if nat_w <= avail_w {
            return (nat_w.max(orig_w), orig_h.max(nat_h), base_font, true);
        }
        let (min_w, min_h) = measure_multiline_text(text, 8192.0, min_font, false);
        if min_w <= avail_w {
            let ratio = avail_w as f32 / nat_w.max(1) as f32;
            let fitted = (base_font * ratio).clamp(min_font, base_font);
            let (fw, fh) = measure_multiline_text(text, 8192.0, fitted, false);
            if fw <= avail_w {
                return (fw.max(orig_w), orig_h.max(fh), fitted, true);
            }
            return (min_w.max(orig_w), orig_h.max(min_h), min_font, true);
        }
    }

    let wrap_font = (base_font * 0.92).clamp(min_font, base_font);
    let (wrapped_w, _) = measure_multiline_text(text, avail_w as f32, wrap_font, false);
    let box_w = wrapped_w.max(orig_w).min(avail_w.max(orig_w));
    let (_, final_h) = measure_multiline_text(text, box_w.max(16) as f32, wrap_font, false);
    (box_w, (final_h + 2).max(orig_h), wrap_font, false)
}

fn union_line_bounds(line_bounds: &[PhysicalRect]) -> Option<PhysicalRect> {
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for b in line_bounds {
        if b.width > 0 && b.height > 0 {
            min_x = min_x.min(b.x);
            min_y = min_y.min(b.y);
            max_x = max_x.max(b.right());
            max_y = max_y.max(b.bottom());
        }
    }
    (min_x < max_x && min_y < max_y).then(|| {
        PhysicalRect::new(
            min_x,
            min_y,
            (max_x - min_x).max(1) as u32,
            (max_y - min_y).max(1) as u32,
        )
    })
}

/// 采样该文字行外圈像素的中位数 RGB 作为无缝擦除底色，并根据相对亮度自动挑选高对比度前景色。
fn sample_local_colors(
    snapshot: Option<&CapturedFrame>,
    global_rect: PhysicalRect,
) -> (Rgba, Rgba) {
    let fallback = (
        Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
        Rgba::new(0x0F, 0x17, 0x2A, 0xFF),
    );
    let Some(frame) = snapshot else {
        return fallback;
    };
    let fw = frame.width() as i32;
    let fh = frame.height() as i32;
    if fw <= 0 || fh <= 0 || frame.bgra.len() < (fw as usize * fh as usize * 4) {
        return fallback;
    }

    let rx0 = (global_rect.x - frame.bounds.x).clamp(0, fw - 1);
    let ry0 = (global_rect.y - frame.bounds.y).clamp(0, fh - 1);
    let rx1 = (global_rect.right() - frame.bounds.x - 1).clamp(rx0, fw - 1);
    let ry1 = (global_rect.bottom() - frame.bounds.y - 1).clamp(ry0, fh - 1);

    let top_y = (ry0 - 1).max(0);
    let bot_y = (ry1 + 1).min(fh - 1);
    let left_x = (rx0 - 1).max(0);
    let right_x = (rx1 + 1).min(fw - 1);

    let mut rs = Vec::with_capacity(28);
    let mut gs = Vec::with_capacity(28);
    let mut bs = Vec::with_capacity(28);

    let mut push_px = |px: i32, py: i32| {
        let idx = (py as usize * fw as usize + px as usize) * 4;
        if idx + 3 < frame.bgra.len() {
            bs.push(frame.bgra[idx]);
            gs.push(frame.bgra[idx + 1]);
            rs.push(frame.bgra[idx + 2]);
        }
    };

    let steps = 8;
    for s in 0..=steps {
        let x = rx0 + ((rx1 - rx0) * s) / steps;
        push_px(x, top_y);
        push_px(x, bot_y);
    }
    for s in 1..4 {
        let y = ry0 + ((ry1 - ry0) * s) / 4;
        push_px(left_x, y);
        push_px(right_x, y);
    }

    if rs.is_empty() {
        return fallback;
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let mid = rs.len() / 2;
    let (r, g, b) = (rs[mid], gs[mid], bs[mid]);
    let luma = 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
    let fg = if luma < 140.0 {
        Rgba::new(0xF1, 0xF5, 0xF9, 0xFF)
    } else {
        Rgba::new(0x0F, 0x17, 0x2A, 0xFF)
    };
    (Rgba::new(r, g, b, 0xFF), fg)
}

fn sample_canvas_chrome_colors(
    snapshot: Option<&CapturedFrame>,
    selection: PhysicalRect,
    blocks: &[TransBlockLayout],
) -> (Rgba, Rgba) {
    let ext_bg = blocks
        .last()
        .map(|b| b.bg_color)
        .unwrap_or_else(|| sample_local_colors(snapshot, selection).0);
    let luma =
        0.2126 * f32::from(ext_bg.r) + 0.7152 * f32::from(ext_bg.g) + 0.0722 * f32::from(ext_bg.b);
    let scrollbar = if luma < 140.0 {
        Rgba::new(0xFF, 0xFF, 0xFF, 0x58)
    } else {
        Rgba::new(0x0F, 0x17, 0x2A, 0x48)
    };
    (ext_bg, scrollbar)
}
