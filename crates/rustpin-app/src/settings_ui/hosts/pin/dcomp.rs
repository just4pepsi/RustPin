//! Windows 原生 Win32 + Direct2D + DirectComposition 贴图宿主。
//!
//! - 使用 `WS_EX_NOREDIRECTIONBITMAP` 免除 DWM/OpenGL 透明重定向表面与交换链重建；
//! - 源图仅上传一次到 GPU `IDCompositionSurface`，滚轮缩放只更新 Visual 仿射矩阵 + 单次原子 `SetWindowPos`，
//!   并在停顿 120ms 后重绘锐利圆角边框与外发光，实现 60/120+ FPS 丝滑无漂移缩放。

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::OnceLock;

use rustpin_core::{PhysicalRect, Rgba};
use tracing::warn;
use windows::core::{w, Interface, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{BOOL, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateDevice, ID2D1Device, ID2D1DeviceContext, ID2D1RenderTarget,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice2, IDCompositionDevice, IDCompositionEffectGroup, IDCompositionSurface,
    IDCompositionTarget, IDCompositionVisual, DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR,
    DCOMPOSITION_BORDER_MODE_SOFT,
};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::Ime::{ImmAssociateContext, HIMC};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, KillTimer, RegisterClassW, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, CS_DBLCLKS, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, WNDCLASSW,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::dcomp_wndproc::pin_wnd_proc;
use crate::pin::PinState;
use crate::theme;

const CLASS_NAME: PCWSTR = w!("RustPin.DCompPinWindow");
pub(super) const TIMER_REFINE_CHROME: usize = 1;
const CHROME_REFINE_DELAY_MS: u32 = 120;

#[derive(Clone)]
struct DCompShared {
    _d2d_device: ID2D1Device,
    dcomp: IDCompositionDevice,
}

thread_local! {
    /// 进程主/Slint UI 线程共享的 DirectComposition 设备（必须关联 ID2D1Device，否则 BeginDraw(ID2D1DeviceContext) 会返回 E_INVALIDARG）。
    static DCOMP_DEVICE: RefCell<Option<DCompShared>> = const { RefCell::new(None) };
    /// 原生贴图窗口句柄 -> 贴图 ID 映射表（避免在 GWLP_USERDATA 保存裸指针导致悬空风险）。
    pub(super) static WIN_PIN_IDS: RefCell<HashMap<isize, u64>> = RefCell::new(HashMap::new());
}

fn ensure_class_registered() -> bool {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    *REGISTERED.get_or_init(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(pin_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        RegisterClassW(&wc) != 0
    })
}

fn shared_dcomp_device() -> Option<DCompShared> {
    if let Some(dev) = DCOMP_DEVICE.with(|slot| slot.borrow().clone()) {
        return Some(dev);
    }
    let created = create_dcomp_device().ok()?;
    DCOMP_DEVICE.with(|slot| *slot.borrow_mut() = Some(created.clone()));
    Some(created)
}

fn create_dcomp_device() -> windows::core::Result<DCompShared> {
    let levels = [D3D_FEATURE_LEVEL_11_0];
    let mut d3d_device = None;
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut d3d_device),
            None,
            None,
        )?;
        let d3d_device = d3d_device.ok_or_else(|| {
            windows::core::Error::new(
                windows::core::HRESULT(0x8000_4005u32 as i32),
                "D3D11CreateDevice returned null",
            )
        })?;
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;
        let d2d_device = D2D1CreateDevice(&dxgi_device, None)?;
        // 必须通过 DCompositionCreateDevice2 传入 ID2D1Device，
        // 否则后续 IDCompositionSurface::BeginDraw 请求 ID2D1DeviceContext 会返回 0x80070057 (E_INVALIDARG)。
        let dcomp: IDCompositionDevice = DCompositionCreateDevice2(&d2d_device)?;
        Ok(DCompShared {
            _d2d_device: d2d_device,
            dcomp,
        })
    }
}

/// 将非预乘 BGRA 缓冲按抗锯齿圆角遮罩转换为预乘 BGRA 像素（供 D2D/DComp 位图上传）。
/// 无圆角且全不透明的常规截屏帧直接零拷贝借用，避免高频重采样时的无谓堆分配。
fn make_premul_rounded_bgra(src: &[u8], w: u32, h: u32, radius: u32) -> Cow<'_, [u8]> {
    if radius == 0 && src.as_chunks::<4>().0.iter().all(|px| px[3] == 255) {
        return Cow::Borrowed(src);
    }
    let mut out = src.to_vec();
    rustpin_core::frame::apply_corner_radius_alpha(&mut out, w, h, radius);
    for px in out.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a == 255 {
            continue;
        }
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else {
            let af = u32::from(a);
            px[0] = ((u32::from(px[0]) * af + 127) / 255) as u8;
            px[1] = ((u32::from(px[1]) * af + 127) / 255) as u8;
            px[2] = ((u32::from(px[2]) * af + 127) / 255) as u8;
        }
    }
    Cow::Owned(out)
}

#[inline]
fn to_d2d_color(c: Rgba, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: alpha.clamp(0.0, 1.0),
    }
}

#[inline]
fn scale_matrix(sx: f32, sy: f32) -> Matrix3x2 {
    Matrix3x2 {
        M11: sx,
        M12: 0.0,
        M21: 0.0,
        M22: sy,
        M31: 0.0,
        M32: 0.0,
    }
}

/// 单个 Windows 原生 DirectComposition 贴图窗口。
pub(in crate::settings_ui) struct DCompPinWindow {
    hwnd: HWND,
    dcomp: IDCompositionDevice,
    _target: IDCompositionTarget,
    _root: IDCompositionVisual,
    effect: IDCompositionEffectGroup,
    chrome_visual: IDCompositionVisual,
    image_visual: IDCompositionVisual,
    chrome_surface: RefCell<Option<IDCompositionSurface>>,
    image_surface: RefCell<Option<IDCompositionSurface>>,
    /// 当前源图表面物理尺寸（用于计算零开销缩放矩阵）。
    image_size: RefCell<SIZE>,
    /// 当前边框光晕表面物理尺寸（滚动缩放中通过 GPU 矩阵暂态拉伸，停顿 120ms 后重绘锐化）。
    chrome_size: RefCell<SIZE>,
    /// 当前鼠标是否悬停在贴图卡片内（控制外发光高亮）。
    pub(super) hovered: RefCell<bool>,
    /// 拖拽起点（屏幕鼠标坐标与窗口初始左上角）。
    pub(super) drag_origin: RefCell<Option<(POINT, POINT)>>,
    /// 拖拽开始前的贴图中心坐标（用于拖到顶边自动收起后保留原位恢复点）。
    pub(super) drag_start_center: RefCell<(i32, i32)>,
    pub(super) visible: RefCell<bool>,
}

impl DCompPinWindow {
    pub(in crate::settings_ui) fn create(id: u64, st: &PinState) -> Option<Self> {
        if !ensure_class_registered() {
            return None;
        }
        let shared = shared_dcomp_device()?;
        let dcomp = shared.dcomp;
        let rect = st.window_rect();
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let ex_style = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                CLASS_NAME,
                PCWSTR::null(),
                WS_POPUP,
                rect.x,
                rect.y,
                rect.width.max(1) as i32,
                rect.height.max(1) as i32,
                None,
                None,
                hinst,
                None,
            )
            .ok()?
        };

        unsafe {
            let no_round: u32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(33),
                (&no_round as *const u32).cast::<c_void>(),
                size_of::<u32>() as u32,
            );
            let disable_anim = BOOL::from(true);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(3), // DWMWA_TRANSITIONS_FORCEDISABLED
                (&disable_anim as *const BOOL).cast::<c_void>(),
                size_of::<BOOL>() as u32,
            );
        }

        let init = (|| -> windows::core::Result<_> {
            unsafe {
                let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
                let root = dcomp.CreateVisual()?;
                let effect = dcomp.CreateEffectGroup()?;
                let chrome_visual = dcomp.CreateVisual()?;
                let image_visual = dcomp.CreateVisual()?;
                // DirectComposition Visual 默认采用最近邻插值（放大时文字与图标会产生明显阶梯锯齿），
                // 显式切换为硬件双线性插值 + 柔化边缘，保证连续滚轮缩放全程平滑无锯齿。
                chrome_visual
                    .SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)?;
                chrome_visual.SetBorderMode(DCOMPOSITION_BORDER_MODE_SOFT)?;
                image_visual
                    .SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)?;
                image_visual.SetBorderMode(DCOMPOSITION_BORDER_MODE_SOFT)?;
                root.SetEffect(&effect)?;
                root.AddVisual(&chrome_visual, false, None)?;
                root.AddVisual(&image_visual, true, Some(&chrome_visual))?;
                target.SetRoot(&root)?;
                Ok((target, root, effect, chrome_visual, image_visual))
            }
        })();

        let (target, root, effect, chrome_visual, image_visual) = match init {
            Ok(v) => v,
            Err(err) => {
                warn!("初始化 DirectComposition 贴图窗口失败，回退 Slint: {err}");
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return None;
            }
        };

        WIN_PIN_IDS.with(|slot| {
            slot.borrow_mut().insert(hwnd.0 as isize, id);
        });
        // 贴图窗口不承载文字输入，断开 IME 上下文以免点击或按快捷键（如 Q/E/R/H/V）时触发中文输入法。
        unsafe {
            let _ = ImmAssociateContext(hwnd, HIMC::default());
        }

        let win = Self {
            hwnd,
            dcomp,
            _target: target,
            _root: root,
            effect,
            chrome_visual,
            image_visual,
            chrome_surface: RefCell::new(None),
            image_surface: RefCell::new(None),
            image_size: RefCell::new(SIZE { cx: 1, cy: 1 }),
            chrome_size: RefCell::new(SIZE { cx: 1, cy: 1 }),
            hovered: RefCell::new(false),
            drag_origin: RefCell::new(None),
            drag_start_center: RefCell::new(st.center_point()),
            visible: RefCell::new(false),
        };
        win.update_content(st);
        Some(win)
    }

    pub(in crate::settings_ui) fn hwnd_raw(&self) -> isize {
        self.hwnd.0 as isize
    }

    pub(in crate::settings_ui) fn show(&self) {
        if !*self.visible.borrow() {
            *self.visible.borrow_mut() = true;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }

    /// 显示贴图并主动获取前台键盘焦点（用于 F3 贴图后直接按 Esc 关闭或使用快捷键）。
    pub(in crate::settings_ui) fn show_and_focus(&self) {
        let was_visible = *self.visible.borrow();
        if !was_visible {
            *self.visible.borrow_mut() = true;
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(self.hwnd);
        }
    }

    pub(in crate::settings_ui) fn hide(&self) {
        *self.hovered.borrow_mut() = false;
        if *self.visible.borrow() {
            *self.visible.borrow_mut() = false;
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_REFINE_CHROME);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub(in crate::settings_ui) fn set_opacity(&self, opacity: f32) {
        unsafe {
            let _ = self.effect.SetOpacity2(opacity.clamp(0.05, 1.0));
            let _ = self.dcomp.Commit();
        }
    }

    pub(in crate::settings_ui) fn set_topmost(&self, topmost: bool) {
        let insert_after = if topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub(in crate::settings_ui) fn physical_rect(&self) -> PhysicalRect {
        let mut rc = RECT::default();
        if unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd, &mut rc).is_ok()
        } {
            PhysicalRect::from_ltrb(rc.left, rc.top, rc.right, rc.bottom)
        } else {
            PhysicalRect::default()
        }
    }

    /// 按当前目标显示尺寸从原图高质量上传 GPU 纹理：
    /// - 1:1 原尺寸时精确逐像素绘制；
    /// - 放大或缩小时使用 Direct2D `HIGH_QUALITY_CUBIC` 双三次插值重采样，消除放大锯齿与缩小摩尔纹；
    /// - 滚轮连续缩放过程中不调用此方法（仅用 GPU Visual 双线性矩阵实时拉伸），停顿 120ms 后再精修。
    pub(in crate::settings_ui) fn update_image(&self, st: &PinState) {
        let src_w = st.frame.width().max(1);
        let src_h = st.frame.height().max(1);
        let rect = st.window_rect();
        let m = st.metrics();
        let disp_w = (rect.width as i32 - (m.shadow_x + m.mat_pad) * 2).max(1) as u32;
        let disp_h =
            (rect.height as i32 - m.shadow_top - m.shadow_bottom - m.mat_pad * 2).max(1) as u32;
        let radius = m.inner_radius as u32;
        let premul = make_premul_rounded_bgra(&st.frame.bgra, src_w, src_h, radius);

        let surface = match unsafe {
            self.dcomp.CreateSurface(
                disp_w,
                disp_h,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )
        } {
            Ok(s) => s,
            Err(err) => {
                warn!("创建贴图 DComp 图像表面失败: {err}");
                return;
            }
        };

        let draw_res = (|| -> windows::core::Result<()> {
            let mut offset = POINT::default();
            let dc: ID2D1DeviceContext = unsafe { surface.BeginDraw(None, &mut offset)? };
            let result = unsafe {
                dc.SetTransform(&Matrix3x2 {
                    M11: 1.0,
                    M12: 0.0,
                    M21: 0.0,
                    M22: 1.0,
                    M31: offset.x as f32,
                    M32: offset.y as f32,
                });
                dc.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));
                let props = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                };
                let bmp = ID2D1RenderTarget::CreateBitmap(
                    &dc,
                    D2D_SIZE_U {
                        width: src_w,
                        height: src_h,
                    },
                    Some(premul.as_ptr().cast()),
                    src_w * 4,
                    &props,
                )?;
                let dst = D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: disp_w as f32,
                    bottom: disp_h as f32,
                };
                if disp_w == src_w && disp_h == src_h {
                    ID2D1RenderTarget::DrawBitmap(
                        &dc,
                        &bmp,
                        Some(&dst),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                } else {
                    dc.DrawBitmap(
                        &bmp,
                        Some(&dst),
                        1.0,
                        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                        None,
                        None,
                    );
                }
                Ok(())
            };
            let end_res = unsafe { surface.EndDraw() };
            result.and(end_res)
        })();

        if let Err(err) = draw_res {
            warn!("绘制贴图 DComp 图像表面失败: {err}");
            return;
        }

        unsafe {
            let _ = self.image_visual.SetContent(&surface);
            let _ = self.image_visual.SetTransform2(&scale_matrix(1.0, 1.0));
        }
        *self.image_surface.borrow_mut() = Some(surface);
        *self.image_size.borrow_mut() = SIZE {
            cx: disp_w as i32,
            cy: disp_h as i32,
        };
    }

    /// 重绘圆角边框与柔和同心光晕表面（硬件 D2D 绘制，单次 <0.3ms）。
    pub(in crate::settings_ui) fn update_chrome(&self, st: &PinState) {
        let rect = st.window_rect();
        let w = rect.width.max(1);
        let h = rect.height.max(1);
        let m = st.metrics();
        let hovered = *self.hovered.borrow();

        let surface = match unsafe {
            self.dcomp.CreateSurface(
                w,
                h,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )
        } {
            Ok(s) => s,
            Err(err) => {
                warn!("创建贴图 DComp 边框表面失败: {err}");
                return;
            }
        };

        let draw_res = (|| -> windows::core::Result<()> {
            let mut offset = POINT::default();
            let dc: ID2D1DeviceContext = unsafe { surface.BeginDraw(None, &mut offset)? };
            let result = unsafe {
                dc.SetTransform(&Matrix3x2 {
                    M11: 1.0,
                    M12: 0.0,
                    M21: 0.0,
                    M22: 1.0,
                    M31: offset.x as f32,
                    M32: offset.y as f32,
                });
                dc.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));

                let card_x = m.shadow_x as f32;
                let card_y = m.shadow_top as f32;
                let card_w = (w as f32 - card_x * 2.0).max(0.0);
                let card_h = (h as f32 - card_y - m.shadow_bottom as f32).max(0.0);
                let mat = m.mat_pad as f32;
                let img_w = (card_w - mat * 2.0).max(0.0);
                let img_h = (card_h - mat * 2.0).max(0.0);
                let short_src = st.frame.width().min(st.frame.height()).max(1) as f32;
                let radius_ratio = (m.inner_radius / short_src).min(0.5);
                let outer_r = radius_ratio * img_w.min(img_h) + mat;

                let accent = st.prefs.border_color.unwrap_or_else(theme::accent);
                let highlight = Rgba::new(
                    accent.r.saturating_add(24),
                    accent.g.saturating_add(24),
                    accent.b.saturating_add(24),
                    255,
                );
                let accent_glow = st.prefs.elevated_card && st.topmost;
                let glow_base = if accent_glow {
                    if hovered {
                        (highlight, 0.58f32)
                    } else {
                        (accent, 0.45f32)
                    }
                } else if st.prefs.elevated_card {
                    (theme::FLOATING_BG, 0.28f32)
                } else {
                    (theme::TOOLBAR_ICON, 0.20f32)
                };

                // 同心圆角描边绘制柔和外发光，零 CPU 模糊开销。
                const STRENGTHS: [f32; 10] =
                    [0.92, 0.74, 0.56, 0.40, 0.27, 0.18, 0.11, 0.06, 0.03, 0.015];
                let step = if m.shadow_x > 6 { 1.0f32 } else { 0.6f32 };
                for (i, strength) in STRENGTHS.iter().enumerate() {
                    let outset = (i as f32 + 0.5) * step;
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: card_x - outset,
                            top: card_y - outset,
                            right: card_x + card_w + outset,
                            bottom: card_y + card_h + outset,
                        },
                        radiusX: outer_r + outset,
                        radiusY: outer_r + outset,
                    };
                    let brush = dc.CreateSolidColorBrush(
                        &to_d2d_color(glow_base.0, glow_base.1 * strength),
                        None,
                    )?;
                    dc.DrawRoundedRectangle(&rr, &brush, step + 0.2, None);
                }

                if mat > 0.0 {
                    let frame_col = if hovered {
                        (highlight, 0.98f32)
                    } else if accent_glow || st.prefs.border_color.is_some() {
                        (accent, 0.96f32)
                    } else if st.topmost {
                        (theme::TEXT_HINT, 0.80f32)
                    } else {
                        (theme::TEXT_SECONDARY, 0.72f32)
                    };
                    let half = mat * 0.5;
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: card_x + half,
                            top: card_y + half,
                            right: card_x + card_w - half,
                            bottom: card_y + card_h - half,
                        },
                        radiusX: (outer_r - half).max(0.0),
                        radiusY: (outer_r - half).max(0.0),
                    };
                    let brush =
                        dc.CreateSolidColorBrush(&to_d2d_color(frame_col.0, frame_col.1), None)?;
                    dc.DrawRoundedRectangle(&rr, &brush, mat, None);
                }
                Ok(())
            };
            let end_res = unsafe { surface.EndDraw() };
            result.and(end_res)
        })();

        if let Err(err) = draw_res {
            warn!("绘制贴图 DComp 边框表面失败: {err}");
            return;
        }

        unsafe {
            let _ = self.chrome_visual.SetContent(&surface);
            let _ = self.chrome_visual.SetTransform2(&scale_matrix(1.0, 1.0));
        }
        *self.chrome_surface.borrow_mut() = Some(surface);
        *self.chrome_size.borrow_mut() = SIZE {
            cx: w as i32,
            cy: h as i32,
        };
    }

    /// 零重绘快速更新窗口位置、尺寸与 GPU Visual 变换矩阵（滚轮连续缩放 60/120+ FPS 核心路径）。
    pub(in crate::settings_ui) fn apply_rect_fast(&self, st: &PinState, schedule_refine: bool) {
        let rect = st.window_rect();
        let m = st.metrics();
        let img_x = m.img_offset_x() as f32;
        let img_y = m.img_offset_y() as f32;
        let disp_w = (rect.width as i32 - (m.shadow_x + m.mat_pad) * 2).max(1) as f32;
        let disp_h =
            (rect.height as i32 - m.shadow_top - m.shadow_bottom - m.mat_pad * 2).max(1) as f32;
        let src_sz = *self.image_size.borrow();
        let chrome_sz = *self.chrome_size.borrow();

        unsafe {
            let _ = self.image_visual.SetOffsetX2(img_x);
            let _ = self.image_visual.SetOffsetY2(img_y);
            let _ = self.image_visual.SetTransform2(&scale_matrix(
                disp_w / src_sz.cx.max(1) as f32,
                disp_h / src_sz.cy.max(1) as f32,
            ));
            let _ = self.chrome_visual.SetTransform2(&scale_matrix(
                rect.width.max(1) as f32 / chrome_sz.cx.max(1) as f32,
                rect.height.max(1) as f32 / chrome_sz.cy.max(1) as f32,
            ));
            let _ = self.effect.SetOpacity2(st.effective_opacity());
            let _ = self.dcomp.Commit();
            let _ = SetWindowPos(
                self.hwnd,
                HWND::default(),
                rect.x,
                rect.y,
                rect.width.max(1) as i32,
                rect.height.max(1) as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
            if schedule_refine {
                let _ = SetTimer(self.hwnd, TIMER_REFINE_CHROME, CHROME_REFINE_DELAY_MS, None);
            }
        }
    }

    pub(in crate::settings_ui) fn update_content(&self, st: &PinState) {
        self.update_image(st);
        self.update_chrome(st);
        self.set_topmost(st.topmost);
        self.apply_rect_fast(st, false);
    }

    pub(in crate::settings_ui) fn move_to_pos(&self, x: i32, y: i32) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND::default(),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// 仅重绘边框光晕（如悬停高亮或切换置顶状态时调用，无需重采样图像）。
    pub(in crate::settings_ui) fn commit_chrome_refine(&self, st: &PinState) {
        self.update_chrome(st);
        unsafe {
            let _ = self.dcomp.Commit();
        }
    }

    /// 滚轮缩放停顿后精修：若显示尺寸已变化，使用 D2D 高质量双三次插值从原图重绘图像表面并同步锐化边框。
    pub(in crate::settings_ui) fn commit_zoom_refine(&self, st: &PinState) {
        let rect = st.window_rect();
        let m = st.metrics();
        let disp_w = (rect.width as i32 - (m.shadow_x + m.mat_pad) * 2).max(1);
        let disp_h = (rect.height as i32 - m.shadow_top - m.shadow_bottom - m.mat_pad * 2).max(1);
        let cur = *self.image_size.borrow();
        if cur.cx != disp_w || cur.cy != disp_h {
            self.update_image(st);
        }
        self.update_chrome(st);
        unsafe {
            let _ = self.dcomp.Commit();
        }
    }
}

impl Drop for DCompPinWindow {
    fn drop(&mut self) {
        let raw = self.hwnd.0 as isize;
        WIN_PIN_IDS.with(|slot| {
            slot.borrow_mut().remove(&raw);
        });
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_REFINE_CHROME);
            if windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
            let _ = self.chrome_visual.SetContent(None);
            let _ = self.image_visual.SetContent(None);
            let _ = self.dcomp.Commit();
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
