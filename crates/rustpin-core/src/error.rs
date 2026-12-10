use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid frame dimensions: {width}x{height} (buffer len {buffer_len})")]
    InvalidDimensions {
        width: u32,
        height: u32,
        buffer_len: usize,
    },

    #[error("failed to encode PNG: {0}")]
    EncodePng(#[from] png::EncodingError),
}
