//! 贴图圆角与边框合成单元测试。

use super::*;
use rustpin_core::PhysicalRect;

#[test]
fn pin_corner_radius_rounds_outer_border_and_image_corners() {
    let img_w = 120u32;
    let img_h = 80u32;
    let mut bgra = vec![0u8; (img_w * img_h * 4) as usize];
    for px in bgra.as_chunks_mut::<4>().0 {
        // 纯绿测试图（BGRA）
        *px = [0x00, 0xCC, 0x00, 0xFF];
    }
    let frame = CapturedFrame::new(PhysicalRect::new(0, 0, img_w, img_h), bgra).unwrap();

    let sharp_prefs = PinPrefs {
        elevated_card: true,
        border_color: Some(Rgba::new(0xFF, 0x00, 0x00, 0xFF)),
        border_width: 2,
        corner_radius: 0,
        ..PinPrefs::default()
    };
    let round_prefs = PinPrefs {
        corner_radius: 15, // 对应 30px 物理圆角
        ..sharp_prefs
    };

    let (sw, _, sharp_buf) =
        compose_pin_card_premul(&frame, img_w as i32, img_h as i32, sharp_prefs, true, false);
    let (rw, _, round_buf) =
        compose_pin_card_premul(&frame, img_w as i32, img_h as i32, round_prefs, true, false);
    assert_eq!(sw, rw);

    let m = PinChromeMetrics::for_prefs(round_prefs);
    let cx = m.img_offset_x() as usize;
    let cy = m.img_offset_y() as usize;
    let w = sw as usize;

    // 直角模式下图片左上角首像素为不透明纯绿
    let s_idx = (cy * w + cx) * 4;
    assert_eq!(sharp_buf[s_idx + 1], 0xCC);
    assert_eq!(sharp_buf[s_idx + 3], 0xFF);

    // 圆角模式下图片四角顶角均已对称裁切退让（不再是不透明纯绿像素）
    for (px, py) in [
        (cx, cy),
        (cx + img_w as usize - 1, cy),
        (cx, cy + img_h as usize - 1),
        (cx + img_w as usize - 1, cy + img_h as usize - 1),
    ] {
        let r_idx = (py * w + px) * 4;
        assert_ne!(round_buf[r_idx + 1], 0xCC);
    }
    // 中心像素仍为完整不透明纯绿
    let mid_idx = ((cy + 40) * w + (cx + 60)) * 4;
    assert_eq!(round_buf[mid_idx + 1], 0xCC);
    assert_eq!(round_buf[mid_idx + 3], 0xFF);
}

#[test]
fn save_dialog_guards_deduplicate_pin_and_refcount_topmost_suspend() {
    assert!(!save_dialog_suspend_active());
    {
        let _g1 = SaveDialogTopmostGuard::enter();
        assert!(save_dialog_suspend_active());
        {
            let _g2 = SaveDialogTopmostGuard::enter();
            assert!(save_dialog_suspend_active());
        }
        assert!(save_dialog_suspend_active());
    }
    assert!(!save_dialog_suspend_active());

    let id = u64::MAX - 42;
    let first = PinSaveDialogGuard::try_acquire(id);
    assert!(first.is_some());
    assert!(PinSaveDialogGuard::try_acquire(id).is_none());
    let other = PinSaveDialogGuard::try_acquire(id - 1);
    assert!(other.is_some());
    drop(first);
    assert!(PinSaveDialogGuard::try_acquire(id).is_some());
}
