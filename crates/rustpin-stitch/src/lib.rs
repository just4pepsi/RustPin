use rustpin_core::{CapturedFrame, PhysicalRect};

/// 长截图拼接方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StitchDirection {
    /// 纵向向下滚动拼接（默认）。
    Vertical,
    /// 横向向右滚动拼接。
    Horizontal,
}

impl StitchDirection {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Vertical => "纵向",
            Self::Horizontal => "横向",
        }
    }
}

/// 单次追加帧的拼接结果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StitchUpdate {
    /// 画面未发生明显滚动
    Unchanged,
    /// 成功拼接新增行（纵向为新增像素行数，横向为新增像素列数）
    Appended { added_rows: u32, total_height: u32 },
    /// 滚动幅度过大或无重叠区域，无法可靠拼接
    NoOverlap,
    /// 帧尺寸与初始选区不一致
    SizeMismatch,
}

/// 纵向 / 横向双模式长截图拼接引擎。
///
/// 横向模式在内部采用零重复转置坐标系：横向向右滚动等价于转置域中的纵向向下滚动，
/// 固定左侧栏/右侧栏自动复用固定顶栏/底栏剥离逻辑，底部横向滚动条自动复用右侧避让逻辑，
/// 导出快照与实时缩略图时再还原至真实宽高坐标。
pub struct ScrollStitcher {
    direction: StitchDirection,
    /// 原始单帧物理宽度
    src_frame_width: u32,
    /// 原始单帧物理高度
    src_frame_height: u32,
    /// 内部规范坐标系宽度（纵向 = 帧宽，横向 = 帧高）
    canonical_width: u32,
    /// 内部规范坐标系单帧长度（纵向 = 帧高，横向 = 帧宽）
    canonical_frame_len: u32,
    /// 拼接主体（不含固定尾栏）
    body: Vec<u8>,
    body_height: u32,
    /// 最近一帧检测到的固定尾栏长度与像素（纵向 = 固定底栏，横向 = 固定右侧栏）
    footer_height: u32,
    footer: Vec<u8>,
    /// 上一帧规范坐标系原始像素，用于与下一帧比对
    last_frame: Vec<u8>,
    /// 已成功拼接的帧数
    stitched_frames: usize,
}

impl ScrollStitcher {
    pub fn new(first_frame: &CapturedFrame) -> Self {
        Self::with_direction(first_frame, StitchDirection::Vertical)
    }

    pub fn with_direction(first_frame: &CapturedFrame, direction: StitchDirection) -> Self {
        let src_w = first_frame.width();
        let src_h = first_frame.height();
        let (canonical_width, canonical_frame_len, canonical) = match direction {
            StitchDirection::Vertical => (src_w, src_h, first_frame.bgra.clone()),
            StitchDirection::Horizontal => (
                src_h,
                src_w,
                transpose_bgra(&first_frame.bgra, src_w as usize, src_h as usize),
            ),
        };
        Self {
            direction,
            src_frame_width: src_w,
            src_frame_height: src_h,
            canonical_width,
            canonical_frame_len,
            body: canonical.clone(),
            body_height: canonical_frame_len,
            footer_height: 0,
            footer: Vec::new(),
            last_frame: canonical,
            stitched_frames: 1,
        }
    }

    pub fn direction(&self) -> StitchDirection {
        self.direction
    }

    pub fn frame_width(&self) -> u32 {
        self.src_frame_width
    }

    pub fn frame_height(&self) -> u32 {
        self.src_frame_height
    }

    /// 导出长图的真实总宽度（纵向为单帧宽度，横向为累计拼接总宽度）。
    pub fn total_width(&self) -> u32 {
        match self.direction {
            StitchDirection::Vertical => self.src_frame_width,
            StitchDirection::Horizontal => self.body_height + self.footer_height,
        }
    }

    /// 导出长图的真实总高度（纵向为累计拼接总高度，横向为单帧高度）。
    pub fn total_height(&self) -> u32 {
        match self.direction {
            StitchDirection::Vertical => self.body_height + self.footer_height,
            StitchDirection::Horizontal => self.src_frame_height,
        }
    }

    /// 兼容旧调用，等价于 [`Self::total_width`]。
    pub fn width(&self) -> u32 {
        self.total_width()
    }

    pub fn stitched_frames(&self) -> usize {
        self.stitched_frames
    }

    /// 传入新一帧画面，按当前方向（纵向向下 / 横向向右）尝试无缝拼接。
    pub fn add_frame(&mut self, frame: &CapturedFrame) -> StitchUpdate {
        if frame.width() != self.src_frame_width || frame.height() != self.src_frame_height {
            return StitchUpdate::SizeMismatch;
        }
        let transposed;
        let curr_bgra: &[u8] = match self.direction {
            StitchDirection::Vertical => &frame.bgra,
            StitchDirection::Horizontal => {
                transposed = transpose_bgra(
                    &frame.bgra,
                    self.src_frame_width as usize,
                    self.src_frame_height as usize,
                );
                &transposed
            }
        };
        self.add_canonical_frame(curr_bgra)
    }

    fn add_canonical_frame(&mut self, curr_bgra: &[u8]) -> StitchUpdate {
        let w = self.canonical_width as usize;
        let h = self.canonical_frame_len as usize;
        if w < 16 || h < 16 {
            return StitchUpdate::NoOverlap;
        }

        // 避开最右侧（纵向为右滚动条，横向为底部横向滚动条）区域
        let x_start = (w / 20).min(12);
        let x_end = if w > 80 { w - 22 } else { w };

        // 1. 检测画面是否几乎静止
        if frame_mean_diff(&self.last_frame, curr_bgra, w, h, x_start, x_end) < 1.5 {
            return StitchUpdate::Unchanged;
        }

        // 2. 动态识别固定头栏与固定尾栏（连续未变化的起始/末尾条带）
        let max_static = h / 3;
        let static_top =
            detect_static_top(&self.last_frame, curr_bgra, w, max_static, x_start, x_end);
        let static_bottom = detect_static_bottom(
            &self.last_frame,
            curr_bgra,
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

        // 3. 计算零偏移误差并与候选滚动偏移比对，避免页面静止/触底或光标闪烁时误判继续扩大
        let zero_shift_score = overlap_score(
            &self.last_frame,
            curr_bgra,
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
            curr_bgra,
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

        // 4. 若之前未剥离固定尾栏，而本帧检测到固定尾栏，则从 body 末尾剥离出来单独维护
        let row_bytes = w * 4;
        if self.footer_height == 0 && static_bottom > 0 && self.body_height as usize > static_bottom
        {
            let keep_rows = self.body_height as usize - static_bottom;
            self.footer = self.body[keep_rows * row_bytes..].to_vec();
            self.body.truncate(keep_rows * row_bytes);
            self.body_height = keep_rows as u32;
            self.footer_height = static_bottom as u32;
        }

        // 5. 将新露出的条带追加到 body，并在接缝处做 4px 羽化融合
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
                    let v = self.body[b_off + i] as f32 * inv + curr_bgra[f_off + i] as f32 * alpha;
                    self.body[b_off + i] = v.round().clamp(0.0, 255.0) as u8;
                }
            }
        }

        let append_slice = &curr_bgra[new_start_row * row_bytes..active_bottom * row_bytes];
        self.body.extend_from_slice(append_slice);
        self.body_height += dy as u32;

        // 更新固定尾栏为最新帧的尾栏
        if self.footer_height > 0 {
            let fh = (self.footer_height as usize).min(h);
            self.footer.clear();
            self.footer
                .extend_from_slice(&curr_bgra[(h - fh) * row_bytes..h * row_bytes]);
        }

        self.last_frame.copy_from_slice(curr_bgra);
        self.stitched_frames += 1;

        StitchUpdate::Appended {
            added_rows: dy as u32,
            total_height: self.body_height + self.footer_height,
        }
    }

    /// 导出当前拼接结果快照（不消耗拼接器，横向模式自动转置回真实宽高）。
    pub fn snapshot(&self) -> CapturedFrame {
        let canonical_len = self.body_height + self.footer_height;
        let mut canonical = Vec::with_capacity(self.body.len() + self.footer.len());
        canonical.extend_from_slice(&self.body);
        canonical.extend_from_slice(&self.footer);
        match self.direction {
            StitchDirection::Vertical => CapturedFrame {
                bounds: PhysicalRect::new(0, 0, self.canonical_width, canonical_len),
                bgra: canonical,
            },
            StitchDirection::Horizontal => {
                let bgra = transpose_bgra(
                    &canonical,
                    self.canonical_width as usize,
                    canonical_len as usize,
                );
                CapturedFrame {
                    bounds: PhysicalRect::new(0, 0, canonical_len, self.canonical_width),
                    bgra,
                }
            }
        }
    }

    /// 按规范行号读取当前长图中的一行 BGRA 像素（零拷贝，供实时缩略图预览采样）。
    fn row_slice(&self, y: usize) -> Option<&[u8]> {
        let row_bytes = self.canonical_width as usize * 4;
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

    /// 将当前拼接长图的指定滚动轴视口高质量降采样写入目标 BGRA 缓冲区（兼容纵向与横向缩略图）。
    ///
    /// - 纵向模式：`src_axis_start..src_axis_start + src_axis_len` 为源 Y 范围；
    /// - 横向模式：`src_axis_start..src_axis_start + src_axis_len` 为源 X 范围。
    #[allow(clippy::too_many_arguments)]
    pub fn render_preview_into(
        &self,
        dst: &mut [u8],
        dst_stride_px: usize,
        dst_x: usize,
        dst_y: usize,
        dst_w: usize,
        dst_h: usize,
        src_axis_start: usize,
        src_axis_len: usize,
    ) {
        let canonical_w = self.canonical_width as usize;
        let canonical_len = (self.body_height + self.footer_height) as usize;
        if canonical_w == 0 || canonical_len == 0 || dst_w == 0 || dst_h == 0 || src_axis_len == 0 {
            return;
        }
        let clamped_start = src_axis_start.min(canonical_len.saturating_sub(1));
        let clamped_len = src_axis_len.min(canonical_len - clamped_start).max(1);

        match self.direction {
            StitchDirection::Vertical => {
                for py in 0..dst_h {
                    let sy0 = clamped_start + (py * clamped_len) / dst_h;
                    let sy1 = (clamped_start + ((py + 1) * clamped_len) / dst_h).min(canonical_len);
                    let sy_mid = ((sy0 + sy1) / 2).min(canonical_len - 1);

                    let Some(row0) = self.row_slice(sy0) else {
                        continue;
                    };
                    let row1 = self.row_slice(sy_mid).unwrap_or(row0);

                    let dst_row_off = (dst_y + py) * dst_stride_px * 4;
                    for px in 0..dst_w {
                        let sx0 = (px * canonical_w) / dst_w;
                        let sx1 = (((px + 1) * canonical_w) / dst_w)
                            .saturating_sub(1)
                            .max(sx0)
                            .min(canonical_w - 1);

                        let a = sx0 * 4;
                        let b = sx1 * 4;
                        let out = dst_row_off + (dst_x + px) * 4;
                        if out + 4 <= dst.len() {
                            dst[out] = ((row0[a] as u16
                                + row0[b] as u16
                                + row1[a] as u16
                                + row1[b] as u16)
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
            StitchDirection::Horizontal => {
                // 在转置域中：规范行号 = 真实 X，规范列号 = 真实 Y。
                for px in 0..dst_w {
                    let sx0 = clamped_start + (px * clamped_len) / dst_w;
                    let sx1 = (clamped_start + ((px + 1) * clamped_len) / dst_w).min(canonical_len);
                    let sx_mid = ((sx0 + sx1) / 2).min(canonical_len - 1);

                    let Some(col0) = self.row_slice(sx0) else {
                        continue;
                    };
                    let col1 = self.row_slice(sx_mid).unwrap_or(col0);

                    for py in 0..dst_h {
                        let sy0 = (py * canonical_w) / dst_h;
                        let sy1 = (((py + 1) * canonical_w) / dst_h)
                            .saturating_sub(1)
                            .max(sy0)
                            .min(canonical_w - 1);

                        let a = sy0 * 4;
                        let b = sy1 * 4;
                        let out = ((dst_y + py) * dst_stride_px + (dst_x + px)) * 4;
                        if out + 4 <= dst.len() {
                            dst[out] = ((col0[a] as u16
                                + col0[b] as u16
                                + col1[a] as u16
                                + col1[b] as u16)
                                / 4) as u8;
                            dst[out + 1] = ((col0[a + 1] as u16
                                + col0[b + 1] as u16
                                + col1[a + 1] as u16
                                + col1[b + 1] as u16)
                                / 4) as u8;
                            dst[out + 2] = ((col0[a + 2] as u16
                                + col0[b + 2] as u16
                                + col1[a + 2] as u16
                                + col1[b + 2] as u16)
                                / 4) as u8;
                            dst[out + 3] = 255;
                        }
                    }
                }
            }
        }
    }
}

/// 将 `w × h` 的 32 位 BGRA 图像转置为 `h × w`（供横向长截图复用同一套纵向核心拼接管线）。
fn transpose_bgra(src: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut dst = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_row = y * w;
        for x in 0..w {
            let s = (src_row + x) * 4;
            let d = (x * h + y) * 4;
            dst[d..d + 4].copy_from_slice(&src[s..s + 4]);
        }
    }
    dst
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

    fn crop_horizontal_window(
        page: &[u8],
        page_w: u32,
        page_h: u32,
        x_offset: u32,
        win_w: u32,
    ) -> CapturedFrame {
        let mut bgra = vec![0u8; (win_w * page_h * 4) as usize];
        for y in 0..page_h as usize {
            let src_start = (y * page_w as usize + x_offset as usize) * 4;
            let dst_start = y * win_w as usize * 4;
            bgra[dst_start..dst_start + win_w as usize * 4]
                .copy_from_slice(&page[src_start..src_start + win_w as usize * 4]);
        }
        CapturedFrame {
            bounds: PhysicalRect::new(0, 0, win_w, page_h),
            bgra,
        }
    }

    #[test]
    fn stitches_horizontal_scrolling_frames_and_fixed_sidebars() {
        let page_w = 320u32;
        let h = 110u32;
        let win_w = 120u32;
        let page = make_synthetic_page(page_w, h);

        let f0 = crop_horizontal_window(&page, page_w, h, 0, win_w);
        let f1 = crop_horizontal_window(&page, page_w, h, 36, win_w);
        let f2 = crop_horizontal_window(&page, page_w, h, 78, win_w);

        let mut stitcher = ScrollStitcher::with_direction(&f0, StitchDirection::Horizontal);
        assert_eq!(stitcher.direction(), StitchDirection::Horizontal);
        assert_eq!(
            stitcher.add_frame(&f1),
            StitchUpdate::Appended {
                added_rows: 36,
                total_height: 156,
            }
        );
        assert_eq!(
            stitcher.add_frame(&f2),
            StitchUpdate::Appended {
                added_rows: 42,
                total_height: 198,
            }
        );

        let out = stitcher.snapshot();
        assert_eq!(out.width(), 198);
        assert_eq!(out.height(), h);
        assert_eq!(stitcher.total_width(), 198);
        assert_eq!(stitcher.total_height(), h);

        // 验证横向缩略图渲染无越界且填充非零可见像素
        let mut prev = vec![0u8; 80 * 44 * 4];
        stitcher.render_preview_into(&mut prev, 80, 0, 0, 80, 44, 0, 198);
        assert!(prev.as_chunks::<4>().0.iter().all(|px| px[3] == 255));

        // 额外验证固定左侧栏与固定右侧栏不产生重影
        let make_fixed = |scroll_x: u32| {
            let mut f = crop_horizontal_window(&page, page_w, h, scroll_x, win_w);
            for y in 0..h as usize {
                for x in 0..14 {
                    let p = (y * win_w as usize + x) * 4;
                    f.bgra[p..p + 4].copy_from_slice(&[50, 50, 50, 255]);
                }
                for x in (win_w as usize - 14)..win_w as usize {
                    let p = (y * win_w as usize + x) * 4;
                    f.bgra[p..p + 4].copy_from_slice(&[215, 215, 215, 255]);
                }
            }
            f
        };
        let mut fixed_stitcher =
            ScrollStitcher::with_direction(&make_fixed(0), StitchDirection::Horizontal);
        assert_eq!(
            fixed_stitcher.add_frame(&make_fixed(28)),
            StitchUpdate::Appended {
                added_rows: 28,
                total_height: 148,
            }
        );
        assert_eq!(fixed_stitcher.total_width(), 148);
    }
}
