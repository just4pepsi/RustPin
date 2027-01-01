//! 录屏实时标注透明预乘分层渲染。

use rustpin_core::{PhysicalPoint, PhysicalRect};

use crate::session::CaptureSession;

use super::color_picker::draw_color_picker;
use super::shape_handles::*;
use super::style_bar::draw_style_bar;
use super::surface::Surface;

/// 渲染录屏实时标注的透明预乘 BGRA 分层画面（供 `UpdateLayeredWindow` 零拷贝上屏）。
///
/// - `interactive = true`：绘制选区内隐形点击承接层（alpha=1，不遮挡底层实时画面）、全套矢量标注与
///   磨砂马赛克预览、活动控点、按需展开的二级样式条、滑块/列表弹层及 HSVA 调色板；主录屏与标注按钮
///   已统一融合进一体双排 `RecordBarWindow`，选区外保持 alpha=0 透传，确保用户可随时操作控制条。
/// - `interactive = false`：纯鼠标穿透展示态，仅绘制选区内已提交的标注内容，背景完全透明。
pub(crate) fn render_record_annot_transparent(
    bgra: &mut [u8],
    mb: PhysicalRect,
    scale: f32,
    session: &CaptureSession,
    interactive: bool,
) {
    let w = mb.width as usize;
    let h = mb.height as usize;
    let expected = w.saturating_mul(h).saturating_mul(4);
    if w == 0 || h == 0 || bgra.len() < expected {
        return;
    }
    let slice = &mut bgra[..expected];
    slice.fill(0);

    let origin = PhysicalPoint::new(mb.x, mb.y);
    let Some(sel) = session.selection else {
        return;
    };

    if interactive {
        // 仅在录制选区内部铺设 alpha=1 的极淡承接层（肉眼完全不可见），使选区内鼠标点击被标注层捕获，
        // 同时选区外（除工具栏/样式条/调色板外）保持 alpha=0 让鼠标直接透传至录屏主控制条。
        if let Some(inter) = sel.intersect(&mb) {
            let x0 = (inter.x - mb.x) as usize;
            let y0 = (inter.y - mb.y) as usize;
            let x1 = (inter.right() - mb.x) as usize;
            let y1 = (inter.bottom() - mb.y) as usize;
            for py in y0..y1 {
                let row = &mut slice[(py * w + x0) * 4..(py * w + x1) * 4];
                for px in row.as_chunks_mut::<4>().0 {
                    px[3] = 1;
                }
            }
        }
    }

    if session.canvas.has_renderables() {
        let wm_origin = PhysicalPoint::new(sel.x, sel.y);
        session
            .canvas
            .render_onto_transparent(slice, w, h, origin, Some(sel), Some(wm_origin));
    }

    if !interactive {
        return;
    }

    let mut texts = Vec::with_capacity(32);
    {
        let mut surface = Surface::new(w, h, slice);
        if let Some(line) = session.hovered_line_outline() {
            draw_hovered_line_outline(&mut surface, &line, mb, scale);
        }
        draw_active_shape_handles(&mut surface, session, mb, scale, &mut texts);
        draw_style_bar(&mut surface, session, mb, scale, &mut texts);
        if let Some(picker) = &session.color_picker {
            draw_color_picker(&mut surface, picker, mb, &mut texts);
        }
    }
    if !texts.is_empty() {
        crate::text_engine::draw_runs_bgra(slice, w, h, scale, &texts);
    }
}
