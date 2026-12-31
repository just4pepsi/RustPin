//! 设置中心主窗口构建、分分页回调绑定、配置同步与多屏定位辅助。

pub(in crate::settings_ui) mod callbacks;
pub(in crate::settings_ui) mod sync;
pub(in crate::settings_ui) mod window;
pub(in crate::settings_ui) mod window_pos;

pub(in crate::settings_ui) mod settings_helpers {
    pub(in crate::settings_ui) use super::sync::*;
    pub(in crate::settings_ui) use super::window_pos::*;
}

pub(in crate::settings_ui) use window as settings_window;
