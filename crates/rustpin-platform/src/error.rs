//! 跨平台系统集成错误类型。

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("another instance of RustPin is already running")]
    AlreadyRunning,

    #[error("failed to register any global hotkey")]
    HotkeyRegistrationFailed,

    #[error("clipboard operation failed: {0}")]
    Clipboard(String),

    #[error("unsupported on this platform: {0}")]
    Unsupported(&'static str),

    #[error("platform error: {0}")]
    Native(String),

    #[cfg(target_os = "windows")]
    #[error("Win32 error: {0}")]
    Win32(#[from] windows::core::Error),

    #[error("core error: {0}")]
    Core(#[from] rustpin_core::CoreError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
