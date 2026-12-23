use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;

use crate::error::PlatformError;
use crate::traits::InstanceLock;

/// 通过 Win32 命名互斥锁确保单实例运行，Drop 时自动释放句柄。
pub struct SingleInstance {
    handle: HANDLE,
}

// 命名互斥锁句柄仅在 Drop 时由 `CloseHandle` 释放，跨线程移动安全。
unsafe impl Send for SingleInstance {}

impl InstanceLock for SingleInstance {
    fn acquire() -> Result<Self, PlatformError> {
        let handle = unsafe { CreateMutexW(None, false, w!("Local\\RustPin.SingleInstance"))? };
        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already_exists {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Err(PlatformError::AlreadyRunning);
        }
        Ok(Self { handle })
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}
