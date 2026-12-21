//! 录屏实时屏幕标注模块（矩形 / 圆形 / 直线 / 自动序号）。
//!
//! 职责边界：
//! - [`AnnotationShared`]：跨 UI 线程与后台编码线程共享的标注状态（图元、草稿、选中项、工具与颜色），
//!   并提供纯几何命中测试、序号重排与快照接口；
//! - 屏幕透明浮窗：在录屏选区上方接收鼠标绘制/选择输入，并通过 `WDA_EXCLUDEFROMCAPTURE`
//!   避免浮窗 UI（选中框、调色板）进入成片；后台编码线程再按共享快照把图元烧录进视频帧；
//! - 标注选择框（调色板浮窗）：选择 / 矩形 / 圆形 / 直线 / 序号工具、8 色可选、
//!   「删除选中」「清空」「完成」，点击「标注」按钮或按 Esc 可退出标注模式（保留已绘制图形）。

use std::cell::RefCell;
use std::mem::size_of;
use std::ptr::null_mut;
use std::sync::{Arc, Mutex, Once};

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect, Rgba};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, InvalidateRect, ReleaseDC,
    SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_BACK, VK_CONTROL, VK_DELETE, VK_LWIN,
    VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongW, RegisterClassW,
    SetWindowLongW, SetWindowPos, ShowWindow, UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW,
    GWL_EXSTYLE, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE,
    ULW_ALPHA, WM_CAPTURECHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_SETCURSOR, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::floating_ui::{
    apply_cursor, draw_toolbar_button_bg, exclude_window_from_capture, monitor_work_area_for_rect,
    mouse_point, present_layered_surface_with_texts, track_mouse_leave, CursorKind, WM_MOUSELEAVE,
};
use crate::render::{draw_toolbar_grip, Surface};
use crate::text::{FontSet, TextAlign, TextRun, TextStyle};
use crate::theme::{palette, ToolbarTheme, ACCENT, ACCENT_HOVER, DANGER, WHITE};

use super::hud_render::HudGlyphCache;
use super::hud_state::set_clicks_suppressed;

/// 录屏标注可选颜色（红 / 橙 / 黄 / 绿 / 蓝 / 紫 / 白 / 黑）。
const TOOL_COLORS: [Rgba; 8] = [
    Rgba::new(0xFF, 0x3B, 0x30, 0xFF),
    Rgba::new(0xFF, 0x95, 0x00, 0xFF),
    Rgba::new(0xFF, 0xCC, 0x00, 0xFF),
    Rgba::new(0x34, 0xC7, 0x59, 0xFF),
    Rgba::new(0x0A, 0x84, 0xFF, 0xFF),
    Rgba::new(0xAF, 0x52, 0xDE, 0xFF),
    Rgba::new(0xFF, 0xFF, 0xFF, 0xFF),
    Rgba::new(0x1C, 0x1C, 0x1E, 0xFF),
];

const OVERLAY_CLASS: windows::core::PCWSTR = w!("RustPin.RecordAnnotationOverlay");
const PALETTE_CLASS: windows::core::PCWSTR = w!("RustPin.RecordAnnotationPalette");
static REGISTER_CLASSES: Once = Once::new();

/// 标注工具。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AnnotationTool {
    Select,
    Rect,
    Ellipse,
    Line,
    Wave,
    Number,
}

impl AnnotationTool {
    const ALL: [Self; 6] = [
        Self::Select,
        Self::Rect,
        Self::Ellipse,
        Self::Line,
        Self::Number,
        Self::Wave,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Select => "选择",
            Self::Rect => "矩形",
            Self::Ellipse => "圆形",
            Self::Line => "直线",
            Self::Wave => "波浪线",
            Self::Number => "序号",
        }
    }

    /// 标注模式下切换工具的单键快捷键默认值。
    const fn shortcut(self) -> &'static str {
        match self {
            Self::Select => "S",
            Self::Rect => "1",
            Self::Ellipse => "2",
            Self::Line => "3",
            Self::Number => "4",
            Self::Wave => "5",
        }
    }

    const fn is_shape_tool(self) -> bool {
        matches!(self, Self::Rect | Self::Ellipse | Self::Line | Self::Wave)
    }
}

/// 标注图元几何（坐标均为录屏选区局部物理像素）。
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ShapeKind {
    Rect(PhysicalRect),
    Ellipse(PhysicalRect),
    Line {
        from: PhysicalPoint,
        to: PhysicalPoint,
    },
    /// 自由手绘波浪线：按采样点顺序连接成平滑笔迹。
    Wave {
        points: Vec<PhysicalPoint>,
    },
    Number {
        center: PhysicalPoint,
        number: u32,
    },
}

/// 单个标注图元。
#[derive(Debug, Clone, PartialEq)]
pub(super) struct AnnotationShape {
    pub kind: ShapeKind,
    pub color: Rgba,
}

/// 渲染/输入处理使用的线程安全快照。
#[derive(Debug, Clone, Default)]
pub(super) struct AnnotationSnapshot {
    pub shapes: Vec<AnnotationShape>,
    pub draft: Option<AnnotationShape>,
    pub selected: Option<usize>,
}

impl AnnotationSnapshot {
    pub(super) fn has_shapes(&self) -> bool {
        !self.shapes.is_empty()
    }
}

struct AnnotationInner {
    shapes: Vec<AnnotationShape>,
    draft: Option<AnnotationShape>,
    draft_anchor: Option<PhysicalPoint>,
    selected: Option<usize>,
    tool: AnnotationTool,
    color_idx: usize,
}

impl AnnotationInner {
    fn new() -> Self {
        Self {
            shapes: Vec::new(),
            draft: None,
            draft_anchor: None,
            selected: None,
            tool: AnnotationTool::Rect,
            color_idx: 0,
        }
    }
}

/// 跨 UI 与编码线程共享的标注状态。
pub(super) struct AnnotationShared {
    rect: PhysicalRect,
    scale: f32,
    inner: Mutex<AnnotationInner>,
}

impl AnnotationShared {
    pub(super) fn new(rect: PhysicalRect, scale: f32) -> Arc<Self> {
        Arc::new(Self {
            rect,
            scale: scale.clamp(1.0, 3.0),
            inner: Mutex::new(AnnotationInner::new()),
        })
    }

    pub(super) fn snapshot(&self) -> AnnotationSnapshot {
        match self.inner.lock() {
            Ok(inner) => AnnotationSnapshot {
                shapes: inner.shapes.clone(),
                draft: inner.draft.clone(),
                selected: inner.selected,
            },
            Err(_) => AnnotationSnapshot::default(),
        }
    }

    fn tool(&self) -> AnnotationTool {
        self.inner
            .lock()
            .map(|inner| inner.tool)
            .unwrap_or(AnnotationTool::Rect)
    }

    fn color_idx(&self) -> usize {
        self.inner.lock().map(|inner| inner.color_idx).unwrap_or(0)
    }

    fn selected(&self) -> Option<usize> {
        self.inner.lock().ok().and_then(|inner| inner.selected)
    }

    fn has_shapes(&self) -> bool {
        self.inner
            .lock()
            .map(|inner| !inner.shapes.is_empty())
            .unwrap_or(false)
    }

    fn set_tool(&self, tool: AnnotationTool) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.tool = tool;
        }
    }

    fn set_color(&self, color_idx: usize) {
        let idx = color_idx.min(TOOL_COLORS.len() - 1);
        if let Ok(mut inner) = self.inner.lock() {
            inner.color_idx = idx;
            // 已选中图形同步换色，方便先画后调色。
            if let Some(sel) = inner.selected {
                if let Some(shape) = inner.shapes.get_mut(sel) {
                    shape.color = TOOL_COLORS[idx];
                }
            }
        }
    }

    fn start_draft(&self, pt: PhysicalPoint) {
        let p = clamp_to_rect(pt, self.rect);
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        if !inner.tool.is_shape_tool() || inner.draft.is_some() {
            return;
        }
        let color = TOOL_COLORS[inner.color_idx.min(TOOL_COLORS.len() - 1)];
        let kind = match inner.tool {
            AnnotationTool::Rect => ShapeKind::Rect(PhysicalRect::from_points(p, p)),
            AnnotationTool::Ellipse => ShapeKind::Ellipse(PhysicalRect::from_points(p, p)),
            AnnotationTool::Line => ShapeKind::Line { from: p, to: p },
            AnnotationTool::Wave => ShapeKind::Wave { points: vec![p] },
            _ => return,
        };
        inner.draft_anchor = Some(p);
        inner.draft = Some(AnnotationShape { kind, color });
    }

    fn update_draft(&self, pt: PhysicalPoint) {
        let p = clamp_to_rect(pt, self.rect);
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        let Some(anchor) = inner.draft_anchor else {
            return;
        };
        let Some(draft) = inner.draft.as_mut() else {
            return;
        };
        match &mut draft.kind {
            ShapeKind::Rect(rect) | ShapeKind::Ellipse(rect) => {
                *rect = PhysicalRect::from_points(anchor, p);
            }
            ShapeKind::Line { to, .. } => {
                *to = p;
            }
            ShapeKind::Wave { points } => {
                let min_step = (1.0 * self.scale).max(0.75);
                let min_step_sq = min_step * min_step;
                let should_push = points.last().is_none_or(|last| {
                    let dx = (p.x - last.x) as f32;
                    let dy = (p.y - last.y) as f32;
                    dx * dx + dy * dy >= min_step_sq
                });
                if should_push {
                    points.push(p);
                }
            }
            ShapeKind::Number { .. } => {}
        }
    }

    fn has_draft(&self) -> bool {
        self.inner
            .lock()
            .map(|inner| inner.draft.is_some() || inner.draft_anchor.is_some())
            .unwrap_or(false)
    }

    fn cancel_draft(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.draft = None;
            inner.draft_anchor = None;
        }
    }

    /// 结束当前草稿；拖拽尺寸过小则丢弃，返回是否新增了图元。
    fn finish_draft(&self) -> bool {
        let min_drag = (3.0 * self.scale).max(2.0);
        let Ok(mut inner) = self.inner.lock() else {
            return false;
        };
        inner.draft_anchor = None;
        let Some(draft) = inner.draft.take() else {
            return false;
        };
        let valid = match &draft.kind {
            ShapeKind::Rect(rect) | ShapeKind::Ellipse(rect) => {
                rect.width as f32 >= min_drag && rect.height as f32 >= min_drag
            }
            ShapeKind::Line { from, to } => {
                (((to.x - from.x) as f32).powi(2) + ((to.y - from.y) as f32).powi(2)).sqrt()
                    >= min_drag
            }
            ShapeKind::Wave { points } => points.len() >= 2 && polyline_length(points) >= min_drag,
            ShapeKind::Number { .. } => true,
        };
        if valid {
            inner.shapes.push(draft);
            true
        } else {
            false
        }
    }

    fn add_number_at(&self, pt: PhysicalPoint) {
        let center = clamp_to_rect(pt, self.rect);
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        let color = TOOL_COLORS[inner.color_idx.min(TOOL_COLORS.len() - 1)];
        push_number(&mut inner, center, color);
    }

    fn select_at(&self, pt: PhysicalPoint) -> bool {
        let Ok(mut inner) = self.inner.lock() else {
            return false;
        };
        let hit = hit_test_shapes(&inner.shapes, pt, self.scale);
        let changed = inner.selected != hit;
        inner.selected = hit;
        changed
    }

    fn clear_selection(&self) -> bool {
        let Ok(mut inner) = self.inner.lock() else {
            return false;
        };
        inner.selected.take().is_some()
    }

    fn delete_selected(&self) -> bool {
        let Ok(mut inner) = self.inner.lock() else {
            return false;
        };
        let Some(idx) = inner.selected.take() else {
            return false;
        };
        if idx >= inner.shapes.len() {
            return false;
        }
        inner.shapes.remove(idx);
        renumber_numbers(&mut inner.shapes);
        true
    }

    fn clear_all(&self) -> bool {
        let Ok(mut inner) = self.inner.lock() else {
            return false;
        };
        let changed = !inner.shapes.is_empty() || inner.draft.is_some() || inner.selected.is_some();
        inner.shapes.clear();
        inner.draft = None;
        inner.draft_anchor = None;
        inner.selected = None;
        changed
    }
}

fn push_number(inner: &mut AnnotationInner, center: PhysicalPoint, color: Rgba) {
    let number = inner
        .shapes
        .iter()
        .filter(|s| matches!(&s.kind, ShapeKind::Number { .. }))
        .count() as u32
        + 1;
    inner.shapes.push(AnnotationShape {
        kind: ShapeKind::Number { center, number },
        color,
    });
}

fn renumber_numbers(shapes: &mut [AnnotationShape]) {
    let mut next = 1u32;
    for shape in shapes.iter_mut() {
        if let ShapeKind::Number { number, .. } = &mut shape.kind {
            *number = next;
            next += 1;
        }
    }
}

fn clamp_to_rect(pt: PhysicalPoint, rect: PhysicalRect) -> PhysicalPoint {
    let max_x = (rect.width as i32 - 1).max(0);
    let max_y = (rect.height as i32 - 1).max(0);
    PhysicalPoint::new(pt.x.clamp(0, max_x), pt.y.clamp(0, max_y))
}

fn stroke_width(scale: f32) -> f32 {
    (3.0 * scale).max(2.0)
}

fn number_radius(scale: f32) -> f32 {
    (15.0 * scale).max(10.0)
}

fn number_font_px(scale: f32) -> i32 {
    (17.0 * scale).round().max(11.0) as i32
}

fn hit_tolerance(scale: f32) -> f32 {
    stroke_width(scale) * 0.5 + 5.0 * scale
}

fn hit_test_shapes(shapes: &[AnnotationShape], pt: PhysicalPoint, scale: f32) -> Option<usize> {
    let tol = hit_tolerance(scale);
    shapes
        .iter()
        .enumerate()
        .rev()
        .find(|(_, shape)| hit_test_shape(shape, pt, scale, tol))
        .map(|(idx, _)| idx)
}

fn polyline_length(points: &[PhysicalPoint]) -> f32 {
    points
        .windows(2)
        .map(|pair| {
            let dx = (pair[1].x - pair[0].x) as f32;
            let dy = (pair[1].y - pair[0].y) as f32;
            (dx * dx + dy * dy).sqrt()
        })
        .sum()
}

fn hit_test_shape(shape: &AnnotationShape, pt: PhysicalPoint, scale: f32, tol: f32) -> bool {
    match &shape.kind {
        ShapeKind::Rect(rect) => {
            let outer = inflate_rect(*rect, tol);
            if !outer.contains(pt) {
                return false;
            }
            let inner = shrink_rect(*rect, tol);
            !(inner.width > 0 && inner.height > 0 && inner.contains(pt))
        }
        ShapeKind::Ellipse(rect) => {
            if rect.width < 2 || rect.height < 2 {
                return false;
            }
            let rx = rect.width as f32 * 0.5;
            let ry = rect.height as f32 * 0.5;
            let cx = rect.x as f32 + rx;
            let cy = rect.y as f32 + ry;
            let dx = pt.x as f32 - cx;
            let dy = pt.y as f32 - cy;
            let inv_rx2 = 1.0 / (rx * rx);
            let inv_ry2 = 1.0 / (ry * ry);
            let f = dx * dx * inv_rx2 + dy * dy * inv_ry2 - 1.0;
            let gx = dx * inv_rx2;
            let gy = dy * inv_ry2;
            let grad = (gx * gx + gy * gy).sqrt();
            if grad < 1e-6 {
                return false;
            }
            f.abs() / (2.0 * grad) <= tol
        }
        ShapeKind::Line { from, to } => {
            distance_point_segment(
                pt.x as f32,
                pt.y as f32,
                from.x as f32,
                from.y as f32,
                to.x as f32,
                to.y as f32,
            ) <= tol
        }
        ShapeKind::Wave { points } => points.windows(2).any(|pair| {
            distance_point_segment(
                pt.x as f32,
                pt.y as f32,
                pair[0].x as f32,
                pair[0].y as f32,
                pair[1].x as f32,
                pair[1].y as f32,
            ) <= tol
        }),
        ShapeKind::Number { center, .. } => {
            let r = number_radius(scale) + tol;
            let dx = (pt.x - center.x) as f32;
            let dy = (pt.y - center.y) as f32;
            dx * dx + dy * dy <= r * r
        }
    }
}

fn distance_point_segment(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    let vx = x1 - x0;
    let vy = y1 - y0;
    let len_sq = (vx * vx + vy * vy).max(1e-6);
    let t = (((px - x0) * vx + (py - y0) * vy) / len_sq).clamp(0.0, 1.0);
    let dx = px - (x0 + t * vx);
    let dy = py - (y0 + t * vy);
    (dx * dx + dy * dy).sqrt()
}

fn inflate_rect(rect: PhysicalRect, pad: f32) -> PhysicalRect {
    let pad = pad.ceil() as i32;
    PhysicalRect::new(
        rect.x - pad,
        rect.y - pad,
        (rect.width as i32 + pad * 2).max(0) as u32,
        (rect.height as i32 + pad * 2).max(0) as u32,
    )
}

fn shrink_rect(rect: PhysicalRect, pad: f32) -> PhysicalRect {
    let pad = pad.floor() as i32;
    PhysicalRect::new(
        rect.x + pad,
        rect.y + pad,
        (rect.width as i32 - pad * 2).max(0) as u32,
        (rect.height as i32 - pad * 2).max(0) as u32,
    )
}

fn shape_bounds(kind: &ShapeKind, scale: f32) -> PhysicalRect {
    match kind {
        ShapeKind::Rect(rect) | ShapeKind::Ellipse(rect) => *rect,
        ShapeKind::Line { from, to } => PhysicalRect::from_points(*from, *to),
        ShapeKind::Wave { points } => {
            if points.is_empty() {
                return PhysicalRect::default();
            }
            let min_x = points.iter().map(|p| p.x).min().unwrap_or(0);
            let min_y = points.iter().map(|p| p.y).min().unwrap_or(0);
            let max_x = points.iter().map(|p| p.x).max().unwrap_or(0);
            let max_y = points.iter().map(|p| p.y).max().unwrap_or(0);
            PhysicalRect::new(
                min_x,
                min_y,
                (max_x - min_x).max(0) as u32,
                (max_y - min_y).max(0) as u32,
            )
        }
        ShapeKind::Number { center, .. } => {
            let r = number_radius(scale).ceil() as u32;
            PhysicalRect::new(center.x - r as i32, center.y - r as i32, r * 2, r * 2)
        }
    }
}

fn draw_annotation_shape(
    surface: &mut Surface<'_>,
    shape: &AnnotationShape,
    scale: f32,
    glyphs: &HudGlyphCache,
) {
    let thickness = stroke_width(scale);
    let color = shape.color;
    match &shape.kind {
        ShapeKind::Rect(rect) => {
            if rect.width >= 1 && rect.height >= 1 {
                let radius = (2.0 * scale)
                    .min(rect.width as f32 * 0.25)
                    .min(rect.height as f32 * 0.25);
                surface.stroke_rounded_rect(*rect, radius, thickness, color);
            }
        }
        ShapeKind::Ellipse(rect) => {
            surface.stroke_ellipse(*rect, thickness, color);
        }
        ShapeKind::Line { from, to } => {
            surface.draw_line_aa(
                from.x as f32,
                from.y as f32,
                to.x as f32,
                to.y as f32,
                thickness,
                color,
            );
        }
        ShapeKind::Wave { points } => {
            for pair in points.windows(2) {
                surface.draw_line_aa(
                    pair[0].x as f32,
                    pair[0].y as f32,
                    pair[1].x as f32,
                    pair[1].y as f32,
                    thickness,
                    color,
                );
            }
        }
        ShapeKind::Number { center, number } => {
            let cx = center.x as f32;
            let cy = center.y as f32;
            let radius = number_radius(scale);
            let luma = 0.299 * color.r as f32 + 0.587 * color.g as f32 + 0.114 * color.b as f32;
            let ring = if luma > 150.0 {
                Rgba::new(0, 0, 0, 150)
            } else {
                Rgba::new(255, 255, 255, 230)
            };
            surface.fill_circle(cx, cy, radius, color);
            surface.stroke_circle(cx, cy, radius, (2.0 * scale).max(1.5), ring);
            if let Some(mask) = glyphs.get_or_rasterize(&number.to_string(), number_font_px(scale))
            {
                let text_color = if luma > 150.0 {
                    Rgba::new(20, 20, 20, 255)
                } else {
                    Rgba::new(255, 255, 255, 255)
                };
                let gx = center.x - mask.w as i32 / 2;
                let gy = center.y - mask.h as i32 / 2;
                surface.blit_alpha_mask(gx, gy, mask.w, mask.h, &mask.alpha, text_color);
            }
        }
    }
}

fn draw_selection_highlight(surface: &mut Surface<'_>, shape: &AnnotationShape, scale: f32) {
    let bounds = inflate_rect(shape_bounds(&shape.kind, scale), 7.0 * scale);
    let dark = (3.4 * scale).max(2.0);
    let light = (1.8 * scale).max(1.2);
    let dash = (6.0 * scale).max(4.0);
    let gap = (4.0 * scale).max(3.0);
    draw_dashed_rect(surface, bounds, dash, gap, dark, Rgba::new(0, 0, 0, 190));
    draw_dashed_rect(
        surface,
        bounds,
        dash,
        gap,
        light,
        Rgba::new(0x66, 0x9C, 0xFF, 255),
    );
}

fn draw_dashed_rect(
    surface: &mut Surface<'_>,
    rect: PhysicalRect,
    dash: f32,
    gap: f32,
    width: f32,
    color: Rgba,
) {
    let x0 = rect.x as f32;
    let y0 = rect.y as f32;
    let x1 = rect.right() as f32;
    let y1 = rect.bottom() as f32;
    draw_dashed_segment(surface, x0, y0, x1, y0, dash, gap, width, color);
    draw_dashed_segment(surface, x1, y0, x1, y1, dash, gap, width, color);
    draw_dashed_segment(surface, x1, y1, x0, y1, dash, gap, width, color);
    draw_dashed_segment(surface, x0, y1, x0, y0, dash, gap, width, color);
}

#[allow(clippy::too_many_arguments)]
fn draw_dashed_segment(
    surface: &mut Surface<'_>,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    dash: f32,
    gap: f32,
    width: f32,
    color: Rgba,
) {
    let dx = bx - ax;
    let dy = by - ay;
    let len = (dx * dx + dy * dy).sqrt();
    if len <= 0.0 {
        return;
    }
    let step = (dash + gap).max(1.0);
    let mut pos = 0.0;
    while pos < len {
        let end = (pos + dash).min(len);
        let t0 = pos / len;
        let t1 = end / len;
        surface.draw_line_aa(
            ax + dx * t0,
            ay + dy * t0,
            ax + dx * t1,
            ay + dy * t1,
            width,
            color,
        );
        pos += step;
    }
}

/// 将当前标注图元合成到待编码视频帧（供后台录屏线程调用）。
pub(super) fn draw_annotations_onto_frame(
    frame: &mut CapturedFrame,
    shared: &AnnotationShared,
    glyphs: &HudGlyphCache,
) {
    let snapshot = shared.snapshot();
    if snapshot.shapes.is_empty() && snapshot.draft.is_none() {
        return;
    }
    let w = frame.width() as usize;
    let h = frame.height() as usize;
    if w == 0 || h == 0 || frame.bgra.len() < w * h * 4 {
        return;
    }
    let scale = shared.scale;
    let mut surface = Surface::new(w, h, &mut frame.bgra);
    for shape in &snapshot.shapes {
        draw_annotation_shape(&mut surface, shape, scale, glyphs);
    }
    if let Some(draft) = &snapshot.draft {
        draw_annotation_shape(&mut surface, draft, scale, glyphs);
    }
}

/// 透明分层标注浮窗（覆盖录屏选区，负责屏幕实时预览与鼠标绘制输入）。
struct OverlayWindow {
    hwnd: HWND,
    rect: PhysicalRect,
    scale: f32,
    excluded_from_capture: bool,
    mem_dc: HDC,
    bitmap: HBITMAP,
    prev_bmp: HGDIOBJ,
    bits: *mut u8,
    byte_len: usize,
    visible: bool,
    click_through: bool,
}

impl OverlayWindow {
    fn new(rect: PhysicalRect, scale: f32) -> Option<Self> {
        if rect.is_empty() {
            return None;
        }
        register_window_classes();
        let hinstance = unsafe { GetModuleHandleW(None).ok()? };
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW,
                OVERLAY_CLASS,
                w!(""),
                WS_POPUP,
                rect.x,
                rect.y,
                rect.width as i32,
                rect.height as i32,
                None,
                None,
                hinstance,
                None,
            )
            .ok()?
        };
        let excluded_from_capture = exclude_window_from_capture(hwnd);

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: rect.width as i32,
                biHeight: -(rect.height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let screen_dc = GetDC(None);
            let mem_dc = CreateCompatibleDC(screen_dc);
            ReleaseDC(None, screen_dc);
            if mem_dc.is_invalid() {
                let _ = DestroyWindow(hwnd);
                return None;
            }
            let mut bits = null_mut();
            let Ok(bitmap) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(mem_dc);
                let _ = DestroyWindow(hwnd);
                return None;
            };
            let prev_bmp = SelectObject(mem_dc, bitmap);
            let byte_len = (rect.width as usize) * (rect.height as usize) * 4;
            std::ptr::write_bytes(bits as *mut u8, 0, byte_len);
            Some(Self {
                hwnd,
                rect,
                scale,
                excluded_from_capture,
                mem_dc,
                bitmap,
                prev_bmp,
                bits: bits as *mut u8,
                byte_len,
                visible: false,
                click_through: true,
            })
        }
    }

    fn set_click_through(&mut self, click_through: bool) {
        if self.click_through == click_through {
            return;
        }
        unsafe {
            let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
            let mask = WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0;
            let next = if click_through { ex | mask } else { ex & !mask };
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, next as i32);
        }
        self.click_through = click_through;
    }

    fn present(
        &mut self,
        snapshot: &AnnotationSnapshot,
        glyphs: &HudGlyphCache,
        show_selection: bool,
        input_active: bool,
    ) {
        let w = self.rect.width as usize;
        let h = self.rect.height as usize;
        if w == 0 || h == 0 || self.byte_len < w * h * 4 {
            return;
        }
        let buf = unsafe { std::slice::from_raw_parts_mut(self.bits, self.byte_len) };
        buf.fill(0);
        if input_active {
            // 分层窗口在 Alpha=0 像素上不接收鼠标命中；标注模式下给底色极低 Alpha(1/255)，
            // 既保证整个选区可响应绘制输入，又几乎不可见且不会影响成片（窗口已从抓屏排除）。
            for px in buf.as_chunks_mut::<4>().0.iter_mut() {
                px[3] = 1;
            }
        }
        {
            let mut surface = Surface::new_premultiplied(w, h, buf);
            for shape in &snapshot.shapes {
                draw_annotation_shape(&mut surface, shape, self.scale, glyphs);
            }
            if let Some(draft) = &snapshot.draft {
                draw_annotation_shape(&mut surface, draft, self.scale, glyphs);
            }
            if show_selection {
                if let Some(shape) = snapshot.selected.and_then(|i| snapshot.shapes.get(i)) {
                    draw_selection_highlight(&mut surface, shape, self.scale);
                }
            }
        }
        unsafe {
            let pt_dst = POINT {
                x: self.rect.x,
                y: self.rect.y,
            };
            let size = SIZE {
                cx: self.rect.width as i32,
                cy: self.rect.height as i32,
            };
            let pt_src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&pt_dst),
                Some(&size),
                self.mem_dc,
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }

    fn show(&mut self, visible: bool) {
        if visible == self.visible {
            return;
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
        self.visible = visible;
    }
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem_dc, self.prev_bmp);
            let _ = DeleteObject(self.bitmap);
            let _ = DeleteDC(self.mem_dc);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaletteHit {
    Tool(AnnotationTool),
    Color(usize),
    Delete,
    Clear,
    Done,
}

#[derive(Debug, Clone, Copy)]
struct PaletteLayout {
    scale: f32,
    win_w: i32,
    win_h: i32,
    card: PhysicalRect,
    /// 左侧自由拖动抓手区域（也允许点击卡片空白背景拖动）。
    grip: PhysicalRect,
    tools: [PhysicalRect; 6],
    swatches: [PhysicalRect; 8],
    divider: PhysicalRect,
    delete: PhysicalRect,
    clear: PhysicalRect,
    done: PhysicalRect,
}

impl PaletteLayout {
    fn compute(scale: f32) -> Self {
        let s = scale.clamp(1.0, 3.0);
        let t = ToolbarTheme::for_scale(s);
        let shadow = (10.0 * s).round() as i32;
        let pad_x = (10.0 * s).round() as i32;
        let pad_y = (8.0 * s).round() as i32;
        let gap = (4.0 * s).round() as i32;
        let row_gap = (7.0 * s).round() as i32;
        let grip_w = (14.0 * s).round() as i32;
        let btn_h = t.btn_size;
        let tool_w = (54.0 * s).round() as i32;
        let div_w = (12.0 * s).round() as i32;
        let sw_step = (24.0 * s).round() as i32;
        let sw_w = (18.0 * s).round() as i32;

        let row1_w = pad_x * 2 + grip_w + 6 * tool_w + 5 * gap + div_w + 8 * sw_step;
        let del_w = (92.0 * s).round() as i32;
        let clear_w = (64.0 * s).round() as i32;
        let done_w = (58.0 * s).round() as i32;
        let row2_w = pad_x * 2 + grip_w + del_w + gap + clear_w + gap + done_w;
        let card_w = row1_w.max(row2_w);
        let card_h = pad_y * 2 + btn_h * 2 + row_gap;

        let card = PhysicalRect::new(shadow, shadow, card_w as u32, card_h as u32);
        let content_x = card.x + pad_x + grip_w;
        let grip = PhysicalRect::new(
            card.x + pad_x,
            card.y + pad_y,
            grip_w as u32,
            (btn_h * 2 + row_gap) as u32,
        );
        let mut x = content_x;
        let row1_y = card.y + pad_y;
        let mut tools = [PhysicalRect::default(); 6];
        let tool_count = tools.len();
        for (i, slot) in tools.iter_mut().enumerate() {
            *slot = PhysicalRect::new(x, row1_y, tool_w as u32, btn_h as u32);
            if i + 1 < tool_count {
                x += tool_w + gap;
            } else {
                x += tool_w;
            }
        }
        let divider = PhysicalRect::new(
            x + div_w / 2,
            row1_y + (4.0 * s) as i32,
            1,
            (btn_h - (8.0 * s) as i32).max(4) as u32,
        );
        x += div_w;
        let mut swatches = [PhysicalRect::default(); 8];
        for slot in swatches.iter_mut() {
            *slot = PhysicalRect::new(x + (sw_step - sw_w) / 2, row1_y, sw_w as u32, btn_h as u32);
            x += sw_step;
        }
        let row2_y = row1_y + btn_h + row_gap;
        let delete = PhysicalRect::new(content_x, row2_y, del_w as u32, btn_h as u32);
        let clear = PhysicalRect::new(delete.right() + gap, row2_y, clear_w as u32, btn_h as u32);
        let done = PhysicalRect::new(
            card.right() - pad_x - done_w,
            row2_y,
            done_w as u32,
            btn_h as u32,
        );
        Self {
            scale: s,
            win_w: card_w + shadow * 2,
            win_h: card_h + shadow * 2,
            card,
            grip,
            tools,
            swatches,
            divider,
            delete,
            clear,
            done,
        }
    }

    fn hit(&self, pt: PhysicalPoint) -> Option<PaletteHit> {
        if let Some(idx) = self.tools.iter().position(|r| r.contains(pt)) {
            return Some(PaletteHit::Tool(AnnotationTool::ALL[idx]));
        }
        if let Some(idx) = self.swatches.iter().position(|r| r.contains(pt)) {
            return Some(PaletteHit::Color(idx));
        }
        if self.delete.contains(pt) {
            return Some(PaletteHit::Delete);
        }
        if self.clear.contains(pt) {
            return Some(PaletteHit::Clear);
        }
        if self.done.contains(pt) {
            return Some(PaletteHit::Done);
        }
        None
    }
}

struct PaletteWindow {
    hwnd: HWND,
    win_x: i32,
    win_y: i32,
    layout: PaletteLayout,
    visible: bool,
    hovered: Option<PaletteHit>,
    tracking: bool,
    dragging: bool,
    /// 按下拖动时鼠标相对弹框左上角的偏移。
    drag_offset: PhysicalPoint,
}

impl PaletteWindow {
    fn new(rect: PhysicalRect, scale: f32, bar_hwnd: HWND) -> Option<Self> {
        register_window_classes();
        let layout = PaletteLayout::compute(scale);
        let bar_rect = window_rect(bar_hwnd);
        let (win_x, win_y) =
            compute_palette_pos(rect, layout.win_w, layout.win_h, layout.scale, bar_rect);
        let hinstance = unsafe { GetModuleHandleW(None).ok()? };
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PALETTE_CLASS,
                w!(""),
                WS_POPUP,
                win_x,
                win_y,
                layout.win_w,
                layout.win_h,
                None,
                None,
                hinstance,
                None,
            )
            .ok()?
        };
        let _ = exclude_window_from_capture(hwnd);
        Some(Self {
            hwnd,
            win_x,
            win_y,
            layout,
            visible: false,
            hovered: None,
            tracking: false,
            dragging: false,
            drag_offset: PhysicalPoint::new(0, 0),
        })
    }

    fn show(&mut self, visible: bool) {
        if visible == self.visible {
            if visible {
                unsafe {
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
            return;
        }
        unsafe {
            if visible {
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    self.win_x,
                    self.win_y,
                    self.layout.win_w,
                    self.layout.win_h,
                    SWP_NOACTIVATE,
                );
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            } else {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.visible = visible;
    }

    fn render(&mut self, shared: &AnnotationShared, fonts: &FontSet) {
        let layout = self.layout;
        let w = layout.win_w as usize;
        let h = layout.win_h as usize;
        if w == 0 || h == 0 {
            return;
        }
        let t = ToolbarTheme::for_scale(layout.scale);
        let pal = palette();
        let s = layout.scale;
        let tool = shared.tool();
        let color_idx = shared.color_idx();
        let selected = shared.selected().is_some();
        let has_shapes = shared.has_shapes();

        let mut bgra = vec![0u8; w * h * 4];
        let mut texts = Vec::with_capacity(16);
        {
            let mut surface = Surface::new_premultiplied(w, h, &mut bgra);
            let card = layout.card;
            for (expand, alpha) in [(6, 20u8), (3, 28u8), (1, 36u8)] {
                let shadow_rect = PhysicalRect::new(
                    card.x - expand,
                    card.y + (2.0 * s).round() as i32 - expand / 2,
                    (card.width as i32 + expand * 2).max(0) as u32,
                    (card.height as i32 + expand * 2).max(0) as u32,
                );
                surface.fill_rounded_rect(
                    shadow_rect,
                    t.bar_radius + expand as f32 * 0.5,
                    Rgba::new(0, 0, 0, alpha),
                );
            }
            let bg = Rgba::new(pal.toolbar_bg.r, pal.toolbar_bg.g, pal.toolbar_bg.b, 255);
            surface.fill_rounded_rect(card, t.bar_radius, bg);
            surface.stroke_rounded_rect(card, t.bar_radius, t.border_width, pal.border);
            draw_toolbar_grip(
                &mut surface,
                layout.grip.x as f32 + layout.grip.width as f32 * 0.5,
                layout.card.y as f32 + layout.card.height as f32 * 0.5,
                s,
            );

            for (i, kind) in AnnotationTool::ALL.iter().enumerate() {
                let rect = layout.tools[i];
                let active = tool == *kind;
                let hovered = self.hovered == Some(PaletteHit::Tool(*kind));
                draw_toolbar_button_bg(&mut surface, rect, active, hovered, false, t);
                texts.push(TextRun {
                    x: rect.x,
                    y: rect.y,
                    width: rect.width as i32,
                    height: rect.height as i32,
                    text: format!("{} {}", kind.shortcut(), kind.label()),
                    style: TextStyle::UiSemibold,
                    align: TextAlign::Center,
                    color: if active { pal.accent_text } else { pal.text },
                });
            }

            surface.fill_rect(
                layout.divider.x,
                layout.divider.y,
                layout.divider.width as i32,
                layout.divider.height as i32,
                pal.divider,
            );

            let swatch_radius = (7.0 * s).max(5.0);
            for (i, color) in TOOL_COLORS.iter().enumerate() {
                let hit = layout.swatches[i];
                let cx = hit.x as f32 + hit.width as f32 * 0.5;
                let cy = hit.y as f32 + hit.height as f32 * 0.5;
                if i == color_idx {
                    surface.stroke_circle(
                        cx,
                        cy,
                        swatch_radius + (3.0 * s).max(2.0),
                        (2.0 * s).max(1.5),
                        pal.accent_text,
                    );
                }
                surface.fill_circle(cx, cy, swatch_radius, *color);
                surface.stroke_circle(
                    cx,
                    cy,
                    swatch_radius,
                    (1.0 * s).max(1.0),
                    pal.control_border,
                );
            }

            let del_hovered = self.hovered == Some(PaletteHit::Delete) && selected;
            draw_toolbar_button_bg(
                &mut surface,
                layout.delete,
                false,
                del_hovered,
                !selected,
                t,
            );
            texts.push(TextRun {
                x: layout.delete.x,
                y: layout.delete.y,
                width: layout.delete.width as i32,
                height: layout.delete.height as i32,
                text: "删除选中".into(),
                style: TextStyle::UiSemibold,
                align: TextAlign::Center,
                color: if selected { DANGER } else { pal.text_disabled },
            });

            let clear_hovered = self.hovered == Some(PaletteHit::Clear) && has_shapes;
            draw_toolbar_button_bg(
                &mut surface,
                layout.clear,
                false,
                clear_hovered,
                !has_shapes,
                t,
            );
            texts.push(TextRun {
                x: layout.clear.x,
                y: layout.clear.y,
                width: layout.clear.width as i32,
                height: layout.clear.height as i32,
                text: "清空".into(),
                style: TextStyle::UiSemibold,
                align: TextAlign::Center,
                color: if has_shapes {
                    pal.text
                } else {
                    pal.text_disabled
                },
            });

            let done_hovered = self.hovered == Some(PaletteHit::Done);
            surface.fill_rounded_rect(
                layout.done,
                t.btn_radius,
                if done_hovered { ACCENT_HOVER } else { ACCENT },
            );
            texts.push(TextRun {
                x: layout.done.x,
                y: layout.done.y,
                width: layout.done.width as i32,
                height: layout.done.height as i32,
                text: "完成".into(),
                style: TextStyle::UiSemibold,
                align: TextAlign::Center,
                color: WHITE,
            });
        }

        let mut alpha_plane = vec![0u8; w * h];
        for (dst, px) in alpha_plane.iter_mut().zip(bgra.as_chunks::<4>().0.iter()) {
            *dst = px[3];
        }
        present_layered_surface_with_texts(
            self.hwnd,
            PhysicalRect::new(
                self.win_x,
                self.win_y,
                layout.win_w as u32,
                layout.win_h as u32,
            ),
            &bgra,
            &alpha_plane,
            fonts,
            &texts,
        );
    }
}

impl Drop for PaletteWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn window_rect(hwnd: HWND) -> Option<PhysicalRect> {
    if hwnd.0.is_null() {
        return None;
    }
    let mut rc = windows::Win32::Foundation::RECT::default();
    if unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut rc) }.is_ok() {
        Some(PhysicalRect::from_ltrb(
            rc.left, rc.top, rc.right, rc.bottom,
        ))
    } else {
        None
    }
}

fn rects_intersect(a: PhysicalRect, b: PhysicalRect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

fn compute_palette_pos(
    rect: PhysicalRect,
    win_w: i32,
    win_h: i32,
    scale: f32,
    bar_rect: Option<PhysicalRect>,
) -> (i32, i32) {
    let bounds = monitor_work_area_for_rect(rect);
    let margin = (10.0 * scale).round() as i32;
    let min_x = bounds.left + 8;
    let max_x = (bounds.right - win_w - 8).max(min_x);
    let min_y = bounds.top + 8;
    let max_y = (bounds.bottom - win_h - 8).max(min_y);
    let x = (rect.x + (rect.width as i32 - win_w) / 2).clamp(min_x, max_x);
    let collides = |y: i32| {
        bar_rect.is_some_and(|bar| {
            rects_intersect(
                PhysicalRect::new(x, y, win_w.max(1) as u32, win_h.max(1) as u32),
                bar,
            )
        })
    };
    let above = rect.y - margin - win_h;
    if above >= min_y && !collides(above) {
        return (x, above);
    }
    let below = rect.bottom() + margin;
    if below <= max_y && !collides(below) {
        return (x, below);
    }
    let inside = (rect.y + margin).clamp(min_y, max_y);
    (x, inside)
}

fn register_window_classes() {
    REGISTER_CLASSES.call_once(|| {
        let hinstance = match unsafe { GetModuleHandleW(None) } {
            Ok(h) => h,
            Err(_) => return,
        };
        let overlay_wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: OVERLAY_CLASS,
            ..Default::default()
        };
        let palette_wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(palette_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: PALETTE_CLASS,
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&overlay_wc);
            RegisterClassW(&palette_wc);
        }
    });
}

struct AnnotationUi {
    rect: PhysicalRect,
    scale: f32,
    shared: Arc<AnnotationShared>,
    glyphs: Arc<HudGlyphCache>,
    bar_hwnd: HWND,
    fonts: FontSet,
    active: bool,
    dragging: bool,
    overlay: Option<OverlayWindow>,
    palette: Option<PaletteWindow>,
}

thread_local! {
    static ACTIVE_UI: RefCell<Option<AnnotationUi>> = const { RefCell::new(None) };
}

/// 在录屏会话开始时挂接标注共享状态与工具栏句柄（窗口延迟到首次进入标注模式时创建）。
pub(super) fn open_session(
    rect: PhysicalRect,
    scale: f32,
    shared: Arc<AnnotationShared>,
    glyphs: Arc<HudGlyphCache>,
    bar_hwnd: HWND,
) {
    close_session();
    ACTIVE_UI.with(|slot| {
        *slot.borrow_mut() = Some(AnnotationUi {
            rect,
            scale: scale.clamp(1.0, 3.0),
            shared,
            glyphs,
            bar_hwnd,
            fonts: FontSet::new(scale),
            active: false,
            dragging: false,
            overlay: None,
            palette: None,
        });
    });
}

/// 录屏关闭时销毁标注浮窗与选择框。
pub(super) fn close_session() {
    ACTIVE_UI.with(|slot| {
        let old = slot.borrow_mut().take();
        drop(old);
    });
    set_clicks_suppressed(false);
}

/// 当前是否处于屏幕标注模式。
pub(super) fn is_active() -> bool {
    ACTIVE_UI.with(|slot| slot.borrow().as_ref().is_some_and(|ui| ui.active))
}

/// 切换标注模式，返回切换后的状态。
pub(super) fn toggle_active() -> bool {
    ACTIVE_UI.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return false;
        };
        let Some(ui) = borrow.as_mut() else {
            return false;
        };
        let next = !ui.active;
        apply_active(ui, next);
        ui.active
    })
}

/// 退出标注模式但保留已绘制图形（供开始录制时收起标注浮窗）。
pub(super) fn deactivate() {
    ACTIVE_UI.with(|slot| {
        if let Ok(mut borrow) = slot.try_borrow_mut() {
            if let Some(ui) = borrow.as_mut() {
                if ui.active {
                    apply_active(ui, false);
                }
            }
        }
    });
}

/// 录屏工具栏 Esc 热键优先交给标注模块处理：取消草稿 / 清空全部图形 / 退出标注模式。
pub(super) fn handle_escape() -> bool {
    ACTIVE_UI.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return false;
        };
        let Some(ui) = borrow.as_mut() else {
            return false;
        };
        if !ui.active {
            return false;
        }
        if ui.dragging || ui.shared.has_draft() {
            let was_dragging = ui.dragging;
            ui.dragging = false;
            ui.shared.cancel_draft();
            if was_dragging {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            refresh_overlay(ui);
            refresh_palette(ui);
            return true;
        }
        if ui.shared.has_shapes() || ui.shared.selected().is_some() {
            clear_all_in_ui(ui);
            return true;
        }
        apply_active(ui, false);
        true
    })
}

/// 将数字键 / S / Delete 映射到标注工具操作。
fn tool_for_shortcut_key(vk: u16) -> Option<AnnotationTool> {
    match vk {
        0x31 | 0x61 => Some(AnnotationTool::Rect),
        0x32 | 0x62 => Some(AnnotationTool::Ellipse),
        0x33 | 0x63 => Some(AnnotationTool::Line),
        0x34 | 0x64 => Some(AnnotationTool::Number),
        0x35 | 0x65 => Some(AnnotationTool::Wave),
        0x53 => Some(AnnotationTool::Select),
        _ => None,
    }
}

fn clear_all_in_ui(ui: &mut AnnotationUi) {
    let was_dragging = ui.dragging;
    ui.dragging = false;
    let changed = ui.shared.clear_all();
    if was_dragging {
        unsafe {
            let _ = ReleaseCapture();
        }
    }
    if changed {
        refresh_all(ui);
    }
}

fn apply_shortcut_to_ui(
    ui: &mut AnnotationUi,
    vk: u16,
    ctrl: bool,
    alt: bool,
    _shift: bool,
    win: bool,
) -> bool {
    if !ui.active || alt || win {
        return false;
    }
    if let Some(tool) = tool_for_shortcut_key(vk) {
        if ctrl {
            return false;
        }
        ui.shared.set_tool(tool);
        refresh_palette(ui);
        return true;
    }
    if vk == VK_DELETE.0 || vk == VK_BACK.0 {
        if ctrl {
            clear_all_in_ui(ui);
        } else if ui.shared.delete_selected() {
            refresh_all(ui);
        }
        return true;
    }
    false
}

fn current_modifiers() -> (bool, bool, bool, bool) {
    unsafe {
        (
            GetKeyState(VK_CONTROL.0 as i32) < 0,
            GetKeyState(VK_MENU.0 as i32) < 0,
            GetKeyState(VK_SHIFT.0 as i32) < 0,
            GetKeyState(VK_LWIN.0 as i32) < 0 || GetKeyState(VK_RWIN.0 as i32) < 0,
        )
    }
}

/// 供低级全局键盘钩子调用的标注快捷键入口；返回 `true` 表示按键已被标注面板消费。
pub(super) fn handle_shortcut(vk: u16, ctrl: bool, alt: bool, shift: bool, win: bool) -> bool {
    ACTIVE_UI.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return false;
        };
        let Some(ui) = borrow.as_mut() else {
            return false;
        };
        apply_shortcut_to_ui(ui, vk, ctrl, alt, shift, win)
    })
}

fn ensure_windows(ui: &mut AnnotationUi) {
    if ui.overlay.is_none() {
        ui.overlay = OverlayWindow::new(ui.rect, ui.scale);
    }
    if ui.palette.is_none() {
        ui.palette = PaletteWindow::new(ui.rect, ui.scale, ui.bar_hwnd);
    }
}

fn apply_active(ui: &mut AnnotationUi, active: bool) {
    if active {
        ensure_windows(ui);
        if ui.overlay.is_none() {
            ui.active = false;
            invalidate_bar(ui);
            return;
        }
        ui.dragging = false;
        ui.active = true;
        if let Some(overlay) = ui.overlay.as_mut() {
            overlay.set_click_through(false);
        }
        refresh_overlay(ui);
        refresh_palette(ui);
        if let Some(overlay) = ui.overlay.as_mut() {
            overlay.show(true);
        }
        if let Some(palette) = ui.palette.as_mut() {
            palette.show(true);
        }
        set_clicks_suppressed(true);
    } else {
        if ui.dragging {
            ui.dragging = false;
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        ui.shared.cancel_draft();
        ui.active = false;
        if let Some(palette) = ui.palette.as_mut() {
            palette.show(false);
        }
        if let Some(overlay) = ui.overlay.as_mut() {
            overlay.set_click_through(true);
        }
        refresh_overlay(ui);
        set_clicks_suppressed(false);
    }
    invalidate_bar(ui);
}

fn invalidate_bar(ui: &AnnotationUi) {
    if !ui.bar_hwnd.0.is_null() {
        unsafe {
            let _ = InvalidateRect(ui.bar_hwnd, None, false);
        }
    }
}

fn refresh_overlay(ui: &mut AnnotationUi) {
    let snapshot = ui.shared.snapshot();
    let active = ui.active;
    let should_show = active || snapshot.has_shapes();
    let glyphs = Arc::clone(&ui.glyphs);
    let Some(overlay) = ui.overlay.as_mut() else {
        return;
    };
    if should_show || overlay.visible {
        let show_selection = active && overlay.excluded_from_capture;
        overlay.present(&snapshot, &glyphs, show_selection, active);
    }
    overlay.show(should_show);
}

fn refresh_palette(ui: &mut AnnotationUi) {
    if !ui.active {
        if let Some(palette) = ui.palette.as_mut() {
            palette.show(false);
        }
        return;
    }
    if ui.palette.is_none() {
        ui.palette = PaletteWindow::new(ui.rect, ui.scale, ui.bar_hwnd);
    }
    let shared = Arc::clone(&ui.shared);
    let Some(palette) = ui.palette.as_mut() else {
        return;
    };
    palette.render(&shared, &ui.fonts);
    palette.show(true);
}

fn refresh_all(ui: &mut AnnotationUi) {
    refresh_overlay(ui);
    refresh_palette(ui);
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            let pt = mouse_point(lparam);
            ACTIVE_UI.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut() {
                    if let Some(ui) = borrow.as_mut() {
                        if ui.active && ui.dragging {
                            ui.shared.update_draft(pt);
                            refresh_overlay(ui);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let pt = mouse_point(lparam);
            let mut capture = false;
            ACTIVE_UI.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut() {
                    if let Some(ui) = borrow.as_mut() {
                        if !ui.active {
                            return;
                        }
                        unsafe {
                            let _ = SetFocus(hwnd);
                        }
                        match ui.shared.tool() {
                            AnnotationTool::Select => {
                                let changed = ui.shared.select_at(pt);
                                if changed {
                                    refresh_palette(ui);
                                }
                                refresh_overlay(ui);
                            }
                            AnnotationTool::Number => {
                                ui.shared.add_number_at(pt);
                                refresh_all(ui);
                            }
                            _ => {
                                ui.dragging = true;
                                ui.shared.start_draft(pt);
                                capture = true;
                                refresh_overlay(ui);
                            }
                        }
                    }
                }
            });
            if capture {
                unsafe {
                    let _ = SetCapture(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut was_dragging = false;
            ACTIVE_UI.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut() {
                    if let Some(ui) = borrow.as_mut() {
                        if ui.dragging {
                            was_dragging = true;
                            ui.dragging = false;
                            ui.shared.finish_draft();
                            refresh_all(ui);
                        }
                    }
                }
            });
            if was_dragging {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let mut was_dragging = false;
            ACTIVE_UI.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut() {
                    if let Some(ui) = borrow.as_mut() {
                        if ui.dragging {
                            was_dragging = true;
                            ui.dragging = false;
                        }
                        if ui.shared.has_draft() {
                            ui.shared.cancel_draft();
                        }
                        ui.shared.clear_selection();
                        refresh_all(ui);
                    }
                }
            });
            if was_dragging {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            ACTIVE_UI.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut() {
                    if let Some(ui) = borrow.as_mut() {
                        if ui.dragging {
                            ui.dragging = false;
                            ui.shared.cancel_draft();
                            refresh_overlay(ui);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let (ctrl, alt, shift, win) = current_modifiers();
            ACTIVE_UI.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut() {
                    if let Some(ui) = borrow.as_mut() {
                        apply_shortcut_to_ui(ui, vk, ctrl, alt, shift, win);
                    }
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let kind = ACTIVE_UI.with(|slot| {
                let Ok(borrow) = slot.try_borrow() else {
                    return None;
                };
                let ui = borrow.as_ref()?;
                if !ui.active {
                    return Some(CursorKind::Arrow);
                }
                Some(match ui.shared.tool() {
                    AnnotationTool::Select => CursorKind::Hand,
                    _ => CursorKind::Cross,
                })
            });
            if let Some(kind) = kind {
                if apply_cursor(kind) {
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn palette_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            let pt = mouse_point(lparam);
            let mut changed = false;
            ACTIVE_UI.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut() {
                    if let Some(ui) = borrow.as_mut() {
                        let Some(palette) = ui.palette.as_mut() else {
                            return;
                        };
                        if palette.dragging {
                            let mut cursor = POINT::default();
                            if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
                                let nx = cursor.x - palette.drag_offset.x;
                                let ny = cursor.y - palette.drag_offset.y;
                                if nx != palette.win_x || ny != palette.win_y {
                                    palette.win_x = nx;
                                    palette.win_y = ny;
                                    unsafe {
                                        let _ = SetWindowPos(
                                            palette.hwnd,
                                            HWND_TOPMOST,
                                            nx,
                                            ny,
                                            0,
                                            0,
                                            SWP_NOSIZE | SWP_NOACTIVATE,
                                        );
                                    }
                                }
                            }
                            return;
                        }
                        if !palette.tracking {
                            track_mouse_leave(hwnd);
                            palette.tracking = true;
                        }
                        let next = palette.layout.hit(pt);
                        if next != palette.hovered {
                            palette.hovered = next;
                            changed = true;
                        }
                    }
                }
            });
            if changed {
                ACTIVE_UI.with(|slot| {
                    if let Ok(mut borrow) = slot.try_borrow_mut() {
                        if let Some(ui) = borrow.as_mut() {
                            refresh_palette(ui);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut was_dragging = false;
            ACTIVE_UI.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut() {
                    if let Some(ui) = borrow.as_mut() {
                        if let Some(palette) = ui.palette.as_mut() {
                            if palette.dragging {
                                palette.dragging = false;
                                was_dragging = true;
                            }
                        }
                    }
                }
            });
            if was_dragging {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            ACTIVE_UI.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut() {
                    if let Some(ui) = borrow.as_mut() {
                        if let Some(palette) = ui.palette.as_mut() {
                            palette.dragging = false;
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            ACTIVE_UI.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut() {
                    if let Some(ui) = borrow.as_mut() {
                        let changed = {
                            let Some(palette) = ui.palette.as_mut() else {
                                return;
                            };
                            palette.tracking = false;
                            palette.hovered.take().is_some()
                        };
                        if changed {
                            refresh_palette(ui);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let pt = mouse_point(lparam);
            let mut start_drag = false;
            ACTIVE_UI.with(|slot| {
                if let Ok(mut borrow) = slot.try_borrow_mut() {
                    if let Some(ui) = borrow.as_mut() {
                        if !ui.active {
                            return;
                        }
                        let hit = ui.palette.as_ref().and_then(|p| p.layout.hit(pt));
                        let Some(hit) = hit else {
                            // 点击抓手或卡片空白处：进入自由拖动。
                            if let Some(palette) = ui.palette.as_mut() {
                                if palette.layout.card.contains(pt) {
                                    let mut cursor = POINT::default();
                                    if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
                                        palette.drag_offset = PhysicalPoint::new(
                                            cursor.x - palette.win_x,
                                            cursor.y - palette.win_y,
                                        );
                                        palette.dragging = true;
                                        palette.hovered = None;
                                        start_drag = true;
                                    }
                                }
                            }
                            return;
                        };
                        match hit {
                            PaletteHit::Tool(tool) => {
                                ui.shared.set_tool(tool);
                                refresh_palette(ui);
                            }
                            PaletteHit::Color(idx) => {
                                ui.shared.set_color(idx);
                                refresh_all(ui);
                            }
                            PaletteHit::Delete => {
                                if ui.shared.delete_selected() {
                                    refresh_all(ui);
                                }
                            }
                            PaletteHit::Clear => {
                                if ui.shared.clear_all() {
                                    refresh_all(ui);
                                }
                            }
                            PaletteHit::Done => apply_active(ui, false),
                        }
                    }
                }
            });
            if start_drag {
                unsafe {
                    let _ = SetCapture(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let kind = ACTIVE_UI.with(|slot| {
                let Ok(borrow) = slot.try_borrow() else {
                    return CursorKind::Arrow;
                };
                let Some(palette) = borrow.as_ref().and_then(|ui| ui.palette.as_ref()) else {
                    return CursorKind::Arrow;
                };
                if palette.hovered.is_some() {
                    return CursorKind::Hand;
                }
                let mut cursor = POINT::default();
                if unsafe { GetCursorPos(&mut cursor) }.is_ok() {
                    let local =
                        PhysicalPoint::new(cursor.x - palette.win_x, cursor.y - palette.win_y);
                    if palette.layout.card.contains(local) {
                        return CursorKind::Move;
                    }
                }
                CursorKind::Arrow
            });
            if apply_cursor(kind) {
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_shared() -> Arc<AnnotationShared> {
        AnnotationShared::new(PhysicalRect::new(0, 0, 240, 140), 1.0)
    }

    #[test]
    fn draws_rect_line_number_and_deletes_selected() {
        let shared = test_shared();
        shared.set_tool(AnnotationTool::Rect);
        shared.start_draft(PhysicalPoint::new(10, 10));
        shared.update_draft(PhysicalPoint::new(70, 50));
        assert!(shared.finish_draft());
        assert_eq!(shared.snapshot().shapes.len(), 1);
        match &shared.snapshot().shapes[0].kind {
            ShapeKind::Rect(r) => {
                assert_eq!((r.x, r.y, r.width, r.height), (10, 10, 60, 40));
            }
            other => panic!("unexpected shape: {other:?}"),
        }

        // 过小拖拽不生成图元
        shared.start_draft(PhysicalPoint::new(100, 100));
        shared.update_draft(PhysicalPoint::new(101, 101));
        assert!(!shared.finish_draft());
        assert_eq!(shared.snapshot().shapes.len(), 1);

        shared.set_tool(AnnotationTool::Line);
        shared.start_draft(PhysicalPoint::new(150, 20));
        shared.update_draft(PhysicalPoint::new(220, 80));
        assert!(shared.finish_draft());
        assert_eq!(shared.snapshot().shapes.len(), 2);

        shared.set_tool(AnnotationTool::Number);
        shared.add_number_at(PhysicalPoint::new(30, 110));
        shared.add_number_at(PhysicalPoint::new(80, 110));
        let shapes = shared.snapshot().shapes;
        assert_eq!(shapes.len(), 4);
        assert!(matches!(
            &shapes[2].kind,
            ShapeKind::Number { number: 1, .. }
        ));
        assert!(matches!(
            &shapes[3].kind,
            ShapeKind::Number { number: 2, .. }
        ));

        // 选择第二个序号并删除，剩余序号自动重排为 1
        shared.set_tool(AnnotationTool::Select);
        assert!(shared.select_at(PhysicalPoint::new(80, 110)));
        assert_eq!(shared.snapshot().selected, Some(3));
        assert!(shared.delete_selected());
        let shapes = shared.snapshot().shapes;
        assert_eq!(shapes.len(), 3);
        assert!(matches!(
            &shapes[2].kind,
            ShapeKind::Number { number: 1, .. }
        ));

        // 一键清空
        assert!(shared.clear_all());
        assert!(shared.snapshot().shapes.is_empty());
        assert!(!shared.clear_all());
    }

    #[test]
    fn selection_recolor_and_escape_priority_are_consistent() {
        let shared = test_shared();
        shared.set_tool(AnnotationTool::Rect);
        shared.start_draft(PhysicalPoint::new(20, 20));
        shared.update_draft(PhysicalPoint::new(120, 100));
        assert!(shared.finish_draft());

        shared.set_tool(AnnotationTool::Select);
        assert!(shared.select_at(PhysicalPoint::new(20, 60)));
        assert_eq!(shared.snapshot().selected, Some(0));
        shared.set_color(4);
        assert_eq!(shared.snapshot().shapes[0].color, TOOL_COLORS[4]);

        // 命中测试按绘制顺序取最上层图元
        shared.set_tool(AnnotationTool::Number);
        shared.add_number_at(PhysicalPoint::new(20, 60));
        shared.set_tool(AnnotationTool::Select);
        assert!(shared.select_at(PhysicalPoint::new(20, 60)));
        assert_eq!(shared.snapshot().selected, Some(1));
    }

    #[test]
    fn annotation_is_burned_into_frame_pixels() {
        let shared = test_shared();
        shared.set_tool(AnnotationTool::Line);
        shared.start_draft(PhysicalPoint::new(20, 70));
        shared.update_draft(PhysicalPoint::new(200, 70));
        assert!(shared.finish_draft());
        let mut frame =
            CapturedFrame::new(PhysicalRect::new(0, 0, 240, 140), vec![0u8; 240 * 140 * 4])
                .unwrap();
        let glyphs = HudGlyphCache::new();
        draw_annotations_onto_frame(&mut frame, &shared, &glyphs);
        let idx = (70 * 240 + 110) * 4;
        let c = TOOL_COLORS[0];
        assert_eq!(&frame.bgra[idx..idx + 4], &[c.b, c.g, c.r, 0xFF]);
    }

    #[test]
    fn wave_freehand_stroke_draws_hits_and_shortcuts_match_tools() {
        let shared = test_shared();
        shared.set_tool(AnnotationTool::Wave);
        shared.start_draft(PhysicalPoint::new(10, 10));
        shared.update_draft(PhysicalPoint::new(40, 30));
        shared.update_draft(PhysicalPoint::new(70, 10));
        assert!(shared.finish_draft());
        let shapes = shared.snapshot().shapes;
        assert_eq!(shapes.len(), 1);
        match &shapes[0].kind {
            ShapeKind::Wave { points } => assert_eq!(points.len(), 3),
            other => panic!("unexpected shape: {other:?}"),
        }
        // 命中笔迹附近可选中
        shared.set_tool(AnnotationTool::Select);
        assert!(shared.select_at(PhysicalPoint::new(40, 30)));
        assert_eq!(shared.snapshot().selected, Some(0));

        // 默认快捷键：1 矩形 / 2 圆形 / 3 直线 / 4 序号 / 5 波浪线 / S 选择
        assert_eq!(tool_for_shortcut_key(0x31), Some(AnnotationTool::Rect));
        assert_eq!(tool_for_shortcut_key(0x32), Some(AnnotationTool::Ellipse));
        assert_eq!(tool_for_shortcut_key(0x33), Some(AnnotationTool::Line));
        assert_eq!(tool_for_shortcut_key(0x34), Some(AnnotationTool::Number));
        assert_eq!(tool_for_shortcut_key(0x35), Some(AnnotationTool::Wave));
        assert_eq!(tool_for_shortcut_key(0x53), Some(AnnotationTool::Select));
        assert_eq!(tool_for_shortcut_key(0x61), Some(AnnotationTool::Rect));
        assert_eq!(tool_for_shortcut_key(0x41), None);
    }

    #[test]
    fn palette_layout_hits_tools_colors_and_actions() {
        let layout = PaletteLayout::compute(1.0);
        let grip_pt = PhysicalPoint::new(layout.grip.x + 2, layout.grip.y + 2);
        assert!(layout.card.contains(grip_pt));
        assert_eq!(layout.hit(grip_pt), None);
        let tool_rect = layout.tools[1];
        assert!(matches!(
            layout.hit(PhysicalPoint::new(tool_rect.x + 4, tool_rect.y + 4)),
            Some(PaletteHit::Tool(AnnotationTool::Rect))
        ));
        let swatch = layout.swatches[3];
        assert_eq!(
            layout.hit(PhysicalPoint::new(swatch.x + 2, swatch.y + 2)),
            Some(PaletteHit::Color(3))
        );
        assert_eq!(
            layout.hit(PhysicalPoint::new(layout.delete.x + 3, layout.delete.y + 3)),
            Some(PaletteHit::Delete)
        );
        assert_eq!(
            layout.hit(PhysicalPoint::new(layout.done.x + 3, layout.done.y + 3)),
            Some(PaletteHit::Done)
        );
    }
}
