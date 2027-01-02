//! 录屏标注透明分层浮窗 Win32 控制器与 DIB 渲染状态。

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::null_mut;
use std::sync::{Arc, OnceLock};

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
    HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindowLongW, RegisterClassW, SetWindowLongW, SetWindowPos,
    ShowWindow, UpdateLayeredWindow, CS_DBLCLKS, GWL_EXSTYLE, HWND_TOPMOST, IDC_ARROW, IDC_CROSS,
    IDC_HAND, IDC_IBEAM, IDC_SIZEALL, IDC_SIZEWE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::wndproc::{annot_wnd_proc, find_monitor_for_rect, resize_cursor};
use crate::canvas::ToolKind;
use crate::config::AnnotationPrefs;
use crate::record_ui::worker::AnnotationBurnBus;
use crate::record_ui::{post_bar_event, RecordBarEvent};
use crate::session::{
    ArrowHit, CaptureSession, DragMode, PolylineHit, ShapeHit, StylePopover, TextHit, ToolbarMenu,
};

const CLASS_NAME: PCWSTR = w!("RustPin.RecordAnnotLayered");

pub(super) fn ensure_class_registered() -> bool {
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

pub(super) struct ActiveAnnotState {
    pub(super) hwnd: HWND,
    pub(super) bounds: PhysicalRect,
    scale: f32,
    dib: LayeredDib,
    pub(super) session: CaptureSession,
    burn_bus: Arc<AnnotationBurnBus>,
    last_fingerprint: u64,
    last_can_undo: bool,
    last_has_renderables: bool,
    last_tool_key: &'static str,
    pub(super) interactive: bool,
    visible: bool,
    pub(super) pending_high_surrogate: Option<u16>,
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

    pub(in crate::record_ui) fn present(&mut self) {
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

    pub(in crate::record_ui) fn set_interactive(&mut self, interactive: bool) {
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

    pub(in crate::record_ui) fn cursor_resource(&self) -> PCWSTR {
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
            Some(ToolKind::Shape | ToolKind::Spotlight) => self.session.canvas.has_shape_at(pt),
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

    pub(in crate::record_ui) fn ime_target(&self) -> Option<(i32, i32, u32)> {
        if self.session.is_font_picker_open() {
            let sb = self.session.style_bar_layout()?;
            let btn = sb
                .items
                .iter()
                .find(|it| it.widget == crate::session::StyleWidget::FontFamilyBtn)?;
            return Some((
                btn.rect.x - self.bounds.x,
                btn.rect.y - self.bounds.y,
                btn.rect.height,
            ));
        }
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
    pub(super) static ACTIVE_ANNOT: RefCell<Option<ActiveAnnotState>> = const { RefCell::new(None) };
}

pub(in crate::record_ui) struct WinAnnotController {
    rect: PhysicalRect,
    burn_bus: Arc<AnnotationBurnBus>,
    initial_prefs: AnnotationPrefs,
    bar_rect: Option<PhysicalRect>,
    style_bar_open: bool,
    initialized: bool,
}

impl WinAnnotController {
    pub(in crate::record_ui) fn new(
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
        let ex_style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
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

    pub(in crate::record_ui) fn set_interactive(&mut self, interactive: bool) {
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

    pub(in crate::record_ui) fn select_tool(&mut self, tool: ToolKind) {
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

    pub(in crate::record_ui) fn set_style_bar_open(&mut self, open: bool) {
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

    pub(in crate::record_ui) fn set_bar_rect(&mut self, bar: PhysicalRect) {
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

    pub(in crate::record_ui) fn undo(&mut self) {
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

    pub(in crate::record_ui) fn clear(&mut self) {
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

    pub(in crate::record_ui) fn active_tool(&self) -> Option<ToolKind> {
        if !self.initialized {
            return None;
        }
        ACTIVE_ANNOT.with(|slot| {
            slot.borrow()
                .as_ref()
                .and_then(|st| st.session.canvas.active_tool)
        })
    }

    pub(in crate::record_ui) fn is_style_bar_open(&self) -> Option<bool> {
        if !self.initialized {
            return None;
        }
        ACTIVE_ANNOT.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|st| st.session.record_show_style_bar)
        })
    }

    pub(in crate::record_ui) fn can_undo(&self) -> bool {
        if !self.initialized {
            return false;
        }
        ACTIVE_ANNOT.with(|slot| {
            slot.borrow()
                .as_ref()
                .is_some_and(|st| st.session.canvas.can_undo())
        })
    }

    pub(in crate::record_ui) fn has_renderables(&self) -> bool {
        if !self.initialized {
            return false;
        }
        ACTIVE_ANNOT.with(|slot| {
            slot.borrow()
                .as_ref()
                .is_some_and(|st| st.session.canvas.has_renderables())
        })
    }

    pub(in crate::record_ui) fn export_prefs(&self) -> Option<AnnotationPrefs> {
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
