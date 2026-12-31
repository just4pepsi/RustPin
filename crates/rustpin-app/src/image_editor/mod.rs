//! 独立「图像编辑」窗口模块（条带裁切、框选裁剪、平滑缩放平移与全套矢量标注）。

mod actions;
mod input;
mod render;
mod state;

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect};
use rustpin_platform::{
    save_png_with_dialog, write_image_to_clipboard, PlatformError, WindowHandle,
};
use tracing::{error, info};

use crate::canvas::ToolKind;
use crate::pin;
use crate::session::FontPickerState;
use crate::toast;

use self::render::{
    compute_empty_layout, render_editor_to_backbuffer, render_empty_editor_to_backbuffer,
    CompositeCache, EditorBackBuffer, EditorControl, EditorLayout, RenderScope,
};
use self::state::{CropHandle, EditorTool, ImageEditorDoc, StripOrientation, StripSelection};
use input::cursor_for_handle;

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
    ScrollingFontList {
        grab_offset_y: i32,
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
    font_picker: Option<FontPickerState>,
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
            font_picker: None,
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
            font_picker: None,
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
        self.font_picker = None;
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
        if self.font_picker.is_some() && self.hovered == Some(EditorControl::StyleTextFont) {
            return EditorCursor::IBeam;
        }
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
            self.font_picker.as_ref(),
            self.last_pointer,
            matches!(self.drag, DragAction::ScrollingFontList { .. }),
            scope,
        );
        self.chrome_dirty = false;
        self.canvas_dirty = false;
        self.backbuffer_ready = true;
        let (w, h) = self.backbuffer.size();
        Some((w as u32, h as u32, self.backbuffer.pixels()))
    }
    fn relayout(&mut self) {
        self.layout = if self.empty_mode {
            compute_empty_layout(self.width, self.height, self.scale)
        } else {
            EditorLayout::compute_with_font_picker(
                self.width,
                self.height,
                self.scale,
                &self.doc,
                self.font_picker.as_ref(),
            )
        };
    }

    fn close_font_picker(&mut self) {
        if self.font_picker.take().is_some() {
            self.relayout();
        }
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
}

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
