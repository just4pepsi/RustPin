//! 长截图自动滚动驱动与高精度定时滚轮注入。

#[cfg(target_os = "windows")]
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustpin_core::PhysicalRect;
use rustpin_stitch::StitchDirection;
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::{CloseHandle, HANDLE, LPARAM, POINT, WPARAM};
#[cfg(target_os = "windows")]
use windows::Win32::System::Threading::{
    CreateWaitableTimerExW, SetWaitableTimer, WaitForSingleObject,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE,
};
#[cfg(target_os = "windows")]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_WHEEL, MOUSEINPUT,
};
#[cfg(target_os = "windows")]
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, PostMessageW, SetCursorPos, WindowFromPoint, WM_MOUSEHWHEEL, WM_MOUSEWHEEL,
};

#[cfg(target_os = "windows")]
use super::WAITABLE_TIMER_ACCESS;
use super::{
    AUTO_SCROLL_IDLE, AUTO_SCROLL_INITIAL_IDLE, AUTO_SCROLL_TICK_MS, COARSE_FULL_DELTA,
    COARSE_POST_DELAY, SEND_INPUT_FALLBACK_DELAY, SMOOTH_WHEEL_DELTA,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrollStepMode {
    SmoothPost,
    CoarsePost,
    SendInputFallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrollCommand {
    PostMessage(i16),
    SendInput(i16),
}

/// 独立 60Hz 三级自适应滚动步进状态机。
///
/// 仅在拼接引擎实际产生有效位移（`note_appended`）后才锁定档位，防止闪烁光标/时钟动画误锁微步档：
/// - 一档（0..550ms）：60Hz `PostMessageW` 微步滚动，全程不触碰光标，覆盖现代浏览器/VS Code/Electron；
/// - 二档（550..1050ms）：`PostMessageW` 标准 120 步长，兼容忽略小增量的传统 Win32 控件；
/// - 三档（>=1050ms 或消息投递失败）：自动升级至硬件级 `SendInput` 滚轮兜底，兼容 Win10 UWP、
///   资源管理器、微信/Qt、Firefox 或在滚轮处理中校验真实光标位置的窗口。
struct AutoScrollDriver {
    active: bool,
    started_at: Instant,
    locked_mode: Option<ScrollStepMode>,
    current_mode: ScrollStepMode,
    ticks: u32,
    post_failures: u32,
}

impl AutoScrollDriver {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            active: false,
            started_at: now,
            locked_mode: None,
            current_mode: ScrollStepMode::SmoothPost,
            ticks: 0,
            post_failures: 0,
        }
    }

    pub(super) fn start(&mut self, now: Instant) {
        self.active = true;
        self.started_at = now;
        self.locked_mode = None;
        self.current_mode = ScrollStepMode::SmoothPost;
        self.ticks = 0;
        self.post_failures = 0;
    }

    pub(super) fn note_appended(&mut self) {
        if self.active && self.locked_mode.is_none() {
            self.locked_mode = Some(self.current_mode);
        }
    }

    fn note_post_failed(&mut self) {
        if self.active && self.locked_mode.is_none() {
            self.post_failures = self.post_failures.saturating_add(1);
        }
    }

    fn next_wheel_step(&mut self, now: Instant) -> Option<ScrollCommand> {
        if !self.active {
            return None;
        }
        self.ticks = self.ticks.saturating_add(1);
        let mode = if let Some(locked) = self.locked_mode {
            locked
        } else if self.post_failures >= 3 {
            ScrollStepMode::SendInputFallback
        } else {
            let elapsed = now.saturating_duration_since(self.started_at);
            if elapsed < COARSE_POST_DELAY {
                ScrollStepMode::SmoothPost
            } else if elapsed < SEND_INPUT_FALLBACK_DELAY {
                ScrollStepMode::CoarsePost
            } else {
                ScrollStepMode::SendInputFallback
            }
        };
        self.current_mode = mode;

        match mode {
            ScrollStepMode::SmoothPost => Some(ScrollCommand::PostMessage(match self.ticks {
                1 => 6,
                2 => 8,
                _ => SMOOTH_WHEEL_DELTA,
            })),
            ScrollStepMode::CoarsePost => self
                .ticks
                .is_multiple_of(8)
                .then_some(ScrollCommand::PostMessage(COARSE_FULL_DELTA)),
            ScrollStepMode::SendInputFallback => self
                .ticks
                .is_multiple_of(10)
                .then_some(ScrollCommand::SendInput(COARSE_FULL_DELTA)),
        }
    }
}

/// Windows 高精度等待计时器（RAII 句柄），避免默认 15.6ms 系统时钟粒度导致 60Hz 滚动节拍抖动。
#[cfg(target_os = "windows")]
struct HighResWaitTimer {
    handle: Option<HANDLE>,
}

#[cfg(target_os = "windows")]
impl HighResWaitTimer {
    fn new() -> Self {
        let handle = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                WAITABLE_TIMER_ACCESS,
            )
            .ok()
        };
        Self { handle }
    }

    fn sleep(&self, dur: Duration) {
        if dur.is_zero() {
            return;
        }
        if let Some(h) = self.handle {
            let ticks_100ns = -((dur.as_nanos() / 100) as i64).max(1_000);
            unsafe {
                if SetWaitableTimer(h, &ticks_100ns, 0, None, None, false).is_ok() {
                    let _ = WaitForSingleObject(h, INFINITE);
                    return;
                }
            }
        }
        std::thread::sleep(dur);
    }
}

#[cfg(target_os = "windows")]
impl Drop for HighResWaitTimer {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }
}

/// 非 Windows 平台计时器占位实现，直接委托给 `std::thread::sleep`。
#[cfg(not(target_os = "windows"))]
struct HighResWaitTimer;

#[cfg(not(target_os = "windows"))]
impl HighResWaitTimer {
    fn new() -> Self {
        Self
    }

    fn sleep(&self, dur: Duration) {
        if !dur.is_zero() {
            std::thread::sleep(dur);
        }
    }
}

struct AutoScrollShared {
    running: AtomicBool,
    appended_seen: AtomicBool,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct AutoScrollTarget {
    pub(super) rect: PhysicalRect,
    pub(super) direction: StitchDirection,
    pub(super) excluded: [isize; 5],
}

/// 独立后台 60Hz 自动滚动控制器：完全脱离 UI 线程的抓屏与拼接耗时，保证首帧起即稳定推流并支持 Win10 兜底。
pub(super) struct AutoScrollController {
    shared: Option<Arc<AutoScrollShared>>,
    last_progress: Instant,
    has_appended: bool,
}

impl AutoScrollController {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            shared: None,
            last_progress: now,
            has_appended: false,
        }
    }

    pub(super) fn is_active(&self) -> bool {
        self.shared.is_some()
    }

    pub(super) fn start(&mut self, target: AutoScrollTarget, now: Instant) {
        self.stop();
        let shared = Arc::new(AutoScrollShared {
            running: AtomicBool::new(true),
            appended_seen: AtomicBool::new(false),
        });
        self.shared = Some(Arc::clone(&shared));
        self.last_progress = now;
        self.has_appended = false;

        std::thread::spawn(move || {
            let timer = HighResWaitTimer::new();
            let mut driver = AutoScrollDriver::new(Instant::now());
            driver.start(Instant::now());
            let tick = Duration::from_millis(AUTO_SCROLL_TICK_MS);
            let mut next_deadline = Instant::now();

            while shared.running.load(Ordering::Acquire) {
                if shared.appended_seen.load(Ordering::Acquire) {
                    driver.note_appended();
                }
                let now = Instant::now();
                if let Some(cmd) = driver.next_wheel_step(now) {
                    if !shared.running.load(Ordering::Acquire) {
                        break;
                    }
                    match cmd {
                        ScrollCommand::PostMessage(delta) => {
                            if !post_smooth_wheel_scroll(
                                target.rect,
                                target.direction,
                                delta,
                                target.excluded,
                            ) {
                                driver.note_post_failed();
                            }
                        }
                        ScrollCommand::SendInput(delta) => {
                            send_input_wheel_scroll(target.rect, target.direction, delta, &timer);
                        }
                    }
                }

                next_deadline += tick;
                let after = Instant::now();
                if next_deadline <= after {
                    next_deadline = after;
                } else {
                    timer.sleep(next_deadline - after);
                }
            }
        });
    }

    pub(super) fn stop(&mut self) {
        if let Some(shared) = self.shared.take() {
            shared.running.store(false, Ordering::Release);
        }
    }

    pub(super) fn note_appended(&mut self, now: Instant) {
        self.last_progress = now;
        self.has_appended = true;
        if let Some(shared) = &self.shared {
            shared.appended_seen.store(true, Ordering::Release);
        }
    }

    pub(super) fn is_idle_timeout(&self, now: Instant) -> bool {
        if !self.is_active() {
            return false;
        }
        let limit = if self.has_appended {
            AUTO_SCROLL_IDLE
        } else {
            AUTO_SCROLL_INITIAL_IDLE
        };
        now.saturating_duration_since(self.last_progress) >= limit
    }
}

impl Drop for AutoScrollController {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(target_os = "windows")]
fn post_smooth_wheel_scroll(
    rect: PhysicalRect,
    direction: StitchDirection,
    step_magnitude: i16,
    excluded_hwnds: [isize; 5],
) -> bool {
    let cx = rect.x + rect.width as i32 / 2;
    let cy = rect.y + rect.height as i32 / 2;
    unsafe {
        let target = WindowFromPoint(POINT { x: cx, y: cy });
        let raw = target.0 as isize;
        if target.0.is_null() || excluded_hwnds.contains(&raw) {
            return false;
        }
        let mag = step_magnitude.abs().max(1);
        let (msg, delta): (u32, i16) = match direction {
            StitchDirection::Vertical => (WM_MOUSEWHEEL, -mag),
            StitchDirection::Horizontal => (WM_MOUSEHWHEEL, mag),
        };
        let wparam = WPARAM(((delta as u16) as usize) << 16);
        let lparam = LPARAM((((cy as u16) as isize) << 16) | ((cx as u16) as isize));
        PostMessageW(target, msg, wparam, lparam).is_ok()
    }
}

/// 非 Windows 平台暂未接入自动滚动消息投递，返回 `false` 退化为手动滚动。
#[cfg(not(target_os = "windows"))]
fn post_smooth_wheel_scroll(
    _rect: PhysicalRect,
    _direction: StitchDirection,
    _step_magnitude: i16,
    _excluded_hwnds: [isize; 5],
) -> bool {
    false
}

/// 硬件级 `SendInput` 滚轮兜底：用于 Win10 UWP、资源管理器、微信/Qt、Firefox 等忽略 `PostMessageW` 的窗口。
///
/// 若当前光标位于选区之外（例如停在“停止滚动”按钮上），仅在发送滚轮的 15ms 内短暂移至选区中心再自动归位，
/// 既保证 `win32k` 将真实滚轮事件路由到选区下窗口，又不影响用户随时点击停止。
#[cfg(target_os = "windows")]
fn send_input_wheel_scroll(
    rect: PhysicalRect,
    direction: StitchDirection,
    step_magnitude: i16,
    timer: &HighResWaitTimer,
) {
    let cx = rect.x + rect.width as i32 / 2;
    let cy = rect.y + rect.height as i32 / 2;
    let mag = step_magnitude.abs().max(1);
    let (flag, delta): (_, i32) = match direction {
        StitchDirection::Vertical => (MOUSEEVENTF_WHEEL, -(mag as i32)),
        StitchDirection::Horizontal => (MOUSEEVENTF_HWHEEL, mag as i32),
    };

    unsafe {
        let mut saved = POINT::default();
        let has_saved = GetCursorPos(&mut saved).is_ok();
        let already_inside = has_saved
            && saved.x >= rect.x + 4
            && saved.x < rect.right() - 4
            && saved.y >= rect.y + 4
            && saved.y < rect.bottom() - 4;
        let moved = if !already_inside {
            SetCursorPos(cx, cy).is_ok()
        } else {
            false
        };

        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: delta as u32,
                    dwFlags: flag,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let _ = SendInput(&[input], size_of::<INPUT>() as i32);

        if moved && has_saved {
            timer.sleep(Duration::from_millis(15));
            let mut after = POINT::default();
            if GetCursorPos(&mut after).is_ok()
                && (after.x - cx).abs() <= 4
                && (after.y - cy).abs() <= 4
            {
                let _ = SetCursorPos(saved.x, saved.y);
            }
        }
    }
}

/// 非 Windows 平台硬件级滚轮注入占位（待接入 macOS `CGEvent` 滚轮事件），优雅降级为手动滚动。
#[cfg(not(target_os = "windows"))]
fn send_input_wheel_scroll(
    _rect: PhysicalRect,
    _direction: StitchDirection,
    _step_magnitude: i16,
    _timer: &HighResWaitTimer,
) {
}
