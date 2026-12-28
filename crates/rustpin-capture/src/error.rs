use thiserror::Error;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("no active display monitors found")]
    NoMonitors,

    #[error("invalid capture region")]
    InvalidRegion,

    #[cfg(target_os = "windows")]
    #[error("DXGI desktop duplication unavailable: {0}")]
    DxgiUnavailable(String),

    #[cfg(target_os = "windows")]
    #[error("Windows capture error: {0}")]
    Win32(#[from] windows::core::Error),

    #[cfg(not(target_os = "windows"))]
    #[error("xcap capture error: {0}")]
    Xcap(String),

    #[error("core error: {0}")]
    Core(#[from] rustpin_core::CoreError),
}

#[cfg(not(target_os = "windows"))]
impl From<xcap::XCapError> for CaptureError {
    fn from(err: xcap::XCapError) -> Self {
        Self::Xcap(err.to_string())
    }
}
