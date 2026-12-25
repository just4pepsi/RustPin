//! 录屏专用的 Windows DXGI Desktop Duplication 持久区域采集器。
//!
//! 设计要点：
//! - D3D11 设备、桌面复制会话与区域级 staging 纹理在创建时初始化一次并全程复用，
//!   避免每帧 GDI `BitBlt` 同步阻塞 DWM 合成器造成桌面/鼠标卡顿；
//! - 每帧仅回读选区相交子矩形（`CopySubresourceRegion`），不拷贝整块 4K 桌面；
//! - 内部维护无光标的 `desktop_bgra` 洁净底图：仅光标移动时直接复写底图并合成新光标，
//!   既消除光标残影又保证光标丝滑跟手；桌面与光标均静止时返回 `Ok(false)` 零编码消耗；
//! - 完整支持彩色、单色（I-Beam 等文本光标）与掩码彩色三种 DXGI 硬件光标形态。

use std::time::{Duration, Instant};

use rustpin_core::{CapturedFrame, PhysicalRect};
use tracing::{debug, warn};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_BOX,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IDXGIOutput1,
    IDXGIOutput5, IDXGIOutputDuplication, IDXGIResource, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
};

use crate::error::CaptureError;

/// 首帧等待预算：桌面静止时超过此时间即通过单次 GDI 采样补齐初始底图，防止首帧黑屏。
const FIRST_FRAME_BUDGET: Duration = Duration::from_millis(120);

struct FrameRelease(IDXGIOutputDuplication);

impl Drop for FrameRelease {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.ReleaseFrame();
        }
    }
}

#[derive(Default)]
struct CursorCache {
    visible: bool,
    /// 相对所属输出左上角的物理像素坐标。
    position: (i32, i32),
    shape: Vec<u8>,
    info: DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    shape_type: i32,
}

struct OutputSession {
    duplication: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    context: ID3D11DeviceContext,
    output_rect: PhysicalRect,
    region: PhysicalRect,
    tex_w: u32,
    tex_h: u32,
    cursor: CursorCache,
}

impl OutputSession {
    /// 非阻塞拉取一帧，返回 `(desktop_updated, pointer_changed)`。
    fn poll_into_desktop(
        &mut self,
        desktop_bgra: &mut [u8],
        bounds: PhysicalRect,
        timeout_ms: u32,
    ) -> Result<(bool, bool), CaptureError> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;

        match unsafe {
            self.duplication
                .AcquireNextFrame(timeout_ms, &mut info, &mut resource)
        } {
            Ok(()) => {
                let _release = FrameRelease(self.duplication.clone());
                let pointer_changed = self.update_pointer(&info);

                let initialized = info.AccumulatedFrames > 0 || info.LastPresentTime != 0;
                let mut desktop_updated = false;
                if initialized {
                    if let Some(res) = resource {
                        let texture: ID3D11Texture2D = res.cast()?;
                        self.blit_to(&texture, desktop_bgra, bounds)?;
                        desktop_updated = true;
                    }
                }
                Ok((desktop_updated, pointer_changed))
            }
            Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => Ok((false, false)),
            Err(err) => Err(err.into()),
        }
    }

    fn update_pointer(&mut self, info: &DXGI_OUTDUPL_FRAME_INFO) -> bool {
        let mut changed = false;
        if info.LastMouseUpdateTime != 0 {
            let new_vis = info.PointerPosition.Visible.as_bool();
            let new_pos = (
                info.PointerPosition.Position.x,
                info.PointerPosition.Position.y,
            );
            if new_vis != self.cursor.visible || (new_vis && new_pos != self.cursor.position) {
                changed = true;
            }
            self.cursor.visible = new_vis;
            if new_vis {
                self.cursor.position = new_pos;
            }
        }

        let size = info.PointerShapeBufferSize;
        if size == 0 {
            return changed;
        }

        let mut shape = vec![0u8; size as usize];
        let mut shape_info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        let mut required = 0u32;
        let ok = unsafe {
            self.duplication.GetFramePointerShape(
                size,
                shape.as_mut_ptr().cast(),
                &mut required,
                &mut shape_info,
            )
        };
        if ok.is_err() {
            debug!("GetFramePointerShape failed, cursor shape kept");
            return changed;
        }
        self.cursor.shape_type = shape_info.Type as i32;
        self.cursor.info = shape_info;
        self.cursor.shape = shape;
        true
    }

    fn blit_to(
        &mut self,
        texture: &ID3D11Texture2D,
        desktop_bgra: &mut [u8],
        bounds: PhysicalRect,
    ) -> Result<(), CaptureError> {
        let left = (self.region.x - self.output_rect.x).max(0) as u32;
        let top = (self.region.y - self.output_rect.y).max(0) as u32;
        let right = (left + self.region.width).min(self.tex_w);
        let bottom = (top + self.region.height).min(self.tex_h);
        if right <= left || bottom <= top {
            return Ok(());
        }
        let copy_w = (right - left) as usize;
        let copy_h = (bottom - top) as usize;

        let region = D3D11_BOX {
            left,
            top,
            front: 0,
            right,
            bottom,
            back: 1,
        };
        unsafe {
            self.context.CopySubresourceRegion(
                &self.staging,
                0,
                0,
                0,
                0,
                texture,
                0,
                Some(&region),
            );
        }

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }

        let dst_x = (self.region.x - bounds.x).max(0) as usize;
        let dst_y = (self.region.y - bounds.y).max(0) as usize;
        let dst_stride = bounds.width as usize * 4;
        let row_bytes = copy_w * 4;
        for row in 0..copy_h {
            let src = unsafe { (mapped.pData as *const u8).add(row * mapped.RowPitch as usize) };
            let offset = (dst_y + row) * dst_stride + dst_x * 4;
            if offset + row_bytes > desktop_bgra.len() {
                break;
            }
            unsafe {
                std::ptr::copy_nonoverlapping(src, desktop_bgra[offset..].as_mut_ptr(), row_bytes);
            }
        }

        unsafe {
            self.context.Unmap(&self.staging, 0);
        }
        Ok(())
    }

    fn composite_cursor(&self, dst: &mut CapturedFrame, bounds: PhysicalRect) {
        let cursor = &self.cursor;
        if !cursor.visible || cursor.shape.is_empty() {
            return;
        }
        let info = &cursor.info;
        if info.Width == 0 || info.Height == 0 {
            return;
        }
        let dst_w = bounds.width as usize;
        let dst_h = bounds.height as usize;
        let origin_x = self.output_rect.x + cursor.position.0;
        let origin_y = self.output_rect.y + cursor.position.1;

        if cursor.shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 {
            let shape_w = info.Width as usize;
            let shape_h = (info.Height as usize) / 2;
            let pitch = info.Pitch as usize;
            if shape_h == 0 || cursor.shape.len() < pitch * shape_h * 2 {
                return;
            }
            for row in 0..shape_h {
                let dst_y = origin_y - bounds.y + row as i32;
                if dst_y < 0 || dst_y >= dst_h as i32 {
                    continue;
                }
                for col in 0..shape_w {
                    let dst_x = origin_x - bounds.x + col as i32;
                    if dst_x < 0 || dst_x >= dst_w as i32 {
                        continue;
                    }
                    let mask = 0x80u8 >> (col & 7);
                    let and_bit = (cursor.shape[row * pitch + (col >> 3)] & mask) != 0;
                    let xor_bit = (cursor.shape[(row + shape_h) * pitch + (col >> 3)] & mask) != 0;
                    let dst_idx = (dst_y as usize * dst_w + dst_x as usize) * 4;
                    match (and_bit, xor_bit) {
                        (false, false) => {
                            dst.bgra[dst_idx] = 0;
                            dst.bgra[dst_idx + 1] = 0;
                            dst.bgra[dst_idx + 2] = 0;
                        }
                        (false, true) => {
                            dst.bgra[dst_idx] = 255;
                            dst.bgra[dst_idx + 1] = 255;
                            dst.bgra[dst_idx + 2] = 255;
                        }
                        (true, true) => {
                            dst.bgra[dst_idx] ^= 255;
                            dst.bgra[dst_idx + 1] ^= 255;
                            dst.bgra[dst_idx + 2] ^= 255;
                        }
                        (true, false) => {}
                    }
                }
            }
            return;
        }

        let shape_w = info.Width as usize;
        let shape_h = info.Height as usize;
        let pitch = info.Pitch as usize;
        if pitch < shape_w * 4 || cursor.shape.len() < pitch * shape_h {
            return;
        }
        let is_masked = cursor.shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0;
        if !is_masked && cursor.shape_type != DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 {
            return;
        }

        for row in 0..shape_h {
            let dst_y = origin_y - bounds.y + row as i32;
            if dst_y < 0 || dst_y >= dst_h as i32 {
                continue;
            }
            for col in 0..shape_w {
                let dst_x = origin_x - bounds.x + col as i32;
                if dst_x < 0 || dst_x >= dst_w as i32 {
                    continue;
                }
                let src = row * pitch + col * 4;
                let dst_idx = (dst_y as usize * dst_w + dst_x as usize) * 4;
                if is_masked {
                    let mask_val = cursor.shape[src + 3];
                    if mask_val != 0 {
                        dst.bgra[dst_idx] ^= cursor.shape[src];
                        dst.bgra[dst_idx + 1] ^= cursor.shape[src + 1];
                        dst.bgra[dst_idx + 2] ^= cursor.shape[src + 2];
                    } else {
                        dst.bgra[dst_idx] = cursor.shape[src];
                        dst.bgra[dst_idx + 1] = cursor.shape[src + 1];
                        dst.bgra[dst_idx + 2] = cursor.shape[src + 2];
                    }
                } else {
                    let alpha = cursor.shape[src + 3] as u32;
                    if alpha == 0 {
                        continue;
                    }
                    let inv = 255 - alpha;
                    for channel in 0..3 {
                        let value = cursor.shape[src + channel] as u32
                            + (dst.bgra[dst_idx + channel] as u32 * inv + 127) / 255;
                        dst.bgra[dst_idx + channel] = value.min(255) as u8;
                    }
                }
            }
        }
    }
}

/// 面向录屏的常驻 DXGI 采集器（内部缓存最新洁净桌面帧以无残影合成光标）。
pub(crate) struct DxgiRegionCapturer {
    bounds: PhysicalRect,
    outputs: Vec<OutputSession>,
    desktop_bgra: Vec<u8>,
    has_frame: bool,
    first_emit_pending: bool,
}

impl DxgiRegionCapturer {
    pub(crate) fn new(bounds: PhysicalRect) -> Result<Self, CaptureError> {
        if bounds.is_empty() {
            return Err(CaptureError::InvalidRegion);
        }

        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
        let mut outputs: Vec<OutputSession> = Vec::new();

        let mut adapter_idx = 0u32;
        loop {
            let adapter1: IDXGIAdapter1 = match unsafe { factory.EnumAdapters1(adapter_idx) } {
                Ok(adapter) => adapter,
                Err(_) => break,
            };
            adapter_idx += 1;
            let adapter: IDXGIAdapter = adapter1.cast()?;

            let mut output_idx = 0u32;
            let mut device_pair: Option<(ID3D11Device, ID3D11DeviceContext)> = None;
            loop {
                let output: IDXGIOutput = match unsafe { adapter.EnumOutputs(output_idx) } {
                    Ok(output) => output,
                    Err(_) => break,
                };
                output_idx += 1;

                let desc = unsafe { output.GetDesc() }?;
                if !desc.AttachedToDesktop.as_bool() {
                    continue;
                }
                if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY {
                    return Err(CaptureError::DxgiUnavailable(
                        "rotated display uses GDI fallback".into(),
                    ));
                }
                let rect = desc.DesktopCoordinates;
                let output_rect =
                    PhysicalRect::from_ltrb(rect.left, rect.top, rect.right, rect.bottom);
                let Some(region) = output_rect.intersect(&bounds) else {
                    continue;
                };

                let (device, context) = match device_pair.take() {
                    Some(pair) => pair,
                    None => create_device(&adapter)?,
                };

                let duplication = create_duplication(&output, &device)?;
                let dup_desc = unsafe { duplication.GetDesc() };
                let (tex_w, tex_h) = (dup_desc.ModeDesc.Width, dup_desc.ModeDesc.Height);
                if tex_w < output_rect.width || tex_h < output_rect.height {
                    return Err(CaptureError::DxgiUnavailable(format!(
                        "duplication texture {tex_w}x{tex_h} smaller than output {}x{}",
                        output_rect.width, output_rect.height
                    )));
                }

                let staging = create_staging(&device, region.width, region.height)?;
                device_pair = Some((device.clone(), context.clone()));

                debug!(
                    output = ?desc.DeviceName,
                    region = ?region,
                    tex = ?(tex_w, tex_h),
                    "dxgi recording session established"
                );
                outputs.push(OutputSession {
                    duplication,
                    staging,
                    context,
                    output_rect,
                    region,
                    tex_w,
                    tex_h,
                    cursor: CursorCache::default(),
                });
            }
        }

        if outputs.is_empty() {
            return Err(CaptureError::DxgiUnavailable(
                "no DXGI output intersects the recording region".into(),
            ));
        }

        let byte_len = (bounds.width as usize)
            .checked_mul(bounds.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(CaptureError::InvalidRegion)?;

        let mut capturer = Self {
            bounds,
            outputs,
            desktop_bgra: vec![0u8; byte_len],
            has_frame: false,
            first_emit_pending: false,
        };
        capturer.warm_up();
        Ok(capturer)
    }

    fn warm_up(&mut self) {
        let deadline = Instant::now() + FIRST_FRAME_BUDGET;
        while Instant::now() < deadline {
            let mut got = false;
            for session in &mut self.outputs {
                match session.poll_into_desktop(&mut self.desktop_bgra, self.bounds, 24) {
                    Ok((updated, _)) => got |= updated,
                    Err(err) => {
                        debug!("dxgi warm-up acquire failed: {err}");
                        break;
                    }
                }
            }
            if got {
                self.has_frame = true;
                self.first_emit_pending = true;
                return;
            }
        }
        // 桌面完全静止时用单次 GDI 快照补齐首帧底图，确保开头不会出现全黑或长时间无帧。
        if let Ok(mut gdi) = crate::gdi_region::GdiRegionCapturer::new(self.bounds) {
            let mut seed = CapturedFrame {
                bounds: self.bounds,
                bgra: std::mem::take(&mut self.desktop_bgra),
            };
            if gdi.capture_into(&mut seed, false).is_ok() {
                self.desktop_bgra = seed.bgra;
                self.has_frame = true;
                self.first_emit_pending = true;
                return;
            }
            self.desktop_bgra = seed.bgra;
        }
        warn!("dxgi warm-up timed out on static desktop");
    }

    pub(crate) fn output_count(&self) -> usize {
        self.outputs.len()
    }

    pub(crate) fn capture_into(
        &mut self,
        dst: &mut CapturedFrame,
        draw_cursor: bool,
    ) -> Result<bool, CaptureError> {
        let mut desktop_updated = false;
        let mut pointer_changed = false;
        for session in &mut self.outputs {
            let (d, p) = session.poll_into_desktop(&mut self.desktop_bgra, self.bounds, 0)?;
            desktop_updated |= d;
            pointer_changed |= p;
        }

        if desktop_updated {
            self.has_frame = true;
        }
        let emit =
            self.first_emit_pending || desktop_updated || (pointer_changed && self.has_frame);
        if !emit {
            return Ok(false);
        }
        self.first_emit_pending = false;
        self.copy_cached_into(dst, draw_cursor);
        Ok(true)
    }

    /// 桌面静止但 HUD / 标注需要刷新动画时，零 GPU 阻塞地复制最近洁净帧并叠加当前光标。
    pub(crate) fn copy_last_frame_into(&self, dst: &mut CapturedFrame, draw_cursor: bool) -> bool {
        if !self.has_frame {
            return false;
        }
        self.copy_cached_into(dst, draw_cursor);
        true
    }

    fn copy_cached_into(&self, dst: &mut CapturedFrame, draw_cursor: bool) {
        if dst.bgra.len() != self.desktop_bgra.len() {
            dst.bgra.resize(self.desktop_bgra.len(), 0);
        }
        dst.bounds = self.bounds;
        dst.bgra.copy_from_slice(&self.desktop_bgra);
        if draw_cursor {
            for session in &self.outputs {
                session.composite_cursor(dst, self.bounds);
            }
        }
    }
}

fn create_device(
    adapter: &IDXGIAdapter,
) -> Result<(ID3D11Device, ID3D11DeviceContext), CaptureError> {
    let feature_levels = [D3D_FEATURE_LEVEL_11_0];
    let mut device = None;
    let mut context = None;
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    match (device, context) {
        (Some(device), Some(context)) => Ok((device, context)),
        _ => Err(CaptureError::DxgiUnavailable(
            "D3D11CreateDevice returned null interface".into(),
        )),
    }
}

fn create_duplication(
    output: &IDXGIOutput,
    device: &ID3D11Device,
) -> Result<IDXGIOutputDuplication, CaptureError> {
    if let Ok(output5) = output.cast::<IDXGIOutput5>() {
        if let Ok(duplication) =
            unsafe { output5.DuplicateOutput1(device, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM]) }
        {
            return Ok(duplication);
        }
    }
    let output1: IDXGIOutput1 = output.cast()?;
    Ok(unsafe { output1.DuplicateOutput(device)? })
}

fn create_staging(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<ID3D11Texture2D, CaptureError> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        ..Default::default()
    };
    let mut texture = None;
    unsafe {
        device.CreateTexture2D(&desc, None, Some(&mut texture))?;
    }
    texture.ok_or_else(|| CaptureError::DxgiUnavailable("staging texture allocation failed".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_intersection_matches_output() {
        let output = PhysicalRect::from_ltrb(0, 0, 3840, 2160);
        let selection = PhysicalRect::from_ltrb(100, 200, 2020, 1280);
        let region = output.intersect(&selection).expect("intersects");
        assert_eq!(region, selection);
    }

    #[test]
    fn cross_output_selection_splits() {
        let left = PhysicalRect::from_ltrb(-3072, 146, 0, 2066);
        let right = PhysicalRect::from_ltrb(0, 0, 3840, 2160);
        let selection = PhysicalRect::from_ltrb(-500, 300, 500, 900);
        assert_eq!(
            left.intersect(&selection),
            Some(PhysicalRect::from_ltrb(-500, 300, 0, 900))
        );
        assert_eq!(
            right.intersect(&selection),
            Some(PhysicalRect::from_ltrb(0, 300, 500, 900))
        );
    }
}
