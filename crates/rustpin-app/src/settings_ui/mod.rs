//! 设置中心模块（已迁移至 Slint 跨平台声明式 UI）。
//!
//! 对外保持与原 Win32 自绘设置中心完全一致的接口，内部由 [`slint_bridge`] 在独立线程运行
//! `ui/settings.slint`，并通过 [`crate::controller_bus`] 将配置变更安全回传主线程。

mod slint_bridge;

use rustpin_platform::PlatformError;

use crate::config::AppConfig;

/// 设置中心侧边栏分页索引常量（与 `ui/settings.slint` 保持一致）。
pub(super) const TAB_SYSTEM: i32 = 0;
#[allow(dead_code)]
pub(super) const TAB_APPEARANCE: i32 = 1;
#[allow(dead_code)]
pub(super) const TAB_SAVE: i32 = 2;
#[allow(dead_code)]
pub(super) const TAB_OCR: i32 = 3;
pub(super) const TAB_TRANSLATE: i32 = 4;
#[allow(dead_code)]
pub(super) const TAB_SHORTCUTS: i32 = 5;
pub(super) const TAB_HISTORY: i32 = 6;
pub(super) const TAB_ABOUT: i32 = 7;

/// 当前实际成功注册的全局热键标签快照。
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct ActiveHotkeys {
    pub capture: Option<String>,
    pub quick_copy: Option<String>,
    pub delayed_capture: Option<String>,
    pub fullscreen: Option<String>,
    pub record: Option<String>,
    pub demo_canvas: Option<String>,
    pub image_editor: Option<String>,
    pub pin: Option<String>,
    pub toggle_pins: Option<String>,
    pub restore_pin: Option<String>,
    pub open_history: Option<String>,
    pub clipboard_popup: Option<String>,
    pub quick_translate: Option<String>,
}

/// 在进程主线程初始化 Slint 上下文与后端（必须在主事件循环与 `slint::Timer` 启动前调用）。
pub fn init_on_main_thread() -> Result<(), PlatformError> {
    slint_bridge::init_on_main_thread()
}

/// 在进程主线程阻塞运行常驻 Slint 事件循环，直至调用 [`quit_event_loop`]。
pub fn run_event_loop() -> Result<(), PlatformError> {
    slint_bridge::run_event_loop()
}

/// 跨平台退出主线程 Slint 事件循环。
pub fn quit_event_loop() {
    slint_bridge::quit_event_loop();
}

pub fn refresh_theme_if_open() {
    slint_bridge::refresh_theme_if_open();
}

pub fn refresh_update_badge() {
    slint_bridge::refresh_update_badge();
}

pub fn sync_external_update_prefs(auto_check_update: bool, ignored_version: &str) {
    slint_bridge::sync_external_update_prefs(auto_check_update, ignored_version);
}

pub fn sync_update_metadata(config: &AppConfig) {
    slint_bridge::sync_update_metadata(config);
}

pub fn update_is_busy() -> bool {
    slint_bridge::update_is_busy()
}

/// 当前设置中心窗口是否处于打开状态。
pub fn is_open() -> bool {
    slint_bridge::is_open()
}

/// 进程退出前读取设置中心当前坐标，以便未先关窗直接退出时也能持久化拖动位置。
pub fn current_window_pos_for_persist() -> Option<Option<rustpin_core::PhysicalPoint>> {
    slint_bridge::current_window_pos_for_persist()
}

/// 当前设置中心是否正在录制全局快捷键。
pub fn is_recording_hotkey() -> bool {
    slint_bridge::is_recording_hotkey()
}

/// 主线程收到 [`crate::controller_bus::ControllerMsg::SettingsApply`] 时调用，应用所有待保存配置。
pub fn handle_apply_message() {
    slint_bridge::handle_apply_message();
}

/// 顶部居中 Slint 悬浮提示胶囊请求类型。
#[derive(Debug, Clone)]
pub enum BannerRequest {
    Text {
        text: String,
        ms: u32,
        loading: bool,
        is_success: bool,
        is_error: bool,
    },
    Copied {
        text: String,
        ms: u32,
    },
    CaptureDelay {
        deadline: std::time::Instant,
        duration: std::time::Duration,
    },
}

pub fn show_banner(req: BannerRequest) {
    slint_bridge::show_banner(req);
}

pub fn refresh_banner_delay() {
    slint_bridge::refresh_banner_delay();
}

pub fn hide_banner() -> bool {
    slint_bridge::hide_banner()
}

pub fn show_countdown(remaining: u32, center: rustpin_core::PhysicalPoint) {
    slint_bridge::show_countdown(remaining, center);
}

pub fn hide_countdown() {
    slint_bridge::hide_countdown();
}

/// 右下角桌面提示卡片点击动作。
#[derive(Debug, Clone)]
pub enum ToastAction {
    None,
    RevealFile(std::path::PathBuf),
    OpenUpdateSettings,
}

#[derive(Debug, Clone)]
pub struct ToastRequest {
    pub title: String,
    pub subtitle: String,
    pub action: ToastAction,
    pub dismiss_ms: u32,
}

pub fn show_toast_card(req: ToastRequest) {
    slint_bridge::show_toast_card(req);
}

pub fn hide_toast_card() {
    slint_bridge::hide_toast_card();
}

pub fn history_is_open() -> bool {
    slint_bridge::history_is_open()
}

pub fn refresh_history_if_open() {
    slint_bridge::refresh_history_if_open();
}

pub fn refresh_history_theme_if_open() {
    slint_bridge::refresh_history_theme_if_open();
}

/// 打开 Slint 文字识别与翻译窗口请求。
pub(crate) struct TranslateOpenRequest {
    pub id: u64,
    pub frame: rustpin_core::CapturedFrame,
    pub ocr_config: rustpin_ocr::OcrConfig,
    pub translate_config: rustpin_ocr::TranslationConfig,
}

pub(crate) fn open_translate_window(req: TranslateOpenRequest) -> Result<(), PlatformError> {
    slint_bridge::open_translate_window(req)
}

pub fn refresh_translate_theme_if_open() {
    slint_bridge::refresh_translate_theme_if_open();
}

pub fn translate_active_count() -> usize {
    slint_bridge::translate_active_count()
}

/// 切换 `Alt+V` 剪贴板快捷弹窗。
pub fn toggle_clipboard_popup() {
    slint_bridge::toggle_clipboard_popup();
}

/// 若剪贴板快捷弹窗正处于打开状态，实时刷新其列表。
pub fn refresh_clipboard_popup_if_open() {
    slint_bridge::refresh_clipboard_popup_if_open();
}

/// 打开或前置 `Alt+C` 快捷翻译弹窗（可传入预填文本，否则自动读取剪贴板文本）。
pub fn open_quick_translate(config: rustpin_ocr::TranslationConfig, prefill_text: Option<String>) {
    slint_bridge::open_quick_translate(config, prefill_text);
}

/// 同步最新翻译配置到已创建的快捷翻译弹窗。
pub fn sync_quick_translate_config(config: &rustpin_ocr::TranslationConfig) {
    slint_bridge::sync_quick_translate_config(config);
}

pub fn show_record_result(result: crate::record_result::RecordResult) {
    slint_bridge::show_record_result(result);
}

pub(crate) fn spawn_pin_window(
    id: u64,
    frame: rustpin_core::CapturedFrame,
    prefs: crate::pin::PinPrefs,
) -> Result<(), PlatformError> {
    slint_bridge::spawn_pin_window(id, frame, prefs)
}

pub(crate) fn replace_pin_frame(id: u64, frame: rustpin_core::CapturedFrame) {
    slint_bridge::replace_pin_frame(id, frame);
}

pub(crate) fn refresh_pin_styles(prefs: crate::pin::PinPrefs) {
    slint_bridge::refresh_pin_styles(prefs);
}

pub(crate) fn set_all_pins_hidden(hidden: bool) {
    slint_bridge::set_all_pins_hidden(hidden);
}

pub(crate) fn show_record_bar(snap: crate::record_ui::RecordBarSnapshot) {
    slint_bridge::show_record_bar(snap);
}

pub(crate) fn raise_record_bar_topmost() {
    slint_bridge::raise_record_bar_topmost();
}

pub(crate) fn hide_record_bar() {
    slint_bridge::hide_record_bar();
}

pub(crate) fn show_stitch_bar(snap: crate::stitch_ui::StitchBarSnapshot) {
    slint_bridge::show_stitch_bar(snap);
}

pub(crate) fn hide_stitch_bar() {
    slint_bridge::hide_stitch_bar();
}

pub(crate) fn show_stitch_preview(snap: crate::stitch_ui::StitchPreviewSnapshot) {
    slint_bridge::show_stitch_preview(snap);
}

pub(crate) fn open_image_editor(frame: rustpin_core::CapturedFrame) -> Result<(), PlatformError> {
    slint_bridge::open_image_editor(frame)
}

pub(crate) fn open_empty_image_editor() -> Result<(), PlatformError> {
    slint_bridge::open_empty_image_editor()
}

pub(crate) fn open_overlay(
    shared: std::sync::Arc<std::sync::Mutex<crate::overlay::OverlayShared>>,
) -> Result<(), PlatformError> {
    slint_bridge::open_overlay(shared)
}

pub(crate) fn wake_overlay(id: u64) {
    slint_bridge::wake_overlay(id);
}

pub(crate) fn close_overlay(id: u64) {
    slint_bridge::close_overlay(id);
}

/// 60s 完全空闲时释放复用池中隐藏蒙层窗口的大块像素缓冲，保持常驻内存处于低位。
pub fn release_idle_overlay_buffers() {
    slint_bridge::release_idle_overlay_buffers();
}

pub(crate) fn show_hollow_frame(
    id: u64,
    rect: rustpin_core::PhysicalRect,
    color: rustpin_core::Rgba,
    initially_cloaked: bool,
) {
    slint_bridge::show_hollow_frame(id, rect, color, initially_cloaked);
}

/// 检查录屏浮动工具栏是否已预热（已持有常驻 Win32 HWND）。
pub(crate) fn is_record_bar_warm() -> bool {
    slint_bridge::is_record_bar_warm()
}

/// 检查长截图浮动工具栏是否已预热（已持有常驻 Win32 HWND）。
pub(crate) fn is_stitch_bar_warm() -> bool {
    slint_bridge::is_stitch_bar_warm()
}

pub(crate) fn set_hollow_frame_color(id: u64, color: rustpin_core::Rgba) {
    slint_bridge::set_hollow_frame_color(id, color);
}

pub(crate) fn hide_hollow_frame(id: u64) {
    slint_bridge::hide_hollow_frame(id);
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn show_hud_overlay(rect: rustpin_core::PhysicalRect, premul_bgra: Vec<u8>) {
    slint_bridge::show_hud_overlay(rect, premul_bgra);
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn hide_hud_overlay() {
    slint_bridge::hide_hud_overlay();
}

/// 打开或前置 Slint 设置中心窗口。
pub fn open_settings_window(
    current: &AppConfig,
    active_hotkeys: ActiveHotkeys,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    slint_bridge::open_window(current, active_hotkeys, TAB_SYSTEM, on_saved)
}

/// 打开 Slint 设置中心并直接定位至“翻译”页。
pub fn open_settings_translate(
    current: &AppConfig,
    active_hotkeys: ActiveHotkeys,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    slint_bridge::open_window(current, active_hotkeys, TAB_TRANSLATE, on_saved)
}

/// 打开 Slint 设置中心并直接定位至“历史记录”页。
pub fn open_settings_history(
    current: &AppConfig,
    active_hotkeys: ActiveHotkeys,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    slint_bridge::open_window(current, active_hotkeys, TAB_HISTORY, on_saved)
}

/// 打开 Slint 设置中心并直接定位至“历史记录 → 剪切板”页。
pub fn open_settings_clipboard_history(
    current: &AppConfig,
    active_hotkeys: ActiveHotkeys,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    slint_bridge::open_window_with_history_category(
        current,
        active_hotkeys,
        TAB_HISTORY,
        Some(crate::history::HistoryCategory::Clipboard),
        on_saved,
    )
}

/// 打开 Slint 设置中心并直接定位至“关于”页。
pub fn open_settings_about(
    current: &AppConfig,
    active_hotkeys: ActiveHotkeys,
    _auto_start_update: bool,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    slint_bridge::open_window(current, active_hotkeys, TAB_ABOUT, on_saved)
}
