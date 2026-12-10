use tracing::warn;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_F1,
    VK_F3,
};

use crate::error::PlatformError;

pub const HOTKEY_CAPTURE_ID: i32 = 1;
pub const HOTKEY_PIN_ID: i32 = 2;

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

const PIN_CANDIDATES: &[HotKeySpec] = &[
    HotKeySpec {
        id: HOTKEY_PIN_ID,
        modifiers: MOD_NOREPEAT,
        vk: VK_F3.0 as u32,
        label: "F3",
    },
    HotKeySpec {
        id: HOTKEY_PIN_ID,
        modifiers: HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_NOREPEAT.0),
        vk: b'3' as u32,
        label: "Ctrl+3",
    },
    HotKeySpec {
        id: HOTKEY_PIN_ID,
        modifiers: HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_NOREPEAT.0),
        vk: b'P' as u32,
        label: "Alt+P",
    },
];

pub struct HotKeyRegistration {
    hwnd: HWND,
    spec: HotKeySpec,
}

impl HotKeyRegistration {
    pub fn register_default(hwnd: HWND) -> Result<Self, PlatformError> {
        Self::register_from(hwnd, DEFAULT_CANDIDATES)
    }

    pub fn register_pin(hwnd: HWND) -> Result<Self, PlatformError> {
        Self::register_from(hwnd, PIN_CANDIDATES)
    }

    fn register_from(hwnd: HWND, candidates: &[HotKeySpec]) -> Result<Self, PlatformError> {
        for &spec in candidates {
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
