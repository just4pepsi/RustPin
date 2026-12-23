//! 悬浮辅助 UI 公共模块：气泡提示、跨平台选区定位、DPI 查询、镂空边框与全局 Esc 守卫。

#[cfg(target_os = "windows")]
use std::mem::size_of;
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(target_os = "windows")]
use std::sync::OnceLock;

use rustpin_core::{PhysicalRect, Rgba};
use rustpin_platform::{enumerate_monitors, WindowHandle};
#[cfg(target_os = "windows")]
use windows::core::{s, w};
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::HWND;
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Gdi::{GetDC, GetDeviceCaps, ReleaseDC, LOGPIXELSX};
#[cfg(target_os = "windows")]
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
#[cfg(target_os = "windows")]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, VK_ESCAPE,
};
#[cfg(target_os = "windows")]
use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE};

use crate::render::Surface;
use crate::text::{measure_text_width, TextAlign, TextRun, TextStyle};
use crate::theme::{self, ToolbarTheme};

static NEXT_HOLLOW_FRAME_ID: AtomicU64 = AtomicU64::new(1);

#[cfg(target_os = "windows")]
#[repr(C)]
struct RtlOsVersionInfoW {
    dw_os_version_info_size: u32,
    dw_major_version: u32,
    dw_minor_version: u32,
    dw_build_number: u32,
    dw_platform_id: u32,
    sz_csd_version: [u16; 128],
}

/// 通过 `ntdll!RtlGetVersion` 查询真实系统版本号，避免未声明兼容清单时版本 API 被系统谎报。
#[cfg(target_os = "windows")]
pub(crate) fn query_windows_version() -> Option<(u32, u32)> {
    type FnRtlGetVersion = unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32;
    unsafe {
        let ntdll = GetModuleHandleW(w!("ntdll.dll")).ok()?;
        let proc = GetProcAddress(ntdll, s!("RtlGetVersion"))?;
        let rtl_get_version: FnRtlGetVersion = std::mem::transmute(proc);
        let mut info = RtlOsVersionInfoW {
            dw_os_version_info_size: size_of::<RtlOsVersionInfoW>() as u32,
            dw_major_version: 0,
            dw_minor_version: 0,
            dw_build_number: 0,
            dw_platform_id: 0,
            sz_csd_version: [0; 128],
        };
        if rtl_get_version(&mut info) == 0 {
            Some((info.dw_major_version, info.dw_build_number))
        } else {
            None
        }
    }
}

/// 判断当前 Windows 版本是否原生支持 `WDA_EXCLUDEFROMCAPTURE`（Windows 10 2004 / Build 19041+）。
///
/// 在更早的 Win10（如 1809 LTSC / 1903 / 1909）上调用 `WDA_EXCLUDEFROMCAPTURE`（0x11）
/// 会退化为 `WDA_MONITOR`（0x01），导致 GDI `BitBlt` 将窗口区域涂成纯黑遮挡内容。
#[cfg(target_os = "windows")]
pub(crate) fn supports_exclude_from_capture() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        query_windows_version()
            .is_some_and(|(major, build)| is_exclude_from_capture_supported(major, build))
    })
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn supports_exclude_from_capture() -> bool {
    false
}

#[inline]
const fn is_exclude_from_capture_supported(major: u32, build: u32) -> bool {
    major > 10 || (major == 10 && build >= 19041)
}

/// 将辅助浮窗标记为不参与屏幕捕获（仅在 Windows 10 2004+ 启用），避免旧版 Win10 退化为纯黑遮罩。
#[cfg(target_os = "windows")]
pub(crate) fn exclude_window_from_capture(hwnd: HWND) -> bool {
    if hwnd.0.is_null() || !supports_exclude_from_capture() {
        return false;
    }
    unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok() }
}

/// 统一计算工具栏按钮图标前景色。
pub(crate) fn toolbar_icon_color(active: bool, disabled: bool) -> Rgba {
    let pal = theme::palette();
    if active {
        pal.accent_text
    } else if disabled {
        pal.text_disabled
    } else {
        pal.text
    }
}

/// 精确测量白底圆角按键提示气泡的物理像素尺寸。
pub(crate) fn measure_tooltip(label: &str, keys: &[&str], scale: f32) -> (i32, i32, i32, [i32; 3]) {
    let t = ToolbarTheme::for_scale(scale);
    let pad_x = t.tooltip_pad_x;
    let gap = (5.0 * t.scale).round() as i32;
    let tip_h = t.tooltip_h;
    let label_w = measure_text_width(label, TextStyle::UiRegular, t.scale).ceil() as i32
        + (4.0 * t.scale).round() as i32;

    let mut key_widths = [0i32; 3];
    let mut keys_total_w = 0i32;
    for (i, key) in keys.iter().take(3).enumerate() {
        let text_w = measure_text_width(key, TextStyle::UiCaption, t.scale).ceil() as i32;
        let kw = (text_w + (11.0 * t.scale).round() as i32).max((20.0 * t.scale).round() as i32);
        key_widths[i] = kw;
        keys_total_w += gap + kw;
    }

    let tip_w = pad_x * 2 + label_w + keys_total_w;
    (tip_w, tip_h, label_w, key_widths)
}

/// 在给定 `Surface` 上绘制统一风格、自适应深浅色的按键胶囊提示气泡。
pub(crate) fn draw_tooltip_card(
    surface: &mut Surface<'_>,
    tip_rect: PhysicalRect,
    label: &str,
    keys: &[&str],
    scale: f32,
    with_shadow: bool,
    texts: &mut Vec<TextRun>,
) {
    let pal = theme::palette();
    let t = ToolbarTheme::for_scale(scale);
    let (_, _, label_w, key_widths) = measure_tooltip(label, keys, scale);
    let pad_x = t.tooltip_pad_x;
    let gap = (5.0 * t.scale).round() as i32;
    let key_h = t.tooltip_key_h;
    let tip_radius = t.tooltip_radius;

    if with_shadow {
        surface.draw_soft_shadow(tip_rect, tip_radius, (2.5 * t.scale).round() as i32);
    }
    surface.fill_rounded_rect(tip_rect, tip_radius, pal.toolbar_bg);
    surface.stroke_rounded_rect(tip_rect, tip_radius, t.border_width, pal.border);

    let mut cx = tip_rect.x + pad_x;
    texts.push(TextRun {
        x: cx,
        y: tip_rect.y,
        width: label_w,
        height: tip_rect.height as i32,
        text: label.into(),
        style: TextStyle::UiRegular,
        align: TextAlign::Center,
        color: pal.text,
    });
    cx += label_w;

    let key_y = tip_rect.y + (tip_rect.height as i32 - key_h) / 2;
    for (i, key) in keys.iter().take(3).enumerate() {
        cx += gap;
        let kw = key_widths[i];
        let krc = PhysicalRect::new(cx, key_y, kw as u32, key_h as u32);
        surface.fill_rounded_rect(krc, t.tooltip_key_radius, pal.key_bg);
        texts.push(TextRun {
            x: krc.x,
            y: krc.y,
            width: kw,
            height: key_h,
            text: (*key).into(),
            style: TextStyle::UiCaption,
            align: TextAlign::Center,
            color: pal.text,
        });
        cx += kw;
    }
}

/// 查找与指定矩形中心或重叠面积最大的显示器信息（跨平台，支持负坐标副屏）。
fn monitor_for_rect(rect: PhysicalRect) -> Option<rustpin_core::MonitorInfo> {
    let monitors = enumerate_monitors().ok()?;
    let cx = rect.x + rect.width as i32 / 2;
    let cy = rect.y + rect.height as i32 / 2;
    let center = rustpin_core::PhysicalPoint::new(cx, cy);
    monitors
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
        .cloned()
}

/// 跨平台查询指定矩形所在显示器的边界区域（支持负坐标副屏；失败回退 `1920x1080`）。
pub(crate) fn monitor_work_area_for_rect(rect: PhysicalRect) -> PhysicalRect {
    monitor_for_rect(rect)
        .map(|m| m.bounds)
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| PhysicalRect::new(0, 0, 1920, 1080))
}

/// 跨平台查询指定矩形所在显示器的 DPI 缩放倍率（1.0 ~ 3.0）。
pub(crate) fn scale_factor_for_rect(rect: PhysicalRect) -> f32 {
    monitor_for_rect(rect)
        .map(|m| m.scale_factor().clamp(1.0, 3.0))
        .unwrap_or(1.0)
}

/// 根据目标选区计算悬浮栏的屏幕坐标（基于选区所在显示器，默认贴选区右下下方，触底时自动上翻）。
pub(crate) fn compute_floating_bar_pos(
    anchor: PhysicalRect,
    bar_w: i32,
    bar_h: i32,
    scale: f32,
) -> (i32, i32) {
    let bounds = monitor_work_area_for_rect(anchor);
    compute_floating_bar_pos_in_bounds(anchor, bar_w, bar_h, scale, bounds)
}

fn compute_floating_bar_pos_in_bounds(
    anchor: PhysicalRect,
    bar_w: i32,
    bar_h: i32,
    scale: f32,
    bounds: PhysicalRect,
) -> (i32, i32) {
    let margin = (10.0 * scale).round() as i32;
    let min_x = bounds.x + 8;
    let max_x = (bounds.right() - bar_w - 8).max(min_x);
    let min_y = bounds.y + 8;
    let max_y = bounds.bottom() - 8;
    let bar_x = (anchor.right() - bar_w).clamp(min_x, max_x);
    let bar_y = if anchor.bottom() + margin + bar_h <= max_y {
        anchor.bottom() + margin
    } else if anchor.y - margin - bar_h >= min_y {
        anchor.y - margin - bar_h
    } else {
        (anchor.bottom() - margin - bar_h).clamp(min_y, (max_y - bar_h).max(min_y))
    };
    (bar_x, bar_y)
}

/// 获取指定窗口当前所在显示器的真实物理 DPI 缩放倍率（1.0 ~ 3.0）。
/// 优先通过 `user32!GetDpiForWindow`（Per-Monitor V2）查询，兼容旧系统回退至 `GetDeviceCaps(LOGPIXELSX)`。
#[cfg(target_os = "windows")]
pub(crate) fn window_scale_factor(hwnd: HWND) -> f32 {
    type FnGetDpiForWindow = unsafe extern "system" fn(HWND) -> u32;
    unsafe {
        if !hwnd.0.is_null() {
            static GET_DPI_FOR_WINDOW: OnceLock<Option<FnGetDpiForWindow>> = OnceLock::new();
            let func = *GET_DPI_FOR_WINDOW.get_or_init(|| {
                let user32 = GetModuleHandleW(w!("user32.dll")).ok()?;
                let proc = GetProcAddress(user32, s!("GetDpiForWindow"))?;
                Some(std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    FnGetDpiForWindow,
                >(proc))
            });
            if let Some(get_dpi) = func {
                let dpi = get_dpi(hwnd);
                if dpi >= 96 {
                    return (dpi as f32 / 96.0).clamp(1.0, 3.0);
                }
            }
        }
        let hdc = GetDC(hwnd);
        if hdc.is_invalid() {
            return 1.0;
        }
        let dpi = GetDeviceCaps(hdc, LOGPIXELSX);
        ReleaseDC(hwnd, hdc);
        (dpi as f32 / 96.0).clamp(1.0, 3.0)
    }
}

/// 临时全局 Esc 热键守卫（附带轮询兜底），析构时自动注销，确保任意焦点下均可按 Esc 退出。
#[cfg(target_os = "windows")]
pub(crate) struct GlobalEscGuard {
    hwnd: HWND,
    hotkey_id: i32,
    registered: bool,
    was_down: bool,
}

#[cfg(target_os = "windows")]
impl GlobalEscGuard {
    pub(crate) fn register(owner: WindowHandle, hotkey_id: i32) -> Self {
        let hwnd = HWND(owner.as_raw() as *mut _);
        let registered = unsafe {
            RegisterHotKey(hwnd, hotkey_id, HOT_KEY_MODIFIERS(0), VK_ESCAPE.0 as u32).is_ok()
        };
        let was_down = unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0 };
        Self {
            hwnd,
            hotkey_id,
            registered,
            was_down,
        }
    }

    pub(crate) fn is_hotkey_registered(&self) -> bool {
        self.registered
    }

    /// 仅在系统热键注册失败时作为兜底检测 Esc 按下边沿。
    pub(crate) fn poll_fallback_pressed(&mut self) -> bool {
        if self.registered {
            return false;
        }
        let down = unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0 };
        let pressed = down && !self.was_down;
        self.was_down = down;
        pressed
    }
}

#[cfg(target_os = "windows")]
impl Drop for GlobalEscGuard {
    fn drop(&mut self) {
        if self.registered {
            unsafe {
                let _ = UnregisterHotKey(self.hwnd, self.hotkey_id);
            }
        }
    }
}

/// 非 Windows 平台的全局 Esc 守卫占位实现（待接入 macOS 全局热键/事件监听）。
#[cfg(not(target_os = "windows"))]
pub(crate) struct GlobalEscGuard;

#[cfg(not(target_os = "windows"))]
impl GlobalEscGuard {
    pub(crate) fn register(_owner: WindowHandle, _hotkey_id: i32) -> Self {
        Self
    }

    pub(crate) fn is_hotkey_registered(&self) -> bool {
        false
    }

    pub(crate) fn poll_fallback_pressed(&mut self) -> bool {
        false
    }
}

/// 跨平台镂空选区置顶边框（由常驻 Slint 线程的 4 条 `HollowEdgeWindow` 组成，选区内部无窗口遮挡）。
pub(crate) struct HollowFrameWindow {
    id: u64,
}

impl HollowFrameWindow {
    pub(crate) fn new(rect: PhysicalRect, border_color: Rgba) -> Self {
        let id = NEXT_HOLLOW_FRAME_ID.fetch_add(1, Ordering::Relaxed);
        crate::settings_ui::show_hollow_frame(id, rect, border_color);
        Self { id }
    }

    pub(crate) fn set_color(&self, border_color: Rgba) {
        crate::settings_ui::set_hollow_frame_color(self.id, border_color);
    }
}

impl Drop for HollowFrameWindow {
    fn drop(&mut self) {
        crate::settings_ui::hide_hollow_frame(self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floating_bar_stays_on_secondary_monitor() {
        let right_mon = PhysicalRect::new(1920, 0, 1920, 1040);
        let anchor_right = PhysicalRect::new(2200, 200, 600, 400);
        let (bx, by) = compute_floating_bar_pos_in_bounds(anchor_right, 320, 50, 1.0, right_mon);
        assert!(bx >= right_mon.x && bx + 320 <= right_mon.right());
        assert_eq!(by, anchor_right.bottom() + 10);

        let left_mon = PhysicalRect::new(-1920, -100, 1920, 1080);
        let anchor_left = PhysicalRect::new(-1600, 100, 500, 400);
        let (lx, ly) = compute_floating_bar_pos_in_bounds(anchor_left, 320, 50, 1.0, left_mon);
        assert!(lx >= left_mon.x && lx + 320 <= left_mon.right());
        assert!(ly >= left_mon.y && ly + 50 <= left_mon.bottom());
    }

    #[test]
    fn exclude_from_capture_requires_win10_2004_or_newer() {
        assert!(!is_exclude_from_capture_supported(10, 17763)); // Win10 1809 / LTSC 2019
        assert!(!is_exclude_from_capture_supported(10, 18363)); // Win10 1909
        assert!(is_exclude_from_capture_supported(10, 19041)); // Win10 2004
        assert!(is_exclude_from_capture_supported(10, 19045)); // Win10 22H2
        assert!(is_exclude_from_capture_supported(10, 22621)); // Win11
        assert!(is_exclude_from_capture_supported(11, 0));
    }
}
