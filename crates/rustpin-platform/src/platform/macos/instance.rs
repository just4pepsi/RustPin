//! macOS 单实例锁实现（基于 POSIX `flock` 排他非阻塞文件锁）。

use std::fs::{self, File, OpenOptions};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;

use crate::error::PlatformError;
use crate::traits::InstanceLock;

/// 通过 `flock(LOCK_EX | LOCK_NB)` 确保单实例运行，Drop 时关闭文件描述符自动释放锁。
pub struct MacosInstance {
    _file: File,
}

unsafe impl Send for MacosInstance {}

impl InstanceLock for MacosInstance {
    fn acquire() -> Result<Self, PlatformError> {
        let path = lock_file_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)?;

        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
                return Err(PlatformError::AlreadyRunning);
            }
            return Err(PlatformError::Io(err));
        }
        Ok(Self { _file: file })
    }
}

fn lock_file_path() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join("Library")
            .join("Caches")
            .join("RustPin")
            .join("instance.lock");
    }
    std::env::temp_dir().join("rustpin.instance.lock")
}
