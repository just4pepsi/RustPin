//! 截图蒙层合成与增量脏区渲染调度模块。

mod color_picker;
mod compositor;
mod dirty_rects;
mod incremental;
mod overlays;
mod primitives;
mod record_annot;
mod shape_handles;
mod style_bar;
pub(crate) use style_bar::{draw_font_family_btn, draw_font_list_popup};
mod surface;
mod toolbar;

use crate::text::TextRun;
use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalRect};

pub use compositor::MonitorRenderState;
pub(in crate::render) use dirty_rects::{push_clamped, shadow_bounds};
pub use incremental::render_monitor_incremental;
pub(crate) use overlays::{compute_corner_radius_popover_layout, compute_top_badge_layout};
#[cfg(target_os = "windows")]
pub(crate) use record_annot::render_record_annot_transparent;
pub(crate) use surface::Surface;

/// 预计算单块显示器的压暗底图，原始高亮像素直接从 `session.snapshot` 零拷贝读取，
/// 兼顾高刷屏拖拽纯 memcpy 流畅度与较低截屏峰值内存（省去一整份全屏原图副本）。
pub struct MonitorCache {
    veiled_bgra: Vec<u8>,
    src_x0: usize,
    src_y0: usize,
}

impl MonitorCache {
    pub fn build(snapshot: &CapturedFrame, monitor: &MonitorInfo) -> Self {
        let mb = monitor.bounds;
        let w = mb.width as usize;
        let h = mb.height as usize;
        let src_x0 = (mb.x - snapshot.bounds.x).max(0) as usize;
        let src_y0 = (mb.y - snapshot.bounds.y).max(0) as usize;
        let byte_len = w * h * 4;

        let mut veiled_bgra = vec![0u8; byte_len];
        rustpin_core::darken_bgra_region(snapshot, src_x0, src_y0, w, h, &mut veiled_bgra);

        Self {
            veiled_bgra,
            src_x0,
            src_y0,
        }
    }

    /// 用后台线程预计算好的压暗底图零拷贝替换当前缓存，避免主 UI 线程逐像素压暗造成掉帧。
    pub fn replace_veiled(&mut self, veiled_bgra: Vec<u8>) {
        self.veiled_bgra = veiled_bgra;
    }
}

/// 增量渲染输出：本帧需要绘制的 GDI 文本列表，以及本帧实际发生像素变化的显示器局部脏区列表。
pub struct RenderOutput {
    pub texts: Vec<TextRun>,
    pub dirty_rects: Vec<PhysicalRect>,
    pub full_redraw: bool,
}
