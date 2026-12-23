pub mod color;
pub mod error;
pub mod frame;
pub mod geometry;

pub use color::Rgba;
pub use error::CoreError;
pub use frame::{
    copy_bgra_to_rgba_opaque, copy_bgra_to_rgba_opaque_rect, darken_bgra_region, CapturedFrame,
};
pub use geometry::{virtual_bounds, MonitorInfo, PhysicalPoint, PhysicalRect};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{f16_hdr_to_srgb_u8, f16_to_f32};

    #[test]
    fn rect_normalization_and_intersection() {
        let r = PhysicalRect::from_points(PhysicalPoint::new(100, 200), PhysicalPoint::new(40, 80));
        assert_eq!(r, PhysicalRect::new(40, 80, 60, 120));

        let other = PhysicalRect::new(70, 150, 100, 100);
        assert_eq!(
            r.intersect(&other),
            Some(PhysicalRect::new(70, 150, 30, 50))
        );
        assert_eq!(r.intersect(&PhysicalRect::new(200, 200, 10, 10)), None);
    }

    #[test]
    fn rect_clamp_preserves_size_within_bounds() {
        let bounds = PhysicalRect::new(-1920, 0, 3840, 1080);
        let outside = PhysicalRect::new(-2000, 1000, 200, 200);
        assert_eq!(
            outside.clamp_within(&bounds),
            PhysicalRect::new(-1920, 880, 200, 200)
        );
    }

    #[test]
    fn color_formatting_and_hdr_tonemapping() {
        let c = Rgba::new(0x1A, 0x9B, 0xFF, 0xFF);
        assert_eq!(c.to_hex(), "#1A9BFF");
        assert_eq!(c.to_rgb_string(), "rgb(26, 155, 255)");

        assert!((f16_to_f32(0x3C00) - 1.0).abs() < 1e-5);
        assert!((f16_to_f32(0x0000)).abs() < 1e-6);
        assert_eq!(f16_hdr_to_srgb_u8(0x0000), 0);
        assert!(f16_hdr_to_srgb_u8(0x3C00) > 200);
        assert!(f16_hdr_to_srgb_u8(0x4800) > f16_hdr_to_srgb_u8(0x3C00));
    }

    #[test]
    fn frame_crop_and_png_encoding() {
        let bounds = PhysicalRect::new(-100, 50, 4, 4);
        let mut bgra = vec![0u8; 4 * 4 * 4];
        let idx = (2 * 4 + 1) * 4;
        bgra[idx..idx + 4].copy_from_slice(&[0x33, 0x22, 0x11, 0xFF]);

        let frame = CapturedFrame::new(bounds, bgra).unwrap();
        assert_eq!(
            frame.pixel_at_global(PhysicalPoint::new(-99, 52)),
            Some(Rgba::new(0x11, 0x22, 0x33, 0xFF))
        );

        let cropped = frame.crop_global(PhysicalRect::new(-99, 52, 2, 2)).unwrap();
        assert_eq!(cropped.width(), 2);
        assert_eq!(cropped.height(), 2);
        assert_eq!(
            cropped.pixel_at_local(0, 0),
            Some(Rgba::new(0x11, 0x22, 0x33, 0xFF))
        );

        let png_bytes = cropped.encode_png().unwrap();
        assert_eq!(&png_bytes[0..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn darken_and_bgra_to_rgba_helpers_match_expected_pixels() {
        let frame = CapturedFrame::new(
            PhysicalRect::new(0, 0, 2, 2),
            vec![
                200, 100, 50, 0, 255, 255, 255, 0, // row 0
                10, 20, 30, 0, 0, 128, 255, 0, // row 1
            ],
        )
        .unwrap();
        let mut dark = vec![0u8; 2 * 2 * 4];
        darken_bgra_region(&frame, 0, 0, 2, 2, &mut dark);
        assert_eq!(dark[0..4], [107, 53, 26, 255]);
        assert_eq!(dark[4..8], [137, 137, 137, 255]);

        let mut rgba = vec![0u8; 2 * 2 * 4];
        copy_bgra_to_rgba_opaque(&frame.bgra, &mut rgba);
        assert_eq!(rgba[0..4], [50, 100, 200, 255]);

        let mut partial = vec![0u8; 2 * 2 * 4];
        copy_bgra_to_rgba_opaque_rect(
            &frame.bgra,
            &mut partial,
            2,
            2,
            PhysicalRect::new(1, 1, 1, 1),
        );
        assert_eq!(partial[0..4], [0, 0, 0, 0]);
        assert_eq!(partial[12..16], [255, 128, 0, 255]);
    }
}
