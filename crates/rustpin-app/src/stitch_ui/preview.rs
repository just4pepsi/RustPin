//! 长截图侧边实时缩略图布局计算与像素快照构建。

use rustpin_core::PhysicalRect;
use rustpin_stitch::StitchDirection;

use super::{StitchPreviewSnapshot, StitchSessionState};
use crate::render::Surface;
use crate::theme::SUCCESS_GREEN;

pub(super) struct PreviewMetrics {
    direction: StitchDirection,
    pub(super) x: i32,
    pub(super) y: i32,
    min_y: i32,
    bottom_anchor: i32,
    pub(super) width: i32,
    pub(super) height: i32,
    max_width: i32,
    max_height: i32,
}

impl PreviewMetrics {
    pub(super) fn compute(
        rect: PhysicalRect,
        direction: StitchDirection,
        scale: f32,
        bar_rect: PhysicalRect,
        bounds: PhysicalRect,
    ) -> Self {
        let gap = (10.0 * scale).round() as i32;
        let min_x = bounds.x + 8;
        let max_x = bounds.right() - 8;
        let min_y = bounds.y + 8;
        let max_y = bounds.bottom() - 8;
        match direction {
            StitchDirection::Vertical => {
                let width = (rect.width as f32 * 0.22)
                    .round()
                    .clamp(150.0 * scale, 220.0 * scale) as i32;

                // 优先停靠在选区左侧底齐，左侧空间不足时自动切到右侧
                let x = if rect.x - gap - width >= min_x {
                    rect.x - gap - width
                } else if rect.right() + gap + width <= max_x {
                    rect.right() + gap
                } else if rect.x - bounds.x > bounds.right() - rect.right() {
                    min_x
                } else {
                    (max_x - width).max(min_x)
                };

                let bottom_anchor = rect.bottom().min(max_y);
                let max_height = (rect.height as i32)
                    .min((bottom_anchor - min_y).max(120))
                    .max(120);

                let init_h =
                    ((rect.height as u64 * width as u64) / rect.width.max(1) as u64) as i32;
                let height = init_h.clamp((64.0 * scale).round() as i32, max_height);
                let y = (bottom_anchor - height).max(min_y);

                Self {
                    direction,
                    x,
                    y,
                    min_y,
                    bottom_anchor,
                    width,
                    height,
                    max_width: width,
                    max_height,
                }
            }
            StitchDirection::Horizontal => {
                let height = (rect.height as f32 * 0.22)
                    .round()
                    .clamp(100.0 * scale, 150.0 * scale) as i32;
                let bar_above = bar_rect.y < rect.y;

                // 避开悬浮工具栏：默认停靠在选区正上方，空间不足或工具栏在上方时自动避让至下方
                let y = if !bar_above {
                    if rect.y - gap - height >= min_y {
                        rect.y - gap - height
                    } else if bar_rect.bottom() + gap + height <= max_y {
                        bar_rect.bottom() + gap
                    } else {
                        min_y
                    }
                } else if rect.bottom() + gap + height <= max_y {
                    rect.bottom() + gap
                } else if bar_rect.y - gap - height >= min_y {
                    bar_rect.y - gap - height
                } else {
                    (max_y - height).max(min_y)
                };

                let x = rect.x.clamp(min_x, (max_x - 120).max(min_x));
                let max_width = (rect.width as i32).min((max_x - x).max(120)).max(120);
                let init_w =
                    ((rect.width as u64 * height as u64) / rect.height.max(1) as u64) as i32;
                let width = init_w.clamp((80.0 * scale).round() as i32, max_width);

                Self {
                    direction,
                    x,
                    y,
                    min_y,
                    bottom_anchor: y + height,
                    width,
                    height,
                    max_width,
                    max_height: height,
                }
            }
        }
    }

    fn desired_rect(&self, total_w: u32, total_h: u32, scale: f32) -> (i32, i32, i32, i32) {
        match self.direction {
            StitchDirection::Vertical => {
                let scaled_h =
                    ((total_h as u64 * self.width as u64) / total_w.max(1) as u64) as i32;
                let height = scaled_h.clamp((64.0 * scale).round() as i32, self.max_height);
                let top_y = (self.bottom_anchor - height).max(self.min_y);
                (self.x, top_y, self.width, height)
            }
            StitchDirection::Horizontal => {
                let scaled_w =
                    ((total_w as u64 * self.height as u64) / total_h.max(1) as u64) as i32;
                let width = scaled_w.clamp((80.0 * scale).round() as i32, self.max_width);
                (self.x, self.y, width, self.height)
            }
        }
    }

    pub(super) fn max_buffer_bytes(&self) -> usize {
        (self.max_width.max(1) as usize) * (self.max_height.max(1) as usize) * 4
    }
}

pub(super) fn sync_preview_window(state: &mut StitchSessionState) {
    let (nx, ny, nw, nh) = state.preview.desired_rect(
        state.stitcher.total_width(),
        state.stitcher.total_height(),
        state.scale,
    );
    state.preview.x = nx;
    state.preview.y = ny;
    state.preview.width = nw;
    state.preview.height = nh;
    crate::settings_ui::show_stitch_preview(build_preview_snapshot(state));
}

pub(super) fn build_preview_snapshot(state: &mut StitchSessionState) -> StitchPreviewSnapshot {
    let w = state.preview.width.max(1);
    let h = state.preview.height.max(1);
    let border = (2.0 * state.scale).round().max(2.0) as i32;

    let total_w = state.stitcher.total_width().max(1) as usize;
    let total_h = state.stitcher.total_height().max(1) as usize;
    let frame_w = state.stitcher.frame_width().max(1) as usize;
    let frame_h = state.stitcher.frame_height().max(1) as usize;

    let (src_axis_start, src_axis_len) = match state.direction {
        StitchDirection::Vertical => {
            let visible_src_h = ((h as u64 * total_w as u64) / w.max(1) as u64).max(1) as usize;
            if total_h <= visible_src_h {
                (0, total_h)
            } else {
                (total_h - visible_src_h, visible_src_h)
            }
        }
        StitchDirection::Horizontal => {
            let visible_src_w = ((w as u64 * total_h as u64) / h.max(1) as u64).max(1) as usize;
            if total_w <= visible_src_w {
                (0, total_w)
            } else {
                (total_w - visible_src_w, visible_src_w)
            }
        }
    };

    let byte_len = (w as usize) * (h as usize) * 4;
    if state.preview_bgra.len() < byte_len {
        state.preview_bgra.resize(byte_len, 0);
    }
    let slice = &mut state.preview_bgra[..byte_len];

    state.stitcher.render_preview_into(
        slice,
        w as usize,
        0,
        0,
        w as usize,
        h as usize,
        src_axis_start,
        src_axis_len,
    );

    {
        let mut surface = Surface::new(w as usize, h as usize, slice);
        let accent = crate::theme::accent();
        surface.fill_rect(0, 0, w, border, accent);
        surface.fill_rect(0, h - border, w, border, accent);
        surface.fill_rect(0, 0, border, h, accent);
        surface.fill_rect(w - border, 0, border, h, accent);

        match state.direction {
            StitchDirection::Vertical => {
                let cur_h = ((frame_h as u64 * h as u64) / src_axis_len.max(1) as u64)
                    .clamp(border as u64 * 4, h as u64) as i32;
                let cur_y = (h - cur_h).max(0);
                surface.fill_rect(0, cur_y, w, border, SUCCESS_GREEN);
                surface.fill_rect(0, h - border, w, border, SUCCESS_GREEN);
                surface.fill_rect(0, cur_y, border, cur_h, SUCCESS_GREEN);
                surface.fill_rect(w - border, cur_y, border, cur_h, SUCCESS_GREEN);
            }
            StitchDirection::Horizontal => {
                let cur_w = ((frame_w as u64 * w as u64) / src_axis_len.max(1) as u64)
                    .clamp(border as u64 * 4, w as u64) as i32;
                let cur_x = (w - cur_w).max(0);
                surface.fill_rect(cur_x, 0, cur_w, border, SUCCESS_GREEN);
                surface.fill_rect(cur_x, h - border, cur_w, border, SUCCESS_GREEN);
                surface.fill_rect(cur_x, 0, border, h, SUCCESS_GREEN);
                surface.fill_rect(w - border, 0, border, h, SUCCESS_GREEN);
            }
        }
    }

    StitchPreviewSnapshot {
        bounds: PhysicalRect::new(state.preview.x, state.preview.y, w as u32, h as u32),
        capture_rect: state.rect,
        bgra: slice.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_selection_requires_capture_exclusion_even_for_partial_overlap() {
        let screen = PhysicalRect::new(0, 0, 1920, 1080);
        let capture_rect = PhysicalRect::new(32, 80, 1780, 900);
        let bar = PhysicalRect::new(1300, 990, 512, 48);
        let preview =
            PreviewMetrics::compute(capture_rect, StitchDirection::Vertical, 1.0, bar, screen);
        let (x, y, w, h) = preview.desired_rect(capture_rect.width, 4500, 1.0);
        let snap = StitchPreviewSnapshot {
            bounds: PhysicalRect::new(x, y, w as u32, h as u32),
            capture_rect,
            bgra: Vec::new(),
        };
        assert!(x < capture_rect.right() && snap.bounds.right() > capture_rect.right());
        assert!(!snap.can_show(false));
        assert!(snap.can_show(true));
    }

    #[test]
    fn changing_direction_rechecks_preview_on_negative_coordinate_monitor() {
        let screen = PhysicalRect::new(-1920, 0, 1920, 1080);
        let capture_rect = PhysicalRect::new(-1500, 32, 1200, 960);
        let bar = PhysicalRect::new(-940, 1007, 640, 60);
        let snapshot = |direction| {
            let p = PreviewMetrics::compute(capture_rect, direction, 1.5, bar, screen);
            StitchPreviewSnapshot {
                bounds: PhysicalRect::new(p.x, p.y, p.width as u32, p.height as u32),
                capture_rect,
                bgra: Vec::new(),
            }
        };
        assert!(snapshot(StitchDirection::Vertical).can_show(false));
        let horizontal = snapshot(StitchDirection::Horizontal);
        assert!(!horizontal.can_show(false));
        assert!(horizontal.can_show(true));
    }
}
