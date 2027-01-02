//! Slint UI 线程上下文结构（SlintUiCtx）与跨线程指令枚举（UiCmd）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use crate::config::AppConfig;
#[cfg(target_os = "windows")]
use crate::settings_ui::hosts::bars::WinStitchPreview;
use crate::settings_ui::hosts::clipboard_popup::ClipboardPopupState;
use crate::settings_ui::hosts::feedback::hollow_frame::HollowFrameSlot;
use crate::settings_ui::hosts::feedback::hud::HudOverlaySlot;
use crate::settings_ui::hosts::image_editor::ImageEditorSlot;
use crate::settings_ui::hosts::overlay::{OverlaySlot, PooledOverlayWindow};
use crate::settings_ui::hosts::translate::quick::QuickTranslateState;
use crate::settings_ui::{BannerRequest, ToastAction, ToastRequest, TranslateOpenRequest};
use crate::updater::{DownloadProgress, UpdateCheckResult};

#[cfg(not(target_os = "windows"))]
use super::PinDockWindow;
use super::{
    ClipboardPopupWindow, CountdownOverlay, PinMenuWindow, PinWindow, QuickTranslateWindow,
    RecordBarWindow, RecordPopupWindow, RecordResultWindow, SettingsWindow, StitchBarWindow,
    StitchPreviewWindow, ToastCard, TopBanner, TranslateWindow,
};
pub(in crate::settings_ui) struct SlintUiCtx {
    pub(in crate::settings_ui) win: Option<slint::Weak<SettingsWindow>>,
    pub(in crate::settings_ui) settings_visible: bool,
    pub(in crate::settings_ui) settings_notice_timer: slint::Timer,
    /// 默认居中打开或恢复默认设置时的窗口坐标基线；若关闭前未移动超过阈值则跳过写盘。
    pub(in crate::settings_ui) settings_unchanged_pos: Option<rustpin_core::PhysicalPoint>,
    pub(in crate::settings_ui) state: std::rc::Rc<RefCell<AppConfig>>,
    pub(in crate::settings_ui) reset_confirm: std::rc::Rc<RefCell<bool>>,
    pub(in crate::settings_ui) hotkey_capture_guard: Option<rustpin_platform::HotkeyCaptureGuard>,
    pub(in crate::settings_ui) banner: Option<slint::Weak<TopBanner>>,
    pub(in crate::settings_ui) banner_timer: slint::Timer,
    pub(in crate::settings_ui) banner_delay: Option<(std::time::Instant, std::time::Duration)>,
    pub(in crate::settings_ui) banner_hwnd: Option<isize>,
    pub(in crate::settings_ui) banner_size_logical: (f32, f32),
    pub(in crate::settings_ui) countdown: Option<slint::Weak<CountdownOverlay>>,
    pub(in crate::settings_ui) countdown_hwnd: Option<isize>,
    pub(in crate::settings_ui) toast: Option<slint::Weak<ToastCard>>,
    pub(in crate::settings_ui) toast_timer: slint::Timer,
    pub(in crate::settings_ui) toast_action: std::rc::Rc<RefCell<ToastAction>>,
    pub(in crate::settings_ui) toast_dismiss_ms: u32,
    pub(in crate::settings_ui) toast_hwnd: Option<isize>,
    pub(in crate::settings_ui) history_store: std::rc::Rc<RefCell<crate::history::HistoryStore>>,
    pub(in crate::settings_ui) history_category:
        std::rc::Rc<RefCell<crate::history::HistoryCategory>>,
    pub(in crate::settings_ui) history_time_range:
        std::rc::Rc<RefCell<crate::history::HistoryTimeRange>>,
    pub(in crate::settings_ui) history_search: std::rc::Rc<RefCell<String>>,
    pub(in crate::settings_ui) history_filtered_ids: std::rc::Rc<RefCell<Vec<u64>>>,
    pub(in crate::settings_ui) history_selected: std::rc::Rc<RefCell<Option<u64>>>,
    pub(in crate::settings_ui) history_thumb_cache:
        std::rc::Rc<RefCell<HashMap<u64, slint::Image>>>,
    pub(in crate::settings_ui) translate_wins: HashMap<u64, TranslateSlot>,
    pub(in crate::settings_ui) translate_loading_timer: slint::Timer,
    pub(in crate::settings_ui) clipboard_popup_win: Option<slint::Weak<ClipboardPopupWindow>>,
    pub(in crate::settings_ui) clipboard_popup_state: std::rc::Rc<RefCell<ClipboardPopupState>>,
    pub(in crate::settings_ui) quick_translate_win: Option<slint::Weak<QuickTranslateWindow>>,
    pub(in crate::settings_ui) quick_translate_state: std::rc::Rc<RefCell<QuickTranslateState>>,
    pub(in crate::settings_ui) record_result_win: Option<slint::Weak<RecordResultWindow>>,
    pub(in crate::settings_ui) record_result_path: std::rc::Rc<RefCell<Option<PathBuf>>>,
    pub(in crate::settings_ui) pin_wins: HashMap<u64, PinSlot>,
    pub(in crate::settings_ui) pin_dock_bars: HashMap<rustpin_core::PhysicalRect, PinDockBarSlot>,
    pub(in crate::settings_ui) pin_dock_preview: Option<u64>,
    pub(in crate::settings_ui) pin_dock_hide_timer: slint::Timer,
    pub(in crate::settings_ui) pin_dock_bar_hovered: bool,
    pub(in crate::settings_ui) pin_dock_preview_hovered: bool,
    pub(in crate::settings_ui) pin_dock_snap_monitor: Option<rustpin_core::PhysicalRect>,
    pub(in crate::settings_ui) pin_menu_win: Option<slint::Weak<PinMenuWindow>>,
    pub(in crate::settings_ui) pin_menu_hwnd: Option<isize>,
    pub(in crate::settings_ui) pin_menu_shown: bool,
    pub(in crate::settings_ui) pin_menu_anchor: (i32, i32),
    pub(in crate::settings_ui) pin_menu_target: std::rc::Rc<RefCell<Option<u64>>>,
    pub(in crate::settings_ui) record_bar_win: Option<slint::Weak<RecordBarWindow>>,
    pub(in crate::settings_ui) record_bar_hwnd: Option<isize>,
    pub(in crate::settings_ui) record_bar_shown: bool,
    pub(in crate::settings_ui) record_popup_win: Option<slint::Weak<RecordPopupWindow>>,
    pub(in crate::settings_ui) record_popup_hwnd: Option<isize>,
    pub(in crate::settings_ui) record_popup_shown: bool,
    pub(in crate::settings_ui) stitch_bar_win: Option<slint::Weak<StitchBarWindow>>,
    pub(in crate::settings_ui) stitch_bar_hwnd: Option<isize>,
    pub(in crate::settings_ui) stitch_bar_shown: bool,
    pub(in crate::settings_ui) stitch_preview_win: Option<slint::Weak<StitchPreviewWindow>>,
    #[cfg(target_os = "windows")]
    pub(in crate::settings_ui) win_stitch_preview: Option<WinStitchPreview>,
    pub(in crate::settings_ui) image_editor_wins: HashMap<u64, ImageEditorSlot>,
    pub(in crate::settings_ui) overlay_slot: Option<OverlaySlot>,
    pub(in crate::settings_ui) overlay_pool: Vec<PooledOverlayWindow>,
    pub(in crate::settings_ui) hollow_frames: HashMap<u64, HollowFrameSlot>,
    pub(in crate::settings_ui) hud_overlay: Option<HudOverlaySlot>,
    pub(in crate::settings_ui) popup_owner_stitch: bool,
}

pub(in crate::settings_ui) enum PinWindowHandle {
    #[cfg(target_os = "windows")]
    DComp(std::rc::Rc<crate::settings_ui::hosts::pin::DCompPinWindow>),
    Slint(slint::Weak<PinWindow>),
}

pub(in crate::settings_ui) struct PinSlot {
    pub(in crate::settings_ui) win: PinWindowHandle,
    pub(in crate::settings_ui) state: std::rc::Rc<RefCell<crate::pin::PinState>>,
}

pub(in crate::settings_ui) struct PinDockBarSlot {
    #[cfg(target_os = "windows")]
    pub(in crate::settings_ui) win: std::rc::Rc<crate::settings_ui::hosts::pin::WinPinDockBar>,
    #[cfg(not(target_os = "windows"))]
    pub(in crate::settings_ui) win: slint::Weak<PinDockWindow>,
    pub(in crate::settings_ui) shown: bool,
    pub(in crate::settings_ui) pin_ids: Vec<u64>,
    pub(in crate::settings_ui) scale: f32,
}

pub(in crate::settings_ui) struct TranslateSlot {
    pub(in crate::settings_ui) win: slint::Weak<TranslateWindow>,
    pub(in crate::settings_ui) state: std::rc::Rc<RefCell<crate::translate_ui::TranslateState>>,
}

pub(in crate::settings_ui) enum UiCmd {
    Open {
        cfg: Box<AppConfig>,
        tab: i32,
        history_category: Option<crate::history::HistoryCategory>,
        auto_start_update: bool,
        open_update_details: bool,
    },
    ShowBanner(BannerRequest),
    RefreshBannerDelay,
    HideBanner,
    ShowCountdown {
        remaining: u32,
        center: rustpin_core::PhysicalPoint,
    },
    HideCountdown,
    ShowToast(ToastRequest),
    HideToast,
    RefreshHistory,
    OpenTranslate(Box<TranslateOpenRequest>),
    RefreshTranslateTheme,
    TranslateOcrDone {
        id: u64,
        provider: String,
        result: Result<rustpin_ocr::OcrResult, String>,
    },
    TranslateTextDone {
        id: u64,
        result: Result<crate::translate_ui::TranslationOutput, String>,
    },
    ToggleClipboardPopup,
    RefreshClipboardPopup,
    OpenQuickTranslate {
        config: Box<rustpin_ocr::TranslationConfig>,
        prefill_text: Option<String>,
    },
    SyncQuickTranslateConfig(Box<rustpin_ocr::TranslationConfig>),
    QuickTranslateDone {
        turn_id: u64,
        result: Result<String, (String, bool)>,
    },
    ShowRecordResult(Box<crate::record_result::RecordResult>),
    SpawnPin {
        id: u64,
        frame: rustpin_core::CapturedFrame,
        prefs: crate::pin::PinPrefs,
    },
    ReplacePinFrame {
        id: u64,
        frame: rustpin_core::CapturedFrame,
    },
    RefreshPinStyles {
        prefs: crate::pin::PinPrefs,
    },
    SetAllPinsHidden(bool),
    SetPinsTopmostSuspended(bool),
    ShowRecordBar(Box<crate::record_ui::RecordBarSnapshot>),
    RaiseRecordBarTopmost,
    HideRecordBar,
    ShowStitchBar(Box<crate::stitch_ui::StitchBarSnapshot>),
    ShowStitchPreview(Box<crate::stitch_ui::StitchPreviewSnapshot>),
    OpenImageEditor(Option<rustpin_core::CapturedFrame>),
    OpenOverlay(std::sync::Arc<std::sync::Mutex<crate::overlay::OverlayShared>>),
    WakeOverlay(u64),
    CloseOverlay(u64),
    ShowHollowFrame {
        id: u64,
        rect: rustpin_core::PhysicalRect,
        color: rustpin_core::Rgba,
        initially_cloaked: bool,
    },
    SetHollowFrameColor {
        id: u64,
        color: rustpin_core::Rgba,
    },
    HideHollowFrame(u64),
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    ShowHudOverlay {
        rect: rustpin_core::PhysicalRect,
        premul_bgra: Vec<u8>,
    },
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    HideHudOverlay,
    HideStitchBar,
    RefreshTheme,
    RefreshUpdateBadge,
    SyncUpdatePrefs {
        auto_check: bool,
        ignored_version: String,
    },
    SyncConfig(Box<AppConfig>),
    ShowNotice {
        text: String,
        is_error: bool,
    },
    HotkeyCaptured(rustpin_platform::HotkeyCaptureEvent),
    UpdateChecked(UpdateCheckResult),
    UpdateDownloadProgress(DownloadProgress),
    UpdateInstallDone(Result<(), String>),
    LocalOcrDetected(rustpin_ocr::DetectedLocalOcr),
    PpOcrProgress(String),
    PpOcrDone(Result<String, String>),
    AiTestDone(Result<String, String>),
    TransTestDone(Result<String, String>),
}
