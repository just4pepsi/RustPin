pub mod color;
pub mod cursor;
pub mod error;
pub mod frame;
pub mod geometry;

pub use color::Rgba;
pub use cursor::CapturedCursor;
pub use error::CoreError;
pub use frame::{
    apply_corner_radius_mask, copy_bgra_to_rgba_opaque, copy_bgra_to_rgba_opaque_rect,
    darken_bgra_region, CapturedFrame,
};
pub use geometry::{virtual_bounds, MonitorInfo, PhysicalPoint, PhysicalRect};
