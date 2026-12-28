use std::mem::size_of;
use std::ptr::null_mut;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HDC,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_NOSOUND, NIIF_USER, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    GetSystemMetrics, LoadImageW, PostMessageW, SetForegroundWindow, TrackPopupMenu, HICON,
    ICONINFO, IMAGE_ICON, LR_DEFAULTCOLOR, MF_POPUP, MF_SEPARATOR, MF_STRING, SM_CXSMICON,
    SM_CYSMICON, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_NULL, WM_USER,
};

use crate::error::PlatformError;
use crate::traits::{TrayHandle, TrayMenuState, WindowHandle};

use super::to_hwnd;

pub const WM_TRAY_ICON: u32 = WM_USER + 101;
pub const CMD_CAPTURE: usize = 1001;
pub const CMD_EXIT: usize = 1002;
pub const CMD_PIN_CLIPBOARD: usize = 1003;
pub const CMD_RESTORE_PIN: usize = 1004;
pub const CMD_HISTORY: usize = 1006;
pub const CMD_SETTINGS: usize = 1007;
pub const CMD_TOGGLE_PINS: usize = 1008;
pub const CMD_UPDATE: usize = 1009;
pub const CMD_IGNORE_UPDATE: usize = 1010;
pub const CMD_DISABLE_UPDATE_NOTIFY: usize = 1011;
pub const CMD_DELAYED_CAPTURE_BASE: usize = 1012;
pub const CAPTURE_DELAY_SECONDS: [u32; 3] = [3, 5, 10];
pub const CMD_FULLSCREEN_CAPTURE: usize = 1015;
pub const CMD_RECORD_SCREEN: usize = 1016;
pub const CMD_DEMO_CANVAS: usize = 1017;
pub const CMD_IMAGE_EDITOR: usize = 1018;
pub const CMD_OPEN_SAVE_DIR: usize = 1019;
pub const CMD_QUICK_COPY_CAPTURE: usize = 1020;
pub const CMD_RECENT_COLOR_BASE: usize = 1100;

pub struct TrayIcon {
    hwnd: HWND,
    id: u32,
    icon: HICON,
}

impl TrayHandle for TrayIcon {
    fn create(owner: WindowHandle, tooltip: &str) -> Result<Self, PlatformError> {
        let hwnd = to_hwnd(owner);
        let icon = create_app_icon()?;
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: icon,
            ..Default::default()
        };

        for (dst, src) in nid.szTip.iter_mut().zip(tooltip.encode_utf16()) {
            *dst = src;
        }

        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid).as_bool() };
        if !ok {
            unsafe {
                let _ = DestroyIcon(icon);
            }
            return Err(PlatformError::Win32(windows::core::Error::from_win32()));
        }

        Ok(Self { hwnd, id: 1, icon })
    }

    fn update_tooltip(&self, tooltip: &str) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.id,
            uFlags: NIF_TIP,
            ..Default::default()
        };
        for (dst, src) in nid.szTip.iter_mut().zip(tooltip.encode_utf16()) {
            *dst = src;
        }
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn set_icon_rgba(&mut self, width: u32, height: u32, rgba: Option<&[u8]>) -> bool {
        let next_icon = match rgba {
            Some(pixels) => match create_hicon_from_rgba(width, height, pixels) {
                Some(h) => h,
                None => return false,
            },
            None => match create_app_icon() {
                Ok(h) => h,
                Err(_) => return false,
            },
        };
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.id,
            uFlags: NIF_ICON,
            hIcon: next_icon,
            ..Default::default()
        };
        let ok = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() };
        if ok {
            let old = std::mem::replace(&mut self.icon, next_icon);
            unsafe {
                let _ = DestroyIcon(old);
            }
        } else {
            unsafe {
                let _ = DestroyIcon(next_icon);
            }
        }
        ok
    }

    fn show_notification(&self, title: &str, message: &str) -> bool {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.id,
            uFlags: NIF_INFO,
            dwInfoFlags: NIIF_USER | NIIF_NOSOUND,
            hBalloonIcon: self.icon,
            ..Default::default()
        };
        let title_limit = nid.szInfoTitle.len() - 1;
        let message_limit = nid.szInfo.len() - 1;
        for (dst, src) in nid.szInfoTitle[..title_limit]
            .iter_mut()
            .zip(title.encode_utf16())
        {
            *dst = src;
        }
        for (dst, src) in nid.szInfo[..message_limit]
            .iter_mut()
            .zip(message.encode_utf16())
        {
            *dst = src;
        }
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() }
    }

    fn show_context_menu(owner: WindowHandle, state: &TrayMenuState<'_>) {
        let hwnd = to_hwnd(owner);
        let capture_hotkey = state.capture_hotkey;
        let quick_copy_hotkey = state.quick_copy_hotkey;
        let record_hotkey = state.record_hotkey;
        let toggle_pins_hotkey = state.toggle_pins_hotkey;
        let pins_hidden = state.pins_hidden;
        let available_update = state.available_update;
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };

            if let Some(tag) = available_update {
                if let Ok(update_menu) = CreatePopupMenu() {
                    let goto_label: Vec<u16> = "前往更新页面...\0".encode_utf16().collect();
                    let ignore_label: Vec<u16> = "暂不提醒此版本\0".encode_utf16().collect();
                    let disable_label: Vec<u16> = "关闭自动更新提醒\0".encode_utf16().collect();
                    let _ = AppendMenuW(
                        update_menu,
                        MF_STRING,
                        CMD_UPDATE,
                        PCWSTR(goto_label.as_ptr()),
                    );
                    let _ = AppendMenuW(update_menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(
                        update_menu,
                        MF_STRING,
                        CMD_IGNORE_UPDATE,
                        PCWSTR(ignore_label.as_ptr()),
                    );
                    let _ = AppendMenuW(
                        update_menu,
                        MF_STRING,
                        CMD_DISABLE_UPDATE_NOTIFY,
                        PCWSTR(disable_label.as_ptr()),
                    );
                    let sub_label: Vec<u16> = format!("● 新版本 {tag}\0").encode_utf16().collect();
                    let _ = AppendMenuW(
                        menu,
                        MF_POPUP,
                        update_menu.0 as usize,
                        PCWSTR(sub_label.as_ptr()),
                    );
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                }
            }

            // 托盘菜单仅展示主快捷键并用 `\t` 右对齐，避免附加快捷键或括号把菜单拉得过宽。
            let primary_capture = capture_hotkey
                .split(" / ")
                .next()
                .unwrap_or(capture_hotkey)
                .split(" (+")
                .next()
                .unwrap_or(capture_hotkey)
                .trim();
            let capture_label: Vec<u16> =
                if primary_capture.is_empty() || primary_capture == "未绑定" {
                    "截图\0".to_string()
                } else {
                    format!("截图\t{primary_capture}\0")
                }
                .encode_utf16()
                .collect();
            let quick_copy_label: Vec<u16> = match quick_copy_hotkey {
                Some(k) if !k.trim().is_empty() => format!("截图并复制\t{k}\0"),
                _ => "截图并复制\0".to_string(),
            }
            .encode_utf16()
            .collect();
            let fullscreen_label: Vec<u16> = "截取全屏\0".encode_utf16().collect();
            let record_label: Vec<u16> = match record_hotkey {
                Some(k) if !k.trim().is_empty() => format!("屏幕录制\t{k}\0"),
                _ => "屏幕录制\0".to_string(),
            }
            .encode_utf16()
            .collect();
            let demo_label: Vec<u16> = "演示画布\0".encode_utf16().collect();
            let editor_label: Vec<u16> = "图片编辑\0".encode_utf16().collect();
            let toggle_title = if pins_hidden {
                "显示贴图"
            } else {
                "隐藏贴图"
            };
            let toggle_label: Vec<u16> = match toggle_pins_hotkey {
                Some(k) if !k.trim().is_empty() => format!("{toggle_title}\t{k}\0"),
                _ => format!("{toggle_title}\0"),
            }
            .encode_utf16()
            .collect();
            let history_label: Vec<u16> = "历史记录\0".encode_utf16().collect();
            let open_dir_label: Vec<u16> = "打开目录\0".encode_utf16().collect();
            let settings_label: Vec<u16> = if available_update.is_some() {
                "设置中心 ●\0"
            } else {
                "设置中心\0"
            }
            .encode_utf16()
            .collect();
            let exit_label: Vec<u16> = "退出\0".encode_utf16().collect();

            let _ = AppendMenuW(menu, MF_STRING, CMD_CAPTURE, PCWSTR(capture_label.as_ptr()));
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_QUICK_COPY_CAPTURE,
                PCWSTR(quick_copy_label.as_ptr()),
            );
            if let Ok(delay_menu) = CreatePopupMenu() {
                for (index, seconds) in CAPTURE_DELAY_SECONDS.iter().enumerate() {
                    let label = HSTRING::from(format!("{seconds} 秒"));
                    let _ = AppendMenuW(
                        delay_menu,
                        MF_STRING,
                        CMD_DELAYED_CAPTURE_BASE + index,
                        &label,
                    );
                }
                if AppendMenuW(menu, MF_POPUP, delay_menu.0 as usize, w!("延迟截图")).is_err() {
                    let _ = DestroyMenu(delay_menu);
                }
            }
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_FULLSCREEN_CAPTURE,
                PCWSTR(fullscreen_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_RECORD_SCREEN,
                PCWSTR(record_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_DEMO_CANVAS,
                PCWSTR(demo_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_IMAGE_EDITOR,
                PCWSTR(editor_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_TOGGLE_PINS,
                PCWSTR(toggle_label.as_ptr()),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_HISTORY, PCWSTR(history_label.as_ptr()));
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_OPEN_SAVE_DIR,
                PCWSTR(open_dir_label.as_ptr()),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_SETTINGS,
                PCWSTR(settings_label.as_ptr()),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, PCWSTR(exit_label.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);

            // Win32 规范要求先置前再弹出菜单，并在结束后投递 WM_NULL，否则点击菜单外区域无法自动关闭。
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                0,
                hwnd,
                None,
            );
            let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.id,
            ..Default::default()
        };
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            let _ = DestroyIcon(self.icon);
        }
    }
}

/// 优先从可执行文件内嵌资源（ID=1）按当前系统托盘 DPI 尺寸加载图标；
/// 若资源缺失（例如单元测试环境）则无缝回退至程序化绘制的 32x32 图标。
fn create_app_icon() -> Result<HICON, PlatformError> {
    if let Some(icon) = load_embedded_tray_icon() {
        return Ok(icon);
    }
    create_fallback_icon()
}

fn load_embedded_tray_icon() -> Option<HICON> {
    const APP_ICON_RES_ID: usize = 1;
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let cx = GetSystemMetrics(SM_CXSMICON).max(16);
        let cy = GetSystemMetrics(SM_CYSMICON).max(16);
        let handle = LoadImageW(
            Some(&hinst),
            PCWSTR(APP_ICON_RES_ID as *const u16),
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR,
        )
        .ok()?;
        if handle.is_invalid() {
            return None;
        }
        Some(HICON(handle.0))
    }
}

/// 从直通 RGBA8 像素构造 Windows `HICON`（用于运行时动态更换系统托盘图标）。
fn create_hicon_from_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<HICON> {
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if width == 0 || height == 0 || rgba.len() < expected {
        return None;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits = null_mut();
        let color_bmp =
            CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, expected);
        for (src_px, dst_px) in rgba[..expected]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst.as_chunks_mut::<4>().0.iter_mut())
        {
            dst_px[0] = src_px[2];
            dst_px[1] = src_px[1];
            dst_px[2] = src_px[0];
            dst_px[3] = src_px[3];
        }
        let mask_bmp = CreateBitmap(width as i32, height as i32, 1, 1, None);
        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&icon_info).ok();
        let _ = DeleteObject(color_bmp);
        let _ = DeleteObject(mask_bmp);
        icon
    }
}

/// 程序化绘制 32x32 ARGB 兜底托盘图标。
fn create_fallback_icon() -> Result<HICON, PlatformError> {
    const SIZE: i32 = 32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let mut bits = null_mut();
        let color_bmp = CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (SIZE * SIZE * 4) as usize);
        render_tray_emblem(pixels, SIZE as usize);

        let mask_bmp = CreateBitmap(SIZE, SIZE, 1, 1, None);
        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&icon_info);
        let _ = DeleteObject(color_bmp);
        let _ = DeleteObject(mask_bmp);
        Ok(icon?)
    }
}

fn render_tray_emblem(bgra: &mut [u8], size: usize) {
    let c = (size as f32 - 1.0) * 0.5;
    let half = size as f32 * 0.44;
    let radius = 6.0f32;

    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 - c).abs();
            let dy = (y as f32 - c).abs();
            let qx = (dx - (half - radius)).max(0.0);
            let qy = (dy - (half - radius)).max(0.0);
            let dist = (qx * qx + qy * qy).sqrt() - radius;

            let idx = (y * size + x) * 4;
            if dist > 0.5 {
                continue;
            }

            let alpha = ((0.5 - dist).clamp(0.0, 1.0) * 255.0) as u8;
            let in_crosshair = (dx <= 1.2 && (3.2..=9.0).contains(&dy))
                || (dy <= 1.2 && (3.2..=9.0).contains(&dx))
                || (dx * dx + dy * dy <= 2.3 * 2.3);

            let (r, g, b) = if in_crosshair {
                (255u8, 255u8, 255u8)
            } else {
                (0x1Au8, 0x9Bu8, 0xFFu8)
            };

            bgra[idx] = b;
            bgra[idx + 1] = g;
            bgra[idx + 2] = r;
            bgra[idx + 3] = alpha;
        }
    }
}
