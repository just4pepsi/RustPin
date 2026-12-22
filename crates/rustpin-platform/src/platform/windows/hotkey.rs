//! Win32 全局热键注册守卫实现。

use tracing::warn;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN,
};

use crate::error::PlatformError;
use crate::hotkey_parse::{HotKeyModifiers, ParsedHotKey};
use crate::traits::{HotKeyHandle, WindowHandle};

use super::to_hwnd;

fn to_win_modifiers(modifiers: HotKeyModifiers) -> HOT_KEY_MODIFIERS {
    let mut mods = MOD_NOREPEAT.0;
    if modifiers.contains(HotKeyModifiers::CTRL) {
        mods |= MOD_CONTROL.0;
    }
    if modifiers.contains(HotKeyModifiers::ALT) {
        mods |= MOD_ALT.0;
    }
    if modifiers.contains(HotKeyModifiers::SHIFT) {
        mods |= MOD_SHIFT.0;
    }
    if modifiers.contains(HotKeyModifiers::META) {
        mods |= MOD_WIN.0;
    }
    HOT_KEY_MODIFIERS(mods)
}

pub struct WinHotKey {
    hwnd: HWND,
    id: i32,
    label: String,
}

// `HWND` 仅作为操作系统整型句柄 ID 用于注销热键，跨线程传递安全。
unsafe impl Send for WinHotKey {}

impl HotKeyHandle for WinHotKey {
    fn register(
        owner: WindowHandle,
        id: i32,
        parsed: &ParsedHotKey,
    ) -> Result<Self, PlatformError> {
        let hwnd = to_hwnd(owner);
        let mods = to_win_modifiers(parsed.modifiers);
        let result = unsafe { RegisterHotKey(hwnd, id, mods, parsed.vk) };
        if result.is_ok() {
            return Ok(Self {
                hwnd,
                id,
                label: parsed.label.clone(),
            });
        }
        warn!("hotkey {} is occupied", parsed.label);
        Err(PlatformError::HotkeyRegistrationFailed)
    }

    fn id(&self) -> i32 {
        self.id
    }

    fn label(&self) -> &str {
        &self.label
    }
}

impl Drop for WinHotKey {
    fn drop(&mut self) {
        unsafe {
            let _ = UnregisterHotKey(self.hwnd, self.id);
        }
    }
}
