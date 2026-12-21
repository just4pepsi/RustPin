use thiserror::Error;

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("no active display monitors found")]
    NoMonitors,

    #[error("invalid capture region")]
    InvalidRegion,

    #[error("xcap capture error: {0}")]
    Xcap(String),

    #[error("core error: {0}")]
    Core(#[from] rustpin_core::CoreError),
}

impl From<xcap::XCapError> for CaptureError {
    fn from(err: xcap::XCapError) -> Self {
        Self::Xcap(err.to_string())
    }
}
