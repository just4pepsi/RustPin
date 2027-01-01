//! 独立于桌面底图存放的鼠标光标快照与双底无损合成。

use crate::frame::CapturedFrame;
use crate::geometry::{PhysicalPoint, PhysicalRect};

/// 从系统捕获的静态鼠标光标快照（物理屏幕坐标，不污染原始桌面底图）。
///
/// 同时保存「纯黑底」与「纯白底」两次绘制结果，通过线性插值公式
/// `out = clamp(on_black + (on_white - on_black) * dst / 255)` 逐通道无损还原：
/// - 不透明像素（`on_black == on_white`）精确输出光标原色；
/// - 透明像素（`on_black == 0, on_white == 255`）精确保留底图；
/// - 半透明阴影像素（如指针投影）平滑压暗底图；
/// - 反色 XOR 像素（如 `IBeam` 文本竖线、十字光标）精确输出 `255 - dst`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedCursor {
    /// 光标位图在虚拟桌面物理坐标系中的包围矩形（左上角已减去 hotspot）。
    pub bounds: PhysicalRect,
    /// 在纯黑背景 `(0, 0, 0)` 上绘制光标得到的自顶向下 32-bit BGRA 像素。
    pub on_black_bgra: Vec<u8>,
    /// 在纯白背景 `(255, 255, 255)` 上绘制光标得到的自顶向下 32-bit BGRA 像素。
    pub on_white_bgra: Vec<u8>,
}

impl CapturedCursor {
    /// 校验尺寸与双底缓冲长度后构造光标快照。
    pub fn new(
        bounds: PhysicalRect,
        on_black_bgra: Vec<u8>,
        on_white_bgra: Vec<u8>,
    ) -> Option<Self> {
        let expected = (bounds.width as usize)
            .checked_mul(bounds.height as usize)?
            .checked_mul(4)?;
        if bounds.is_empty() || on_black_bgra.len() != expected || on_white_bgra.len() != expected {
            return None;
        }
        Some(Self {
            bounds,
            on_black_bgra,
            on_white_bgra,
        })
    }

    /// 将光标无损合成到目标 BGRA 缓冲上（`dst_origin` 为目标缓冲左上角对应的虚拟桌面坐标）。
    pub fn composite_onto_bgra(
        &self,
        dst_bgra: &mut [u8],
        dst_w: usize,
        dst_h: usize,
        dst_origin: PhysicalPoint,
        clip: Option<PhysicalRect>,
    ) {
        if dst_w == 0 || dst_h == 0 {
            return;
        }
        let dst_bounds = PhysicalRect::new(dst_origin.x, dst_origin.y, dst_w as u32, dst_h as u32);
        let Some(mut area) = self.bounds.intersect(&dst_bounds) else {
            return;
        };
        if let Some(c) = clip {
            let Some(clipped) = area.intersect(&c) else {
                return;
            };
            area = clipped;
        }
        if area.is_empty() {
            return;
        }

        let src_w = self.bounds.width as usize;
        let src_x0 = (area.x - self.bounds.x) as usize;
        let src_y0 = (area.y - self.bounds.y) as usize;
        let dst_x0 = (area.x - dst_origin.x) as usize;
        let dst_y0 = (area.y - dst_origin.y) as usize;
        let rows = area.height as usize;
        let cols = area.width as usize;

        for row in 0..rows {
            let src_row_off = (src_y0 + row) * src_w + src_x0;
            let dst_row_off = (dst_y0 + row) * dst_w + dst_x0;
            for col in 0..cols {
                let si = (src_row_off + col) * 4;
                let di = (dst_row_off + col) * 4;
                if si + 3 >= self.on_black_bgra.len()
                    || si + 3 >= self.on_white_bgra.len()
                    || di + 3 >= dst_bgra.len()
                {
                    continue;
                }
                for ch in 0..3 {
                    let ob = i32::from(self.on_black_bgra[si + ch]);
                    let ow = i32::from(self.on_white_bgra[si + ch]);
                    // 完全透明像素快速跳过，减少对无关背景的写操作。
                    if ob == 0 && ow == 255 {
                        continue;
                    }
                    let bg = i32::from(dst_bgra[di + ch]);
                    let delta = ow - ob;
                    let out = ob + (delta * bg + if delta >= 0 { 127 } else { -127 }) / 255;
                    dst_bgra[di + ch] = out.clamp(0, 255) as u8;
                }
            }
        }
    }

    /// 将光标无损合成到完整 `CapturedFrame` 帧缓冲上。
    pub fn composite_onto_frame(&self, frame: &mut CapturedFrame) {
        let w = frame.width() as usize;
        let h = frame.height() as usize;
        let origin = PhysicalPoint::new(frame.bounds.x, frame.bounds.y);
        self.composite_onto_bgra(&mut frame.bgra, w, h, origin, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_background_composite_handles_opaque_transparent_shadow_and_xor() {
        // 4 个测试像素：0=不透明红, 1=全透明, 2=50%黑阴影, 3=纯反色 XOR
        let on_black = vec![
            0, 0, 255, 255, // 0: 红
            0, 0, 0, 255, // 1: 透明
            0, 0, 0, 255, // 2: 半透明黑阴影
            255, 255, 255, 255, // 3: 反色
        ];
        let on_white = vec![
            0, 0, 255, 255, // 0: 红
            255, 255, 255, 255, // 1: 透明
            128, 128, 128, 255, // 2: 半透明黑阴影 (约 50% 透光)
            0, 0, 0, 255, // 3: 反色
        ];
        let cursor =
            CapturedCursor::new(PhysicalRect::new(1, 0, 4, 1), on_black, on_white).unwrap();

        // 目标底图（带负坐标原点）共 6x1 像素，底色 BGRA = (40, 100, 200, 255)
        let mut frame =
            CapturedFrame::new(PhysicalRect::new(0, 0, 6, 1), [40, 100, 200, 255].repeat(6))
                .unwrap();
        cursor.composite_onto_frame(&mut frame);

        let px = |x: usize| &frame.bgra[x * 4..x * 4 + 4];
        assert_eq!(px(0), &[40, 100, 200, 255]); // 光标外不受影响
        assert_eq!(px(1), &[0, 0, 255, 255]); // 不透明红
        assert_eq!(px(2), &[40, 100, 200, 255]); // 全透明保留底色
        assert!((i32::from(px(3)[0]) - 20).abs() <= 1); // 阴影约减半
        assert!((i32::from(px(3)[1]) - 50).abs() <= 1);
        assert!((i32::from(px(3)[2]) - 100).abs() <= 1);
        assert_eq!(px(4), &[215, 155, 55, 255]); // 反色 255 - bg
        assert_eq!(px(5), &[40, 100, 200, 255]); // 光标外不受影响
    }

    #[test]
    fn composite_respects_clip_and_negative_origin() {
        let on_black = vec![0, 255, 0, 255, 0, 255, 0, 255];
        let on_white = on_black.clone();
        let cursor =
            CapturedCursor::new(PhysicalRect::new(-100, 10, 2, 1), on_black, on_white).unwrap();

        let mut buf = [10u8, 20, 30, 255].repeat(4);
        cursor.composite_onto_bgra(
            &mut buf,
            4,
            1,
            PhysicalPoint::new(-101, 10),
            Some(PhysicalRect::new(-99, 10, 1, 1)),
        );
        // 仅 x = -99（局部下标 2）落在裁剪区内
        assert_eq!(&buf[0..4], &[10, 20, 30, 255]);
        assert_eq!(&buf[4..8], &[10, 20, 30, 255]);
        assert_eq!(&buf[8..12], &[0, 255, 0, 255]);
        assert_eq!(&buf[12..16], &[10, 20, 30, 255]);
    }
}
