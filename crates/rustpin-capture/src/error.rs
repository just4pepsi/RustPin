use thiserror::Error;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("no active display monitors found")]
    NoMonitors,

    #[error("DXGI desktop duplication unavailable: {0}")]
    DxgiUnavailable(String),

    #[error("Win32 capture error: {0}")]
    Win32(#[from] windows::core::Error),

    #[error("core error: {0}")]
    Core(#[from] rustpin_core::CoreError),
}
