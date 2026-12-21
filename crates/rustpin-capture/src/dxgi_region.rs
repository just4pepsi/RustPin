//! 录屏专用的 DXGI 桌面复制采集器。
//!
//! 与 [`crate::dxgi::capture_dxgi`] 的差别：
//!
//! - 桌面复制会话、D3D11 设备和 staging 纹理在 [`DxgiRegionCapturer::new`] 时建立一次，
//!   整个录制期间复用（`capture_dxgi` 每次调用都重建，只适合单次截图）；
//! - 每帧只把与录制选区相交的那块 `CopySubresourceRegion` 回读，不下载整块桌面；
//! - `AcquireNextFrame` 使用零超时非阻塞语义，桌面静止时返回 `false` 由调用方复用上一帧
//!   （DXGI 在画面无变化时不产生新帧，这是正常语义而非错误）；
//! - 系统光标按 `GetFramePointerShape` 提供的形状合成进帧，与 GDI 路径的可见效果一致。
//!
//! 截图 / 贴图 / 长截图链路仍走 `capture_desktop`，本模块不影响它们。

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
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_MODE_ROTATION_IDENTITY, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IDXGIOutput1,
    IDXGIOutput5, IDXGIOutputDuplication, IDXGIResource, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
};

use crate::error::CaptureError;

/// 首帧等待预算：桌面静止时 DXGI 不出帧，超过这个时间才判定本次采集失败。
const FIRST_FRAME_BUDGET: Duration = Duration::from_millis(300);

struct FrameRelease(IDXGIOutputDuplication);

impl Drop for FrameRelease {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.ReleaseFrame();
        }
    }
}

/// 缓存最近一次光标形状与位置。DXGI 只在指针变化时更新这两项。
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
    /// 该输出在全局物理坐标中的矩形。
    output_rect: PhysicalRect,
    /// 录制选区与该输出的交集（全局物理坐标）。
    region: PhysicalRect,
    tex_w: u32,
    tex_h: u32,
    cursor: CursorCache,
    /// staging 纹理是否已经缓存过至少一帧完整桌面内容。
    has_content: bool,
    /// 缓存的首帧是否已经通过 `capture_into` 交付给调用方。
    delivered: bool,
}

impl OutputSession {
    /// 抓一次。`Ok(true)` 表示拿到新帧并已写入 `dst`；`Ok(false)` 表示桌面无变化。
    fn refresh(
        &mut self,
        dst: &mut CapturedFrame,
        bounds: PhysicalRect,
        draw_cursor: bool,
    ) -> Result<bool, CaptureError> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        let mut fresh = false;
        let mut pointer_changed = false;

        match unsafe {
            self.duplication
                .AcquireNextFrame(0, &mut info, &mut resource)
        } {
            Ok(()) => {
                let _release = FrameRelease(self.duplication.clone());
                pointer_changed = self.update_pointer(&info);

                // 新建会话的首帧可能是未初始化的全黑纹理（AccumulatedFrames/LastPresentTime 均为 0）。
                let initialized = info.AccumulatedFrames > 0 || info.LastPresentTime != 0;
                if initialized {
                    if let Some(res) = resource {
                        let texture: ID3D11Texture2D = res.cast()?;
                        self.blit_to(texture, dst, bounds)?;
                        fresh = true;
                    }
                }
            }
            Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
            Err(err) => return Err(err.into()),
        }

        if fresh {
            if draw_cursor && self.cursor.visible {
                self.composite_cursor(dst, bounds);
            }
            self.delivered = true;
            return Ok(true);
        }

        // 桌面静止但鼠标移动/光标形状变化时也必须产出新帧，否则鼠标轨迹不会进入视频。
        // 先从 staging 恢复干净桌面底图（避免上一帧光标残影），再按最新指针位置合成光标。
        if draw_cursor && pointer_changed && self.has_content {
            self.readback_staging(dst, bounds)?;
            if self.cursor.visible {
                self.composite_cursor(dst, bounds);
            }
            self.delivered = true;
            return Ok(true);
        }

        // warm-up 已缓存但尚未交付的首帧：即使桌面与光标都静止也先输出一帧，
        // 保证静止桌面录制一开始就有完整画面，后续鼠标移动可直接走指针增量帧。
        if self.has_content && !self.delivered {
            self.readback_staging(dst, bounds)?;
            if draw_cursor && self.cursor.visible {
                self.composite_cursor(dst, bounds);
            }
            self.delivered = true;
            return Ok(true);
        }
        Ok(false)
    }

    fn update_pointer(&mut self, info: &DXGI_OUTDUPL_FRAME_INFO) -> bool {
        let mut changed = false;
        if info.PointerPosition.Visible.as_bool() {
            let pos = (
                info.PointerPosition.Position.x,
                info.PointerPosition.Position.y,
            );
            if !self.cursor.visible || self.cursor.position != pos {
                changed = true;
            }
            self.cursor.visible = true;
            self.cursor.position = pos;
        } else {
            if self.cursor.visible {
                changed = true;
            }
            self.cursor.visible = false;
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
            debug!("GetFramePointerShape failed, cursor skipped this frame");
            return changed;
        }
        let shape_type = shape_info.Type as i32;
        if self.cursor.shape_type != shape_type
            || self.cursor.info != shape_info
            || self.cursor.shape != shape
        {
            changed = true;
        }
        self.cursor.shape_type = shape_type;
        self.cursor.info = shape_info;
        self.cursor.shape = shape;
        changed
    }

    fn copy_dims(&self) -> Option<(u32, u32, usize, usize)> {
        let left = (self.region.x - self.output_rect.x).max(0) as u32;
        let top = (self.region.y - self.output_rect.y).max(0) as u32;
        let right = (left + self.region.width).min(self.tex_w);
        let bottom = (top + self.region.height).min(self.tex_h);
        if right <= left || bottom <= top {
            return None;
        }
        Some((left, top, (right - left) as usize, (bottom - top) as usize))
    }

    /// 把桌面纹理中与录制选区相交的部分复制进 staging（不读回 CPU）。
    fn cache_texture(&mut self, texture: ID3D11Texture2D) -> Result<(), CaptureError> {
        let Some((left, top, copy_w, copy_h)) = self.copy_dims() else {
            return Ok(());
        };
        let region = D3D11_BOX {
            left,
            top,
            front: 0,
            right: left + copy_w as u32,
            bottom: top + copy_h as u32,
            back: 1,
        };
        unsafe {
            self.context.CopySubresourceRegion(
                &self.staging,
                0,
                0,
                0,
                0,
                &texture,
                0,
                Some(&region),
            );
        }
        self.has_content = true;
        Ok(())
    }

    fn blit_to(
        &mut self,
        texture: ID3D11Texture2D,
        dst: &mut CapturedFrame,
        bounds: PhysicalRect,
    ) -> Result<(), CaptureError> {
        self.cache_texture(texture)?;
        if !self.has_content {
            return Ok(());
        }
        let Some((_, _, copy_w, copy_h)) = self.copy_dims() else {
            return Ok(());
        };
        self.copy_staging_to_frame(dst, bounds, copy_w, copy_h)?;
        Ok(())
    }

    fn readback_staging(
        &mut self,
        dst: &mut CapturedFrame,
        bounds: PhysicalRect,
    ) -> Result<(), CaptureError> {
        let Some((_, _, copy_w, copy_h)) = self.copy_dims() else {
            return Ok(());
        };
        self.copy_staging_to_frame(dst, bounds, copy_w, copy_h)
    }

    fn copy_staging_to_frame(
        &mut self,
        dst: &mut CapturedFrame,
        bounds: PhysicalRect,
        copy_w: usize,
        copy_h: usize,
    ) -> Result<(), CaptureError> {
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
            if offset + row_bytes > dst.bgra.len() {
                break;
            }
            unsafe {
                std::ptr::copy_nonoverlapping(src, dst.bgra[offset..].as_mut_ptr(), row_bytes);
            }
        }

        unsafe {
            self.context.Unmap(&self.staging, 0);
        }
        Ok(())
    }

    fn composite_cursor(&self, dst: &mut CapturedFrame, bounds: PhysicalRect) {
        let cursor = &self.cursor;
        if cursor.shape.is_empty() {
            return;
        }
        let origin_x = self.output_rect.x + cursor.position.0 - bounds.x;
        let origin_y = self.output_rect.y + cursor.position.1 - bounds.y;
        composite_pointer(
            &mut dst.bgra,
            bounds.width as usize,
            bounds.height as usize,
            origin_x,
            origin_y,
            &cursor.shape,
            &cursor.info,
            cursor.shape_type,
        );
    }
}

/// 将 DXGI 指针形状合成到 BGRA 帧：支持单色 AND/XOR、32bpp 预乘彩色与 masked color。
#[allow(clippy::too_many_arguments)]
fn composite_pointer(
    dst: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    origin_x: i32,
    origin_y: i32,
    shape: &[u8],
    info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    shape_type: i32,
) {
    if dst_w == 0 || dst_h == 0 || dst.len() < dst_w * dst_h * 4 {
        return;
    }
    if info.Width == 0 || info.Height == 0 || shape.is_empty() {
        return;
    }
    if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 {
        composite_monochrome_pointer(dst, dst_w, dst_h, origin_x, origin_y, shape, info);
    } else if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 {
        composite_color_pointer(dst, dst_w, dst_h, origin_x, origin_y, shape, info);
    } else if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 {
        composite_masked_color_pointer(dst, dst_w, dst_h, origin_x, origin_y, shape, info);
    }
}

fn composite_monochrome_pointer(
    dst: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    origin_x: i32,
    origin_y: i32,
    shape: &[u8],
    info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO,
) {
    let mask_w = info.Width as usize;
    let full_h = info.Height as usize;
    let pitch = if info.Pitch == 0 {
        mask_w.div_ceil(32) * 4
    } else {
        info.Pitch as usize
    };
    if mask_w == 0 || full_h == 0 || pitch == 0 {
        return;
    }
    // 规范布局为 AND mask + 同尺寸 XOR mask（各 Height 行）；同时兼容 Height 已含两份 mask 的驱动。
    let (mask_h, mask_bytes) = if shape.len() >= pitch.saturating_mul(full_h).saturating_mul(2) {
        (full_h, pitch * full_h)
    } else if full_h >= 2 && shape.len() >= pitch.saturating_mul(full_h) {
        (full_h / 2, pitch * (full_h / 2))
    } else {
        return;
    };
    if mask_bytes == 0 || shape.len() < mask_bytes * 2 {
        return;
    }
    let and_mask = &shape[..mask_bytes];
    let xor_mask = &shape[mask_bytes..mask_bytes * 2];

    for row in 0..mask_h {
        let dst_y = origin_y + row as i32;
        if dst_y < 0 || dst_y >= dst_h as i32 {
            continue;
        }
        let row_off = row * pitch;
        for col in 0..mask_w {
            let dst_x = origin_x + col as i32;
            if dst_x < 0 || dst_x >= dst_w as i32 {
                continue;
            }
            let byte_idx = row_off + col / 8;
            if byte_idx >= mask_bytes {
                break;
            }
            let bit = 7 - (col & 7);
            let and_bit = (and_mask[byte_idx] >> bit) & 1;
            let xor_bit = (xor_mask[byte_idx] >> bit) & 1;
            if and_bit == 1 && xor_bit == 0 {
                continue;
            }
            let dst_idx = (dst_y as usize * dst_w + dst_x as usize) * 4;
            let base = if and_bit == 1 {
                [dst[dst_idx], dst[dst_idx + 1], dst[dst_idx + 2]]
            } else {
                [0, 0, 0]
            };
            for channel in 0..3 {
                dst[dst_idx + channel] = if xor_bit == 1 {
                    255 - base[channel]
                } else {
                    base[channel]
                };
            }
            dst[dst_idx + 3] = 255;
        }
    }
}

fn composite_color_pointer(
    dst: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    origin_x: i32,
    origin_y: i32,
    shape: &[u8],
    info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO,
) {
    let shape_w = info.Width as usize;
    let shape_h = info.Height as usize;
    let pitch = if info.Pitch == 0 {
        shape_w * 4
    } else {
        info.Pitch as usize
    };
    if pitch < shape_w * 4 || shape.len() < pitch.saturating_mul(shape_h) {
        return;
    }

    for row in 0..shape_h {
        let dst_y = origin_y + row as i32;
        if dst_y < 0 || dst_y >= dst_h as i32 {
            continue;
        }
        for col in 0..shape_w {
            let dst_x = origin_x + col as i32;
            if dst_x < 0 || dst_x >= dst_w as i32 {
                continue;
            }
            let src = row * pitch + col * 4;
            let alpha = shape[src + 3] as u32;
            if alpha == 0 {
                continue;
            }
            let dst_idx = (dst_y as usize * dst_w + dst_x as usize) * 4;
            // DXGI 彩色光标为预乘 alpha：dst = src + dst * (1 - a)。
            let inv = 255 - alpha;
            for channel in 0..3 {
                let value = shape[src + channel] as u32 + dst[dst_idx + channel] as u32 * inv / 255;
                dst[dst_idx + channel] = value.min(255) as u8;
            }
            dst[dst_idx + 3] = 255;
        }
    }
}

fn composite_masked_color_pointer(
    dst: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    origin_x: i32,
    origin_y: i32,
    shape: &[u8],
    info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO,
) {
    let shape_w = info.Width as usize;
    let shape_h = info.Height as usize;
    let pitch = if info.Pitch == 0 {
        shape_w * 4
    } else {
        info.Pitch as usize
    };
    if pitch < shape_w * 4 || shape.len() < pitch.saturating_mul(shape_h) {
        return;
    }

    for row in 0..shape_h {
        let dst_y = origin_y + row as i32;
        if dst_y < 0 || dst_y >= dst_h as i32 {
            continue;
        }
        for col in 0..shape_w {
            let dst_x = origin_x + col as i32;
            if dst_x < 0 || dst_x >= dst_w as i32 {
                continue;
            }
            let src = row * pitch + col * 4;
            let mask = shape[src + 3];
            let dst_idx = (dst_y as usize * dst_w + dst_x as usize) * 4;
            if mask == 0 {
                // mask=0：RGB 直接替换屏幕像素。
                dst[dst_idx..dst_idx + 3].copy_from_slice(&shape[src..src + 3]);
            } else {
                // mask=0xFF：RGB 与屏幕像素异或。
                for channel in 0..3 {
                    dst[dst_idx + channel] ^= shape[src + channel];
                }
            }
            dst[dst_idx + 3] = 255;
        }
    }
}

/// 面向录屏的常驻 DXGI 采集器。
pub struct DxgiRegionCapturer {
    bounds: PhysicalRect,
    outputs: Vec<OutputSession>,
    has_frame: bool,
}

impl DxgiRegionCapturer {
    /// 为 `bounds` 建立覆盖所有相交输出的复制会话。
    ///
    /// 任何一步失败都返回 `Err`，由调用方回落到 GDI 采集。
    pub fn new(bounds: PhysicalRect) -> Result<Self, CaptureError> {
        if bounds.is_empty() {
            return Err(CaptureError::NoMonitors);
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
                    has_content: false,
                    delivered: false,
                });
            }
        }

        if outputs.is_empty() {
            return Err(CaptureError::DxgiUnavailable(
                "no DXGI output intersects the recording region".into(),
            ));
        }

        let mut capturer = Self {
            bounds,
            outputs,
            has_frame: false,
        };
        capturer.warm_up();
        Ok(capturer)
    }

    /// 等待首个真实帧，避免录制开头出现纯黑画面。桌面完全静止时允许超时后继续。
    fn warm_up(&mut self) {
        let deadline = Instant::now() + FIRST_FRAME_BUDGET;
        while Instant::now() < deadline {
            let mut got = false;
            for session in &mut self.outputs {
                let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut resource: Option<IDXGIResource> = None;
                match unsafe {
                    session
                        .duplication
                        .AcquireNextFrame(30, &mut info, &mut resource)
                } {
                    Ok(()) => {
                        let _release = FrameRelease(session.duplication.clone());
                        session.update_pointer(&info);
                        if info.AccumulatedFrames > 0 || info.LastPresentTime != 0 {
                            if let Some(res) = resource {
                                if let Ok(texture) = res.cast::<ID3D11Texture2D>() {
                                    let _ = session.cache_texture(texture);
                                }
                            }
                            got = true;
                        }
                    }
                    Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
                    Err(err) => {
                        debug!("dxgi warm-up acquire failed: {err}");
                        return;
                    }
                }
            }
            if got {
                self.has_frame = true;
                return;
            }
        }
        warn!("dxgi warm-up timed out (desktop static), first frames may repeat");
    }

    pub const fn bounds(&self) -> PhysicalRect {
        self.bounds
    }

    /// 本次采集覆盖的输出数量（选区跨屏时 > 1）。
    pub fn output_count(&self) -> usize {
        self.outputs.len()
    }

    /// 抓一帧到 `dst`。
    ///
    /// 返回 `true` 表示至少一个输出产生了新内容；返回 `false` 表示整块选区这一拍都没有变化，
    /// `dst` 保持上一次的内容，调用方应复用上一帧。
    pub fn capture_into(
        &mut self,
        dst: &mut CapturedFrame,
        draw_cursor: bool,
    ) -> Result<bool, CaptureError> {
        let expected = self.bounds.width as usize * self.bounds.height as usize * 4;
        if dst.bgra.len() != expected {
            dst.bgra.resize(expected, 0);
        }
        dst.bounds = self.bounds;

        let mut fresh = false;
        for session in &mut self.outputs {
            fresh |= session.refresh(dst, self.bounds, draw_cursor)?;
        }
        if fresh {
            self.has_frame = true;
        }
        Ok(fresh)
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

    #[test]
    fn composites_monochrome_cursor_with_and_xor_masks() {
        // 2×2 BGRA 背景，BGR 与 alpha 均为 255。
        let mut dst = vec![
            10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255,
        ];
        // AND mask（前 8 字节）与 XOR mask（后 8 字节）：Pitch=4，每 mask 2 行。
        let mut shape = vec![0u8; 16];
        shape[0] = 0x80; // row0 col0：AND=1，col1：AND=0
        shape[4] = 0x40; // row1 col0：AND=0，col1：AND=1
        shape[8] = 0x80; // row0 col0：XOR=1，col1：XOR=0
        shape[12] = 0x40; // row1 col0：XOR=0，col1：XOR=1
        let info = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32,
            Width: 2,
            Height: 2,
            Pitch: 4,
            ..Default::default()
        };
        composite_pointer(&mut dst, 2, 2, 0, 0, &shape, &info, info.Type as i32);

        // (0,0) 反色；(0,1)/(1,0) 置黑；(1,1) 反色。
        assert_eq!(&dst[0..4], &[245, 235, 225, 255]);
        assert_eq!(&dst[4..8], &[0, 0, 0, 255]);
        assert_eq!(&dst[8..12], &[0, 0, 0, 255]);
        assert_eq!(&dst[12..16], &[155, 145, 135, 255]);
    }

    #[test]
    fn composites_masked_color_cursor_replace_and_xor() {
        let mut dst = vec![0u8; 8];
        dst[0..4].copy_from_slice(&[9, 9, 9, 255]);
        dst[4..8].copy_from_slice(&[1, 2, 3, 255]);
        let shape = vec![
            1, 2, 3, 0, // mask=0：RGB 直接替换
            0x10, 0x20, 0x30, 0xFF, // mask=0xFF：与屏幕像素异或
        ];
        let info = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32,
            Width: 2,
            Height: 1,
            Pitch: 8,
            ..Default::default()
        };
        composite_pointer(&mut dst, 2, 1, 0, 0, &shape, &info, info.Type as i32);
        assert_eq!(&dst[0..4], &[1, 2, 3, 255]);
        assert_eq!(&dst[4..8], &[0x11, 0x22, 0x33, 255]);
    }
}
