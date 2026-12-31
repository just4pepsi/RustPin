//! 设置中心各分页的 Slint 回调绑定模块。

mod appearance;
mod config;
mod ocr_trans;
mod shortcuts_update;

pub(super) use appearance::bind_appearance_callbacks;
pub(super) use config::bind_config_callbacks;
pub(super) use ocr_trans::bind_ocr_and_translate_callbacks;
pub(super) use shortcuts_update::bind_shortcuts_and_update_callbacks;
pub(in crate::settings_ui) use shortcuts_update::start_update_download_for_win;
