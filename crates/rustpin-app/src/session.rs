use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalPoint, PhysicalRect, Rgba};
use rustpin_platform::SnapWindow;

use crate::canvas::{AnnotationCanvas, ToolKind};

const HANDLE_HIT_RADIUS: i32 = 8;
const MIN_SELECTION_PX: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorFormat {
    Hex,
    Rgb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

impl ResizeHandle {
    pub const ALL: [Self; 8] = [
        Self::TopLeft,
        Self::Top,
        Self::TopRight,
        Self::Right,
        Self::BottomRight,
        Self::Bottom,
        Self::BottomLeft,
        Self::Left,
    ];

    pub fn position_on(&self, r: PhysicalRect) -> PhysicalPoint {
        let mid_x = r.x + (r.width as i32) / 2;
        let mid_y = r.y + (r.height as i32) / 2;
        match self {
            Self::TopLeft => PhysicalPoint::new(r.x, r.y),
            Self::Top => PhysicalPoint::new(mid_x, r.y),
            Self::TopRight => PhysicalPoint::new(r.right(), r.y),
            Self::Right => PhysicalPoint::new(r.right(), mid_y),
            Self::BottomRight => PhysicalPoint::new(r.right(), r.bottom()),
            Self::Bottom => PhysicalPoint::new(mid_x, r.bottom()),
            Self::BottomLeft => PhysicalPoint::new(r.x, r.bottom()),
            Self::Left => PhysicalPoint::new(r.x, mid_y),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitTarget {
    Outside,
    Inside,
    Handle(ResizeHandle),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragMode {
    Idle,
    Creating {
        anchor: PhysicalPoint,
        snap_candidate: Option<PhysicalRect>,
    },
    Moving {
        origin: PhysicalRect,
        grab: PhysicalPoint,
    },
    Resizing {
        handle: ResizeHandle,
        origin: PhysicalRect,
    },
    Drawing {
        anchor: PhysicalPoint,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarAction {
    Tool(ToolKind),
    Undo,
    Pin,
    Save,
    Copy,
    Cancel,
}

impl ToolbarAction {
    pub const ALL: [Self; 12] = [
        Self::Tool(ToolKind::Rect),
        Self::Tool(ToolKind::Ellipse),
        Self::Tool(ToolKind::Pen),
        Self::Tool(ToolKind::Arrow),
        Self::Tool(ToolKind::Step),
        Self::Tool(ToolKind::Mosaic),
        Self::Tool(ToolKind::Eraser),
        Self::Undo,
        Self::Pin,
        Self::Save,
        Self::Cancel,
        Self::Copy,
    ];

    pub const fn tooltip(&self) -> &'static str {
        match self {
            Self::Tool(ToolKind::Rect) => "矩形",
            Self::Tool(ToolKind::Ellipse) => "椭圆",
            Self::Tool(ToolKind::Pen) => "画笔",
            Self::Tool(ToolKind::Arrow) => "箭头",
            Self::Tool(ToolKind::Step) => "序号",
            Self::Tool(ToolKind::Mosaic) => "马赛克",
            Self::Tool(ToolKind::Eraser) => "橡皮擦",
            Self::Undo => "撤销 (Ctrl+Z)",
            Self::Pin => "贴图 (F3)",
            Self::Save => "保存 (Ctrl+S)",
            Self::Cancel => "取消 (Esc)",
            Self::Copy => "复制 (Enter)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolbarButton {
    pub action: ToolbarAction,
    pub rect: PhysicalRect,
}

pub struct ToolbarLayout {
    pub bar_rect: PhysicalRect,
    pub buttons: [ToolbarButton; 12],
    pub dividers: [i32; 2],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureOutcome {
    CopyImage(PhysicalRect),
    SaveImage(PhysicalRect),
    PinImage(PhysicalRect),
    CopyColor(String),
    Cancelled,
}

/// 截图交互纯状态机（与 Win32 窗口解耦），统一在全局物理像素坐标系下处理框选、拖拽与缩放。
pub struct CaptureSession {
    pub snapshot: CapturedFrame,
    pub monitors: Vec<MonitorInfo>,
    pub snap_windows: Vec<SnapWindow>,
    pub hovered_snap: Option<PhysicalRect>,
    pub cursor: PhysicalPoint,
    pub selection: Option<PhysicalRect>,
    pub drag: DragMode,
    pub color_format: ColorFormat,
    pub hovered_action: Option<ToolbarAction>,
    pub canvas: AnnotationCanvas,
}

impl CaptureSession {
    pub fn new(
        snapshot: CapturedFrame,
        monitors: Vec<MonitorInfo>,
        snap_windows: Vec<SnapWindow>,
        cursor: PhysicalPoint,
    ) -> Self {
        let mut session = Self {
            snapshot,
            monitors,
            snap_windows,
            hovered_snap: None,
            cursor,
            selection: None,
            drag: DragMode::Idle,
            color_format: ColorFormat::Hex,
            hovered_action: None,
            canvas: AnnotationCanvas::default(),
        };
        session.hovered_snap = session.find_snap_rect(cursor);
        session
    }

    pub fn active_highlight(&self) -> Option<PhysicalRect> {
        self.selection.or(self.hovered_snap)
    }

    pub fn attach_snap_elements(&mut self, elements_by_window: Vec<Vec<PhysicalRect>>) {
        for (win, elems) in self.snap_windows.iter_mut().zip(elements_by_window) {
            win.elements = elems;
        }
        if self.selection.is_none() && matches!(self.drag, DragMode::Idle) {
            self.hovered_snap = self.find_snap_rect(self.cursor);
        }
    }

    /// 先按 Z 轴命中鼠标下最前方的顶层窗口，再在其内部控件中选取面积最小的命中区域。
    fn find_snap_rect(&self, pt: PhysicalPoint) -> Option<PhysicalRect> {
        let win = self.snap_windows.iter().find(|w| w.bounds.contains(pt))?;
        win.elements
            .iter()
            .copied()
            .filter(|r| r.contains(pt))
            .min_by_key(|r| (r.width as u64) * (r.height as u64))
            .or(Some(win.bounds))
    }

    pub fn desktop_bounds(&self) -> PhysicalRect {
        self.snapshot.bounds
    }

    pub fn show_magnifier(&self) -> bool {
        !matches!(
            self.drag,
            DragMode::Moving { .. } | DragMode::Drawing { .. }
        ) && self.hovered_action.is_none()
            && self.canvas.active_tool.is_none()
    }

    /// 选区完成后在选区下方生成完整白色图标工具栏（标注工具 | 撤销 | 贴图/保存/取消/复制），触底时自动上翻。
    pub fn toolbar_layout(&self) -> Option<ToolbarLayout> {
        if !matches!(self.drag, DragMode::Idle | DragMode::Drawing { .. }) {
            return None;
        }
        let sel = self.selection?;
        let anchor = PhysicalPoint::new(sel.right() - 1, sel.bottom() - 1);
        let monitor = self
            .monitors
            .iter()
            .find(|m| m.bounds.contains(anchor))
            .or_else(|| self.monitors.first())?;
        let mb = monitor.bounds;
        let scale = monitor.scale_factor().clamp(1.0, 3.0);

        let pad_x = (8.0 * scale).round() as i32;
        let pad_y = (5.0 * scale).round() as i32;
        let grip_w = (16.0 * scale).round() as i32;
        let gap = (3.0 * scale).round() as i32;
        let div_w = (11.0 * scale).round() as i32;
        let btn_size = (32.0 * scale).round() as i32;
        let count = ToolbarAction::ALL.len() as i32;
        let bar_w = pad_x * 2 + grip_w + btn_size * count + gap * (count - 1) + div_w * 2;
        let bar_h = pad_y * 2 + btn_size;
        let margin = (10.0 * scale).round() as i32;

        let bar_x = (sel.right() - bar_w).clamp(mb.x + 8, (mb.right() - bar_w - 8).max(mb.x + 8));
        let bar_y = if sel.bottom() + margin + bar_h + 8 <= mb.bottom() {
            sel.bottom() + margin
        } else if sel.y - margin - bar_h >= mb.y + 8 {
            sel.y - margin - bar_h
        } else {
            (sel.bottom() - margin - bar_h).max(mb.y + 8)
        };

        let bar_rect = PhysicalRect::new(bar_x, bar_y, bar_w as u32, bar_h as u32);
        let mut buttons = [ToolbarButton {
            action: ToolbarAction::Pin,
            rect: PhysicalRect::default(),
        }; 12];
        let mut dividers = [0i32; 2];

        let mut cx = bar_x + pad_x + grip_w;
        let by = bar_y + pad_y;
        for (i, &action) in ToolbarAction::ALL.iter().enumerate() {
            if i == 7 {
                dividers[0] = cx + div_w / 2;
                cx += div_w;
            } else if i == 8 {
                dividers[1] = cx + div_w / 2;
                cx += div_w;
            }
            buttons[i] = ToolbarButton {
                action,
                rect: PhysicalRect::new(cx, by, btn_size as u32, btn_size as u32),
            };
            cx += btn_size + gap;
        }

        Some(ToolbarLayout {
            bar_rect,
            buttons,
            dividers,
        })
    }

    pub fn hit_toolbar(&self, pt: PhysicalPoint) -> Option<ToolbarAction> {
        let layout = self.toolbar_layout()?;
        layout
            .buttons
            .iter()
            .find(|b| b.rect.contains(pt))
            .map(|b| b.action)
    }

    pub fn trigger_toolbar(&mut self, action: ToolbarAction) -> Option<CaptureOutcome> {
        match action {
            ToolbarAction::Tool(kind) => {
                self.canvas.toggle_tool(kind);
                None
            }
            ToolbarAction::Undo => {
                self.canvas.undo();
                None
            }
            ToolbarAction::Pin => self.confirm_pin(),
            ToolbarAction::Save => self.confirm_save(),
            ToolbarAction::Copy => self.confirm_copy(),
            ToolbarAction::Cancel => Some(CaptureOutcome::Cancelled),
        }
    }

    pub fn current_color(&self) -> Option<Rgba> {
        self.snapshot.pixel_at_global(self.cursor)
    }

    pub fn formatted_color(&self) -> Option<String> {
        let c = self.current_color()?;
        Some(match self.color_format {
            ColorFormat::Hex => c.to_hex(),
            ColorFormat::Rgb => c.to_rgb_string(),
        })
    }

    pub fn toggle_color_format(&mut self) {
        self.color_format = match self.color_format {
            ColorFormat::Hex => ColorFormat::Rgb,
            ColorFormat::Rgb => ColorFormat::Hex,
        };
    }

    pub fn hit_test(&self, pt: PhysicalPoint) -> HitTarget {
        let Some(sel) = self.selection else {
            return HitTarget::Outside;
        };

        for handle in ResizeHandle::ALL {
            let hp = handle.position_on(sel);
            if (pt.x - hp.x).abs() <= HANDLE_HIT_RADIUS && (pt.y - hp.y).abs() <= HANDLE_HIT_RADIUS
            {
                return HitTarget::Handle(handle);
            }
        }

        if sel.contains(pt) {
            HitTarget::Inside
        } else {
            HitTarget::Outside
        }
    }

    pub fn on_left_down(&mut self, pt: PhysicalPoint) {
        self.cursor = pt;
        match self.hit_test(pt) {
            HitTarget::Handle(handle) => {
                if let Some(origin) = self.selection {
                    self.drag = DragMode::Resizing { handle, origin };
                }
            }
            HitTarget::Inside => {
                if self.canvas.active_tool.is_some() {
                    self.canvas.begin_draw(pt);
                    self.drag = DragMode::Drawing { anchor: pt };
                } else if let Some(origin) = self.selection {
                    self.drag = DragMode::Moving { origin, grab: pt };
                }
            }
            HitTarget::Outside => {
                let snap_candidate = if self.selection.is_none() {
                    self.hovered_snap.or_else(|| self.find_snap_rect(pt))
                } else {
                    None
                };
                self.selection = None;
                self.hovered_snap = snap_candidate;
                self.drag = DragMode::Creating {
                    anchor: pt,
                    snap_candidate,
                };
            }
        }
    }

    pub fn on_mouse_move(&mut self, pt: PhysicalPoint) {
        self.cursor = pt;
        let bounds = self.desktop_bounds();

        match self.drag {
            DragMode::Idle => {
                if self.selection.is_none() {
                    self.hovered_snap = self.find_snap_rect(pt);
                    self.hovered_action = None;
                } else {
                    self.hovered_snap = None;
                    self.hovered_action = self.hit_toolbar(pt);
                }
            }
            DragMode::Creating { anchor, .. } => {
                if (pt.x - anchor.x).abs() >= 3 || (pt.y - anchor.y).abs() >= 3 {
                    self.hovered_snap = None;
                    let raw = PhysicalRect::from_points(anchor, pt);
                    self.selection = raw.intersect(&bounds);
                }
            }
            DragMode::Moving { origin, grab } => {
                let moved = origin.translated(pt.x - grab.x, pt.y - grab.y);
                self.selection = Some(moved.clamp_within(&bounds));
            }
            DragMode::Resizing { handle, origin } => {
                let resized = resize_rect(origin, handle, pt);
                self.selection = resized.intersect(&bounds);
            }
            DragMode::Drawing { anchor } => {
                self.canvas.update_draw(anchor, pt);
            }
        }
    }

    pub fn on_left_up(&mut self, pt: PhysicalPoint) {
        let drag = self.drag;
        self.on_mouse_move(pt);
        self.drag = DragMode::Idle;

        if matches!(drag, DragMode::Drawing { .. }) {
            self.canvas.finish_draw();
            return;
        }

        if let DragMode::Creating {
            anchor,
            snap_candidate,
        } = drag
        {
            // 未发生拖拽且命中窗口轮廓时，单击直接锁定该窗口为选区。
            if (pt.x - anchor.x).abs() < 3 && (pt.y - anchor.y).abs() < 3 {
                if let Some(snapped) = snap_candidate {
                    self.selection = Some(snapped);
                    self.hovered_snap = None;
                    self.hovered_action = self.hit_toolbar(pt);
                    return;
                }
            }
        }

        if let Some(sel) = self.selection {
            if sel.width < MIN_SELECTION_PX || sel.height < MIN_SELECTION_PX {
                self.selection = None;
                self.hovered_snap = self.find_snap_rect(pt);
            }
        }
    }

    // 激活标注工具时右键先退出工具；已有选区时清空选区；无选区时直接取消本次截图。
    pub fn on_right_click(&mut self) -> Option<CaptureOutcome> {
        if self.canvas.active_tool.is_some() {
            self.canvas.active_tool = None;
            self.canvas.draft = None;
            self.drag = DragMode::Idle;
            None
        } else if self.selection.is_some() {
            self.selection = None;
            self.canvas.clear();
            self.drag = DragMode::Idle;
            self.hovered_action = None;
            self.hovered_snap = self.find_snap_rect(self.cursor);
            None
        } else {
            Some(CaptureOutcome::Cancelled)
        }
    }

    pub fn on_double_click(&self, pt: PhysicalPoint) -> Option<CaptureOutcome> {
        let sel = self.selection?;
        sel.contains(pt).then_some(CaptureOutcome::CopyImage(sel))
    }

    pub fn nudge(&mut self, dx: i32, dy: i32) {
        if let Some(sel) = self.selection {
            self.selection = Some(sel.translated(dx, dy).clamp_within(&self.desktop_bounds()));
        }
    }

    pub fn select_all(&mut self) {
        self.selection = Some(self.desktop_bounds());
        self.drag = DragMode::Idle;
    }

    pub fn confirm_copy(&self) -> Option<CaptureOutcome> {
        let rect = self.selection.unwrap_or_else(|| self.desktop_bounds());
        (!rect.is_empty()).then_some(CaptureOutcome::CopyImage(rect))
    }

    pub fn confirm_save(&self) -> Option<CaptureOutcome> {
        let rect = self.selection.unwrap_or_else(|| self.desktop_bounds());
        (!rect.is_empty()).then_some(CaptureOutcome::SaveImage(rect))
    }

    pub fn confirm_pin(&self) -> Option<CaptureOutcome> {
        let rect = self.selection.unwrap_or_else(|| self.desktop_bounds());
        (!rect.is_empty()).then_some(CaptureOutcome::PinImage(rect))
    }

    pub fn confirm_copy_color(&self) -> Option<CaptureOutcome> {
        self.formatted_color().map(CaptureOutcome::CopyColor)
    }
}

fn resize_rect(origin: PhysicalRect, handle: ResizeHandle, pt: PhysicalPoint) -> PhysicalRect {
    let mut left = origin.x;
    let mut top = origin.y;
    let mut right = origin.right();
    let mut bottom = origin.bottom();

    match handle {
        ResizeHandle::TopLeft => {
            left = pt.x;
            top = pt.y;
        }
        ResizeHandle::Top => top = pt.y,
        ResizeHandle::TopRight => {
            right = pt.x;
            top = pt.y;
        }
        ResizeHandle::Right => right = pt.x,
        ResizeHandle::BottomRight => {
            right = pt.x;
            bottom = pt.y;
        }
        ResizeHandle::Bottom => bottom = pt.y,
        ResizeHandle::BottomLeft => {
            left = pt.x;
            bottom = pt.y;
        }
        ResizeHandle::Left => left = pt.x,
    }

    PhysicalRect::from_points(
        PhysicalPoint::new(left, top),
        PhysicalPoint::new(right, bottom),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_session() -> CaptureSession {
        let bounds = PhysicalRect::new(0, 0, 1920, 1080);
        let frame = CapturedFrame::new(bounds, vec![0x80; 1920 * 1080 * 4]).unwrap();
        let monitor = MonitorInfo {
            id: 0,
            name: "DISPLAY1".into(),
            bounds,
            dpi: 96,
            is_primary: true,
        };
        CaptureSession::new(
            frame,
            vec![monitor],
            vec![SnapWindow {
                hwnd: 1,
                bounds: PhysicalRect::new(200, 200, 600, 400),
                elements: vec![
                    PhysicalRect::new(200, 200, 180, 400),
                    PhysicalRect::new(380, 200, 420, 400),
                ],
            }],
            PhysicalPoint::new(100, 100),
        )
    }

    #[test]
    fn click_snaps_smallest_ui_element() {
        let mut s = test_session();
        s.on_mouse_move(PhysicalPoint::new(250, 300));
        assert_eq!(s.hovered_snap, Some(PhysicalRect::new(200, 200, 180, 400)));

        s.on_mouse_move(PhysicalPoint::new(500, 300));
        assert_eq!(s.hovered_snap, Some(PhysicalRect::new(380, 200, 420, 400)));

        s.on_left_down(PhysicalPoint::new(500, 300));
        s.on_left_up(PhysicalPoint::new(500, 300));
        assert_eq!(s.selection, Some(PhysicalRect::new(380, 200, 420, 400)));
        assert_eq!(s.hovered_snap, None);
    }

    #[test]
    fn create_move_and_resize_selection() {
        let mut s = test_session();

        s.on_left_down(PhysicalPoint::new(100, 100));
        s.on_mouse_move(PhysicalPoint::new(300, 250));
        s.on_left_up(PhysicalPoint::new(300, 250));
        assert_eq!(s.selection, Some(PhysicalRect::new(100, 100, 200, 150)));

        s.on_left_down(PhysicalPoint::new(150, 150));
        s.on_mouse_move(PhysicalPoint::new(200, 170));
        s.on_left_up(PhysicalPoint::new(200, 170));
        assert_eq!(s.selection, Some(PhysicalRect::new(150, 120, 200, 150)));

        s.on_left_down(PhysicalPoint::new(350, 270));
        s.on_mouse_move(PhysicalPoint::new(400, 300));
        s.on_left_up(PhysicalPoint::new(400, 300));
        assert_eq!(s.selection, Some(PhysicalRect::new(150, 120, 250, 180)));
    }

    #[test]
    fn right_click_clears_first_then_cancels() {
        let mut s = test_session();
        s.selection = Some(PhysicalRect::new(10, 10, 100, 100));

        assert_eq!(s.on_right_click(), None);
        assert_eq!(s.selection, None);
        assert_eq!(s.on_right_click(), Some(CaptureOutcome::Cancelled));
    }
}
