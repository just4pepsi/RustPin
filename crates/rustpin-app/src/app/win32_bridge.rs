//! 平台极薄消息桥接窗口（Windows 用于承载 `RegisterHotKey` 与托盘通知句柄，
//! 回调内仅向 `controller_bus` 入队，杜绝嵌套消息循环重入）。

#[cfg(target_os = "windows")]
mod imp {
    use rustpin_capture::capture_desktop;
    use rustpin_platform::{
        enumerate_monitors, PlatformError, WindowHandle, HOTKEY_CAPTURE_ID, HOTKEY_FULLSCREEN_ID,
        HOTKEY_QUICK_COPY_ID, HOTKEY_RECORD_ID, WM_TRAY_ICON,
    };
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, EndMenu, RegisterClassW,
        WM_CLIPBOARDUPDATE, WM_COMMAND, WM_HOTKEY, WM_LBUTTONUP, WM_POWERBROADCAST, WM_RBUTTONUP,
        WM_SETTINGCHANGE, WM_TIMECHANGE, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
    };

    use crate::app_events;
    use crate::controller_bus::{self, ControllerMsg};

    pub struct PlatformBridgeWindow {
        hwnd: HWND,
    }

    impl PlatformBridgeWindow {
        pub fn create() -> Result<Self, PlatformError> {
            let hinstance = unsafe { GetModuleHandleW(None)? };
            let class_name = w!("RustPin.ControllerWindow");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(bridge_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            unsafe {
                RegisterClassW(&wc);
            }
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    class_name,
                    w!("RustPin"),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    hinstance,
                    None,
                )?
            };
            Ok(Self { hwnd })
        }

        pub fn handle(&self) -> WindowHandle {
            WindowHandle::new(self.hwnd.0 as isize)
        }
    }

    impl Drop for PlatformBridgeWindow {
        fn drop(&mut self) {
            if !self.hwnd.0.is_null() {
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }

    unsafe extern "system" fn bridge_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_HOTKEY => {
                let id = wparam.0 as i32;
                let needs_snapshot = matches!(
                    id,
                    HOTKEY_CAPTURE_ID
                        | HOTKEY_QUICK_COPY_ID
                        | HOTKEY_FULLSCREEN_ID
                        | HOTKEY_RECORD_ID
                );
                if crate::app::dispatch::is_tray_menu_open() {
                    if needs_snapshot && !crate::settings_ui::is_recording_hotkey() {
                        // 趁托盘右键菜单仍显示在屏幕上先截取桌面快照，再关闭菜单唤醒主事件循环，
                        // 使 F1 / F4 等快捷键可以直接截下托盘菜单本身。
                        if let Ok(monitors) = enumerate_monitors() {
                            if !monitors.is_empty() {
                                if let Ok(snapshot) = capture_desktop(&monitors) {
                                    controller_bus::send(
                                        ControllerMsg::HotkeyPressedWithSnapshot {
                                            id,
                                            monitors,
                                            snapshot,
                                        },
                                    );
                                    let _ = EndMenu();
                                    return LRESULT(0);
                                }
                            }
                        }
                    }
                    let _ = EndMenu();
                }
                controller_bus::send(ControllerMsg::HotkeyPressed(id));
                LRESULT(0)
            }
            WM_TRAY_ICON => {
                match lparam.0 as u32 {
                    WM_LBUTTONUP => controller_bus::send(ControllerMsg::TrayLeftClick),
                    WM_RBUTTONUP => controller_bus::send(ControllerMsg::TrayRightClick),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let cmd = wparam.0 & 0xFFFF;
                if let Some(event) = app_events::tray_command_to_event(cmd) {
                    controller_bus::send(ControllerMsg::AppEvent(event));
                }
                LRESULT(0)
            }
            WM_CLIPBOARDUPDATE => {
                controller_bus::send(ControllerMsg::ClipboardUpdated);
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                controller_bus::send(ControllerMsg::SystemThemeChanged);
                LRESULT(0)
            }
            WM_TIMECHANGE | WM_POWERBROADCAST => {
                if msg == WM_TIMECHANGE || matches!(wparam.0, 7 | 18) {
                    controller_bus::send(ControllerMsg::SystemTimeOrPowerChanged);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use rustpin_platform::{PlatformError, WindowHandle};

    pub struct PlatformBridgeWindow;

    impl PlatformBridgeWindow {
        pub fn create() -> Result<Self, PlatformError> {
            Ok(Self)
        }

        pub fn handle(&self) -> WindowHandle {
            WindowHandle::NONE
        }
    }
}

pub(super) use imp::PlatformBridgeWindow;
