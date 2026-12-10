use std::mem::size_of;
use std::path::PathBuf;

use rustpin_core::CapturedFrame;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};

use crate::error::PlatformError;

pub fn save_png_with_dialog(
    owner: HWND,
    frame: &CapturedFrame,
) -> Result<Option<PathBuf>, PlatformError> {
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
    let path = PathBuf::from(String::from_utf16_lossy(&file_buf[..len]));
    let png_bytes = frame.encode_png()?;
    std::fs::write(&path, png_bytes)?;
    Ok(Some(path))
}

fn default_filename() -> String {
    let t = unsafe { GetLocalTime() };
    format!(
        "RustPin_{:04}{:02}{:02}_{:02}{:02}{:02}.png",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

fn default_pictures_dir() -> Option<PathBuf> {
    let profile = std::env::var_os("USERPROFILE")?;
    let pictures = PathBuf::from(profile).join("Pictures");
    pictures.is_dir().then_some(pictures)
}
