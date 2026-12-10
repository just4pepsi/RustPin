use rustpin_core::{MonitorInfo, PhysicalPoint, PhysicalRect, Rgba};

use crate::session::{CaptureSession, ResizeHandle, ToolbarAction};
use crate::text::{TextAlign, TextRun, TextStyle};

const ACCENT: Rgba = Rgba::new(0x25, 0x89, 0xFF, 0xFF);
const ACCENT_HOVER: Rgba = Rgba::new(0x3D, 0x99, 0xFF, 0xFF);
const ACCENT_SOFT: Rgba = Rgba::new(0x25, 0x89, 0xFF, 0x66);
const CONTRAST_OUTLINE: Rgba = Rgba::new(0x00, 0x00, 0x00, 0x8C);
const WHITE: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0xFF);
const GLASS_BG: Rgba = Rgba::new(0x18, 0x1A, 0x20, 0xE8);
const GLASS_BORDER: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0x26);
const GLASS_DIVIDER: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0x16);
const BTN_HOVER_BG: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0x1F);
const TEXT_PRIMARY: Rgba = Rgba::new(0xF5, 0xF7, 0xFA, 0xFF);
const TEXT_SECONDARY: Rgba = Rgba::new(0x9A, 0xA3, 0xB2, 0xFF);
const TEXT_HINT: Rgba = Rgba::new(0x78, 0x82, 0x94, 0xFF);

struct Surface<'a> {
    width: usize,
    height: usize,
    bgra: &'a mut [u8],
}

impl<'a> Surface<'a> {
    #[inline]
    fn blend_pixel(&mut self, x: i32, y: i32, c: Rgba, alpha_scale: f32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let a = ((c.a as f32) * alpha_scale).round().clamp(0.0, 255.0) as u32;
        if a == 0 {
            return;
        }
        let idx = (y as usize * self.width + x as usize) * 4;
        if a == 255 {
            self.bgra[idx] = c.b;
            self.bgra[idx + 1] = c.g;
            self.bgra[idx + 2] = c.r;
            self.bgra[idx + 3] = 255;
        } else {
            let inv = 255 - a;
            self.bgra[idx] = ((c.b as u32 * a + self.bgra[idx] as u32 * inv) / 255) as u8;
            self.bgra[idx + 1] = ((c.g as u32 * a + self.bgra[idx + 1] as u32 * inv) / 255) as u8;
            self.bgra[idx + 2] = ((c.r as u32 * a + self.bgra[idx + 2] as u32 * inv) / 255) as u8;
            self.bgra[idx + 3] = 255;
        }
    }

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Rgba) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width as i32);
        let y1 = (y + h).min(self.height as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        if c.a == 255 {
            for py in y0..y1 {
                let row_start = (py as usize * self.width + x0 as usize) * 4;
                let row = &mut self.bgra[row_start..row_start + (x1 - x0) as usize * 4];
                for px in row.as_chunks_mut::<4>().0 {
                    *px = [c.b, c.g, c.r, 255];
                }
            }
        } else {
            for py in y0..y1 {
                for px in x0..x1 {
                    self.blend_pixel(px, py, c, 1.0);
                }
            }
        }
    }

    fn stroke_rect(&mut self, x: i32, y: i32, w: i32, h: i32, thickness: i32, c: Rgba) {
        self.fill_rect(x, y, w, thickness, c);
        self.fill_rect(x, y + h - thickness, w, thickness, c);
        self.fill_rect(x, y + thickness, thickness, (h - thickness * 2).max(0), c);
        self.fill_rect(
            x + w - thickness,
            y + thickness,
            thickness,
            (h - thickness * 2).max(0),
            c,
        );
    }

    /// 使用有符号距离场 (SDF) 绘制抗锯齿圆角矩形。
    fn fill_rounded_rect(&mut self, r: PhysicalRect, radius: f32, c: Rgba) {
        let x0 = r.x.max(0);
        let y0 = r.y.max(0);
        let x1 = r.right().min(self.width as i32);
        let y1 = r.bottom().min(self.height as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        let cx = r.x as f32 + r.width as f32 * 0.5;
        let cy = r.y as f32 + r.height as f32 * 0.5;
        let hx = r.width as f32 * 0.5 - radius;
        let hy = r.height as f32 * 0.5 - radius;

        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - hy;
            for px in x0..x1 {
                let dx = (px as f32 + 0.5 - cx).abs() - hx;
                let dist = sd_rounded_box(dx, dy, radius);
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, c, cov);
                }
            }
        }
    }

    fn stroke_rounded_rect(&mut self, r: PhysicalRect, radius: f32, thickness: f32, c: Rgba) {
        let x0 = (r.x - 1).max(0);
        let y0 = (r.y - 1).max(0);
        let x1 = (r.right() + 1).min(self.width as i32);
        let y1 = (r.bottom() + 1).min(self.height as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        let cx = r.x as f32 + r.width as f32 * 0.5;
        let cy = r.y as f32 + r.height as f32 * 0.5;
        let hx = r.width as f32 * 0.5 - radius;
        let hy = r.height as f32 * 0.5 - radius;

        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - hy;
            for px in x0..x1 {
                let dx = (px as f32 + 0.5 - cx).abs() - hx;
                let dist = sd_rounded_box(dx, dy, radius);
                let outer = (0.5 - dist).clamp(0.0, 1.0);
                let inner = (0.5 - (dist + thickness)).clamp(0.0, 1.0);
                let cov = (outer - inner).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, c, cov);
                }
            }
        }
    }

    fn draw_soft_shadow(
        &mut self,
        r: PhysicalRect,
        radius: f32,
        spread: i32,
        offset_y: i32,
        max_alpha: u8,
    ) {
        let sy = r.y + offset_y;
        let x0 = (r.x - spread).max(0);
        let y0 = (sy - spread).max(0);
        let x1 = (r.right() + spread).min(self.width as i32);
        let y1 = (sy + r.height as i32 + spread).min(self.height as i32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        let cx = r.x as f32 + r.width as f32 * 0.5;
        let cy = sy as f32 + r.height as f32 * 0.5;
        let hx = r.width as f32 * 0.5 - radius;
        let hy = r.height as f32 * 0.5 - radius;
        let inv_spread = 1.0 / (spread.max(1) as f32);
        let shadow_color = Rgba::new(0, 0, 0, max_alpha);

        for py in y0..y1 {
            let dy = (py as f32 + 0.5 - cy).abs() - hy;
            for px in x0..x1 {
                let dx = (px as f32 + 0.5 - cx).abs() - hx;
                let dist = sd_rounded_box(dx, dy, radius);
                if dist <= 0.0 {
                    continue;
                }
                let t = (1.0 - dist * inv_spread).clamp(0.0, 1.0);
                let falloff = t * t;
                if falloff > 0.004 {
                    self.blend_pixel(px, py, shadow_color, falloff);
                }
            }
        }
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, c: Rgba) {
        let x0 = (cx - radius - 1.0).floor().max(0.0) as i32;
        let y0 = (cy - radius - 1.0).floor().max(0.0) as i32;
        let x1 = (cx + radius + 1.0).ceil().min(self.width as f32) as i32;
        let y1 = (cy + radius + 1.0).ceil().min(self.height as f32) as i32;

        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let dist = (dx * dx + dy * dy).sqrt() - radius;
                let cov = (0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, c, cov);
                }
            }
        }
    }

    fn stroke_circle(&mut self, cx: f32, cy: f32, radius: f32, thickness: f32, c: Rgba) {
        let x0 = (cx - radius - 1.0).floor().max(0.0) as i32;
        let y0 = (cy - radius - 1.0).floor().max(0.0) as i32;
        let x1 = (cx + radius + 1.0).ceil().min(self.width as f32) as i32;
        let y1 = (cy + radius + 1.0).ceil().min(self.height as f32) as i32;

        for py in y0..y1 {
            let dy = py as f32 + 0.5 - cy;
            for px in x0..x1 {
                let dx = px as f32 + 0.5 - cx;
                let dist = (dx * dx + dy * dy).sqrt() - radius;
                let outer = (0.5 - dist).clamp(0.0, 1.0);
                let inner = (0.5 - (dist + thickness)).clamp(0.0, 1.0);
                let cov = (outer - inner).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, c, cov);
                }
            }
        }
    }
}

#[inline]
fn sd_rounded_box(dx: f32, dy: f32, radius: f32) -> f32 {
    let ox = dx.max(0.0);
    let oy = dy.max(0.0);
    let outside = (ox * ox + oy * oy).sqrt();
    let inside = dx.max(dy).min(0.0);
    outside + inside - radius
}

pub fn render_monitor(
    session: &CaptureSession,
    monitor: &MonitorInfo,
    dst_bgra: &mut [u8],
) -> Vec<TextRun> {
    let mb = monitor.bounds;
    let w = mb.width as usize;
    let h = mb.height as usize;
    let scale = monitor.scale_factor().clamp(1.0, 3.0);

    copy_and_veil_background(session, mb, dst_bgra);

    let mut surface = Surface {
        width: w,
        height: h,
        bgra: dst_bgra,
    };
    let mut texts = Vec::with_capacity(4);

    if let Some(sel) = session.selection {
        draw_selection(&mut surface, sel, mb, scale, &mut texts);
        draw_toolbar(&mut surface, session, mb, scale, &mut texts);
    }

    if session.show_magnifier() && mb.contains(session.cursor) {
        draw_magnifier(&mut surface, session, mb, scale, &mut texts);
    }

    texts
}

fn draw_toolbar(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let Some((bar_global, buttons)) = session.toolbar_layout() else {
        return;
    };
    if bar_global.intersect(&mb).is_none() {
        return;
    }

    let bar_local = PhysicalRect::new(
        bar_global.x - mb.x,
        bar_global.y - mb.y,
        bar_global.width,
        bar_global.height,
    );
    let radius = 8.0 * scale;
    let btn_radius = 5.0 * scale;

    surface.draw_soft_shadow(
        bar_local,
        radius,
        (12.0 * scale).round() as i32,
        (4.0 * scale).round() as i32,
        110,
    );
    surface.fill_rounded_rect(bar_local, radius, GLASS_BG);
    surface.stroke_rounded_rect(bar_local, radius, 1.0, GLASS_BORDER);

    for btn in buttons {
        let local = PhysicalRect::new(
            btn.rect.x - mb.x,
            btn.rect.y - mb.y,
            btn.rect.width,
            btn.rect.height,
        );
        let hovered = session.hovered_action == Some(btn.action);
        let is_primary = btn.action == ToolbarAction::Copy;

        if is_primary {
            let fill = if hovered { ACCENT_HOVER } else { ACCENT };
            surface.fill_rounded_rect(local, btn_radius, fill);
        } else if hovered {
            surface.fill_rounded_rect(local, btn_radius, BTN_HOVER_BG);
        }

        texts.push(TextRun {
            x: local.x,
            y: local.y,
            width: local.width as i32,
            height: local.height as i32,
            text: btn.action.label().into(),
            style: TextStyle::UiSemibold,
            align: TextAlign::Center,
            color: if is_primary || hovered {
                WHITE
            } else {
                TEXT_PRIMARY
            },
        });
    }
}

/// 将当前显示器视口对应的截图切片与选区暗色遮罩合并为单遍拷贝，减少全屏重绘开销。
fn copy_and_veil_background(session: &CaptureSession, mb: PhysicalRect, dst_bgra: &mut [u8]) {
    let snap = &session.snapshot;
    let src_x0 = (mb.x - snap.bounds.x).max(0) as usize;
    let src_y0 = (mb.y - snap.bounds.y).max(0) as usize;
    let w = mb.width as usize;
    let h = mb.height as usize;

    let local_sel = session.selection.and_then(|s| s.intersect(&mb)).map(|r| {
        (
            (r.x - mb.x) as usize,
            (r.y - mb.y) as usize,
            (r.right() - mb.x) as usize,
            (r.bottom() - mb.y) as usize,
        )
    });

    for y in 0..h {
        let Some(src_row) = snap.row_bytes((src_y0 + y) as u32) else {
            continue;
        };
        let src_slice = &src_row[src_x0 * 4..(src_x0 + w) * 4];
        let dst_row = &mut dst_bgra[y * w * 4..(y + 1) * w * 4];

        let clear_range =
            local_sel.and_then(|(sx0, sy0, sx1, sy1)| (y >= sy0 && y < sy1).then_some(sx0..sx1));

        match clear_range {
            Some(range) => {
                darken_slice(
                    &src_slice[..range.start * 4],
                    &mut dst_row[..range.start * 4],
                );
                dst_row[range.start * 4..range.end * 4]
                    .copy_from_slice(&src_slice[range.start * 4..range.end * 4]);
                darken_slice(&src_slice[range.end * 4..], &mut dst_row[range.end * 4..]);
            }
            None => darken_slice(src_slice, dst_row),
        }
    }
}

fn darken_slice(src: &[u8], dst: &mut [u8]) {
    for (&[b, g, r, _], d) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
    {
        *d = [
            ((b as u32 * 138) >> 8) as u8,
            ((g as u32 * 138) >> 8) as u8,
            ((r as u32 * 138) >> 8) as u8,
            255,
        ];
    }
}

fn draw_selection(
    surface: &mut Surface<'_>,
    sel: PhysicalRect,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let lx = sel.x - mb.x;
    let ly = sel.y - mb.y;
    let lw = sel.width as i32;
    let lh = sel.height as i32;
    let border = (1.5 * scale).round().max(1.0) as i32;

    // 外层 1px 暗色对比描边确保在纯白背景下依然清晰锐利。
    surface.stroke_rect(
        lx - border - 1,
        ly - border - 1,
        lw + (border + 1) * 2,
        lh + (border + 1) * 2,
        1,
        CONTRAST_OUTLINE,
    );
    surface.stroke_rect(
        lx - border,
        ly - border,
        lw + border * 2,
        lh + border * 2,
        border,
        ACCENT,
    );

    let handle_r = 4.2 * scale;
    for handle in ResizeHandle::ALL {
        let hp = handle.position_on(sel);
        let hx = (hp.x - mb.x) as f32;
        let hy = (hp.y - mb.y) as f32;
        surface.fill_circle(hx, hy + scale, handle_r + 1.0, Rgba::new(0, 0, 0, 90));
        surface.fill_circle(hx, hy, handle_r, WHITE);
        surface.stroke_circle(hx, hy, handle_r, 1.5 * scale, ACCENT);
    }

    if lx + lw > 0 && lx < mb.width as i32 && ly + lh > 0 && ly < mb.height as i32 {
        let label = format!("{} × {}", sel.width, sel.height);
        let pill_w = ((label.chars().count() as f32 * 7.6 + 22.0) * scale).round() as i32;
        let pill_h = (26.0 * scale).round() as i32;
        let gap = (10.0 * scale).round() as i32;
        let radius = 6.0 * scale;

        let pill_x = lx.clamp(8, (mb.width as i32 - pill_w - 8).max(8));
        let pill_y = if ly - pill_h - gap >= 8 {
            ly - pill_h - gap
        } else {
            ly + gap
        };

        let pill_rect = PhysicalRect::new(pill_x, pill_y, pill_w as u32, pill_h as u32);
        surface.draw_soft_shadow(
            pill_rect,
            radius,
            (8.0 * scale).round() as i32,
            (3.0 * scale).round() as i32,
            95,
        );
        surface.fill_rounded_rect(pill_rect, radius, GLASS_BG);
        surface.stroke_rounded_rect(pill_rect, radius, 1.0, GLASS_BORDER);

        texts.push(TextRun {
            x: pill_x,
            y: pill_y,
            width: pill_w,
            height: pill_h,
            text: label,
            style: TextStyle::UiSemibold,
            align: TextAlign::Center,
            color: TEXT_PRIMARY,
        });
    }
}

fn draw_magnifier(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    const GRID: i32 = 11;
    const HALF_GRID: i32 = GRID / 2;

    let pad = (10.0 * scale).round() as i32;
    let cell = (13.0 * scale).round() as i32;
    let loupe_size = GRID * cell;
    let panel_w = (loupe_size + pad * 2).max((196.0 * scale).round() as i32);
    let info_h = (76.0 * scale).round() as i32;
    let panel_h = pad + loupe_size + info_h;
    let radius = 10.0 * scale;

    let cx = session.cursor.x - mb.x;
    let cy = session.cursor.y - mb.y;
    let offset = (20.0 * scale).round() as i32;

    // 放大镜默认位于光标右下方，贴近屏幕边缘时自动翻转防止裁切。
    let px = if cx + offset + panel_w + 8 <= mb.width as i32 {
        cx + offset
    } else {
        (cx - offset - panel_w).max(8)
    };
    let py = if cy + offset + panel_h + 8 <= mb.height as i32 {
        cy + offset
    } else {
        (cy - offset - panel_h).max(8)
    };

    let panel_rect = PhysicalRect::new(px, py, panel_w as u32, panel_h as u32);
    surface.draw_soft_shadow(
        panel_rect,
        radius,
        (14.0 * scale).round() as i32,
        (6.0 * scale).round() as i32,
        115,
    );
    surface.fill_rounded_rect(panel_rect, radius, GLASS_BG);

    let loupe_x = px + (panel_w - loupe_size) / 2;
    let loupe_y = py + pad;

    for gy in -HALF_GRID..=HALF_GRID {
        for gx in -HALF_GRID..=HALF_GRID {
            let sample_pt = PhysicalPoint::new(session.cursor.x + gx, session.cursor.y + gy);
            let sample = session
                .snapshot
                .pixel_at_global(sample_pt)
                .unwrap_or(Rgba::new(0, 0, 0, 255));
            let cell_x = loupe_x + (gx + HALF_GRID) * cell;
            let cell_y = loupe_y + (gy + HALF_GRID) * cell;
            surface.fill_rect(cell_x, cell_y, cell, cell, sample);
        }
    }

    let grid_color = Rgba::new(255, 255, 255, 22);
    for i in 1..GRID {
        surface.fill_rect(loupe_x + i * cell, loupe_y, 1, loupe_size, grid_color);
        surface.fill_rect(loupe_x, loupe_y + i * cell, loupe_size, 1, grid_color);
    }

    let center_x = loupe_x + HALF_GRID * cell;
    let center_y = loupe_y + HALF_GRID * cell;
    let mid_x = center_x + cell / 2;
    let mid_y = center_y + cell / 2;
    surface.fill_rect(loupe_x, mid_y, center_x - loupe_x, 1, ACCENT_SOFT);
    surface.fill_rect(
        center_x + cell,
        mid_y,
        loupe_x + loupe_size - (center_x + cell),
        1,
        ACCENT_SOFT,
    );
    surface.fill_rect(mid_x, loupe_y, 1, center_y - loupe_y, ACCENT_SOFT);
    surface.fill_rect(
        mid_x,
        center_y + cell,
        1,
        loupe_y + loupe_size - (center_y + cell),
        ACCENT_SOFT,
    );

    surface.stroke_rect(
        center_x,
        center_y,
        cell,
        cell,
        (1.5 * scale).round().max(1.0) as i32,
        ACCENT,
    );
    surface.stroke_rect(loupe_x, loupe_y, loupe_size, loupe_size, 1, GLASS_BORDER);
    surface.stroke_rounded_rect(panel_rect, radius, 1.0, GLASS_BORDER);

    let info_top = loupe_y + loupe_size + (8.0 * scale).round() as i32;
    let color = session.current_color().unwrap_or_default();
    let color_str = session.formatted_color().unwrap_or_default();

    let swatch_r = 6.5 * scale;
    let swatch_cx = (px + pad) as f32 + swatch_r;
    let swatch_cy = info_top as f32 + 10.0 * scale;
    surface.fill_circle(swatch_cx, swatch_cy, swatch_r, color);
    surface.stroke_circle(
        swatch_cx,
        swatch_cy,
        swatch_r,
        1.0,
        Rgba::new(255, 255, 255, 160),
    );

    let text_x = px + pad + (swatch_r * 2.0 + 8.0 * scale).round() as i32;
    let text_w = panel_w - (text_x - px) - pad;
    texts.push(TextRun {
        x: text_x,
        y: info_top,
        width: text_w,
        height: (20.0 * scale).round() as i32,
        text: color_str,
        style: TextStyle::MonoSemibold,
        align: TextAlign::Left,
        color: TEXT_PRIMARY,
    });

    let coord_y = info_top + (20.0 * scale).round() as i32;
    texts.push(TextRun {
        x: px + pad,
        y: coord_y,
        width: panel_w - pad * 2,
        height: (18.0 * scale).round() as i32,
        text: format!("POS  {}, {}", session.cursor.x, session.cursor.y),
        style: TextStyle::MonoRegular,
        align: TextAlign::Left,
        color: TEXT_SECONDARY,
    });

    let div_y = coord_y + (21.0 * scale).round() as i32;
    surface.fill_rect(px + pad, div_y, panel_w - pad * 2, 1, GLASS_DIVIDER);

    texts.push(TextRun {
        x: px + pad,
        y: div_y + (4.0 * scale).round() as i32,
        width: panel_w - pad * 2,
        height: (16.0 * scale).round() as i32,
        text: "Shift 切换 · C 取色 · Ctrl+S 保存".into(),
        style: TextStyle::UiCaption,
        align: TextAlign::Center,
        color: TEXT_HINT,
    });
}
