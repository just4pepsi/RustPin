use rustpin_core::color::f16_hdr_to_srgb_u8;
use rustpin_core::{CapturedFrame, PhysicalRect};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
    DXGI_MODE_ROTATION_IDENTITY,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory1, IDXGIOutput1, IDXGIOutput5,
    IDXGIOutputDuplication, IDXGIResource, DXGI_ERROR_NOT_FOUND, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_OUTDUPL_FRAME_INFO,
};

use crate::error::CaptureError;

const SUPPORTED_HDR_FORMATS: &[DXGI_FORMAT] =
    &[DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT];

struct FrameReleaseGuard<'a>(&'a IDXGIOutputDuplication);

impl Drop for FrameReleaseGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.ReleaseFrame();
        }
    }
}

pub fn capture_dxgi(virtual_bounds: PhysicalRect) -> Result<CapturedFrame, CaptureError> {
    if virtual_bounds.is_empty() {
        return Err(CaptureError::NoMonitors);
    }

    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    let mut canvas =
        vec![0u8; (virtual_bounds.width as usize) * (virtual_bounds.height as usize) * 4];
    let mut captured_outputs = 0usize;

    let mut adapter_idx = 0u32;
    loop {
        let adapter = match unsafe { factory.EnumAdapters1(adapter_idx) } {
            Ok(a) => a,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(e.into()),
        };
        adapter_idx += 1;

        let mut output_idx = 0u32;
        let mut device_pair: Option<(ID3D11Device, ID3D11DeviceContext)> = None;

        loop {
            let output = match unsafe { adapter.EnumOutputs(output_idx) } {
                Ok(o) => o,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(e.into()),
            };
            output_idx += 1;

            let desc = unsafe { output.GetDesc()? };
            if !desc.AttachedToDesktop.as_bool() {
                continue;
            }
            // 竖屏/旋转屏幕的输出帧为未旋转传感器方向，交由 GDI 兜底保证坐标严格对齐。
            if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY {
                return Err(CaptureError::DxgiUnavailable(
                    "rotated display uses GDI fallback".into(),
                ));
            }

            let (device, context) = match &device_pair {
                Some(pair) => pair,
                None => {
                    let base_adapter: IDXGIAdapter = adapter.cast()?;
                    device_pair = Some(create_d3d11_device(&base_adapter)?);
                    device_pair.as_ref().unwrap()
                }
            };

            let duplication = create_duplication(&output, device)?;
            let r = desc.DesktopCoordinates;
            let output_rect = PhysicalRect::from_ltrb(r.left, r.top, r.right, r.bottom);
            capture_output_into(
                device,
                context,
                &duplication,
                output_rect,
                virtual_bounds,
                &mut canvas,
            )?;
            captured_outputs += 1;
        }
    }

    if captured_outputs == 0 {
        return Err(CaptureError::DxgiUnavailable(
            "no DXGI desktop outputs captured".into(),
        ));
    }

    Ok(CapturedFrame::new(virtual_bounds, canvas)?)
}

fn create_d3d11_device(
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
        (Some(d), Some(c)) => Ok((d, c)),
        _ => Err(CaptureError::DxgiUnavailable(
            "D3D11CreateDevice returned null interface".into(),
        )),
    }
}

fn create_duplication(
    output: &windows::Win32::Graphics::Dxgi::IDXGIOutput,
    device: &ID3D11Device,
) -> Result<IDXGIOutputDuplication, CaptureError> {
    // 优先使用 DuplicateOutput1 以支持 HDR 显示器的 FP16 帧缓冲采集。
    if let Ok(output5) = output.cast::<IDXGIOutput5>() {
        if let Ok(dupl) = unsafe { output5.DuplicateOutput1(device, 0, SUPPORTED_HDR_FORMATS) } {
            return Ok(dupl);
        }
    }
    let output1: IDXGIOutput1 = output.cast()?;
    let dupl = unsafe { output1.DuplicateOutput(device)? };
    Ok(dupl)
}

fn capture_output_into(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    duplication: &IDXGIOutputDuplication,
    output_rect: PhysicalRect,
    virtual_bounds: PhysicalRect,
    dst_bgra: &mut [u8],
) -> Result<(), CaptureError> {
    // 新建的桌面复制对象在 DWM 未提交实际桌面画面前，可能返回 AccumulatedFrames == 0（仅光标更新）
    // 或 LastPresentTime == 0（未初始化全黑纹理），必须跳过并在超时后回退到 GDI。
    for _ in 0..3 {
        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;

        match unsafe { duplication.AcquireNextFrame(30, &mut frame_info, &mut resource) } {
            Ok(()) => {
                let _release = FrameReleaseGuard(duplication);
                if frame_info.AccumulatedFrames == 0 || frame_info.LastPresentTime == 0 {
                    continue;
                }
                let Some(res) = resource else {
                    continue;
                };
                let gpu_tex: ID3D11Texture2D = res.cast()?;
                copy_texture_into(
                    device,
                    context,
                    &gpu_tex,
                    output_rect,
                    virtual_bounds,
                    dst_bgra,
                )?;
                return Ok(());
            }
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => continue,
            Err(e) => return Err(e.into()),
        }
    }

    Err(CaptureError::DxgiUnavailable(
        "timed out acquiring initial DXGI frame".into(),
    ))
}

fn copy_texture_into(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    gpu_tex: &ID3D11Texture2D,
    output_rect: PhysicalRect,
    virtual_bounds: PhysicalRect,
    dst_bgra: &mut [u8],
) -> Result<(), CaptureError> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { gpu_tex.GetDesc(&mut desc) };

    let staging_desc = D3D11_TEXTURE2D_DESC {
        Width: desc.Width,
        Height: desc.Height,
        MipLevels: 1,
        ArraySize: 1,
        Format: desc.Format,
        SampleDesc: desc.SampleDesc,
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };

    let mut staging: Option<ID3D11Texture2D> = None;
    unsafe {
        device.CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
    }
    let staging = staging.ok_or_else(|| {
        CaptureError::DxgiUnavailable("CreateTexture2D returned null staging texture".into())
    })?;

    unsafe {
        context.CopyResource(&staging, gpu_tex);
    }

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe {
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
    }

    let copy_result = blit_mapped_to_virtual(
        &mapped,
        desc.Format,
        desc.Width,
        desc.Height,
        output_rect,
        virtual_bounds,
        dst_bgra,
    );

    unsafe {
        context.Unmap(&staging, 0);
    }
    copy_result
}

fn blit_mapped_to_virtual(
    mapped: &D3D11_MAPPED_SUBRESOURCE,
    format: DXGI_FORMAT,
    tex_w: u32,
    tex_h: u32,
    output_rect: PhysicalRect,
    virtual_bounds: PhysicalRect,
    dst_bgra: &mut [u8],
) -> Result<(), CaptureError> {
    let Some(clipped) = output_rect.intersect(&virtual_bounds) else {
        return Ok(());
    };

    let src_x0 = (clipped.x - output_rect.x) as usize;
    let src_y0 = (clipped.y - output_rect.y) as usize;
    let dst_x0 = (clipped.x - virtual_bounds.x) as usize;
    let dst_y0 = (clipped.y - virtual_bounds.y) as usize;
    let copy_w = (clipped.width as usize).min(tex_w.saturating_sub(src_x0 as u32) as usize);
    let copy_h = (clipped.height as usize).min(tex_h.saturating_sub(src_y0 as u32) as usize);
    let dst_stride = virtual_bounds.width as usize * 4;
    let src_pitch = mapped.RowPitch as usize;

    match format {
        DXGI_FORMAT_B8G8R8A8_UNORM => {
            for row in 0..copy_h {
                let src_row = unsafe {
                    std::slice::from_raw_parts(
                        (mapped.pData as *const u8).add((src_y0 + row) * src_pitch + src_x0 * 4),
                        copy_w * 4,
                    )
                };
                let dst_start = (dst_y0 + row) * dst_stride + dst_x0 * 4;
                dst_bgra[dst_start..dst_start + copy_w * 4].copy_from_slice(src_row);
            }
            Ok(())
        }
        DXGI_FORMAT_R16G16B16A16_FLOAT => {
            for row in 0..copy_h {
                let src_row = unsafe {
                    std::slice::from_raw_parts(
                        (mapped.pData as *const u8).add((src_y0 + row) * src_pitch + src_x0 * 8),
                        copy_w * 8,
                    )
                };
                let dst_start = (dst_y0 + row) * dst_stride + dst_x0 * 4;
                let dst_row = &mut dst_bgra[dst_start..dst_start + copy_w * 4];
                for (src_px, dst_px) in src_row
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
                {
                    let r = u16::from_le_bytes([src_px[0], src_px[1]]);
                    let g = u16::from_le_bytes([src_px[2], src_px[3]]);
                    let b = u16::from_le_bytes([src_px[4], src_px[5]]);
                    *dst_px = [
                        f16_hdr_to_srgb_u8(b),
                        f16_hdr_to_srgb_u8(g),
                        f16_hdr_to_srgb_u8(r),
                        255,
                    ];
                }
            }
            Ok(())
        }
        other => Err(CaptureError::DxgiUnavailable(format!(
            "unsupported DXGI surface format: {}",
            other.0
        ))),
    }
}
