//! 使用纯 Rust `resvg`（复用 Slint 依赖树）按显示尺寸全平台一致渲染 SVG。

use std::borrow::Cow;

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Tree};

/// `resvg` 无常驻 GPU/WARP 设备上下文，释放回调为空操作。
pub(super) fn release_renderer() {}

fn render_rgba_premul(svg: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let options = Options::default();
    let tree = Tree::from_data(svg, &options).ok()?;
    let mut pixmap = Pixmap::new(width, height)?;
    let size = tree.size();
    let sx = width as f32 / size.width().max(1.0);
    let sy = height as f32 / size.height().max(1.0);
    resvg::render(&tree, Transform::from_scale(sx, sy), &mut pixmap.as_mut());
    Some(pixmap.take())
}

/// 将应用品牌 SVG 光栅化为非预乘 RGBA 像素（`width * height * 4`）。
pub(super) fn rasterize(svg: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || width > 512 || height > 512 {
        return None;
    }
    let mut rgba = render_rgba_premul(svg, width, height)?;
    for px in rgba.as_chunks_mut::<4>().0 {
        let alpha = u32::from(px[3]);
        if alpha > 0 && alpha < 255 {
            for channel in &mut px[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    Some(rgba)
}

/// 渲染 Lucide 24×24 单色描边 SVG 为 Alpha 掩码（1 字节/像素），调用方可任意着色。
pub(super) fn rasterize_icon_mask(svg: &[u8], size: u32) -> Option<Vec<u8>> {
    if size == 0 || size > 512 {
        return None;
    }
    let text = std::str::from_utf8(svg).ok()?;
    let patched = if text.contains("currentColor") {
        Cow::Owned(text.replace("currentColor", "#000000"))
    } else {
        Cow::Borrowed(text)
    };
    let rgba = render_rgba_premul(patched.as_bytes(), size, size)?;
    Some(rgba.as_chunks::<4>().0.iter().map(|p| p[3]).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_svg_renders_at_display_size_without_png_fallback() {
        for size in [24, 64, 128] {
            let pixels = rasterize(include_bytes!("../../../../assets/icon.svg"), size, size)
                .expect("resvg SVG 渲染失败");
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
