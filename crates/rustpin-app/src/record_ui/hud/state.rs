//! 录屏键鼠实时提示的状态机与 Windows 异步 Raw Input 后台监听线程。
//!
//! 职责边界：
//! - 使用独立后台消息窗口线程 + `RegisterRawInputDevices(RIDEV_INPUTSINK)` 异步接收全局按键与鼠标点击；
//!   彻底取代旧版主线程 `WH_MOUSE_LL`/`WH_KEYBOARD_LL` 低级钩子，从内核层面杜绝 1000Hz 高回报率鼠标
//!   移动卡顿与 UI 阻塞导致的系统指针冻结；
//! - 维护防连发重复状态、单独修饰键轻点识别、连续相同按键折叠计数（`×2`/`×3`）及点击波纹队列；
//! - 通过无锁原子标志 `has_active` 让空闲帧零锁跳过，提供线程安全的只读快照 [`HudSnapshot`]
//!   供实时屏幕浮窗与后台录屏编码线程共用。

use std::collections::VecDeque;
#[cfg(target_os = "windows")]
use std::sync::atomic::AtomicIsize;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "windows")]
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
#[cfg(target_os = "windows")]
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustpin_core::{PhysicalPoint, PhysicalRect};

pub(in crate::record_ui) const RIPPLE_LIFETIME_MS: u64 = 480;
pub(in crate::record_ui) const KEY_LIFETIME_MS: u64 = 1500;
const KEY_REPEAT_MERGE_MS: u64 = 1100;
const MAX_VISIBLE_KEYS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::record_ui) enum ClickButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone)]
pub(in crate::record_ui) struct ClickRipple {
    pub(in crate::record_ui) x: f32,
    pub(in crate::record_ui) y: f32,
    pub(in crate::record_ui) button: ClickButton,
    pub(in crate::record_ui) created: Instant,
}

#[derive(Debug, Clone)]
pub(in crate::record_ui) struct KeyBubble {
    pub(in crate::record_ui) base_label: String,
    pub(in crate::record_ui) count: u32,
    pub(in crate::record_ui) updated: Instant,
}

impl KeyBubble {
    pub(in crate::record_ui) fn display_text(&self) -> String {
        if self.count > 1 {
            format!("{} ×{}", self.base_label, self.count)
        } else {
            self.base_label.clone()
        }
    }
}

/// 供渲染器消费的一帧不可变 HUD 快照（脱锁渲染，零阻塞输入与编码线程）。
#[derive(Debug, Clone, Default)]
pub(in crate::record_ui) struct HudSnapshot {
    pub(in crate::record_ui) ripples: Vec<ClickRipple>,
    pub(in crate::record_ui) keys: Vec<KeyBubble>,
}

impl HudSnapshot {
    pub(in crate::record_ui) fn is_empty(&self) -> bool {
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

    fn is_empty(&self) -> bool {
        self.ripples.is_empty() && self.keys.is_empty()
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
    ) -> bool {
        let idx = vk as usize;
        if idx >= self.held_keys.len() {
            return false;
        }
        if self.held_keys[idx] {
            // 忽略按住不放产生的系统自动重复事件
            return false;
        }
        self.held_keys[idx] = true;

        if is_modifier_vk(vk) {
            // 记录单独轻点修饰键；若期间按下其他主键则取消单修饰输出
            self.pending_solo_modifier = Some(vk);
            return false;
        }

        self.pending_solo_modifier = None;
        if let Some(label) = format_key_combo(ctrl, alt, shift, win, vk) {
            self.push_key_label(label, now);
            return true;
        }
        false
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn on_key_up(&mut self, vk: u16, now: Instant) -> bool {
        let idx = vk as usize;
        if idx < self.held_keys.len() {
            self.held_keys[idx] = false;
        }
        if self.pending_solo_modifier == Some(vk) {
            self.pending_solo_modifier = None;
            if let Some(name) = modifier_name(vk) {
                self.push_key_label(name.to_string(), now);
                return true;
            }
        }
        false
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn on_mouse_click(&mut self, pt: PhysicalPoint, button: ClickButton, now: Instant) -> bool {
        if !self.rect.contains(pt) {
            return false;
        }
        if self
            .excluded_rects
            .iter()
            .any(|ex| !ex.is_empty() && ex.contains(pt))
        {
            return false;
        }
        self.prune_expired(now);
        self.ripples.push(ClickRipple {
            x: (pt.x - self.rect.x) as f32,
            y: (pt.y - self.rect.y) as f32,
            button,
            created: now,
        });
        true
    }
}

/// 线程安全的键鼠 HUD 共享总线，连接异步 Raw Input 监听线程、实时屏幕浮窗与后台录制线程。
pub(in crate::record_ui) struct InputHudShared {
    enabled: AtomicBool,
    has_active: AtomicBool,
    inner: Mutex<InputHudInner>,
}

impl InputHudShared {
    pub(in crate::record_ui) fn new(rect: PhysicalRect, enabled: bool) -> Arc<Self> {
        Arc::new(Self {
            enabled: AtomicBool::new(enabled),
            has_active: AtomicBool::new(false),
            inner: Mutex::new(InputHudInner::new(rect)),
        })
    }

    pub(in crate::record_ui) fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
        if !enabled {
            self.reset();
        }
    }

    pub(in crate::record_ui) fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// 无锁快速判断当前是否有未过期的波纹或按键气泡，空闲帧完全免锁跳过。
    pub(in crate::record_ui) fn has_active(&self) -> bool {
        self.is_enabled() && self.has_active.load(Ordering::Acquire)
    }

    pub(in crate::record_ui) fn reset(&self) {
        self.has_active.store(false, Ordering::Release);
        if let Ok(mut inner) = self.inner.lock() {
            inner.reset();
        }
    }

    /// 更新录屏工具栏与弹层的屏幕矩形，避免点击工具栏按钮误触发录屏区域内的鼠标波纹。
    pub(in crate::record_ui) fn set_excluded_rects(&self, bar: PhysicalRect, popup: PhysicalRect) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.excluded_rects = [bar, popup];
        }
    }

    pub(in crate::record_ui) fn snapshot(&self, now: Instant) -> HudSnapshot {
        if !self.has_active() {
            return HudSnapshot::default();
        }
        let Ok(mut inner) = self.inner.lock() else {
            return HudSnapshot::default();
        };
        inner.prune_expired(now);
        if inner.is_empty() {
            self.has_active.store(false, Ordering::Release);
            return HudSnapshot::default();
        }
        HudSnapshot {
            ripples: inner.ripples.clone(),
            keys: inner.keys.iter().cloned().collect(),
        }
    }

    #[cfg(target_os = "windows")]
    fn modifier_flags(&self, inner: &InputHudInner) -> (bool, bool, bool, bool) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU,
            VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
        };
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

/// RAII 后台异步 Raw Input 全局键鼠监听器（随录屏会话启停，零主线程开销与零鼠标卡顿）。
#[cfg(target_os = "windows")]
pub(in crate::record_ui) struct LowLevelInputHook {
    hwnd: Arc<AtomicIsize>,
    join: Option<JoinHandle<()>>,
}

#[cfg(target_os = "windows")]
impl LowLevelInputHook {
    pub(in crate::record_ui) fn install(shared: &Arc<InputHudShared>) -> Self {
        let hwnd = Arc::new(AtomicIsize::new(0));
        let hwnd_t = Arc::clone(&hwnd);
        let shared_t = Arc::clone(shared);
        let (ready_tx, ready_rx) = mpsc::channel::<()>();

        let join = thread::Builder::new()
            .name("rustpin-input-hud".into())
            .spawn(move || {
                win_raw_input::run_listener_thread(shared_t, hwnd_t, ready_tx);
            })
            .ok();

        // 仅短暂等待消息窗口句柄就绪（通常 < 1ms），绝不阻塞点击录屏主流程。
        let _ = ready_rx.recv_timeout(Duration::from_millis(50));

        Self { hwnd, join }
    }
}

#[cfg(target_os = "windows")]
impl Drop for LowLevelInputHook {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

        let raw = self.hwnd.swap(0, Ordering::AcqRel);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(target_os = "windows")]
mod win_raw_input {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::{mpsc, Arc, OnceLock};
    use std::time::Instant;

    use rustpin_core::PhysicalPoint;
    use tracing::warn;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT,
        VK_SHIFT,
    };
    use windows::Win32::UI::Input::{
        GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
        RAWINPUTHEADER, RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
        GetMessageW, GetWindowLongPtrW, PostQuitMessage, RegisterClassW, SetWindowLongPtrW,
        GWLP_USERDATA, HWND_MESSAGE, MSG, RI_KEY_BREAK, RI_KEY_E0, RI_MOUSE_LEFT_BUTTON_DOWN,
        RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_DOWN, WINDOW_EX_STYLE, WINDOW_STYLE,
        WM_CLOSE, WM_DESTROY, WM_INPUT, WNDCLASSW,
    };

    use super::{ClickButton, InputHudShared};

    const CLASS_NAME: PCWSTR = w!("RustPin.RawInputHud");
    const HID_USAGE_PAGE_GENERIC: u16 = 0x01;
    const HID_USAGE_GENERIC_MOUSE: u16 = 0x02;
    const HID_USAGE_GENERIC_KEYBOARD: u16 = 0x06;

    fn ensure_class_registered() -> bool {
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        *REGISTERED.get_or_init(|| unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(raw_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: CLASS_NAME,
                ..Default::default()
            };
            RegisterClassW(&wc) != 0
        })
    }

    pub(in crate::record_ui) fn run_listener_thread(
        shared: Arc<InputHudShared>,
        hwnd_slot: Arc<AtomicIsize>,
        ready_tx: mpsc::Sender<()>,
    ) {
        if !ensure_class_registered() {
            let _ = ready_tx.send(());
            return;
        }

        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let Ok(hwnd) = (unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS_NAME,
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                None,
                hinst,
                None,
            )
        }) else {
            let _ = ready_tx.send(());
            return;
        };

        let shared_ptr = Arc::into_raw(shared);
        unsafe {
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, shared_ptr as isize);
        }

        let devices = [
            RAWINPUTDEVICE {
                usUsagePage: HID_USAGE_PAGE_GENERIC,
                usUsage: HID_USAGE_GENERIC_MOUSE,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            },
            RAWINPUTDEVICE {
                usUsagePage: HID_USAGE_PAGE_GENERIC,
                usUsage: HID_USAGE_GENERIC_KEYBOARD,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            },
        ];
        if let Err(err) =
            unsafe { RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32) }
        {
            warn!("RegisterRawInputDevices failed: {err}");
        }

        hwnd_slot.store(hwnd.0 as isize, Ordering::Release);
        let _ = ready_tx.send(());

        let mut msg = MSG::default();
        unsafe {
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        }

        // 注销 Raw Input 监听并安全归还 Arc 所有权。
        let remove = [
            RAWINPUTDEVICE {
                usUsagePage: HID_USAGE_PAGE_GENERIC,
                usUsage: HID_USAGE_GENERIC_MOUSE,
                dwFlags: RIDEV_REMOVE,
                hwndTarget: HWND::default(),
            },
            RAWINPUTDEVICE {
                usUsagePage: HID_USAGE_PAGE_GENERIC,
                usUsage: HID_USAGE_GENERIC_KEYBOARD,
                dwFlags: RIDEV_REMOVE,
                hwndTarget: HWND::default(),
            },
        ];
        unsafe {
            let _ = RegisterRawInputDevices(&remove, size_of::<RAWINPUTDEVICE>() as u32);
            drop(Arc::from_raw(shared_ptr));
        }
    }

    unsafe extern "system" fn raw_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_INPUT => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const InputHudShared;
                if !ptr.is_null() {
                    let shared = &*ptr;
                    if shared.is_enabled() {
                        handle_raw_input(shared, HRAWINPUT(lparam.0 as *mut c_void));
                    }
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe fn handle_raw_input(shared: &InputHudShared, handle: HRAWINPUT) {
        let mut raw = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let read = GetRawInputData(
            handle,
            RID_INPUT,
            Some((&mut raw as *mut RAWINPUT).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        );
        if read == u32::MAX || (read as usize) < size_of::<RAWINPUTHEADER>() {
            return;
        }

        if raw.header.dwType == RIM_TYPEMOUSE.0 {
            let flags = raw.data.mouse.Anonymous.Anonymous.usButtonFlags as u32;
            const CLICK_MASK: u32 = RI_MOUSE_LEFT_BUTTON_DOWN
                | RI_MOUSE_RIGHT_BUTTON_DOWN
                | RI_MOUSE_MIDDLE_BUTTON_DOWN;
            // 纯鼠标移动直接跳过，不调 GetCursorPos、不拿锁。
            if (flags & CLICK_MASK) == 0 {
                return;
            }
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_err() {
                return;
            }
            let phys = PhysicalPoint::new(pt.x, pt.y);
            let now = Instant::now();
            if let Ok(mut inner) = shared.inner.lock() {
                let mut added = false;
                if (flags & RI_MOUSE_LEFT_BUTTON_DOWN) != 0 {
                    added |= inner.on_mouse_click(phys, ClickButton::Left, now);
                }
                if (flags & RI_MOUSE_RIGHT_BUTTON_DOWN) != 0 {
                    added |= inner.on_mouse_click(phys, ClickButton::Right, now);
                }
                if (flags & RI_MOUSE_MIDDLE_BUTTON_DOWN) != 0 {
                    added |= inner.on_mouse_click(phys, ClickButton::Middle, now);
                }
                if added {
                    shared.has_active.store(true, Ordering::Release);
                }
            }
        } else if raw.header.dwType == RIM_TYPEKEYBOARD.0 {
            let kb = raw.data.keyboard;
            let raw_vk = kb.VKey;
            if raw_vk == 0 || raw_vk == 0xFF {
                return;
            }
            let flags = kb.Flags as u32;
            let is_e0 = (flags & RI_KEY_E0) != 0;
            let vk = if raw_vk == VK_SHIFT.0 {
                if kb.MakeCode == 0x36 {
                    VK_RSHIFT.0
                } else {
                    VK_LSHIFT.0
                }
            } else if raw_vk == VK_CONTROL.0 {
                if is_e0 {
                    VK_RCONTROL.0
                } else {
                    VK_LCONTROL.0
                }
            } else if raw_vk == VK_MENU.0 {
                if is_e0 {
                    VK_RMENU.0
                } else {
                    VK_LMENU.0
                }
            } else {
                raw_vk
            };
            let is_up = (flags & RI_KEY_BREAK) != 0;
            let now = Instant::now();
            if let Ok(mut inner) = shared.inner.lock() {
                let added = if is_up {
                    inner.on_key_up(vk, now)
                } else {
                    let (ctrl, alt, shift, win) = shared.modifier_flags(&inner);
                    inner.on_key_down(vk, ctrl, alt, shift, win, now)
                };
                if added {
                    shared.has_active.store(true, Ordering::Release);
                }
            }
        }
    }
}

/// 非 Windows 平台的键鼠全局监听占位守卫（待接入 macOS `CGEventTap`）。
#[cfg(not(target_os = "windows"))]
pub(in crate::record_ui) struct LowLevelInputHook;

#[cfg(not(target_os = "windows"))]
impl LowLevelInputHook {
    pub(in crate::record_ui) fn install(_shared: &Arc<InputHudShared>) -> Self {
        Self
    }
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
pub(in crate::record_ui) fn format_key_combo(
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
