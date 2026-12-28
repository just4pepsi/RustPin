//! 基于 Windows Imaging Component (WIC) 的零依赖本地图片文件解码模块。
//!
//! 原生支持 PNG / JPG / JPEG / BMP / GIF / WEBP / TIFF 等格式，直接输出 `CapturedFrame`（BGRA）。

use std::path::Path;

use rustpin_core::{CapturedFrame, PhysicalRect};
use windows::core::HSTRING;
use windows::Win32::Foundation::{GENERIC_READ, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};

use crate::error::PlatformError;

/// 限制单图解码最大像素数，防止恶意或超大图片瞬时耗尽内存。
const MAX_DECODE_PIXELS: u64 = 160_000_000;

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn acquire() -> Result<Self, PlatformError> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(PlatformError::Win32(hr.into()))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// 将指定本地图片文件解码为非预乘 32 位 BGRA [`CapturedFrame`]。
pub fn decode_image_file(path: &Path) -> Result<CapturedFrame, PlatformError> {
    if !path.is_file() {
        return Err(PlatformError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "图片文件不存在",
        )));
    }
    let _com = ComGuard::acquire()?;
    let path_h = HSTRING::from(path.as_os_str());
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromFilename(
            &path_h,
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnLoad,
        )?;
        let frame = decoder.GetFrame(0)?;
        let mut width = 0u32;
        let mut height = 0u32;
        frame.GetSize(&mut width, &mut height)?;
        if width == 0 || height == 0 {
            return Err(PlatformError::Native("图片尺寸无效".into()));
        }
        if (width as u64).saturating_mul(height as u64) > MAX_DECODE_PIXELS {
            return Err(PlatformError::Native("图片分辨率过大，超出安全限制".into()));
        }

        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;

        let stride = width
            .checked_mul(4)
            .ok_or_else(|| PlatformError::Native("图片行跨度溢出".into()))?;
        let total = (stride as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| PlatformError::Native("图片缓冲区大小溢出".into()))?;
        let mut bgra = vec![0u8; total];
        converter.CopyPixels(std::ptr::null(), stride, &mut bgra)?;

        // 编辑器与画布均按不透明 BGRA 底图处理，这里保留原始 alpha（或若全透明则原样交由上层显示）。
        CapturedFrame::new(PhysicalRect::new(0, 0, width, height), bgra)
            .map_err(|e| PlatformError::Native(e.to_string()))
    }
}
