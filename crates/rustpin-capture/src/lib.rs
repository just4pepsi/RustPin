//! 跨平台屏幕采集模块（全平台统一基于 `nashaofu/xcap`）。
//!
//! 职责：
//! - 通过 [`capture_desktop`] 抓取完整虚拟桌面（自动拼接多显示器区域）；
//! - 通过 [`capture_region`] 按物理像素矩形抓取局部区域（供长截图等调用）；
//! - 通过 [`RecordingCapturer`] 缓存与选区相交的显示器列表，供录屏后台线程持续抓帧。

pub mod error;

use rustpin_core::{virtual_bounds, CapturedFrame, MonitorInfo, PhysicalRect};
use tracing::{debug, warn};
use xcap::Monitor;

pub use error::CaptureError;

struct CachedMonitor {
    monitor: Monitor,
    bounds: PhysicalRect,
}

/// 录屏专用的常驻采集器（统一基于 `xcap` 跨平台后端）。
///
/// 缓存与录制选区相交的显示器句柄，避免每一帧重复枚举系统显示器。
/// 注：`xcap::Monitor::capture_region` 当前不提供单独的鼠标指针开关，
/// `draw_cursor` 参数仅保留签名兼容。
pub struct RecordingCapturer {
    bounds: PhysicalRect,
    monitors: Vec<CachedMonitor>,
}

impl RecordingCapturer {
    /// 建立覆盖 `bounds` 的 `xcap` 区域采集器。
    pub fn new(bounds: PhysicalRect) -> Result<Self, CaptureError> {
        if bounds.width == 0 || bounds.height == 0 {
            return Err(CaptureError::InvalidRegion);
        }
        let monitors = collect_intersecting_monitors(bounds)?;
        if monitors.is_empty() {
            return Err(CaptureError::NoMonitors);
        }
        Ok(Self { bounds, monitors })
    }

    /// 当前生效的采集后端标识，用于日志与完成卡片。
    pub const fn backend(&self) -> &'static str {
        "xcap"
    }

    /// 当前录制区域覆盖的显示器数量（跨屏选区 > 1）。
    pub fn output_count(&self) -> usize {
        self.monitors.len().max(1)
    }

    /// 抓取一帧到 `dst`。若热插拔/分辨率变化导致抓帧失败，尝试刷新一次显示器缓存后重试。
    pub fn capture_into(
        &mut self,
        dst: &mut CapturedFrame,
        _draw_cursor: bool,
    ) -> Result<bool, CaptureError> {
        if self.capture_cached_into(dst).is_ok() {
            return Ok(true);
        }
        warn!("xcap region capture failed, refreshing monitor list and retrying once");
        self.monitors = collect_intersecting_monitors(self.bounds)?;
        if self.monitors.is_empty() {
            return Err(CaptureError::NoMonitors);
        }
        self.capture_cached_into(dst).map(|()| true)
    }

    fn capture_cached_into(&self, dst: &mut CapturedFrame) -> Result<(), CaptureError> {
        let needed = (self.bounds.width as usize)
            .checked_mul(self.bounds.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(CaptureError::InvalidRegion)?;
        if dst.bounds != self.bounds || dst.bgra.len() != needed {
            *dst = CapturedFrame {
                bounds: self.bounds,
                bgra: vec![0u8; needed],
            };
        }
        capture_monitors_into(&self.monitors, self.bounds, &mut dst.bgra)
    }
}

/// 抓取覆盖所有显示器的完整虚拟桌面画面（RGBA 自动转为项目统一的 BGRA 格式）。
pub fn capture_desktop(monitors: &[MonitorInfo]) -> Result<CapturedFrame, CaptureError> {
    let bounds = virtual_bounds(monitors).ok_or(CaptureError::NoMonitors)?;
    let frame = capture_region(bounds)?;
    debug!(
        width = frame.width(),
        height = frame.height(),
        "captured desktop via xcap"
    );
    Ok(frame)
}

/// 按物理像素矩形抓取屏幕区域（单屏直采，跨屏自动裁剪拼接）。
pub fn capture_region(bounds: PhysicalRect) -> Result<CapturedFrame, CaptureError> {
    if bounds.width == 0 || bounds.height == 0 {
        return Err(CaptureError::InvalidRegion);
    }
    let monitors = collect_intersecting_monitors(bounds)?;
    if monitors.is_empty() {
        return Err(CaptureError::NoMonitors);
    }
    let needed = (bounds.width as usize)
        .checked_mul(bounds.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(CaptureError::InvalidRegion)?;
    let mut bgra = vec![0u8; needed];
    capture_monitors_into(&monitors, bounds, &mut bgra)?;
    Ok(CapturedFrame { bounds, bgra })
}

fn collect_intersecting_monitors(target: PhysicalRect) -> Result<Vec<CachedMonitor>, CaptureError> {
    let all = Monitor::all()?;
    let mut out = Vec::new();
    for monitor in all {
        let x = monitor.x()?;
        let y = monitor.y()?;
        let width = monitor.width()?;
        let height = monitor.height()?;
        if width == 0 || height == 0 {
            continue;
        }
        let bounds = PhysicalRect::new(x, y, width, height);
        if intersect_rect(bounds, target).is_some() {
            out.push(CachedMonitor { monitor, bounds });
        }
    }
    Ok(out)
}

fn capture_monitors_into(
    monitors: &[CachedMonitor],
    target: PhysicalRect,
    dst_bgra: &mut [u8],
) -> Result<(), CaptureError> {
    let dst_w = target.width as usize;
    let dst_h = target.height as usize;

    // 单屏且完全覆盖目标区域时直接零二次缓冲写入
    if monitors.len() == 1 {
        let m = &monitors[0];
        if let Some(inter) = intersect_rect(m.bounds, target) {
            if inter == target {
                let rel_x = (target.x - m.bounds.x).max(0) as u32;
                let rel_y = (target.y - m.bounds.y).max(0) as u32;
                let img = if inter == m.bounds {
                    m.monitor.capture_image()?
                } else {
                    m.monitor
                        .capture_region(rel_x, rel_y, target.width, target.height)?
                };
                let src = img.as_raw();
                let src_w = img.width() as usize;
                let src_h = img.height() as usize;
                if src_w == dst_w && src_h == dst_h && src.len() == dst_bgra.len() {
                    copy_rgba_to_bgra(src, dst_bgra);
                    return Ok(());
                }
                dst_bgra.fill(0);
                blit_rgba_to_bgra(src, src_w, src_h, dst_bgra, dst_w, dst_h, 0, 0);
                return Ok(());
            }
        }
    }

    dst_bgra.fill(0);
    for m in monitors {
        let Some(inter) = intersect_rect(m.bounds, target) else {
            continue;
        };
        let rel_x = (inter.x - m.bounds.x).max(0) as u32;
        let rel_y = (inter.y - m.bounds.y).max(0) as u32;
        let img = if inter == m.bounds {
            m.monitor.capture_image()?
        } else {
            m.monitor
                .capture_region(rel_x, rel_y, inter.width, inter.height)?
        };
        let dst_x = (inter.x - target.x).max(0) as usize;
        let dst_y = (inter.y - target.y).max(0) as usize;
        blit_rgba_to_bgra(
            img.as_raw(),
            img.width() as usize,
            img.height() as usize,
            dst_bgra,
            dst_w,
            dst_h,
            dst_x,
            dst_y,
        );
    }
    Ok(())
}

/// 计算两个物理矩形的交集；无交集返回 `None`。
fn intersect_rect(a: PhysicalRect, b: PhysicalRect) -> Option<PhysicalRect> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.right().min(b.right());
    let y1 = a.bottom().min(b.bottom());
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(PhysicalRect::new(
        x0,
        y0,
        (x1 - x0) as u32,
        (y1 - y0) as u32,
    ))
}

/// 批量将 RGBA 字节流转换为 BGRA 并写入目标缓冲区（要求等长）。
fn copy_rgba_to_bgra(src: &[u8], dst: &mut [u8]) {
    for (s, d) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
    {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = s[3];
    }
}

/// 将源 RGBA 子图按 `(dst_x, dst_y)` 偏移裁剪并转换为 BGRA 写入目标帧。
#[allow(clippy::too_many_arguments)]
fn blit_rgba_to_bgra(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    dst: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    dst_x: usize,
    dst_y: usize,
) {
    if dst_x >= dst_w || dst_y >= dst_h {
        return;
    }
    let copy_w = src_w.min(dst_w - dst_x);
    let copy_h = src_h.min(dst_h - dst_y);
    for row in 0..copy_h {
        let src_start = row * src_w * 4;
        let dst_start = ((dst_y + row) * dst_w + dst_x) * 4;
        let len = copy_w * 4;
        if src_start + len <= src.len() && dst_start + len <= dst.len() {
            copy_rgba_to_bgra(
                &src[src_start..src_start + len],
                &mut dst[dst_start..dst_start + len],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intersect_rect_handles_overlap_and_disjoint() {
        let a = PhysicalRect::new(-1920, 0, 1920, 1080);
        let b = PhysicalRect::new(-200, 100, 500, 400);
        assert_eq!(
            intersect_rect(a, b),
            Some(PhysicalRect::new(-200, 100, 200, 400))
        );
        let c = PhysicalRect::new(100, 100, 300, 300);
        assert_eq!(intersect_rect(a, c), None);
    }

    #[test]
    fn rgba_to_bgra_swaps_red_and_blue_channels() {
        let src = [10, 20, 30, 255, 200, 150, 100, 128];
        let mut dst = [0u8; 8];
        copy_rgba_to_bgra(&src, &mut dst);
        assert_eq!(dst, [30, 20, 10, 255, 100, 150, 200, 128]);
    }
}
