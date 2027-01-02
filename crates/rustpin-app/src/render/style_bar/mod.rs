//! 二级样式条脏区收集与渲染入口。

mod bar;
mod font_picker;
mod popup;

pub(super) use bar::draw_style_bar;
pub(crate) use font_picker::{draw_font_family_btn, draw_font_list_popup};

use rustpin_core::PhysicalRect;

use crate::floating_ui::measure_tooltip;
use crate::session::{CaptureSession, PopupLayout};
use crate::theme::ToolbarTheme;

use super::{push_clamped, shadow_bounds};

/// 计算二级样式条按钮的悬浮提示气泡位置：优先朝远离主工具栏一侧弹出，触边自动翻转。
fn compute_style_tooltip_rect(
    session: &CaptureSession,
    layout: &crate::session::StyleBarLayout,
    bar_local: PhysicalRect,
    item_local: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
    tip_size: (i32, i32),
) -> PhysicalRect {
    let (tip_w, tip_h) = tip_size;
    let theme = ToolbarTheme::for_scale(scale);
    let tip_x = (item_local.x + item_local.width as i32 / 2 - tip_w / 2)
        .clamp(8, (mb.width as i32 - tip_w - 8).max(8));
    let tip_gap = theme.tooltip_gap;
    let prefer_above = session
        .toolbar_layout()
        .is_some_and(|tb| tb.bar_rect.y >= layout.bar_rect.bottom());
    let below_y = bar_local.bottom() + tip_gap;
    let above_y = bar_local.y - tip_gap - tip_h;
    let tip_y = if prefer_above {
        if above_y >= 4 {
            above_y
        } else {
            below_y.min((mb.height as i32 - tip_h - 4).max(4))
        }
    } else if below_y + tip_h <= mb.height as i32 - 4 {
        below_y
    } else if above_y >= 4 {
        above_y
    } else {
        below_y.min((mb.height as i32 - tip_h - 4).max(4))
    };
    PhysicalRect::new(tip_x, tip_y, tip_w as u32, tip_h as u32)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collect_style_bar_bounds(
    session: &CaptureSession,
    layout: &crate::session::StyleBarLayout,
    popup: Option<&PopupLayout>,
    mb: PhysicalRect,
    scale: f32,
    mon_local: PhysicalRect,
    out: &mut Vec<PhysicalRect>,
) {
    let bar_local = PhysicalRect::new(
        layout.bar_rect.x - mb.x,
        layout.bar_rect.y - mb.y,
        layout.bar_rect.width,
        layout.bar_rect.height,
    );
    push_clamped(
        out,
        shadow_bounds(bar_local, (2.5 * scale).round() as i32),
        mon_local,
    );

    if let Some(pop) = popup {
        let (gr, extra_caret) = match pop {
            PopupLayout::LineStyles { rect, .. }
            | PopupLayout::ArrowStyles { rect, .. }
            | PopupLayout::FontList { rect, .. }
            | PopupLayout::StepFormats { rect, .. }
            | PopupLayout::MosaicEffects { rect, .. }
            | PopupLayout::BlendModes { rect, .. } => (*rect, 0),
            PopupLayout::Slider { rect, .. } => (*rect, (5.5 * scale).round().max(4.0) as i32 + 3),
        };
        let local_pop = PhysicalRect::new(gr.x - mb.x, gr.y - mb.y, gr.width, gr.height);
        let mut sb = shadow_bounds(local_pop, (3.0 * scale).round() as i32);
        if extra_caret > 0 {
            sb = PhysicalRect::new(
                sb.x,
                sb.y - extra_caret,
                sb.width,
                sb.height + (extra_caret * 2) as u32,
            );
        }
        push_clamped(out, sb, mon_local);
        return;
    }

    if let Some(hovered_widget) = session.hovered_style {
        if let Some(label) = hovered_widget.tooltip_label() {
            if let Some(it) = layout.items.iter().find(|it| it.widget == hovered_widget) {
                let item_local = PhysicalRect::new(
                    it.rect.x - mb.x,
                    it.rect.y - mb.y,
                    it.rect.width,
                    it.rect.height,
                );
                let (tip_w, tip_h, _, _) = measure_tooltip(label, &[], scale);
                let tip_rect = compute_style_tooltip_rect(
                    session,
                    layout,
                    bar_local,
                    item_local,
                    mb,
                    scale,
                    (tip_w, tip_h),
                );
                push_clamped(
                    out,
                    shadow_bounds(tip_rect, (2.5 * scale).round() as i32),
                    mon_local,
                );
            }
        }
    }
}
