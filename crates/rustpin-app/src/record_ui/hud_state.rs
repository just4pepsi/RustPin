//! 录屏键鼠实时提示的状态机与 Windows 低级全局钩子（`WH_KEYBOARD_LL` / `WH_MOUSE_LL`）。
//!
//! 职责边界：
//! - 通过低级钩子实时捕获瞬时按键与鼠标点击（解决旧版 `WM_TIMER` 轮询大量漏键问题）；
//! - 维护防连发重复状态、单独修饰键轻点识别、连续相同按键折叠计数（`×2`/`×3`）及点击波纹队列；
//! - 提供线程安全的只读快照 [`HudSnapshot`] 供实时屏幕浮窗与后台录屏编码线程共用。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_os = "windows"))]
use std::sync::{Arc, Mutex};
#[cfg(target_os = "windows")]
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use rustpin_core::{PhysicalPoint, PhysicalRect};
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
#[cfg(target_os = "windows")]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL,
    VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
#[cfg(target_os = "windows")]
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSLLHOOKSTRUCT,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_MBUTTONDOWN,
    WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

pub(super) const RIPPLE_LIFETIME_MS: u64 = 480;
pub(super) const KEY_LIFETIME_MS: u64 = 1500;
const KEY_REPEAT_MERGE_MS: u64 = 1100;
const MAX_VISIBLE_KEYS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClickButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone)]
pub(super) struct ClickRipple {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) button: ClickButton,
    pub(super) created: Instant,
}

#[derive(Debug, Clone)]
pub(super) struct KeyBubble {
    pub(super) base_label: String,
    pub(super) count: u32,
    pub(super) updated: Instant,
}

impl KeyBubble {
    pub(super) fn display_text(&self) -> String {
        if self.count > 1 {
            format!("{} ×{}", self.base_label, self.count)
        } else {
            self.base_label.clone()
        }
    }
}

/// 供渲染器消费的一帧不可变 HUD 快照（脱锁渲染，零阻塞钩子与编码线程）。
#[derive(Debug, Clone, Default)]
pub(super) struct HudSnapshot {
    pub(super) ripples: Vec<ClickRipple>,
    pub(super) keys: Vec<KeyBubble>,
}

impl HudSnapshot {
    pub(super) fn is_empty(&self) -> bool {
        self.ripples.is_empty() && self.keys.is_empty()
    }
}

struct InputHudInner {
    rect: PhysicalRect,
    excluded_rects: [PhysicalRect; 2],
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    held_keys: [bool; 256],
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pending_solo_modifier: Option<u16>,
    ripples: Vec<ClickRipple>,
    keys: VecDeque<KeyBubble>,
}

impl InputHudInner {
    fn new(rect: PhysicalRect) -> Self {
        Self {
            rect,
            excluded_rects: [PhysicalRect::default(); 2],
            held_keys: [false; 256],
            pending_solo_modifier: None,
            ripples: Vec::with_capacity(8),
            keys: VecDeque::with_capacity(MAX_VISIBLE_KEYS + 1),
        }
    }

    fn reset(&mut self) {
        self.held_keys = [false; 256];
        self.pending_solo_modifier = None;
        self.ripples.clear();
        self.keys.clear();
    }

    fn prune_expired(&mut self, now: Instant) {
        let ripple_ttl = Duration::from_millis(RIPPLE_LIFETIME_MS);
        let key_ttl = Duration::from_millis(KEY_LIFETIME_MS);
        self.ripples
            .retain(|r| now.saturating_duration_since(r.created) < ripple_ttl);
        while let Some(front) = self.keys.front() {
            if now.saturating_duration_since(front.updated) >= key_ttl {
                self.keys.pop_front();
            } else {
                break;
            }
        }
    }

    fn push_key_label(&mut self, label: String, now: Instant) {
        self.prune_expired(now);
        if let Some(last) = self.keys.back_mut() {
            if last.base_label == label
                && now.saturating_duration_since(last.updated)
                    <= Duration::from_millis(KEY_REPEAT_MERGE_MS)
            {
                last.count = last.count.saturating_add(1);
                last.updated = now;
                return;
            }
        }
        if self.keys.len() >= MAX_VISIBLE_KEYS {
            self.keys.pop_front();
        }
        self.keys.push_back(KeyBubble {
            base_label: label,
            count: 1,
            updated: now,
        });
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn on_key_down(
        &mut self,
        vk: u16,
        ctrl: bool,
        alt: bool,
        shift: bool,
        win: bool,
        now: Instant,
    ) {
        let idx = vk as usize;
        if idx >= self.held_keys.len() {
            return;
        }
        if self.held_keys[idx] {
            // 忽略按住不放产生的系统自动重复事件
            return;
        }
        self.held_keys[idx] = true;

        if is_modifier_vk(vk) {
            // 记录单独轻点修饰键；若期间按下其他主键则取消单修饰输出
            self.pending_solo_modifier = Some(vk);
            return;
        }

        self.pending_solo_modifier = None;
        if let Some(label) = format_key_combo(ctrl, alt, shift, win, vk) {
            self.push_key_label(label, now);
        }
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn on_key_up(&mut self, vk: u16, now: Instant) {
        let idx = vk as usize;
        if idx < self.held_keys.len() {
            self.held_keys[idx] = false;
        }
        if self.pending_solo_modifier == Some(vk) {
            self.pending_solo_modifier = None;
            if let Some(name) = modifier_name(vk) {
                self.push_key_label(name.to_string(), now);
            }
        }
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn on_mouse_click(&mut self, pt: PhysicalPoint, button: ClickButton, now: Instant) {
        if !self.rect.contains(pt) {
            return;
        }
        if self
            .excluded_rects
            .iter()
            .any(|ex| !ex.is_empty() && ex.contains(pt))
        {
            return;
        }
        self.prune_expired(now);
        self.ripples.push(ClickRipple {
            x: (pt.x - self.rect.x) as f32,
            y: (pt.y - self.rect.y) as f32,
            button,
            created: now,
        });
    }
}

/// 线程安全的键鼠 HUD 共享总线，连接低级钩子、实时屏幕浮窗与后台录制线程。
pub(super) struct InputHudShared {
    enabled: AtomicBool,
    inner: Mutex<InputHudInner>,
}

impl InputHudShared {
    pub(super) fn new(rect: PhysicalRect, enabled: bool) -> Arc<Self> {
        Arc::new(Self {
            enabled: AtomicBool::new(enabled),
            inner: Mutex::new(InputHudInner::new(rect)),
        })
    }

    pub(super) fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
        if !enabled {
            self.reset();
        }
    }

    pub(super) fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub(super) fn reset(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.reset();
        }
    }

    /// 更新录屏工具栏与弹层的屏幕矩形，避免点击工具栏按钮误触发录屏区域内的鼠标波纹。
    pub(super) fn set_excluded_rects(&self, bar: PhysicalRect, popup: PhysicalRect) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.excluded_rects = [bar, popup];
        }
    }

    pub(super) fn snapshot(&self, now: Instant) -> HudSnapshot {
        if !self.is_enabled() {
            return HudSnapshot::default();
        }
        let Ok(mut inner) = self.inner.lock() else {
            return HudSnapshot::default();
        };
        inner.prune_expired(now);
        HudSnapshot {
            ripples: inner.ripples.clone(),
            keys: inner.keys.iter().cloned().collect(),
        }
    }

    #[cfg(target_os = "windows")]
    fn modifier_flags(&self, inner: &InputHudInner) -> (bool, bool, bool, bool) {
        unsafe {
            let ctrl = inner.held_keys[VK_LCONTROL.0 as usize]
                || inner.held_keys[VK_RCONTROL.0 as usize]
                || GetAsyncKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = inner.held_keys[VK_LMENU.0 as usize]
                || inner.held_keys[VK_RMENU.0 as usize]
                || GetAsyncKeyState(VK_MENU.0 as i32) < 0;
            let shift = inner.held_keys[VK_LSHIFT.0 as usize]
                || inner.held_keys[VK_RSHIFT.0 as usize]
                || GetAsyncKeyState(VK_SHIFT.0 as i32) < 0;
            let win = inner.held_keys[VK_LWIN.0 as usize]
                || inner.held_keys[VK_RWIN.0 as usize]
                || GetAsyncKeyState(VK_LWIN.0 as i32) < 0
                || GetAsyncKeyState(VK_RWIN.0 as i32) < 0;
            (ctrl, alt, shift, win)
        }
    }
}

#[cfg(target_os = "windows")]
static ACTIVE_HUD_SINK: OnceLock<Mutex<Option<Weak<InputHudShared>>>> = OnceLock::new();

/// RAII 低级键盘 + 鼠标全局钩子守卫（随录屏会话自动安装与卸载）。
#[cfg(target_os = "windows")]
pub(super) struct LowLevelInputHook {
    kbd_hook: HHOOK,
    mouse_hook: HHOOK,
}

#[cfg(target_os = "windows")]
impl LowLevelInputHook {
    pub(super) fn install(shared: &Arc<InputHudShared>) -> Self {
        let slot = ACTIVE_HUD_SINK.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = slot.lock() {
            *guard = Some(Arc::downgrade(shared));
        }

        let kbd_hook =
            unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), None, 0) }
                .unwrap_or_default();
        let mouse_hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse_proc), None, 0) }
            .unwrap_or_default();

        Self {
            kbd_hook,
            mouse_hook,
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for LowLevelInputHook {
    fn drop(&mut self) {
        unsafe {
            if !self.kbd_hook.is_invalid() {
                let _ = UnhookWindowsHookEx(self.kbd_hook);
            }
            if !self.mouse_hook.is_invalid() {
                let _ = UnhookWindowsHookEx(self.mouse_hook);
            }
        }
        if let Some(slot) = ACTIVE_HUD_SINK.get() {
            if let Ok(mut guard) = slot.lock() {
                *guard = None;
            }
        }
    }
}

/// 非 Windows 平台的键鼠全局钩子占位守卫（待接入 macOS `CGEventTap`）。
#[cfg(not(target_os = "windows"))]
pub(super) struct LowLevelInputHook;

#[cfg(not(target_os = "windows"))]
impl LowLevelInputHook {
    pub(super) fn install(_shared: &Arc<InputHudShared>) -> Self {
        Self
    }
}

#[cfg(target_os = "windows")]
fn with_active_hud(f: impl FnOnce(&Arc<InputHudShared>)) {
    let Some(slot) = ACTIVE_HUD_SINK.get() else {
        return;
    };
    let shared = slot
        .try_lock()
        .ok()
        .and_then(|guard| guard.as_ref().and_then(Weak::upgrade));
    if let Some(s) = shared {
        if s.is_enabled() {
            f(&s);
        }
    }
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let msg = wparam.0 as u32;
        if matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP) {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let vk = kb.vkCode as u16;
            with_active_hud(|shared| {
                if let Ok(mut inner) = shared.inner.try_lock() {
                    let now = Instant::now();
                    if matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN) {
                        let (ctrl, alt, shift, win) = shared.modifier_flags(&inner);
                        inner.on_key_down(vk, ctrl, alt, shift, win, now);
                    } else {
                        inner.on_key_up(vk, now);
                    }
                }
            });
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn ll_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let button = match wparam.0 as u32 {
            WM_LBUTTONDOWN => Some(ClickButton::Left),
            WM_RBUTTONDOWN => Some(ClickButton::Right),
            WM_MBUTTONDOWN => Some(ClickButton::Middle),
            _ => None,
        };
        if let Some(btn) = button {
            let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            let pt = PhysicalPoint::new(ms.pt.x, ms.pt.y);
            with_active_hud(|shared| {
                if let Ok(mut inner) = shared.inner.try_lock() {
                    inner.on_mouse_click(pt, btn, Instant::now());
                }
            });
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[inline]
const fn is_modifier_vk(vk: u16) -> bool {
    matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[inline]
const fn modifier_name(vk: u16) -> Option<&'static str> {
    match vk {
        0x10 | 0xA0 | 0xA1 => Some("Shift"),
        0x11 | 0xA2 | 0xA3 => Some("Ctrl"),
        0x12 | 0xA4 | 0xA5 => Some("Alt"),
        0x5B | 0x5C => Some("Win"),
        _ => None,
    }
}

/// 将虚拟键码与修饰键组合格式化为易读按键标签（覆盖字母、数字、F1–F24、小键盘、标点与导航键）。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(super) fn format_key_combo(
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    vk: u16,
) -> Option<String> {
    let key = format_primary_vk(vk)?;
    let mut parts = Vec::with_capacity(5);
    if win {
        parts.push("Win");
    }
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    parts.push(&key);
    Some(parts.join(" + "))
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn format_primary_vk(vk: u16) -> Option<String> {
    let fixed: Option<&'static str> = match vk {
        0x08 => Some("Backspace"),
        0x09 => Some("Tab"),
        0x0D => Some("Enter"),
        0x13 => Some("Pause"),
        0x14 => Some("Caps"),
        0x1B => Some("Esc"),
        0x20 => Some("Space"),
        0x21 => Some("PgUp"),
        0x22 => Some("PgDn"),
        0x23 => Some("End"),
        0x24 => Some("Home"),
        0x25 => Some("←"),
        0x26 => Some("↑"),
        0x27 => Some("→"),
        0x28 => Some("↓"),
        0x2C => Some("PrtSc"),
        0x2D => Some("Ins"),
        0x2E => Some("Del"),
        0x6A => Some("Num*"),
        0x6B => Some("Num+"),
        0x6D => Some("Num-"),
        0x6E => Some("Num."),
        0x6F => Some("Num/"),
        0x90 => Some("NumLock"),
        0x91 => Some("ScrLock"),
        0xBA => Some(";"),
        0xBB => Some("="),
        0xBC => Some(","),
        0xBD => Some("-"),
        0xBE => Some("."),
        0xBF => Some("/"),
        0xC0 => Some("`"),
        0xDB => Some("["),
        0xDC => Some("\\"),
        0xDD => Some("]"),
        0xDE => Some("'"),
        _ => None,
    };
    if let Some(s) = fixed {
        return Some(s.to_string());
    }
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some((vk as u8 as char).to_string()),
        0x60..=0x69 => Some(format!("Num{}", vk - 0x60)),
        0x70..=0x87 => Some(format!("F{}", vk - 0x70 + 1)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_combos_oem_punctuation_and_numpad() {
        assert_eq!(
            format_key_combo(true, false, true, false, b'S' as u16).as_deref(),
            Some("Ctrl + Shift + S")
        );
        assert_eq!(
            format_key_combo(false, false, false, true, b'D' as u16).as_deref(),
            Some("Win + D")
        );
        assert_eq!(
            format_key_combo(false, false, false, false, 0xBF).as_deref(),
            Some("/")
        );
        assert_eq!(
            format_key_combo(false, false, false, false, 0x65).as_deref(),
            Some("Num5")
        );
    }

    #[test]
    fn collapses_repeated_taps_and_supports_solo_modifier() {
        let mut st = InputHudInner::new(PhysicalRect::new(0, 0, 800, 600));
        let t0 = Instant::now();

        // 连续两次敲击 Ctrl + C 合并为 ×2
        st.on_key_down(b'C' as u16, true, false, false, false, t0);
        st.on_key_up(b'C' as u16, t0 + Duration::from_millis(40));
        st.on_key_down(
            b'C' as u16,
            true,
            false,
            false,
            false,
            t0 + Duration::from_millis(120),
        );
        st.on_key_up(b'C' as u16, t0 + Duration::from_millis(160));
        assert_eq!(st.keys.len(), 1);
        assert_eq!(st.keys[0].display_text(), "Ctrl + C ×2");

        // 单独轻点 Win 键松开后输出 Win
        const VK_LWIN_CODE: u16 = 0x5B;
        const VK_LCONTROL_CODE: u16 = 0xA2;
        st.on_key_down(
            VK_LWIN_CODE,
            false,
            false,
            false,
            true,
            t0 + Duration::from_millis(200),
        );
        st.on_key_up(VK_LWIN_CODE, t0 + Duration::from_millis(250));
        assert_eq!(st.keys.len(), 2);
        assert_eq!(st.keys[1].display_text(), "Win");

        // 组合键期间按下修饰键不额外输出单修饰气泡
        st.on_key_down(
            VK_LCONTROL_CODE,
            true,
            false,
            false,
            false,
            t0 + Duration::from_millis(300),
        );
        st.on_key_down(
            b'V' as u16,
            true,
            false,
            false,
            false,
            t0 + Duration::from_millis(320),
        );
        st.on_key_up(b'V' as u16, t0 + Duration::from_millis(350));
        st.on_key_up(VK_LCONTROL_CODE, t0 + Duration::from_millis(380));
        assert_eq!(st.keys.len(), 3);
        assert_eq!(st.keys[2].display_text(), "Ctrl + V");
    }

    #[test]
    fn filters_mouse_clicks_outside_rect_or_inside_excluded_toolbar() {
        let mut st = InputHudInner::new(PhysicalRect::new(100, 100, 400, 300));
        st.excluded_rects[0] = PhysicalRect::new(120, 120, 200, 40);
        let now = Instant::now();

        st.on_mouse_click(PhysicalPoint::new(50, 50), ClickButton::Left, now);
        st.on_mouse_click(PhysicalPoint::new(150, 135), ClickButton::Left, now);
        assert!(st.ripples.is_empty());

        st.on_mouse_click(PhysicalPoint::new(260, 240), ClickButton::Right, now);
        assert_eq!(st.ripples.len(), 1);
        assert_eq!(st.ripples[0].button, ClickButton::Right);
        assert_eq!(st.ripples[0].x, 160.0);
        assert_eq!(st.ripples[0].y, 140.0);
    }
}
