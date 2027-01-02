//! 应用图标预设变体、自定义图标导入与窗口/托盘图标运行时同步模块。
//!
//! 所有内置图标均直接由 `assets/` 下的 SVG 矢量源文件按目标像素尺寸通过 `resvg` 无损光栅化，
//! 同时支持用户导入任意本地 PNG/JPG/BMP/WebP/ICO/SVG 图标并持久化到 `<DataDir>/custom_icon.png`。

use std::io::Cursor;
use std::path::{Path, PathBuf};

use crate::config::AppConfig;

const DEFAULT_ICON_SVG: &[u8] = include_bytes!("../../../../assets/icon.svg");
const DEFAULT_DARK_ICON_SVG: &[u8] =
    include_bytes!("../../../../assets/app_icons/default_dark.svg");
const STACK_ICON_SVG: &[u8] = include_bytes!("../../../../assets/app_icons/stack.svg");
const R_RUSTPIN_ICON_SVG: &[u8] = include_bytes!("../../../../assets/app_icons/r_rustpin.svg");
/// 轻量通知态居中极简对勾矢量（叠加在 18% 透明原图标底纹上，高饱和亮绿加粗笔画确保 16×16 槽位醒目清晰）。
const TRAY_CHECK_OVERLAY_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><path d="M8.5 25.5L19.2 36.2L40.0 12.0" fill="none" stroke="#00C853" stroke-width="8.5" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const CUSTOM_ICON_FILENAME: &str = "custom_icon.png";
const NORMALIZED_ICON_SIZE: u32 = 128;

struct DecodedIconRgba {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn fallback_icon_rgba(size: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for px in rgba.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[0x25, 0x89, 0xFF, 0xFF]);
    }
    rgba
}

fn preset_svg_bytes(preset: &str, is_dark: bool) -> &'static [u8] {
    match preset {
        "stack" => STACK_ICON_SVG,
        "r_blue" => R_RUSTPIN_ICON_SVG,
        _ if is_dark => DEFAULT_DARK_ICON_SVG,
        _ => DEFAULT_ICON_SVG,
    }
}

fn decode_png_rgba(bytes: &[u8]) -> Option<DecodedIconRgba> {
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
    Some(DecodedIconRgba {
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

/// 按指定目标尺寸直接从 SVG 矢量源光栅化内置预设图标（`default` 会随深/浅色模式自动切换）。
fn build_preset_rgba_sized(preset: &str, is_dark: bool, size: u32) -> (u32, u32, Vec<u8>) {
    let svg = preset_svg_bytes(preset, is_dark);
    let rgba =
        crate::icons::rasterize_svg(svg, size, size).unwrap_or_else(|| fallback_icon_rgba(size));
    (size, size, rgba)
}

/// 返回自定义应用图标在数据目录中的持久化路径。
pub fn custom_icon_path() -> PathBuf {
    AppConfig::app_data_dir().join(CUSTOM_ICON_FILENAME)
}

/// 判断用户是否已经导入过自定义应用图标。
pub fn has_custom_icon() -> bool {
    custom_icon_path().is_file()
}

/// 导入用户选择的本地图片或 SVG 并归一保存为 128×128 PNG 图标文件。
pub fn import_custom_icon(src_path: &Path) -> Result<(), String> {
    let is_svg = src_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));

    let normalized = if is_svg {
        let bytes = std::fs::read(src_path).map_err(|e| format!("读取 SVG 图标失败：{e}"))?;
        crate::icons::rasterize_svg(&bytes, NORMALIZED_ICON_SIZE, NORMALIZED_ICON_SIZE)
            .ok_or_else(|| "无法解析该 SVG 图标文件".to_string())?
    } else {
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
        resize_square_rgba(w, h, &rgba, NORMALIZED_ICON_SIZE)
    };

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

/// 解析指定图标键名在目标尺寸下的直通 RGBA8 像素（自定义图标缺失时平滑回退默认图标）。
pub fn resolve_icon_rgba_sized(spec: &str, size: u32) -> (u32, u32, Vec<u8>) {
    if spec == "custom" {
        if let Ok(bytes) = std::fs::read(custom_icon_path()) {
            if let Some(decoded) = decode_png_rgba(&bytes) {
                let norm = resize_square_rgba(decoded.width, decoded.height, &decoded.rgba, size);
                return (size, size, norm);
            }
        }
    }
    build_preset_rgba_sized(spec, crate::theme::is_dark(), size)
}

/// 解析指定图标键名对应的直通 RGBA8 像素（默认 128×128）。
pub fn resolve_icon_rgba(spec: &str) -> (u32, u32, Vec<u8>) {
    resolve_icon_rgba_sized(spec, NORMALIZED_ICON_SIZE)
}

/// 将直通 RGBA8 像素封装为 Slint `Image`（用于设置页自定义图标预览）。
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

/// 返回当前自定义应用图标预览（若已导入）。
pub fn custom_preview_image() -> Option<slint::Image> {
    if has_custom_icon() {
        let (w, h, rgba) = resolve_icon_rgba("custom");
        Some(rgba_to_slint_image(w, h, &rgba))
    } else {
        None
    }
}

/// 将原图按比例缩小并靠左下放置，为右上角留出独立角标空间，
/// 再以「透明镂空环 + 珊瑚红小圆点」绘制角标，确保不遮挡内置图标或任意自定义图标，
/// 且在深浅色任务栏背景上都能自然融合。
fn build_badged_tray_icon_rgba(spec: &str, size: u32) -> (u32, u32, Vec<u8>) {
    let base_size = ((size as f32) * 0.82).round().max(12.0) as u32;
    let (_, _, base_rgba) = resolve_icon_rgba_sized(spec, base_size);
    let mut canvas = vec![0u8; (size as usize) * (size as usize) * 4];
    let offset_x = 0u32;
    let offset_y = size.saturating_sub(base_size);
    composite_sub_image_rgba(
        &mut canvas,
        size,
        size,
        &base_rgba,
        base_size,
        offset_x,
        offset_y,
    );
    draw_corner_update_dot_rgba(&mut canvas, size, size);
    (size, size, canvas)
}

fn composite_sub_image_rgba(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    src: &[u8],
    src_size: u32,
    offset_x: u32,
    offset_y: u32,
) {
    let dw = dst_w as usize;
    let sw = src_size as usize;
    for sy in 0..sw {
        let dy = offset_y as usize + sy;
        if dy >= dst_h as usize {
            break;
        }
        for sx in 0..sw {
            let dx = offset_x as usize + sx;
            if dx >= dw {
                break;
            }
            let si = (sy * sw + sx) * 4;
            let di = (dy * dw + dx) * 4;
            dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
}

fn draw_corner_update_dot_rgba(rgba: &mut [u8], width: u32, height: u32) {
    if width < 16 || height < 16 || rgba.len() < (width as usize) * (height as usize) * 4 {
        return;
    }
    let wf = width as f32;
    let hf = height as f32;
    // 小尺寸克制角标 + 透明镂空环：在 16px 托盘槽下约占 3–4px，清晰而不抢戏。
    let dot_r = (wf.min(hf) * 0.125).max(2.4);
    let cutout_r = dot_r + (wf.min(hf) * 0.055).max(1.2);
    let cx = wf - dot_r - wf * 0.03;
    let cy = dot_r + hf * 0.03;
    // 使用与全部蓝系内置图标强区分的珊瑚红。
    let dot_rgb = (0xFFu8, 0x4Du8, 0x4Fu8);
    let w = width as usize;

    for y in 0..height as usize {
        for x in 0..width as usize {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > cutout_r + 0.6 {
                continue;
            }
            let idx = (y * w + x) * 4;
            if dist <= dot_r + 0.5 {
                let cov = (dot_r + 0.5 - dist).clamp(0.0, 1.0);
                // 圆点外缘直接透明抗锯齿过渡到镂空环，避免出现白边/黑边。
                rgba[idx] = dot_rgb.0;
                rgba[idx + 1] = dot_rgb.1;
                rgba[idx + 2] = dot_rgb.2;
                rgba[idx + 3] = (cov * 255.0).round().clamp(0.0, 255.0) as u8;
            } else {
                // 镂空环区域平滑擦除底层图标 alpha，让系统任务栏真实背景透出。
                let fade = ((dist - (cutout_r - 0.6)) / 1.2).clamp(0.0, 1.0);
                let old_a = f32::from(rgba[idx + 3]);
                rgba[idx + 3] = (old_a * fade).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// 构造轻量通知用的托盘图标：原图标淡化至 18% 不透明度作为底纹，正中心叠加高对比度亮绿粗对勾。
fn build_check_tray_icon_rgba(spec: &str, size: u32) -> (u32, u32, Vec<u8>) {
    let (_, _, mut base) = resolve_icon_rgba_sized(spec, size);
    for px in base.as_chunks_mut::<4>().0 {
        px[3] = (f32::from(px[3]) * 0.18).round().clamp(0.0, 255.0) as u8;
    }
    if let Some(overlay) = crate::icons::rasterize_svg(TRAY_CHECK_OVERLAY_SVG, size, size) {
        for (dst, src) in base
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(overlay.as_chunks::<4>().0.iter())
        {
            let sa = f32::from(src[3]) / 255.0;
            if sa <= 0.0 {
                continue;
            }
            let da = f32::from(dst[3]) / 255.0;
            let out_a = sa + da * (1.0 - sa);
            if out_a <= 0.0 {
                continue;
            }
            for c in 0..3 {
                let premul = f32::from(src[c]) * sa + f32::from(dst[c]) * da * (1.0 - sa);
                dst[c] = (premul / out_a).round().clamp(0.0, 255.0) as u8;
            }
            dst[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    (size, size, base)
}

/// 将系统托盘图标临时切换为「淡化原图 + 居中极简对勾」完成态。
pub fn apply_tray_check_icon(tray: &mut rustpin_platform::TrayIcon, spec: &str) {
    let (w, h, rgba) = build_check_tray_icon_rgba(spec, 48);
    tray.set_icon_rgba(w, h, Some(&rgba));
}

/// 同步更新系统托盘图标（直接按 48×48 无损光栅化 SVG，并在有新版本时绘制独立角标）。
pub fn apply_tray_icon_with_badge(
    tray: &mut rustpin_platform::TrayIcon,
    spec: &str,
    has_update: bool,
) {
    if spec == "default" && !crate::theme::is_dark() && !has_update {
        tray.set_icon_rgba(0, 0, None);
    } else if has_update {
        let (w, h, rgba) = build_badged_tray_icon_rgba(spec, 48);
        tray.set_icon_rgba(w, h, Some(&rgba));
    } else {
        let (w, h, rgba) = resolve_icon_rgba_sized(spec, 48);
        tray.set_icon_rgba(w, h, Some(&rgba));
    }
}

/// 更新原生 Windows 窗口标题栏与任务栏图标（`WM_SETICON`，按窗口当前 DPI 直接由 SVG 矢量渲染）。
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

    let hwnd = HWND(hwnd_raw as *mut _);
    // 按窗口所在显示器的真实 DPI 计算目标像素尺寸，避免 150%/200% 缩放下 16/32px 图标被拉伸发糊。
    let scale = crate::floating_ui::window_scale_factor(hwnd);
    let small_size = ((16.0 * scale).round() as u32).clamp(16, 64);
    let big_size = ((32.0 * scale).round() as u32).clamp(32, 128);

    let make_hicon = |size: u32| -> Option<isize> {
        let (_, _, pixels) = resolve_icon_rgba_sized(spec, size);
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
            // 使用全零 1bpp 掩码位图，避免传入 None 产生未初始化透明掩码导致边缘噪点。
            let mask_stride = (size as usize).div_ceil(16) * 2;
            let zero_mask = vec![0u8; mask_stride * size as usize];
            let mask_bmp = CreateBitmap(
                size as i32,
                size as i32,
                1,
                1,
                Some(zero_mask.as_ptr() as *const _),
            );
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

    if let Some(small) = make_hicon(small_size) {
        unsafe {
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(small));
        }
    }
    if let Some(big) = make_hicon(big_size) {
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
        let (_, _, def_light) = build_preset_rgba_sized("default", false, NORMALIZED_ICON_SIZE);
        let (_, _, def_dark) = build_preset_rgba_sized("default", true, NORMALIZED_ICON_SIZE);
        let (_, _, stack) = build_preset_rgba_sized("stack", false, NORMALIZED_ICON_SIZE);
        let (_, _, r_blue) = build_preset_rgba_sized("r_blue", false, NORMALIZED_ICON_SIZE);
        let expected = (NORMALIZED_ICON_SIZE * NORMALIZED_ICON_SIZE * 4) as usize;
        assert_eq!(def_light.len(), expected);
        assert_eq!(def_dark.len(), expected);
        assert_eq!(stack.len(), expected);
        assert_eq!(r_blue.len(), expected);
        assert_ne!(def_light, def_dark);
        assert_ne!(def_light, stack);
        assert_ne!(stack, r_blue);
    }

    #[test]
    fn update_badge_uses_inset_coral_dot_and_transparent_cutout() {
        let (_, _, badged) = build_badged_tray_icon_rgba("default", 48);
        // 角标中心应为高对比度珊瑚红 #FF4D4F。
        let dot_idx = (7 * 48 + 40) * 4;
        assert_eq!(badged[dot_idx + 3], 255);
        assert!(badged[dot_idx] > badged[dot_idx + 2]);

        // 对满铺自定义方块图标，角标周围镂空环应完全透明，避免和底图粘连。
        let mut full_bleed = vec![0u8; 48 * 48 * 4];
        for px in full_bleed.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[0x25, 0x89, 0xFF, 0xFF]);
        }
        draw_corner_update_dot_rgba(&mut full_bleed, 48, 48);
        // 距中心约 7.5px（dot_r=6.0, cutout_r=8.64）处必须为透明镂空。
        let ring_idx = (14 * 48 + 40) * 4;
        assert_eq!(full_bleed[ring_idx + 3], 0);
    }

    #[test]
    fn tray_check_icon_renders_faded_base_with_centered_emerald_check() {
        let (w, h, rgba) = build_check_tray_icon_rgba("default", 48);
        assert_eq!((w, h), (48, 48));
        assert_eq!(rgba.len(), 48 * 48 * 4);
        // 对勾折角中心 (19, 36) 应为高对比度不透明亮绿色 (#00C853)。
        let check_idx = (36 * 48 + 19) * 4;
        assert_eq!(rgba[check_idx + 3], 255);
        assert!(rgba[check_idx + 1] > rgba[check_idx] && rgba[check_idx + 1] > rgba[check_idx + 2]);
        // 左上角原图标取景框笔画区域保留淡化底纹（半透明而非全实心 255）。
        let base_idx = (10 * 48 + 10) * 4;
        assert!(rgba[base_idx + 3] > 0 && rgba[base_idx + 3] < 100);
        // 外部边角保持透明。
        assert_eq!(rgba[3], 0);
    }
}
