//! Win32 全局热键（键盘 `RegisterHotKey` + 鼠标/宏键异步 Raw Input）与实时录制捕获实现。
//!
//! 设计要点：
//! - 键盘全局热键继续走原生 `RegisterHotKey`，系统级零额外线程开销；
//! - 鼠标全局热键（中键、侧键 1/2、扩展鼠标键 6~16）与设置中心快捷键录制统一复用单条独立后台
//!   `HWND_MESSAGE` + `RegisterRawInputDevices(RIDEV_INPUTSINK)` 线程：
//!   - 绝不使用同步低级钩子 `WH_MOUSE_LL`，彻底避免高回报率鼠标移动卡顿；
//!   - 无全局鼠标热键且未处于录制态时自动关闭后台线程，空闲零占用；
//!   - 触发鼠标全局热键时向目标 `owner` 窗口投递标准 `WM_HOTKEY(id)`，上层主控与录屏模块无需区分键鼠来源。

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

use tracing::warn;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL,
    MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VK_BACK, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN,
    VK_SHIFT, VK_SNAPSHOT,
};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW,
    RegisterClassW, TranslateMessage, HWND_MESSAGE, MSG, RI_KEY_BREAK, RI_MOUSE_BUTTON_4_DOWN,
    RI_MOUSE_BUTTON_5_DOWN, RI_MOUSE_MIDDLE_BUTTON_DOWN, WM_CLOSE, WM_HOTKEY, WM_INPUT, WM_USER,
    WNDCLASSW,
};

use crate::error::PlatformError;
use crate::hotkey_parse::{HotKeyModifiers, HotKeyTrigger, MouseButtonKey, ParsedHotKey};
use crate::traits::{HotKeyHandle, WindowHandle};

use super::to_hwnd;

const RAW_HUB_CLASS: PCWSTR = w!("RustPin.RawHotKeyHub");
const WM_RAW_HUB_REFRESH: u32 = WM_USER + 211;
const HID_USAGE_PAGE_GENERIC: u16 = 0x01;
const HID_USAGE_GENERIC_MOUSE: u16 = 0x02;
const HID_USAGE_GENERIC_KEYBOARD: u16 = 0x06;

/// 设置中心快捷键录制期间通过 Raw Input 实时捕获到的输入事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyCaptureEvent {
    Key {
        vk: u16,
        ctrl: bool,
        alt: bool,
        shift: bool,
    },
    Mouse {
        button: MouseButtonKey,
        ctrl: bool,
        alt: bool,
        shift: bool,
    },
    /// 按下 Backspace 清空当前项绑定。
    Clear,
    Cancel,
}

type CaptureCallback = Arc<dyn Fn(HotkeyCaptureEvent) + Send + Sync + 'static>;

#[derive(Debug, Clone, Copy)]
struct MouseBinding {
    token: u64,
    owner: isize,
    id: i32,
    modifiers: HotKeyModifiers,
    button: MouseButtonKey,
}

struct CaptureSlot {
    token: u64,
    callback: CaptureCallback,
}

struct HubState {
    mouse_bindings: Vec<MouseBinding>,
    capture: Option<CaptureSlot>,
    worker: Option<RawHubWorker>,
}

struct RawHubWorker {
    hwnd: AtomicIsize,
    join: Option<JoinHandle<()>>,
}

impl RawHubWorker {
    fn wake_refresh(&self) {
        let raw = self.hwnd.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(raw as *mut _),
                    WM_RAW_HUB_REFRESH,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    fn shutdown(&mut self) {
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

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);
static CAPTURE_ACTIVE: AtomicBool = AtomicBool::new(false);
static HUB_STATE: OnceLock<Mutex<HubState>> = OnceLock::new();

fn hub_state() -> &'static Mutex<HubState> {
    HUB_STATE.get_or_init(|| {
        Mutex::new(HubState {
            mouse_bindings: Vec::new(),
            capture: None,
            worker: None,
        })
    })
}

fn ensure_raw_class_registered() -> bool {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    *REGISTERED.get_or_init(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(raw_hub_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: RAW_HUB_CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc) != 0
    })
}

fn spawn_raw_hub_worker(initial_mouse: bool, initial_keyboard: bool) -> Option<RawHubWorker> {
    let (tx, rx) = mpsc::channel::<isize>();
    let join = thread::Builder::new()
        .name("rustpin-raw-hotkey".into())
        .spawn(move || {
            if !ensure_raw_class_registered() {
                let _ = tx.send(0);
                return;
            }
            let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
            let hwnd = match unsafe {
                CreateWindowExW(
                    Default::default(),
                    RAW_HUB_CLASS,
                    w!(""),
                    Default::default(),
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    None,
                    hinst,
                    None,
                )
            } {
                Ok(h) if !h.0.is_null() => h,
                _ => {
                    let _ = tx.send(0);
                    return;
                }
            };

            // 直接使用调用方传入的初始订阅标志，避免在启动同步阶段反向获取 HUB_STATE 锁引发死锁。
            apply_raw_device_flags(hwnd, initial_mouse, initial_keyboard);
            let _ = tx.send(hwnd.0 as isize);

            let mut msg = MSG::default();
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            unregister_raw_devices();
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        })
        .ok()?;

    let raw_hwnd = rx.recv().unwrap_or(0);
    if raw_hwnd == 0 {
        let _ = join.join();
        return None;
    }
    Some(RawHubWorker {
        hwnd: AtomicIsize::new(raw_hwnd),
        join: Some(join),
    })
}

fn sync_hub_worker(guard: &mut HubState) -> Option<RawHubWorker> {
    let need_capture = guard.capture.is_some();
    let need_mouse = need_capture || !guard.mouse_bindings.is_empty();
    let need_keyboard = need_capture;
    if need_mouse || need_keyboard {
        if let Some(worker) = &guard.worker {
            worker.wake_refresh();
        } else {
            guard.worker = spawn_raw_hub_worker(need_mouse, need_keyboard);
        }
        None
    } else {
        guard.worker.take()
    }
}

fn desired_device_flags() -> (bool, bool) {
    let Ok(guard) = hub_state().lock() else {
        return (false, false);
    };
    let need_capture = guard.capture.is_some();
    let need_mouse = need_capture || !guard.mouse_bindings.is_empty();
    let need_keyboard = need_capture;
    (need_mouse, need_keyboard)
}

fn apply_raw_device_subscriptions(hwnd: HWND) {
    let (need_mouse, need_keyboard) = desired_device_flags();
    apply_raw_device_flags(hwnd, need_mouse, need_keyboard);
}

fn apply_raw_device_flags(hwnd: HWND, need_mouse: bool, need_keyboard: bool) {
    let devices = [
        RAWINPUTDEVICE {
            usUsagePage: HID_USAGE_PAGE_GENERIC,
            usUsage: HID_USAGE_GENERIC_MOUSE,
            dwFlags: if need_mouse {
                RIDEV_INPUTSINK
            } else {
                RIDEV_REMOVE
            },
            hwndTarget: if need_mouse { hwnd } else { HWND::default() },
        },
        RAWINPUTDEVICE {
            usUsagePage: HID_USAGE_PAGE_GENERIC,
            usUsage: HID_USAGE_GENERIC_KEYBOARD,
            dwFlags: if need_keyboard {
                RIDEV_INPUTSINK
            } else {
                RIDEV_REMOVE
            },
            hwndTarget: if need_keyboard { hwnd } else { HWND::default() },
        },
    ];
    unsafe {
        let _ = RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32);
    }
}

fn unregister_raw_devices() {
    let devices = [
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
        let _ = RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32);
    }
}

fn current_modifiers() -> (bool, bool, bool) {
    unsafe {
        let ctrl = GetAsyncKeyState(VK_CONTROL.0 as i32) < 0;
        let alt = GetAsyncKeyState(VK_MENU.0 as i32) < 0;
        let shift = GetAsyncKeyState(VK_SHIFT.0 as i32) < 0;
        (ctrl, alt, shift)
    }
}

thread_local! {
    /// 后台 Raw Input 线程内记录上次 `ulRawButtons` 位掩码，用于捕获 6~16 号扩展鼠标键按下上升沿。
    static PREV_RAW_BUTTONS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn extract_mouse_buttons(button_flags: u16, raw_buttons: u32) -> Vec<MouseButtonKey> {
    let mut out = Vec::new();
    let flags = u32::from(button_flags);
    if (flags & RI_MOUSE_MIDDLE_BUTTON_DOWN) != 0 {
        out.push(MouseButtonKey::Middle);
    }
    if (flags & RI_MOUSE_BUTTON_4_DOWN) != 0 {
        out.push(MouseButtonKey::X1);
    }
    if (flags & RI_MOUSE_BUTTON_5_DOWN) != 0 {
        out.push(MouseButtonKey::X2);
    }
    // 扩展鼠标宏键（bit 5..=15 对应 MouseBtn6..=MouseBtn16），忽略 0..=4 标准键位。
    let prev = PREV_RAW_BUTTONS.with(|c| c.replace(raw_buttons));
    let rising_extra = (raw_buttons & !prev) & 0xFFE0;
    if rising_extra != 0 {
        for bit in 5u8..=15u8 {
            if (rising_extra & (1u32 << bit)) != 0 {
                out.push(MouseButtonKey::Extra(bit + 1));
            }
        }
    }
    out
}

fn handle_raw_input(lparam: LPARAM) {
    let hraw = HRAWINPUT(lparam.0 as *mut _);
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    let header_size = size_of::<RAWINPUTHEADER>() as u32;
    let res = unsafe {
        GetRawInputData(
            hraw,
            RID_INPUT,
            Some((&mut raw as *mut RAWINPUT).cast()),
            &mut size,
            header_size,
        )
    };
    if res == u32::MAX || res == 0 {
        return;
    }

    match raw.header.dwType {
        x if x == RIM_TYPEMOUSE.0 => {
            let mouse = unsafe { raw.data.mouse };
            let button_flags = unsafe { mouse.Anonymous.Anonymous.usButtonFlags };
            let raw_buttons = mouse.ulRawButtons;
            let buttons = extract_mouse_buttons(button_flags, raw_buttons);
            if buttons.is_empty() {
                return;
            }
            let (ctrl, alt, shift) = current_modifiers();
            if CAPTURE_ACTIVE.load(Ordering::Acquire) {
                let cb = hub_state()
                    .lock()
                    .ok()
                    .and_then(|g| g.capture.as_ref().map(|s| Arc::clone(&s.callback)));
                if let Some(callback) = cb {
                    callback(HotkeyCaptureEvent::Mouse {
                        button: buttons[0],
                        ctrl,
                        alt,
                        shift,
                    });
                    return;
                }
            }
            let mods = HotKeyModifiers::from_flags(ctrl, alt, shift, false);
            let mut matched: Vec<(isize, i32)> = Vec::new();
            if let Ok(guard) = hub_state().lock() {
                for b in &guard.mouse_bindings {
                    if b.modifiers == mods && buttons.contains(&b.button) {
                        matched.push((b.owner, b.id));
                    }
                }
            }
            for (owner_raw, id) in matched {
                unsafe {
                    let _ = PostMessageW(
                        HWND(owner_raw as *mut _),
                        WM_HOTKEY,
                        WPARAM(id as usize),
                        LPARAM(0),
                    );
                }
            }
        }
        x if x == RIM_TYPEKEYBOARD.0 => {
            if !CAPTURE_ACTIVE.load(Ordering::Acquire) {
                return;
            }
            let kb = unsafe { raw.data.keyboard };
            let vk = kb.VKey;
            let is_break = (u32::from(kb.Flags) & RI_KEY_BREAK) != 0;
            // PrintScreen 在部分 Windows 驱动下仅发送 key-up；其余按键仅响应按下事件。
            if is_break && vk != VK_SNAPSHOT.0 {
                return;
            }
            if vk == 0 || vk == 0xFF {
                return;
            }
            // 忽略纯修饰键本身
            if vk == VK_SHIFT.0
                || vk == VK_CONTROL.0
                || vk == VK_MENU.0
                || vk == VK_LWIN.0
                || vk == VK_RWIN.0
                || (0xA0..=0xA5).contains(&vk)
            {
                return;
            }
            let (ctrl, alt, shift) = current_modifiers();
            let event = if vk == VK_ESCAPE.0 {
                HotkeyCaptureEvent::Cancel
            } else if vk == VK_BACK.0 && !ctrl && !alt && !shift {
                HotkeyCaptureEvent::Clear
            } else {
                HotkeyCaptureEvent::Key {
                    vk,
                    ctrl,
                    alt,
                    shift,
                }
            };
            let cb = hub_state()
                .lock()
                .ok()
                .and_then(|g| g.capture.as_ref().map(|s| Arc::clone(&s.callback)));
            if let Some(callback) = cb {
                callback(event);
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn raw_hub_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_INPUT => {
            handle_raw_input(lparam);
            LRESULT(0)
        }
        WM_RAW_HUB_REFRESH => {
            apply_raw_device_subscriptions(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 快捷键录制捕获守卫（Drop 时自动注销 Raw Input 录制监听）。
pub struct HotkeyCaptureGuard {
    token: u64,
}

impl HotkeyCaptureGuard {
    pub fn start(callback: impl Fn(HotkeyCaptureEvent) + Send + Sync + 'static) -> Self {
        let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
        let worker_to_stop = if let Ok(mut guard) = hub_state().lock() {
            guard.capture = Some(CaptureSlot {
                token,
                callback: Arc::new(callback),
            });
            CAPTURE_ACTIVE.store(true, Ordering::Release);
            sync_hub_worker(&mut guard)
        } else {
            None
        };
        if let Some(mut w) = worker_to_stop {
            w.shutdown();
        }
        Self { token }
    }
}

impl Drop for HotkeyCaptureGuard {
    fn drop(&mut self) {
        let mut worker_to_stop = None;
        if let Ok(mut guard) = hub_state().lock() {
            if guard
                .capture
                .as_ref()
                .is_some_and(|c| c.token == self.token)
            {
                guard.capture = None;
                CAPTURE_ACTIVE.store(false, Ordering::Release);
                if guard.mouse_bindings.is_empty() {
                    worker_to_stop = guard.worker.take();
                } else if let Some(worker) = &guard.worker {
                    worker.wake_refresh();
                }
            }
        }
        if let Some(mut w) = worker_to_stop {
            w.shutdown();
        }
    }
}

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

enum WinHotKeyBackend {
    Keyboard { hwnd: HWND },
    Mouse { token: u64 },
}

pub struct WinHotKey {
    backend: WinHotKeyBackend,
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
        match parsed.trigger {
            HotKeyTrigger::Key(vk) => {
                let hwnd = to_hwnd(owner);
                let mods = to_win_modifiers(parsed.modifiers);
                let result = unsafe { RegisterHotKey(hwnd, id, mods, vk) };
                if result.is_ok() {
                    return Ok(Self {
                        backend: WinHotKeyBackend::Keyboard { hwnd },
                        id,
                        label: parsed.label.clone(),
                    });
                }
                warn!("hotkey {} is occupied", parsed.label);
                Err(PlatformError::HotkeyRegistrationFailed)
            }
            HotKeyTrigger::Mouse(button) => {
                let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
                let worker_to_stop = {
                    let Ok(mut guard) = hub_state().lock() else {
                        return Err(PlatformError::HotkeyRegistrationFailed);
                    };
                    if guard
                        .mouse_bindings
                        .iter()
                        .any(|b| b.modifiers == parsed.modifiers && b.button == button)
                    {
                        warn!("mouse hotkey {} is already bound", parsed.label);
                        return Err(PlatformError::HotkeyRegistrationFailed);
                    }
                    guard.mouse_bindings.push(MouseBinding {
                        token,
                        owner: owner.as_raw(),
                        id,
                        modifiers: parsed.modifiers,
                        button,
                    });
                    sync_hub_worker(&mut guard)
                };
                if let Some(mut worker) = worker_to_stop {
                    worker.shutdown();
                }
                Ok(Self {
                    backend: WinHotKeyBackend::Mouse { token },
                    id,
                    label: parsed.label.clone(),
                })
            }
        }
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
        match self.backend {
            WinHotKeyBackend::Keyboard { hwnd } => unsafe {
                let _ = UnregisterHotKey(hwnd, self.id);
            },
            WinHotKeyBackend::Mouse { token } => {
                let mut worker_to_stop = None;
                if let Ok(mut guard) = hub_state().lock() {
                    guard.mouse_bindings.retain(|b| b.token != token);
                    if guard.mouse_bindings.is_empty() && guard.capture.is_none() {
                        worker_to_stop = guard.worker.take();
                    } else if let Some(worker) = &guard.worker {
                        worker.wake_refresh();
                    }
                }
                if let Some(mut w) = worker_to_stop {
                    w.shutdown();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_capture_guard_starts_and_drops_without_deadlock() {
        let guard = HotkeyCaptureGuard::start(|_| {});
        drop(guard);
        // 二次启动再销毁，验证后台线程重创建与退出路径均无死锁
        let guard2 = HotkeyCaptureGuard::start(|_| {});
        drop(guard2);
    }
}
