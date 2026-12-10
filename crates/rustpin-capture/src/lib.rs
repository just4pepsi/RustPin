pub mod dxgi;
pub mod error;
pub mod gdi;

use rustpin_core::{virtual_bounds, CapturedFrame, MonitorInfo};
use tracing::{debug, warn};

pub use error::CaptureError;

/// 优先走 DXGI GPU 抓屏（含 HDR 色调映射），远程桌面或受限环境下自动降级到 GDI BitBlt。
pub fn capture_desktop(monitors: &[MonitorInfo]) -> Result<CapturedFrame, CaptureError> {
    let bounds = virtual_bounds(monitors).ok_or(CaptureError::NoMonitors)?;

    match dxgi::capture_dxgi(bounds) {
        Ok(frame) => {
            debug!(
                width = frame.width(),
                height = frame.height(),
                "captured desktop via DXGI"
            );
            Ok(frame)
        }
        Err(err) => {
            warn!("DXGI capture unavailable ({err}), falling back to GDI BitBlt");
            gdi::capture_gdi(bounds)
        }
    }
}
