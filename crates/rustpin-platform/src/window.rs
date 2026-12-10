use std::collections::VecDeque;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustpin_core::PhysicalRect;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTreeWalker,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetLayeredWindowAttributes, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE,
    LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

const MAX_UIA_WINDOWS: usize = 8;
const MAX_ELEMENTS_PER_WINDOW: usize = 800;
const MAX_TOTAL_ELEMENTS: usize = 2000;
const MAX_UIA_DEPTH: u8 = 16;
const MAX_UIA_BUDGET: Duration = Duration::from_millis(550);

/// 按 Z 轴顺序保存的顶层窗口及其内部 UI 控件区域集合。
#[derive(Debug, Clone)]
pub struct SnapWindow {
    pub hwnd: isize,
    pub bounds: PhysicalRect,
    pub elements: Vec<PhysicalRect>,
}

struct EnumState {
    current_pid: u32,
    bounds: PhysicalRect,
    windows: Vec<SnapWindow>,
}

/// 按 Z 轴从前到后枚举当前桌面上所有可见顶层窗口的精确可视区域。
pub fn enumerate_visible_windows(virtual_bounds: PhysicalRect) -> Vec<SnapWindow> {
    let mut state = EnumState {
        current_pid: unsafe { GetCurrentProcessId() },
        bounds: virtual_bounds,
        windows: Vec::with_capacity(32),
    };

    unsafe {
        let _ = EnumWindows(
            Some(enum_window_proc),
            LPARAM(&mut state as *mut EnumState as isize),
        );
    }

    state.windows
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = unsafe { &mut *(lparam.0 as *mut EnumState) };

    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
        return BOOL(1);
    }

    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == state.current_pid {
        return BOOL(1);
    }

    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0 {
        return BOOL(1);
    }

    // 过滤完全透明的隐形分层窗口（如系统/显卡覆盖层），避免遮挡下方真实窗口。
    if (ex_style & WS_EX_LAYERED.0) != 0 {
        let mut alpha = 255u8;
        let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
        if unsafe { GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)) }
            .is_ok()
            && (flags.0 & LWA_ALPHA.0) != 0
            && alpha == 0
        {
            return BOOL(1);
        }
    }

    // 过滤 Win10/11 处于隐藏态或非当前虚拟桌面的 UWP 窗口。
    let mut cloaked = 0u32;
    let cloaked_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            size_of::<u32>() as u32,
        )
    }
    .is_ok();
    if cloaked_ok && cloaked != 0 {
        return BOOL(1);
    }

    // 跳过桌面背景容器，避免空桌面区域误吸附。
    let mut class_buf = [0u16; 64];
    let class_len = unsafe { GetClassNameW(hwnd, &mut class_buf) } as usize;
    if class_len > 0 {
        let class_name = String::from_utf16_lossy(&class_buf[..class_len]);
        if matches!(
            class_name.as_str(),
            "Progman" | "WorkerW" | "Windows.UI.Core.CoreWindow"
        ) {
            return BOOL(1);
        }
    }

    // 优先使用 DWM 扩展边框以剔除 Win10/11 的隐形阴影外框。
    let mut rect = RECT::default();
    let dwm_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut _,
            size_of::<RECT>() as u32,
        )
    }
    .is_ok();
    if !dwm_ok && unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return BOOL(1);
    }

    let left = rect.left.max(state.bounds.x);
    let top = rect.top.max(state.bounds.y);
    let right = rect.right.min(state.bounds.right());
    let bottom = rect.bottom.min(state.bounds.bottom());
    let width = right - left;
    let height = bottom - top;

    if width >= 16 && height >= 16 {
        state.windows.push(SnapWindow {
            hwnd: hwnd.0 as isize,
            bounds: PhysicalRect::new(left, top, width as u32, height as u32),
            elements: Vec::new(),
        });
    }

    BOOL(1)
}

struct ComGuard(bool);

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// 在后台线程中通过 Windows UI Automation 以 BFS 采集各顶层窗口内的可见子控件区域。
pub fn collect_window_elements(
    targets: &[(isize, PhysicalRect)],
    cancel: &AtomicBool,
) -> Vec<Vec<PhysicalRect>> {
    let mut results = vec![Vec::new(); targets.len()];
    if targets.is_empty() || cancel.load(Ordering::Relaxed) {
        return results;
    }

    let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let _guard = ComGuard(com_ok);

    let Ok(automation): Result<IUIAutomation, _> =
        (unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) })
    else {
        return results;
    };
    let Ok(walker) = (unsafe { automation.ControlViewWalker() }) else {
        return results;
    };

    let deadline = Instant::now() + MAX_UIA_BUDGET;
    let mut total_collected = 0usize;

    for (idx, &(hwnd_raw, win_bounds)) in targets.iter().take(MAX_UIA_WINDOWS).enumerate() {
        if cancel.load(Ordering::Relaxed)
            || Instant::now() >= deadline
            || total_collected >= MAX_TOTAL_ELEMENTS
        {
            break;
        }

        let Ok(root) = (unsafe { automation.ElementFromHandle(HWND(hwnd_raw as *mut _)) }) else {
            continue;
        };

        let remaining = MAX_TOTAL_ELEMENTS - total_collected;
        let budget = remaining.min(MAX_ELEMENTS_PER_WINDOW);
        let rects = collect_bfs(&walker, root, win_bounds, budget, deadline, cancel);
        total_collected += rects.len();
        results[idx] = rects;
    }

    results
}

fn collect_bfs(
    walker: &IUIAutomationTreeWalker,
    root: IUIAutomationElement,
    win_bounds: PhysicalRect,
    budget: usize,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Vec<PhysicalRect> {
    let mut out = Vec::with_capacity(64);
    let mut queue: VecDeque<(IUIAutomationElement, PhysicalRect, u8)> = VecDeque::with_capacity(64);
    queue.push_back((root, win_bounds, 0));

    while let Some((node, parent_rect, depth)) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) || Instant::now() >= deadline || out.len() >= budget {
            break;
        }
        if depth >= MAX_UIA_DEPTH {
            continue;
        }

        let mut child_opt = unsafe { walker.GetFirstChildElement(&node) }.ok();
        while let Some(child) = child_opt {
            if cancel.load(Ordering::Relaxed) || Instant::now() >= deadline || out.len() >= budget {
                break;
            }

            let next = unsafe { walker.GetNextSiblingElement(&child) }.ok();

            let offscreen = unsafe { child.CurrentIsOffscreen() }
                .map(|b| b.as_bool())
                .unwrap_or(false);
            if !offscreen {
                let mut child_rect = parent_rect;
                let mut should_descend = true;
                if let Ok(r) = unsafe { child.CurrentBoundingRectangle() } {
                    let left = r.left.max(win_bounds.x);
                    let top = r.top.max(win_bounds.y);
                    let right = r.right.min(win_bounds.right());
                    let bottom = r.bottom.min(win_bounds.bottom());
                    let w = right - left;
                    let h = bottom - top;

                    if w >= 12 && h >= 12 {
                        let rect = PhysicalRect::new(left, top, w as u32, h as u32);
                        child_rect = rect;
                        // 跳过与顶层窗口或父容器完全重合的包装节点，避免 Electron 深层 DOM 消耗预算。
                        if rect != win_bounds && rect != parent_rect {
                            out.push(rect);
                        }
                        should_descend = w >= 32 && h >= 32;
                    }
                }
                if should_descend {
                    queue.push_back((child, child_rect, depth + 1));
                }
            }

            child_opt = next;
        }
    }

    out
}
