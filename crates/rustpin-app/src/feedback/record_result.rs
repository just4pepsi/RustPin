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

/// 弹出系统「另存为」对话框并将录制成品移动至新路径（跨盘符自动回落复制+删除，避免丢失原文件）。
///
/// 返回 `Ok(Some(new_path))` 表示用户确认并移动成功，`Ok(None)` 表示用户取消对话框。
pub(crate) fn prompt_move_recording_as(
    owner: rustpin_platform::WindowHandle,
    src_path: &Path,
) -> std::io::Result<Option<PathBuf>> {
    let is_gif = src_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
    let (filter, def_ext) = if is_gif {
        ("GIF 动图 (*.gif)\0*.gif\0所有文件 (*.*)\0*.*\0\0", "gif")
    } else {
        ("MP4 视频 (*.mp4)\0*.mp4\0所有文件 (*.*)\0*.*\0\0", "mp4")
    };
    let default_name = src_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("RustPin_Record.{def_ext}"));
    let initial_dir = src_path.parent();

    let Some(dest_path) = rustpin_platform::save_file_dialog(
        owner,
        "另存为录屏",
        filter,
        def_ext,
        &default_name,
        initial_dir,
    ) else {
        return Ok(None);
    };

    if dest_path == src_path {
        return Ok(Some(dest_path));
    }
    if let Some(parent) = dest_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::rename(src_path, &dest_path).is_err() {
        std::fs::copy(src_path, &dest_path)?;
        let _ = std::fs::remove_file(src_path);
    }
    Ok(Some(dest_path))
}

/// 用系统默认播放器打开成品（不内置播放器以保持单文件体积）。
pub(crate) fn play_external(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("explorer.exe")
            .arg(path)
            .creation_flags(0x0800_0000)
            .spawn();
    }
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
