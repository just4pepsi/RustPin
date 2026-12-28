//! 本地 MMMojo OCR 跨平台门面。
//!
//! 仅在 Windows 下编译 `win` 子模块（包含 `LoadLibraryW` / Win32 句柄逻辑）；
//! 其他平台编译轻量不可用桩实现，不引入任何 Windows 依赖。

#[cfg(target_os = "windows")]
mod win;
#[cfg(target_os = "windows")]
use win as imp;

#[cfg(target_os = "windows")]
pub(crate) use imp::{find_v4_host_exe, platform_mojo_dll_name};
#[cfg(target_os = "windows")]
pub use imp::{
    recognize_image_native, resolve_native_launch, shutdown_idle_session, NativeLaunchSpec,
    NativeOcrProtocol,
};

#[cfg(not(target_os = "windows"))]
mod imp {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use crate::{OcrError, OcrResult};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum NativeOcrProtocol {
        V3Exe,
        V4Dll,
    }

    #[derive(Debug, Clone)]
    pub struct NativeLaunchSpec {
        pub protocol: NativeOcrProtocol,
        pub mojo_dll: PathBuf,
        pub host_exe: PathBuf,
        pub runtime_dir: PathBuf,
        pub component_path: PathBuf,
        pub switches: Vec<(String, PathBuf)>,
    }

    pub const fn platform_mojo_dll_name() -> &'static str {
        if cfg!(target_os = "macos") {
            "libmmmojo.dylib"
        } else {
            "libmmmojo.so"
        }
    }

    pub fn resolve_native_launch(
        _ocr_path: &Path,
        _runtime_dir: &Path,
    ) -> Option<NativeLaunchSpec> {
        None
    }

    #[allow(dead_code)]
    pub(crate) fn resolve_effective_runtime_dir(_dir: &Path) -> Option<PathBuf> {
        None
    }

    pub(crate) fn find_v4_host_exe(_runtime_dir: &Path) -> Option<PathBuf> {
        None
    }

    pub fn recognize_image_native(
        _spec: &NativeLaunchSpec,
        _image_path: &Path,
        _img_width: u32,
        _img_height: u32,
    ) -> Result<OcrResult, OcrError> {
        Err(OcrError::Unavailable(
            "内置 MMMojo 本地 OCR 仅在 Windows 平台可用".into(),
        ))
    }

    pub fn shutdown_idle_session(_max_idle: Duration) -> bool {
        false
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) use imp::{find_v4_host_exe, platform_mojo_dll_name};
#[cfg(not(target_os = "windows"))]
pub use imp::{
    recognize_image_native, resolve_native_launch, shutdown_idle_session, NativeLaunchSpec,
    NativeOcrProtocol,
};
