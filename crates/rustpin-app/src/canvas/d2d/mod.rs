//! Direct2D 矢量与文字标注高精度光栅化引擎（ScratchDib 复用与 Z 序批处理）。

mod shapes;

use std::cell::RefCell;
use std::mem::size_of;
use std::ptr::null_mut;

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_CUSTOM,
    D2D1_DASH_STYLE_SOLID, D2D1_LINE_JOIN_MITER, D2D1_LINE_JOIN_ROUND,
    D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};

use crate::text::with_canvas_d2d;

use super::draw::{
    draw_highlighter, draw_mosaic_annotation, draw_spotlight_mask, draw_spotlight_outlines,
    draw_watermark_tile, SpotlightHole, SpotlightOutline,
};
use super::{Annotation, AnnotationCanvas, LineStyle, StrokeMode};

// 保留导入防止未来渐变扩展或编译校验告警
#[allow(dead_code)]
use shapes::{draw_polyline_d2d, draw_text_d2d, draw_vector_item_d2d};

type _UnusedStop = D2D1_GRADIENT_STOP;

struct ScratchDib {
    mem_dc: HDC,
    bitmap: HBITMAP,
    prev: HGDIOBJ,
    bits: *mut u8,
    width: i32,
    height: i32,
}

impl ScratchDib {
    fn new(width: i32, height: i32) -> Option<Self> {
        let w = width.max(1);
        let h = height.max(1);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mem_dc = CreateCompatibleDC(HDC::default());
            if mem_dc.is_invalid() {
                return None;
            }
            let mut bits = null_mut();
            let Ok(bitmap) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(mem_dc);
                return None;
            };
            let prev = SelectObject(mem_dc, bitmap);
            Some(Self {
                mem_dc,
                bitmap,
                prev,
                bits: bits as *mut u8,
                width: w,
                height: h,
            })
        }
    }

    fn pixels_mut(&mut self) -> &mut [u8] {
        let len = (self.width as usize) * (self.height as usize) * 4;
        unsafe { std::slice::from_raw_parts_mut(self.bits, len) }
    }

    fn copy_in(
        &mut self,
        src_bgra: &[u8],
        src_width: usize,
        rx: usize,
        ry: usize,
        rw: usize,
        rh: usize,
    ) {
        let dst_stride = self.width as usize * 4;
        let src_stride = src_width * 4;
        let row_bytes = rw * 4;
        let dst = self.pixels_mut();
        for y in 0..rh {
            let s_off = (ry + y) * src_stride + rx * 4;
            let d_off = y * dst_stride;
            dst[d_off..d_off + row_bytes].copy_from_slice(&src_bgra[s_off..s_off + row_bytes]);
        }
    }

    fn copy_out(
        &mut self,
        dst_bgra: &mut [u8],
        dst_width: usize,
        rx: usize,
        ry: usize,
        rw: usize,
        rh: usize,
    ) {
        let src_stride = self.width as usize * 4;
        let dst_stride = dst_width * 4;
        let row_bytes = rw * 4;
        let src = self.pixels_mut();
        for y in 0..rh {
            let s_off = y * src_stride;
            let d_off = (ry + y) * dst_stride + rx * 4;
            let dst_row = &mut dst_bgra[d_off..d_off + row_bytes];
            dst_row.copy_from_slice(&src[s_off..s_off + row_bytes]);
            for px in dst_row.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
    }
}

impl Drop for ScratchDib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem_dc, self.prev);
            let _ = DeleteObject(self.bitmap);
            let _ = DeleteDC(self.mem_dc);
        }
    }
}

thread_local! {
    static SCRATCH_DIB: RefCell<Option<ScratchDib>> = const { RefCell::new(None) };
}

/// 在应用进入托盘空闲态时释放线程级 Direct2D 标注离屏缓冲。
pub fn release_d2d_cache() {
    SCRATCH_DIB.with(|cell| {
        *cell.borrow_mut() = None;
    });
}

#[inline]
pub(super) fn rgba_to_d2d(c: Rgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: c.a as f32 / 255.0,
    }
}

#[inline]
pub(super) fn pt_f(p: PhysicalPoint, origin: PhysicalPoint) -> D2D_POINT_2F {
    D2D_POINT_2F {
        x: (p.x - origin.x) as f32 + 0.5,
        y: (p.y - origin.y) as f32 + 0.5,
    }
}

pub(super) unsafe fn make_stroke_style(
    d2d: &ID2D1Factory,
    line_style: LineStyle,
    sharp_join: bool,
) -> Option<ID2D1StrokeStyle> {
    let pattern = line_style.pattern();
    let props = D2D1_STROKE_STYLE_PROPERTIES {
        startCap: D2D1_CAP_STYLE_ROUND,
        endCap: D2D1_CAP_STYLE_ROUND,
        dashCap: D2D1_CAP_STYLE_ROUND,
        lineJoin: if sharp_join {
            D2D1_LINE_JOIN_MITER
        } else {
            D2D1_LINE_JOIN_ROUND
        },
        miterLimit: 4.0,
        dashStyle: if pattern.is_empty() {
            D2D1_DASH_STYLE_SOLID
        } else {
            D2D1_DASH_STYLE_CUSTOM
        },
        dashOffset: 0.0,
    };
    if pattern.is_empty() {
        d2d.CreateStrokeStyle(&props, None).ok()
    } else {
        d2d.CreateStrokeStyle(&props, Some(pattern)).ok()
    }
}

/// 尝试通过 Direct2D + DirectWrite 渲染画布上的全部标注（含马赛克/水印按精确 Z 序穿插合成）。
/// 成功返回 `true`；仅在极端无 Direct2D 环境返回 `false` 以便回退软件渲染。
pub(super) fn render_canvas_d2d(
    canvas: &AnnotationCanvas,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
    watermark_origin: Option<PhysicalPoint>,
) -> bool {
    if width == 0 || height == 0 {
        return true;
    }

    let (rx0, ry0, rw, rh) = if let Some(cl) = clip {
        let x0 = (cl.x - origin.x).clamp(0, width as i32);
        let y0 = (cl.y - origin.y).clamp(0, height as i32);
        let x1 = (cl.right() - origin.x).clamp(x0, width as i32);
        let y1 = (cl.bottom() - origin.y).clamp(y0, height as i32);
        (
            x0 as usize,
            y0 as usize,
            (x1 - x0) as usize,
            (y1 - y0) as usize,
        )
    } else {
        (0, 0, width, height)
    };
    if rw == 0 || rh == 0 {
        return true;
    }

    let sub_origin = PhysicalPoint::new(origin.x + rx0 as i32, origin.y + ry0 as i32);
    let sub_clip = Some(PhysicalRect::new(
        sub_origin.x,
        sub_origin.y,
        rw as u32,
        rh as u32,
    ));

    SCRATCH_DIB.with(|cell| {
        let mut slot = cell.borrow_mut();
        let need_realloc = match slot.as_ref() {
            Some(d) => d.width < rw as i32 || d.height < rh as i32,
            None => true,
        };
        if need_realloc {
            let alloc_w = (rw as i32).max(slot.as_ref().map_or(0, |d| d.width));
            let alloc_h = (rh as i32).max(slot.as_ref().map_or(0, |d| d.height));
            *slot = ScratchDib::new(alloc_w, alloc_h);
        }
        let Some(dib) = slot.as_mut() else {
            return false;
        };

        dib.copy_in(bgra, width, rx0, ry0, rw, rh);

        let bind_rect = RECT {
            left: 0,
            top: 0,
            right: rw as i32,
            bottom: rh as i32,
        };
        let dib_stride = dib.width as usize;
        let dib_dc = dib.mem_dc;

        // 按精确 Z 序合并连续矢量批次送入 Direct2D，遇到像素特效（马赛克/水印）时先结束当前 D2D 批次
        // 并释放 `DWRITE_ENGINE` 借用，避免水印首次生成文字遮罩时触发线程级 RefCell 重入。
        let editing_idx = canvas.editing_text.as_ref().and_then(|e| e.editing_index);
        let all_items: Vec<&Annotation> = canvas
            .items
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != editing_idx)
            .map(|(_, item)| item)
            .chain(canvas.draft.iter())
            .collect();
        // 预先收集所有聚光灯孔洞与可选描边，在首个聚光灯 Z 序处一次性并集镂空绘制。
        let mut spotlight_holes = Vec::new();
        let mut spotlight_outlines = Vec::new();
        let mut spotlight_opacity = canvas.spotlight_opacity;
        for item in &all_items {
            if let Annotation::Spotlight {
                kind,
                rect,
                opacity,
                outlined,
                thickness,
                color,
                corner_radius,
            } = item
            {
                if rect.width >= 2 && rect.height >= 2 {
                    spotlight_holes.push(SpotlightHole {
                        kind: *kind,
                        rect: *rect,
                        corner_radius: *corner_radius,
                    });
                    spotlight_opacity = *opacity;
                    if *outlined {
                        spotlight_outlines.push(SpotlightOutline {
                            kind: *kind,
                            rect: *rect,
                            corner_radius: *corner_radius,
                            thickness: *thickness,
                            color: *color,
                        });
                    }
                }
            }
        }
        let mut spotlight_drawn = false;
        let mut cursor = 0usize;
        while cursor < all_items.len() {
            match all_items[cursor] {
                Annotation::Spotlight { .. } => {
                    if !spotlight_drawn {
                        spotlight_drawn = true;
                        draw_spotlight_mask(
                            &spotlight_holes,
                            spotlight_opacity,
                            dib.pixels_mut(),
                            dib_stride,
                            rh,
                            sub_origin,
                            sub_clip,
                            false,
                        );
                        draw_spotlight_outlines(
                            &spotlight_outlines,
                            dib.pixels_mut(),
                            dib_stride,
                            rh,
                            sub_origin,
                            sub_clip,
                        );
                    }
                    cursor += 1;
                }
                Annotation::Highlighter {
                    mode,
                    rect,
                    points,
                    color,
                    thickness,
                    blend,
                } => {
                    draw_highlighter(
                        *mode,
                        *rect,
                        points,
                        *color,
                        *thickness,
                        *blend,
                        dib.pixels_mut(),
                        dib_stride,
                        rh,
                        sub_origin,
                        sub_clip,
                        false,
                    );
                    cursor += 1;
                }
                Annotation::Mosaic {
                    mode,
                    rect,
                    points,
                    brush_radius,
                    effect,
                    strength,
                    cutouts,
                } => {
                    draw_mosaic_annotation(
                        *mode,
                        *rect,
                        points,
                        *brush_radius,
                        *effect,
                        *strength,
                        cutouts,
                        dib.pixels_mut(),
                        dib_stride,
                        rh,
                        sub_origin,
                        sub_clip,
                    );
                    cursor += 1;
                }
                Annotation::Watermark {
                    text,
                    color,
                    font_size,
                    opacity,
                    angle_deg,
                    spacing,
                    offset_x,
                    offset_y,
                } => {
                    draw_watermark_tile(
                        text,
                        *color,
                        *font_size,
                        *opacity,
                        *angle_deg,
                        *spacing,
                        *offset_x,
                        *offset_y,
                        dib.pixels_mut(),
                        dib_stride,
                        rh,
                        sub_origin,
                        sub_clip,
                        watermark_origin,
                    );
                    cursor += 1;
                }
                _ => {
                    let batch_start = cursor;
                    while cursor < all_items.len()
                        && !matches!(
                            all_items[cursor],
                            Annotation::Mosaic { .. }
                                | Annotation::Watermark { .. }
                                | Annotation::Spotlight { .. }
                                | Annotation::Highlighter { .. }
                        )
                    {
                        cursor += 1;
                    }
                    let batch = &all_items[batch_start..cursor];
                    let ok = with_canvas_d2d(|d2d, dwrite, dc_rt, brush, set_text_mode| unsafe {
                        if dc_rt.BindDC(dib_dc, &bind_rect).is_err() {
                            return false;
                        }
                        dc_rt.BeginDraw();
                        dc_rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        for item in batch {
                            draw_vector_item_d2d(
                                item,
                                d2d,
                                dwrite,
                                dc_rt,
                                brush,
                                set_text_mode,
                                sub_origin,
                            );
                        }
                        let _ = dc_rt.EndDraw(None, None);
                        true
                    })
                    .unwrap_or(false);
                    if !ok {
                        return false;
                    }
                }
            }
        }

        let has_overlays = matches!(
            &canvas.draft,
            Some(Annotation::Mosaic {
                mode: StrokeMode::Rect,
                rect,
                ..
            }) if rect.width >= 2 && rect.height >= 2
        ) || canvas.polyline_draft.is_some()
            || canvas.editing_text.is_some()
            || canvas
                .eraser_rect
                .is_some_and(|a| a.width >= 2 && a.height >= 2);

        if has_overlays {
            let ok = with_canvas_d2d(|d2d, dwrite, dc_rt, brush, set_text_mode| unsafe {
                if dc_rt.BindDC(dib_dc, &bind_rect).is_err() {
                    return false;
                }
                dc_rt.BeginDraw();
                dc_rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

                if let Some(Annotation::Mosaic {
                    mode: StrokeMode::Rect,
                    rect,
                    ..
                }) = &canvas.draft
                {
                    if rect.width >= 2 && rect.height >= 2 {
                        draw_dashed_guide_rect_d2d(
                            d2d,
                            dc_rt,
                            brush,
                            *rect,
                            Rgba {
                                a: 0xE6,
                                ..crate::theme::ACCENT
                            },
                            1.5,
                            sub_origin,
                        );
                    }
                }

                if let Some(pd) = &canvas.polyline_draft {
                    if pd.points.len() >= 2 {
                        draw_polyline_d2d(
                            d2d,
                            dc_rt,
                            brush,
                            &pd.points,
                            &[],
                            pd.color,
                            pd.thickness,
                            pd.line_style,
                            sub_origin,
                        );
                    }
                    if let Some(&last) = pd.points.last() {
                        if (pd.preview.x - last.x).abs() >= 2 || (pd.preview.y - last.y).abs() >= 2
                        {
                            let preview_color = Rgba::new(pd.color.r, pd.color.g, pd.color.b, 200);
                            let stroke = make_stroke_style(d2d, pd.line_style, false);
                            brush.SetColor(&rgba_to_d2d(preview_color));
                            dc_rt.DrawLine(
                                pt_f(last, sub_origin),
                                pt_f(pd.preview, sub_origin),
                                brush,
                                pd.thickness,
                                stroke.as_ref(),
                            );
                        }
                    }
                }

                if let Some(edit) = &canvas.editing_text {
                    let display = format!("{}|", edit.text);
                    draw_text_d2d(
                        dwrite,
                        dc_rt,
                        brush,
                        set_text_mode,
                        edit.pos,
                        edit.max_width,
                        &display,
                        edit.color,
                        edit.font_size,
                        &edit.font_family,
                        edit.bold,
                        edit.italic,
                        edit.outline,
                        sub_origin,
                    );
                }

                if let Some(area) = canvas.eraser_rect {
                    if area.width >= 2 && area.height >= 2 {
                        draw_dashed_guide_rect_d2d(
                            d2d,
                            dc_rt,
                            brush,
                            area,
                            Rgba::new(0xFF, 0x3B, 0x30, 0xCC),
                            1.5,
                            sub_origin,
                        );
                    }
                }

                let _ = dc_rt.EndDraw(None, None);
                true
            })
            .unwrap_or(false);
            if !ok {
                return false;
            }
        }

        dib.copy_out(bgra, width, rx0, ry0, rw, rh);
        true
    })
}

unsafe fn draw_dashed_guide_rect_d2d(
    d2d: &ID2D1Factory,
    dc_rt: &ID2D1DCRenderTarget,
    brush: &ID2D1SolidColorBrush,
    rect: PhysicalRect,
    color: Rgba,
    thickness: f32,
    origin: PhysicalPoint,
) {
    let l = (rect.x - origin.x) as f32 + 0.5;
    let t = (rect.y - origin.y) as f32 + 0.5;
    let r = (rect.right() - origin.x) as f32 - 0.5;
    let b = (rect.bottom() - origin.y) as f32 - 0.5;
    if r <= l || b <= t {
        return;
    }
    let stroke = make_stroke_style(d2d, LineStyle::Dash, true);
    brush.SetColor(&rgba_to_d2d(color));
    dc_rt.DrawRectangle(
        &D2D_RECT_F {
            left: l,
            top: t,
            right: r,
            bottom: b,
        },
        brush,
        thickness,
        stroke.as_ref(),
    );
}
