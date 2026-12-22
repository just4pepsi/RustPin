//! 录屏完成后的结果窗口（已迁移至 Slint 跨平台声明式 UI）。
//!
//! 形态对齐飞书的录屏预览窗：独立的可缩放 / 可最大化窗口，标题「编辑录屏」，
//! 画面区展示录屏首帧，底部固定操作条 —— 播放（交给系统默认播放器）、打开文件夹、
//! 复制到剪贴板（右侧主按钮）。
//!
//! 刻意不内置视频播放器：接入 Media Foundation / AVFoundation 拓扑会显著增大单文件体积，
//! 与 RustPin 的体积目标冲突。

use std::path::{Path, PathBuf};
use std::process::Command;

/// 录屏结果窗口的数据来源。
pub struct RecordResult {
    pub path: PathBuf,
    pub duration_ms: u64,
    pub bytes: u64,
    pub frames: u32,
    pub dropped: u32,
    /// 首帧缩略图（BGRA，`width x height`），按窗口等比铺满画面区。
    pub thumbnail: Option<(u32, u32, Vec<u8>)>,
}

pub(crate) fn format_ms(ms: u64) -> String {
    let total = ms / 1000;
    format!("{:02}:{:02}", total / 60, total % 60)
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    }
}

pub(crate) fn format_meta(result: &RecordResult) -> String {
    let name = result
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| result.path.display().to_string());
    let mut meta = format!(
        "{name} · {} · {} · {} 帧",
        format_ms(result.duration_ms),
        format_bytes(result.bytes),
        result.frames
    );
    if result.dropped > 0 {
        meta.push_str(&format!(" · 丢 {} 帧", result.dropped));
    }
    meta
}

/// 显示录屏结果窗口；已有窗口会被替换。
pub fn show(result: RecordResult) {
    crate::settings_ui::show_record_result(result);
}

pub(crate) fn reveal_in_explorer(path: &Path) {
    let _ = rustpin_platform::reveal_in_file_manager(path);
}

/// 用系统默认播放器打开成品（不内置播放器以保持单文件体积）。
pub(crate) fn play_external(path: &Path) {
    #[cfg(target_os = "windows")]
    let _ = Command::new("explorer.exe").arg(path).spawn();
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(path).spawn();
}

/// 把文件路径写入系统剪贴板；Windows 使用 `CF_HDROP`，可直接粘贴到资源管理器 / 聊天软件。
#[cfg(target_os = "windows")]
pub(crate) fn copy_file_to_clipboard(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::CF_HDROP;
    use windows::Win32::UI::Shell::DROPFILES;

    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    wide.push(0);

    let header = std::mem::size_of::<DROPFILES>();
    let total = header + wide.len() * 2;

    unsafe {
        let Ok(handle) = GlobalAlloc(GMEM_MOVEABLE, total) else {
            return false;
        };
        let ptr = GlobalLock(handle);
        if ptr.is_null() {
            let _ = GlobalFree(handle);
            return false;
        }
        let drop = ptr as *mut DROPFILES;
        (*drop).pFiles = header as u32;
        (*drop).fWide = true.into();
        std::ptr::copy_nonoverlapping(
            wide.as_ptr().cast::<u8>(),
            (ptr as *mut u8).add(header),
            wide.len() * 2,
        );
        let _ = GlobalUnlock(handle);

        if OpenClipboard(HWND::default()).is_err() {
            let _ = GlobalFree(handle);
            return false;
        }
        let _ = EmptyClipboard();
        let ok = SetClipboardData(CF_HDROP.0 as u32, HANDLE(handle.0)).is_ok();
        let _ = CloseClipboard();
        if !ok {
            let _ = GlobalFree(handle);
        }
        ok
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn copy_file_to_clipboard(path: &Path) -> bool {
    rustpin_platform::write_text_to_clipboard(&path.to_string_lossy()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_duration_size_and_meta_summary() {
        assert_eq!(format_ms(65_000), "01:05");
        assert_eq!(format_bytes(512 * 1024), "512 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MB");

        let res = RecordResult {
            path: PathBuf::from("demo.mp4"),
            duration_ms: 12_300,
            bytes: 2 * 1024 * 1024,
            frames: 360,
            dropped: 2,
            thumbnail: None,
        };
        assert_eq!(
            format_meta(&res),
            "demo.mp4 · 00:12 · 2.0 MB · 360 帧 · 丢 2 帧"
        );
    }
}
