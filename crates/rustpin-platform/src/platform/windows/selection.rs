//! Windows 前台窗口划选文本抓取（UIA 优先 + 静默 Ctrl+C 兜底与剪贴板无损还原）。
//!
//! 执行顺序：
//! 1. 过滤自身进程窗口与桌面壳窗口，避免误操作；
//! 2. 优先通过 UI Automation `TextPattern::GetSelection` 无侵入读取焦点控件选区（零剪贴板触碰）；
//! 3. 对未暴露 UIA 选区的应用（如 Electron / 微信 / 部分浏览器网页）回退到静默 `Ctrl+C`：
//!    - 跳过终端类窗口，防止发送 `Ctrl+C` 误触发 `SIGINT` 中断终端命令；
//!    - 先快照当前剪贴板安全格式，再释放修饰键并发送 `Ctrl+C`，轮询剪贴板序号变化后读取新文本；
//!    - 仅当剪贴板序号确实发生变化时立即还原原始剪贴板内容，最大限度避免打扰用户剪贴板。

use std::mem::size_of;
use std::ptr::copy_nonoverlapping;
use std::thread;
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_C, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT,
    VK_RWIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
};

const CF_TEXT: u32 = 1;
const CF_OEMTEXT: u32 = 7;
const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;

/// 单次划词取词最大字符数上限，避免误全选超大文档导致翻译卡顿。
const MAX_SELECTED_CHARS: usize = 8000;
/// 剪贴板单格式备份体积上限（32 MB），防止超大未压缩位图占用过高内存。
const MAX_BACKUP_FORMAT_BYTES: usize = 32 * 1024 * 1024;
/// 释放热键修饰键的最大等待时长。
const MODIFIER_SETTLE_BUDGET: Duration = Duration::from_millis(90);
/// 模拟 Ctrl+C 后等待目标窗口写入剪贴板的最大时长。
const COPY_WAIT_BUDGET: Duration = Duration::from_millis(180);

struct ComGuard(bool);

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

struct ClipboardLock;

impl ClipboardLock {
    /// 目标应用写入剪贴板期间可能短暂占用锁，按短退避重试打开剪贴板。
    fn open_with_retry() -> Option<Self> {
        for attempt in 0..8 {
            if unsafe { OpenClipboard(HWND::default()) }.is_ok() {
                return Some(Self);
            }
            if attempt + 1 < 8 {
                thread::sleep(Duration::from_millis(10));
            }
        }
        None
    }
}

impl Drop for ClipboardLock {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

struct ClipboardBackup {
    entries: Vec<(u32, Vec<u8>)>,
}

/// 尝试抓取当前前台窗口中用户鼠标划选的文本。
///
/// 优先使用 UIA `TextPattern` 无侵入读取；若未取到且前台窗口非终端/桌面壳，则静默模拟
/// `Ctrl+C` 获取选区并立即还原原剪贴板内容。无任何选中文本时返回 `None`。
pub fn capture_selected_text() -> Option<String> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }

    // 忽略本进程自身窗口（例如快捷翻译浮窗或设置窗口正处于焦点）。
    let mut fg_pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut fg_pid)) };
    if fg_pid == 0 || fg_pid == unsafe { GetCurrentProcessId() } {
        return None;
    }

    let class_name = window_class_name(hwnd);
    if is_ignored_shell_class(&class_name) {
        return None;
    }

    // 1. 无侵入 UIA 选区读取（零剪贴板触碰，终端与原生控件优先走此路径）。
    if let Some(text) = try_read_uia_selection() {
        return Some(text);
    }

    // 2. 终端窗口严禁发送合成 Ctrl+C，防止无选区时误触发 SIGINT 中断用户命令。
    if is_terminal_window_class(&class_name) {
        return None;
    }

    // 3. 静默模拟 Ctrl+C 兜底，并无损还原原有剪贴板。
    try_read_via_ctrl_c()
}

fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    if len == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len])
}

/// 过滤桌面背景与系统任务栏等无正文可选的壳窗口类名。
fn is_ignored_shell_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}

/// 识别常见终端窗口类名，避免向终端发送合成 Ctrl+C 导致 SIGINT。
fn is_terminal_window_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "ConsoleWindowClass"
            | "CASCADIA_HOSTING_WINDOW_CLASS"
            | "mintty"
            | "PuTTY"
            | "VirtualConsoleClass"
            | "WezTerm"
            | "Alacritty"
            | "Ghostty"
    )
}

/// 规范化划选文本：去除首尾空白、过滤空串并限制过长文本。
fn normalize_selected_text(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() <= MAX_SELECTED_CHARS {
        return Some(trimmed.to_string());
    }
    Some(trimmed.chars().take(MAX_SELECTED_CHARS).collect())
}

fn try_read_uia_selection() -> Option<String> {
    let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let _guard = ComGuard(com_ok);

    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let focused = unsafe { automation.GetFocusedElement() }.ok()?;
    let pattern: IUIAutomationTextPattern =
        unsafe { focused.GetCurrentPatternAs(UIA_TextPatternId) }.ok()?;
    let ranges = unsafe { pattern.GetSelection() }.ok()?;
    let count = unsafe { ranges.Length() }.ok()?;
    if count <= 0 {
        return None;
    }

    let mut parts = Vec::new();
    let mut remaining = MAX_SELECTED_CHARS as i32;
    for i in 0..count.min(16) {
        if remaining <= 0 {
            break;
        }
        let Ok(range) = (unsafe { ranges.GetElement(i) }) else {
            continue;
        };
        let Ok(bstr) = (unsafe { range.GetText(remaining) }) else {
            continue;
        };
        let piece = bstr.to_string();
        if !piece.trim().is_empty() {
            remaining -= piece.chars().count() as i32;
            parts.push(piece);
        }
    }

    if parts.is_empty() {
        return None;
    }
    normalize_selected_text(&parts.join("\n"))
}

fn try_read_via_ctrl_c() -> Option<String> {
    let backup = snapshot_clipboard();
    let seq_before = unsafe { GetClipboardSequenceNumber() };

    wait_for_hotkey_modifiers_settle();
    send_ctrl_c_inputs();

    // 轮询剪贴板序号变化，一旦目标窗口写入新选区立即读取。
    let deadline = Instant::now() + COPY_WAIT_BUDGET;
    let mut changed = false;
    while Instant::now() < deadline {
        if unsafe { GetClipboardSequenceNumber() } != seq_before {
            changed = true;
            break;
        }
        thread::sleep(Duration::from_millis(12));
    }

    if !changed {
        return None;
    }

    // 部分应用（如浏览器/Electron）会连续写入多个格式，短暂等待确保 CF_UNICODETEXT 落盘。
    thread::sleep(Duration::from_millis(12));
    let captured = read_clipboard_unicode_text();

    if let Some(bak) = backup {
        restore_clipboard(&bak);
    }

    captured.and_then(|s| normalize_selected_text(&s))
}

#[inline]
fn is_vk_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(i32::from(vk.0)) < 0 }
}

/// 等待用户快速松开热键修饰键与 C 键，减少需要强制注入抬起事件的情况。
fn wait_for_hotkey_modifiers_settle() {
    let deadline = Instant::now() + MODIFIER_SETTLE_BUDGET;
    while Instant::now() < deadline {
        let held = is_vk_down(VK_LMENU)
            || is_vk_down(VK_RMENU)
            || is_vk_down(VK_LSHIFT)
            || is_vk_down(VK_RSHIFT)
            || is_vk_down(VK_LWIN)
            || is_vk_down(VK_RWIN)
            || is_vk_down(VK_C);
        if !held {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[inline]
fn key_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    Default::default()
                },
                ..Default::default()
            },
        },
    }
}

/// 原子化注入 `Ctrl+C`：先按下 `LCtrl` 再抬起仍在按住的 `Alt/Shift/Win`，避免 `Alt` 抬起误激活菜单栏。
fn send_ctrl_c_inputs() {
    let mut inputs: Vec<INPUT> = Vec::with_capacity(12);

    // 先按下左 Ctrl，掩蔽随后可能注入的 Alt 抬起事件，防止目标程序弹出顶部菜单栏焦点。
    if !is_vk_down(VK_LCONTROL) {
        inputs.push(key_input(VK_LCONTROL, false));
    }
    for vk in [
        VK_LMENU,
        VK_RMENU,
        VK_LSHIFT,
        VK_RSHIFT,
        VK_LWIN,
        VK_RWIN,
        VK_RCONTROL,
        VK_C,
    ] {
        if is_vk_down(vk) {
            inputs.push(key_input(vk, true));
        }
    }

    inputs.push(key_input(VK_C, false));
    inputs.push(key_input(VK_C, true));
    inputs.push(key_input(VK_LCONTROL, true));

    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

fn read_clipboard_unicode_text() -> Option<String> {
    let _lock = ClipboardLock::open_with_retry()?;
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }.is_err() {
        return None;
    }
    unsafe {
        let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
        let hmem = HGLOBAL(handle.0);
        let size = GlobalSize(hmem);
        if size < 2 {
            return None;
        }
        let ptr = GlobalLock(hmem) as *const u16;
        if ptr.is_null() {
            return None;
        }
        let slice = std::slice::from_raw_parts(ptr, size / 2);
        let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        let text = String::from_utf16_lossy(&slice[..len]);
        let _ = GlobalUnlock(hmem);
        Some(text)
    }
}

/// 备份剪贴板中所有安全的 `HGLOBAL` 格式（文本、位图、PNG、HTML、文件列表），跳过 GDI 句柄格式。
fn snapshot_clipboard() -> Option<ClipboardBackup> {
    let _lock = ClipboardLock::open_with_retry()?;
    let png_fmt = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    let html_fmt = unsafe { RegisterClipboardFormatW(w!("HTML Format")) };

    let mut candidate_formats = vec![
        CF_UNICODETEXT,
        CF_TEXT,
        CF_OEMTEXT,
        CF_DIBV5,
        CF_DIB,
        CF_HDROP,
    ];
    if png_fmt != 0 {
        candidate_formats.push(png_fmt);
    }
    if html_fmt != 0 {
        candidate_formats.push(html_fmt);
    }

    let mut entries = Vec::new();
    for fmt in candidate_formats {
        if unsafe { IsClipboardFormatAvailable(fmt) }.is_err() {
            continue;
        }
        unsafe {
            let Ok(handle) = GetClipboardData(fmt) else {
                continue;
            };
            let hmem = HGLOBAL(handle.0);
            let size = GlobalSize(hmem);
            if size == 0 || size > MAX_BACKUP_FORMAT_BYTES {
                continue;
            }
            let ptr = GlobalLock(hmem) as *const u8;
            if ptr.is_null() {
                continue;
            }
            let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
            let _ = GlobalUnlock(hmem);
            entries.push((fmt, bytes));
        }
    }

    Some(ClipboardBackup { entries })
}

fn restore_clipboard(backup: &ClipboardBackup) {
    let Some(_lock) = ClipboardLock::open_with_retry() else {
        return;
    };
    unsafe {
        if EmptyClipboard().is_err() {
            return;
        }
        for (fmt, data) in &backup.entries {
            if data.is_empty() {
                continue;
            }
            let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, data.len()) else {
                continue;
            };
            let ptr = GlobalLock(hmem);
            if ptr.is_null() {
                let _ = GlobalFree(hmem);
                continue;
            }
            copy_nonoverlapping(data.as_ptr(), ptr as *mut u8, data.len());
            let _ = GlobalUnlock(hmem);
            if SetClipboardData(*fmt, HANDLE(hmem.0)).is_err() {
                let _ = GlobalFree(hmem);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_and_shell_class_filters_work() {
        assert!(is_terminal_window_class("ConsoleWindowClass"));
        assert!(is_terminal_window_class("CASCADIA_HOSTING_WINDOW_CLASS"));
        assert!(is_terminal_window_class("WezTerm"));
        assert!(!is_terminal_window_class("Chrome_WidgetWin_1"));
        assert!(!is_terminal_window_class("Notepad"));

        assert!(is_ignored_shell_class("Progman"));
        assert!(is_ignored_shell_class("WorkerW"));
        assert!(is_ignored_shell_class("Shell_TrayWnd"));
        assert!(!is_ignored_shell_class("Chrome_WidgetWin_1"));
    }

    #[test]
    fn normalize_selected_text_trims_and_caps_length() {
        assert_eq!(normalize_selected_text("   \r\n\t  "), None);
        assert_eq!(
            normalize_selected_text("  hello world \n "),
            Some("hello world".to_string())
        );
        let huge = "字".repeat(MAX_SELECTED_CHARS + 50);
        let capped = normalize_selected_text(&huge).unwrap();
        assert_eq!(capped.chars().count(), MAX_SELECTED_CHARS);
    }
}
