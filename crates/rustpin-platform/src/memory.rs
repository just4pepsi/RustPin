//! 进程堆紧缩与工作集修剪封装。
//!
//! 截屏/设置/录屏等大缓冲释放后，Windows 堆与工作集管理器默认延迟归还已释放内存页，
//! 导致托盘静默待机时任务管理器长期显示 25–40 MB。空闲时调用 [`trim_working_set`]
//! 可立即压缩进程堆并将空闲页交还给操作系统。

use windows::Win32::System::Memory::{
    GetProcessHeap, HeapCompact, SetProcessWorkingSetSizeEx, HEAP_FLAGS,
    SETPROCESSWORKINGSETSIZEEX_FLAGS,
};
use windows::Win32::System::Threading::GetCurrentProcess;

/// 紧缩进程默认堆并修剪当前进程空闲工作集。
pub fn trim_working_set() {
    unsafe {
        if let Ok(heap) = GetProcessHeap() {
            let _ = HeapCompact(heap, HEAP_FLAGS(0));
        }
        let _ = SetProcessWorkingSetSizeEx(
            GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
            SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        );
    }
}
