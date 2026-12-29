use std::mem::size_of;
use std::path::{Path, PathBuf};

use rustpin_core::CapturedFrame;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, FOS_FORCEFILESYSTEM,
    FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};

use crate::error::PlatformError;

/// RAII 初始化当前线程为 COM STA（供后台线程调用系统文件对话框使用）。
struct ComStaGuard {
    should_uninit: bool,
}

impl ComStaGuard {
    fn enter() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// 仅弹出 Windows 原生 PNG 保存对话框并返回用户选定路径（不阻塞在图像编码或写盘上）。
pub fn pick_save_png_path(owner: HWND) -> Result<Option<PathBuf>, PlatformError> {
    let _com = ComStaGuard::enter();
    let default_name = default_filename();
    let mut file_buf = vec![0u16; 1024];
    let encoded_name: Vec<u16> = default_name.encode_utf16().collect();
    file_buf[..encoded_name.len()].copy_from_slice(&encoded_name);

    let filter: Vec<u16> = "PNG Image (*.png)\0*.png\0All Files (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let def_ext: Vec<u16> = "png\0".encode_utf16().collect();
    let init_dir = default_pictures_dir();
    let init_dir_wide: Option<Vec<u16>> = init_dir.as_ref().map(|p| {
        p.to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    });

    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrInitialDir: init_dir_wide
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
        lpstrDefExt: PCWSTR(def_ext.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
        ..Default::default()
    };

    let accepted = unsafe { GetSaveFileNameW(&mut ofn).as_bool() };
    if !accepted {
        return Ok(None);
    }

    let len = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    Ok(Some(PathBuf::from(String::from_utf16_lossy(
        &file_buf[..len],
    ))))
}

pub fn save_png_with_dialog(
    owner: HWND,
    frame: &CapturedFrame,
) -> Result<Option<PathBuf>, PlatformError> {
    let Some(path) = pick_save_png_path(owner)? else {
        return Ok(None);
    };
    let png_bytes = frame.encode_png()?;
    std::fs::write(&path, png_bytes)?;
    Ok(Some(path))
}

/// 弹出 Windows 原生现代化文件夹选择对话框（`IFileOpenDialog` + `FOS_PICKFOLDERS`）。
pub fn pick_folder_dialog(owner: HWND, title: &str, initial_dir: Option<&Path>) -> Option<PathBuf> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = hr.is_ok();
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            return None;
        }

        let result = (|| -> Option<PathBuf> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let opts = dialog.GetOptions().ok()?;
            dialog
                .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                .ok()?;
            let title_h = HSTRING::from(title);
            let _ = dialog.SetTitle(&title_h);
            if let Some(dir) = initial_dir.filter(|p| p.is_dir()) {
                let dir_h = HSTRING::from(dir.as_os_str());
                if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&dir_h, None) {
                    let _ = dialog.SetFolder(&item);
                }
            }
            if dialog.Show(owner).is_err() {
                return None;
            }
            let item = dialog.GetResult().ok()?;
            let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path_str = raw.to_string().ok();
            CoTaskMemFree(Some(raw.0 as *const _));
            path_str.map(PathBuf::from)
        })();

        if should_uninit {
            CoUninitialize();
        }
        result
    }
}

/// 弹出 Windows 原生文件选择对话框（`filter` 使用双 `\0` 结尾，如 `"可执行文件 (*.exe)\0*.exe\0所有文件 (*.*)\0*.*\0\0"`）。
pub fn pick_file_dialog(
    owner: HWND,
    title: &str,
    filter: &str,
    initial_path: Option<&Path>,
) -> Option<PathBuf> {
    let mut file_buf = vec![0u16; 1024];
    let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let filter_wide: Vec<u16> = filter.encode_utf16().collect();
    let init_dir = initial_path.and_then(|p| {
        if p.is_dir() {
            Some(p.to_path_buf())
        } else {
            p.parent().filter(|par| par.is_dir()).map(Path::to_path_buf)
        }
    });
    let init_dir_wide: Option<Vec<u16>> = init_dir.as_ref().map(|p| {
        p.to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    });

    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter_wide.as_ptr()),
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrInitialDir: init_dir_wide
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
        lpstrTitle: PCWSTR(title_wide.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };

    if !unsafe { GetOpenFileNameW(&mut ofn).as_bool() } {
        return None;
    }
    let len = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&file_buf[..len])))
}

/// 弹出 Windows 原生文件保存对话框（用于配置备份导出等）。
pub fn save_file_dialog(
    owner: HWND,
    title: &str,
    filter: &str,
    def_ext: &str,
    default_name: &str,
    initial_dir: Option<&Path>,
) -> Option<PathBuf> {
    let mut file_buf = vec![0u16; 1024];
    let encoded_name: Vec<u16> = default_name.encode_utf16().collect();
    let copy_len = encoded_name.len().min(file_buf.len() - 1);
    file_buf[..copy_len].copy_from_slice(&encoded_name[..copy_len]);

    let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let filter_wide: Vec<u16> = filter.encode_utf16().collect();
    let def_ext_wide: Vec<u16> = def_ext.encode_utf16().chain(std::iter::once(0)).collect();
    let init_dir_wide: Option<Vec<u16>> = initial_dir.filter(|p| p.is_dir()).map(|p| {
        p.to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    });

    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter_wide.as_ptr()),
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrInitialDir: init_dir_wide
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
        lpstrTitle: PCWSTR(title_wide.as_ptr()),
        lpstrDefExt: PCWSTR(def_ext_wide.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
        ..Default::default()
    };

    if !unsafe { GetSaveFileNameW(&mut ofn).as_bool() } {
        return None;
    }
    let len = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&file_buf[..len])))
}

/// 返回当前本地时间的可读时间戳字符串（`YYYY-MM-DD_HH-MM-SS`），适合自动保存截图文件名。
pub fn local_datetime_stamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

fn default_filename() -> String {
    format!("RustPin_{}.png", local_datetime_stamp())
}

fn default_pictures_dir() -> Option<PathBuf> {
    let profile = std::env::var_os("USERPROFILE")?;
    let pictures = PathBuf::from(profile).join("Pictures");
    pictures.is_dir().then_some(pictures)
}
