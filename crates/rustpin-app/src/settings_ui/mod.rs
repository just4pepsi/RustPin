//! 设置中心模块（已迁移至 Slint 跨平台声明式 UI）。
//!
//! 内部按职责分为三层：
//! - [`bridge`]：常驻 Slint 线程上下文、跨线程命令队列与 Win32 标题栏/图标辅助；
//! - [`settings`]：设置中心窗口回调绑定、配置映射与多屏定位；
//! - [`hosts`]：各类独立窗口与轻量浮层宿主。

mod bridge;
mod hosts;
mod settings;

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
    bridge::init_on_main_thread()
}

/// 在进程主线程阻塞运行常驻 Slint 事件循环，直至调用 [`quit_event_loop`]。
pub fn run_event_loop() -> Result<(), PlatformError> {
    bridge::run_event_loop()
}

/// 跨平台退出主线程 Slint 事件循环。
pub fn quit_event_loop() {
    bridge::quit_event_loop();
}

pub fn refresh_theme_if_open() {
    bridge::refresh_theme_if_open();
}

pub fn refresh_update_badge() {
    bridge::refresh_update_badge();
}

pub fn sync_external_update_prefs(auto_check_update: bool, ignored_version: &str) {
    bridge::sync_external_update_prefs(auto_check_update, ignored_version);
}

pub fn sync_update_metadata(config: &AppConfig) {
    bridge::sync_update_metadata(config);
}

/// 将外部变更的配置（如 F1 截图调整圆角）实时同步到已打开的设置中心 UI。
pub fn sync_config(config: &AppConfig) {
    bridge::sync_update_metadata(config);
}

pub fn update_is_busy() -> bool {
    bridge::update_is_busy()
}

/// 当前设置中心窗口是否处于打开状态。
pub fn is_open() -> bool {
    bridge::is_open()
}

/// 进程退出前读取设置中心当前坐标，以便未先关窗直接退出时也能持久化拖动位置。
pub fn current_window_pos_for_persist() -> Option<Option<rustpin_core::PhysicalPoint>> {
    bridge::current_window_pos_for_persist()
}

/// 当前设置中心是否正在录制全局快捷键。
pub fn is_recording_hotkey() -> bool {
    bridge::is_recording_hotkey()
}

/// 主线程收到 [`crate::controller_bus::ControllerMsg::SettingsApply`] 时调用，应用所有待保存配置。
pub fn handle_apply_message() {
    bridge::handle_apply_message();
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
    bridge::show_banner(req);
}

pub fn refresh_banner_delay() {
    bridge::refresh_banner_delay();
}

pub fn hide_banner() -> bool {
    bridge::hide_banner()
}

pub fn show_countdown(remaining: u32, center: rustpin_core::PhysicalPoint) {
    bridge::show_countdown(remaining, center);
}

pub fn hide_countdown() {
    bridge::hide_countdown();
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
    /// 非空时以「发现新版本」卡片样式呈现并显示版本号徽标与快捷操作栏。
    pub version_tag: Option<String>,
}

pub fn show_toast_card(req: ToastRequest) {
    bridge::show_toast_card(req);
}

pub fn hide_toast_card() {
    bridge::hide_toast_card();
}

pub fn history_is_open() -> bool {
    bridge::history_is_open()
}

pub fn refresh_history_if_open() {
    bridge::refresh_history_if_open();
}

pub fn refresh_history_theme_if_open() {
    bridge::refresh_history_theme_if_open();
}

/// 打开 Slint 文字识别与翻译窗口请求。
pub(crate) struct TranslateOpenRequest {
    pub id: u64,
    pub frame: rustpin_core::CapturedFrame,
    pub ocr_config: rustpin_ocr::OcrConfig,
    pub translate_config: rustpin_ocr::TranslationConfig,
    /// OCR 完成后是否自动接续翻译并展开译文栏。
    pub auto_translate: bool,
}

pub(crate) fn open_translate_window(req: TranslateOpenRequest) -> Result<(), PlatformError> {
    bridge::open_translate_window(req)
}

pub fn refresh_translate_theme_if_open() {
    bridge::refresh_translate_theme_if_open();
}

pub fn translate_active_count() -> usize {
    bridge::translate_active_count()
}

/// 切换 `Alt+V` 剪贴板快捷弹窗。
pub fn toggle_clipboard_popup() {
    bridge::toggle_clipboard_popup();
}

/// 若剪贴板快捷弹窗正处于打开状态，实时刷新其列表。
pub fn refresh_clipboard_popup_if_open() {
    bridge::refresh_clipboard_popup_if_open();
}

/// 打开或前置 `Alt+C` 快捷翻译弹窗（可传入预填文本，否则自动读取剪贴板文本）。
pub fn open_quick_translate(config: rustpin_ocr::TranslationConfig, prefill_text: Option<String>) {
    bridge::open_quick_translate(config, prefill_text);
}

/// 同步最新翻译配置到已创建的快捷翻译弹窗。
pub fn sync_quick_translate_config(config: &rustpin_ocr::TranslationConfig) {
    bridge::sync_quick_translate_config(config);
}

pub fn show_record_result(result: crate::record_result::RecordResult) {
    bridge::show_record_result(result);
}

pub(crate) fn spawn_pin_window(
    id: u64,
    frame: rustpin_core::CapturedFrame,
    prefs: crate::pin::PinPrefs,
) -> Result<(), PlatformError> {
    bridge::spawn_pin_window(id, frame, prefs)
}

pub(crate) fn replace_pin_frame(id: u64, frame: rustpin_core::CapturedFrame) {
    bridge::replace_pin_frame(id, frame);
}

pub(crate) fn refresh_pin_styles(prefs: crate::pin::PinPrefs) {
    bridge::refresh_pin_styles(prefs);
}

pub(crate) fn set_all_pins_hidden(hidden: bool) {
    bridge::set_all_pins_hidden(hidden);
}

pub(crate) fn set_pins_topmost_suspended(suspend: bool) {
    bridge::set_pins_topmost_suspended(suspend);
}

pub(crate) fn show_record_bar(snap: crate::record_ui::RecordBarSnapshot) {
    bridge::show_record_bar(snap);
}

pub(crate) fn raise_record_bar_topmost() {
    bridge::raise_record_bar_topmost();
}

pub(crate) fn hide_record_bar() {
    bridge::hide_record_bar();
}

pub(crate) fn show_stitch_bar(snap: crate::stitch_ui::StitchBarSnapshot) {
    bridge::show_stitch_bar(snap);
}

pub(crate) fn hide_stitch_bar() {
    bridge::hide_stitch_bar();
}

pub(crate) fn show_stitch_preview(snap: crate::stitch_ui::StitchPreviewSnapshot) {
    bridge::show_stitch_preview(snap);
}

pub(crate) fn open_image_editor(frame: rustpin_core::CapturedFrame) -> Result<(), PlatformError> {
    bridge::open_image_editor(frame)
}

pub(crate) fn open_empty_image_editor() -> Result<(), PlatformError> {
    bridge::open_empty_image_editor()
}

pub(crate) fn open_overlay(
    shared: std::sync::Arc<std::sync::Mutex<crate::overlay::OverlayShared>>,
) -> Result<(), PlatformError> {
    bridge::open_overlay(shared)
}

pub(crate) fn wake_overlay(id: u64) {
    bridge::wake_overlay(id);
}

pub(crate) fn close_overlay(id: u64) {
    bridge::close_overlay(id);
}

/// 60s 完全空闲时释放复用池中隐藏蒙层窗口的大块像素缓冲，保持常驻内存处于低位。
pub fn release_idle_overlay_buffers() {
    bridge::release_idle_overlay_buffers();
}

pub(crate) fn show_hollow_frame(
    id: u64,
    rect: rustpin_core::PhysicalRect,
    color: rustpin_core::Rgba,
    initially_cloaked: bool,
) {
    bridge::show_hollow_frame(id, rect, color, initially_cloaked);
}

/// 检查录屏浮动工具栏是否已预热（已持有常驻 Win32 HWND）。
pub(crate) fn is_record_bar_warm() -> bool {
    bridge::is_record_bar_warm()
}

/// 检查长截图浮动工具栏是否已预热（已持有常驻 Win32 HWND）。
pub(crate) fn is_stitch_bar_warm() -> bool {
    bridge::is_stitch_bar_warm()
}

pub(crate) fn set_hollow_frame_color(id: u64, color: rustpin_core::Rgba) {
    bridge::set_hollow_frame_color(id, color);
}

pub(crate) fn hide_hollow_frame(id: u64) {
    bridge::hide_hollow_frame(id);
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn show_hud_overlay(rect: rustpin_core::PhysicalRect, premul_bgra: Vec<u8>) {
    bridge::show_hud_overlay(rect, premul_bgra);
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn hide_hud_overlay() {
    bridge::hide_hud_overlay();
}

/// 打开或前置 Slint 设置中心窗口。
pub fn open_settings_window(
    current: &AppConfig,
    active_hotkeys: ActiveHotkeys,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    bridge::open_window(current, active_hotkeys, TAB_SYSTEM, on_saved)
}

/// 打开 Slint 设置中心并直接定位至“翻译”页。
pub fn open_settings_translate(
    current: &AppConfig,
    active_hotkeys: ActiveHotkeys,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    bridge::open_window(current, active_hotkeys, TAB_TRANSLATE, on_saved)
}

/// 打开 Slint 设置中心并直接定位至“历史记录”页。
pub fn open_settings_history(
    current: &AppConfig,
    active_hotkeys: ActiveHotkeys,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    bridge::open_window(current, active_hotkeys, TAB_HISTORY, on_saved)
}

/// 打开 Slint 设置中心并直接定位至“历史记录 → 剪切板”页。
pub fn open_settings_clipboard_history(
    current: &AppConfig,
    active_hotkeys: ActiveHotkeys,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    bridge::open_window_with_history_category(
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
    auto_start_update: bool,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    bridge::open_window_about(current, active_hotkeys, auto_start_update, false, on_saved)
}

/// 打开 Slint 设置中心“关于”页并直接弹出新版本详情浮层。
pub fn open_settings_about_details(
    current: &AppConfig,
    active_hotkeys: ActiveHotkeys,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    bridge::open_window_about(current, active_hotkeys, false, true, on_saved)
}
