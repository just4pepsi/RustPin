//! 截图辅助视图渲染（选区框架、快捷键提示卡、像素放大镜与标尺、原图 OCR/翻译叠加层）。

mod guide;
mod magnifier_ruler;
mod ocr;
mod region;

pub(super) use guide::{
    compute_shortcut_guide_layout, draw_shortcut_guide, draw_shortcut_guide_with_layout,
};
pub(super) use magnifier_ruler::{
    collect_ruler_bounds, collect_size_editor_bounds, draw_magnifier, draw_pixel_ruler,
    draw_size_editor, magnifier_panel_rect,
};
pub(super) use ocr::{collect_ocr_overlay_bounds, draw_ocr_overlay};
pub(super) use region::{collect_region_frame_bounds, draw_region_frame};
pub(crate) use region::{compute_corner_radius_popover_layout, compute_top_badge_layout};
