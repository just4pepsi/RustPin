//! Windows 区域采集后端（DXGI Desktop Duplication 与常驻 DIB GDI）。

pub(crate) mod dxgi;
pub(crate) mod gdi;

pub(crate) use dxgi::DxgiRegionCapturer;
pub(crate) use gdi::GdiRegionCapturer;
