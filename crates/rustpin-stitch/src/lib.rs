use rustpin_core::{CapturedFrame, PhysicalRect};

/// 单次追加帧的拼接结果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StitchUpdate {
    /// 画面未发生明显滚动
    Unchanged,
    /// 成功拼接新增行
    Appended { added_rows: u32, total_height: u32 },
    /// 滚动幅度过大或无重叠区域，无法可靠拼接
    NoOverlap,
    /// 帧尺寸与初始选区不一致
    SizeMismatch,
}

/// 纵向长截图拼接引擎
///
/// 支持自动忽略固定顶栏/底栏与右侧滚动条，通过粗到精的行特征匹配定位垂直偏移量，
/// 并在接缝处执行轻量羽化融合。
pub struct ScrollStitcher {
    width: u32,
    frame_height: u32,
    /// 拼接主体（不含固定底栏）
    body: Vec<u8>,
    body_height: u32,
    /// 最近一帧检测到的固定底栏高度与像素
    footer_height: u32,
    footer: Vec<u8>,
    /// 上一帧原始像素，用于与下一帧比对
    last_frame: Vec<u8>,
    /// 已成功拼接的帧数
    stitched_frames: usize,
}

impl ScrollStitcher {
    pub fn new(first_frame: &CapturedFrame) -> Self {
        let width = first_frame.width();
        let frame_height = first_frame.height();
        Self {
            width,
            frame_height,
            body: first_frame.bgra.clone(),
            body_height: frame_height,
            footer_height: 0,
            footer: Vec::new(),
            last_frame: first_frame.bgra.clone(),
            stitched_frames: 1,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn frame_height(&self) -> u32 {
        self.frame_height
    }

    pub fn total_height(&self) -> u32 {
        self.body_height + self.footer_height
    }

    pub fn stitched_frames(&self) -> usize {
        self.stitched_frames
    }

    /// 传入新一帧画面，尝试向底部无缝拼接
    pub fn add_frame(&mut self, frame: &CapturedFrame) -> StitchUpdate {
        if frame.width() != self.width || frame.height() != self.frame_height {
            return StitchUpdate::SizeMismatch;
        }
        let w = self.width as usize;
        let h = self.frame_height as usize;
        if w < 16 || h < 16 {
            return StitchUpdate::NoOverlap;
        }

        // 避开最右侧可能的滚动条区域
        let x_start = (w / 20).min(12);
        let x_end = if w > 80 { w - 22 } else { w };

        // 1. 检测画面是否几乎静止
        if frame_mean_diff(&self.last_frame, &frame.bgra, w, h, x_start, x_end) < 1.5 {
            return StitchUpdate::Unchanged;
        }

        // 2. 动态识别固定顶栏与固定底栏（连续未变化的顶部/底部行）
        let max_static = h / 3;
        let static_top =
            detect_static_top(&self.last_frame, &frame.bgra, w, max_static, x_start, x_end);
        let static_bottom = detect_static_bottom(
            &self.last_frame,
            &frame.bgra,
            w,
            h,
            max_static,
            x_start,
            x_end,
        );

        let active_top = static_top;
        let active_bottom = h.saturating_sub(static_bottom);
        if active_bottom <= active_top + 12 {
            return StitchUpdate::Unchanged;
        }
        let active_h = active_bottom - active_top;

        // 3. 计算零偏移误差并与向下滚动候选偏移比对，避免页面静止/触底或光标闪烁时误判继续向下扩大
        let zero_shift_score = overlap_score(
            &self.last_frame,
            &frame.bgra,
            w,
            active_top,
            0,
            active_h,
            x_start,
            x_end,
            2,
            24,
        );
        if zero_shift_score < 1.5 {
            return StitchUpdate::Unchanged;
        }

        let min_dy = 4usize;
        let max_dy = (active_h * 85 / 100).max(min_dy);
        let Some(dy) = find_best_vertical_offset(
            &self.last_frame,
            &frame.bgra,
            w,
            active_top,
            active_bottom,
            x_start,
            x_end,
            min_dy,
            max_dy,
            zero_shift_score,
        ) else {
            return StitchUpdate::Unchanged;
        };

        // 4. 若之前未剥离固定底栏，而本帧检测到固定底栏，则从 body 末尾剥离出来单独维护
        let row_bytes = w * 4;
        if self.footer_height == 0 && static_bottom > 0 && self.body_height as usize > static_bottom
        {
            let keep_rows = self.body_height as usize - static_bottom;
            self.footer = self.body[keep_rows * row_bytes..].to_vec();
            self.body.truncate(keep_rows * row_bytes);
            self.body_height = keep_rows as u32;
            self.footer_height = static_bottom as u32;
        }

        // 5. 将新露出的底部行追加到 body，并在接缝处做 4 行羽化融合
        let new_start_row = active_bottom - dy;
        let seam_blend_rows = 4usize
            .min(new_start_row.saturating_sub(active_top))
            .min(self.body_height as usize);
        if seam_blend_rows > 0 {
            let body_seam_start = (self.body_height as usize - seam_blend_rows) * row_bytes;
            let frame_seam_start = (new_start_row - seam_blend_rows) * row_bytes;
            for r in 0..seam_blend_rows {
                let alpha = (r + 1) as f32 / (seam_blend_rows + 1) as f32;
                let inv = 1.0 - alpha;
                let b_off = body_seam_start + r * row_bytes;
                let f_off = frame_seam_start + r * row_bytes;
                for i in 0..row_bytes {
                    let v =
                        self.body[b_off + i] as f32 * inv + frame.bgra[f_off + i] as f32 * alpha;
                    self.body[b_off + i] = v.round().clamp(0.0, 255.0) as u8;
                }
            }
        }

        let append_slice = &frame.bgra[new_start_row * row_bytes..active_bottom * row_bytes];
        self.body.extend_from_slice(append_slice);
        self.body_height += dy as u32;

        // 更新固定底栏为最新帧的底栏
        if self.footer_height > 0 {
            let fh = (self.footer_height as usize).min(h);
            self.footer.clear();
            self.footer
                .extend_from_slice(&frame.bgra[(h - fh) * row_bytes..h * row_bytes]);
        }

        self.last_frame.copy_from_slice(&frame.bgra);
        self.stitched_frames += 1;

        StitchUpdate::Appended {
            added_rows: dy as u32,
            total_height: self.total_height(),
        }
    }

    /// 导出当前拼接结果快照（不消耗拼接器）
    pub fn snapshot(&self) -> CapturedFrame {
        let mut bgra = Vec::with_capacity(self.body.len() + self.footer.len());
        bgra.extend_from_slice(&self.body);
        bgra.extend_from_slice(&self.footer);
        CapturedFrame {
            bounds: PhysicalRect::new(0, 0, self.width, self.total_height()),
            bgra,
        }
    }

    /// 按行号读取当前长图中的一行 BGRA 像素（零拷贝，供实时缩略图预览采样）。
    fn row_slice(&self, y: usize) -> Option<&[u8]> {
        let row_bytes = self.width as usize * 4;
        let bh = self.body_height as usize;
        if y < bh {
            self.body.get(y * row_bytes..(y + 1) * row_bytes)
        } else {
            let fy = y - bh;
            if fy < self.footer_height as usize {
                self.footer.get(fy * row_bytes..(fy + 1) * row_bytes)
            } else {
                None
            }
        }
    }

    /// 将当前拼接长图的指定纵向视口高质量降采样写入目标 BGRA 缓冲区（用于侧边实时缩略图）。
    #[allow(clippy::too_many_arguments)]
    pub fn render_preview_into(
        &self,
        dst: &mut [u8],
        dst_stride_px: usize,
        dst_x: usize,
        dst_y: usize,
        dst_w: usize,
        dst_h: usize,
        src_y_start: usize,
        src_h: usize,
    ) {
        let src_w = self.width as usize;
        let total_h = self.total_height() as usize;
        if src_w == 0 || total_h == 0 || dst_w == 0 || dst_h == 0 || src_h == 0 {
            return;
        }
        let clamped_start = src_y_start.min(total_h.saturating_sub(1));
        let clamped_h = src_h.min(total_h - clamped_start).max(1);

        for py in 0..dst_h {
            let sy0 = clamped_start + (py * clamped_h) / dst_h;
            let sy1 = (clamped_start + ((py + 1) * clamped_h) / dst_h).min(total_h);
            let sy_mid = ((sy0 + sy1) / 2).min(total_h - 1);

            let Some(row0) = self.row_slice(sy0) else {
                continue;
            };
            let row1 = self.row_slice(sy_mid).unwrap_or(row0);

            let dst_row_off = (dst_y + py) * dst_stride_px * 4;
            for px in 0..dst_w {
                let sx0 = (px * src_w) / dst_w;
                let sx1 = (((px + 1) * src_w) / dst_w)
                    .saturating_sub(1)
                    .max(sx0)
                    .min(src_w - 1);

                let a = sx0 * 4;
                let b = sx1 * 4;
                let out = dst_row_off + (dst_x + px) * 4;
                if out + 4 <= dst.len() {
                    dst[out] = ((row0[a] as u16 + row0[b] as u16 + row1[a] as u16 + row1[b] as u16)
                        / 4) as u8;
                    dst[out + 1] = ((row0[a + 1] as u16
                        + row0[b + 1] as u16
                        + row1[a + 1] as u16
                        + row1[b + 1] as u16)
                        / 4) as u8;
                    dst[out + 2] = ((row0[a + 2] as u16
                        + row0[b + 2] as u16
                        + row1[a + 2] as u16
                        + row1[b + 2] as u16)
                        / 4) as u8;
                    dst[out + 3] = 255;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn row_mean_diff(
    a: &[u8],
    b: &[u8],
    w: usize,
    row_a: usize,
    row_b: usize,
    x0: usize,
    x1: usize,
    step: usize,
) -> f32 {
    let off_a = row_a * w * 4;
    let off_b = row_b * w * 4;
    let mut sum = 0u64;
    let mut count = 0u64;
    let mut x = x0;
    while x < x1 {
        let pa = off_a + x * 4;
        let pb = off_b + x * 4;
        sum += (a[pa] as i32 - b[pb] as i32).unsigned_abs() as u64;
        sum += (a[pa + 1] as i32 - b[pb + 1] as i32).unsigned_abs() as u64;
        sum += (a[pa + 2] as i32 - b[pb + 2] as i32).unsigned_abs() as u64;
        count += 3;
        x += step;
    }
    if count == 0 {
        0.0
    } else {
        sum as f32 / count as f32
    }
}

fn frame_mean_diff(a: &[u8], b: &[u8], w: usize, h: usize, x0: usize, x1: usize) -> f32 {
    let mut sum = 0.0f32;
    let mut rows = 0u32;
    for y in (0..h).step_by(4) {
        sum += row_mean_diff(a, b, w, y, y, x0, x1, 4);
        rows += 1;
    }
    if rows == 0 {
        0.0
    } else {
        sum / rows as f32
    }
}

fn detect_static_top(a: &[u8], b: &[u8], w: usize, max_rows: usize, x0: usize, x1: usize) -> usize {
    let mut top = 0;
    while top < max_rows && row_mean_diff(a, b, w, top, top, x0, x1, 2) < 1.2 {
        top += 1;
    }
    top
}

fn detect_static_bottom(
    a: &[u8],
    b: &[u8],
    w: usize,
    h: usize,
    max_rows: usize,
    x0: usize,
    x1: usize,
) -> usize {
    let mut bottom = 0;
    while bottom < max_rows {
        let y = h - 1 - bottom;
        if row_mean_diff(a, b, w, y, y, x0, x1, 2) < 1.2 {
            bottom += 1;
        } else {
            break;
        }
    }
    bottom
}

#[allow(clippy::too_many_arguments)]
fn find_best_vertical_offset(
    prev: &[u8],
    curr: &[u8],
    w: usize,
    active_top: usize,
    active_bottom: usize,
    x0: usize,
    x1: usize,
    min_dy: usize,
    max_dy: usize,
    zero_shift_score: f32,
) -> Option<usize> {
    let active_h = active_bottom - active_top;
    // 粗搜索：步长 2 行，采样 16 条重叠行
    let mut best_dy = None;
    let mut best_score = f32::MAX;

    for dy in (min_dy..=max_dy).step_by(2) {
        let overlap = active_h.saturating_sub(dy);
        if overlap < 12 {
            continue;
        }
        let score = overlap_score(prev, curr, w, active_top, dy, overlap, x0, x1, 4, 16);
        if score < best_score {
            best_score = score;
            best_dy = Some(dy);
        }
    }

    let coarse_dy = best_dy?;

    // 精搜索：在 coarse_dy ± 3 范围内逐行校验
    let lo = coarse_dy.saturating_sub(3).max(min_dy);
    let hi = (coarse_dy + 3).min(max_dy);
    let mut refined_dy = coarse_dy;
    let mut refined_score = f32::MAX;

    for dy in lo..=hi {
        let overlap = active_h.saturating_sub(dy);
        if overlap < 12 {
            continue;
        }
        let score = overlap_score(prev, curr, w, active_top, dy, overlap, x0, x1, 2, 24);
        if score < refined_score {
            refined_score = score;
            refined_dy = dy;
        }
    }

    // 必须同时满足绝对误差够小，且显著优于零偏移（dy = 0），防止触底/纯色/闪烁光标误扩
    if refined_score < 12.0 && refined_score * 1.4 + 1.2 < zero_shift_score {
        Some(refined_dy)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn overlap_score(
    prev: &[u8],
    curr: &[u8],
    w: usize,
    active_top: usize,
    dy: usize,
    overlap: usize,
    x0: usize,
    x1: usize,
    x_step: usize,
    sample_rows: usize,
) -> f32 {
    let stride = (overlap / sample_rows).max(1);
    let mut sum = 0.0f32;
    let mut count = 0u32;
    let mut r = 0;
    while r < overlap {
        sum += row_mean_diff(
            prev,
            curr,
            w,
            active_top + dy + r,
            active_top + r,
            x0,
            x1,
            x_step,
        );
        count += 1;
        r += stride;
    }
    if count == 0 {
        f32::MAX
    } else {
        sum / count as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_synthetic_page(w: u32, h: u32) -> Vec<u8> {
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                // 非周期纹理，确保偏移唯一可辨识
                let stripe = ((y * 7 + (y * y / 19)) % 251) as u8;
                let wave = ((x * 3 + y * 5) % 239) as u8;
                bgra[idx] = stripe;
                bgra[idx + 1] = wave;
                bgra[idx + 2] = ((y * 11 + x) % 241) as u8;
                bgra[idx + 3] = 255;
            }
        }
        bgra
    }

    fn crop_window(page: &[u8], w: u32, y_offset: u32, win_h: u32) -> CapturedFrame {
        let row_bytes = (w * 4) as usize;
        let start = y_offset as usize * row_bytes;
        let end = (y_offset + win_h) as usize * row_bytes;
        CapturedFrame {
            bounds: PhysicalRect::new(0, 0, w, win_h),
            bgra: page[start..end].to_vec(),
        }
    }

    #[test]
    fn stitches_scrolling_frames_accurately() {
        let w = 120;
        let win_h = 100;
        let page = make_synthetic_page(w, 260);

        let f0 = crop_window(&page, w, 0, win_h);
        let f1 = crop_window(&page, w, 40, win_h);
        let f2 = crop_window(&page, w, 85, win_h);

        let mut stitcher = ScrollStitcher::new(&f0);
        assert_eq!(
            stitcher.add_frame(&f1),
            StitchUpdate::Appended {
                added_rows: 40,
                total_height: 140
            }
        );
        assert_eq!(
            stitcher.add_frame(&f2),
            StitchUpdate::Appended {
                added_rows: 45,
                total_height: 185
            }
        );

        let out = stitcher.snapshot();
        assert_eq!(out.width(), w);
        assert_eq!(out.height(), 185);
    }

    #[test]
    fn ignores_fixed_header_and_footer() {
        let w = 120;
        let win_h = 120;
        let header_h = 16u32;
        let footer_h = 16u32;
        let page = make_synthetic_page(w, 300);

        let make_frame = |scroll_y: u32| {
            let mut f = crop_window(&page, w, scroll_y, win_h);
            let row_bytes = (w * 4) as usize;
            // 固定顶栏（深灰）
            for y in 0..header_h as usize {
                for x in 0..w as usize {
                    let p = y * row_bytes + x * 4;
                    f.bgra[p..p + 4].copy_from_slice(&[40, 40, 40, 255]);
                }
            }
            // 固定底栏（浅灰）
            for y in (win_h - footer_h) as usize..win_h as usize {
                for x in 0..w as usize {
                    let p = y * row_bytes + x * 4;
                    f.bgra[p..p + 4].copy_from_slice(&[220, 220, 220, 255]);
                }
            }
            f
        };

        let f0 = make_frame(0);
        let f1 = make_frame(30);

        let mut stitcher = ScrollStitcher::new(&f0);
        assert_eq!(
            stitcher.add_frame(&f1),
            StitchUpdate::Appended {
                added_rows: 30,
                total_height: 150
            }
        );
    }

    #[test]
    fn does_not_expand_when_static_with_local_blink() {
        let w = 120u32;
        let win_h = 100u32;
        let mut f0 = CapturedFrame {
            bounds: PhysicalRect::new(0, 0, w, win_h),
            bgra: vec![30u8; (w * win_h * 4) as usize],
        };
        // 模拟深色编辑器中几行稀疏代码文字
        for line in [15usize, 35, 55, 75] {
            for x in 16..80 {
                let p = (line * w as usize + x) * 4;
                f0.bgra[p..p + 4].copy_from_slice(&[210, 200, 190, 255]);
            }
        }

        // 模拟触底静止但局部光标/高亮区域发生小范围变化
        let mut f1 = f0.clone();
        for y in 40..52 {
            for x in 30..45 {
                let p = (y * w as usize + x) * 4;
                f1.bgra[p..p + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }

        let mut stitcher = ScrollStitcher::new(&f0);
        assert_eq!(stitcher.add_frame(&f1), StitchUpdate::Unchanged);
        assert_eq!(stitcher.total_height(), win_h);
    }
}
