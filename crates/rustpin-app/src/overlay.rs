use std::cell::RefCell;
use std::mem::size_of;
use std::ptr::null_mut;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};

use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalPoint, PhysicalRect};
use rustpin_platform::{
    collect_window_elements, read_clipboard_content, ClipboardContent, SnapWindow,
};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EndPaint,
    GetUpdateRect, InvalidateRect, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::Ime::{
    ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow, CFS_POINT, COMPOSITIONFORM,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, RegisterHotKey, ReleaseCapture, SetCapture, SetFocus, UnregisterHotKey,
    HOT_KEY_MODIFIERS, VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F2, VK_LEFT, VK_OEM_COMMA,
    VK_OEM_MINUS, VK_OEM_PERIOD, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, LoadCursorW,
    PostMessageW, RegisterClassW, SetCursor, SetCursorPos, SetForegroundWindow, SetWindowLongPtrW,
    ShowWindow, CS_DBLCLKS, GWLP_USERDATA, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_IBEAM, IDC_SIZEALL,
    IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, SW_SHOW, WM_CHAR, WM_ERASEBKGND, WM_HOTKEY,
    WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_USER, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::canvas::ToolKind;
use crate::color_picker::PickerHit;
use crate::config::AnnotationPrefs;

use crate::render::{render_monitor_incremental, MonitorCache, MonitorRenderState};
use crate::session::{
    CaptureOutcome, CaptureSession, HitTarget, PolylineHit, ResizeHandle, ShapeHit, StyleAction,
    StylePopover, StyleWidget, ToolbarMenu,
};
use crate::text::FontSet;

pub const WM_CAPTURE_DONE: u32 = WM_USER + 201;
const WM_SNAP_READY: u32 = WM_USER + 202;
const HOTKEY_ESC_OVERLAY: i32 = 0x5100;

const OVERLAY_CLASS: PCWSTR = w!("RustPin.OverlayWindow");
static REGISTER_CLASS: Once = Once::new();

struct BackBuffer {
    mem_dc: HDC,
    bitmap: HBITMAP,
    prev: HGDIOBJ,
    bits: *mut u8,
    byte_len: usize,
    width: i32,
    height: i32,
}

impl BackBuffer {
    fn new(width: i32, height: i32) -> Result<Self, windows::core::Error> {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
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
                return Err(windows::core::Error::from_win32());
            }
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let prev = SelectObject(mem_dc, bitmap);
            Ok(Self {
                mem_dc,
                bitmap,
                prev,
                bits: bits as *mut u8,
                byte_len: (width as usize) * (height as usize) * 4,
                width,
                height,
            })
        }
    }

    fn pixels_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.byte_len) }
    }
}

impl Drop for BackBuffer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem_dc, self.prev);
            let _ = DeleteObject(self.bitmap);
            let _ = DeleteDC(self.mem_dc);
        }
    }
}

struct SharedState {
    controller: HWND,
    session: CaptureSession,
    windows: Vec<HWND>,
    self_invalidated: Vec<bool>,
    force_full_blit: Vec<bool>,
    render_epoch: u64,
    outcome: Option<CaptureOutcome>,
    snap_cancel: Arc<AtomicBool>,
    pending_elements: Arc<Mutex<Option<Vec<Vec<PhysicalRect>>>>>,
}

impl SharedState {
    fn finish(&mut self, outcome: CaptureOutcome) {
        if self.outcome.is_none() {
            self.outcome = Some(outcome);
            unsafe {
                let _ = PostMessageW(self.controller, WM_CAPTURE_DONE, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn invalidate_all(&mut self) {
        // 仅标记脏区异步重绘，避免高频鼠标移动期间同步触发 WM_PAINT 造成 RefCell 重入与多余渲染；
        // 同一帧合并多次事件时跳过重复 InvalidateRect，并在外部系统暴露脏区时回退全量 BitBlt。
        self.render_epoch = self.render_epoch.wrapping_add(1);
        for (i, &hwnd) in self.windows.iter().enumerate() {
            if !self.self_invalidated[i] {
                unsafe {
                    let mut existing = RECT::default();
                    if GetUpdateRect(hwnd, Some(&mut existing), false).as_bool() {
                        self.force_full_blit[i] = true;
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
                self.self_invalidated[i] = true;
            }
        }
    }
}

struct WindowCtx {
    monitor_index: usize,
    shared: Rc<RefCell<SharedState>>,
    backbuffer: BackBuffer,
    cache: MonitorCache,
    fonts: FontSet,
    render_state: MonitorRenderState,
    last_rendered_epoch: u64,
    presented_once: bool,
}

struct OverlayInner {
    shared: Rc<RefCell<SharedState>>,
    // 使用定长堆切片确保各元素地址稳定，供 Win32 窗口的 GWLP_USERDATA 长期安全引用。
    ctxs: Box<[WindowCtx]>,
}

impl OverlayInner {
    fn destroy_windows(&mut self) {
        self.shared
            .borrow()
            .snap_cancel
            .store(true, Ordering::Relaxed);
        let hwnds = std::mem::take(&mut self.shared.borrow_mut().windows);
        for hwnd in hwnds {
            unsafe {
                let _ = UnregisterHotKey(hwnd, HOTKEY_ESC_OVERLAY);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

/// 截图蒙层启动偏好与初始状态配置。
#[derive(Debug, Clone, Default)]
pub struct OverlayOptions {
    pub show_shortcut_guide: bool,
    pub default_window_snap: bool,
    pub last_selection: Option<PhysicalRect>,
    pub initial_selection: Option<PhysicalRect>,
    pub annotation_prefs: AnnotationPrefs,
}

/// 为每块显示器独立创建物理像素 1:1 贴合的全屏无边框 Overlay，规避混合 DPI 跨屏模糊与错位。
pub struct ActiveOverlay {
    inner: Option<OverlayInner>,
}

impl ActiveOverlay {
    pub fn start(
        controller: HWND,
        monitors: Vec<MonitorInfo>,
        snapshot: CapturedFrame,
        snap_windows: Vec<SnapWindow>,
        options: OverlayOptions,
    ) -> Result<Self, windows::core::Error> {
        register_overlay_class();

        let mut cursor = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cursor);
        }

        let uia_targets: Vec<(isize, PhysicalRect)> =
            snap_windows.iter().map(|w| (w.hwnd, w.bounds)).collect();
        let snap_cancel = Arc::new(AtomicBool::new(false));
        let pending_elements = Arc::new(Mutex::new(None));

        let mut session = CaptureSession::new(
            snapshot,
            monitors.clone(),
            snap_windows,
            PhysicalPoint::new(cursor.x, cursor.y),
        );
        session.apply_preferences(
            options.show_shortcut_guide,
            options.default_window_snap,
            options.last_selection,
        );
        session.apply_annotation_prefs(&options.annotation_prefs);
        if let Some(sel) = options.initial_selection {
            session.selection = Some(sel);
            session.hovered_snap = None;
        }

        let shared = Rc::new(RefCell::new(SharedState {
            controller,
            session,
            windows: Vec::with_capacity(monitors.len()),
            self_invalidated: vec![false; monitors.len()],
            force_full_blit: vec![false; monitors.len()],
            render_epoch: 0,
            outcome: None,
            snap_cancel: Arc::clone(&snap_cancel),
            pending_elements: Arc::clone(&pending_elements),
        }));

        let mut ctx_vec = Vec::with_capacity(monitors.len());
        for (idx, monitor) in monitors.iter().enumerate() {
            let b = monitor.bounds;
            let mut backbuffer = BackBuffer::new(b.width as i32, b.height as i32)?;
            let cache = MonitorCache::build(&shared.borrow().session.snapshot, monitor);
            let fonts = FontSet::new(monitor.scale_factor().clamp(1.0, 3.0));
            let mut render_state = MonitorRenderState::default();
            let output = render_monitor_incremental(
                &shared.borrow().session,
                monitor,
                &cache,
                backbuffer.pixels_mut(),
                &mut render_state,
            );
            fonts.draw_runs(backbuffer.mem_dc, &output.texts);
            ctx_vec.push(WindowCtx {
                monitor_index: idx,
                shared: Rc::clone(&shared),
                backbuffer,
                cache,
                fonts,
                render_state,
                last_rendered_epoch: 0,
                presented_once: false,
            });
        }
        let mut ctxs = ctx_vec.into_boxed_slice();

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let mut focus_hwnd = HWND::default();

        for (idx, monitor) in monitors.iter().enumerate() {
            let b = monitor.bounds;
            let ctx_ptr = &mut ctxs[idx] as *mut WindowCtx as isize;
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                    OVERLAY_CLASS,
                    w!("RustPin Overlay"),
                    WS_POPUP,
                    b.x,
                    b.y,
                    b.width as i32,
                    b.height as i32,
                    None,
                    None,
                    hinstance,
                    None,
                )?
            };

            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr);
                let _ = ShowWindow(hwnd, SW_SHOW);
            }

            if monitor
                .bounds
                .contains(PhysicalPoint::new(cursor.x, cursor.y))
                || focus_hwnd.0.is_null()
            {
                focus_hwnd = hwnd;
            }
            shared.borrow_mut().windows.push(hwnd);
        }

        if !focus_hwnd.0.is_null() {
            unsafe {
                let _ = RegisterHotKey(
                    focus_hwnd,
                    HOTKEY_ESC_OVERLAY,
                    HOT_KEY_MODIFIERS(0),
                    VK_ESCAPE.0 as u32,
                );
                let _ = SetForegroundWindow(focus_hwnd);
                let _ = SetFocus(focus_hwnd);
            }

            // 后台异步扫描可见窗口的 UIA 控件树，完成后通知主线程刷新最小单元吸附。
            let notify_raw = focus_hwnd.0 as isize;
            std::thread::spawn(move || {
                let elements = collect_window_elements(&uia_targets, &snap_cancel);
                if snap_cancel.load(Ordering::Relaxed) {
                    return;
                }
                if let Ok(mut guard) = pending_elements.lock() {
                    *guard = Some(elements);
                }
                unsafe {
                    let _ = PostMessageW(
                        HWND(notify_raw as *mut _),
                        WM_SNAP_READY,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            });
        }

        Ok(Self {
            inner: Some(OverlayInner { shared, ctxs }),
        })
    }

    pub fn take_result(mut self) -> (CapturedFrame, Option<CaptureOutcome>, AnnotationPrefs) {
        let mut inner = self.inner.take().expect("active overlay already consumed");
        inner.destroy_windows();
        drop(inner.ctxs);
        let mut state = Rc::try_unwrap(inner.shared)
            .unwrap_or_else(|_| unreachable!("all overlay windows are destroyed"))
            .into_inner();
        let prefs = state.session.export_annotation_prefs();
        let mut snapshot = state.session.snapshot;
        state.session.canvas.composite_onto_frame(&mut snapshot);
        (snapshot, state.outcome, prefs)
    }
}

impl Drop for ActiveOverlay {
    fn drop(&mut self) {
        if let Some(mut inner) = self.inner.take() {
            inner.destroy_windows();
        }
    }
}

fn register_overlay_class() {
    REGISTER_CLASS.call_once(|| unsafe {
        let Ok(hinstance) = GetModuleHandleW(None) else {
            return;
        };
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: OVERLAY_CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
}

// 跨屏拖拽时鼠标捕获窗可能收到负客户区坐标，必须先按 i16 符号扩展再换算为全局坐标。
fn lparam_to_global(ctx: &WindowCtx, lparam: LPARAM) -> PhysicalPoint {
    let lx = (lparam.0 & 0xFFFF) as i16 as i32;
    let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    let mb = ctx.shared.borrow().session.monitors[ctx.monitor_index].bounds;
    PhysicalPoint::new(mb.x + lx, mb.y + ly)
}

fn cursor_for_hit(hit: HitTarget) -> PCWSTR {
    match hit {
        HitTarget::Outside => IDC_CROSS,
        HitTarget::Inside => IDC_SIZEALL,
        HitTarget::Handle(ResizeHandle::TopLeft | ResizeHandle::BottomRight) => IDC_SIZENWSE,
        HitTarget::Handle(ResizeHandle::TopRight | ResizeHandle::BottomLeft) => IDC_SIZENESW,
        HitTarget::Handle(ResizeHandle::Top | ResizeHandle::Bottom) => IDC_SIZENS,
        HitTarget::Handle(ResizeHandle::Left | ResizeHandle::Right) => IDC_SIZEWE,
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowCtx;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let ctx = &mut *ptr;

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SNAP_READY => {
            let mut state = ctx.shared.borrow_mut();
            let elements = state
                .pending_elements
                .lock()
                .ok()
                .and_then(|mut g| g.take());
            if let Some(elements) = elements {
                state.session.attach_snap_elements(elements);
                state.invalidate_all();
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let (was_self, force_full, dirty_rects, full_redraw) = {
                let mut shared = ctx.shared.borrow_mut();
                let idx = ctx.monitor_index;
                let was_self = shared.self_invalidated.get(idx).copied().unwrap_or(false);
                let force_full = shared.force_full_blit.get(idx).copied().unwrap_or(false);
                if let Some(slot) = shared.self_invalidated.get_mut(idx) {
                    *slot = false;
                }
                if let Some(slot) = shared.force_full_blit.get_mut(idx) {
                    *slot = false;
                }
                let epoch = shared.render_epoch;
                if ctx.last_rendered_epoch != epoch {
                    let monitor = &shared.session.monitors[idx];
                    let output = render_monitor_incremental(
                        &shared.session,
                        monitor,
                        &ctx.cache,
                        ctx.backbuffer.pixels_mut(),
                        &mut ctx.render_state,
                    );
                    ctx.fonts.draw_runs(ctx.backbuffer.mem_dc, &output.texts);
                    ctx.last_rendered_epoch = epoch;
                    (was_self, force_full, output.dirty_rects, output.full_redraw)
                } else {
                    (was_self, force_full, Vec::new(), false)
                }
            };

            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !ctx.presented_once || !was_self || force_full || full_redraw {
                let x = ps.rcPaint.left.clamp(0, ctx.backbuffer.width);
                let y = ps.rcPaint.top.clamp(0, ctx.backbuffer.height);
                let r = ps.rcPaint.right.clamp(x, ctx.backbuffer.width);
                let b = ps.rcPaint.bottom.clamp(y, ctx.backbuffer.height);
                if r > x && b > y {
                    let _ = BitBlt(
                        hdc,
                        x,
                        y,
                        r - x,
                        b - y,
                        ctx.backbuffer.mem_dc,
                        x,
                        y,
                        SRCCOPY,
                    );
                }
            } else {
                for rect in &dirty_rects {
                    let _ = BitBlt(
                        hdc,
                        rect.x,
                        rect.y,
                        rect.width as i32,
                        rect.height as i32,
                        ctx.backbuffer.mem_dc,
                        rect.x,
                        rect.y,
                        SRCCOPY,
                    );
                }
            }
            let _ = EndPaint(hwnd, &ps);
            ctx.presented_once = true;
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let gp = PhysicalPoint::new(pt.x, pt.y);
            let shared = ctx.shared.borrow();
            let cursor_id = if let Some(picker) = &shared.session.color_picker {
                if picker.eyedropper_active {
                    IDC_CROSS
                } else {
                    match picker.hit_test(gp) {
                        Some(PickerHit::TitleBar) => IDC_SIZEALL,
                        Some(PickerHit::SvBox) => IDC_CROSS,
                        Some(PickerHit::ColorInput | PickerHit::AlphaInput) => IDC_IBEAM,
                        Some(
                            PickerHit::CloseBtn
                            | PickerHit::EyedropperBtn
                            | PickerHit::HueTrack
                            | PickerHit::AlphaTrack
                            | PickerHit::FormatBtn
                            | PickerHit::FormatMenuItem(_)
                            | PickerHit::ConfirmBtn
                            | PickerHit::CancelBtn,
                        ) => IDC_HAND,
                        _ => IDC_ARROW,
                    }
                }
            } else if shared.session.hit_toolbar(gp).is_some()
                || shared.session.hit_style_bar(gp).is_some()
            {
                IDC_HAND
            } else if let Some(hit) = shared.session.hit_active_shape(gp) {
                match hit {
                    ShapeHit::CornerRadius => IDC_HAND,
                    ShapeHit::Handle(h) => cursor_for_hit(HitTarget::Handle(h)),
                    ShapeHit::Inside => IDC_SIZEALL,
                }
            } else if let Some(hit) = shared.session.hit_active_polyline(gp) {
                match hit {
                    PolylineHit::Vertex(_) => IDC_HAND,
                    PolylineHit::Segment => IDC_SIZEALL,
                }
            } else if shared.session.canvas.active_tool == Some(ToolKind::Text)
                && shared.session.hit_test(gp) == HitTarget::Inside
            {
                IDC_IBEAM
            } else if shared.session.canvas.active_tool == Some(ToolKind::Watermark)
                && shared.session.hit_test(gp) == HitTarget::Inside
            {
                IDC_SIZEALL
            } else if shared.session.canvas.active_tool.is_some()
                && shared.session.hit_test(gp) == HitTarget::Inside
            {
                IDC_CROSS
            } else {
                cursor_for_hit(shared.session.hit_test(gp))
            };
            if let Ok(cursor) = LoadCursorW(None, cursor_id) {
                SetCursor(cursor);
            }
            LRESULT(1)
        }
        WM_LBUTTONDOWN => {
            let pt = lparam_to_global(ctx, lparam);
            let mut shared = ctx.shared.borrow_mut();
            shared.session.shift_down = GetKeyState(VK_SHIFT.0 as i32) < 0;
            if shared.session.color_picker.is_some() {
                if shared.session.color_picker_left_down(pt) {
                    SetCapture(hwnd);
                }
                let _ = SetFocus(hwnd);
                shared.invalidate_all();
                return LRESULT(0);
            }
            if shared.session.toolbar_menu != ToolbarMenu::None {
                if let Some(action) = shared.session.hit_toolbar(pt) {
                    if let Some(outcome) = shared.session.trigger_toolbar(action) {
                        shared.finish(outcome);
                    } else {
                        shared.invalidate_all();
                    }
                    return LRESULT(0);
                }
                shared.session.toolbar_menu = ToolbarMenu::None;
            }
            if let Some(action) = shared.session.hit_style_bar(pt) {
                if matches!(action, StyleAction::DragSlider(_)) {
                    SetCapture(hwnd);
                }
                shared.session.trigger_style_action(action, pt);
                shared.invalidate_all();
                return LRESULT(0);
            }
            shared.session.style_popover = StylePopover::None;
            if let Some(action) = shared.session.hit_toolbar(pt) {
                if let Some(outcome) = shared.session.trigger_toolbar(action) {
                    shared.finish(outcome);
                } else {
                    shared.invalidate_all();
                }
                return LRESULT(0);
            }
            SetCapture(hwnd);
            let _ = SetFocus(hwnd);
            shared.session.on_left_down(pt);
            shared.invalidate_all();
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = lparam_to_global(ctx, lparam);
            let shift_down = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let mut shared = ctx.shared.borrow_mut();
            if pt == shared.session.cursor && shift_down == shared.session.shift_down {
                return LRESULT(0);
            }
            shared.session.shift_down = shift_down;
            shared.session.on_mouse_move(pt);
            shared.invalidate_all();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let pt = lparam_to_global(ctx, lparam);
            let _ = ReleaseCapture();
            let mut shared = ctx.shared.borrow_mut();
            shared.session.shift_down = GetKeyState(VK_SHIFT.0 as i32) < 0;
            shared.session.on_left_up(pt);
            shared.invalidate_all();
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let pt = lparam_to_global(ctx, lparam);
            let mut shared = ctx.shared.borrow_mut();
            if shared.session.color_picker.is_some() {
                let _ = shared.session.color_picker_left_down(pt);
                shared.invalidate_all();
                return LRESULT(0);
            }
            if let Some(outcome) = shared.session.on_double_click(pt) {
                shared.finish(outcome);
            } else {
                shared.invalidate_all();
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let mut shared = ctx.shared.borrow_mut();
            if let Some(outcome) = shared.session.on_right_click() {
                shared.finish(outcome);
            } else {
                shared.invalidate_all();
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as i32;
            let step = if delta > 0 { 1 } else { -1 };
            let mut shared = ctx.shared.borrow_mut();
            if shared.session.handle_wheel(step) {
                shared.invalidate_all();
            }
            LRESULT(0)
        }
        WM_IME_STARTCOMPOSITION => {
            // 将中文输入法候选框定位到当前文字标注光标或水印文字输入框下方。
            let shared = ctx.shared.borrow();
            let mb = shared.session.monitors[ctx.monitor_index].bounds;
            let ime_pos = if let Some(edit) = &shared.session.canvas.editing_text {
                Some(POINT {
                    x: edit.pos.x - mb.x,
                    y: edit.pos.y - mb.y + edit.font_size as i32 + 4,
                })
            } else if shared.session.canvas.editing_watermark {
                shared.session.style_bar_layout().and_then(|bar| {
                    bar.items
                        .iter()
                        .find(|it| it.widget == StyleWidget::WatermarkTextPill)
                        .map(|it| POINT {
                            x: it.rect.x - mb.x,
                            y: it.rect.bottom() - mb.y + 4,
                        })
                })
            } else {
                None
            };
            if let Some(pos) = ime_pos {
                let himc = ImmGetContext(hwnd);
                if !himc.0.is_null() {
                    let cf = COMPOSITIONFORM {
                        dwStyle: CFS_POINT,
                        ptCurrentPos: pos,
                        ..Default::default()
                    };
                    let _ = ImmSetCompositionWindow(himc, &cf);
                    let _ = ImmReleaseContext(hwnd, himc);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                let mut shared = ctx.shared.borrow_mut();
                if let Some(picker) = shared.session.color_picker.as_mut() {
                    if !picker.eyedropper_active && picker.push_char(ch) {
                        shared.session.sync_color_picker_preview();
                        shared.invalidate_all();
                    }
                    return LRESULT(0);
                }
                if shared.session.canvas.push_text_char(ch) {
                    shared.invalidate_all();
                    return LRESULT(0);
                }
            }
            LRESULT(0)
        }
        WM_HOTKEY if wparam.0 == HOTKEY_ESC_OVERLAY as usize => {
            handle_key_down(ctx, VK_ESCAPE.0);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            handle_key_down(ctx, wparam.0 as u16);
            LRESULT(0)
        }
        WM_KEYUP if wparam.0 as u16 == VK_SHIFT.0 => {
            let mut shared = ctx.shared.borrow_mut();
            if shared.session.shift_down {
                shared.session.shift_down = false;
                if shared.session.canvas.is_drawing_polyline() {
                    let pt = shared.session.cursor;
                    shared.session.on_mouse_move(pt);
                    shared.invalidate_all();
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn handle_key_down(ctx: &WindowCtx, vk: u16) {
    let ctrl_down = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
    let shift_down = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
    let mut shared = ctx.shared.borrow_mut();
    shared.session.shift_down = shift_down;

    // 调色板弹窗打开时优先拦截键盘输入（吸管模式仅放行 Esc 与 Shift 切换颜色格式）。
    if shared.session.color_picker.is_some() {
        if shared.session.is_color_picker_eyedropper() {
            if vk == VK_ESCAPE.0 {
                if let Some(picker) = shared.session.color_picker.as_mut() {
                    picker.eyedropper_active = false;
                }
                shared.invalidate_all();
            } else if vk == VK_SHIFT.0 {
                shared.session.toggle_color_format();
                shared.invalidate_all();
            }
            return;
        }
        match vk {
            x if x == VK_ESCAPE.0 => {
                let close_menu = shared
                    .session
                    .color_picker
                    .as_ref()
                    .is_some_and(|p| p.format_menu_open);
                if close_menu {
                    if let Some(picker) = shared.session.color_picker.as_mut() {
                        picker.format_menu_open = false;
                    }
                } else {
                    shared.session.cancel_color_picker();
                }
                shared.invalidate_all();
            }
            x if x == VK_RETURN.0 => {
                shared.session.confirm_color_picker();
                shared.invalidate_all();
            }
            x if x == VK_BACK.0 => {
                let changed = shared
                    .session
                    .color_picker
                    .as_mut()
                    .is_some_and(|p| p.backspace());
                if changed {
                    shared.session.sync_color_picker_preview();
                    shared.invalidate_all();
                }
            }
            x if x == b'A' as u16 && ctrl_down => {
                if let Some(picker) = shared.session.color_picker.as_mut() {
                    picker.select_all_focused();
                    shared.invalidate_all();
                }
            }
            x if x == b'V' as u16 && ctrl_down => {
                if let Ok(Some(ClipboardContent::Text(text))) = read_clipboard_content() {
                    let changed = shared
                        .session
                        .color_picker
                        .as_mut()
                        .is_some_and(|p| p.paste_text(&text));
                    if changed {
                        shared.session.sync_color_picker_preview();
                        shared.invalidate_all();
                    }
                }
            }
            _ => {}
        }
        return;
    }

    // 正在输入文字时，屏蔽单键快捷键，Esc 仅结束本次文字输入。
    if shared.session.canvas.is_editing_text() {
        if vk == VK_ESCAPE.0 {
            shared.session.canvas.commit_text();
            shared.invalidate_all();
        }
        return;
    }

    // 正在连续绘制折线时：Enter 结束提交、Esc 取消草稿、Backspace 撤回上一个折点。
    if shared.session.canvas.is_drawing_polyline() {
        match vk {
            x if x == VK_ESCAPE.0 => {
                shared.session.canvas.cancel_polyline();
                shared.invalidate_all();
                return;
            }
            x if x == VK_RETURN.0 => {
                shared.session.canvas.commit_polyline();
                shared.invalidate_all();
                return;
            }
            x if x == VK_BACK.0 => {
                shared.session.canvas.pop_polyline_vertex();
                shared.invalidate_all();
                return;
            }
            x if x == VK_SHIFT.0 => {
                let pt = shared.session.cursor;
                shared.session.on_mouse_move(pt);
                shared.invalidate_all();
                return;
            }
            _ => {}
        }
    }

    match vk {
        x if x == VK_ESCAPE.0 => {
            if shared.session.toolbar_menu != ToolbarMenu::None {
                shared.session.toolbar_menu = ToolbarMenu::None;
                shared.invalidate_all();
            } else {
                shared.finish(CaptureOutcome::Cancelled);
            }
        }
        x if x == b'2' as u16 && shift_down && !ctrl_down && shared.session.selection.is_some() => {
            shared.session.select_arrow_group_tool(ToolKind::Polyline);
            shared.invalidate_all();
        }
        x if x == b'3' as u16 && shift_down && !ctrl_down && shared.session.selection.is_some() => {
            shared.session.select_arrow_group_tool(ToolKind::Arrow);
            shared.invalidate_all();
        }
        x if x == b'8' as u16 && shift_down && !ctrl_down && shared.session.selection.is_some() => {
            shared.session.select_text_group_tool(ToolKind::Text);
            shared.invalidate_all();
        }
        x if x == VK_OEM_MINUS.0
            && shift_down
            && !ctrl_down
            && shared.session.selection.is_some() =>
        {
            shared.session.select_text_group_tool(ToolKind::Watermark);
            shared.invalidate_all();
        }
        x if x == VK_RETURN.0 => {
            if let Some(outcome) = shared.session.confirm_copy() {
                shared.finish(outcome);
            }
        }
        x if x == VK_F2.0 => {
            if let Some(outcome) = shared.session.confirm_pin() {
                shared.finish(outcome);
            }
        }
        x if x == b'T' as u16 && !ctrl_down => {
            if let Some(outcome) = shared.session.confirm_translate() {
                shared.finish(outcome);
            }
        }
        x if x == b'L' as u16 && !ctrl_down => {
            if let Some(outcome) = shared.session.confirm_long_screenshot() {
                shared.finish(outcome);
            }
        }
        x if x == b'G' as u16 && !ctrl_down => {
            if let Some(outcome) = shared.session.confirm_record_screen() {
                shared.finish(outcome);
            }
        }
        x if x == VK_TAB.0 && !ctrl_down => {
            if shared.session.toggle_snap_mode() {
                shared.invalidate_all();
            }
        }
        x if x == b'Z' as u16 && ctrl_down => {
            if shared.session.canvas.undo() {
                shared.invalidate_all();
            }
        }
        x if x == b'Y' as u16 && ctrl_down => {
            if shared.session.canvas.redo() {
                shared.invalidate_all();
            }
        }
        x if x == VK_SHIFT.0 => {
            shared.session.toggle_color_format();
            shared.invalidate_all();
        }
        x if x == b'C' as u16 => {
            if ctrl_down {
                if let Some(outcome) = shared.session.confirm_copy() {
                    shared.finish(outcome);
                }
            } else if let Some(outcome) = shared.session.confirm_copy_color() {
                shared.finish(outcome);
            }
        }
        x if x == b'S' as u16 && ctrl_down => {
            if let Some(outcome) = shared.session.confirm_save() {
                shared.finish(outcome);
            }
        }
        x if x == b'A' as u16 && ctrl_down => {
            shared.session.select_all();
            shared.invalidate_all();
        }
        x if x == b'R' as u16 && !ctrl_down => {
            if shift_down {
                if let Some(outcome) = shared.session.repeat_last_selection() {
                    shared.finish(outcome);
                }
            } else if shared.session.restore_last_selection().is_some() {
                shared.invalidate_all();
            }
        }
        x if (x == VK_OEM_COMMA.0 || x == VK_OEM_PERIOD.0) && !ctrl_down => {
            shared.finish(CaptureOutcome::OpenHistory);
        }
        x if x == b'M' as u16 && !ctrl_down => {
            shared.session.toggle_ruler();
            shared.invalidate_all();
        }
        // WASD 逐像素微调光标位置，便于精准取色与对齐。
        x if x == b'W' as u16 && !ctrl_down => nudge_cursor(&mut shared, 0, -1),
        x if x == b'S' as u16 && !ctrl_down => nudge_cursor(&mut shared, 0, 1),
        x if x == b'A' as u16 && !ctrl_down => nudge_cursor(&mut shared, -1, 0),
        x if x == b'D' as u16 && !ctrl_down => nudge_cursor(&mut shared, 1, 0),
        x if x == VK_LEFT.0 => adjust_selection_by_key(&mut shared, -1, 0, ctrl_down, shift_down),
        x if x == VK_RIGHT.0 => adjust_selection_by_key(&mut shared, 1, 0, ctrl_down, shift_down),
        x if x == VK_UP.0 => adjust_selection_by_key(&mut shared, 0, -1, ctrl_down, shift_down),
        x if x == VK_DOWN.0 => adjust_selection_by_key(&mut shared, 0, 1, ctrl_down, shift_down),
        _ => {}
    }
}

fn nudge_cursor(shared: &mut SharedState, dx: i32, dy: i32) {
    let bounds = shared.session.desktop_bounds();
    let nx = (shared.session.cursor.x + dx).clamp(bounds.x, bounds.right() - 1);
    let ny = (shared.session.cursor.y + dy).clamp(bounds.y, bounds.bottom() - 1);
    unsafe {
        let _ = SetCursorPos(nx, ny);
    }
    shared.session.on_mouse_move(PhysicalPoint::new(nx, ny));
    shared.invalidate_all();
}

fn adjust_selection_by_key(shared: &mut SharedState, dx: i32, dy: i32, fast: bool, resize: bool) {
    let step = if fast { 10 } else { 1 };
    if shared.session.selection.is_some() {
        if resize {
            shared.session.resize_by(dx * step, dy * step);
        } else {
            shared.session.nudge(dx * step, dy * step);
        }
        shared.invalidate_all();
    } else {
        nudge_cursor(shared, dx * step, dy * step);
    }
}
