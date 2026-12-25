//! 全屏截图选择与标注蒙层宿主模块。
//!
//! 架构分层：
//! - **核心状态与像素绘制 100% 跨平台共享**：[`OverlayShared`]、[`CaptureSession`]、增量脏区引擎与
//!   `parley + swash` 文字渲染在 Windows / macOS 间完全一致；
//! - **Windows 宿主（`#[cfg(target_os = "windows")]`）**：在主线程同一 `winit` 消息循环中直接承载无边框置顶
//!   GDI `CreateDIBSection` + 脏区 `BitBlt` 窗口池。彻底规避 WGL OpenGL 全屏无边框窗口触发 GPU 驱动
//!   Exclusive Fullscreen / DirectFlip / G-Sync 切屏导致的 **F1 启动与 Esc 退出黑屏**，同时免去
//!   `BGRA -> RGBA` 转码与每帧全屏纹理上传，恢复亚毫秒脏区刷新与高刷满帧体验；
//! - **非 Windows 宿主（macOS 等，`#[cfg(not(target_os = "windows"))]`）**：由 Slint [`OverlayWindow`] 承载并池化复用，
//!   在原地刷新 `SharedPixelBuffer` 前先解除旧图像引用以避免整帧堆拷贝。

#[cfg(target_os = "windows")]
#[path = "overlay_win.rs"]
mod imp;
#[cfg(not(target_os = "windows"))]
#[path = "overlay_slint.rs"]
mod imp;

pub(super) use imp::{
    close_overlay_on_slint_thread, open_overlay_on_slint_thread,
    release_idle_overlay_buffers_on_slint_thread, wake_overlay_on_slint_thread, OverlaySlot,
    PooledOverlayWindow,
};
