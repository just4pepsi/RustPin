use std::mem::size_of;

use rustpin_core::{MonitorInfo, PhysicalRect};
use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

use crate::error::PlatformError;

pub fn enumerate_monitors() -> Result<Vec<MonitorInfo>, PlatformError> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    let ptr = &mut monitors as *mut Vec<MonitorInfo> as isize;

    unsafe {
        EnumDisplayMonitors(HDC::default(), None, Some(monitor_enum_proc), LPARAM(ptr)).ok()?;
    }

    monitors.sort_by_key(|m| (!m.is_primary, m.bounds.x, m.bounds.y));
    for (idx, monitor) in monitors.iter_mut().enumerate() {
        monitor.id = idx;
    }

    Ok(monitors)
}

unsafe extern "system" fn monitor_enum_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _clip: *mut RECT,
    data: LPARAM,
) -> BOOL {
    let monitors = &mut *(data.0 as *mut Vec<MonitorInfo>);

    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if !GetMonitorInfoW(
        hmonitor,
        &mut info as *mut MONITORINFOEXW as *mut MONITORINFO,
    )
    .as_bool()
    {
        return BOOL(1);
    }

    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    let _ = GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);

    let r = info.monitorInfo.rcMonitor;
    let name_len = info
        .szDevice
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.szDevice.len());
    let name = String::from_utf16_lossy(&info.szDevice[..name_len]);

    monitors.push(MonitorInfo {
        id: 0,
        name,
        bounds: PhysicalRect::from_ltrb(r.left, r.top, r.right, r.bottom),
        dpi: dpi_x.max(96),
        is_primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
    });

    BOOL(1)
}
