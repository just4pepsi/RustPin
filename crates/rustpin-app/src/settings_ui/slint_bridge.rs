//! Slint 设置中心窗口桥接模块。
//!
//! 职责：
//! - 整个进程生命周期内仅启动 **一个** 常驻 Slint 线程（满足 `i-slint-backend-winit` 只能在同一线程初始化的限制）；
//! - 关闭窗口时仅 `HideWindow` 隐藏并回收瞬态内存，再次打开时通过 `invoke_from_event_loop` 零延迟唤醒；
//! - 将 [`AppConfig`] 同步至 `SettingsWindow` 属性，并将变更通过 `PostMessageW` 回传主线程执行 `apply_config`。

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;

use rustpin_ocr::{
    detect_local_ocr_paths, model_download_urls, model_file_names, test_translation, AiApiProtocol,
    AiVisionOcrConfig, AiVisionOcrEngine,
};
use rustpin_platform::{
    parse_hotkey, pick_file_dialog, pick_folder_dialog, save_file_dialog, write_text_to_clipboard,
    PlatformError,
};
use slint::{Color, ComponentHandle};
use tracing::{error, info, warn};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::config::{apply_auto_start, AppConfig, DataDirSwitchOutcome};
use crate::theme;
use crate::updater::{
    cached_available_update, check_latest_release, download_and_install,
    sync_cached_from_check_result, AvailableUpdate, DownloadProgress, UpdateCheckResult,
    UpdateSource, UpdateSourcePref, CURRENT_VERSION,
};

use super::{ActiveHotkeys, BannerRequest, WM_SETTINGS_APPLY, WM_UPDATE_STATE_CHANGED};

slint::include_modules!();

const REPO_URL: &str = "https://github.com/just4pepsi/RustPin";
const ISSUES_URL: &str = "https://github.com/just4pepsi/RustPin/issues";
const RELEASES_URL: &str = "https://github.com/just4pepsi/RustPin/releases";
const FEEDBACK_URL: &str = "https://docs.qq.com/doc/DSmdNaGpNaGxtaHJR";

type SaveCallback = Box<dyn Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static>;

static CONTROLLER_HWND: AtomicIsize = AtomicIsize::new(0);
static SLINT_STARTED: AtomicBool = AtomicBool::new(false);
static IS_OPEN: AtomicBool = AtomicBool::new(false);
static BANNER_VISIBLE: AtomicBool = AtomicBool::new(false);
static UPDATE_BUSY: AtomicBool = AtomicBool::new(false);
static DETECT_OCR_BUSY: AtomicBool = AtomicBool::new(false);
static PP_OCR_DOWNLOADING: AtomicBool = AtomicBool::new(false);
static RECORDING_HOTKEY: AtomicBool = AtomicBool::new(false);

/// 待回传主线程执行的配置保存请求。
static PENDING_SAVES: OnceLock<Mutex<Vec<AppConfig>>> = OnceLock::new();
/// 发送给常驻 Slint 线程的跨线程指令队列（配合 `invoke_from_event_loop` 即时唤醒，零轮询）。
static PENDING_UI_CMDS: OnceLock<Mutex<Vec<UiCmd>>> = OnceLock::new();

thread_local! {
    static SAVE_CALLBACK: RefCell<Option<SaveCallback>> = const { RefCell::new(None) };
    /// 仅在常驻 Slint UI 线程内持有窗口弱引用与当前配置状态。
    static SLINT_CTX: RefCell<Option<SlintUiCtx>> = const { RefCell::new(None) };
}

struct SlintUiCtx {
    win: Option<slint::Weak<SettingsWindow>>,
    state: std::rc::Rc<RefCell<AppConfig>>,
    reset_confirm: std::rc::Rc<RefCell<bool>>,
    banner: Option<slint::Weak<TopBanner>>,
    banner_timer: slint::Timer,
    banner_delay: Option<(std::time::Instant, std::time::Duration)>,
    banner_hwnd: Option<isize>,
}

enum UiCmd {
    Open {
        cfg: Box<AppConfig>,
        tab: i32,
    },
    ShowBanner(BannerRequest),
    RefreshBannerDelay,
    HideBanner,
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
    UpdateChecked(UpdateCheckResult),
    UpdateDownloadProgress(DownloadProgress),
    UpdateInstallDone(Result<(), String>),
    LocalOcrDetected(rustpin_ocr::DetectedLocalOcr),
    PpOcrProgress(String),
    PpOcrDone(Result<String, String>),
    AiTestDone(Result<String, String>),
    TransTestDone(Result<String, String>),
}

fn pending_saves() -> &'static Mutex<Vec<AppConfig>> {
    PENDING_SAVES.get_or_init(|| Mutex::new(Vec::new()))
}

fn pending_ui_cmds() -> &'static Mutex<Vec<UiCmd>> {
    PENDING_UI_CMDS.get_or_init(|| Mutex::new(Vec::new()))
}

fn send_ui_cmd(cmd: UiCmd) {
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        return;
    }
    if let Ok(mut queue) = pending_ui_cmds().lock() {
        queue.push(cmd);
    }
    let _ = slint::invoke_from_event_loop(drain_ui_cmds);
}

fn post_controller(msg: u32) {
    let raw = CONTROLLER_HWND.load(Ordering::SeqCst);
    if raw != 0 {
        let hwnd = HWND(raw as *mut core::ffi::c_void);
        unsafe {
            let _ = PostMessageW(hwnd, msg, WPARAM(0), LPARAM(0));
        }
    }
}

/// 由 Slint 线程提交配置变更，主线程收到 `WM_SETTINGS_APPLY` 后安全调用 `apply_config`。
fn request_save(cfg: AppConfig) {
    if let Ok(mut queue) = pending_saves().lock() {
        queue.push(cfg);
    }
    post_controller(WM_SETTINGS_APPLY);
}

pub fn set_controller_hwnd(hwnd: HWND) {
    CONTROLLER_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
}

pub fn is_open() -> bool {
    IS_OPEN.load(Ordering::SeqCst)
}

pub fn update_is_busy() -> bool {
    UPDATE_BUSY.load(Ordering::SeqCst)
}

pub fn is_recording_hotkey() -> bool {
    RECORDING_HOTKEY.load(Ordering::SeqCst)
}

pub fn refresh_theme_if_open() {
    send_ui_cmd(UiCmd::RefreshTheme);
}

pub fn refresh_update_badge() {
    send_ui_cmd(UiCmd::RefreshUpdateBadge);
}

pub fn sync_external_update_prefs(auto_check_update: bool, ignored_version: &str) {
    send_ui_cmd(UiCmd::SyncUpdatePrefs {
        auto_check: auto_check_update,
        ignored_version: ignored_version.to_string(),
    });
}

pub fn sync_update_metadata(config: &AppConfig) {
    send_ui_cmd(UiCmd::SyncConfig(Box::new(config.clone())));
}

/// 主线程处理 `WM_SETTINGS_APPLY`：取出队列中的配置并回调 `AppController::apply_config`。
pub fn handle_apply_message() {
    let batch: Vec<AppConfig> = match pending_saves().lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => return,
    };
    if batch.is_empty() {
        return;
    }
    SAVE_CALLBACK.with(|slot| {
        if let Some(cb) = slot.borrow().as_ref() {
            for cfg in batch {
                let (_active, warn_msg) = cb(cfg);
                if let Some(msg) = warn_msg {
                    send_ui_cmd(UiCmd::ShowNotice {
                        text: msg,
                        is_error: true,
                    });
                }
            }
        }
    });
}

fn ensure_slint_thread() -> Result<(), PlatformError> {
    if SLINT_STARTED.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    thread::Builder::new()
        .name("rustpin-slint-ui".into())
        .spawn(move || {
            let result = run_slint_host();
            if let Err(err) = result {
                error!("Slint UI 线程运行异常: {err}");
            }
            SLINT_STARTED.store(false, Ordering::SeqCst);
            IS_OPEN.store(false, Ordering::SeqCst);
            BANNER_VISIBLE.store(false, Ordering::SeqCst);
            UPDATE_BUSY.store(false, Ordering::SeqCst);
            RECORDING_HOTKEY.store(false, Ordering::SeqCst);
        })
        .map_err(|err| {
            SLINT_STARTED.store(false, Ordering::SeqCst);
            PlatformError::Io(std::io::Error::other(format!(
                "启动 Slint UI 线程失败: {err}"
            )))
        })?;
    Ok(())
}

fn enqueue_ui_cmd(cmd: UiCmd) {
    if let Ok(mut queue) = pending_ui_cmds().lock() {
        queue.push(cmd);
    }
    let _ = slint::invoke_from_event_loop(drain_ui_cmds);
}

pub fn show_banner(req: BannerRequest) {
    BANNER_VISIBLE.store(true, Ordering::SeqCst);
    if !SLINT_STARTED.load(Ordering::SeqCst) {
        if let Ok(mut queue) = pending_ui_cmds().lock() {
            queue.push(UiCmd::ShowBanner(req));
        }
        if let Err(err) = ensure_slint_thread() {
            warn!("failed to start Slint banner thread: {err}");
            BANNER_VISIBLE.store(false, Ordering::SeqCst);
        }
        return;
    }
    enqueue_ui_cmd(UiCmd::ShowBanner(req));
}

pub fn refresh_banner_delay() {
    if SLINT_STARTED.load(Ordering::SeqCst) && BANNER_VISIBLE.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::RefreshBannerDelay);
    }
}

pub fn hide_banner() -> bool {
    let was_visible = BANNER_VISIBLE.swap(false, Ordering::SeqCst);
    if was_visible && SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::HideBanner);
    }
    was_visible
}

pub fn open_window(
    current: &AppConfig,
    _active_hotkeys: ActiveHotkeys,
    initial_tab: i32,
    on_saved: impl Fn(AppConfig) -> (ActiveHotkeys, Option<String>) + 'static,
) -> Result<(), PlatformError> {
    SAVE_CALLBACK.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(on_saved));
    });

    IS_OPEN.store(true, Ordering::SeqCst);
    if SLINT_STARTED.load(Ordering::SeqCst) {
        enqueue_ui_cmd(UiCmd::Open {
            cfg: Box::new(current.clone()),
            tab: initial_tab,
        });
        return Ok(());
    }

    if let Ok(mut queue) = pending_ui_cmds().lock() {
        queue.push(UiCmd::Open {
            cfg: Box::new(current.clone()),
            tab: initial_tab,
        });
    }
    if let Err(err) = ensure_slint_thread() {
        IS_OPEN.store(false, Ordering::SeqCst);
        return Err(err);
    }

    Ok(())
}

fn config_prefers_dark(cfg: &AppConfig) -> bool {
    match cfg.theme_mode.as_str() {
        "dark" => true,
        "light" => false,
        _ => theme::system_prefers_dark(),
    }
}

#[cfg(any(target_os = "windows", test))]
fn format_windows_env_info(major: u32, build: u32, arch: &str, version: &str) -> (String, String) {
    let (badge, full_os) = if major > 10 || (major == 10 && build >= 22000) {
        ("Windows11".to_string(), "Windows 11".to_string())
    } else if major == 10 {
        ("Windows10".to_string(), "Windows 10".to_string())
    } else {
        (format!("Windows{major}"), format!("Windows {major}"))
    };
    let copy_text = format!("RustPin v{version}\n系统: {full_os} (Build {build})\n架构: {arch}");
    (badge, copy_text)
}

fn os_env_badge_and_copy_text() -> (String, String) {
    let arch = std::env::consts::ARCH;
    #[cfg(target_os = "windows")]
    {
        if let Some((major, build)) = crate::floating_ui::query_windows_version() {
            return format_windows_env_info(major, build, arch, CURRENT_VERSION);
        }
        (
            "Windows".to_string(),
            format!("RustPin v{CURRENT_VERSION}\n系统: Windows\n架构: {arch}"),
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let os_name = match std::env::consts::OS {
            "macos" => "macOS",
            "linux" => "Linux",
            other => other,
        };
        (
            os_name.to_string(),
            format!("RustPin v{CURRENT_VERSION}\n系统: {os_name}\n架构: {arch}"),
        )
    }
}

fn pp_ocr_status_summary(size: &str) -> (String, bool) {
    let dir = AppConfig::pp_ocr_models_dir(size);
    let ready = model_file_names()
        .iter()
        .all(|name| dir.join(name).is_file());
    if ready {
        ("模型已就绪".into(), true)
    } else {
        ("未下载；需包含 det.onnx、rec.onnx 和字典文件".into(), false)
    }
}

fn ocr_engine_to_index(key: &str) -> i32 {
    match key {
        "windows" => 1,
        "pp_ocr" | "ppocr" => 2,
        "ai" => 3,
        _ => 0,
    }
}

fn translation_provider_to_index(key: &str) -> i32 {
    match key {
        "deepl" => 1,
        "baidu" => 2,
        "tencent" => 3,
        "youdao" => 4,
        "volcano" => 5,
        "microsoft" => 6,
        _ => 0,
    }
}

fn translation_target_lang_to_index(key: &str) -> i32 {
    match key {
        "zh-CN" | "zh" => 1,
        "en" => 2,
        "ja" => 3,
        "ko" => 4,
        _ => 0,
    }
}

fn sync_translation_provider_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
    let (endpoint, model, api_key, app_id, region) = match cfg.translation_provider.as_str() {
        "deepl" => (
            cfg.translation_deepl_endpoint.as_str(),
            "",
            cfg.translation_deepl_api_key.as_str(),
            "",
            "",
        ),
        "baidu" => (
            "",
            "",
            cfg.translation_baidu_secret_key.as_str(),
            cfg.translation_baidu_app_id.as_str(),
            "",
        ),
        "tencent" => (
            "",
            "",
            cfg.translation_tencent_secret_key.as_str(),
            cfg.translation_tencent_secret_id.as_str(),
            cfg.translation_tencent_region.as_str(),
        ),
        "youdao" => (
            "",
            "",
            cfg.translation_youdao_secret_key.as_str(),
            cfg.translation_youdao_app_id.as_str(),
            "",
        ),
        "volcano" => (
            "",
            "",
            cfg.translation_volcano_secret_key.as_str(),
            cfg.translation_volcano_access_key.as_str(),
            "",
        ),
        "microsoft" => (
            "",
            "",
            cfg.translation_microsoft_key.as_str(),
            "",
            cfg.translation_microsoft_region.as_str(),
        ),
        _ => (
            cfg.translation_ai_endpoint.as_str(),
            cfg.translation_ai_model.as_str(),
            cfg.translation_ai_api_key.as_str(),
            "",
            "",
        ),
    };
    win.set_trans_endpoint(endpoint.into());
    win.set_trans_model(model.into());
    win.set_trans_api_key(api_key.into());
    win.set_trans_app_id(app_id.into());
    win.set_trans_region(region.into());
}

fn apply_config_to_ui(win: &SettingsWindow, cfg: &AppConfig) {
    let dark = config_prefers_dark(cfg);
    win.set_dark_mode(dark);
    win.set_app_version(format!("v{CURRENT_VERSION}").into());
    let (env_badge, _) = os_env_badge_and_copy_text();
    win.set_env_badge_text(env_badge.into());
    win.set_has_update_badge(cfg.auto_check_update && cached_available_update().is_some());

    // 系统
    let theme_idx = match cfg.theme_mode.as_str() {
        "light" => 1,
        "dark" => 2,
        _ => 0,
    };
    win.set_theme_mode_index(theme_idx);
    win.set_auto_start(cfg.auto_start);
    win.set_notify_on_startup(cfg.notify_on_startup);
    win.set_show_shortcut_guide(cfg.show_shortcut_guide);
    win.set_data_dir_display(AppConfig::app_data_dir().to_string_lossy().as_ref().into());

    // 保存
    win.set_auto_save(cfg.auto_save);
    win.set_save_dir(cfg.save_dir.clone().into());
    win.set_file_prefix(cfg.file_prefix.clone().into());
    win.set_save_name_format_index(if cfg.save_name_format == "timestamp" {
        1
    } else {
        0
    });

    // OCR
    win.set_ocr_engine_index(ocr_engine_to_index(&cfg.ocr_engine));
    win.set_ocr_fallback_windows(cfg.ocr_fallback_windows);
    win.set_local_ocr_exe(cfg.local_ocr_exe.clone().into());
    win.set_local_ocr_dir(cfg.local_ocr_dir.clone().into());
    let pp_size_idx = if cfg.pp_ocr_model_size == "small" {
        1
    } else {
        0
    };
    win.set_pp_ocr_model_size_index(pp_size_idx);
    win.set_pp_ocr_models_dir(
        AppConfig::pp_ocr_models_dir(&cfg.pp_ocr_model_size)
            .to_string_lossy()
            .into_owned()
            .into(),
    );
    if !PP_OCR_DOWNLOADING.load(Ordering::SeqCst) {
        let (status, ready) = pp_ocr_status_summary(&cfg.pp_ocr_model_size);
        win.set_pp_ocr_status(status.into());
        win.set_pp_ocr_ready(ready);
    }
    win.set_pp_ocr_downloading(PP_OCR_DOWNLOADING.load(Ordering::SeqCst));
    let proto_idx = match cfg.ai_ocr_protocol.as_str() {
        "ollama" => 1,
        "anthropic" => 2,
        _ => 0,
    };
    win.set_ai_protocol_index(proto_idx);
    win.set_ai_endpoint(cfg.ai_ocr_endpoint.clone().into());
    win.set_ai_model(cfg.ai_ocr_model.clone().into());
    win.set_ai_api_key(cfg.ai_ocr_api_key.clone().into());

    // 翻译
    win.set_trans_provider_index(translation_provider_to_index(&cfg.translation_provider));
    win.set_trans_target_lang_index(translation_target_lang_to_index(
        &cfg.translation_target_lang,
    ));
    sync_translation_provider_to_ui(win, cfg);

    // 快捷键
    win.set_hotkey_capture(cfg.hotkey_capture.clone().into());
    win.set_hotkey_quick_copy(cfg.hotkey_quick_copy.clone().into());
    win.set_hotkey_delayed(cfg.hotkey_delayed_capture.clone().into());
    win.set_hotkey_pin(cfg.hotkey_pin.clone().into());
    win.set_hotkey_toggle_pins(cfg.hotkey_toggle_pins.clone().into());

    // 关于 / 更新
    let interval_idx = match cfg.update_check_interval.as_str() {
        "weekly" => 1,
        "manual" => 2,
        _ => 0,
    };
    win.set_update_interval_index(interval_idx);
    win.set_update_source_index(if cfg.update_source == "github" { 1 } else { 0 });
    if let Some(info) = cached_available_update() {
        win.set_update_status_text(format!("发现新版本 {}", info.latest).into());
        win.set_update_status_color(Color::from_rgb_u8(0x25, 0x89, 0xFF));
        win.set_update_ready_to_install(true);
        win.set_update_button_label(format!("立即更新 {}", info.latest).into());
    } else {
        win.set_update_ready_to_install(false);
        win.set_update_button_label("检查更新".into());
    }
}

/// 将 Slint `key-pressed` 传入的 `event.text` 与修饰键转换为标准快捷键字符串。
fn slint_key_to_hotkey_spec(key_text: &str, ctrl: bool, alt: bool, shift: bool) -> Option<String> {
    let mut chars = key_text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let key_name = match ch {
        // Slint 内部 Private Use Area 功能键与方向键映射
        '\u{F704}'..='\u{F71B}' => {
            let n = (ch as u32) - 0xF704 + 1;
            format!("F{n}")
        }
        '\u{F700}' => "Up".to_string(),
        '\u{F701}' => "Down".to_string(),
        '\u{F702}' => "Left".to_string(),
        '\u{F703}' => "Right".to_string(),
        '\u{F727}' => "Insert".to_string(),
        '\u{007F}' | '\u{F728}' => "Delete".to_string(),
        '\u{F729}' => "Home".to_string(),
        '\u{F72B}' => "End".to_string(),
        '\u{F72C}' => "PageUp".to_string(),
        '\u{F72D}' => "PageDown".to_string(),
        '\t' => "Tab".to_string(),
        ' ' => "Space".to_string(),
        c if c.is_ascii_alphanumeric() => c.to_ascii_uppercase().to_string(),
        '`' | '~' => "~".to_string(),
        ',' | '.' | '-' | '=' | '[' | ']' | ';' | '\'' | '/' | '\\' => ch.to_string(),
        _ => return None,
    };
    let mut parts = Vec::with_capacity(4);
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    parts.push(&key_name);
    let candidate = parts.join("+");
    parse_hotkey(&candidate).map(|p| p.label)
}

fn format_bytes_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

#[cfg(target_os = "windows")]
fn open_url(url: &str) {
    use std::os::windows::process::CommandExt;
    let _ = Command::new("cmd")
        .args(["/C", "start", "", url])
        .creation_flags(0x0800_0000)
        .spawn();
}

#[cfg(target_os = "macos")]
fn open_url(url: &str) {
    let _ = Command::new("open").arg(url).spawn();
}

#[cfg(target_os = "linux")]
fn open_url(url: &str) {
    let _ = Command::new("xdg-open").arg(url).spawn();
}

#[cfg(target_os = "windows")]
fn open_folder(path: &PathBuf) {
    use std::os::windows::process::CommandExt;
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("explorer")
        .arg(path)
        .creation_flags(0x0800_0000)
        .spawn();
}

#[cfg(target_os = "macos")]
fn open_folder(path: &PathBuf) {
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("open").arg(path).spawn();
}

#[cfg(target_os = "linux")]
fn open_folder(path: &PathBuf) {
    let _ = std::fs::create_dir_all(path);
    let _ = Command::new("xdg-open").arg(path).spawn();
}

fn run_slint_host() -> Result<(), String> {
    SLINT_CTX.with(|slot| {
        *slot.borrow_mut() = Some(SlintUiCtx {
            win: None,
            state: std::rc::Rc::new(RefCell::new(AppConfig::default())),
            reset_confirm: std::rc::Rc::new(RefCell::new(false)),
            banner: None,
            banner_timer: slint::Timer::default(),
            banner_delay: None,
            banner_hwnd: None,
        });
    });

    // 先消费线程启动前已入队的首条指令（打开设置页或显示顶部提示胶囊）。
    drain_ui_cmds();

    // 保持唯一常驻 Slint 事件循环存活，设置页与顶部提示浮窗均复用此线程。
    slint::run_event_loop_until_quit().map_err(|e| format!("Slint 事件循环错误: {e}"))?;
    Ok(())
}

fn ensure_settings_window(
    initial_cfg: AppConfig,
    initial_tab: i32,
) -> Result<SettingsWindow, String> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.win.as_ref()?.upgrade())
    });
    if let Some(w) = existing {
        return Ok(w);
    }

    let win = SettingsWindow::new().map_err(|e| format!("创建 SettingsWindow 失败: {e}"))?;
    win.set_active_tab(initial_tab);
    apply_config_to_ui(&win, &initial_cfg);

    let (state, reset_confirm) = SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let ctx = borrow.as_mut().expect("SLINT_CTX initialized");
        *ctx.state.borrow_mut() = initial_cfg;
        ctx.win = Some(win.as_weak());
        (ctx.state.clone(), ctx.reset_confirm.clone())
    });

    // 点击关闭按钮仅隐藏窗口，保持唯一 Slint 线程存活，避免二次打开触发跨线程初始化错误。
    {
        let reset_flag = reset_confirm.clone();
        win.window().on_close_requested(move || {
            IS_OPEN.store(false, Ordering::SeqCst);
            RECORDING_HOTKEY.store(false, Ordering::SeqCst);
            *reset_flag.borrow_mut() = false;
            crate::memory::reclaim_after_transient_close();
            slint::CloseRequestResponse::HideWindow
        });
    }

    // bool 配置变更
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_config_bool_changed(move |key, val| {
            let mut cfg = st.borrow_mut();
            match key.as_str() {
                "auto_start" => {
                    cfg.auto_start = val;
                    if let Err(err) = apply_auto_start(val) {
                        warn!("apply_auto_start failed: {err}");
                    }
                }
                "notify_on_startup" => cfg.notify_on_startup = val,
                "show_shortcut_guide" => cfg.show_shortcut_guide = val,
                "auto_save" => cfg.auto_save = val,
                "ocr_fallback_windows" => cfg.ocr_fallback_windows = val,
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned);
            if let Some(w) = win_weak.upgrade() {
                w.set_notice_text("已保存".into());
                w.set_notice_is_error(false);
            }
        });
    }

    // 下拉/索引配置变更
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_config_index_changed(move |key, idx| {
            let mut cfg = st.borrow_mut();
            match key.as_str() {
                "theme_mode" => {
                    cfg.theme_mode = match idx {
                        1 => "light",
                        2 => "dark",
                        _ => "system",
                    }
                    .into();
                    if let Some(w) = win_weak.upgrade() {
                        w.set_dark_mode(config_prefers_dark(&cfg));
                    }
                }
                "save_name_format" => {
                    cfg.save_name_format = if idx == 1 { "timestamp" } else { "datetime" }.into();
                }
                "ocr_engine" => {
                    cfg.ocr_engine = match idx {
                        1 => "windows",
                        2 => "pp_ocr",
                        3 => "ai",
                        _ => "local",
                    }
                    .into();
                }
                "pp_ocr_model_size" => {
                    cfg.pp_ocr_model_size = if idx == 1 { "small" } else { "tiny" }.into();
                    if let Some(w) = win_weak.upgrade() {
                        w.set_pp_ocr_models_dir(
                            AppConfig::pp_ocr_models_dir(&cfg.pp_ocr_model_size)
                                .to_string_lossy()
                                .into_owned()
                                .into(),
                        );
                        if !PP_OCR_DOWNLOADING.load(Ordering::SeqCst) {
                            let (status, ready) = pp_ocr_status_summary(&cfg.pp_ocr_model_size);
                            w.set_pp_ocr_status(status.into());
                            w.set_pp_ocr_ready(ready);
                        }
                    }
                }
                "ai_protocol" => {
                    cfg.ai_ocr_protocol = match idx {
                        1 => "ollama",
                        2 => "anthropic",
                        _ => "openai",
                    }
                    .into();
                }
                "translation_provider" => {
                    cfg.translation_provider = match idx {
                        1 => "deepl",
                        2 => "baidu",
                        3 => "tencent",
                        4 => "youdao",
                        5 => "volcano",
                        6 => "microsoft",
                        _ => "ai",
                    }
                    .into();
                    if let Some(w) = win_weak.upgrade() {
                        w.set_trans_test_status("".into());
                        w.set_trans_test_ok(false);
                        sync_translation_provider_to_ui(&w, &cfg);
                    }
                }
                "translation_target_lang" => {
                    cfg.translation_target_lang = match idx {
                        1 => "zh-CN",
                        2 => "en",
                        3 => "ja",
                        4 => "ko",
                        _ => "auto",
                    }
                    .into();
                }
                "update_interval" => {
                    cfg.update_check_interval = match idx {
                        1 => "weekly",
                        2 => "manual",
                        _ => "daily",
                    }
                    .into();
                    cfg.auto_check_update = idx != 2;
                }
                "update_source" => {
                    cfg.update_source = if idx == 1 { "github" } else { "cnb" }.into();
                }
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned);
        });
    }

    // 文本配置变更
    {
        let st = state.clone();
        win.on_config_string_changed(move |key, val| {
            let mut cfg = st.borrow_mut();
            match key.as_str() {
                "file_prefix" => cfg.file_prefix = val.to_string(),
                "save_dir" => cfg.save_dir = val.trim().to_string(),
                "local_ocr_exe" => cfg.local_ocr_exe = val.trim().to_string(),
                "local_ocr_dir" => cfg.local_ocr_dir = val.trim().to_string(),
                "ai_endpoint" => cfg.ai_ocr_endpoint = val.to_string(),
                "ai_model" => cfg.ai_ocr_model = val.to_string(),
                "ai_api_key" => cfg.ai_ocr_api_key = val.to_string(),
                "translation_endpoint" => match cfg.translation_provider.as_str() {
                    "deepl" => cfg.translation_deepl_endpoint = val.trim().to_string(),
                    _ => cfg.translation_ai_endpoint = val.trim().to_string(),
                },
                "translation_model" => cfg.translation_ai_model = val.trim().to_string(),
                "translation_api_key" => match cfg.translation_provider.as_str() {
                    "deepl" => cfg.translation_deepl_api_key = val.trim().to_string(),
                    "baidu" => cfg.translation_baidu_secret_key = val.trim().to_string(),
                    "tencent" => cfg.translation_tencent_secret_key = val.trim().to_string(),
                    "youdao" => cfg.translation_youdao_secret_key = val.trim().to_string(),
                    "volcano" => cfg.translation_volcano_secret_key = val.trim().to_string(),
                    "microsoft" => cfg.translation_microsoft_key = val.trim().to_string(),
                    _ => cfg.translation_ai_api_key = val.trim().to_string(),
                },
                "translation_app_id" => match cfg.translation_provider.as_str() {
                    "baidu" => cfg.translation_baidu_app_id = val.trim().to_string(),
                    "tencent" => cfg.translation_tencent_secret_id = val.trim().to_string(),
                    "youdao" => cfg.translation_youdao_app_id = val.trim().to_string(),
                    "volcano" => cfg.translation_volcano_access_key = val.trim().to_string(),
                    _ => {}
                },
                "translation_region" => match cfg.translation_provider.as_str() {
                    "tencent" => cfg.translation_tencent_region = val.trim().to_string(),
                    "microsoft" => cfg.translation_microsoft_region = val.trim().to_string(),
                    _ => {}
                },
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned);
        });
    }

    // 快捷键快捷预设 / 录制 / 清空
    {
        let win_weak = win.as_weak();
        win.on_start_hotkey_record(move |target| {
            RECORDING_HOTKEY.store(true, Ordering::SeqCst);
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target(target);
                w.set_hotkey_status_hint("正在录制快捷键：请按下组合键，按 Esc 取消。".into());
            }
        });
    }
    {
        let win_weak = win.as_weak();
        win.on_cancel_hotkey_record(move || {
            RECORDING_HOTKEY.store(false, Ordering::SeqCst);
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target("".into());
                w.set_hotkey_status_hint(
                    "点击「录制」后直接按下组合键（Esc 取消），修改后即时生效。".into(),
                );
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_clear_hotkey(move |target| {
            let mut cfg = st.borrow_mut();
            match target.as_str() {
                "quick_copy" => cfg.hotkey_quick_copy.clear(),
                "delayed" => cfg.hotkey_delayed_capture.clear(),
                "toggle_pins" => cfg.hotkey_toggle_pins.clear(),
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                apply_config_to_ui(&w, &cloned);
                w.set_notice_text("已清空快捷键绑定".into());
                w.set_notice_is_error(false);
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_hotkey_key_captured(move |key_text, ctrl, alt, shift| {
            let Some(w) = win_weak.upgrade() else {
                return;
            };
            let target = w.get_recording_target().to_string();
            if target.is_empty() {
                return;
            }
            let Some(combo) = slint_key_to_hotkey_spec(key_text.as_str(), ctrl, alt, shift) else {
                w.set_hotkey_status_hint(
                    "不支持单独使用普通字母/数字/空格，请搭配 Ctrl / Alt / Shift，或使用 F1~F24。"
                        .into(),
                );
                return;
            };
            RECORDING_HOTKEY.store(false, Ordering::SeqCst);
            let mut cfg = st.borrow_mut();
            match target.as_str() {
                "capture" => cfg.hotkey_capture = combo.clone(),
                "pin" => cfg.hotkey_pin = combo.clone(),
                "quick_copy" => cfg.hotkey_quick_copy = combo.clone(),
                "delayed" => cfg.hotkey_delayed_capture = combo.clone(),
                "toggle_pins" => cfg.hotkey_toggle_pins = combo.clone(),
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            w.set_recording_target("".into());
            apply_config_to_ui(&w, &cloned);
            w.set_notice_text(format!("已绑定快捷键 {combo}").into());
            w.set_notice_is_error(false);
            w.set_hotkey_status_hint(
                "点击「录制」后直接按下组合键（Esc 取消），修改后即时生效。".into(),
            );
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_hotkey_preset_clicked(move |spec| {
            let Some((kind, combo)) = spec.split_once(':') else {
                return;
            };
            RECORDING_HOTKEY.store(false, Ordering::SeqCst);
            let mut cfg = st.borrow_mut();
            match kind {
                "capture" => cfg.hotkey_capture = combo.to_string(),
                "pin" => cfg.hotkey_pin = combo.to_string(),
                _ => return,
            }
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned.clone());
            if let Some(w) = win_weak.upgrade() {
                w.set_recording_target("".into());
                apply_config_to_ui(&w, &cloned);
                w.set_notice_text(format!("已更新快捷键为 {combo}").into());
                w.set_notice_is_error(false);
            }
        });
    }

    // 数据目录修改
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_browse_data_dir(move || {
            let current = st.borrow().clone();
            if let Some(picked) =
                pick_folder_dialog(HWND::default(), "选择 RustPin 配置与数据目录", None)
            {
                match AppConfig::change_data_dir(&current, Some(&picked)) {
                    Ok(DataDirSwitchOutcome::Unchanged) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text("当前已使用该配置目录".into());
                            w.set_notice_is_error(false);
                        }
                    }
                    Ok(DataDirSwitchOutcome::Migrated(loaded))
                    | Ok(DataDirSwitchOutcome::SwitchedExisting(loaded)) => {
                        *st.borrow_mut() = loaded.clone();
                        request_save(loaded.clone());
                        if let Some(w) = win_weak.upgrade() {
                            apply_config_to_ui(&w, &loaded);
                            w.set_notice_text("配置与数据目录已更新".into());
                            w.set_notice_is_error(false);
                        }
                    }
                    Err(err) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text(err.into());
                            w.set_notice_is_error(true);
                        }
                    }
                }
            }
        });
    }

    // 导入 / 导出配置
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_export_config(move || {
            let current = st.borrow().clone();
            if let Some(path) = save_file_dialog(
                HWND::default(),
                "导出 RustPin 配置",
                "TOML 配置文件 (*.toml)\0*.toml\0所有文件 (*.*)\0*.*\0\0",
                "toml",
                "rustpin-config.toml",
                None,
            ) {
                match std::fs::write(&path, current.to_toml_string()) {
                    Ok(()) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text("配置已导出".into());
                            w.set_notice_is_error(false);
                        }
                    }
                    Err(err) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text(format!("导出失败: {err}").into());
                            w.set_notice_is_error(true);
                        }
                    }
                }
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_import_config(move || {
            if let Some(path) = pick_file_dialog(
                HWND::default(),
                "导入 RustPin 配置",
                "TOML 配置文件 (*.toml)\0*.toml\0所有文件 (*.*)\0*.*\0\0",
                None,
            ) {
                match std::fs::read_to_string(&path) {
                    Ok(content) => {
                        let loaded = AppConfig::from_toml_str(&content);
                        *st.borrow_mut() = loaded.clone();
                        request_save(loaded.clone());
                        if let Some(w) = win_weak.upgrade() {
                            apply_config_to_ui(&w, &loaded);
                            w.set_notice_text("配置已导入并生效".into());
                            w.set_notice_is_error(false);
                        }
                    }
                    Err(err) => {
                        if let Some(w) = win_weak.upgrade() {
                            w.set_notice_text(format!("导入失败: {err}").into());
                            w.set_notice_is_error(true);
                        }
                    }
                }
            }
        });
    }

    // 日志 / 保存目录 / 复制环境与版本信息
    win.on_open_logs_dir(|| {
        open_folder(&crate::logging::logs_dir());
    });
    {
        let win_weak = win.as_weak();
        win.on_copy_env_info(move || {
            let (_, copy_text) = os_env_badge_and_copy_text();
            match write_text_to_clipboard(&copy_text) {
                Ok(()) => {
                    if let Some(w) = win_weak.upgrade() {
                        w.set_notice_text("已复制环境与版本信息".into());
                        w.set_notice_is_error(false);
                    }
                }
                Err(err) => {
                    if let Some(w) = win_weak.upgrade() {
                        w.set_notice_text(format!("复制失败: {err}").into());
                        w.set_notice_is_error(true);
                    }
                }
            }
        });
    }
    {
        let st = state.clone();
        win.on_open_save_dir(move || {
            let raw = st.borrow().save_dir.trim().to_string();
            if raw.is_empty() {
                return;
            }
            open_folder(&PathBuf::from(raw));
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_browse_save_dir(move || {
            if let Some(picked) = pick_folder_dialog(HWND::default(), "选择默认截图保存目录", None)
            {
                let mut cfg = st.borrow_mut();
                cfg.save_dir = picked.to_string_lossy().into_owned();
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned.clone());
                if let Some(w) = win_weak.upgrade() {
                    w.set_save_dir(cloned.save_dir.into());
                }
            }
        });
    }

    // OCR 自动检测路径 & 路径管理
    {
        let win_weak = win.as_weak();
        win.on_detect_local_ocr(move || {
            if DETECT_OCR_BUSY.swap(true, Ordering::SeqCst) {
                return;
            }
            if let Some(w) = win_weak.upgrade() {
                w.set_local_ocr_detecting(true);
            }
            thread::spawn(move || {
                let detected = detect_local_ocr_paths();
                send_ui_cmd(UiCmd::LocalOcrDetected(detected));
            });
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_browse_ocr_path(move |kind| {
            let picked = match kind.as_str() {
                "dir" => pick_folder_dialog(HWND::default(), "选择本地 OCR 模型目录", None),
                _ => pick_file_dialog(
                    HWND::default(),
                    "选择 OCR 可执行文件",
                    "可执行文件 (*.exe)\0*.exe\0所有文件 (*.*)\0*.*\0\0",
                    None,
                ),
            };
            if let Some(path) = picked {
                let val = path.to_string_lossy().into_owned();
                let mut cfg = st.borrow_mut();
                match kind.as_str() {
                    "dir" => cfg.local_ocr_dir = val,
                    _ => cfg.local_ocr_exe = val,
                }
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned.clone());
                if let Some(w) = win_weak.upgrade() {
                    apply_config_to_ui(&w, &cloned);
                }
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_open_ocr_dir(move || {
            let raw = st.borrow().local_ocr_dir.trim().to_string();
            if raw.is_empty() {
                return;
            }
            let dir = PathBuf::from(raw);
            if dir.is_dir() {
                open_folder(&dir);
            } else if let Some(w) = win_weak.upgrade() {
                w.set_notice_text("目录不存在".into());
                w.set_notice_is_error(true);
            }
        });
    }

    // 离线 OCR 模型目录与下载
    {
        let st = state.clone();
        win.on_open_pp_ocr_models_dir(move || {
            let size = st.borrow().pp_ocr_model_size.clone();
            let dir = AppConfig::pp_ocr_models_dir(&size);
            open_folder(&dir);
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_download_pp_ocr(move || {
            if PP_OCR_DOWNLOADING.swap(true, Ordering::SeqCst) {
                return;
            }
            let size = if st.borrow().pp_ocr_model_size == "small" {
                "small".to_string()
            } else {
                "tiny".to_string()
            };
            let model_dir = AppConfig::pp_ocr_models_dir(&size);
            {
                let mut cfg = st.borrow_mut();
                cfg.pp_ocr_models = model_dir.to_string_lossy().into_owned();
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned);
            }
            if let Some(w) = win_weak.upgrade() {
                w.set_pp_ocr_downloading(true);
                w.set_pp_ocr_ready(false);
                w.set_pp_ocr_models_dir(model_dir.to_string_lossy().into_owned().into());
                w.set_pp_ocr_status(format!("正在下载离线 OCR ({size}) 模型…").into());
            }
            thread::spawn(move || {
                let result = (|| -> Result<String, String> {
                    let parent = model_dir
                        .parent()
                        .ok_or_else(|| "模型目录没有有效的父目录".to_string())?
                        .to_path_buf();
                    std::fs::create_dir_all(&parent)
                        .map_err(|e| format!("创建模型目录失败：{e}"))?;
                    let stage = parent.join(format!(".ppocr-{}-download", std::process::id()));
                    if stage.exists() {
                        let _ = std::fs::remove_dir_all(&stage);
                    }
                    std::fs::create_dir_all(&stage)
                        .map_err(|e| format!("创建临时目录失败：{e}"))?;
                    for (name, url) in model_download_urls(&size) {
                        let temp = stage.join(format!("{name}.part"));
                        send_ui_cmd(UiCmd::PpOcrProgress(format!("正在下载 {name}…")));
                        crate::updater::download_url_to_file(
                            &url,
                            &temp,
                            512 * 1024 * 1024,
                            &mut |progress| {
                                let label = match progress.total {
                                    Some(total) => format!(
                                        "正在下载 {name}：{}%",
                                        (progress.received.saturating_mul(100) / total.max(1))
                                            .min(100)
                                    ),
                                    None => format!(
                                        "正在下载 {name}：{}",
                                        format_bytes_mb(progress.received)
                                    ),
                                };
                                send_ui_cmd(UiCmd::PpOcrProgress(label));
                            },
                        )?;
                        let final_name = stage.join(name);
                        std::fs::rename(&temp, &final_name)
                            .map_err(|e| format!("保存模型文件 {name} 失败：{e}"))?;
                    }
                    let backup = parent.join(format!(".ppocr-{}-old", std::process::id()));
                    if backup.exists() {
                        let _ = std::fs::remove_dir_all(&backup);
                    }
                    if model_dir.exists() {
                        std::fs::rename(&model_dir, &backup)
                            .map_err(|e| format!("替换旧模型失败：{e}"))?;
                    }
                    std::fs::rename(&stage, &model_dir)
                        .map_err(|e| format!("安装新模型失败：{e}"))?;
                    let _ = std::fs::remove_dir_all(&backup);
                    Ok(model_dir.to_string_lossy().into_owned())
                })();
                send_ui_cmd(UiCmd::PpOcrDone(result));
            });
        });
    }

    // AI OCR 连接测试
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_test_ai_ocr(move || {
            let ai_cfg = {
                let c = st.borrow();
                AiVisionOcrConfig {
                    protocol: AiApiProtocol::from_key(&c.ai_ocr_protocol),
                    endpoint: c.ai_ocr_endpoint.trim().to_string(),
                    api_key: c.ai_ocr_api_key.trim().to_string(),
                    model: c.ai_ocr_model.trim().to_string(),
                    ..AiVisionOcrConfig::default()
                }
            };
            if let Some(w) = win_weak.upgrade() {
                w.set_ai_test_busy(true);
                w.set_ai_test_status("正在测试连接…".into());
            }
            thread::spawn(move || {
                let engine = AiVisionOcrEngine::new(ai_cfg);
                let res = engine
                    .test_connection()
                    .map(|_| "连接成功".to_string())
                    .map_err(|e| format!("失败: {e}"));
                send_ui_cmd(UiCmd::AiTestDone(res));
            });
        });
    }

    // 翻译试译测试
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_test_translation(move || {
            let trans_cfg = st.borrow().to_translation_config();
            if let Some(w) = win_weak.upgrade() {
                w.set_trans_test_busy(true);
                w.set_trans_test_ok(false);
                w.set_trans_test_status("正在测试翻译…".into());
            }
            thread::spawn(move || {
                let res = test_translation(&trans_cfg)
                    .map(|sample| format!("测试成功：{sample}"))
                    .map_err(|e| format!("失败：{e}"));
                send_ui_cmd(UiCmd::TransTestDone(res));
            });
        });
    }

    // 恢复默认设置（二次确认）
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        let confirm = reset_confirm.clone();
        win.on_reset_defaults_clicked(move || {
            let mut flag = confirm.borrow_mut();
            if !*flag {
                *flag = true;
                if let Some(w) = win_weak.upgrade() {
                    w.set_reset_confirming(true);
                }
                return;
            }
            *flag = false;
            let defaults = AppConfig::default();
            *st.borrow_mut() = defaults.clone();
            request_save(defaults.clone());
            if let Some(w) = win_weak.upgrade() {
                w.set_reset_confirming(false);
                apply_config_to_ui(&w, &defaults);
                w.set_notice_text("已恢复所有默认设置".into());
                w.set_notice_is_error(false);
            }
        });
    }

    // 检查更新 / 下载并安装更新
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_check_update_clicked(move || {
            if UPDATE_BUSY.swap(true, Ordering::SeqCst) {
                return;
            }
            if let Some(AvailableUpdate { latest, source, .. }) = cached_available_update() {
                if let Some(w) = win_weak.upgrade() {
                    w.set_update_busy(true);
                    w.set_update_downloading(true);
                    w.set_update_progress(0.0);
                    w.set_update_progress_text("准备下载…".into());
                    w.set_update_button_label("正在更新…".into());
                    w.set_update_status_text(format!("正在下载 {latest}…").into());
                    w.set_update_status_color(Color::from_rgb_u8(0x25, 0x89, 0xFF));
                }
                thread::spawn(move || {
                    let res = download_and_install(&latest, source, &mut |progress| {
                        send_ui_cmd(UiCmd::UpdateDownloadProgress(progress));
                    });
                    send_ui_cmd(UiCmd::UpdateInstallDone(res));
                });
                return;
            }
            let pref = UpdateSourcePref::from_key(&st.borrow().update_source);
            if let Some(w) = win_weak.upgrade() {
                w.set_update_busy(true);
                w.set_update_downloading(false);
                w.set_update_button_label("检查中…".into());
                w.set_update_status_text("正在查询最新版本…".into());
            }
            thread::spawn(move || {
                let check = check_latest_release(pref);
                sync_cached_from_check_result(&check.result);
                send_ui_cmd(UiCmd::UpdateChecked(check.result));
            });
        });
    }

    // 外部链接
    win.on_open_external_link(|kind| match kind.as_str() {
        "issues" => open_url(ISSUES_URL),
        "releases" => open_url(RELEASES_URL),
        "feedback" => open_url(FEEDBACK_URL),
        _ => open_url(REPO_URL),
    });

    win.show()
        .map_err(|e| format!("显示 SettingsWindow 失败: {e}"))?;
    Ok(win)
}

fn measure_banner_width_logical(text: &str, has_icon: bool) -> f32 {
    let text_w: f32 = text
        .chars()
        .map(|c| if c.is_ascii() { 7.6 } else { 13.5 })
        .sum();
    let extra = if has_icon { 58.0 } else { 36.0 };
    (text_w + extra).clamp(132.0, 420.0)
}

#[cfg(target_os = "windows")]
fn find_and_style_banner_hwnd() -> Option<HWND> {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    };
    let hwnd = unsafe { FindWindowW(None, w!("RustPin.TopBanner")).ok()? };
    if hwnd.0.is_null() {
        return None;
    }
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let want = ex
            | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT).0 as isize;
        if want != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
        }
    }
    Some(hwnd)
}

#[cfg(target_os = "windows")]
fn position_banner_top_center(hwnd: HWND, logical_w: f32, logical_h: f32) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let mon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let work = unsafe {
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        }
    };
    let scale = crate::floating_ui::window_scale_factor(hwnd).clamp(1.0, 3.0);
    let pw = (logical_w * scale).round() as i32;
    let ph = (logical_h * scale).round() as i32;
    let x = work.left + ((work.right - work.left) - pw) / 2;
    let y = work.top + (34.0 * scale).round() as i32;
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            pw,
            ph,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

fn ensure_banner_window() -> Option<TopBanner> {
    let existing = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.banner.as_ref()?.upgrade())
    });
    if let Some(b) = existing {
        return Some(b);
    }
    let banner = match TopBanner::new() {
        Ok(b) => b,
        Err(err) => {
            error!("创建 TopBanner 失败: {err}");
            return None;
        }
    };
    let weak = banner.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.banner = Some(weak);
        }
    });
    Some(banner)
}

fn apply_banner_request(req: BannerRequest) {
    let Some(banner) = ensure_banner_window() else {
        return;
    };
    let dark = theme::is_dark();
    banner.set_dark_mode(dark);

    let (logical_w, logical_h, auto_dismiss_ms, delay_state) = match req {
        BannerRequest::Text {
            text,
            ms,
            loading,
            is_success,
            is_error,
        } => {
            let has_icon = loading || is_success || is_error;
            let lw = measure_banner_width_logical(&text, has_icon);
            let lh = 42.0;
            banner.set_mode(0);
            banner.set_text(text.into());
            banner.set_loading(loading);
            banner.set_is_success(is_success);
            banner.set_is_error(is_error);
            banner.set_banner_width(lw);
            banner.set_banner_height(lh);
            (lw, lh, (ms > 0).then_some(ms), None)
        }
        BannerRequest::Copied { text, ms } => {
            let label = if text.is_empty() {
                "已复制到剪贴板".to_string()
            } else {
                text
            };
            let lw = measure_banner_width_logical(&label, true);
            let lh = 44.0;
            banner.set_mode(1);
            banner.set_text(label.into());
            banner.set_loading(false);
            banner.set_is_success(true);
            banner.set_is_error(false);
            banner.set_banner_width(lw);
            banner.set_banner_height(lh);
            (lw, lh, (ms > 0).then_some(ms), None)
        }
        BannerRequest::CaptureDelay { deadline, duration } => {
            let lw = 176.0;
            let lh = 52.0;
            let now = std::time::Instant::now();
            let remain = deadline.saturating_duration_since(now);
            let secs = remain.as_secs_f32().ceil().max(0.0) as u32;
            let total = duration.as_secs_f32().max(0.001);
            let progress = (remain.as_secs_f32() / total).clamp(0.0, 1.0);
            banner.set_mode(2);
            banner.set_text("延迟截图".into());
            banner.set_loading(false);
            banner.set_is_success(false);
            banner.set_is_error(false);
            banner.set_countdown_text(format!("{secs}s").into());
            banner.set_progress(progress);
            banner.set_banner_width(lw);
            banner.set_banner_height(lh);
            (lw, lh, None, Some((deadline, duration)))
        }
    };

    let first_show = SLINT_CTX.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|ctx| ctx.banner_hwnd)
            .is_none()
    });
    if first_show {
        let _ = banner.show();
        #[cfg(target_os = "windows")]
        if let Some(hwnd) = find_and_style_banner_hwnd() {
            SLINT_CTX.with(|slot| {
                if let Some(ctx) = slot.borrow_mut().as_mut() {
                    ctx.banner_hwnd = Some(hwnd.0 as isize);
                }
            });
            position_banner_top_center(hwnd, logical_w, logical_h);
        }
    } else {
        #[cfg(target_os = "windows")]
        {
            let raw = SLINT_CTX.with(|slot| slot.borrow().as_ref().and_then(|ctx| ctx.banner_hwnd));
            if let Some(r) = raw {
                position_banner_top_center(HWND(r as *mut _), logical_w, logical_h);
            } else {
                let _ = banner.show();
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = banner.show();
        }
    }
    BANNER_VISIBLE.store(true, Ordering::SeqCst);

    SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return;
        };
        ctx.banner_timer.stop();
        ctx.banner_delay = delay_state;
        if let Some(ms) = auto_dismiss_ms {
            ctx.banner_timer.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(ms as u64),
                || {
                    hide_banner_on_slint_thread();
                },
            );
        } else if delay_state.is_some() {
            ctx.banner_timer.start(
                slint::TimerMode::Repeated,
                std::time::Duration::from_millis(33),
                || {
                    update_banner_delay_on_slint_thread();
                },
            );
        }
    });
}

fn update_banner_delay_on_slint_thread() {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        let Some((deadline, duration)) = ctx.banner_delay else {
            return;
        };
        let Some(banner) = ctx.banner.as_ref().and_then(|w| w.upgrade()) else {
            return;
        };
        let remain = deadline.saturating_duration_since(std::time::Instant::now());
        let secs = remain.as_secs_f32().ceil().max(0.0) as u32;
        let total = duration.as_secs_f32().max(0.001);
        let progress = (remain.as_secs_f32() / total).clamp(0.0, 1.0);
        banner.set_countdown_text(format!("{secs}s").into());
        banner.set_progress(progress);
    });
}

fn hide_banner_on_slint_thread() {
    BANNER_VISIBLE.store(false, Ordering::SeqCst);
    SLINT_CTX.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(ctx) = borrow.as_mut() else {
            return;
        };
        ctx.banner_timer.stop();
        ctx.banner_delay = None;
        if let Some(banner) = ctx.banner.as_ref().and_then(|w| w.upgrade()) {
            banner.set_loading(false);
            #[cfg(target_os = "windows")]
            if let Some(r) = ctx.banner_hwnd {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
                        HWND(r as *mut _),
                        windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                    );
                }
                return;
            }
            let _ = banner.hide();
        }
    });
}

/// 在常驻 Slint UI 线程内即时消费跨线程指令（由 `invoke_from_event_loop` 触发）。
fn drain_ui_cmds() {
    let batch: Vec<UiCmd> = match pending_ui_cmds().lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => return,
    };
    if batch.is_empty() {
        return;
    }
    for cmd in batch {
        match cmd {
            UiCmd::ShowBanner(req) => {
                apply_banner_request(req);
                continue;
            }
            UiCmd::RefreshBannerDelay => {
                update_banner_delay_on_slint_thread();
                continue;
            }
            UiCmd::HideBanner => {
                hide_banner_on_slint_thread();
                continue;
            }
            UiCmd::Open { cfg, tab } => {
                let exists = SLINT_CTX.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .and_then(|ctx| ctx.win.as_ref()?.upgrade())
                        .is_some()
                });
                if !exists {
                    if let Err(err) = ensure_settings_window(*cfg, tab) {
                        error!("Slint 设置中心创建失败: {err}");
                        IS_OPEN.store(false, Ordering::SeqCst);
                    }
                    continue;
                }
                SLINT_CTX.with(|slot| {
                    let borrow = slot.borrow();
                    let Some(ctx) = borrow.as_ref() else {
                        return;
                    };
                    let Some(w) = ctx.win.as_ref().and_then(|wk| wk.upgrade()) else {
                        return;
                    };
                    *ctx.state.borrow_mut() = (*cfg).clone();
                    w.set_active_tab(tab);
                    w.set_notice_text("".into());
                    w.set_reset_confirming(false);
                    w.set_recording_target("".into());
                    apply_config_to_ui(&w, &cfg);
                    let _ = w.show();
                    IS_OPEN.store(true, Ordering::SeqCst);
                });
                continue;
            }
            other => {
                dispatch_settings_cmd(other);
            }
        }
    }
}

fn dispatch_settings_cmd(cmd: UiCmd) {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        if let UiCmd::RefreshTheme = &cmd {
            if let Some(b) = ctx.banner.as_ref().and_then(|wk| wk.upgrade()) {
                b.set_dark_mode(theme::is_dark());
            }
        }
        let Some(w) = ctx.win.as_ref().and_then(|wk| wk.upgrade()) else {
            return;
        };
        let st_timer = &ctx.state;
        match cmd {
            UiCmd::Open { .. }
            | UiCmd::ShowBanner(_)
            | UiCmd::RefreshBannerDelay
            | UiCmd::HideBanner => {}
            UiCmd::RefreshTheme => {
                let dark = config_prefers_dark(&st_timer.borrow());
                w.set_dark_mode(dark);
            }
            UiCmd::RefreshUpdateBadge => {
                let show =
                    st_timer.borrow().auto_check_update && cached_available_update().is_some();
                w.set_has_update_badge(show);
            }
            UiCmd::SyncUpdatePrefs {
                auto_check,
                ignored_version,
            } => {
                let mut cfg = st_timer.borrow_mut();
                cfg.auto_check_update = auto_check;
                cfg.ignored_update_version = ignored_version;
                w.set_has_update_badge(auto_check && cached_available_update().is_some());
            }
            UiCmd::SyncConfig(cfg) => {
                *st_timer.borrow_mut() = (*cfg).clone();
                apply_config_to_ui(&w, &cfg);
            }
            UiCmd::ShowNotice { text, is_error } => {
                w.set_notice_text(text.into());
                w.set_notice_is_error(is_error);
            }
            UiCmd::UpdateChecked(res) => {
                UPDATE_BUSY.store(false, Ordering::SeqCst);
                w.set_update_busy(false);
                w.set_update_downloading(false);
                w.set_update_button_label("检查更新".into());
                w.set_update_ready_to_install(false);
                match res {
                    UpdateCheckResult::UpdateAvailable { latest, source, .. } => {
                        let src = match source {
                            UpdateSource::Cnb => "CNB",
                            UpdateSource::GitHub => "GitHub",
                        };
                        w.set_update_status_text(format!("发现新版本 {latest}（{src}）").into());
                        w.set_update_status_color(Color::from_rgb_u8(0x25, 0x89, 0xFF));
                        w.set_update_ready_to_install(true);
                        w.set_update_button_label(format!("立即更新 {latest}").into());
                        w.set_has_update_badge(true);
                        info!("发现新版本: {latest}");
                    }
                    UpdateCheckResult::UpToDate { current, .. } => {
                        w.set_update_status_text(format!("已是最新版本 {current}").into());
                        w.set_update_status_color(Color::from_rgb_u8(0x22, 0xC5, 0x5E));
                        w.set_has_update_badge(false);
                    }
                    UpdateCheckResult::NoReleasePublished { .. } => {
                        w.set_update_status_text("暂未发布新版本".into());
                        w.set_update_status_color(Color::from_rgb_u8(0x87, 0x92, 0xA3));
                    }
                    UpdateCheckResult::NotModified => {
                        w.set_update_status_text("当前已是最新（缓存未变化）".into());
                        w.set_update_status_color(Color::from_rgb_u8(0x22, 0xC5, 0x5E));
                    }
                    UpdateCheckResult::Failed(err) => {
                        w.set_update_status_text(err.into());
                        w.set_update_status_color(Color::from_rgb_u8(0xF5, 0x9E, 0x0B));
                    }
                }
                post_controller(WM_UPDATE_STATE_CHANGED);
            }
            UiCmd::UpdateDownloadProgress(p) => {
                if let Some(total) = p.total {
                    if total > 0 {
                        let ratio = (p.received as f32 / total as f32).clamp(0.0, 1.0);
                        w.set_update_progress(ratio);
                        w.set_update_progress_text(
                            format!(
                                "{}% ({}/{})",
                                (ratio * 100.0).round() as u32,
                                format_bytes_mb(p.received),
                                format_bytes_mb(total)
                            )
                            .into(),
                        );
                    }
                } else {
                    w.set_update_progress(0.0);
                    w.set_update_progress_text(format_bytes_mb(p.received).into());
                }
            }
            UiCmd::UpdateInstallDone(res) => {
                UPDATE_BUSY.store(false, Ordering::SeqCst);
                w.set_update_busy(false);
                match res {
                    Ok(()) => {
                        w.set_update_progress(1.0);
                        w.set_update_progress_text("校验完成，正在重启…".into());
                        w.set_update_status_text("更新已就绪，即将自动重启".into());
                        w.set_update_status_color(Color::from_rgb_u8(0x22, 0xC5, 0x5E));
                        std::process::exit(0);
                    }
                    Err(err) => {
                        w.set_update_downloading(false);
                        w.set_update_button_label("重试更新".into());
                        w.set_update_status_text(err.into());
                        w.set_update_status_color(Color::from_rgb_u8(0xEF, 0x44, 0x44));
                    }
                }
            }
            UiCmd::LocalOcrDetected(detected) => {
                DETECT_OCR_BUSY.store(false, Ordering::SeqCst);
                w.set_local_ocr_detecting(false);
                let mut found_any = false;
                let mut cfg = st_timer.borrow_mut();
                if let Some(p) = detected.ocr_exe_path {
                    cfg.local_ocr_exe = p.to_string_lossy().into_owned();
                    found_any = true;
                }
                if let Some(p) = detected.runtime_dir {
                    cfg.local_ocr_dir = p.to_string_lossy().into_owned();
                    found_any = true;
                }
                if found_any {
                    let cloned = cfg.clone();
                    drop(cfg);
                    request_save(cloned.clone());
                    apply_config_to_ui(&w, &cloned);
                    w.set_notice_text("已自动填充检测路径".into());
                    w.set_notice_is_error(false);
                } else {
                    w.set_notice_text("未检测到本地 OCR 组件，请手动选择".into());
                    w.set_notice_is_error(true);
                }
            }
            UiCmd::PpOcrProgress(text) => {
                w.set_pp_ocr_status(text.into());
            }
            UiCmd::PpOcrDone(res) => {
                PP_OCR_DOWNLOADING.store(false, Ordering::SeqCst);
                w.set_pp_ocr_downloading(false);
                match res {
                    Ok(path) => {
                        w.set_pp_ocr_ready(true);
                        w.set_pp_ocr_status(format!("模型已安装：{path}").into());
                        w.set_notice_text("离线 OCR 模型下载完成".into());
                        w.set_notice_is_error(false);
                    }
                    Err(err) => {
                        w.set_pp_ocr_ready(false);
                        w.set_pp_ocr_status(format!("模型下载失败：{err}").into());
                        w.set_notice_text("离线 OCR 模型下载失败".into());
                        w.set_notice_is_error(true);
                    }
                }
            }
            UiCmd::AiTestDone(res) => {
                w.set_ai_test_busy(false);
                match res {
                    Ok(msg) => {
                        w.set_ai_test_status(msg.into());
                        w.set_notice_text("AI 连接测试成功".into());
                        w.set_notice_is_error(false);
                    }
                    Err(msg) => {
                        w.set_ai_test_status(msg.into());
                        w.set_notice_text("AI 连接测试失败".into());
                        w.set_notice_is_error(true);
                    }
                }
            }
            UiCmd::TransTestDone(res) => {
                w.set_trans_test_busy(false);
                match res {
                    Ok(msg) => {
                        w.set_trans_test_ok(true);
                        w.set_trans_test_status(msg.into());
                        w.set_notice_text("翻译连接测试成功".into());
                        w.set_notice_is_error(false);
                    }
                    Err(msg) => {
                        w.set_trans_test_ok(false);
                        w.set_trans_test_status(msg.into());
                        w.set_notice_text("翻译连接测试失败".into());
                        w.set_notice_is_error(true);
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocr_engine_to_index_maps_all_keys() {
        assert_eq!(ocr_engine_to_index("local"), 0);
        assert_eq!(ocr_engine_to_index("windows"), 1);
        assert_eq!(ocr_engine_to_index("pp_ocr"), 2);
        assert_eq!(ocr_engine_to_index("ppocr"), 2);
        assert_eq!(ocr_engine_to_index("ai"), 3);
        assert_eq!(ocr_engine_to_index("unknown"), 0);
    }

    #[test]
    fn translation_provider_and_lang_map_all_keys() {
        assert_eq!(translation_provider_to_index("ai"), 0);
        assert_eq!(translation_provider_to_index("deepl"), 1);
        assert_eq!(translation_provider_to_index("baidu"), 2);
        assert_eq!(translation_provider_to_index("tencent"), 3);
        assert_eq!(translation_provider_to_index("youdao"), 4);
        assert_eq!(translation_provider_to_index("volcano"), 5);
        assert_eq!(translation_provider_to_index("microsoft"), 6);
        assert_eq!(translation_provider_to_index("unknown"), 0);

        assert_eq!(translation_target_lang_to_index("auto"), 0);
        assert_eq!(translation_target_lang_to_index("zh-CN"), 1);
        assert_eq!(translation_target_lang_to_index("en"), 2);
        assert_eq!(translation_target_lang_to_index("ja"), 3);
        assert_eq!(translation_target_lang_to_index("ko"), 4);
    }

    #[test]
    fn format_windows_env_info_distinguishes_win10_and_win11() {
        let (badge11, copy11) = format_windows_env_info(10, 26100, "x86_64", "0.4.1");
        assert_eq!(badge11, "Windows11");
        assert_eq!(
            copy11,
            "RustPin v0.4.1\n系统: Windows 11 (Build 26100)\n架构: x86_64"
        );

        let (badge10, copy10) = format_windows_env_info(10, 19045, "aarch64", "0.4.1");
        assert_eq!(badge10, "Windows10");
        assert_eq!(
            copy10,
            "RustPin v0.4.1\n系统: Windows 10 (Build 19045)\n架构: aarch64"
        );
    }
}
