//! 跨平台屏幕采集模块。
//!
//! 职责：
//! - 通过 [`capture_desktop`] 抓取完整虚拟桌面（自动拼接多显示器区域）；
//! - 通过 [`capture_region`] 按物理像素矩形抓取局部区域（供长截图等调用）；
//! - 通过 [`RecordingCapturer`] 提供高性能常驻录屏采集：Windows 优先 DXGI Desktop Duplication
//!   （零 DWM 阻塞、仅回读选区子纹理、静止帧自动跳过），不可用或设备丢失时自动回落常驻 DIB GDI；
//!   非 Windows 平台使用 `xcap` 缓存显示器句柄采集。

pub mod error;
#[cfg(target_os = "windows")]
mod region;

use rustpin_core::{virtual_bounds, CapturedCursor, CapturedFrame, MonitorInfo, PhysicalRect};
use tracing::{debug, warn};
#[cfg(not(target_os = "windows"))]
use xcap::Monitor;

pub use error::CaptureError;

#[cfg(target_os = "windows")]
enum WinRecorderBackend {
    Dxgi(region::DxgiRegionCapturer),
    Gdi(region::GdiRegionCapturer),
}

#[cfg(not(target_os = "windows"))]
struct CachedMonitor {
    monitor: Monitor,
    bounds: PhysicalRect,
}

/// 录屏专用的常驻采集器。
pub struct RecordingCapturer {
    bounds: PhysicalRect,
    #[cfg(target_os = "windows")]
    backend: WinRecorderBackend,
    #[cfg(not(target_os = "windows"))]
    monitors: Vec<CachedMonitor>,
}

impl RecordingCapturer {
    /// 建立覆盖 `bounds` 的常驻区域采集器。
    pub fn new(bounds: PhysicalRect) -> Result<Self, CaptureError> {
        if bounds.width == 0 || bounds.height == 0 {
            return Err(CaptureError::InvalidRegion);
        }
        #[cfg(target_os = "windows")]
        {
            let backend = match region::DxgiRegionCapturer::new(bounds) {
                Ok(dxgi) => WinRecorderBackend::Dxgi(dxgi),
                Err(err) => {
                    warn!("DXGI recording unavailable, falling back to persistent GDI: {err}");
                    WinRecorderBackend::Gdi(region::GdiRegionCapturer::new(bounds)?)
                }
            };
            Ok(Self { bounds, backend })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let monitors = collect_intersecting_monitors(bounds)?;
            if monitors.is_empty() {
                return Err(CaptureError::NoMonitors);
            }
            Ok(Self { bounds, monitors })
        }
    }

    /// 当前生效的采集后端标识，用于日志与诊断。
    pub fn backend(&self) -> &'static str {
        #[cfg(target_os = "windows")]
        {
            match &self.backend {
                WinRecorderBackend::Dxgi(_) => "dxgi",
                WinRecorderBackend::Gdi(_) => "gdi",
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            "xcap"
        }
    }

    /// 当前录制区域覆盖的显示器数量（跨屏选区 > 1）。
    pub fn output_count(&self) -> usize {
        #[cfg(target_os = "windows")]
        {
            match &self.backend {
                WinRecorderBackend::Dxgi(d) => d.output_count().max(1),
                WinRecorderBackend::Gdi(_) => 1,
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            self.monitors.len().max(1)
        }
    }

    /// 抓取一帧到 `dst`。返回 `Ok(false)` 表示画面与光标均未变化，可跳过重复编码。
    pub fn capture_into(
        &mut self,
        dst: &mut CapturedFrame,
        draw_cursor: bool,
    ) -> Result<bool, CaptureError> {
        #[cfg(target_os = "windows")]
        {
            match &mut self.backend {
                WinRecorderBackend::Dxgi(dxgi) => match dxgi.capture_into(dst, draw_cursor) {
                    Ok(fresh) => Ok(fresh),
                    Err(err) => {
                        warn!("DXGI capture lost ({err}), attempting reconnect");
                        if let Ok(rebuilt) = region::DxgiRegionCapturer::new(self.bounds) {
                            self.backend = WinRecorderBackend::Dxgi(rebuilt);
                            if let WinRecorderBackend::Dxgi(d) = &mut self.backend {
                                if let Ok(fresh) = d.capture_into(dst, draw_cursor) {
                                    return Ok(fresh);
                                }
                            }
                        }
                        warn!("DXGI reconnect failed, switching to persistent GDI fallback");
                        let mut gdi = region::GdiRegionCapturer::new(self.bounds)?;
                        let fresh = gdi.capture_into(dst, draw_cursor)?;
                        self.backend = WinRecorderBackend::Gdi(gdi);
                        Ok(fresh)
                    }
                },
                WinRecorderBackend::Gdi(gdi) => gdi.capture_into(dst, draw_cursor),
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = draw_cursor;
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
    }

    /// 桌面静止但前景 HUD 或标注需要推进动画时，零 GPU 阻塞地复制最近洁净帧。
    pub fn copy_last_frame_into(&self, dst: &mut CapturedFrame, draw_cursor: bool) -> bool {
        #[cfg(target_os = "windows")]
        {
            match &self.backend {
                WinRecorderBackend::Dxgi(dxgi) => dxgi.copy_last_frame_into(dst, draw_cursor),
                WinRecorderBackend::Gdi(_) => false,
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (dst, draw_cursor);
            false
        }
    }

    #[cfg(not(target_os = "windows"))]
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

/// 抓取当前系统鼠标光标的独立快照（非 Windows 平台暂返回 `None`）。
pub fn capture_system_cursor() -> Option<CapturedCursor> {
    #[cfg(target_os = "windows")]
    {
        region::gdi::capture_system_cursor()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// 抓取覆盖所有显示器的完整虚拟桌面画面（Windows 走原生 GDI，非 Windows 经 `xcap` 转为 BGRA）。
pub fn capture_desktop(monitors: &[MonitorInfo]) -> Result<CapturedFrame, CaptureError> {
    let bounds = virtual_bounds(monitors).ok_or(CaptureError::NoMonitors)?;
    let frame = capture_region(bounds)?;
    debug!(
        width = frame.width(),
        height = frame.height(),
        "captured desktop"
    );
    Ok(frame)
}

/// 按物理像素矩形抓取屏幕区域（Windows 直接复刻虚拟桌面 DIB，非 Windows 按显示器裁剪拼接）。
pub fn capture_region(bounds: PhysicalRect) -> Result<CapturedFrame, CaptureError> {
    if bounds.width == 0 || bounds.height == 0 {
        return Err(CaptureError::InvalidRegion);
    }
    #[cfg(target_os = "windows")]
    {
        let mut capturer = region::GdiRegionCapturer::new(bounds)?;
        let mut frame = CapturedFrame {
            bounds,
            bgra: Vec::new(),
        };
        capturer.capture_into(&mut frame, false)?;
        Ok(frame)
    }
    #[cfg(not(target_os = "windows"))]
    {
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
}

#[cfg(not(target_os = "windows"))]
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

#[cfg(not(target_os = "windows"))]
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
#[cfg(not(target_os = "windows"))]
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
#[cfg(not(target_os = "windows"))]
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
#[cfg(not(target_os = "windows"))]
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
