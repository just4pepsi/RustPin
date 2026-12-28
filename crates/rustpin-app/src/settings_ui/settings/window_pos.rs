//! 设置中心窗口定位、多屏工作区计算与外部链接/目录打开辅助。

use std::path::PathBuf;
use std::process::Command;

use rustpin_core::{PhysicalPoint, PhysicalRect};
use slint::ComponentHandle;

use crate::settings_ui::bridge::SettingsWindow;

pub(in crate::settings_ui) fn format_bytes_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

#[cfg(target_os = "windows")]
pub(in crate::settings_ui) fn open_url(url: &str) {
    use std::os::windows::process::CommandExt;
    let _ = Command::new("cmd")
        .args(["/C", "start", "", url])
        .creation_flags(0x0800_0000)
        .spawn();
}

#[cfg(target_os = "macos")]
pub(in crate::settings_ui) fn open_url(url: &str) {
    let _ = Command::new("open").arg(url).spawn();
}

#[cfg(target_os = "linux")]
pub(in crate::settings_ui) fn open_url(url: &str) {
    let _ = Command::new("xdg-open").arg(url).spawn();
}

#[cfg(target_os = "windows")]
pub(in crate::settings_ui) fn open_folder(path: &PathBuf) {
    use std::os::windows::process::CommandExt;
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("explorer")
        .arg(path)
        .creation_flags(0x0800_0000)
        .spawn();
}

#[cfg(target_os = "macos")]
pub(in crate::settings_ui) fn open_folder(path: &PathBuf) {
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("open").arg(path).spawn();
}

pub(in crate::settings_ui) const SETTINGS_DEFAULT_LOGICAL_W: f32 = 940.0;
pub(in crate::settings_ui) const SETTINGS_DEFAULT_LOGICAL_H: f32 = 620.0;
/// 最小/最大化异常坐标保护阈值（Windows 最小化时坐标通常为 -32000）。
const MINIMIZED_COORD_GUARD: i32 = -16000;

/// 显示器可用工作区（物理像素，Windows 下已排除任务栏区域）。
#[derive(Debug, Clone, Copy)]
pub(in crate::settings_ui) struct ScreenWorkArea {
    pub rect: PhysicalRect,
    pub scale: f32,
    pub is_primary: bool,
}

/// 查询当前所有显示器的可用工作区与缩放比例。
pub(in crate::settings_ui) fn query_work_areas() -> Vec<ScreenWorkArea> {
    #[cfg(target_os = "windows")]
    {
        use std::mem::size_of;
        use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
        use windows::Win32::Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
        };
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
        use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

        unsafe extern "system" fn proc_cb(
            hmonitor: HMONITOR,
            _hdc: HDC,
            _clip: *mut RECT,
            data: LPARAM,
        ) -> BOOL {
            let list = &mut *(data.0 as *mut Vec<ScreenWorkArea>);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmonitor, &mut info).as_bool() {
                let mut dpi_x = 96u32;
                let mut dpi_y = 96u32;
                let _ = GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
                let r = info.rcWork;
                if r.right > r.left && r.bottom > r.top {
                    list.push(ScreenWorkArea {
                        rect: PhysicalRect::from_ltrb(r.left, r.top, r.right, r.bottom),
                        scale: (dpi_x.max(96) as f32 / 96.0).clamp(1.0, 4.0),
                        is_primary: (info.dwFlags & MONITORINFOF_PRIMARY) != 0,
                    });
                }
            }
            BOOL(1)
        }

        let mut list: Vec<ScreenWorkArea> = Vec::new();
        let ptr = &mut list as *mut Vec<ScreenWorkArea> as isize;
        unsafe {
            let _ = EnumDisplayMonitors(HDC::default(), None, Some(proc_cb), LPARAM(ptr));
        }
        if !list.is_empty() {
            return list;
        }
    }

    rustpin_platform::enumerate_monitors()
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m.bounds.width > 0 && m.bounds.height > 0)
        .map(|m| ScreenWorkArea {
            rect: m.bounds,
            scale: m.scale_factor().clamp(1.0, 4.0),
            is_primary: m.is_primary,
        })
        .collect()
}

/// 根据已保存坐标与当前显示器工作区计算设置窗口应放置的左上角物理坐标。
///
/// - 若存在已保存坐标，且窗口顶部拖动区仍与任一显示器有效重叠，则尽量保持原位
///   （仅在标题栏越过工作区顶部时向下收回到可拖动位置）；
/// - 否则按主屏（无主屏时取首屏）工作区居中。
pub(in crate::settings_ui) fn compute_settings_window_pos(
    saved: Option<PhysicalPoint>,
    work_areas: &[ScreenWorkArea],
    logical_w: f32,
    logical_h: f32,
    physical_size_override: Option<(u32, u32)>,
) -> Option<PhysicalPoint> {
    if work_areas.is_empty() {
        return None;
    }
    let primary = work_areas
        .iter()
        .find(|a| a.is_primary)
        .unwrap_or(&work_areas[0]);

    if let Some(pos) = saved {
        if pos.x > MINIMIZED_COORD_GUARD && pos.y > MINIMIZED_COORD_GUARD {
            // 优先用包含左上角（或水平重叠最大）的显示器比例计算校验尺寸。
            let best_area = work_areas
                .iter()
                .find(|a| {
                    pos.x >= a.rect.x
                        && pos.x < a.rect.right()
                        && pos.y >= a.rect.y
                        && pos.y < a.rect.bottom()
                })
                .unwrap_or(primary);
            let (win_w, win_h) = match physical_size_override {
                Some((w, h)) if w > 0 && h > 0 => (w as i32, h as i32),
                _ => (
                    (logical_w * best_area.scale).round() as i32,
                    (logical_h * best_area.scale).round() as i32,
                ),
            };
            let min_visible_x = 120.min(win_w.max(1));
            let min_visible_y = 40.min(win_h.max(1));

            for area in work_areas {
                let overlap_x = (pos.x + win_w).min(area.rect.right()) - pos.x.max(area.rect.x);
                let visible_from_top = pos.y < area.rect.bottom() - min_visible_y;
                let window_reaches_area = pos.y + win_h > area.rect.y + min_visible_y;
                if overlap_x >= min_visible_x && visible_from_top && window_reaches_area {
                    // 若标题栏顶部跑出工作区上沿（例如顶部任务栏），收回到上沿以便用户继续拖动。
                    let clamped_y = pos.y.max(area.rect.y);
                    return Some(PhysicalPoint::new(pos.x, clamped_y));
                }
            }
        }
    }

    let (win_w, win_h) = match physical_size_override {
        Some((w, h)) if w > 0 && h > 0 => (w as i32, h as i32),
        _ => (
            (logical_w * primary.scale).round() as i32,
            (logical_h * primary.scale).round() as i32,
        ),
    };
    let area_w = primary.rect.width as i32;
    let area_h = primary.rect.height as i32;
    let x = primary.rect.x + ((area_w - win_w) / 2).max(0);
    let y = primary.rect.y + ((area_h - win_h) / 2).max(0);
    Some(PhysicalPoint::new(x, y))
}

/// 计算瞬态快捷弹窗在当前鼠标所在屏幕上的最佳物理左上角坐标（贴近鼠标并安全限制在工作区内）。
pub(in crate::settings_ui) fn compute_popup_pos_near_cursor(
    logical_w: f32,
    logical_h: f32,
) -> Option<PhysicalPoint> {
    let areas = query_work_areas();
    if areas.is_empty() {
        return None;
    }
    let cursor = query_cursor_pos();
    let area = cursor
        .and_then(|pt| {
            areas.iter().find(|a| {
                pt.x >= a.rect.x
                    && pt.x < a.rect.right()
                    && pt.y >= a.rect.y
                    && pt.y < a.rect.bottom()
            })
        })
        .or_else(|| areas.iter().find(|a| a.is_primary))
        .unwrap_or(&areas[0]);

    let pw = (logical_w * area.scale).round() as i32;
    let ph = (logical_h * area.scale).round() as i32;
    let margin = (14.0 * area.scale).round() as i32;

    let (raw_x, raw_y) = match cursor {
        Some(pt) => (pt.x - pw / 2, pt.y - (36.0 * area.scale).round() as i32),
        None => (
            area.rect.x + ((area.rect.width as i32 - pw) / 2).max(0),
            area.rect.y + ((area.rect.height as i32 - ph) / 2).max(0),
        ),
    };
    let min_x = area.rect.x + margin;
    let max_x = (area.rect.right() - pw - margin).max(min_x);
    let min_y = area.rect.y + margin;
    let max_y = (area.rect.bottom() - ph - margin).max(min_y);
    Some(PhysicalPoint::new(
        raw_x.clamp(min_x, max_x),
        raw_y.clamp(min_y, max_y),
    ))
}

fn query_cursor_pos() -> Option<PhysicalPoint> {
    #[cfg(target_os = "windows")]
    {
        let mut pt = windows::Win32::Foundation::POINT::default();
        if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) }.is_ok() {
            return Some(PhysicalPoint::new(pt.x, pt.y));
        }
    }
    None
}

/// 将设置窗口移动到恢复位置或主屏工作区居中位置，返回 `(实际设置的坐标, 是否为默认居中回退)`。
pub(in crate::settings_ui) fn apply_settings_window_position(
    win: &SettingsWindow,
    saved: Option<PhysicalPoint>,
    use_current_size: bool,
) -> Option<(PhysicalPoint, bool)> {
    let areas = query_work_areas();
    let size_override = if use_current_size {
        let s = win.window().size();
        (s.width > 0 && s.height > 0).then_some((s.width, s.height))
    } else {
        None
    };
    let pos = compute_settings_window_pos(
        saved,
        &areas,
        SETTINGS_DEFAULT_LOGICAL_W,
        SETTINGS_DEFAULT_LOGICAL_H,
        size_override,
    )?;
    win.window().set_position(slint::WindowPosition::Physical(
        slint::PhysicalPosition::new(pos.x, pos.y),
    ));
    let used_fallback_center = saved.is_none();
    Some((pos, used_fallback_center))
}

/// 判断当前读取到的窗口坐标相对未拖动基线是否可视作有效移动（忽略 2px 以内舍入误差）。
pub(in crate::settings_ui) fn should_skip_pos_save(
    current: PhysicalPoint,
    unchanged_baseline: Option<PhysicalPoint>,
) -> bool {
    let Some(base) = unchanged_baseline else {
        return false;
    };
    (current.x - base.x).abs() <= 2 && (current.y - base.y).abs() <= 2
}

/// 安全读取设置窗口当前左上角物理坐标；最小化、最大化或异常坐标时返回 `None`。
pub(in crate::settings_ui) fn read_settings_window_pos(
    win: &SettingsWindow,
) -> Option<PhysicalPoint> {
    let w = win.window();
    if w.is_minimized() || w.is_maximized() {
        return None;
    }
    #[cfg(target_os = "windows")]
    if let Some(hwnd_raw) = crate::settings_ui::bridge::native_hwnd(w) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsZoomed};
        let hwnd = HWND(hwnd_raw as *mut _);
        unsafe {
            if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
                return None;
            }
        }
    }
    let pos = w.position();
    if pos.x <= MINIMIZED_COORD_GUARD || pos.y <= MINIMIZED_COORD_GUARD {
        return None;
    }
    Some(PhysicalPoint::new(pos.x, pos.y))
}

#[cfg(target_os = "linux")]
pub(in crate::settings_ui) fn open_folder(path: &PathBuf) {
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("xdg-open").arg(path).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;

    fn primary_1080p() -> ScreenWorkArea {
        ScreenWorkArea {
            rect: PhysicalRect::from_ltrb(0, 0, 1920, 1032),
            scale: 1.0,
            is_primary: true,
        }
    }

    #[test]
    fn center_on_primary_work_area_when_no_saved_pos() {
        let areas = [primary_1080p()];
        let pos = compute_settings_window_pos(None, &areas, 940.0, 620.0, None).unwrap();
        assert_eq!(pos, PhysicalPoint::new((1920 - 940) / 2, (1032 - 620) / 2));
    }

    #[test]
    fn center_respects_scale_factor_and_size_override() {
        let areas = [ScreenWorkArea {
            rect: PhysicalRect::from_ltrb(0, 0, 2560, 1392),
            scale: 1.5,
            is_primary: true,
        }];
        let scaled = compute_settings_window_pos(None, &areas, 940.0, 620.0, None).unwrap();
        assert_eq!(
            scaled,
            PhysicalPoint::new((2560 - 1410) / 2, (1392 - 930) / 2)
        );
        let overridden =
            compute_settings_window_pos(None, &areas, 940.0, 620.0, Some((1000, 700))).unwrap();
        assert_eq!(
            overridden,
            PhysicalPoint::new((2560 - 1000) / 2, (1392 - 700) / 2)
        );
    }

    #[test]
    fn restores_valid_saved_position_including_negative_secondary_monitor() {
        let areas = [
            primary_1080p(),
            ScreenWorkArea {
                rect: PhysicalRect::from_ltrb(-1920, 0, 0, 1080),
                scale: 1.0,
                is_primary: false,
            },
        ];
        let saved = PhysicalPoint::new(-1600, 180);
        let pos = compute_settings_window_pos(Some(saved), &areas, 940.0, 620.0, None).unwrap();
        assert_eq!(pos, saved);
    }

    #[test]
    fn falls_back_to_primary_center_when_saved_pos_is_offscreen_or_minimized() {
        let areas = [primary_1080p()];
        let expected = PhysicalPoint::new((1920 - 940) / 2, (1032 - 620) / 2);

        let offscreen = PhysicalPoint::new(3200, 200);
        assert_eq!(
            compute_settings_window_pos(Some(offscreen), &areas, 940.0, 620.0, None),
            Some(expected)
        );

        let minimized = PhysicalPoint::new(-32000, -32000);
        assert_eq!(
            compute_settings_window_pos(Some(minimized), &areas, 940.0, 620.0, None),
            Some(expected)
        );
    }

    #[test]
    fn clamps_titlebar_if_saved_pos_above_work_area_top() {
        let areas = [ScreenWorkArea {
            rect: PhysicalRect::from_ltrb(0, 48, 1920, 1080),
            scale: 1.0,
            is_primary: true,
        }];
        let saved = PhysicalPoint::new(300, 20);
        let pos = compute_settings_window_pos(Some(saved), &areas, 940.0, 620.0, None).unwrap();
        assert_eq!(pos, PhysicalPoint::new(300, 48));
    }

    #[test]
    fn toml_roundtrip_preserves_settings_window_pos_including_negatives() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.settings_window_pos, None);

        cfg.settings_window_pos = Some(PhysicalPoint::new(-1280, 240));
        let toml = cfg.to_toml_string();
        assert!(toml.contains("settings_window_pos = \"-1280,240\""));

        let parsed = AppConfig::from_toml_str(&toml);
        assert_eq!(
            parsed.settings_window_pos,
            Some(PhysicalPoint::new(-1280, 240))
        );
    }

    #[test]
    fn skip_pos_save_ignores_small_rounding_jitter() {
        let base = Some(PhysicalPoint::new(490, 206));
        assert!(should_skip_pos_save(PhysicalPoint::new(491, 205), base));
        assert!(!should_skip_pos_save(PhysicalPoint::new(495, 206), base));
        assert!(!should_skip_pos_save(PhysicalPoint::new(490, 206), None));
    }
}
