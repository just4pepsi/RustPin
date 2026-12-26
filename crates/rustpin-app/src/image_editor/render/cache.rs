//! 图像编辑器离屏后缓冲、分块标注缓存与缩放视口缓存。

use rustpin_core::{PhysicalPoint, PhysicalRect};

use super::super::state::ImageEditorDoc;

pub struct EditorBackBuffer {
    pixels: Vec<u8>,
    pub(super) width: i32,
    pub(super) height: i32,
}

impl EditorBackBuffer {
    pub fn new(width: i32, height: i32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        Self {
            pixels: vec![0u8; (width as usize) * (height as usize) * 4],
            width,
            height,
        }
    }

    pub fn size(&self) -> (i32, i32) {
        (self.width, self.height)
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }
}

/// 编辑器增量重绘范围：拖拽画布时跳过顶栏/底栏与全部矢量图标重绘，保持高帧率。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderScope {
    Full,
    CanvasOnly,
}

/// 带标注局部图块缓存：向四周预留平滑平移余量，避免带标注拖拽平移时每像素重建图块。
#[derive(Default)]
pub(super) struct AnnotationTileCache {
    frame_epoch: u64,
    canvas_fp: u64,
    src_rect: PhysicalRect,
    pub(super) bgra: Vec<u8>,
}

impl AnnotationTileCache {
    /// 返回 `(像素切片, 缓冲宽度, 缓冲高度, 缓冲左上角在原图中的偏移)`。
    pub(super) fn ensure<'a>(
        &'a mut self,
        doc: &'a ImageEditorDoc,
        vis_src: PhysicalRect,
    ) -> (&'a [u8], usize, usize, PhysicalPoint) {
        if !doc.canvas.has_renderables() {
            return (
                &doc.frame.bgra,
                doc.width() as usize,
                doc.height() as usize,
                PhysicalPoint::new(0, 0),
            );
        }
        let fp = doc.canvas.render_fingerprint();
        let cached_w = self.src_rect.width as usize;
        let cached_h = self.src_rect.height as usize;
        if self.frame_epoch == doc.frame_epoch
            && self.canvas_fp == fp
            && rect_contains(self.src_rect, vis_src)
            && self.bgra.len() == cached_w * cached_h * 4
        {
            return (
                &self.bgra,
                cached_w,
                cached_h,
                PhysicalPoint::new(self.src_rect.x, self.src_rect.y),
            );
        }

        let img_w = doc.width() as i32;
        let img_h = doc.height() as i32;
        let vis_pixels = (vis_src.width as u64) * (vis_src.height as u64);
        let pad = if vis_pixels <= 2_500_000 { 192 } else { 0 };
        let tx0 = (vis_src.x - pad).clamp(0, (img_w - 1).max(0));
        let ty0 = (vis_src.y - pad).clamp(0, (img_h - 1).max(0));
        let tx1 = (vis_src.right() + pad).clamp((tx0 + 1).min(img_w), img_w);
        let ty1 = (vis_src.bottom() + pad).clamp((ty0 + 1).min(img_h), img_h);
        let tile_rect = PhysicalRect::new(
            tx0,
            ty0,
            (tx1 - tx0).max(1) as u32,
            (ty1 - ty0).max(1) as u32,
        );

        let tw = tile_rect.width as usize;
        let th = tile_rect.height as usize;
        let byte_len = tw * th * 4;
        if self.bgra.len() != byte_len {
            self.bgra.resize(byte_len, 0);
        }
        let full_stride = doc.width() as usize * 4;
        let row_bytes = tw * 4;
        for r in 0..th {
            let src_off = (tile_rect.y as usize + r) * full_stride + tile_rect.x as usize * 4;
            let dst_off = r * row_bytes;
            self.bgra[dst_off..dst_off + row_bytes]
                .copy_from_slice(&doc.frame.bgra[src_off..src_off + row_bytes]);
        }
        let origin = PhysicalPoint::new(tile_rect.x, tile_rect.y);
        doc.canvas.render_onto(
            &mut self.bgra,
            tw,
            th,
            origin,
            None,
            Some(PhysicalPoint::new(0, 0)),
        );
        self.frame_epoch = doc.frame_epoch;
        self.canvas_fp = fp;
        self.src_rect = tile_rect;
        (&self.bgra, tw, th, origin)
    }
}

/// 画布视口缩放结果缓存：平移拖拽时原地滚动已有像素，仅重采样新露出的边缘细条；
/// 条带裁切/框选裁剪拖拽时 100% 命中零重采样直接拷贝。
#[derive(Default)]
pub(super) struct ViewportImageCache {
    pub(super) valid: bool,
    pub(super) frame_epoch: u64,
    pub(super) canvas_fp: Option<u64>,
    pub(super) zoom_bits: u32,
    pub(super) canvas_rect: PhysicalRect,
    pub(super) sx: f32,
    pub(super) sy: f32,
    pub(super) img_vis: PhysicalRect,
    pub(super) bgra: Vec<u8>,
}

/// 重采样 X 轴查找表复用缓冲，避免每帧堆分配。
#[derive(Default)]
pub(super) struct ResampleLuts {
    pub(super) box_x: Vec<(usize, usize)>,
    pub(super) bilinear_x: Vec<(usize, usize, u32)>,
    pub(super) nearest_x: Vec<usize>,
}

/// 图像编辑器渲染缓存集合（带标注图块缓存 + 视口滚动平移缓存 + X 轴采样表复用）。
#[derive(Default)]
pub struct CompositeCache {
    pub(super) tile: AnnotationTileCache,
    pub(super) viewport: ViewportImageCache,
    pub(super) luts: ResampleLuts,
}

#[inline]
pub(super) fn rect_contains(outer: PhysicalRect, inner: PhysicalRect) -> bool {
    inner.width > 0
        && inner.height > 0
        && inner.x >= outer.x
        && inner.y >= outer.y
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

/// 计算矩形差集 `outer \ inner`，返回至多 4 个互不重叠的条带矩形。
pub(super) fn rect_difference(
    outer: PhysicalRect,
    inner: PhysicalRect,
) -> [Option<PhysicalRect>; 4] {
    if outer.width == 0 || outer.height == 0 {
        return [None; 4];
    }
    let Some(cut) = outer.intersect(&inner) else {
        return [Some(outer), None, None, None];
    };
    let mut out = [None; 4];
    let mut n = 0;
    if cut.y > outer.y {
        out[n] = Some(PhysicalRect::new(
            outer.x,
            outer.y,
            outer.width,
            (cut.y - outer.y) as u32,
        ));
        n += 1;
    }
    if cut.bottom() < outer.bottom() {
        out[n] = Some(PhysicalRect::new(
            outer.x,
            cut.bottom(),
            outer.width,
            (outer.bottom() - cut.bottom()) as u32,
        ));
        n += 1;
    }
    if cut.x > outer.x {
        out[n] = Some(PhysicalRect::new(
            outer.x,
            cut.y,
            (cut.x - outer.x) as u32,
            cut.height,
        ));
        n += 1;
    }
    if cut.right() < outer.right() {
        out[n] = Some(PhysicalRect::new(
            cut.right(),
            cut.y,
            (outer.right() - cut.right()) as u32,
            cut.height,
        ));
    }
    out
}
