//! Slint 录屏与长截图浮动控制条宿主模块。

mod record_bar;
mod stitch_bar;
#[cfg(target_os = "windows")]
mod stitch_preview;

pub(in crate::settings_ui) use record_bar::{
    hide_record_bar_on_slint_thread, raise_record_bar_topmost_on_slint_thread,
    show_record_bar_on_slint_thread,
};
pub(in crate::settings_ui) use stitch_bar::{
    hide_stitch_bar_on_slint_thread, show_stitch_bar_on_slint_thread,
    show_stitch_preview_on_slint_thread,
};
#[cfg(target_os = "windows")]
pub(in crate::settings_ui) use stitch_preview::WinStitchPreview;
