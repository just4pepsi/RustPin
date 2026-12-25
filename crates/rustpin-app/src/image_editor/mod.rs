//! 独立「图像编辑」窗口模块（长截图编辑入口，支持条带裁切、框选裁剪、平滑缩放平移与全套矢量标注）。
//!
//! 模块职责拆分：
//! - [state]：纯文档状态机、视口缩放平移变换、条带删减/框选裁剪像素算法与跨标注撤销栈；
//! - [render]：自定义白底标题栏、圆角点阵画布、高清晰度缩放图像 blitter、红色虚线裁切条带与底部工具栏自绘（纯 BGRA 缓冲）；
//! - mod.rs：跨平台 [`EditorSession`] 交互控制器与导出动作；窗口壳已迁移至 Slint（`ImageEditorWindow`）。

mod render;
mod state;

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect};
use rustpin_platform::{
    save_png_with_dialog, write_image_to_clipboard, PlatformError, WindowHandle,
};
use tracing::{error, info};

use crate::canvas::{MosaicEffect, ShapeKind, StrokeMode, ToolKind};
use crate::pin;
use crate::toast;

use self::render::{
    compute_empty_layout, render_editor_to_backbuffer, render_empty_editor_to_backbuffer,
    CompositeCache, EditorBackBuffer, EditorControl, EditorLayout, RenderScope,
};
use self::state::{
    CropHandle, EditorTool, ImageEditorDoc, StripAxisMode, StripOrientation, StripSelection,
};

static NEXT_EDITOR_ID: AtomicU64 = AtomicU64::new(1);
static ACTIVE_EDITOR_COUNT: AtomicUsize = AtomicUsize::new(0);

/// 返回当前处于打开状态的图像编辑窗口数量（供空闲内存回收协调使用）。
pub fn active_count() -> usize {
    ACTIVE_EDITOR_COUNT.load(Ordering::Relaxed)
}

/// 标记打开一个新的图像编辑窗口（由 Slint 宿主调用）。
pub(crate) fn register_open() -> u64 {
    ACTIVE_EDITOR_COUNT.fetch_add(1, Ordering::Relaxed);
    NEXT_EDITOR_ID.fetch_add(1, Ordering::Relaxed)
}

/// 标记关闭一个图像编辑窗口（由 Slint 宿主调用）。
pub(crate) fn register_closed() {
    let prev = ACTIVE_EDITOR_COUNT.load(Ordering::Relaxed);
    if prev > 0 {
        ACTIVE_EDITOR_COUNT.fetch_sub(1, Ordering::Relaxed);
    }
    crate::memory::reclaim_after_transient_close();
}

/// 打开独立的 Slint 图像编辑窗口，默认以最佳自适应缩放居中展示。
pub fn open_image_editor(frame: CapturedFrame) -> Result<(), PlatformError> {
    crate::settings_ui::open_image_editor(frame)
}

/// 打开空的独立 Slint 图像编辑窗口，支持点击导入或直接拖入本地图片后进入长截图编辑模式。
pub fn open_empty_image_editor() -> Result<(), PlatformError> {
    crate::settings_ui::open_empty_image_editor()
}

/// 解码本地图片文件（Windows 使用系统 WIC 支持 PNG/JPG/BMP/GIF/WEBP/TIFF；其他平台回退 PNG）。
pub fn decode_local_image(path: &std::path::Path) -> Result<CapturedFrame, String> {
    match rustpin_platform::decode_image_file(path) {
        Ok(frame) => Ok(frame),
        Err(PlatformError::Unsupported(_)) => {
            let bytes = std::fs::read(path).map_err(|e| format!("读取图片失败: {e}"))?;
            CapturedFrame::decode_png(PhysicalPoint::new(0, 0), &bytes)
                .ok_or_else(|| "解码图片失败".to_string())
        }
        Err(err) => Err(format!("解码图片失败: {err}")),
    }
}

/// 与 Slint `ImageEditorWindow.cursor-kind` 一一对应的光标枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum EditorCursor {
    Arrow = 0,
    Hand = 1,
    Cross = 2,
    SizeAll = 3,
    IBeam = 4,
    SizeNS = 5,
    SizeWE = 6,
    SizeNWSE = 7,
    SizeNESW = 8,
}

/// 编辑器操作产生的宿主侧动作。
pub enum EditorAction {
    None,
    Close,
    Minimize,
    StartTitleDrag,
    SetTopmost(bool),
    ImportImage,
    Pin(CapturedFrame),
    Save(CapturedFrame),
    Copy(CapturedFrame),
}

#[derive(Debug, Clone, Copy)]
enum DragAction {
    Idle,
    TitleDrag,
    Panning {
        start_client: PhysicalPoint,
        orig_pan_x: f32,
        orig_pan_y: f32,
    },
    NewStrip {
        anchor_img: PhysicalPoint,
        anchor_client: PhysicalPoint,
        locked: Option<StripOrientation>,
        had_existing: bool,
    },
    AdjustStrip {
        handle: CropHandle,
        orig: StripSelection,
        anchor_img: PhysicalPoint,
    },
    NewCrop {
        anchor_img: PhysicalPoint,
    },
    AdjustCrop {
        handle: CropHandle,
        orig: PhysicalRect,
        anchor_img: PhysicalPoint,
    },
    Annotating {
        anchor_img: PhysicalPoint,
    },
}

/// 跨平台图像编辑会话状态（供 Slint 宿主驱动鼠键/滚轮/键盘事件与像素渲染）。
pub struct EditorSession {
    pub scale: f32,
    pub width: i32,
    pub height: i32,
    pub topmost: bool,
    empty_mode: bool,
    backbuffer: EditorBackBuffer,
    backbuffer_ready: bool,
    chrome_dirty: bool,
    canvas_dirty: bool,
    doc: ImageEditorDoc,
    cache: CompositeCache,
    layout: EditorLayout,
    hovered: Option<EditorControl>,
    hovered_handle: Option<CropHandle>,
    drag: DragAction,
    last_pointer: PhysicalPoint,
}

impl EditorSession {
    pub fn new(frame: CapturedFrame, width: i32, height: i32, scale: f32) -> Self {
        let s = scale.clamp(1.0, 3.0);
        let w = width.max(1);
        let h = height.max(1);
        let mut doc = ImageEditorDoc::new(frame);
        let layout = EditorLayout::compute(w, h, s, &doc);
        doc.viewport
            .fit_to_canvas(doc.width(), doc.height(), layout.canvas_rect, s);
        let layout = EditorLayout::compute(w, h, s, &doc);
        Self {
            scale: s,
            width: w,
            height: h,
            topmost: true,
            empty_mode: false,
            backbuffer: EditorBackBuffer::new(w, h),
            backbuffer_ready: false,
            chrome_dirty: true,
            canvas_dirty: true,
            doc,
            cache: CompositeCache::default(),
            layout,
            hovered: None,
            hovered_handle: None,
            drag: DragAction::Idle,
            last_pointer: PhysicalPoint::new(0, 0),
        }
    }

    /// 创建无图片空态编辑会话（展示导入/拖入引导页，导入图片后调用 [`Self::load_frame`] 进入编辑）。
    pub fn new_empty(width: i32, height: i32, scale: f32) -> Self {
        let s = scale.clamp(1.0, 3.0);
        let w = width.max(1);
        let h = height.max(1);
        let placeholder =
            CapturedFrame::new(PhysicalRect::new(0, 0, 16, 16), vec![0xFFu8; 16 * 16 * 4])
                .expect("16x16 placeholder frame is valid");
        let doc = ImageEditorDoc::new(placeholder);
        let layout = compute_empty_layout(w, h, s);
        Self {
            scale: s,
            width: w,
            height: h,
            topmost: true,
            empty_mode: true,
            backbuffer: EditorBackBuffer::new(w, h),
            backbuffer_ready: false,
            chrome_dirty: true,
            canvas_dirty: true,
            doc,
            cache: CompositeCache::default(),
            layout,
            hovered: None,
            hovered_handle: None,
            drag: DragAction::Idle,
            last_pointer: PhysicalPoint::new(0, 0),
        }
    }

    /// 加载或替换当前编辑的图片，自动切换至完整长截图编辑模式并自适应视口。
    pub fn load_frame(&mut self, frame: CapturedFrame) {
        self.doc = ImageEditorDoc::new(frame);
        self.empty_mode = false;
        self.cache = CompositeCache::default();
        self.hovered = None;
        self.hovered_handle = None;
        self.drag = DragAction::Idle;
        self.relayout();
        self.doc.viewport.fit_to_canvas(
            self.doc.width(),
            self.doc.height(),
            self.layout.canvas_rect,
            self.scale,
        );
        self.relayout();
        self.mark_full_dirty();
    }

    pub fn resize(&mut self, width: i32, height: i32, scale: f32) {
        let w = width.max(1);
        let h = height.max(1);
        let s = scale.clamp(1.0, 3.0);
        if w == self.width && h == self.height && (s - self.scale).abs() < 0.01 {
            return;
        }
        self.width = w;
        self.height = h;
        self.scale = s;
        if self.backbuffer.size() != (w, h) {
            self.backbuffer = EditorBackBuffer::new(w, h);
            self.backbuffer_ready = false;
        }
        self.relayout();
        let canvas_rc = self.layout.canvas_rect;
        let (iw, ih) = (self.doc.width(), self.doc.height());
        self.doc.viewport.clamp_pan(canvas_rc, iw, ih);
        self.relayout();
        self.mark_full_dirty();
    }

    pub fn is_title_dragging(&self) -> bool {
        matches!(self.drag, DragAction::TitleDrag)
    }

    pub fn cursor(&self) -> EditorCursor {
        if self.hovered.is_some() {
            return EditorCursor::Hand;
        }
        if matches!(self.drag, DragAction::Panning { .. }) {
            return EditorCursor::SizeAll;
        }
        if let Some(h) = self.hovered_handle {
            return cursor_for_handle(h, self.doc.strip.map(|s| s.orientation));
        }
        if self.layout.canvas_rect.contains(self.last_pointer) && !self.empty_mode {
            return match self.doc.active_tool {
                None => EditorCursor::SizeAll,
                Some(EditorTool::Annotate(ToolKind::Text)) => EditorCursor::IBeam,
                Some(EditorTool::StripCut | EditorTool::RectCrop | EditorTool::Annotate(_)) => {
                    EditorCursor::Cross
                }
            };
        }
        EditorCursor::Arrow
    }

    /// 若有脏区域则光栅化并返回 `(width, height, bgra_pixels)`。
    pub fn render_if_dirty(&mut self) -> Option<(u32, u32, &[u8])> {
        let scope = if self.chrome_dirty || !self.backbuffer_ready {
            RenderScope::Full
        } else if self.canvas_dirty {
            RenderScope::CanvasOnly
        } else {
            return None;
        };
        if self.empty_mode {
            render_empty_editor_to_backbuffer(
                &mut self.backbuffer,
                &self.layout,
                self.topmost,
                self.hovered,
            );
            self.chrome_dirty = false;
            self.canvas_dirty = false;
            self.backbuffer_ready = true;
            let (w, h) = self.backbuffer.size();
            return Some((w as u32, h as u32, self.backbuffer.pixels()));
        }
        render_editor_to_backbuffer(
            &mut self.backbuffer,
            &self.layout,
            &self.doc,
            &mut self.cache,
            self.topmost,
            self.hovered,
            scope,
        );
        self.chrome_dirty = false;
        self.canvas_dirty = false;
        self.backbuffer_ready = true;
        let (w, h) = self.backbuffer.size();
        Some((w as u32, h as u32, self.backbuffer.pixels()))
    }

    pub fn pointer_move(&mut self, pt: PhysicalPoint, shift: bool) {
        self.last_pointer = pt;
        if matches!(self.drag, DragAction::TitleDrag) {
            return;
        }
        if !matches!(self.drag, DragAction::Idle) {
            if self.update_drag(pt, shift) {
                self.mark_canvas_dirty();
            }
            return;
        }
        let next_hov = self.layout.hit_test(pt).map(|h| h.id);
        let next_handle =
            if !self.empty_mode && next_hov.is_none() && self.layout.canvas_rect.contains(pt) {
                match self.doc.active_tool {
                    Some(EditorTool::StripCut) => {
                        self.doc
                            .hit_strip_handle(pt, self.layout.canvas_rect, self.scale)
                    }
                    Some(EditorTool::RectCrop) => {
                        self.doc
                            .hit_crop_handle(pt, self.layout.canvas_rect, self.scale)
                    }
                    Some(EditorTool::Annotate(_)) | None => None,
                }
            } else {
                None
            };
        if next_hov != self.hovered {
            self.hovered = next_hov;
            self.hovered_handle = next_handle;
            self.mark_full_dirty();
        } else if next_handle != self.hovered_handle {
            self.hovered_handle = next_handle;
        }
    }

    pub fn pointer_leave(&mut self) {
        self.hovered_handle = None;
        if self.hovered.take().is_some() {
            self.mark_full_dirty();
        }
    }

    /// `button`: `0`=左键，`1`=右键，`2`=中键。
    pub fn pointer_down(&mut self, pt: PhysicalPoint, button: i32) -> EditorAction {
        self.last_pointer = pt;
        if button == 2 {
            if self.empty_mode {
                return EditorAction::None;
            }
            if self.layout.canvas_rect.contains(pt) {
                if self.hovered.take().is_some() {
                    self.mark_full_dirty();
                }
                self.drag = DragAction::Panning {
                    start_client: pt,
                    orig_pan_x: self.doc.viewport.pan_x,
                    orig_pan_y: self.doc.viewport.pan_y,
                };
            }
            return EditorAction::None;
        }
        if button != 0 {
            return EditorAction::None;
        }

        if let Some(hit) = self.layout.hit_test(pt) {
            let action = self.handle_control_click(hit.id);
            self.mark_full_dirty();
            return action;
        }

        if self.layout.is_titlebar_drag_area(pt) {
            self.drag = DragAction::TitleDrag;
            return EditorAction::StartTitleDrag;
        }

        if self.empty_mode {
            return EditorAction::None;
        }
        if self.layout.canvas_rect.contains(pt) {
            let cleared_hover = self.hovered.take().is_some();
            let canvas_rc = self.layout.canvas_rect;
            match self.doc.active_tool {
                None => {
                    self.drag = DragAction::Panning {
                        start_client: pt,
                        orig_pan_x: self.doc.viewport.pan_x,
                        orig_pan_y: self.doc.viewport.pan_y,
                    };
                    if cleared_hover {
                        self.mark_full_dirty();
                    }
                }
                Some(tool) => {
                    let img_pt = self.doc.viewport.client_to_image_clamped(
                        pt,
                        canvas_rc,
                        self.doc.width(),
                        self.doc.height(),
                    );
                    match tool {
                        EditorTool::StripCut => {
                            if let (Some(h), Some(orig)) = (
                                self.doc.hit_strip_handle(pt, canvas_rc, self.scale),
                                self.doc.strip,
                            ) {
                                self.drag = DragAction::AdjustStrip {
                                    handle: h,
                                    orig,
                                    anchor_img: img_pt,
                                };
                            } else {
                                let had_existing = self.doc.strip.take().is_some();
                                let initial_orient = match self.doc.strip_axis {
                                    StripAxisMode::Row => Some(StripOrientation::Horizontal),
                                    StripAxisMode::Column => Some(StripOrientation::Vertical),
                                    StripAxisMode::Auto => None,
                                };
                                self.drag = DragAction::NewStrip {
                                    anchor_img: img_pt,
                                    anchor_client: pt,
                                    locked: initial_orient,
                                    had_existing,
                                };
                            }
                            self.sync_cut_confirm_button();
                            if cleared_hover {
                                self.mark_full_dirty();
                            } else {
                                self.mark_canvas_dirty();
                            }
                        }
                        EditorTool::RectCrop => {
                            if let (Some(h), Some(orig)) = (
                                self.doc.hit_crop_handle(pt, canvas_rc, self.scale),
                                self.doc.crop_rect,
                            ) {
                                self.drag = DragAction::AdjustCrop {
                                    handle: h,
                                    orig,
                                    anchor_img: img_pt,
                                };
                            } else {
                                self.doc.crop_rect = None;
                                self.drag = DragAction::NewCrop { anchor_img: img_pt };
                            }
                            self.sync_cut_confirm_button();
                            if cleared_hover {
                                self.mark_full_dirty();
                            } else {
                                self.mark_canvas_dirty();
                            }
                        }
                        EditorTool::Annotate(ToolKind::Text) => {
                            if self.doc.canvas.select_text_at(img_pt).is_none() {
                                if self.doc.canvas.editing_text.is_some() {
                                    self.doc.canvas.commit_text();
                                } else {
                                    let min_w = crate::canvas::TEXT_BOX_MIN_WIDTH as i32;
                                    let img_w = self.doc.width() as i32;
                                    let img_h = self.doc.height() as i32;
                                    let bx = img_pt.x.clamp(0, (img_w - min_w).max(0));
                                    let est_h = (self.doc.canvas.text_size as f32 * 1.32).ceil()
                                        as i32
                                        + crate::canvas::TEXT_BOX_PAD_Y * 2;
                                    let by =
                                        (img_pt.y - est_h / 2).clamp(0, (img_h - est_h).max(0));
                                    let avail_w = (img_w - bx).max(min_w) as u32;
                                    self.doc.canvas.begin_text_box(
                                        PhysicalPoint::new(bx, by),
                                        avail_w,
                                        false,
                                    );
                                }
                            }
                            self.mark_full_dirty();
                        }
                        EditorTool::Annotate(kind) => {
                            self.doc.canvas.begin_draw(img_pt);
                            if kind != ToolKind::Step {
                                self.drag = DragAction::Annotating { anchor_img: img_pt };
                            }
                            self.mark_full_dirty();
                        }
                    }
                }
            }
        }
        EditorAction::None
    }

    pub fn pointer_up(&mut self, button: i32) {
        if button == 1 {
            if self.doc.canvas.is_editing_text() {
                self.doc.canvas.commit_text();
                self.mark_full_dirty();
            } else if self.doc.cancel_pending_cut() {
                self.relayout();
                self.mark_full_dirty();
            }
            return;
        }
        if button == 2 {
            if matches!(self.drag, DragAction::Panning { .. }) {
                self.drag = DragAction::Idle;
            }
            return;
        }
        if !matches!(self.drag, DragAction::Idle) {
            match self.finish_drag() {
                Some(RenderScope::Full) => self.mark_full_dirty(),
                Some(RenderScope::CanvasOnly) => self.mark_canvas_dirty(),
                None => {}
            }
        }
    }

    pub fn double_click(&mut self, pt: PhysicalPoint) {
        if self.layout.hit_test(pt).is_none()
            && self.layout.canvas_rect.contains(pt)
            && self.doc.active_tool.is_none()
        {
            if (self.doc.viewport.zoom - 1.0).abs() < 0.02 {
                self.fit_to_canvas();
            } else {
                self.doc.viewport.reset_actual_size();
            }
            self.relayout();
            self.mark_full_dirty();
        }
    }

    pub fn scroll(&mut self, anchor: PhysicalPoint, delta_y_logical: f32, shift: bool) {
        if delta_y_logical.abs() < 0.01 {
            return;
        }
        if shift && matches!(self.doc.active_tool, Some(EditorTool::Annotate(_))) {
            if self
                .doc
                .canvas
                .adjust_thickness(if delta_y_logical > 0.0 { 1 } else { -1 })
            {
                if self.hovered.is_some() {
                    self.mark_full_dirty();
                } else {
                    self.mark_canvas_dirty();
                }
            }
            return;
        }
        let steps = (delta_y_logical.abs() / 30.0).clamp(0.25, 3.0);
        let factor = if delta_y_logical > 0.0 {
            1.12f32.powf(steps)
        } else {
            (1.0 / 1.12f32).powf(steps)
        };
        let canvas_rc = self.layout.canvas_rect;
        let center = if canvas_rc.contains(anchor) {
            anchor
        } else {
            PhysicalPoint::new(
                canvas_rc.x + canvas_rc.width as i32 / 2,
                canvas_rc.y + canvas_rc.height as i32 / 2,
            )
        };
        let (iw, ih) = (self.doc.width(), self.doc.height());
        if self
            .doc
            .viewport
            .zoom_around_point(factor, center, canvas_rc, iw, ih)
        {
            self.relayout();
            self.mark_full_dirty();
        }
    }

    /// 返回当前文字标注编辑位置在编辑窗口客户区物理像素下的 `(x, y, height)`（供 IME 候选框定位）。
    pub fn ime_target(&self) -> Option<(i32, i32, u32)> {
        let edit = self.doc.canvas.editing_text.as_ref()?;
        let (sx, sy, _, _) = self.doc.viewport.image_screen_rect(
            self.layout.canvas_rect,
            self.doc.width(),
            self.doc.height(),
        );
        let px = (sx + edit.pos.x as f32 * self.doc.viewport.zoom).round() as i32;
        let py = (sy + edit.pos.y as f32 * self.doc.viewport.zoom).round() as i32;
        let h = (edit.font_size as f32 * self.doc.viewport.zoom)
            .round()
            .max(14.0) as u32;
        Some((px, py, h))
    }

    pub fn key_action(&mut self, text: &str, ctrl: bool, shift: bool) -> EditorAction {
        let mut dirty = false;
        let mut action = EditorAction::None;

        // Slint 特殊按键字符编码：\n/\r=Enter, \u{1b}=Esc, \u{8}=Backspace
        if text == "\n" || text == "\r" {
            if self.doc.canvas.is_editing_text() {
                if ctrl {
                    self.doc.canvas.commit_text();
                } else {
                    self.doc.canvas.push_text_char('\n');
                }
                dirty = true;
            } else if self.doc.apply_pending_cut() {
                self.relayout();
                dirty = true;
            }
        } else if text == "\u{1b}" {
            if self.doc.canvas.is_editing_text() {
                self.doc.canvas.commit_text();
                dirty = true;
            } else if self.doc.cancel_pending_cut() {
                self.relayout();
                dirty = true;
            } else {
                action = EditorAction::Close;
            }
        } else if !self.doc.canvas.is_editing_text() {
            let mut handled = false;
            if let Some(vk) = editor_slint_key_to_vk(text) {
                let sc = crate::config::current_system_shortcuts();
                if crate::config::matches_system_key(&sc.undo, vk, ctrl, false, shift) {
                    if self.doc.undo() {
                        self.relayout();
                        dirty = true;
                    }
                    handled = true;
                } else if crate::config::matches_system_key(&sc.redo, vk, ctrl, false, shift) {
                    if self.doc.redo() {
                        self.relayout();
                        dirty = true;
                    }
                    handled = true;
                } else if !self.empty_mode
                    && crate::config::matches_system_key(&sc.copy, vk, ctrl, false, shift)
                {
                    action = EditorAction::Copy(self.doc.export_frame());
                    handled = true;
                } else if !self.empty_mode
                    && crate::config::matches_system_key(&sc.save, vk, ctrl, false, shift)
                {
                    action = EditorAction::Save(self.doc.export_frame());
                    handled = true;
                } else if !self.empty_mode
                    && crate::config::matches_system_key(&sc.pin, vk, ctrl, false, shift)
                {
                    action = EditorAction::Pin(self.doc.export_frame());
                    handled = true;
                }
            }
            if !handled && ctrl {
                let lower = text.to_ascii_lowercase();
                if lower == "z" && shift {
                    if self.doc.redo() {
                        self.relayout();
                        dirty = true;
                    }
                } else if lower == "o" {
                    action = EditorAction::ImportImage;
                } else if lower == "0" {
                    self.fit_to_canvas();
                    self.relayout();
                    dirty = true;
                } else if lower == "1" {
                    self.doc.viewport.reset_actual_size();
                    self.relayout();
                    dirty = true;
                } else if lower == "=" || lower == "+" {
                    let rc = self.layout.canvas_rect;
                    let c =
                        PhysicalPoint::new(rc.x + rc.width as i32 / 2, rc.y + rc.height as i32 / 2);
                    let (iw, ih) = (self.doc.width(), self.doc.height());
                    if self.doc.viewport.zoom_around_point(1.2, c, rc, iw, ih) {
                        self.relayout();
                        dirty = true;
                    }
                } else if lower == "-" {
                    let rc = self.layout.canvas_rect;
                    let c =
                        PhysicalPoint::new(rc.x + rc.width as i32 / 2, rc.y + rc.height as i32 / 2);
                    let (iw, ih) = (self.doc.width(), self.doc.height());
                    if self
                        .doc
                        .viewport
                        .zoom_around_point(1.0 / 1.2, c, rc, iw, ih)
                    {
                        self.relayout();
                        dirty = true;
                    }
                }
            }
        } else {
            for ch in text.chars() {
                if self.doc.canvas.push_text_char(ch) {
                    dirty = true;
                }
            }
        }

        if dirty {
            self.mark_full_dirty();
        }
        action
    }

    fn relayout(&mut self) {
        self.layout = if self.empty_mode {
            compute_empty_layout(self.width, self.height, self.scale)
        } else {
            EditorLayout::compute(self.width, self.height, self.scale, &self.doc)
        };
    }

    fn sync_cut_confirm_button(&mut self) {
        self.layout.sync_cut_confirm_button(&self.doc);
    }

    fn mark_full_dirty(&mut self) {
        self.chrome_dirty = true;
        self.canvas_dirty = true;
    }

    fn mark_canvas_dirty(&mut self) {
        self.canvas_dirty = true;
    }

    fn fit_to_canvas(&mut self) {
        let w = self.doc.width();
        let h = self.doc.height();
        let canvas_rc = self.layout.canvas_rect;
        let scale = self.scale;
        self.doc.viewport.fit_to_canvas(w, h, canvas_rc, scale);
    }

    fn handle_control_click(&mut self, ctrl: EditorControl) -> EditorAction {
        match ctrl {
            EditorControl::ToggleTopmost => {
                self.topmost = !self.topmost;
                EditorAction::SetTopmost(self.topmost)
            }
            EditorControl::Minimize => EditorAction::Minimize,
            EditorControl::Close => EditorAction::Close,
            EditorControl::ImportImage => EditorAction::ImportImage,
            EditorControl::ZoomReset => {
                if (self.doc.viewport.zoom - 1.0).abs() < 0.02 {
                    self.fit_to_canvas();
                } else {
                    self.doc.viewport.reset_actual_size();
                }
                self.relayout();
                EditorAction::None
            }
            EditorControl::Tool(tool) => {
                self.doc.toggle_tool(tool);
                self.relayout();
                EditorAction::None
            }
            EditorControl::Undo => {
                if self.doc.undo() {
                    self.relayout();
                }
                EditorAction::None
            }
            EditorControl::Redo => {
                if self.doc.redo() {
                    self.relayout();
                }
                EditorAction::None
            }
            EditorControl::ConfirmCut => {
                if self.doc.apply_pending_cut() {
                    self.relayout();
                }
                EditorAction::None
            }
            EditorControl::Pin => EditorAction::Pin(self.doc.export_frame()),
            EditorControl::Save => EditorAction::Save(self.doc.export_frame()),
            EditorControl::Copy => EditorAction::Copy(self.doc.export_frame()),
            EditorControl::StyleColor(idx) => {
                if let Some(&c) = self.doc.canvas.palette.get(idx) {
                    self.doc.canvas.set_color(c);
                }
                EditorAction::None
            }
            EditorControl::StyleShapeRect => {
                self.doc.canvas.set_shape_kind(ShapeKind::Rect);
                EditorAction::None
            }
            EditorControl::StyleShapeEllipse => {
                self.doc.canvas.set_shape_kind(ShapeKind::Ellipse);
                EditorAction::None
            }
            EditorControl::StyleShapeFilled => {
                self.doc.canvas.toggle_shape_filled();
                EditorAction::None
            }
            EditorControl::StyleMosaicRect => {
                self.doc.canvas.mosaic_mode = StrokeMode::Rect;
                EditorAction::None
            }
            EditorControl::StyleMosaicBrush => {
                self.doc.canvas.mosaic_mode = StrokeMode::Brush;
                EditorAction::None
            }
            EditorControl::StyleMosaicPixelate => {
                self.doc.canvas.set_mosaic_effect(MosaicEffect::Pixelate);
                EditorAction::None
            }
            EditorControl::StyleMosaicBlur => {
                self.doc.canvas.set_mosaic_effect(MosaicEffect::Blur);
                EditorAction::None
            }
            EditorControl::StyleTextBold => {
                self.doc.canvas.toggle_text_bold();
                EditorAction::None
            }
            EditorControl::StyleTextItalic => {
                self.doc.canvas.toggle_text_italic();
                EditorAction::None
            }
            EditorControl::StyleTextOutline => {
                self.doc.canvas.toggle_text_outline();
                EditorAction::None
            }
            EditorControl::StyleSizeMinus => {
                self.doc.canvas.adjust_thickness(-1);
                EditorAction::None
            }
            EditorControl::StyleSizePlus => {
                self.doc.canvas.adjust_thickness(1);
                EditorAction::None
            }
            EditorControl::StyleStripAuto => {
                self.doc.set_strip_axis(StripAxisMode::Auto);
                self.relayout();
                EditorAction::None
            }
            EditorControl::StyleStripRow => {
                self.doc.set_strip_axis(StripAxisMode::Row);
                self.relayout();
                EditorAction::None
            }
            EditorControl::StyleStripColumn => {
                self.doc.set_strip_axis(StripAxisMode::Column);
                self.relayout();
                EditorAction::None
            }
        }
    }

    fn update_drag(&mut self, pt: PhysicalPoint, shift: bool) -> bool {
        let canvas_rc = self.layout.canvas_rect;
        let img_w = self.doc.width() as i32;
        let img_h = self.doc.height() as i32;

        match self.drag {
            DragAction::Idle | DragAction::TitleDrag => false,
            DragAction::Panning {
                start_client,
                orig_pan_x,
                orig_pan_y,
            } => {
                let prev_x = self.doc.viewport.pan_x;
                let prev_y = self.doc.viewport.pan_y;
                self.doc.viewport.pan_x = orig_pan_x + (pt.x - start_client.x) as f32;
                self.doc.viewport.pan_y = orig_pan_y + (pt.y - start_client.y) as f32;
                let (iw, ih) = (self.doc.width(), self.doc.height());
                self.doc.viewport.clamp_pan(canvas_rc, iw, ih);
                if (self.doc.viewport.pan_x - prev_x).abs() < 1e-4
                    && (self.doc.viewport.pan_y - prev_y).abs() < 1e-4
                {
                    return false;
                }
                if self.doc.strip.is_some() || self.doc.crop_rect.is_some() {
                    self.layout.sync_cut_confirm_button(&self.doc);
                }
                true
            }
            DragAction::NewStrip {
                anchor_img,
                anchor_client,
                mut locked,
                had_existing,
            } => {
                let dx = (pt.x - anchor_client.x).abs();
                let dy = (pt.y - anchor_client.y).abs();
                if locked.is_none() && (dx >= 6 || dy >= 6) {
                    locked = Some(match self.doc.strip_axis {
                        StripAxisMode::Row => StripOrientation::Horizontal,
                        StripAxisMode::Column => StripOrientation::Vertical,
                        StripAxisMode::Auto => {
                            if dx >= dy {
                                StripOrientation::Vertical
                            } else {
                                StripOrientation::Horizontal
                            }
                        }
                    });
                    self.drag = DragAction::NewStrip {
                        anchor_img,
                        anchor_client,
                        locked,
                        had_existing,
                    };
                }
                if let Some(orientation) = locked {
                    let cur = self.doc.viewport.client_to_image_clamped(
                        pt,
                        canvas_rc,
                        self.doc.width(),
                        self.doc.height(),
                    );
                    let (start, end) = match orientation {
                        StripOrientation::Vertical => (anchor_img.x, cur.x),
                        StripOrientation::Horizontal => (anchor_img.y, cur.y),
                    };
                    let next = Some(StripSelection {
                        orientation,
                        start,
                        end,
                    });
                    if self.doc.strip == next {
                        return false;
                    }
                    self.doc.strip = next;
                    self.layout.sync_cut_confirm_button(&self.doc);
                    return true;
                }
                false
            }
            DragAction::AdjustStrip {
                handle,
                orig,
                anchor_img,
            } => {
                let cur = self.doc.viewport.client_to_image_clamped(
                    pt,
                    canvas_rc,
                    self.doc.width(),
                    self.doc.height(),
                );
                let (orig_a, orig_b) = orig.normalized();
                let limit = match orig.orientation {
                    StripOrientation::Vertical => img_w,
                    StripOrientation::Horizontal => img_h,
                };
                let delta = match orig.orientation {
                    StripOrientation::Vertical => cur.x - anchor_img.x,
                    StripOrientation::Horizontal => cur.y - anchor_img.y,
                };
                let (next_a, next_b) = match handle {
                    CropHandle::StripStart => ((orig_a + delta).clamp(0, orig_b - 4), orig_b),
                    CropHandle::StripEnd => (orig_a, (orig_b + delta).clamp(orig_a + 4, limit)),
                    CropHandle::StripMove => {
                        let span = orig_b - orig_a;
                        let a = (orig_a + delta).clamp(0, (limit - span).max(0));
                        (a, a + span)
                    }
                    _ => (orig_a, orig_b),
                };
                let next = Some(StripSelection {
                    orientation: orig.orientation,
                    start: next_a,
                    end: next_b,
                });
                if self.doc.strip == next {
                    return false;
                }
                self.doc.strip = next;
                self.layout.sync_cut_confirm_button(&self.doc);
                true
            }
            DragAction::NewCrop { anchor_img } => {
                let cur = self.doc.viewport.client_to_image_clamped(
                    pt,
                    canvas_rc,
                    self.doc.width(),
                    self.doc.height(),
                );
                let next = Some(PhysicalRect::from_points(anchor_img, cur));
                if self.doc.crop_rect == next {
                    return false;
                }
                self.doc.crop_rect = next;
                self.layout.sync_cut_confirm_button(&self.doc);
                true
            }
            DragAction::AdjustCrop {
                handle,
                orig,
                anchor_img,
            } => {
                let cur = self.doc.viewport.client_to_image_clamped(
                    pt,
                    canvas_rc,
                    self.doc.width(),
                    self.doc.height(),
                );
                let dx = cur.x - anchor_img.x;
                let dy = cur.y - anchor_img.y;
                let min_sz = 12;
                let mut l = orig.x;
                let mut t = orig.y;
                let mut r = orig.right();
                let mut b = orig.bottom();
                match handle {
                    CropHandle::Move => {
                        let w = orig.width as i32;
                        let h = orig.height as i32;
                        l = (orig.x + dx).clamp(0, (img_w - w).max(0));
                        t = (orig.y + dy).clamp(0, (img_h - h).max(0));
                        r = l + w;
                        b = t + h;
                    }
                    CropHandle::Left => l = (orig.x + dx).clamp(0, r - min_sz),
                    CropHandle::Right => r = (orig.right() + dx).clamp(l + min_sz, img_w),
                    CropHandle::Top => t = (orig.y + dy).clamp(0, b - min_sz),
                    CropHandle::Bottom => b = (orig.bottom() + dy).clamp(t + min_sz, img_h),
                    CropHandle::TopLeft => {
                        l = (orig.x + dx).clamp(0, r - min_sz);
                        t = (orig.y + dy).clamp(0, b - min_sz);
                    }
                    CropHandle::TopRight => {
                        r = (orig.right() + dx).clamp(l + min_sz, img_w);
                        t = (orig.y + dy).clamp(0, b - min_sz);
                    }
                    CropHandle::BottomRight => {
                        r = (orig.right() + dx).clamp(l + min_sz, img_w);
                        b = (orig.bottom() + dy).clamp(t + min_sz, img_h);
                    }
                    CropHandle::BottomLeft => {
                        l = (orig.x + dx).clamp(0, r - min_sz);
                        b = (orig.bottom() + dy).clamp(t + min_sz, img_h);
                    }
                    _ => {}
                }
                let next = Some(PhysicalRect::new(
                    l,
                    t,
                    (r - l).max(min_sz) as u32,
                    (b - t).max(min_sz) as u32,
                ));
                if self.doc.crop_rect == next {
                    return false;
                }
                self.doc.crop_rect = next;
                self.layout.sync_cut_confirm_button(&self.doc);
                true
            }
            DragAction::Annotating { anchor_img } => {
                let mut cur = self.doc.viewport.client_to_image_clamped(
                    pt,
                    canvas_rc,
                    self.doc.width(),
                    self.doc.height(),
                );
                if shift && self.doc.canvas.active_tool == Some(ToolKind::Arrow) {
                    cur = crate::canvas::snap_45_degrees(anchor_img, cur);
                }
                self.doc.canvas.update_draw(anchor_img, cur);
                true
            }
        }
    }

    fn finish_drag(&mut self) -> Option<RenderScope> {
        let scope = match self.drag {
            DragAction::Idle | DragAction::TitleDrag | DragAction::Panning { .. } => None,
            DragAction::Annotating { .. } => {
                self.doc.canvas.finish_draw();
                Some(RenderScope::Full)
            }
            DragAction::NewStrip {
                anchor_img,
                had_existing,
                ..
            } => {
                if !self
                    .doc
                    .strip
                    .is_some_and(|s| s.is_valid(self.doc.width(), self.doc.height()))
                {
                    self.doc.strip = None;
                    if !had_existing {
                        self.doc.select_default_strip_at(anchor_img);
                    }
                }
                self.layout.sync_cut_confirm_button(&self.doc);
                Some(RenderScope::CanvasOnly)
            }
            DragAction::NewCrop { .. } => {
                if !self
                    .doc
                    .crop_rect
                    .is_some_and(|r| r.width >= 8 && r.height >= 8)
                {
                    self.doc.crop_rect = None;
                }
                self.layout.sync_cut_confirm_button(&self.doc);
                Some(RenderScope::CanvasOnly)
            }
            DragAction::AdjustStrip { .. } | DragAction::AdjustCrop { .. } => None,
        };
        self.drag = DragAction::Idle;
        scope
    }
}

fn editor_slint_key_to_vk(key_text: &str) -> Option<u32> {
    let mut chars = key_text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    match ch {
        '\u{F704}'..='\u{F71B}' => Some(0x70 + (ch as u32) - 0xF704),
        '\u{F700}' => Some(0x26),
        '\u{F701}' => Some(0x28),
        '\u{F702}' => Some(0x25),
        '\u{F703}' => Some(0x27),
        '\u{F727}' => Some(0x2D),
        '\u{007F}' | '\u{F728}' => Some(0x2E),
        '\u{F729}' => Some(0x24),
        '\u{F72B}' => Some(0x23),
        '\u{F72C}' => Some(0x21),
        '\u{F72D}' => Some(0x22),
        '\t' => Some(0x09),
        ' ' => Some(0x20),
        c if c.is_ascii_alphanumeric() => Some(c.to_ascii_uppercase() as u32),
        '`' | '~' => Some(0xC0),
        ',' => Some(0xBC),
        '.' => Some(0xBE),
        '-' => Some(0xBD),
        '=' => Some(0xBB),
        '[' => Some(0xDB),
        ']' => Some(0xDD),
        ';' => Some(0xBA),
        '\'' => Some(0xDE),
        '/' => Some(0xBF),
        '\\' => Some(0xDC),
        _ => None,
    }
}

fn cursor_for_handle(handle: CropHandle, strip_orient: Option<StripOrientation>) -> EditorCursor {
    match handle {
        CropHandle::StripStart | CropHandle::StripEnd => match strip_orient {
            Some(StripOrientation::Horizontal) => EditorCursor::SizeNS,
            _ => EditorCursor::SizeWE,
        },
        CropHandle::StripMove | CropHandle::Move => EditorCursor::SizeAll,
        CropHandle::Top | CropHandle::Bottom => EditorCursor::SizeNS,
        CropHandle::Left | CropHandle::Right => EditorCursor::SizeWE,
        CropHandle::TopLeft | CropHandle::BottomRight => EditorCursor::SizeNWSE,
        CropHandle::TopRight | CropHandle::BottomLeft => EditorCursor::SizeNESW,
    }
}

/// 执行编辑器导出的贴图/保存/复制副作用（跨平台）。
pub(crate) fn execute_export_action(action: EditorAction) {
    match action {
        EditorAction::Pin(frame) => {
            if let Err(err) = pin::spawn_pin_window(frame) {
                error!("failed to pin edited image: {err}");
            } else {
                toast::show_toast(
                    "已贴图到桌面".into(),
                    "可拖动、缩放或右键管理贴图".into(),
                    None,
                );
            }
        }
        EditorAction::Save(frame) => match save_png_with_dialog(WindowHandle::NONE, &frame) {
            Ok(Some(path)) => {
                info!(?path, "saved edited image PNG");
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("已保存图片")
                    .to_string();
                toast::show_toast(
                    "图片已保存".into(),
                    format!("{name} · 点击打开位置"),
                    Some(path),
                );
            }
            Ok(None) => {}
            Err(err) => error!("failed to save edited image PNG: {err}"),
        },
        EditorAction::Copy(frame) => match write_image_to_clipboard(&frame) {
            Ok(()) => {
                info!(
                    width = frame.width(),
                    height = frame.height(),
                    "copied edited image to clipboard"
                );
                toast::show_toast(
                    "已复制到剪贴板".into(),
                    format!("{} × {} 像素", frame.width(), frame.height()),
                    None,
                );
            }
            Err(err) => error!("failed to copy edited image: {err}"),
        },
        _ => {}
    }
}
