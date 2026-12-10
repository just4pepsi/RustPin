use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect, Rgba};

const DEFAULT_COLOR: Rgba = Rgba::new(0xFF, 0x3B, 0x30, 0xFF);
const WHITE: Rgba = Rgba::new(0xFF, 0xFF, 0xFF, 0xFF);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Rect,
    Ellipse,
    Pen,
    Arrow,
    Step,
    Mosaic,
    Eraser,
}

#[derive(Debug, Clone)]
pub enum Annotation {
    Rect {
        rect: PhysicalRect,
        color: Rgba,
        thickness: f32,
    },
    Ellipse {
        rect: PhysicalRect,
        color: Rgba,
        thickness: f32,
    },
    Arrow {
        start: PhysicalPoint,
        end: PhysicalPoint,
        color: Rgba,
        thickness: f32,
    },
    Pen {
        points: Vec<PhysicalPoint>,
        color: Rgba,
        thickness: f32,
    },
    Step {
        center: PhysicalPoint,
        number: u32,
        color: Rgba,
        radius: f32,
    },
    Mosaic {
        rect: PhysicalRect,
        block_size: u32,
    },
}

impl Annotation {
    fn hit_test(&self, pt: PhysicalPoint) -> bool {
        let pad = 8;
        match self {
            Self::Rect { rect, .. } | Self::Ellipse { rect, .. } | Self::Mosaic { rect, .. } => {
                pt.x >= rect.x - pad
                    && pt.x <= rect.right() + pad
                    && pt.y >= rect.y - pad
                    && pt.y <= rect.bottom() + pad
            }
            Self::Arrow { start, end, .. } => dist_to_segment(pt, *start, *end) <= 10.0,
            Self::Pen { points, .. } => points
                .windows(2)
                .any(|w| dist_to_segment(pt, w[0], w[1]) <= 10.0),
            Self::Step { center, radius, .. } => {
                let dx = (pt.x - center.x) as f32;
                let dy = (pt.y - center.y) as f32;
                dx * dx + dy * dy <= (radius + 6.0) * (radius + 6.0)
            }
        }
    }
}

pub struct AnnotationCanvas {
    pub items: Vec<Annotation>,
    pub redo_stack: Vec<Annotation>,
    pub active_tool: Option<ToolKind>,
    pub draft: Option<Annotation>,
    pub color: Rgba,
    pub thickness: f32,
    next_step: u32,
}

impl Default for AnnotationCanvas {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            redo_stack: Vec::new(),
            active_tool: None,
            draft: None,
            color: DEFAULT_COLOR,
            thickness: 3.0,
            next_step: 1,
        }
    }
}

impl AnnotationCanvas {
    pub fn toggle_tool(&mut self, tool: ToolKind) {
        self.draft = None;
        if self.active_tool == Some(tool) {
            self.active_tool = None;
        } else {
            self.active_tool = Some(tool);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.items.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        self.draft = None;
        let Some(item) = self.items.pop() else {
            return false;
        };
        if matches!(item, Annotation::Step { .. }) {
            self.next_step = self.next_step.saturating_sub(1).max(1);
        }
        self.redo_stack.push(item);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(item) = self.redo_stack.pop() else {
            return false;
        };
        if matches!(item, Annotation::Step { .. }) {
            self.next_step += 1;
        }
        self.items.push(item);
        true
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.redo_stack.clear();
        self.draft = None;
        self.active_tool = None;
        self.next_step = 1;
    }

    pub fn begin_draw(&mut self, pt: PhysicalPoint) {
        let Some(tool) = self.active_tool else {
            return;
        };
        match tool {
            ToolKind::Rect => {
                self.draft = Some(Annotation::Rect {
                    rect: PhysicalRect::new(pt.x, pt.y, 1, 1),
                    color: self.color,
                    thickness: self.thickness,
                });
            }
            ToolKind::Ellipse => {
                self.draft = Some(Annotation::Ellipse {
                    rect: PhysicalRect::new(pt.x, pt.y, 1, 1),
                    color: self.color,
                    thickness: self.thickness,
                });
            }
            ToolKind::Arrow => {
                self.draft = Some(Annotation::Arrow {
                    start: pt,
                    end: pt,
                    color: self.color,
                    thickness: self.thickness,
                });
            }
            ToolKind::Pen => {
                self.draft = Some(Annotation::Pen {
                    points: vec![pt],
                    color: self.color,
                    thickness: self.thickness,
                });
            }
            ToolKind::Mosaic => {
                self.draft = Some(Annotation::Mosaic {
                    rect: PhysicalRect::new(pt.x, pt.y, 1, 1),
                    block_size: 12,
                });
            }
            ToolKind::Step => {
                let number = self.next_step;
                self.next_step += 1;
                self.redo_stack.clear();
                self.items.push(Annotation::Step {
                    center: pt,
                    number,
                    color: self.color,
                    radius: 13.0,
                });
            }
            ToolKind::Eraser => {
                self.erase_at(pt);
            }
        }
    }

    pub fn update_draw(&mut self, anchor: PhysicalPoint, pt: PhysicalPoint) {
        if self.active_tool == Some(ToolKind::Eraser) {
            self.erase_at(pt);
            return;
        }
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        match draft {
            Annotation::Rect { rect, .. }
            | Annotation::Ellipse { rect, .. }
            | Annotation::Mosaic { rect, .. } => {
                *rect = PhysicalRect::from_points(anchor, pt);
            }
            Annotation::Arrow { end, .. } => {
                *end = pt;
            }
            Annotation::Pen { points, .. } => {
                if let Some(&last) = points.last() {
                    let dx = pt.x - last.x;
                    let dy = pt.y - last.y;
                    if dx * dx + dy * dy >= 4 {
                        points.push(pt);
                    }
                }
            }
            Annotation::Step { .. } => {}
        }
    }

    pub fn finish_draw(&mut self) {
        let Some(draft) = self.draft.take() else {
            return;
        };
        let valid = match &draft {
            Annotation::Rect { rect, .. }
            | Annotation::Ellipse { rect, .. }
            | Annotation::Mosaic { rect, .. } => rect.width >= 4 && rect.height >= 4,
            Annotation::Arrow { start, end, .. } => {
                (end.x - start.x).abs() >= 4 || (end.y - start.y).abs() >= 4
            }
            Annotation::Pen { points, .. } => points.len() >= 2,
            Annotation::Step { .. } => true,
        };
        if valid {
            self.redo_stack.clear();
            self.items.push(draft);
        }
    }

    fn erase_at(&mut self, pt: PhysicalPoint) {
        if let Some(idx) = self.items.iter().rposition(|item| item.hit_test(pt)) {
            let removed = self.items.remove(idx);
            self.redo_stack.push(removed);
        }
    }

    /// 将全部已提交与正在绘制的标注渲染到目标 BGRA 像素缓冲区。
    pub fn render_onto(
        &self,
        bgra: &mut [u8],
        width: usize,
        height: usize,
        origin: PhysicalPoint,
        clip: Option<PhysicalRect>,
    ) {
        for item in self.items.iter().chain(self.draft.iter()) {
            draw_annotation(item, bgra, width, height, origin, clip);
        }
    }

    /// 将标注合成到裁剪后的导出帧中。
    pub fn composite_onto_frame(&self, frame: &mut CapturedFrame) {
        if self.items.is_empty() {
            return;
        }
        let origin = PhysicalPoint::new(frame.bounds.x, frame.bounds.y);
        let w = frame.width() as usize;
        let h = frame.height() as usize;
        self.render_onto(&mut frame.bgra, w, h, origin, None);
    }
}

fn draw_annotation(
    item: &Annotation,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    match item {
        Annotation::Mosaic { rect, block_size } => {
            draw_mosaic(*rect, *block_size, bgra, width, height, origin, clip);
        }
        Annotation::Rect {
            rect,
            color,
            thickness,
        } => {
            let t = thickness.round().max(1.0) as i32;
            let x = rect.x - origin.x;
            let y = rect.y - origin.y;
            let w = rect.width as i32;
            let h = rect.height as i32;
            fill_rect_clipped(bgra, width, height, x, y, w, t, *color, clip, origin);
            fill_rect_clipped(
                bgra,
                width,
                height,
                x,
                y + h - t,
                w,
                t,
                *color,
                clip,
                origin,
            );
            fill_rect_clipped(
                bgra,
                width,
                height,
                x,
                y + t,
                t,
                (h - t * 2).max(0),
                *color,
                clip,
                origin,
            );
            fill_rect_clipped(
                bgra,
                width,
                height,
                x + w - t,
                y + t,
                t,
                (h - t * 2).max(0),
                *color,
                clip,
                origin,
            );
        }
        Annotation::Ellipse {
            rect,
            color,
            thickness,
        } => {
            draw_ellipse(*rect, *color, *thickness, bgra, width, height, origin, clip);
        }
        Annotation::Arrow {
            start,
            end,
            color,
            thickness,
        } => {
            draw_arrow(
                *start, *end, *color, *thickness, bgra, width, height, origin, clip,
            );
        }
        Annotation::Pen {
            points,
            color,
            thickness,
        } => {
            for seg in points.windows(2) {
                draw_segment(
                    seg[0], seg[1], *color, *thickness, bgra, width, height, origin, clip,
                );
            }
        }
        Annotation::Step {
            center,
            number,
            color,
            radius,
        } => {
            let cx = (center.x - origin.x) as f32;
            let cy = (center.y - origin.y) as f32;
            fill_circle_clipped(
                bgra,
                width,
                height,
                cx,
                cy,
                *radius + 1.5,
                WHITE,
                clip,
                origin,
            );
            fill_circle_clipped(bgra, width, height, cx, cy, *radius, *color, clip, origin);
            draw_step_digits(
                *number,
                cx.round() as i32,
                cy.round() as i32,
                bgra,
                width,
                height,
                clip,
                origin,
            );
        }
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn put_pixel(
    bgra: &mut [u8],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    c: Rgba,
    alpha_scale: f32,
    clip: Option<PhysicalRect>,
    origin: PhysicalPoint,
) {
    if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
        return;
    }
    if let Some(cl) = clip {
        if !cl.contains(PhysicalPoint::new(origin.x + x, origin.y + y)) {
            return;
        }
    }
    let a = ((c.a as f32) * alpha_scale).round().clamp(0.0, 255.0) as u32;
    if a == 0 {
        return;
    }
    let idx = (y as usize * width + x as usize) * 4;
    if a == 255 {
        bgra[idx] = c.b;
        bgra[idx + 1] = c.g;
        bgra[idx + 2] = c.r;
        bgra[idx + 3] = 255;
    } else {
        let inv = 255 - a;
        bgra[idx] = ((c.b as u32 * a + bgra[idx] as u32 * inv) / 255) as u8;
        bgra[idx + 1] = ((c.g as u32 * a + bgra[idx + 1] as u32 * inv) / 255) as u8;
        bgra[idx + 2] = ((c.r as u32 * a + bgra[idx + 2] as u32 * inv) / 255) as u8;
        bgra[idx + 3] = 255;
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_rect_clipped(
    bgra: &mut [u8],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    c: Rgba,
    clip: Option<PhysicalRect>,
    origin: PhysicalPoint,
) {
    for py in y..(y + h) {
        for px in x..(x + w) {
            put_pixel(bgra, width, height, px, py, c, 1.0, clip, origin);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_circle_clipped(
    bgra: &mut [u8],
    width: usize,
    height: usize,
    cx: f32,
    cy: f32,
    r: f32,
    c: Rgba,
    clip: Option<PhysicalRect>,
    origin: PhysicalPoint,
) {
    let x0 = (cx - r - 1.0).floor() as i32;
    let y0 = (cy - r - 1.0).floor() as i32;
    let x1 = (cx + r + 1.0).ceil() as i32;
    let y1 = (cy + r + 1.0).ceil() as i32;
    for py in y0..=y1 {
        for px in x0..=x1 {
            let d = ((px as f32 + 0.5 - cx).hypot(py as f32 + 0.5 - cy)) - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                put_pixel(bgra, width, height, px, py, c, cov, clip, origin);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_segment(
    a: PhysicalPoint,
    b: PhysicalPoint,
    color: Rgba,
    thickness: f32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let ax = (a.x - origin.x) as f32;
    let ay = (a.y - origin.y) as f32;
    let bx = (b.x - origin.x) as f32;
    let by = (b.y - origin.y) as f32;
    let half = thickness * 0.5;
    let x0 = (ax.min(bx) - half - 2.0).floor() as i32;
    let y0 = (ay.min(by) - half - 2.0).floor() as i32;
    let x1 = (ax.max(bx) + half + 2.0).ceil() as i32;
    let y1 = (ay.max(by) + half + 2.0).ceil() as i32;
    let vx = bx - ax;
    let vy = by - ay;
    let len_sq = vx * vx + vy * vy;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let t = if len_sq > 0.0001 {
                (((fx - ax) * vx + (fy - ay) * vy) / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let dist = (fx - (ax + vx * t)).hypot(fy - (ay + vy * t)) - half;
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                put_pixel(bgra, width, height, px, py, color, cov, clip, origin);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_arrow(
    start: PhysicalPoint,
    end: PhysicalPoint,
    color: Rgba,
    thickness: f32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    draw_segment(
        start, end, color, thickness, bgra, width, height, origin, clip,
    );
    let dx = (end.x - start.x) as f32;
    let dy = (end.y - start.y) as f32;
    let len = dx.hypot(dy);
    if len < 4.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let head = (thickness * 4.5).clamp(12.0, 22.0);
    let wing = head * 0.55;
    let bx = end.x as f32 - ux * head;
    let by = end.y as f32 - uy * head;
    let left = PhysicalPoint::new(
        (bx - uy * wing).round() as i32,
        (by + ux * wing).round() as i32,
    );
    let right = PhysicalPoint::new(
        (bx + uy * wing).round() as i32,
        (by - ux * wing).round() as i32,
    );
    draw_segment(
        end, left, color, thickness, bgra, width, height, origin, clip,
    );
    draw_segment(
        end, right, color, thickness, bgra, width, height, origin, clip,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_ellipse(
    rect: PhysicalRect,
    color: Rgba,
    thickness: f32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let rx = (rect.width as f32 * 0.5).max(1.0);
    let ry = (rect.height as f32 * 0.5).max(1.0);
    let cx = (rect.x - origin.x) as f32 + rx;
    let cy = (rect.y - origin.y) as f32 + ry;
    let half = thickness * 0.5;
    let x0 = (cx - rx - half - 2.0).floor() as i32;
    let y0 = (cy - ry - half - 2.0).floor() as i32;
    let x1 = (cx + rx + half + 2.0).ceil() as i32;
    let y1 = (cy + ry + half + 2.0).ceil() as i32;

    for py in y0..=y1 {
        for px in x0..=x1 {
            let nx = (px as f32 + 0.5 - cx) / rx;
            let ny = (py as f32 + 0.5 - cy) / ry;
            let norm = nx.hypot(ny);
            if norm < 0.0001 {
                continue;
            }
            // 用局部梯度近似椭圆边界欧氏距离，实现抗锯齿描边。
            let gx = nx / rx;
            let gy = ny / ry;
            let dist = ((norm - 1.0).abs()) / gx.hypot(gy);
            let cov = (half + 0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                put_pixel(bgra, width, height, px, py, color, cov, clip, origin);
            }
        }
    }
}

fn draw_mosaic(
    rect: PhysicalRect,
    block_size: u32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    origin: PhysicalPoint,
    clip: Option<PhysicalRect>,
) {
    let bs = block_size.max(4) as i32;
    let mut r = rect;
    if let Some(cl) = clip {
        let Some(inter) = r.intersect(&cl) else {
            return;
        };
        r = inter;
    }
    let lx0 = (r.x - origin.x).max(0);
    let ly0 = (r.y - origin.y).max(0);
    let lx1 = (r.right() - origin.x).min(width as i32);
    let ly1 = (r.bottom() - origin.y).min(height as i32);
    if lx1 <= lx0 || ly1 <= ly0 {
        return;
    }

    let mut by = ly0;
    while by < ly1 {
        let ey = (by + bs).min(ly1);
        let mut bx = lx0;
        while bx < lx1 {
            let ex = (bx + bs).min(lx1);
            let (mut sb, mut sg, mut sr) = (0u32, 0u32, 0u32);
            for py in by..ey {
                for px in bx..ex {
                    let idx = (py as usize * width + px as usize) * 4;
                    sb += bgra[idx] as u32;
                    sg += bgra[idx + 1] as u32;
                    sr += bgra[idx + 2] as u32;
                }
            }
            let cnt = ((ey - by) * (ex - bx)) as u32;
            let c = [(sb / cnt) as u8, (sg / cnt) as u8, (sr / cnt) as u8, 255];
            for py in by..ey {
                for px in bx..ex {
                    let idx = (py as usize * width + px as usize) * 4;
                    bgra[idx..idx + 4].copy_from_slice(&c);
                }
            }
            bx = ex;
        }
        by = ey;
    }
}

/// 5×7 点阵数字绘制，用于序号标注圆章，确保导出图片与实时预览完全一致。
#[allow(clippy::too_many_arguments)]
fn draw_step_digits(
    number: u32,
    cx: i32,
    cy: i32,
    bgra: &mut [u8],
    width: usize,
    height: usize,
    clip: Option<PhysicalRect>,
    origin: PhysicalPoint,
) {
    const GLYPHS: [[u8; 7]; 10] = [
        [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E], // 0
        [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E], // 1
        [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F], // 2
        [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E], // 3
        [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02], // 4
        [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E], // 5
        [0x0E, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x0E], // 6
        [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08], // 7
        [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E], // 8
        [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C], // 9
    ];

    let s = number.to_string();
    let digit_w = 6i32;
    let total_w = s.len() as i32 * digit_w - 1;
    let start_x = cx - total_w / 2;
    let start_y = cy - 3;

    for (i, ch) in s.bytes().enumerate() {
        let idx = (ch.saturating_sub(b'0') as usize).min(9);
        let glyph = GLYPHS[idx];
        let gx = start_x + i as i32 * digit_w;
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..5 {
                if (bits & (1 << (4 - col))) != 0 {
                    put_pixel(
                        bgra,
                        width,
                        height,
                        gx + col,
                        start_y + row as i32,
                        WHITE,
                        1.0,
                        clip,
                        origin,
                    );
                }
            }
        }
    }
}

fn dist_to_segment(pt: PhysicalPoint, a: PhysicalPoint, b: PhysicalPoint) -> f32 {
    let ax = a.x as f32;
    let ay = a.y as f32;
    let bx = b.x as f32;
    let by = b.y as f32;
    let vx = bx - ax;
    let vy = by - ay;
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq > 0.0001 {
        (((pt.x as f32 - ax) * vx + (pt.y as f32 - ay) * vy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (pt.x as f32 - (ax + vx * t)).hypot(pt.y as f32 - (ay + vy * t))
}
