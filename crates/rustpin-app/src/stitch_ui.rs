use std::cell::RefCell;
#[cfg(target_os = "windows")]
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustpin_capture::capture_region;
use rustpin_core::{CapturedFrame, PhysicalRect};
use rustpin_platform::{
    save_png_with_dialog, wait_compositor_frame, write_image_to_clipboard, PlatformError,
    WindowHandle,
};
use rustpin_stitch::{ScrollStitcher, StitchDirection, StitchUpdate};
use tracing::{error, info, warn};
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

use crate::controller_bus::{self, ControllerMsg};
use crate::floating_ui::{
    compute_floating_bar_pos, monitor_work_area_for_rect, scale_factor_for_rect, GlobalEscGuard,
    HollowFrameWindow,
};
use crate::image_editor;
use crate::pin;
use crate::render::Surface;
use crate::theme::{ACCENT, SUCCESS_GREEN};

const DIRECTION_OPTIONS: [StitchDirection; 2] =
    [StitchDirection::Vertical, StitchDirection::Horizontal];
pub(crate) const DIRECTION_MENU_ITEMS: [&str; 2] = ["纵向（向下）", "横向（向右）"];

/// 注册在主控制器窗口上的长截图 Esc 热键 ID。
pub const HOTKEY_ESC_STITCH: i32 = 0x5101;

const CAPTURE_TICK_MS: u64 = 80;
const AUTO_SCROLL_TICK_MS: u64 = 16;
const AUTO_SCROLL_IDLE: Duration = Duration::from_millis(1400);
const AUTO_SCROLL_INITIAL_IDLE: Duration = Duration::from_millis(2800);
const SMOOTH_WHEEL_DELTA: i16 = 10;
const COARSE_FULL_DELTA: i16 = 120;
const COARSE_POST_DELAY: Duration = Duration::from_millis(550);
const SEND_INPUT_FALLBACK_DELAY: Duration = Duration::from_millis(1050);
/// `SYNCHRONIZE | TIMER_MODIFY_STATE`，满足高精度等待计时器设置与等待的最小权限。
#[cfg(target_os = "windows")]
const WAITABLE_TIMER_ACCESS: u32 = 0x0010_0002;

/// 发送给 Slint 长截图工具栏的轻量视图快照。
#[derive(Debug, Clone)]
pub(crate) struct StitchBarSnapshot {
    pub size_label: String,
    pub is_horizontal: bool,
    pub auto_scrolling: bool,
    pub popup_open: bool,
    pub selected_direction: i32,
    pub popup_anchor_x: f32,
    pub pos: Option<(i32, i32)>,
}

/// 发送给 Slint 长截图侧边实时缩略图预览窗的帧快照。
#[derive(Debug, Clone)]
pub(crate) struct StitchPreviewSnapshot {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// 由 Slint 长截图工具栏发回主线程的事件。
#[derive(Debug, Clone)]
pub(crate) enum StitchBarEvent {
    Button {
        kind: String,
        anchor_x: f32,
    },
    SelectDirection(usize),
    DismissPopup,
    DragStarted,
    DragEnded,
    Escape,
    HwndsChanged {
        bar: PhysicalRect,
        bar_hwnd: isize,
        popup_hwnd: isize,
        preview_hwnd: isize,
    },
}

pub(crate) fn post_bar_event(event: StitchBarEvent) {
    controller_bus::send(ControllerMsg::StitchBarEvent(event));
}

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
    fn new(now: Instant) -> Self {
        Self {
            active: false,
            started_at: now,
            locked_mode: None,
            current_mode: ScrollStepMode::SmoothPost,
            ticks: 0,
            post_failures: 0,
        }
    }

    fn start(&mut self, now: Instant) {
        self.active = true;
        self.started_at = now;
        self.locked_mode = None;
        self.current_mode = ScrollStepMode::SmoothPost;
        self.ticks = 0;
        self.post_failures = 0;
    }

    fn note_appended(&mut self) {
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

#[derive(Clone, Copy)]
struct AutoScrollTarget {
    rect: PhysicalRect,
    direction: StitchDirection,
    excluded: [isize; 5],
}

/// 独立后台 60Hz 自动滚动控制器：完全脱离 UI 线程的抓屏与拼接耗时，保证首帧起即稳定推流并支持 Win10 兜底。
struct AutoScrollController {
    shared: Option<Arc<AutoScrollShared>>,
    last_progress: Instant,
    has_appended: bool,
}

impl AutoScrollController {
    fn new(now: Instant) -> Self {
        Self {
            shared: None,
            last_progress: now,
            has_appended: false,
        }
    }

    fn is_active(&self) -> bool {
        self.shared.is_some()
    }

    fn start(&mut self, target: AutoScrollTarget, now: Instant) {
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

    fn stop(&mut self) {
        if let Some(shared) = self.shared.take() {
            shared.running.store(false, Ordering::Release);
        }
    }

    fn note_appended(&mut self, now: Instant) {
        self.last_progress = now;
        self.has_appended = true;
        if let Some(shared) = &self.shared {
            shared.appended_seen.store(true, Ordering::Release);
        }
    }

    fn is_idle_timeout(&self, now: Instant) -> bool {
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

struct PreviewMetrics {
    direction: StitchDirection,
    x: i32,
    y: i32,
    min_y: i32,
    bottom_anchor: i32,
    width: i32,
    height: i32,
    max_width: i32,
    max_height: i32,
}

impl PreviewMetrics {
    fn compute(
        rect: PhysicalRect,
        direction: StitchDirection,
        scale: f32,
        bar_rect: PhysicalRect,
        bounds: PhysicalRect,
    ) -> Self {
        let gap = (10.0 * scale).round() as i32;
        let min_x = bounds.x + 8;
        let max_x = bounds.right() - 8;
        let min_y = bounds.y + 8;
        let max_y = bounds.bottom() - 8;
        match direction {
            StitchDirection::Vertical => {
                let width = (rect.width as f32 * 0.22)
                    .round()
                    .clamp(150.0 * scale, 220.0 * scale) as i32;

                // 优先停靠在选区左侧底齐，左侧空间不足时自动切到右侧
                let x = if rect.x - gap - width >= min_x {
                    rect.x - gap - width
                } else if rect.right() + gap + width <= max_x {
                    rect.right() + gap
                } else if rect.x - bounds.x > bounds.right() - rect.right() {
                    min_x
                } else {
                    (max_x - width).max(min_x)
                };

                let bottom_anchor = rect.bottom().min(max_y);
                let max_height = (rect.height as i32)
                    .min((bottom_anchor - min_y).max(120))
                    .max(120);

                let init_h =
                    ((rect.height as u64 * width as u64) / rect.width.max(1) as u64) as i32;
                let height = init_h.clamp((64.0 * scale).round() as i32, max_height);
                let y = (bottom_anchor - height).max(min_y);

                Self {
                    direction,
                    x,
                    y,
                    min_y,
                    bottom_anchor,
                    width,
                    height,
                    max_width: width,
                    max_height,
                }
            }
            StitchDirection::Horizontal => {
                let height = (rect.height as f32 * 0.22)
                    .round()
                    .clamp(100.0 * scale, 150.0 * scale) as i32;
                let bar_above = bar_rect.y < rect.y;

                // 避开悬浮工具栏：默认停靠在选区正上方，空间不足或工具栏在上方时自动避让至下方
                let y = if !bar_above {
                    if rect.y - gap - height >= min_y {
                        rect.y - gap - height
                    } else if bar_rect.bottom() + gap + height <= max_y {
                        bar_rect.bottom() + gap
                    } else {
                        min_y
                    }
                } else if rect.bottom() + gap + height <= max_y {
                    rect.bottom() + gap
                } else if bar_rect.y - gap - height >= min_y {
                    bar_rect.y - gap - height
                } else {
                    (max_y - height).max(min_y)
                };

                let x = rect.x.clamp(min_x, (max_x - 120).max(min_x));
                let max_width = (rect.width as i32).min((max_x - x).max(120)).max(120);
                let init_w =
                    ((rect.width as u64 * height as u64) / rect.height.max(1) as u64) as i32;
                let width = init_w.clamp((80.0 * scale).round() as i32, max_width);

                Self {
                    direction,
                    x,
                    y,
                    min_y,
                    bottom_anchor: y + height,
                    width,
                    height,
                    max_width,
                    max_height: height,
                }
            }
        }
    }

    fn desired_rect(&self, total_w: u32, total_h: u32, scale: f32) -> (i32, i32, i32, i32) {
        match self.direction {
            StitchDirection::Vertical => {
                let scaled_h =
                    ((total_h as u64 * self.width as u64) / total_w.max(1) as u64) as i32;
                let height = scaled_h.clamp((64.0 * scale).round() as i32, self.max_height);
                let top_y = (self.bottom_anchor - height).max(self.min_y);
                (self.x, top_y, self.width, height)
            }
            StitchDirection::Horizontal => {
                let scaled_w =
                    ((total_w as u64 * self.height as u64) / total_h.max(1) as u64) as i32;
                let width = scaled_w.clamp((80.0 * scale).round() as i32, self.max_width);
                (self.x, self.y, width, self.height)
            }
        }
    }

    fn max_buffer_bytes(&self) -> usize {
        (self.max_width.max(1) as usize) * (self.max_height.max(1) as usize) * 4
    }
}

struct StitchSessionState {
    rect: PhysicalRect,
    scale: f32,
    _frame: HollowFrameWindow,
    preview_hwnd_raw: isize,
    bar_hwnd_raw: isize,
    popup_hwnd_raw: isize,
    bar_rect: PhysicalRect,
    esc_guard: GlobalEscGuard,
    preview: PreviewMetrics,
    preview_bgra: Vec<u8>,
    direction: StitchDirection,
    stitcher: ScrollStitcher,
    auto_scroll: AutoScrollController,
    capture_err_logged: bool,
    dragging_bar: bool,
    popup_open: bool,
    popup_anchor_x: f32,
    capture_timer: slint::Timer,
}

impl StitchSessionState {
    fn bar_snapshot(&self, pos: Option<(i32, i32)>) -> StitchBarSnapshot {
        StitchBarSnapshot {
            size_label: format!(
                "{}×{}",
                self.stitcher.total_width(),
                self.stitcher.total_height()
            ),
            is_horizontal: self.direction == StitchDirection::Horizontal,
            auto_scrolling: self.auto_scroll.is_active(),
            popup_open: self.popup_open,
            selected_direction: direction_index(self.direction) as i32,
            popup_anchor_x: self.popup_anchor_x,
            pos,
        }
    }
}

fn sync_stitch_bar(state: &StitchSessionState) {
    crate::settings_ui::show_stitch_bar(state.bar_snapshot(None));
}

thread_local! {
    static ACTIVE_STITCH: RefCell<Option<StitchSessionState>> = const { RefCell::new(None) };
}

/// 当前是否存在正在运行的长截图会话。
pub fn is_active() -> bool {
    ACTIVE_STITCH.with(|slot| slot.borrow().is_some())
}

/// 启动长截图悬浮框、侧边实时缩略图预览窗与 Slint 控制工具栏。
pub fn spawn_stitch_session(owner: WindowHandle, rect: PhysicalRect) -> Result<(), PlatformError> {
    close_active_stitch();

    // 等待桌面合成器完成帧提交，确保刚关闭的全屏截图蒙层已从桌面表面移除，避免首帧误抓暗色蒙层残影。
    wait_compositor_frame();
    wait_compositor_frame();

    let first_frame = capture_region(rect)
        .map_err(|err| PlatformError::Native(format!("initial capture failed: {err}")))?;
    let direction = StitchDirection::Vertical;
    let stitcher = ScrollStitcher::with_direction(&first_frame, direction);

    let frame = HollowFrameWindow::new(rect, ACCENT);
    let scale = scale_factor_for_rect(rect);
    let bar_w = (378.0 * scale).round() as i32;
    let bar_h = (54.0 * scale).round() as i32;
    let (bar_x, bar_y) = compute_floating_bar_pos(rect, bar_w, bar_h, scale);
    let bar_rect = PhysicalRect::new(bar_x, bar_y, bar_w as u32, bar_h as u32);

    let bounds = monitor_work_area_for_rect(rect);
    let preview = PreviewMetrics::compute(rect, direction, scale, bar_rect, bounds);

    let esc_guard = GlobalEscGuard::register(owner, HOTKEY_ESC_STITCH);
    let preview_bgra = vec![0u8; preview.max_buffer_bytes()];
    let capture_timer = slint::Timer::default();
    capture_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(CAPTURE_TICK_MS),
        on_capture_timer,
    );

    let mut state = StitchSessionState {
        rect,
        scale,
        _frame: frame,
        preview_hwnd_raw: 0,
        bar_hwnd_raw: 0,
        popup_hwnd_raw: 0,
        bar_rect,
        esc_guard,
        preview,
        preview_bgra,
        direction,
        stitcher,
        auto_scroll: AutoScrollController::new(Instant::now()),
        capture_err_logged: false,
        dragging_bar: false,
        popup_open: false,
        popup_anchor_x: 0.0,
        capture_timer,
    };
    let init_snap = state.bar_snapshot(Some((bar_x, bar_y)));
    let preview_snap = build_preview_snapshot(&mut state);
    ACTIVE_STITCH.with(|slot| *slot.borrow_mut() = Some(state));
    crate::settings_ui::show_stitch_bar(init_snap);
    crate::settings_ui::show_stitch_preview(preview_snap);

    info!(
        width = rect.width,
        height = rect.height,
        "started long screenshot session"
    );
    Ok(())
}

fn close_active_stitch() {
    crate::settings_ui::hide_stitch_bar();
    let old = ACTIVE_STITCH.with(|slot| slot.borrow_mut().take());
    if let Some(mut state) = old {
        state.capture_timer.stop();
        state.auto_scroll.stop();
        drop(state);
        crate::memory::reclaim_after_transient_close();
    }
}

fn direction_index(direction: StitchDirection) -> usize {
    match direction {
        StitchDirection::Vertical => 0,
        StitchDirection::Horizontal => 1,
    }
}

fn switch_stitch_direction(state: &mut StitchSessionState, new_dir: StitchDirection) {
    state.popup_open = false;
    if new_dir == state.direction {
        sync_stitch_bar(state);
        return;
    }

    if state.auto_scroll.is_active() {
        state.auto_scroll.stop();
    }
    state.direction = new_dir;

    if let Ok(fresh) = capture_region(state.rect) {
        state.stitcher = ScrollStitcher::with_direction(&fresh, new_dir);
    }

    let bounds = monitor_work_area_for_rect(state.rect);
    state.preview =
        PreviewMetrics::compute(state.rect, new_dir, state.scale, state.bar_rect, bounds);
    let min_bytes = state.preview.max_buffer_bytes();
    if state.preview_bgra.len() < min_bytes {
        state.preview_bgra.resize(min_bytes, 0);
    }
    sync_preview_window(state);
    sync_stitch_bar(state);
    info!(
        direction = new_dir.label(),
        "switched long screenshot direction"
    );
}

fn export_snapshot() -> Option<CapturedFrame> {
    ACTIVE_STITCH.with(|slot| slot.borrow().as_ref().map(|s| s.stitcher.snapshot()))
}

/// 直接向选区中心下的目标窗口投递平滑滚轮消息（纵向 `WM_MOUSEWHEEL` / 横向 `WM_MOUSEHWHEEL`），
/// 全程不移动系统鼠标指针，彻底消除光标闪烁；返回是否成功投递至非本应用的目标窗口。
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

fn sync_preview_window(state: &mut StitchSessionState) {
    let (nx, ny, nw, nh) = state.preview.desired_rect(
        state.stitcher.total_width(),
        state.stitcher.total_height(),
        state.scale,
    );
    state.preview.x = nx;
    state.preview.y = ny;
    state.preview.width = nw;
    state.preview.height = nh;
    crate::settings_ui::show_stitch_preview(build_preview_snapshot(state));
}

fn build_preview_snapshot(state: &mut StitchSessionState) -> StitchPreviewSnapshot {
    let w = state.preview.width.max(1);
    let h = state.preview.height.max(1);
    let border = (2.0 * state.scale).round().max(2.0) as i32;

    let total_w = state.stitcher.total_width().max(1) as usize;
    let total_h = state.stitcher.total_height().max(1) as usize;
    let frame_w = state.stitcher.frame_width().max(1) as usize;
    let frame_h = state.stitcher.frame_height().max(1) as usize;

    let (src_axis_start, src_axis_len) = match state.direction {
        StitchDirection::Vertical => {
            let visible_src_h = ((h as u64 * total_w as u64) / w.max(1) as u64).max(1) as usize;
            if total_h <= visible_src_h {
                (0, total_h)
            } else {
                (total_h - visible_src_h, visible_src_h)
            }
        }
        StitchDirection::Horizontal => {
            let visible_src_w = ((w as u64 * total_h as u64) / h.max(1) as u64).max(1) as usize;
            if total_w <= visible_src_w {
                (0, total_w)
            } else {
                (total_w - visible_src_w, visible_src_w)
            }
        }
    };

    let byte_len = (w as usize) * (h as usize) * 4;
    if state.preview_bgra.len() < byte_len {
        state.preview_bgra.resize(byte_len, 0);
    }
    let slice = &mut state.preview_bgra[..byte_len];

    state.stitcher.render_preview_into(
        slice,
        w as usize,
        0,
        0,
        w as usize,
        h as usize,
        src_axis_start,
        src_axis_len,
    );

    {
        let mut surface = Surface::new(w as usize, h as usize, slice);
        surface.fill_rect(0, 0, w, border, ACCENT);
        surface.fill_rect(0, h - border, w, border, ACCENT);
        surface.fill_rect(0, 0, border, h, ACCENT);
        surface.fill_rect(w - border, 0, border, h, ACCENT);

        match state.direction {
            StitchDirection::Vertical => {
                let cur_h = ((frame_h as u64 * h as u64) / src_axis_len.max(1) as u64)
                    .clamp(border as u64 * 4, h as u64) as i32;
                let cur_y = (h - cur_h).max(0);
                surface.fill_rect(0, cur_y, w, border, SUCCESS_GREEN);
                surface.fill_rect(0, h - border, w, border, SUCCESS_GREEN);
                surface.fill_rect(0, cur_y, border, cur_h, SUCCESS_GREEN);
                surface.fill_rect(w - border, cur_y, border, cur_h, SUCCESS_GREEN);
            }
            StitchDirection::Horizontal => {
                let cur_w = ((frame_w as u64 * w as u64) / src_axis_len.max(1) as u64)
                    .clamp(border as u64 * 4, w as u64) as i32;
                let cur_x = (w - cur_w).max(0);
                surface.fill_rect(cur_x, 0, cur_w, border, SUCCESS_GREEN);
                surface.fill_rect(cur_x, h - border, cur_w, border, SUCCESS_GREEN);
                surface.fill_rect(cur_x, 0, border, h, SUCCESS_GREEN);
                surface.fill_rect(w - border, 0, border, h, SUCCESS_GREEN);
            }
        }
    }

    StitchPreviewSnapshot {
        x: state.preview.x,
        y: state.preview.y,
        width: w as u32,
        height: h as u32,
        bgra: slice.to_vec(),
    }
}

/// 由主线程 `WM_HOTKEY` 转发，处理长截图会话内的全局 Esc 取消。
pub fn handle_esc_hotkey() {
    if is_active() {
        close_active_stitch();
    }
}

/// 处理来自 Slint 长截图工具栏的交互事件（由主控制器消息总线转发）。
pub(crate) fn handle_bar_event(event: StitchBarEvent) {
    match event {
        StitchBarEvent::Escape => close_active_stitch(),
        StitchBarEvent::DragStarted => {
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.popup_open = false;
                    state.dragging_bar = true;
                    sync_stitch_bar(state);
                }
            });
        }
        StitchBarEvent::DragEnded => {
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.dragging_bar = false;
                }
            });
        }
        StitchBarEvent::DismissPopup => {
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if state.popup_open {
                        state.popup_open = false;
                        sync_stitch_bar(state);
                    }
                }
            });
        }
        StitchBarEvent::HwndsChanged {
            bar,
            bar_hwnd,
            popup_hwnd,
            preview_hwnd,
        } => {
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.bar_rect = bar;
                    state.bar_hwnd_raw = bar_hwnd;
                    state.popup_hwnd_raw = popup_hwnd;
                    state.preview_hwnd_raw = preview_hwnd;
                }
            });
        }
        StitchBarEvent::SelectDirection(idx) => {
            ACTIVE_STITCH.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if let Some(&dir) = DIRECTION_OPTIONS.get(idx) {
                        switch_stitch_direction(state, dir);
                    }
                }
            });
        }
        StitchBarEvent::Button { kind, anchor_x } => match kind.as_str() {
            "direction" => {
                ACTIVE_STITCH.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut() {
                        state.popup_open = !state.popup_open;
                        state.popup_anchor_x = anchor_x;
                        sync_stitch_bar(state);
                    }
                });
            }
            "auto_scroll" => {
                ACTIVE_STITCH.with(|slot| {
                    if let Some(state) = slot.borrow_mut().as_mut() {
                        state.popup_open = false;
                        if !state.auto_scroll.is_active() {
                            let target = AutoScrollTarget {
                                rect: state.rect,
                                direction: state.direction,
                                excluded: [
                                    state.bar_hwnd_raw,
                                    state.preview_hwnd_raw,
                                    state.popup_hwnd_raw,
                                    0,
                                    0,
                                ],
                            };
                            state.auto_scroll.start(target, Instant::now());
                        } else {
                            state.auto_scroll.stop();
                        }
                        sync_stitch_bar(state);
                    }
                });
            }
            "annotate" => {
                let frame = ACTIVE_STITCH.with(|slot| {
                    let slot = slot.borrow();
                    let state = slot.as_ref()?;
                    let mut frame = state.stitcher.snapshot();
                    frame.bounds.x = state.rect.x;
                    frame.bounds.y = state.rect.y;
                    Some(frame)
                });
                if let Some(frame) = frame {
                    close_active_stitch();
                    if let Err(err) = image_editor::open_image_editor(frame) {
                        error!("failed to open long screenshot image editor: {err}");
                    }
                }
            }
            "pin" => {
                if let Some(frame) = export_snapshot() {
                    close_active_stitch();
                    if let Err(err) = pin::spawn_pin_window(frame) {
                        error!("failed to pin stitched image: {err}");
                    }
                }
            }
            "save" => {
                if let Some(frame) = export_snapshot() {
                    close_active_stitch();
                    match save_png_with_dialog(WindowHandle::NONE, &frame) {
                        Ok(Some(path)) => info!(?path, "saved stitched PNG"),
                        Ok(None) => {}
                        Err(err) => error!("failed to save stitched PNG: {err}"),
                    }
                }
            }
            "copy" => {
                if let Some(frame) = export_snapshot() {
                    close_active_stitch();
                    if let Err(err) = write_image_to_clipboard(&frame) {
                        error!("failed to copy stitched image: {err}");
                    }
                }
            }
            "cancel" => close_active_stitch(),
            _ => {}
        },
    }
}

fn on_capture_timer() {
    let mut should_close = false;
    ACTIVE_STITCH.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            if state.esc_guard.poll_fallback_pressed() {
                should_close = true;
                return;
            }
            if state.dragging_bar {
                return;
            }
            match capture_region(state.rect) {
                Ok(frame) => {
                    let now = Instant::now();
                    match state.stitcher.add_frame(&frame) {
                        StitchUpdate::Appended { .. } => {
                            state.auto_scroll.note_appended(now);
                            sync_stitch_bar(state);
                            sync_preview_window(state);
                        }
                        _ if state.auto_scroll.is_idle_timeout(now) => {
                            state.auto_scroll.stop();
                            sync_stitch_bar(state);
                        }
                        _ => {}
                    }
                }
                Err(err) => {
                    if !state.capture_err_logged {
                        state.capture_err_logged = true;
                        warn!("long screenshot capture_region failed: {err}");
                    }
                }
            }
        }
    });
    if should_close {
        close_active_stitch();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_metrics_supports_vertical_and_horizontal_growth() {
        let rect = PhysicalRect::new(400, 300, 600, 400);
        let bar = PhysicalRect::new(450, 710, 460, 50);

        let primary = PhysicalRect::new(0, 0, 1920, 1080);
        let v = PreviewMetrics::compute(rect, StitchDirection::Vertical, 1.0, bar, primary);
        assert!(v.x + v.width <= rect.x);
        let (_, y1, w1, h1) = v.desired_rect(600, 400, 1.0);
        let (_, y2, w2, h2) = v.desired_rect(600, 1200, 1.0);
        assert_eq!(w1, w2);
        assert!(h2 > h1);
        assert!(y2 < y1);

        let h = PreviewMetrics::compute(rect, StitchDirection::Horizontal, 1.0, bar, primary);
        assert!(h.y + h.height <= rect.y);
        let (hx1, hy1, hw1, hh1) = h.desired_rect(600, 400, 1.0);
        let (hx2, hy2, hw2, hh2) = h.desired_rect(1800, 400, 1.0);
        assert_eq!(hx1, hx2);
        assert_eq!(hy1, hy2);
        assert_eq!(hh1, hh2);
        assert!(hw2 > hw1);
        assert!(hw2 <= h.max_width);

        // 副屏（右扩展屏 x >= 1920）下的预览窗应停靠在副屏工作区内，不能被拉回主屏。
        let secondary = PhysicalRect::new(1920, 0, 1920, 1040);
        let s_rect = PhysicalRect::new(2200, 200, 600, 400);
        let s_bar = PhysicalRect::new(2250, 610, 460, 50);
        let sv = PreviewMetrics::compute(s_rect, StitchDirection::Vertical, 1.0, s_bar, secondary);
        assert!(sv.x >= secondary.x && sv.x + sv.width <= secondary.right());
    }

    #[test]
    fn auto_scroll_driver_locks_smooth_mode_and_falls_back_to_send_input() {
        let t0 = Instant::now();
        let mut drv = AutoScrollDriver::new(t0);
        drv.start(t0);

        // 起步 2 帧柔和斜坡后立即进入 60Hz 均匀微步模式
        assert_eq!(drv.next_wheel_step(t0), Some(ScrollCommand::PostMessage(6)));
        assert_eq!(
            drv.next_wheel_step(t0 + Duration::from_millis(16)),
            Some(ScrollCommand::PostMessage(8))
        );
        assert_eq!(
            drv.next_wheel_step(t0 + Duration::from_millis(32)),
            Some(ScrollCommand::PostMessage(SMOOTH_WHEEL_DELTA))
        );

        // 拼接实际产生位移后永久锁定 SmoothPost，即使超过 1050ms 也不降档卡顿
        drv.note_appended();
        assert_eq!(
            drv.next_wheel_step(t0 + Duration::from_millis(2000)),
            Some(ScrollCommand::PostMessage(SMOOTH_WHEEL_DELTA))
        );

        // 忽略 PostMessage 的 Win10 窗口（如 UWP/微信/Firefox）依次升级至 CoarsePost 与 SendInput 兜底
        let mut legacy = AutoScrollDriver::new(t0);
        legacy.start(t0);
        let mut hit_coarse_post = false;
        let mut hit_send_input = false;
        for tick in 1..=100 {
            let now = t0 + Duration::from_millis(tick * AUTO_SCROLL_TICK_MS);
            match legacy.next_wheel_step(now) {
                Some(ScrollCommand::PostMessage(COARSE_FULL_DELTA)) => hit_coarse_post = true,
                Some(ScrollCommand::SendInput(COARSE_FULL_DELTA)) => {
                    hit_send_input = true;
                    legacy.note_appended();
                }
                _ => {}
            }
        }
        assert!(hit_coarse_post);
        assert!(hit_send_input);
        assert_eq!(legacy.locked_mode, Some(ScrollStepMode::SendInputFallback));

        // 若 PostMessage 连续投递失败（如 UIPI 或窗口过滤），立即切换至 SendInput 兜底
        let mut blocked = AutoScrollDriver::new(t0);
        blocked.start(t0);
        blocked.note_post_failed();
        blocked.note_post_failed();
        blocked.note_post_failed();
        let mut escalated = false;
        for tick in 1..=12 {
            if matches!(
                blocked.next_wheel_step(t0 + Duration::from_millis(tick * AUTO_SCROLL_TICK_MS)),
                Some(ScrollCommand::SendInput(COARSE_FULL_DELTA))
            ) {
                escalated = true;
                break;
            }
        }
        assert!(escalated);
    }
}
