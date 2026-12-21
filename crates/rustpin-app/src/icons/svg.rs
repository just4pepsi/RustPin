//! 使用 Windows 原生 Direct2D 按显示尺寸渲染 SVG；活跃期间复用设备上下文并在空闲时统一释放。

use std::cell::RefCell;

use windows::core::Interface;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DeviceContext5, ID2D1Factory1, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_MAP_OPTIONS_READ,
};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::UI::Shell::SHCreateMemStream;

/// 线程级 Direct2D SVG 光栅化上下文，避免首次展开工具栏时重复创建 WARP 设备。
struct SvgRenderer {
    context: ID2D1DeviceContext5,
}

impl SvgRenderer {
    fn new() -> Option<Self> {
        unsafe {
            let mut d3d = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                None,
            )
            .ok()?;
            let dxgi: IDXGIDevice = d3d?.cast().ok()?;
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            let device = factory.CreateDevice(&dxgi).ok()?;
            let context: ID2D1DeviceContext5 = device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
                .ok()?
                .cast()
                .ok()?;
            Some(Self { context })
        }
    }

    fn render_bgra_premul(
        &self,
        svg: &[u8],
        viewport: f32,
        width: u32,
        height: u32,
    ) -> Option<Vec<u8>> {
        unsafe {
            let stream = SHCreateMemStream(Some(svg))?;
            let document = self
                .context
                .CreateSvgDocument(
                    &stream,
                    D2D_SIZE_F {
                        width: viewport,
                        height: viewport,
                    },
                )
                .ok()?;
            let size = D2D_SIZE_U { width, height };
            let mut properties = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                ..Default::default()
            };
            let target = self.context.CreateBitmap(size, None, 0, &properties).ok()?;
            self.context.SetTarget(&target);
            self.context.BeginDraw();
            self.context.Clear(None);
            self.context.SetTransform(&Matrix3x2 {
                M11: width as f32 / viewport,
                M22: height as f32 / viewport,
                ..Default::default()
            });
            self.context.DrawSvgDocument(&document);
            self.context.EndDraw(None, None).ok()?;
            self.context.SetTarget(None);

            properties.bitmapOptions =
                D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
            let readable = self.context.CreateBitmap(size, None, 0, &properties).ok()?;
            readable.CopyFromBitmap(None, &target, None).ok()?;
            let mapped = readable.Map(D2D1_MAP_OPTIONS_READ).ok()?;

            let mut out = vec![0u8; width as usize * height as usize * 4];
            for y in 0..height as usize {
                // 每行有效像素由创建位图的宽度保证，驱动可在行尾补齐 pitch。
                let row = std::slice::from_raw_parts(
                    mapped.bits.add(y * mapped.pitch as usize),
                    width as usize * 4,
                );
                let dst_start = y * width as usize * 4;
                out[dst_start..dst_start + width as usize * 4].copy_from_slice(row);
            }
            readable.Unmap().ok()?;
            Some(out)
        }
    }
}

thread_local! {
    static SVG_RENDERER: RefCell<Option<SvgRenderer>> = const { RefCell::new(None) };
}

fn with_renderer<T>(f: impl FnOnce(&SvgRenderer) -> Option<T>) -> Option<T> {
    SVG_RENDERER.with(|slot| {
        let mut guard = slot.borrow_mut();
        if guard.is_none() {
            *guard = SvgRenderer::new();
        }
        let renderer = guard.as_ref()?;
        f(renderer)
    })
}

/// 释放当前线程持有的 Direct2D SVG 渲染器上下文（供纯托盘待机内存回收调用）。
pub(super) fn release_renderer() {
    SVG_RENDERER.with(|slot| {
        *slot.borrow_mut() = None;
    });
}

/// 渲染彩色 SVG（256×256 视口）为非预乘 RGBA，供应用 Logo 等全彩图标复用。
pub(super) fn rasterize(svg: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || width > 2048 || height > 2048 {
        return None;
    }
    let bgra = with_renderer(|r| r.render_bgra_premul(svg, 256.0, width, height))?;
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    let (src_pixels, _) = bgra.as_chunks::<4>();
    let (dst_pixels, _) = rgba.as_chunks_mut::<4>();
    for (src, dst) in src_pixels.iter().zip(dst_pixels) {
        let alpha = src[3] as u32;
        for channel in 0..3 {
            dst[channel] = (src[2 - channel] as u32 * 255 + alpha / 2)
                .checked_div(alpha)
                .unwrap_or(0)
                .min(255) as u8;
        }
        dst[3] = alpha as u8;
    }
    Some(rgba)
}

/// 渲染 Lucide 24×24 单色描边 SVG 为 Alpha 掩码（1 字节/像素），调用方可任意着色。
pub(super) fn rasterize_icon_mask(svg: &[u8], size: u32) -> Option<Vec<u8>> {
    if size == 0 || size > 512 {
        return None;
    }
    // 部分 Windows Direct2D 版本对 currentColor 解析不一致，统一替换为实色黑再取 Alpha 通道。
    let text = std::str::from_utf8(svg).ok()?;
    let patched = if text.contains("currentColor") {
        std::borrow::Cow::Owned(text.replace("currentColor", "#000000"))
    } else {
        std::borrow::Cow::Borrowed(text)
    };
    let bgra = with_renderer(|r| r.render_bgra_premul(patched.as_bytes(), 24.0, size, size))?;
    let (pixels, _) = bgra.as_chunks::<4>();
    Some(pixels.iter().map(|p| p[3]).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_svg_renders_at_display_size_without_png_fallback() {
        for size in [24, 64, 128] {
            let pixels = rasterize(include_bytes!("../../../../assets/icon.svg"), size, size)
                .expect("Windows 原生 SVG 渲染失败");
            assert_eq!(pixels.len(), size as usize * size as usize * 4);
            assert!(pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[3] > 200 && p[0] > p[2].saturating_add(30)));
            assert_eq!(pixels[3], 0);
        }
    }

    #[test]
    fn lucide_svg_rasterizes_clean_alpha_mask() {
        let mask = rasterize_icon_mask(include_bytes!("../../../../assets/icons/pencil.svg"), 24)
            .expect("Lucide SVG 渲染失败");
        assert_eq!(mask.len(), 24 * 24);
        assert!(mask.iter().filter(|&&a| a > 128).count() > 30);
        assert_eq!(mask[0], 0);
    }
}
