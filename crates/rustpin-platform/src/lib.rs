pub mod clipboard;
pub mod dpi;
pub mod error;
pub mod hotkey;
pub mod instance;
pub mod monitor;
pub mod save;
pub mod tray;
pub mod window;

pub use clipboard::{write_image_to_clipboard, write_text_to_clipboard};
pub use dpi::enable_per_monitor_v2;
pub use error::PlatformError;
pub use hotkey::HotKeyRegistration;
pub use instance::SingleInstance;
pub use monitor::enumerate_monitors;
pub use save::save_png_with_dialog;
pub use tray::{TrayIcon, CMD_CAPTURE, CMD_EXIT, WM_TRAY_ICON};
pub use window::{collect_window_elements, enumerate_visible_windows, SnapWindow};
