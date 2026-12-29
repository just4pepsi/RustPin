//! macOS 原生文件/目录对话框实现（基于 `rfd`）。

use std::path::{Path, PathBuf};

use rfd::FileDialog;
use rustpin_core::CapturedFrame;

use crate::error::PlatformError;
use crate::filter::parse_file_filter;

pub fn pick_save_png_path(
    stamp: &str,
    default_dir: Option<&Path>,
) -> Result<Option<PathBuf>, PlatformError> {
    let mut dialog = FileDialog::new()
        .set_file_name(format!("RustPin_{stamp}.png"))
        .add_filter("PNG Image", &["png"]);
    if let Some(dir) = default_dir.filter(|p| p.is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    Ok(dialog.save_file())
}

pub fn save_png(
    frame: &CapturedFrame,
    stamp: &str,
    default_dir: Option<&Path>,
) -> Result<Option<PathBuf>, PlatformError> {
    let Some(path) = pick_save_png_path(stamp, default_dir)? else {
        return Ok(None);
    };
    let png_bytes = frame.encode_png()?;
    std::fs::write(&path, png_bytes)?;
    Ok(Some(path))
}

pub fn pick_folder(title: &str, initial_dir: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = FileDialog::new().set_title(title);
    if let Some(dir) = initial_dir.filter(|p| p.is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    dialog.pick_folder()
}

pub fn pick_file(title: &str, filter: &str, initial_path: Option<&Path>) -> Option<PathBuf> {
    let mut dialog = apply_filters(FileDialog::new().set_title(title), filter);
    if let Some(path) = initial_path {
        let dir = if path.is_dir() {
            Some(path)
        } else {
            path.parent().filter(|p| p.is_dir())
        };
        if let Some(d) = dir {
            dialog = dialog.set_directory(d);
        }
    }
    dialog.pick_file()
}

pub fn save_file(
    title: &str,
    filter: &str,
    _def_ext: &str,
    default_name: &str,
    initial_dir: Option<&Path>,
) -> Option<PathBuf> {
    let mut dialog = apply_filters(
        FileDialog::new()
            .set_title(title)
            .set_file_name(default_name),
        filter,
    );
    if let Some(dir) = initial_dir.filter(|p| p.is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    dialog.save_file()
}

fn apply_filters(mut dialog: FileDialog, filter: &str) -> FileDialog {
    for (label, exts) in parse_file_filter(filter) {
        let ext_refs: Vec<&str> = exts.iter().map(String::as_str).collect();
        dialog = dialog.add_filter(&label, &ext_refs);
    }
    dialog
}
