//! 应用图标预设变体、自定义图标导入与窗口/托盘图标运行时同步模块。
//!
//! 零额外体积开销：所有内置图标变体均从已内嵌的 `assets/icon.png` 按像素着色派生，
//! 同时支持用户导入任意本地 PNG/JPG/BMP/WebP/ICO 图标并持久化到 `<DataDir>/custom_icon.png`。

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rustpin_core::Rgba;

use crate::config::AppConfig;

/// 内置应用图标预设键名（顺序与设置中心「应用图标」行一致）。
pub const ICON_PRESETS: [&str; 5] = ["default", "light", "violet", "emerald", "coral"];

const BASE_ICON_PNG: &[u8] = include_bytes!("../../../../assets/icon.png");
const CUSTOM_ICON_FILENAME: &str = "custom_icon.png";
const NORMALIZED_ICON_SIZE: u32 = 64;

struct BaseIconRgba {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn base_icon() -> &'static BaseIconRgba {
    static BASE: OnceLock<BaseIconRgba> = OnceLock::new();
    BASE.get_or_init(|| decode_png_rgba(BASE_ICON_PNG).unwrap_or_else(fallback_icon_rgba))
}

fn fallback_icon_rgba() -> BaseIconRgba {
    let size = 32u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for px in rgba.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[0x25, 0x89, 0xFF, 0xFF]);
    }
    BaseIconRgba {
        width: size,
        height: size,
        rgba,
    }
}

fn decode_png_rgba(bytes: &[u8]) -> Option<BaseIconRgba> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let raw = &buf[..info.buffer_size()];
    let w = info.width;
    let h = info.height;
    let count = (w as usize).checked_mul(h as usize)?;
    let mut rgba = Vec::with_capacity(count * 4);
    match info.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(raw),
        png::ColorType::Rgb => {
            for px in raw.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for px in raw.as_chunks::<2>().0 {
                rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        png::ColorType::Grayscale => {
            for &g in raw {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        png::ColorType::Indexed => return None,
    }
    if rgba.len() < count * 4 {
        return None;
    }
    rgba.truncate(count * 4);
    Some(BaseIconRgba {
        width: w,
        height: h,
        rgba,
    })
}

fn resize_square_rgba(src_w: u32, src_h: u32, src: &[u8], dst_size: u32) -> Vec<u8> {
    if src_w == 0 || src_h == 0 || dst_size == 0 {
        return Vec::new();
    }
    // 居中裁切为正方形，避免非 1:1 图片被拉伸变形。
    let side = src_w.min(src_h);
    let crop_x = (src_w - side) / 2;
    let crop_y = (src_h - side) / 2;
    let mut out = vec![0u8; (dst_size as usize) * (dst_size as usize) * 4];
    let scale = side as f32 / dst_size as f32;
    let sw = src_w as usize;
    let max_x = (src_w - 1) as f32;
    let max_y = (src_h - 1) as f32;

    for dy in 0..dst_size {
        let fy = (crop_y as f32 + (dy as f32 + 0.5) * scale - 0.5).clamp(0.0, max_y);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(src_h as usize - 1);
        let wy = fy - y0 as f32;
        for dx in 0..dst_size {
            let fx = (crop_x as f32 + (dx as f32 + 0.5) * scale - 0.5).clamp(0.0, max_x);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(src_w as usize - 1);
            let wx = fx - x0 as f32;

            let i00 = (y0 * sw + x0) * 4;
            let i10 = (y0 * sw + x1) * 4;
            let i01 = (y1 * sw + x0) * 4;
            let i11 = (y1 * sw + x1) * 4;
            let dst_i = ((dy * dst_size + dx) as usize) * 4;
            for c in 0..4 {
                let top = f32::from(src[i00 + c]) * (1.0 - wx) + f32::from(src[i10 + c]) * wx;
                let bot = f32::from(src[i01 + c]) * (1.0 - wx) + f32::from(src[i11 + c]) * wx;
                out[dst_i + c] = (top * (1.0 - wy) + bot * wy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// 基于内置默认图标按预设方案重着色（星形主色 + 取景框浅色适配）。
fn build_preset_rgba(preset: &str) -> (u32, u32, Vec<u8>) {
    let base = base_icon();
    let mut rgba = resize_square_rgba(base.width, base.height, &base.rgba, NORMALIZED_ICON_SIZE);
    let (star_color, lighten_frame): (Option<Rgba>, bool) = match preset {
        "light" => (None, true),
        "violet" => (Some(Rgba::new(0x63, 0x66, 0xF1, 0xFF)), false),
        "emerald" => (Some(Rgba::new(0x10, 0xB9, 0x81, 0xFF)), false),
        "coral" => (Some(Rgba::new(0xF4, 0x3F, 0x5E, 0xFF)), false),
        _ => return (NORMALIZED_ICON_SIZE, NORMALIZED_ICON_SIZE, rgba),
    };

    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a == 0 {
            continue;
        }
        let r = px[0];
        let b = px[2];
        // 原图星标呈鲜明蓝色（B 明显大于 R），其余深灰像素为四角取景框。
        let is_star = i16::from(b) - i16::from(r) > 25;
        if is_star {
            if let Some(target) = star_color {
                let lum = (f32::from(b) / 255.0).clamp(0.65, 1.0);
                px[0] = (f32::from(target.r) * lum).round().clamp(0.0, 255.0) as u8;
                px[1] = (f32::from(target.g) * lum).round().clamp(0.0, 255.0) as u8;
                px[2] = (f32::from(target.b) * lum).round().clamp(0.0, 255.0) as u8;
            }
        } else if lighten_frame {
            px[0] = 0xF3;
            px[1] = 0xF6;
            px[2] = 0xFB;
        }
    }
    (NORMALIZED_ICON_SIZE, NORMALIZED_ICON_SIZE, rgba)
}

/// 返回自定义应用图标在数据目录中的持久化路径。
pub fn custom_icon_path() -> PathBuf {
    AppConfig::app_data_dir().join(CUSTOM_ICON_FILENAME)
}

/// 判断用户是否已经导入过自定义应用图标。
pub fn has_custom_icon() -> bool {
    custom_icon_path().is_file()
}

/// 导入用户选择的本地图片并归一保存为 64×64 PNG 图标文件。
pub fn import_custom_icon(src_path: &Path) -> Result<(), String> {
    let frame = crate::image_editor::decode_local_image(src_path)?;
    let w = frame.width();
    let h = frame.height();
    let mut rgba = vec![0u8; frame.bgra.len()];
    for (s, d) in frame
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
    {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = s[3];
    }
    let normalized = resize_square_rgba(w, h, &rgba, NORMALIZED_ICON_SIZE);
    let mut png_bytes = Vec::new();
    {
        let mut encoder =
            png::Encoder::new(&mut png_bytes, NORMALIZED_ICON_SIZE, NORMALIZED_ICON_SIZE);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("写入图标头失败：{e}"))?;
        writer
            .write_image_data(&normalized)
            .map_err(|e| format!("编码自定义图标失败：{e}"))?;
    }
    let dst = custom_icon_path();
    rustpin_platform::atomic_write_file(&dst, &png_bytes)
        .map_err(|e| format!("保存自定义图标失败：{e}"))?;
    Ok(())
}

/// 解析指定图标键名对应的直通 RGBA8 像素（自定义图标缺失时平滑回退默认图标）。
pub fn resolve_icon_rgba(spec: &str) -> (u32, u32, Vec<u8>) {
    if spec == "custom" {
        if let Ok(bytes) = std::fs::read(custom_icon_path()) {
            if let Some(decoded) = decode_png_rgba(&bytes) {
                let norm = resize_square_rgba(
                    decoded.width,
                    decoded.height,
                    &decoded.rgba,
                    NORMALIZED_ICON_SIZE,
                );
                return (NORMALIZED_ICON_SIZE, NORMALIZED_ICON_SIZE, norm);
            }
        }
    }
    build_preset_rgba(spec)
}

/// 将直通 RGBA8 像素封装为 Slint `Image`（用于设置页图标预览和窗口图标属性）。
pub fn rgba_to_slint_image(width: u32, height: u32, rgba: &[u8]) -> slint::Image {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if width == 0 || height == 0 || rgba.len() < expected {
        return slint::Image::default();
    }
    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
        &rgba[..expected],
        width,
        height,
    );
    slint::Image::from_rgba8(buf)
}

/// 生成 5 套内置预设图标预览与当前自定义图标预览（若已导入）。
pub fn preview_images() -> ([slint::Image; 5], Option<slint::Image>) {
    let presets = std::array::from_fn(|i| {
        let (w, h, rgba) = build_preset_rgba(ICON_PRESETS[i]);
        rgba_to_slint_image(w, h, &rgba)
    });
    let custom = if has_custom_icon() {
        let (w, h, rgba) = resolve_icon_rgba("custom");
        Some(rgba_to_slint_image(w, h, &rgba))
    } else {
        None
    };
    (presets, custom)
}

/// 同步更新系统托盘图标。
pub fn apply_tray_icon(tray: &mut rustpin_platform::TrayIcon, spec: &str) {
    if spec == "default" {
        tray.set_icon_rgba(0, 0, None);
    } else {
        let (w, h, rgba) = resolve_icon_rgba(spec);
        tray.set_icon_rgba(w, h, Some(&rgba));
    }
}

/// 更新原生 Windows 窗口标题栏与任务栏图标（`WM_SETICON`）。
#[cfg(target_os = "windows")]
pub fn apply_window_icon_by_hwnd(hwnd_raw: isize, spec: &str) {
    use std::mem::size_of;
    use std::ptr::null_mut;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS, HDC,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconIndirect, SendMessageW, ICONINFO, ICON_BIG, ICON_SMALL, WM_SETICON,
    };

    let (w, h, rgba) = resolve_icon_rgba(spec);
    let make_hicon = |size: u32| -> Option<isize> {
        let pixels = resize_square_rgba(w, h, &rgba, size);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut bits = null_mut();
            let color_bmp =
                CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
            for (s, d) in pixels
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
            let mask_bmp = CreateBitmap(size as i32, size as i32, 1, 1, None);
            let info = ICONINFO {
                fIcon: true.into(),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask_bmp,
                hbmColor: color_bmp,
            };
            let icon = CreateIconIndirect(&info).ok();
            let _ = DeleteObject(color_bmp);
            let _ = DeleteObject(mask_bmp);
            icon.map(|h| h.0 as isize)
        }
    };

    let hwnd = HWND(hwnd_raw as *mut _);
    if let Some(small) = make_hicon(16) {
        unsafe {
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(small));
        }
    }
    if let Some(big) = make_hicon(32) {
        unsafe {
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(big));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_presets_produce_distinct_valid_rgba() {
        let (_, _, def) = resolve_icon_rgba("default");
        let (_, _, light) = resolve_icon_rgba("light");
        let (_, _, violet) = resolve_icon_rgba("violet");
        let (_, _, emerald) = resolve_icon_rgba("emerald");
        let (_, _, coral) = resolve_icon_rgba("coral");
        let expected = (NORMALIZED_ICON_SIZE * NORMALIZED_ICON_SIZE * 4) as usize;
        assert_eq!(def.len(), expected);
        assert_ne!(def, light);
        assert_ne!(def, violet);
        assert_ne!(violet, emerald);
        assert_ne!(emerald, coral);
    }
}
