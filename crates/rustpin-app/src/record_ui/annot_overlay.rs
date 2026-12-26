//! 录屏实时全功能标注透明分层浮窗（Windows 原生 `WS_EX_LAYERED` + `UpdateLayeredWindow`）。
//!
//! 设计要点：
//! - 复用项目完整的 [`CaptureSession`] + [`AnnotationCanvas`] + [`crate::render::render_record_annot_transparent`]，
//!   在录屏准备、录制与暂停期间提供 100% 完整的标注能力：形状（矩形/椭圆/填充/圆角/5 种线型/拖拽缩放）、
//!   平滑画笔、7 种样式可弯曲箭头、可弯曲折线、内联中英文/IME 文本、自动递增序列号、
//!   实时视频马赛克/高斯模糊、框选/画笔橡皮擦、完整 HSVA 调色板、撤销/重做与一键清空；
//! - **一体双排融合控制**：主标注按钮（指针穿透、工具切换、样式开关、撤销、清空）全部融合进
//!   `RecordBarWindow` 第二排，不再在选区上方额外悬浮独立主工具栏；二级样式条紧贴 `RecordBarWindow` 按需展开；
//! - **持续绘画 + 随时操控工具栏**：
//!   - 绘画态去掉 `WS_EX_TRANSPARENT`，在录制选区内铺设肉眼不可见的 `alpha=1` 承接层，支持进入录屏即直接持续绘制；
//!   - 选区外保持 `alpha=0` 且 `RecordBarWindow` 始终维持在更高 `HWND_TOPMOST` 层级，录制中可随时暂停/停止/切工具/开关音频而不打断绘画；
//!   - 切换指针穿透态后恢复 `WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`，已绘制标注继续悬浮保留并烧录进视频，
//!     鼠标与键盘 100% 穿透直达底层应用；
//! - Windows 10 2004+ 启用 `WDA_EXCLUDEFROMCAPTURE`，使样式条、控点与文本光标绝不入镜，
//!   成片由后台编码线程通过 [`AnnotationBurnBus`] 将矢量标注与实时画面马赛克/模糊烧录进视频帧。

use std::sync::Arc;

use rustpin_core::PhysicalRect;

use crate::canvas::ToolKind;
use crate::config::AnnotationPrefs;
use crate::floating_ui::supports_exclude_from_capture;

use super::worker::AnnotationBurnBus;

pub(super) fn tool_kind_key(tool: Option<ToolKind>) -> &'static str {
    match tool {
        Some(ToolKind::Pen) => "pen",
        Some(ToolKind::Shape) => "shape",
        Some(ToolKind::Arrow) => "arrow",
        Some(ToolKind::Polyline) => "polyline",
        Some(ToolKind::Text | ToolKind::Watermark) => "text",
        Some(ToolKind::Step) => "step",
        Some(ToolKind::Mosaic) => "mosaic",
        Some(ToolKind::Eraser) => "eraser",
        None => "",
    }
}

/// 跨平台录屏实时标注浮窗控制器。
pub(super) struct RecordAnnotOverlay {
    #[cfg(target_os = "windows")]
    inner: win_impl::WinAnnotController,
    #[cfg(not(target_os = "windows"))]
    _phantom: (),
    interactive: bool,
    active_tool: ToolKind,
    style_bar_open: bool,
    burn_into_frames: bool,
}

impl RecordAnnotOverlay {
    pub(super) fn new(
        rect: PhysicalRect,
        burn_bus: Arc<AnnotationBurnBus>,
        prefs: AnnotationPrefs,
    ) -> Self {
        #[cfg(target_os = "windows")]
        {
            Self {
                inner: win_impl::WinAnnotController::new(rect, burn_bus, prefs),
                interactive: false,
                active_tool: ToolKind::Pen,
                style_bar_open: false,
                burn_into_frames: supports_exclude_from_capture(),
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (rect, burn_bus, prefs);
            Self {
                _phantom: (),
                interactive: false,
                active_tool: ToolKind::Pen,
                style_bar_open: false,
                burn_into_frames: supports_exclude_from_capture(),
            }
        }
    }

    pub(super) const fn should_burn_into_frames(&self) -> bool {
        self.burn_into_frames
    }

    pub(super) const fn is_interactive(&self) -> bool {
        self.interactive
    }

    pub(super) fn active_tool(&self) -> ToolKind {
        #[cfg(target_os = "windows")]
        if let Some(t) = self.inner.active_tool() {
            return t;
        }
        self.active_tool
    }

    pub(super) fn active_tool_key(&self) -> &'static str {
        tool_kind_key(Some(self.active_tool()))
    }

    pub(super) fn is_style_bar_open(&self) -> bool {
        #[cfg(target_os = "windows")]
        if let Some(open) = self.inner.is_style_bar_open() {
            return open;
        }
        self.style_bar_open
    }

    pub(super) fn can_undo(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            self.inner.can_undo()
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    pub(super) fn has_renderables(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            self.inner.has_renderables()
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    pub(super) fn set_interactive(&mut self, interactive: bool) {
        self.interactive = interactive;
        #[cfg(target_os = "windows")]
        self.inner.set_interactive(interactive);
    }

    pub(super) fn select_tool(&mut self, tool: ToolKind) {
        self.active_tool = tool;
        self.interactive = true;
        #[cfg(target_os = "windows")]
        self.inner.select_tool(tool);
    }

    pub(super) fn set_style_bar_open(&mut self, open: bool) {
        self.style_bar_open = open;
        if open {
            self.interactive = true;
        }
        #[cfg(target_os = "windows")]
        self.inner.set_style_bar_open(open);
    }

    pub(super) fn set_bar_rect(&mut self, bar: PhysicalRect) {
        #[cfg(target_os = "windows")]
        self.inner.set_bar_rect(bar);
        #[cfg(not(target_os = "windows"))]
        let _ = bar;
    }

    pub(super) fn undo(&mut self) {
        #[cfg(target_os = "windows")]
        self.inner.undo();
    }

    pub(super) fn clear(&mut self) {
        #[cfg(target_os = "windows")]
        self.inner.clear();
    }

    /// 导出最新标注样式偏好以便持久化至配置。
    pub(super) fn export_prefs(&self) -> Option<AnnotationPrefs> {
        #[cfg(target_os = "windows")]
        {
            self.inner.export_prefs()
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }
}

#[cfg(target_os = "windows")]
mod win_impl {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::null_mut;
    use std::sync::{Arc, OnceLock};

    use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalPoint, PhysicalRect};
    use rustpin_platform::enumerate_monitors;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
        AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP,
        HDC, HGDIOBJ,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::Ime::{
        ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow, CFS_POINT, COMPOSITIONFORM,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetCapture, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_BACK, VK_CONTROL,
        VK_DOWN, VK_ESCAPE, VK_MENU, VK_OEM_MINUS, VK_RETURN, VK_SHIFT, VK_UP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongW, LoadCursorW,
        RegisterClassW, SetCursor, SetWindowLongW, SetWindowPos, ShowWindow, UpdateLayeredWindow,
        CS_DBLCLKS, GWL_EXSTYLE, HTCLIENT, HWND_TOPMOST, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM,
        IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_ACTIVATE, WM_CHAR,
        WM_ERASEBKGND, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
        WM_SETCURSOR, WM_SYSKEYDOWN, WM_XBUTTONDOWN, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    use crate::canvas::ToolKind;
    use crate::config::AnnotationPrefs;
    use crate::record_ui::worker::AnnotationBurnBus;
    use crate::record_ui::{post_bar_event, RecordBarEvent};
    use crate::session::{
        ArrowHit, CaptureSession, DragMode, PolylineHit, ResizeHandle, ShapeHit, StylePopover,
        TextHit, ToolbarMenu,
    };

    const CLASS_NAME: PCWSTR = w!("RustPin.RecordAnnotLayered");

    fn ensure_class_registered() -> bool {
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        *REGISTERED.get_or_init(|| unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: Some(annot_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: CLASS_NAME,
                ..Default::default()
            };
            RegisterClassW(&wc) != 0
        })
    }

    struct LayeredDib {
        mem_dc: HDC,
        bitmap: HBITMAP,
        prev: HGDIOBJ,
        bits: *mut u8,
        byte_len: usize,
    }

    impl LayeredDib {
        fn new(w: u32, h: u32) -> Option<Self> {
            let byte_len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            unsafe {
                let mem_dc = CreateCompatibleDC(None);
                if mem_dc.is_invalid() {
                    return None;
                }
                let mut bits = null_mut();
                let Ok(bitmap) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
                else {
                    let _ = DeleteDC(mem_dc);
                    return None;
                };
                if bitmap.is_invalid() || bits.is_null() {
                    if !bitmap.is_invalid() {
                        let _ = DeleteObject(bitmap);
                    }
                    let _ = DeleteDC(mem_dc);
                    return None;
                }
                let prev = SelectObject(mem_dc, bitmap);
                std::ptr::write_bytes(bits.cast::<u8>(), 0, byte_len);
                Some(Self {
                    mem_dc,
                    bitmap,
                    prev,
                    bits: bits.cast::<u8>(),
                    byte_len,
                })
            }
        }

        fn pixels_mut(&mut self) -> &mut [u8] {
            unsafe { std::slice::from_raw_parts_mut(self.bits, self.byte_len) }
        }
    }

    impl Drop for LayeredDib {
        fn drop(&mut self) {
            unsafe {
                if !self.mem_dc.is_invalid() {
                    let _ = SelectObject(self.mem_dc, self.prev);
                    if !self.bitmap.is_invalid() {
                        let _ = DeleteObject(self.bitmap);
                    }
                    let _ = DeleteDC(self.mem_dc);
                }
            }
        }
    }

    struct ActiveAnnotState {
        hwnd: HWND,
        bounds: PhysicalRect,
        scale: f32,
        dib: LayeredDib,
        session: CaptureSession,
        burn_bus: Arc<AnnotationBurnBus>,
        last_fingerprint: u64,
        last_can_undo: bool,
        last_has_renderables: bool,
        last_tool_key: &'static str,
        interactive: bool,
        visible: bool,
        pending_high_surrogate: Option<u16>,
    }

    impl ActiveAnnotState {
        fn sync_burn_bus(&mut self) {
            let fp = self.session.canvas.render_fingerprint();
            if fp != self.last_fingerprint {
                self.last_fingerprint = fp;
                self.burn_bus.update(&self.session.canvas);
            }
            let can_undo = self.session.canvas.can_undo();
            let has_renderables = self.session.canvas.has_renderables();
            let tool_key = super::tool_kind_key(self.session.canvas.active_tool);
            if can_undo != self.last_can_undo
                || has_renderables != self.last_has_renderables
                || tool_key != self.last_tool_key
            {
                self.last_can_undo = can_undo;
                self.last_has_renderables = has_renderables;
                self.last_tool_key = tool_key;
                post_bar_event(RecordBarEvent::AnnotationStateChanged);
            }
        }

        fn present(&mut self) {
            self.sync_burn_bus();

            if !self.interactive && !self.session.canvas.has_renderables() {
                if self.visible {
                    unsafe {
                        let _ = ShowWindow(self.hwnd, SW_HIDE);
                    }
                    self.visible = false;
                }
                return;
            }

            crate::render::render_record_annot_transparent(
                self.dib.pixels_mut(),
                self.bounds,
                self.scale,
                &self.session,
                self.interactive,
            );

            let dst_pt = POINT {
                x: self.bounds.x,
                y: self.bounds.y,
            };
            let src_pt = POINT { x: 0, y: 0 };
            let size = SIZE {
                cx: self.bounds.width as i32,
                cy: self.bounds.height as i32,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            unsafe {
                if !self.visible {
                    let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    let _ = SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                    );
                    self.visible = true;
                    // 每次显示标注浮层后立即将一体录屏控制条重新置于更顶层，确保随时可点击操作。
                    crate::settings_ui::raise_record_bar_topmost();
                }
                let _ = UpdateLayeredWindow(
                    self.hwnd,
                    None,
                    Some(&dst_pt),
                    Some(&size),
                    self.dib.mem_dc,
                    Some(&src_pt),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
            }
        }

        fn set_interactive(&mut self, interactive: bool) {
            if self.interactive == interactive && self.visible == interactive {
                if interactive {
                    crate::settings_ui::raise_record_bar_topmost();
                }
                return;
            }
            self.interactive = interactive;
            if interactive {
                if self.session.canvas.active_tool.is_none() {
                    self.session.canvas.select_tool(ToolKind::Pen);
                }
            } else {
                self.session.canvas.commit_text();
                self.session.canvas.commit_polyline();
                self.session.canvas.finish_draw();
                self.session.toolbar_menu = ToolbarMenu::None;
                self.session.style_popover = StylePopover::None;
                self.session.color_picker = None;
                self.session.drag = DragMode::Idle;
                self.session.hovered_action = None;
                self.session.hovered_style = None;
            }

            unsafe {
                let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
                let passthrough = WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0;
                let next = if interactive {
                    ex & !passthrough
                } else {
                    ex | passthrough
                };
                if next != ex {
                    SetWindowLongW(self.hwnd, GWL_EXSTYLE, next as i32);
                }
            }

            self.present();
            if interactive {
                crate::settings_ui::raise_record_bar_topmost();
            } else if unsafe { GetCapture() } == self.hwnd {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
        }

        fn cursor_resource(&self) -> PCWSTR {
            let pt = self.session.cursor;
            if self.session.color_picker.is_some() || self.session.hit_style_bar(pt).is_some() {
                return IDC_HAND;
            }
            if let Some(hit) = self.session.hit_active_text(pt) {
                return match hit {
                    TextHit::LeftHandle | TextHit::RightHandle => IDC_SIZEWE,
                    TextHit::Border => IDC_SIZEALL,
                    TextHit::Inside => IDC_IBEAM,
                };
            }
            if let Some(hit) = self.session.hit_active_shape(pt) {
                return match hit {
                    ShapeHit::Inside => IDC_SIZEALL,
                    ShapeHit::CornerRadius => IDC_HAND,
                    ShapeHit::Handle(h) => resize_cursor(h),
                };
            }
            if let Some(hit) = self.session.hit_active_mosaic_rect(pt) {
                return match hit {
                    ShapeHit::Inside | ShapeHit::CornerRadius => IDC_SIZEALL,
                    ShapeHit::Handle(h) => resize_cursor(h),
                };
            }
            if let Some(hit) = self.session.hit_active_arrow(pt) {
                return match hit {
                    ArrowHit::Shaft => IDC_SIZEALL,
                    ArrowHit::Start | ArrowHit::End | ArrowHit::CurveControl => IDC_HAND,
                };
            }
            if let Some(hit) = self.session.hit_active_polyline(pt) {
                return match hit {
                    PolylineHit::Segment => IDC_SIZEALL,
                    PolylineHit::Vertex(_) | PolylineHit::CurveControl(_) => IDC_HAND,
                };
            }
            let hover_same_tool = match self.session.canvas.active_tool {
                Some(ToolKind::Text) => self.session.canvas.has_text_at(pt),
                Some(ToolKind::Arrow) => self.session.canvas.has_arrow_at(pt),
                Some(ToolKind::Shape) => self.session.canvas.has_shape_at(pt),
                Some(ToolKind::Polyline) => {
                    !self.session.canvas.is_drawing_polyline()
                        && self.session.canvas.has_polyline_at(pt)
                }
                Some(ToolKind::Mosaic) => {
                    self.session.canvas.mosaic_mode == crate::canvas::StrokeMode::Rect
                        && self.session.canvas.has_mosaic_rect_at(pt)
                }
                Some(ToolKind::Step) => self.session.canvas.has_step_at(pt),
                _ => false,
            };
            if hover_same_tool {
                return IDC_SIZEALL;
            }
            match self.session.canvas.active_tool {
                Some(ToolKind::Text) => IDC_IBEAM,
                Some(ToolKind::Watermark) => IDC_SIZEALL,
                Some(_) => IDC_CROSS,
                None => IDC_ARROW,
            }
        }

        fn ime_target(&self) -> Option<(i32, i32, u32)> {
            if self.session.canvas.editing_watermark {
                let sb = self.session.style_bar_layout()?;
                let pill = sb
                    .items
                    .iter()
                    .find(|it| it.widget == crate::session::StyleWidget::WatermarkTextPill)?;
                return Some((
                    pill.rect.x - self.bounds.x,
                    pill.rect.y - self.bounds.y,
                    pill.rect.height,
                ));
            }
            let edit = self.session.canvas.editing_text.as_ref()?;
            let rect = edit.box_rect();
            Some((
                rect.x - self.bounds.x,
                rect.bottom() - self.bounds.y,
                edit.font_size.max(16),
            ))
        }
    }

    impl Drop for ActiveAnnotState {
        fn drop(&mut self) {
            if !self.hwnd.0.is_null() {
                unsafe {
                    if GetCapture() == self.hwnd {
                        let _ = ReleaseCapture();
                    }
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }

    thread_local! {
        static ACTIVE_ANNOT: RefCell<Option<ActiveAnnotState>> = const { RefCell::new(None) };
    }

    pub(super) struct WinAnnotController {
        rect: PhysicalRect,
        burn_bus: Arc<AnnotationBurnBus>,
        initial_prefs: AnnotationPrefs,
        bar_rect: Option<PhysicalRect>,
        style_bar_open: bool,
        initialized: bool,
    }

    impl WinAnnotController {
        pub(super) fn new(
            rect: PhysicalRect,
            burn_bus: Arc<AnnotationBurnBus>,
            initial_prefs: AnnotationPrefs,
        ) -> Self {
            Self {
                rect,
                burn_bus,
                initial_prefs,
                bar_rect: None,
                style_bar_open: false,
                initialized: false,
            }
        }

        fn ensure_created(&mut self) -> bool {
            if self.initialized {
                return true;
            }
            let monitor = find_monitor_for_rect(self.rect);
            let bounds = monitor.bounds;
            let scale = monitor.scale_factor().clamp(1.0, 3.0);
            if bounds.is_empty() || !ensure_class_registered() {
                return false;
            }
            let Some(dib) = LayeredDib::new(bounds.width, bounds.height) else {
                return false;
            };
            let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
            let ex_style = WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE;
            let Ok(hwnd) = (unsafe {
                CreateWindowExW(
                    ex_style,
                    CLASS_NAME,
                    PCWSTR::null(),
                    WS_POPUP,
                    bounds.x,
                    bounds.y,
                    bounds.width as i32,
                    bounds.height as i32,
                    None,
                    None,
                    hinst,
                    None,
                )
            }) else {
                return false;
            };

            let disable_anim = BOOL::from(true);
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_TRANSITIONS_FORCEDISABLED,
                    (&disable_anim as *const BOOL).cast::<c_void>(),
                    size_of::<BOOL>() as u32,
                );
            }
            let _ = crate::floating_ui::exclude_window_from_capture(hwnd);

            let snapshot = CapturedFrame {
                bounds,
                bgra: Vec::new(),
            };
            let center = PhysicalPoint::new(
                self.rect.x + self.rect.width as i32 / 2,
                self.rect.y + self.rect.height as i32 / 2,
            );
            let mut session = CaptureSession::new(snapshot, vec![monitor], Vec::new(), center);
            session.record_annot_mode = true;
            session.external_bar_rect = self.bar_rect;
            session.record_show_style_bar = self.style_bar_open;
            session.selection = Some(self.rect);
            session.apply_annotation_prefs(&self.initial_prefs);
            session.canvas.select_tool(ToolKind::Pen);

            let fp = session.canvas.render_fingerprint();
            ACTIVE_ANNOT.with(|slot| {
                *slot.borrow_mut() = Some(ActiveAnnotState {
                    hwnd,
                    bounds,
                    scale,
                    dib,
                    session,
                    burn_bus: Arc::clone(&self.burn_bus),
                    last_fingerprint: fp,
                    last_can_undo: false,
                    last_has_renderables: false,
                    last_tool_key: super::tool_kind_key(Some(ToolKind::Pen)),
                    interactive: false,
                    visible: false,
                    pending_high_surrogate: None,
                });
            });
            self.initialized = true;
            true
        }

        pub(super) fn set_interactive(&mut self, interactive: bool) {
            if interactive && !self.ensure_created() {
                return;
            }
            if !self.initialized {
                return;
            }
            ACTIVE_ANNOT.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.set_interactive(interactive);
                }
            });
        }

        pub(super) fn select_tool(&mut self, tool: ToolKind) {
            if !self.ensure_created() {
                return;
            }
            ACTIVE_ANNOT.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.session.canvas.commit_text();
                    st.session.canvas.commit_polyline();
                    st.session.style_popover = StylePopover::None;
                    st.session.color_picker = None;
                    st.session.canvas.select_tool(tool);
                    if !st.interactive {
                        st.set_interactive(true);
                    } else {
                        st.present();
                        crate::settings_ui::raise_record_bar_topmost();
                    }
                }
            });
        }

        pub(super) fn set_style_bar_open(&mut self, open: bool) {
            self.style_bar_open = open;
            if open && !self.ensure_created() {
                return;
            }
            if !self.initialized {
                return;
            }
            ACTIVE_ANNOT.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.session.record_show_style_bar = open;
                    if !open {
                        st.session.style_popover = StylePopover::None;
                        st.session.color_picker = None;
                    }
                    if open && !st.interactive {
                        st.set_interactive(true);
                    } else {
                        st.present();
                        if st.interactive {
                            crate::settings_ui::raise_record_bar_topmost();
                        }
                    }
                }
            });
        }

        pub(super) fn set_bar_rect(&mut self, bar: PhysicalRect) {
            if bar.is_empty() {
                return;
            }
            let next = Some(bar);
            if self.bar_rect == next {
                return;
            }
            self.bar_rect = next;
            if !self.initialized {
                return;
            }
            ACTIVE_ANNOT.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.session.external_bar_rect = next;
                    if st.interactive && st.session.record_show_style_bar {
                        st.present();
                    }
                }
            });
        }

        pub(super) fn undo(&mut self) {
            if !self.initialized {
                return;
            }
            ACTIVE_ANNOT.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.session.canvas.commit_text();
                    st.session.canvas.commit_polyline();
                    if st.session.canvas.undo() {
                        st.present();
                    }
                }
            });
        }

        pub(super) fn clear(&mut self) {
            if !self.initialized {
                return;
            }
            ACTIVE_ANNOT.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.session.canvas.commit_text();
                    st.session.canvas.commit_polyline();
                    if st.session.canvas.has_renderables() {
                        st.session.canvas.clear();
                        st.present();
                    }
                }
            });
        }

        pub(super) fn active_tool(&self) -> Option<ToolKind> {
            if !self.initialized {
                return None;
            }
            ACTIVE_ANNOT.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .and_then(|st| st.session.canvas.active_tool)
            })
        }

        pub(super) fn is_style_bar_open(&self) -> Option<bool> {
            if !self.initialized {
                return None;
            }
            ACTIVE_ANNOT.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .map(|st| st.session.record_show_style_bar)
            })
        }

        pub(super) fn can_undo(&self) -> bool {
            if !self.initialized {
                return false;
            }
            ACTIVE_ANNOT.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .is_some_and(|st| st.session.canvas.can_undo())
            })
        }

        pub(super) fn has_renderables(&self) -> bool {
            if !self.initialized {
                return false;
            }
            ACTIVE_ANNOT.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .is_some_and(|st| st.session.canvas.has_renderables())
            })
        }

        pub(super) fn export_prefs(&self) -> Option<AnnotationPrefs> {
            if !self.initialized {
                return None;
            }
            ACTIVE_ANNOT.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .map(|st| st.session.export_annotation_prefs())
            })
        }
    }

    impl Drop for WinAnnotController {
        fn drop(&mut self) {
            self.burn_bus.clear();
            if self.initialized {
                ACTIVE_ANNOT.with(|slot| {
                    slot.borrow_mut().take();
                });
            }
        }
    }

    fn find_monitor_for_rect(rect: PhysicalRect) -> MonitorInfo {
        let center = PhysicalPoint::new(
            rect.x + rect.width as i32 / 2,
            rect.y + rect.height as i32 / 2,
        );
        if let Ok(monitors) = enumerate_monitors() {
            if let Some(m) = monitors
                .iter()
                .find(|m| m.bounds.contains(center))
                .or_else(|| {
                    monitors.iter().max_by_key(|m| {
                        m.bounds
                            .intersect(&rect)
                            .map_or(0u64, |i| u64::from(i.width) * u64::from(i.height))
                    })
                })
                .or_else(|| monitors.iter().find(|m| m.is_primary))
                .or_else(|| monitors.first())
            {
                return m.clone();
            }
        }
        MonitorInfo {
            id: 0,
            name: "RECORD".into(),
            bounds: rect,
            dpi: 96,
            is_primary: true,
        }
    }

    fn resize_cursor(handle: ResizeHandle) -> PCWSTR {
        match handle {
            ResizeHandle::TopLeft | ResizeHandle::BottomRight => IDC_SIZENWSE,
            ResizeHandle::TopRight | ResizeHandle::BottomLeft => IDC_SIZENESW,
            ResizeHandle::Top | ResizeHandle::Bottom => IDC_SIZENS,
            ResizeHandle::Left | ResizeHandle::Right => IDC_SIZEWE,
        }
    }

    fn point_from_lparam(bounds: PhysicalRect, lparam: LPARAM) -> PhysicalPoint {
        let lx = (lparam.0 & 0xFFFF) as i16 as i32;
        let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
        PhysicalPoint::new(bounds.x + lx, bounds.y + ly)
    }

    fn exit_interactive_mode(st: &mut ActiveAnnotState) {
        st.set_interactive(false);
        post_bar_event(RecordBarEvent::AnnotationExited);
    }

    /// 录屏持续绘画态下的右键/Esc 消解：先关闭调色板/样式弹层或提交文本/折线，
    /// 否则直接切换至指针穿透态并保留当前工具，避免工具被意外清空。
    fn dismiss_or_exit_interactive(st: &mut ActiveAnnotState) {
        if st.session.color_picker.is_some() {
            st.session.color_picker = None;
            st.present();
            return;
        }
        if st.session.style_popover != StylePopover::None {
            st.session.style_popover = StylePopover::None;
            st.present();
            return;
        }
        if st.session.canvas.is_editing_text() {
            st.session.canvas.commit_text();
            st.session.drag = DragMode::Idle;
            st.present();
            return;
        }
        if st.session.canvas.is_drawing_polyline() {
            st.session.canvas.commit_polyline();
            st.session.drag = DragMode::Idle;
            st.present();
            return;
        }
        exit_interactive_mode(st);
    }

    fn decode_char(st: &mut ActiveAnnotState, code_unit: u16) -> Option<char> {
        if (0xD800..=0xDBFF).contains(&code_unit) {
            st.pending_high_surrogate = Some(code_unit);
            return None;
        }
        if (0xDC00..=0xDFFF).contains(&code_unit) {
            let hi = st.pending_high_surrogate.take()? as u32;
            let lo = code_unit as u32;
            let cp = 0x10000 + (((hi - 0xD800) << 10) | (lo - 0xDC00));
            return char::from_u32(cp);
        }
        st.pending_high_surrogate = None;
        char::from_u32(u32::from(code_unit))
    }

    unsafe extern "system" fn annot_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_ACTIVATE => {
                // 点击画布绘制激活标注浮层时，同步将一体录屏控制条保持在最顶层（不抢焦点）。
                if (wparam.0 & 0xFFFF) != 0 {
                    crate::settings_ui::raise_record_bar_topmost();
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_SETCURSOR => {
                if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                    let res = ACTIVE_ANNOT.with(|slot| {
                        let b = slot.try_borrow().ok()?;
                        let st = b.as_ref()?;
                        (st.hwnd == hwnd).then(|| st.cursor_resource())
                    });
                    if let Some(cur) = res {
                        if let Ok(h) = LoadCursorW(None, cur) {
                            SetCursor(h);
                        }
                        return LRESULT(1);
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_MOUSEMOVE => {
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                ACTIVE_ANNOT.with(|slot| {
                    let Ok(mut b) = slot.try_borrow_mut() else {
                        return;
                    };
                    let Some(st) = b.as_mut() else { return };
                    if st.hwnd != hwnd || !st.interactive {
                        return;
                    }
                    let pt = point_from_lparam(st.bounds, lparam);
                    if pt == st.session.cursor && shift == st.session.shift_down {
                        return;
                    }
                    st.session.shift_down = shift;
                    st.session.on_mouse_move(pt);
                    st.present();
                    if let Ok(h) = LoadCursorW(None, st.cursor_resource()) {
                        SetCursor(h);
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let _ = SetFocus(hwnd);
                SetCapture(hwnd);
                ACTIVE_ANNOT.with(|slot| {
                    let Ok(mut b) = slot.try_borrow_mut() else {
                        return;
                    };
                    let Some(st) = b.as_mut() else { return };
                    if st.hwnd != hwnd || !st.interactive {
                        return;
                    }
                    let pt = point_from_lparam(st.bounds, lparam);
                    st.session.shift_down = shift;
                    if st.session.color_picker.is_some() {
                        let _ = st.session.color_picker_left_down(pt);
                        st.present();
                        return;
                    }
                    if let Some(action) = st.session.hit_style_bar(pt) {
                        st.session.trigger_style_action(action, pt);
                        st.present();
                        return;
                    }
                    st.session.style_popover = StylePopover::None;
                    st.session.on_left_down(pt);
                    st.present();
                });
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                ACTIVE_ANNOT.with(|slot| {
                    let Ok(mut b) = slot.try_borrow_mut() else {
                        return;
                    };
                    let Some(st) = b.as_mut() else { return };
                    if st.hwnd != hwnd || !st.interactive {
                        return;
                    }
                    let pt = point_from_lparam(st.bounds, lparam);
                    st.session.shift_down = shift;
                    st.session.on_left_up(pt);
                    st.present();
                });
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                ACTIVE_ANNOT.with(|slot| {
                    let Ok(mut b) = slot.try_borrow_mut() else {
                        return;
                    };
                    let Some(st) = b.as_mut() else { return };
                    if st.hwnd != hwnd || !st.interactive {
                        return;
                    }
                    dismiss_or_exit_interactive(st);
                });
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                ACTIVE_ANNOT.with(|slot| {
                    let Ok(mut b) = slot.try_borrow_mut() else {
                        return;
                    };
                    let Some(st) = b.as_mut() else { return };
                    if st.hwnd != hwnd || !st.interactive {
                        return;
                    }
                    let pt = point_from_lparam(st.bounds, lparam);
                    if st.session.color_picker.is_some() {
                        let _ = st.session.color_picker_left_down(pt);
                        st.present();
                        return;
                    }
                    if st.session.canvas.is_drawing_polyline() {
                        st.session.canvas.commit_polyline();
                        st.session.drag = DragMode::Idle;
                        st.present();
                    }
                });
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as u16) as i16;
                if delta != 0 {
                    let step = if delta > 0 { 1 } else { -1 };
                    ACTIVE_ANNOT.with(|slot| {
                        let Ok(mut b) = slot.try_borrow_mut() else {
                            return;
                        };
                        let Some(st) = b.as_mut() else { return };
                        if st.hwnd != hwnd || !st.interactive {
                            return;
                        }
                        if st.session.handle_wheel(step) {
                            st.present();
                        }
                    });
                }
                LRESULT(0)
            }
            WM_IME_STARTCOMPOSITION => {
                let target = ACTIVE_ANNOT.with(|slot| {
                    let b = slot.try_borrow().ok()?;
                    let st = b.as_ref()?;
                    (st.hwnd == hwnd).then(|| st.ime_target()).flatten()
                });
                if let Some((px, py, ph)) = target {
                    let himc = ImmGetContext(hwnd);
                    if !himc.0.is_null() {
                        let cf = COMPOSITIONFORM {
                            dwStyle: CFS_POINT,
                            ptCurrentPos: POINT {
                                x: px,
                                y: py + ph as i32 + 4,
                            },
                            ..Default::default()
                        };
                        let _ = ImmSetCompositionWindow(himc, &cf);
                        let _ = ImmReleaseContext(hwnd, himc);
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CHAR => {
                let code_unit = (wparam.0 & 0xFFFF) as u16;
                ACTIVE_ANNOT.with(|slot| {
                    let Ok(mut b) = slot.try_borrow_mut() else {
                        return;
                    };
                    let Some(st) = b.as_mut() else { return };
                    if st.hwnd != hwnd || !st.interactive {
                        return;
                    }
                    let Some(ch) = decode_char(st, code_unit) else {
                        return;
                    };
                    if ch < ' ' {
                        return;
                    }
                    if st.session.color_picker.is_some() {
                        if st
                            .session
                            .color_picker
                            .as_mut()
                            .is_some_and(|p| p.push_char(ch))
                        {
                            st.session.sync_color_picker_preview();
                            st.present();
                        }
                        return;
                    }
                    if st.session.canvas.is_editing_text() && st.session.canvas.push_text_char(ch) {
                        st.present();
                    }
                });
                LRESULT(0)
            }
            WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
                let mouse_btn = if msg == WM_MBUTTONDOWN {
                    Some(rustpin_platform::MouseButtonKey::Middle)
                } else {
                    match ((wparam.0 >> 16) & 0xFFFF) as u16 {
                        1 => Some(rustpin_platform::MouseButtonKey::X1),
                        2 => Some(rustpin_platform::MouseButtonKey::X2),
                        _ => None,
                    }
                };
                if let Some(btn) = mouse_btn {
                    let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                    let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                    let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                    let sc = crate::config::current_system_shortcuts();
                    ACTIVE_ANNOT.with(|slot| {
                        let Ok(mut b) = slot.try_borrow_mut() else {
                            return;
                        };
                        let Some(st) = b.as_mut() else { return };
                        if st.hwnd != hwnd
                            || !st.interactive
                            || st.session.color_picker.is_some()
                            || st.session.canvas.is_editing_text()
                        {
                            return;
                        }
                        if crate::config::matches_system_mouse(&sc.undo, btn, ctrl, alt, shift) {
                            if st.session.canvas.undo() {
                                st.present();
                            }
                        } else if crate::config::matches_system_mouse(
                            &sc.redo, btn, ctrl, alt, shift,
                        ) && st.session.canvas.redo()
                        {
                            st.present();
                        }
                    });
                }
                LRESULT(if msg == WM_XBUTTONDOWN { 1 } else { 0 })
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let vk = wparam.0 as u16;
                ACTIVE_ANNOT.with(|slot| {
                    let Ok(mut b) = slot.try_borrow_mut() else {
                        return;
                    };
                    let Some(st) = b.as_mut() else { return };
                    if st.hwnd != hwnd || !st.interactive {
                        return;
                    }
                    if vk == VK_ESCAPE.0 {
                        dismiss_or_exit_interactive(st);
                        return;
                    }
                    if st.session.color_picker.is_some() {
                        let changed = match vk {
                            x if x == VK_BACK.0 => {
                                let ok = st
                                    .session
                                    .color_picker
                                    .as_mut()
                                    .is_some_and(|p| p.backspace());
                                if ok {
                                    st.session.sync_color_picker_preview();
                                }
                                ok
                            }
                            x if x == VK_RETURN.0 => {
                                st.session.confirm_color_picker();
                                true
                            }
                            x if ctrl && x == b'A' as u16 => {
                                if let Some(picker) = st.session.color_picker.as_mut() {
                                    picker.select_all_focused();
                                    true
                                } else {
                                    false
                                }
                            }
                            x if ctrl && x == b'V' as u16 => {
                                if let Ok(Some(rustpin_platform::ClipboardContent::Text(text))) =
                                    rustpin_platform::read_clipboard_content()
                                {
                                    let ok = st
                                        .session
                                        .color_picker
                                        .as_mut()
                                        .is_some_and(|p| p.paste_text(&text));
                                    if ok {
                                        st.session.sync_color_picker_preview();
                                    }
                                    ok
                                } else {
                                    false
                                }
                            }
                            _ => false,
                        };
                        if changed {
                            st.present();
                        }
                        return;
                    }
                    if st.session.canvas.is_editing_text() {
                        match vk {
                            x if x == VK_BACK.0 => {
                                if st.session.canvas.push_text_char('\x08') {
                                    st.present();
                                }
                            }
                            x if x == VK_RETURN.0 => {
                                if ctrl {
                                    st.session.canvas.commit_text();
                                    st.present();
                                } else if st.session.canvas.push_text_char('\n') {
                                    st.present();
                                }
                            }
                            x if ctrl && x == b'V' as u16 => {
                                if let Ok(Some(rustpin_platform::ClipboardContent::Text(text))) =
                                    rustpin_platform::read_clipboard_content()
                                {
                                    if st.session.canvas.paste_text(&text) {
                                        st.present();
                                    }
                                }
                            }
                            _ => {}
                        }
                        return;
                    }
                    let sc = crate::config::current_system_shortcuts();
                    if crate::config::matches_system_key(&sc.undo, u32::from(vk), ctrl, alt, shift)
                    {
                        if st.session.canvas.undo() {
                            st.present();
                        }
                        return;
                    }
                    if crate::config::matches_system_key(&sc.redo, u32::from(vk), ctrl, alt, shift)
                        || (ctrl && shift && !alt && vk == b'Z' as u16)
                    {
                        if st.session.canvas.redo() {
                            st.present();
                        }
                        return;
                    }
                    if msg == WM_SYSKEYDOWN {
                        return;
                    }
                    if vk == VK_RETURN.0 && st.session.canvas.is_drawing_polyline() {
                        st.session.canvas.commit_polyline();
                        st.session.drag = DragMode::Idle;
                        st.present();
                        return;
                    }
                    if shift {
                        match vk {
                            x if x == b'2' as u16 => {
                                st.session.select_arrow_group_tool(ToolKind::Polyline);
                                st.present();
                            }
                            x if x == b'3' as u16 => {
                                st.session.select_arrow_group_tool(ToolKind::Arrow);
                                st.present();
                            }
                            x if x == b'8' as u16 => {
                                st.session.select_text_group_tool(ToolKind::Text);
                                st.present();
                            }
                            x if x == VK_OEM_MINUS.0 => {
                                st.session.select_text_group_tool(ToolKind::Watermark);
                                st.present();
                            }
                            _ => {}
                        }
                    } else if vk == VK_UP.0 || vk == VK_DOWN.0 {
                        let delta = if vk == VK_UP.0 { 1 } else { -1 };
                        if st.session.canvas.adjust_thickness(delta) {
                            st.present();
                        }
                    }
                });
                LRESULT(0)
            }
            WM_KEYUP if wparam.0 as u16 == VK_SHIFT.0 => {
                ACTIVE_ANNOT.with(|slot| {
                    let Ok(mut b) = slot.try_borrow_mut() else {
                        return;
                    };
                    if let Some(st) = b.as_mut() {
                        if st.hwnd == hwnd && st.session.shift_down {
                            st.session.shift_down = false;
                        }
                    }
                });
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
