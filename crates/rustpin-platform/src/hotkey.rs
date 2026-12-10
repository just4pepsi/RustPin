use tracing::warn;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_F1,
};

use crate::error::PlatformError;

#[derive(Debug, Clone, Copy)]
pub struct HotKeySpec {
    pub id: i32,
    pub modifiers: HOT_KEY_MODIFIERS,
    pub vk: u32,
    pub label: &'static str,
}

/// 按优先级依次尝试注册默认全局热键，冲突时自动回退。
const DEFAULT_CANDIDATES: &[HotKeySpec] = &[
    HotKeySpec {
        id: 1,
        modifiers: MOD_NOREPEAT,
        vk: VK_F1.0 as u32,
        label: "F1",
    },
    HotKeySpec {
        id: 1,
        modifiers: HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_NOREPEAT.0),
        vk: b'1' as u32,
        label: "Ctrl+1",
    },
    HotKeySpec {
        id: 1,
        modifiers: HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_NOREPEAT.0),
        vk: b'A' as u32,
        label: "Alt+A",
    },
];

pub struct HotKeyRegistration {
    hwnd: HWND,
    spec: HotKeySpec,
}

impl HotKeyRegistration {
    pub fn register_default(hwnd: HWND) -> Result<Self, PlatformError> {
        for &spec in DEFAULT_CANDIDATES {
            let result = unsafe { RegisterHotKey(hwnd, spec.id, spec.modifiers, spec.vk) };
            if result.is_ok() {
                return Ok(Self { hwnd, spec });
            }
            warn!("hotkey {} is occupied, trying fallback", spec.label);
        }
        Err(PlatformError::HotkeyRegistrationFailed)
    }

    pub const fn id(&self) -> i32 {
        self.spec.id
    }

    pub const fn label(&self) -> &'static str {
        self.spec.label
    }
}

impl Drop for HotKeyRegistration {
    fn drop(&mut self) {
        unsafe {
            let _ = UnregisterHotKey(self.hwnd, self.spec.id);
        }
    }
}
