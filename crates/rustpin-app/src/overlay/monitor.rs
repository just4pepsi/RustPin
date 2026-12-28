//! 贴图视口与单显示器增量渲染帧缓冲（PinViewport / MonitorFrame）。

use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalRect};

use crate::render::{render_monitor_incremental, MonitorCache, MonitorRenderState};
use crate::session::CaptureSession;
use crate::text_engine::draw_runs_bgra;

/// 贴图二次标注（尤其是超长图/超屏图）时的滚动视口状态。
pub struct PinViewport {
    pub(super) frame: CapturedFrame,
    pub(super) screen_rect: PhysicalRect,
}

impl PinViewport {
    pub fn new(mut frame: CapturedFrame, monitor: &MonitorInfo) -> Self {
        let mb = monitor.bounds;
        let scale = monitor.scale_factor().clamp(1.0, 3.0);
        let side = ((16.0 * scale).round() as u32).min(mb.width / 8);
        let top = ((34.0 * scale).round() as u32).min(mb.height / 8);
        let bottom = ((124.0 * scale).round() as u32).min(mb.height / 3);
        let available_w = mb.width - side * 2;
        let available_h = mb.height - top - bottom;
        let width = frame.width().min(available_w);
        let height = frame.height().min(available_h);
        let x = mb.x + (side + (available_w - width) / 2) as i32;
        let y = mb.y + (top + (available_h - height) / 2) as i32;
        frame.bounds.x = x;
        frame.bounds.y = y;
        Self {
            frame,
            screen_rect: PhysicalRect::new(x, y, width, height),
        }
    }

    pub(super) fn copy_visible_pixels(&self, snapshot: &mut CapturedFrame, visible: PhysicalRect) {
        let source_x = (visible.x - self.frame.bounds.x) as usize * 4;
        let source_y = (visible.y - self.frame.bounds.y) as usize;
        let dest_x = (visible.x - snapshot.bounds.x) as usize * 4;
        let dest_y = (visible.y - snapshot.bounds.y) as usize;
        let source_stride = self.frame.width() as usize * 4;
        let dest_stride = snapshot.width() as usize * 4;
        let row_bytes = visible.width as usize * 4;
        for row in 0..visible.height as usize {
            let src = (source_y + row) * source_stride + source_x;
            let dst = (dest_y + row) * dest_stride + dest_x;
            snapshot.bgra[dst..dst + row_bytes]
                .copy_from_slice(&self.frame.bgra[src..src + row_bytes]);
        }
    }
}

/// 单次增量渲染返回给宿主窗口的脏区位图更新说明。
#[cfg(target_os = "windows")]
pub(crate) struct MonitorDirtyBlit {
    pub dirty_rects: Vec<PhysicalRect>,
    pub full_redraw: bool,
}

/// 单块显示器的纯 Rust 增量渲染缓存与帧状态。
///
/// - Windows 宿主直接把像素渲染进 `CreateDIBSection` 后备缓冲，零额外 `bgra`/`rgba_buf` 拷贝；
/// - 非 Windows（macOS/Linux）宿主通过 `SharedPixelBuffer<Rgba8Pixel>` 驱动 Slint `OverlayWindow`。
pub(crate) struct MonitorFrame {
    pub monitor_index: usize,
    pub bounds: PhysicalRect,
    pub scale: f32,
    width: usize,
    height: usize,
    #[cfg(not(target_os = "windows"))]
    bgra: Vec<u8>,
    #[cfg(not(target_os = "windows"))]
    rgba_buf: slint::SharedPixelBuffer<slint::Rgba8Pixel>,
    pub(super) cache: MonitorCache,
    pub(super) render_state: MonitorRenderState,
    last_monitor_bounds: PhysicalRect,
    pub(super) last_rendered_epoch: u64,
    last_bg_epoch: u64,
    pub(super) presented_once: bool,
}

impl MonitorFrame {
    pub(super) fn new(session: &CaptureSession, monitor_index: usize) -> Self {
        let monitor = &session.monitors[monitor_index];
        let bounds = monitor.bounds;
        let scale = monitor.scale_factor().clamp(1.0, 3.0);
        let width = bounds.width as usize;
        let height = bounds.height as usize;
        let cache = MonitorCache::build(&session.snapshot, monitor);
        #[cfg(not(target_os = "windows"))]
        let mut frame = {
            let byte_len = width.saturating_mul(height).saturating_mul(4);
            Self {
                monitor_index,
                bounds,
                scale,
                width,
                height,
                bgra: vec![0u8; byte_len],
                rgba_buf: slint::SharedPixelBuffer::new(width as u32, height as u32),
                cache,
                render_state: MonitorRenderState::default(),
                last_monitor_bounds: bounds,
                last_rendered_epoch: u64::MAX,
                last_bg_epoch: session.demo_bg_epoch,
                presented_once: false,
            }
        };
        #[cfg(not(target_os = "windows"))]
        {
            let _ = frame.render_if_dirty(session, 0);
            frame
        }
        #[cfg(target_os = "windows")]
        {
            Self {
                monitor_index,
                bounds,
                scale,
                width,
                height,
                cache,
                render_state: MonitorRenderState::default(),
                last_monitor_bounds: bounds,
                last_rendered_epoch: u64::MAX,
                last_bg_epoch: session.demo_bg_epoch,
                presented_once: false,
            }
        }
    }

    #[cfg(target_os = "windows")]
    pub(super) fn render_into_bgra(
        &mut self,
        session: &CaptureSession,
        epoch: u64,
        dst_bgra: &mut [u8],
    ) -> Option<MonitorDirtyBlit> {
        let expected = self.width.saturating_mul(self.height).saturating_mul(4);
        if expected == 0 || dst_bgra.len() < expected {
            return None;
        }
        if self.presented_once && self.last_rendered_epoch == epoch {
            return None;
        }
        let monitor = &session.monitors[self.monitor_index];
        if self.last_monitor_bounds != monitor.bounds || self.last_bg_epoch != session.demo_bg_epoch
        {
            self.cache = MonitorCache::build(&session.snapshot, monitor);
            self.render_state = MonitorRenderState::default();
            self.last_monitor_bounds = monitor.bounds;
            self.last_bg_epoch = session.demo_bg_epoch;
            self.presented_once = false;
        }
        let buf = &mut dst_bgra[..expected];
        let output =
            render_monitor_incremental(session, monitor, &self.cache, buf, &mut self.render_state);
        draw_runs_bgra(buf, self.width, self.height, self.scale, &output.texts);
        let full_redraw = !self.presented_once || output.full_redraw;
        self.last_rendered_epoch = epoch;
        self.presented_once = true;
        Some(MonitorDirtyBlit {
            dirty_rects: output.dirty_rects,
            full_redraw,
        })
    }

    #[cfg(not(target_os = "windows"))]
    pub(super) fn render_if_dirty(&mut self, session: &CaptureSession, epoch: u64) -> bool {
        if self.presented_once && self.last_rendered_epoch == epoch {
            return false;
        }
        let monitor = &session.monitors[self.monitor_index];
        if self.last_monitor_bounds != monitor.bounds || self.last_bg_epoch != session.demo_bg_epoch
        {
            self.cache = MonitorCache::build(&session.snapshot, monitor);
            self.render_state = MonitorRenderState::default();
            self.last_monitor_bounds = monitor.bounds;
            self.last_bg_epoch = session.demo_bg_epoch;
            self.presented_once = false;
        }
        let output = render_monitor_incremental(
            session,
            monitor,
            &self.cache,
            &mut self.bgra,
            &mut self.render_state,
        );
        draw_runs_bgra(
            &mut self.bgra,
            self.width,
            self.height,
            self.scale,
            &output.texts,
        );
        self.last_rendered_epoch = epoch;

        if !self.presented_once || output.full_redraw {
            rustpin_core::copy_bgra_to_rgba_opaque(&self.bgra, self.rgba_buf.make_mut_bytes());
            self.presented_once = true;
            return true;
        }
        if output.dirty_rects.is_empty() {
            return false;
        }
        let dst = self.rgba_buf.make_mut_bytes();
        for rect in &output.dirty_rects {
            rustpin_core::copy_bgra_to_rgba_opaque_rect(
                &self.bgra,
                dst,
                self.width,
                self.height,
                *rect,
            );
        }
        true
    }

    /// 零拷贝构造供 Slint `Image` 直接上传的帧句柄（O(1) 引用计数克隆）。
    #[cfg(not(target_os = "windows"))]
    pub fn slint_image(&self) -> slint::Image {
        if self.width == 0 || self.height == 0 {
            return slint::Image::default();
        }
        slint::Image::from_rgba8(self.rgba_buf.clone())
    }
}
