//! 跨平台主控制器消息总线。
//!
//! 将原先分散在各模块中的 11 条 Win32 `WM_USER` + `PostMessageW` 裸指针消息
//! 统一收敛为类型安全的 [`ControllerMsg`] 队列与可插拔唤醒回调：
//! - 现阶段 Windows 主线程注册 `WM_CONTROLLER_WAKE` 唤醒器；
//! - 后续主循环迁入 Slint 事件循环后，只需将唤醒器替换为 `slint::invoke_from_event_loop` 即可零改动复用。

use std::sync::{Mutex, OnceLock};

use rustpin_core::CapturedFrame;

type Waker = Box<dyn Fn() + Send + Sync>;

static QUEUE: OnceLock<Mutex<Vec<ControllerMsg>>> = OnceLock::new();
static WAKER: OnceLock<Mutex<Option<Waker>>> = OnceLock::new();

/// 由各后台线程、平台桥接窗口或 Slint UI 回调投递给主控制器的强类型消息。
pub(crate) enum ControllerMsg {
    AppEvent(crate::app_events::AppEvent),
    TrayLeftClick,
    TrayRightClick,
    HotkeyPressed(i32),
    HotkeyPressedWithSnapshot {
        id: i32,
        monitors: Vec<rustpin_core::MonitorInfo>,
        snapshot: CapturedFrame,
    },
    SystemThemeChanged,
    SystemTimeOrPowerChanged,
    CaptureDone,
    PinAnnotate {
        pin_id: u64,
        frame: CapturedFrame,
    },
    RecordBarEvent(crate::record_ui::RecordBarEvent),
    RecordFinished(Box<crate::record_ui::RecordFinishNotice>),
    StitchBarEvent(crate::stitch_ui::StitchBarEvent),
    UpdateStateChanged,
    TrayFlashCheck {
        duration_ms: u32,
        tooltip_hint: Option<String>,
    },
    SettingsApply,
    SaveSettingsWindowPos(Option<rustpin_core::PhysicalPoint>),
    HistoryPin(CapturedFrame),
    HistoryPinText(String),
    ArchiveHistory {
        frame: CapturedFrame,
        category: crate::history::HistoryCategory,
        kind: &'static str,
    },
    ArchivePreparedImage {
        prepared: crate::history::PreparedHistoryImage,
        category: crate::history::HistoryCategory,
        kind: &'static str,
    },
    SaveImageFailed(String),
    QuickSaveCompleted {
        path: std::path::PathBuf,
    },
    ClipboardUpdated,
    BgUpdateDone {
        source_key: String,
        started_at: u64,
        check: crate::updater::ReleaseCheck,
    },
    OpenHistorySettings,
    OpenClipboardHistorySettings,
    OpenTranslateSettings,
    OpenQuickTranslateText(String),
    QuickTranslateSelectionCaptured(Option<String>),
    OpenUpdateSettings,
    OpenUpdateDetails,
    OpenUpdateAndStart,
    SkipAvailableUpdate,
    SnoozeAvailableUpdate,
    LocalOcrPathsUpdated(rustpin_ocr::DetectedLocalOcr),
}

fn queue() -> &'static Mutex<Vec<ControllerMsg>> {
    QUEUE.get_or_init(|| Mutex::new(Vec::new()))
}

fn waker() -> &'static Mutex<Option<Waker>> {
    WAKER.get_or_init(|| Mutex::new(None))
}

/// 注册（或替换）主线程唤醒回调；替换后立即唤醒以防注册前已有消息入队。
pub(crate) fn set_waker(callback: impl Fn() + Send + Sync + 'static) {
    let has_pending = queue().lock().is_ok_and(|q| !q.is_empty());
    if let Ok(mut slot) = waker().lock() {
        *slot = Some(Box::new(callback));
    }
    if has_pending {
        wake();
    }
}

/// 清空唤醒回调（主控制器退出前调用，避免悬垂句柄）。
pub(crate) fn clear_waker() {
    if let Ok(mut slot) = waker().lock() {
        *slot = None;
    }
}

fn wake() {
    if let Ok(slot) = waker().lock() {
        if let Some(cb) = slot.as_ref() {
            cb();
        }
    }
}

/// 线程安全地向主控制器投递一条强类型消息并触发唤醒。
pub(crate) fn send(msg: ControllerMsg) {
    if let Ok(mut q) = queue().lock() {
        q.push(msg);
    }
    wake();
}

/// 取出当前所有待处理消息（按 FIFO 顺序）。
pub(crate) fn drain() -> Vec<ControllerMsg> {
    match queue().lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => Vec::new(),
    }
}
