//! macOS 全局热键注册守卫（基于 `global-hotkey` / Carbon `RegisterEventHotKey`）。

use std::sync::{Mutex, OnceLock};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::GlobalHotKeyManager;
use tracing::warn;

use crate::error::PlatformError;
use crate::hotkey_parse::{HotKeyModifiers, ParsedHotKey};
use crate::traits::{HotKeyHandle, WindowHandle};

static MANAGER: OnceLock<Mutex<Option<GlobalHotKeyManager>>> = OnceLock::new();

fn with_manager<R>(
    f: impl FnOnce(&GlobalHotKeyManager) -> Result<R, PlatformError>,
) -> Result<R, PlatformError> {
    let cell = MANAGER.get_or_init(|| Mutex::new(GlobalHotKeyManager::new().ok()));
    let guard = cell
        .lock()
        .map_err(|_| PlatformError::Native("hotkey manager lock poisoned".into()))?;
    let Some(mgr) = guard.as_ref() else {
        return Err(PlatformError::Native(
            "failed to initialize macOS global hotkey manager".into(),
        ));
    };
    f(mgr)
}

pub struct MacosHotKey {
    hotkey: HotKey,
    id: i32,
    label: String,
}

unsafe impl Send for MacosHotKey {}

impl HotKeyHandle for MacosHotKey {
    fn register(
        _owner: WindowHandle,
        id: i32,
        parsed: &ParsedHotKey,
    ) -> Result<Self, PlatformError> {
        let Some(code) = vk_to_code(parsed.vk) else {
            warn!(
                "unsupported key code 0x{:X} for macOS hotkey {}",
                parsed.vk, parsed.label
            );
            return Err(PlatformError::HotkeyRegistrationFailed);
        };
        let mods = to_modifiers(parsed.modifiers);
        let hotkey = HotKey::new(mods, code);
        with_manager(|mgr| {
            mgr.register(hotkey).map_err(|err| {
                warn!("failed to register macOS hotkey {}: {err}", parsed.label);
                PlatformError::HotkeyRegistrationFailed
            })
        })?;
        Ok(Self {
            hotkey,
            id,
            label: parsed.label.clone(),
        })
    }

    fn id(&self) -> i32 {
        self.id
    }

    fn label(&self) -> &str {
        &self.label
    }
}

impl Drop for MacosHotKey {
    fn drop(&mut self) {
        let _ = with_manager(|mgr| {
            let _ = mgr.unregister(self.hotkey);
            Ok(())
        });
    }
}

fn to_modifiers(modifiers: HotKeyModifiers) -> Option<Modifiers> {
    let mut out = Modifiers::empty();
    if modifiers.contains(HotKeyModifiers::CTRL) {
        out |= Modifiers::CONTROL;
    }
    if modifiers.contains(HotKeyModifiers::ALT) {
        out |= Modifiers::ALT;
    }
    if modifiers.contains(HotKeyModifiers::SHIFT) {
        out |= Modifiers::SHIFT;
    }
    if modifiers.contains(HotKeyModifiers::META) {
        out |= Modifiers::SUPER;
    }
    (!out.is_empty()).then_some(out)
}

fn vk_to_code(vk: u32) -> Option<Code> {
    Some(match vk {
        0x41 => Code::KeyA,
        0x42 => Code::KeyB,
        0x43 => Code::KeyC,
        0x44 => Code::KeyD,
        0x45 => Code::KeyE,
        0x46 => Code::KeyF,
        0x47 => Code::KeyG,
        0x48 => Code::KeyH,
        0x49 => Code::KeyI,
        0x4A => Code::KeyJ,
        0x4B => Code::KeyK,
        0x4C => Code::KeyL,
        0x4D => Code::KeyM,
        0x4E => Code::KeyN,
        0x4F => Code::KeyO,
        0x50 => Code::KeyP,
        0x51 => Code::KeyQ,
        0x52 => Code::KeyR,
        0x53 => Code::KeyS,
        0x54 => Code::KeyT,
        0x55 => Code::KeyU,
        0x56 => Code::KeyV,
        0x57 => Code::KeyW,
        0x58 => Code::KeyX,
        0x59 => Code::KeyY,
        0x5A => Code::KeyZ,
        0x30 => Code::Digit0,
        0x31 => Code::Digit1,
        0x32 => Code::Digit2,
        0x33 => Code::Digit3,
        0x34 => Code::Digit4,
        0x35 => Code::Digit5,
        0x36 => Code::Digit6,
        0x37 => Code::Digit7,
        0x38 => Code::Digit8,
        0x39 => Code::Digit9,
        0x70 => Code::F1,
        0x71 => Code::F2,
        0x72 => Code::F3,
        0x73 => Code::F4,
        0x74 => Code::F5,
        0x75 => Code::F6,
        0x76 => Code::F7,
        0x77 => Code::F8,
        0x78 => Code::F9,
        0x79 => Code::F10,
        0x7A => Code::F11,
        0x7B => Code::F12,
        0x7C => Code::F13,
        0x7D => Code::F14,
        0x7E => Code::F15,
        0x7F => Code::F16,
        0x80 => Code::F17,
        0x81 => Code::F18,
        0x82 => Code::F19,
        0x83 => Code::F20,
        0x84 => Code::F21,
        0x85 => Code::F22,
        0x86 => Code::F23,
        0x87 => Code::F24,
        0x2C => Code::PrintScreen,
        0x2D => Code::Insert,
        0x2E => Code::Delete,
        0x13 => Code::Pause,
        0x91 => Code::ScrollLock,
        0x24 => Code::Home,
        0x23 => Code::End,
        0x21 => Code::PageUp,
        0x22 => Code::PageDown,
        0x20 => Code::Space,
        0x09 => Code::Tab,
        0x26 => Code::ArrowUp,
        0x28 => Code::ArrowDown,
        0x25 => Code::ArrowLeft,
        0x27 => Code::ArrowRight,
        0x60 => Code::Numpad0,
        0x61 => Code::Numpad1,
        0x62 => Code::Numpad2,
        0x63 => Code::Numpad3,
        0x64 => Code::Numpad4,
        0x65 => Code::Numpad5,
        0x66 => Code::Numpad6,
        0x67 => Code::Numpad7,
        0x68 => Code::Numpad8,
        0x69 => Code::Numpad9,
        0x6A => Code::NumpadMultiply,
        0x6B => Code::NumpadAdd,
        0x6D => Code::NumpadSubtract,
        0x6E => Code::NumpadDecimal,
        0x6F => Code::NumpadDivide,
        0xBC => Code::Comma,
        0xBE => Code::Period,
        0xBD => Code::Minus,
        0xBB => Code::Equal,
        0xDB => Code::BracketLeft,
        0xDD => Code::BracketRight,
        0xBA => Code::Semicolon,
        0xDE => Code::Quote,
        0xC0 => Code::Backquote,
        0xBF => Code::Slash,
        0xDC => Code::Backslash,
        _ => return None,
    })
}
