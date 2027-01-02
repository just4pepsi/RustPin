//! RustPin 应用主控模块：事件循环、热键/托盘调度与截图结果编排。

pub(crate) mod bus;
mod capture;
mod controller;
mod dispatch;
pub(crate) mod events;
mod win32_bridge;

use std::cell::RefCell;
use std::time::{Duration, Instant};

use rustpin_platform::{
    read_clipboard_content, ClipboardContent, ClipboardListener, HotKeyRegistration, PlatformError,
    TrayIcon, WindowHandle, HOTKEY_CAPTURE_ID, HOTKEY_CLIPBOARD_POPUP_ID,
    HOTKEY_DELAYED_CAPTURE_ID, HOTKEY_DEMO_CANVAS_ID, HOTKEY_FULLSCREEN_ID, HOTKEY_IMAGE_EDITOR_ID,
    HOTKEY_OPEN_HISTORY_ID, HOTKEY_PIN_ID, HOTKEY_QUICK_COPY_ID, HOTKEY_QUICK_TRANSLATE_ID,
    HOTKEY_RECORD_ID, HOTKEY_RESTORE_PIN_ID, HOTKEY_TOGGLE_PINS_ID,
};
use tracing::{info, warn};

use crate::app_events::AppEvent;
use crate::config::AppConfig;
use crate::controller_bus::{self, ControllerMsg};
use crate::history::HistoryStore;
use crate::overlay::ActiveOverlay;
use crate::{
    app_icon, config, history_ui, memory, pin, record_ui, settings_ui, text_engine, theme, toast,
    update_schedule, updater, LaunchArgs,
};

pub(super) const IDLE_MAINTENANCE_INTERVAL: Duration = Duration::from_secs(60);
pub(super) const BG_UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
pub(super) const DELAYED_CAPTURE_TICK: Duration = Duration::from_millis(32);
pub(super) const CLIPBOARD_DEBOUNCE_DELAY: Duration = Duration::from_millis(120);

pub(super) struct GlobalHotkeySet {
    pub(super) regs: Vec<HotKeyRegistration>,
}

impl GlobalHotkeySet {
    pub(super) fn register_all(owner: WindowHandle, cfg: &AppConfig) -> (Self, bool) {
        let entries: [(i32, &str); 13] = [
            (HOTKEY_CAPTURE_ID, &cfg.hotkey_capture),
            (HOTKEY_QUICK_COPY_ID, &cfg.hotkey_quick_copy),
            (HOTKEY_DELAYED_CAPTURE_ID, &cfg.hotkey_delayed_capture),
            (HOTKEY_FULLSCREEN_ID, &cfg.hotkey_fullscreen),
            (HOTKEY_RECORD_ID, &cfg.hotkey_record),
            (HOTKEY_DEMO_CANVAS_ID, &cfg.hotkey_demo_canvas),
            (HOTKEY_IMAGE_EDITOR_ID, &cfg.hotkey_image_editor),
            (HOTKEY_PIN_ID, &cfg.hotkey_pin),
            (HOTKEY_TOGGLE_PINS_ID, &cfg.hotkey_toggle_pins),
            (HOTKEY_RESTORE_PIN_ID, &cfg.hotkey_restore_pin),
            (HOTKEY_OPEN_HISTORY_ID, &cfg.hotkey_open_history),
            (HOTKEY_CLIPBOARD_POPUP_ID, &cfg.hotkey_clipboard_popup),
            (HOTKEY_QUICK_TRANSLATE_ID, &cfg.hotkey_quick_translate),
        ];
        let mut regs = Vec::with_capacity(entries.len());
        let mut any_conflict = false;
        for (id, spec) in entries {
            match HotKeyRegistration::register_optional(owner, id, spec) {
                Ok(Some(reg)) => regs.push(reg),
                Ok(None) => {}
                Err(err) => {
                    warn!(id, spec = %spec, "failed to bind global hotkey: {err}");
                    any_conflict = true;
                }
            }
        }
        (Self { regs }, any_conflict)
    }

    pub(super) fn display_for(&self, id: i32) -> Option<String> {
        self.regs
            .iter()
            .find(|r| r.id() == id)
            .map(HotKeyRegistration::display_label)
    }
}

pub(super) struct AppController {
    pub(super) owner: WindowHandle,
    pub(super) tray: TrayIcon,
    pub(super) global_hotkeys: GlobalHotkeySet,
    pub(super) overlay: Option<ActiveOverlay>,
    pub(super) delayed_capture_at: Option<Instant>,
    pub(super) delayed_capture_timer: slint::Timer,
    pub(super) clipboard_debounce_timer: slint::Timer,
    pub(super) _idle_maintenance_timer: slint::Timer,
    pub(super) bg_update_timer: slint::Timer,
    pub(super) tray_check_timer: slint::Timer,
    pub(super) tray_check_active: bool,
    pub(super) overlay_quick_copy: bool,
    pub(super) overlay_persist_corner: bool,
    pub(super) editing_pin: Option<u64>,
    pub(super) config: AppConfig,
    pub(super) history: HistoryStore,
    pub(super) quick_translate_capturing: bool,
    pub(super) clipboard_suppress_until: Option<Instant>,
    pub(super) update_in_flight: bool,
    pub(super) update_notified_version: String,
    pub(super) last_tray_update_badge: bool,
}

thread_local! {
    /// 进程主线程唯一主控制器实例（与 Slint 事件循环同线程，满足 macOS AppKit 主线程约束）。
    static CONTROLLER: RefCell<Option<AppController>> = const { RefCell::new(None) };
}

pub(super) fn with_controller<R>(f: impl FnOnce(&AppController) -> R) -> Option<R> {
    CONTROLLER.with(|slot| slot.borrow().as_ref().map(f))
}

pub(super) fn with_controller_mut<R>(f: impl FnOnce(&mut AppController) -> R) -> Option<R> {
    CONTROLLER.with(|slot| slot.borrow_mut().as_mut().map(f))
}

pub(super) fn update_interaction_active(c: &AppController) -> bool {
    c.overlay.is_some()
        || c.editing_pin.is_some()
        || c.delayed_capture_at.is_some()
        || record_ui::is_active()
        || crate::image_editor::active_count() > 0
        || settings_ui::is_open()
        || rustpin_platform::is_user_busy_or_fullscreen()
}

pub(super) fn maybe_notify_cached_update() {
    let notice = with_controller_mut(|c| {
        if update_interaction_active(c) || !c.config.auto_check_update {
            return None;
        }
        let info = updater::cached_available_update()?;
        let now = update_schedule::unix_now();
        if update_schedule::should_suppress_version(&c.config.skipped_version, &info.latest)
            || update_schedule::is_snoozed(
                now,
                &c.config.update_snoozed_version,
                c.config.update_snooze_until,
                &info.latest,
            )
            || c.update_notified_version == info.latest
        {
            return None;
        }
        c.update_notified_version.clone_from(&info.latest);
        // 展示后立即持久化 24 小时冷却，防止用户重启软件后同一版本重复打扰。
        c.config.update_snoozed_version.clone_from(&info.latest);
        c.config.update_snooze_until = now.saturating_add(update_schedule::SNOOZE_DURATION_SECS);
        if let Err(err) = c.config.save() {
            warn!("failed to persist update snooze window: {err}");
        }
        let summary = updater::summarize_release_notes(info.notes.as_deref(), 56);
        let subtitle = if summary.is_empty() {
            format!("来自 {}，点击可查看详情或一键更新", info.source.label())
        } else {
            summary
        };
        Some((info.latest, subtitle))
    })
    .flatten();
    if let Some((version_tag, subtitle)) = notice {
        toast::show_update_toast(version_tag, subtitle);
    }
}

pub(super) fn on_delayed_capture_timer() {
    let fire = with_controller_mut(|c| {
        let Some(deadline) = c.delayed_capture_at else {
            c.delayed_capture_timer.stop();
            return Some(false);
        };
        Some(Instant::now() >= deadline)
    })
    .flatten();
    match fire {
        Some(true) => {
            with_controller_mut(AppController::start_capture);
        }
        Some(false) => toast::refresh_capture_delay(),
        None => {}
    }
}

pub(super) fn on_clipboard_debounce_timer() {
    let suppressed = with_controller(|c| {
        c.quick_translate_capturing
            || c.clipboard_suppress_until
                .is_some_and(|until| Instant::now() < until)
    })
    .unwrap_or(false);
    if suppressed {
        return;
    }
    let content = match read_clipboard_content() {
        Ok(Some(c)) => c,
        Ok(None) => return,
        Err(err) => {
            warn!("failed to read clipboard content for history: {err}");
            return;
        }
    };
    let recorded = with_controller_mut(|c| {
        let res = match content {
            ClipboardContent::Image(ref frame) => c.history.record_clipboard_image(frame),
            ClipboardContent::Text(ref text) => c.history.record_clipboard_text(text),
        };
        match res {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(err) => {
                warn!("failed to archive clipboard history: {err}");
                false
            }
        }
    })
    .unwrap_or(false);
    if recorded {
        history_ui::refresh_if_open();
        settings_ui::refresh_clipboard_popup_if_open();
    }
}

fn on_idle_maintenance_timer() {
    let has_overlay = with_controller(|c| c.overlay.is_some()).unwrap_or(false);
    memory::periodic_idle_maintenance(has_overlay);
    let pruned = with_controller_mut(|c| {
        let retention = config::HistoryRetention::from_key(&c.config.history_retention);
        if c.history.has_expired(retention) {
            // 先从磁盘重载再清理，避免覆盖设置页中已执行的删除/清空操作。
            c.history.reload();
            c.history.prune_expired(retention)
        } else {
            0
        }
    })
    .unwrap_or(0);
    if pruned > 0 {
        history_ui::refresh_if_open();
        settings_ui::refresh_clipboard_popup_if_open();
    }
    maybe_notify_cached_update();
}

pub(super) fn on_tray_check_timer() {
    with_controller_mut(AppController::restore_tray_after_check);
}

pub(super) fn on_bg_update_timer() {
    let check_job = with_controller_mut(|c| {
        let enabled = c.config.update_check_interval != "manual";
        let now = update_schedule::unix_now();
        let due = update_schedule::is_due(
            now,
            c.config.last_check_time,
            c.config.update_retry_at,
            &c.config.update_check_interval,
        );
        let already_running = c.update_in_flight || settings_ui::update_is_busy();
        if enabled {
            c.schedule_bg_update_check(BG_UPDATE_CHECK_INTERVAL);
        } else {
            c.bg_update_timer.stop();
        }
        if !enabled || !due || already_running {
            return None;
        }
        c.update_in_flight = true;
        Some((
            c.config.update_source.clone(),
            c.config.update_etag.clone(),
            now,
        ))
    })
    .flatten();

    let Some((source_key, etag, started_at)) = check_job else {
        return;
    };
    let pref = updater::UpdateSourcePref::from_key(&source_key);
    std::thread::spawn(move || {
        let check = updater::check_latest_release_cached(pref, &etag);
        controller_bus::send(ControllerMsg::BgUpdateDone {
            source_key,
            started_at,
            check,
        });
    });
}

/// 初始化常驻托盘、全局热键、定时巡检并在主线程运行 Slint 事件循环。
pub(crate) fn run_app(config: AppConfig, launch_args: LaunchArgs) -> Result<(), PlatformError> {
    // 1. 立即在进程主线程初始化 Slint 上下文与后端（启动即预热 winit 事件循环与定时器队列）。
    settings_ui::init_on_main_thread()?;

    // 2. 后台预热系统字体索引；开机自启时延后 2.5s 避开登录瞬间磁盘/CPU 争抢，手动启动立即预热。
    let delay_prewarm = launch_args.auto_start;
    std::thread::spawn(move || {
        if delay_prewarm {
            std::thread::sleep(Duration::from_millis(2500));
        }
        text_engine::prewarm();
    });

    let bridge = win32_bridge::PlatformBridgeWindow::create()?;
    let owner = bridge.handle();

    config::sync_runtime_system_shortcuts(&config.sys_shortcuts);
    config::sync_runtime_pin_hotkey(&config.hotkey_pin);
    config::sync_runtime_toolbar_layouts(
        &config.toolbar_order,
        &config.toolbar_hidden,
        &config.record_toolbar_order,
        &config.record_toolbar_hidden,
        &config.demo_toolbar_order,
        &config.demo_toolbar_hidden,
    );
    theme::apply_appearance(
        &config.theme_mode,
        &config.theme_accent,
        &config.theme_surface,
        config.toolbar_scale,
        &config.toolbar_radius_style,
        config.toolbar_opacity,
    );
    pin::apply_pin_preferences(
        &config.pin_card_style,
        &config.pin_border_color,
        config.pin_border_width,
        config.pin_corner_radius,
        &config.pin_double_click,
        &config.pin_top_edge_dock,
        config.pin_default_topmost,
    );

    let (global_hotkeys, _) = GlobalHotkeySet::register_all(owner, &config);
    let capture_label = global_hotkeys
        .display_for(HOTKEY_CAPTURE_ID)
        .unwrap_or_default();
    let tooltip = match (
        capture_label.is_empty(),
        global_hotkeys.display_for(HOTKEY_PIN_ID),
    ) {
        (false, Some(p)) => format!("RustPin ({capture_label} / {p})"),
        (false, None) => format!("RustPin ({capture_label})"),
        (true, Some(p)) => format!("RustPin ({p})"),
        (true, None) => "RustPin".to_string(),
    };
    let mut tray = TrayIcon::create(owner, &tooltip)?;
    if config.app_icon != "default" || theme::is_dark() {
        app_icon::apply_tray_icon_with_badge(&mut tray, &config.app_icon, false);
    }
    let _clipboard_listener = match ClipboardListener::start(owner) {
        Ok(guard) => {
            info!("system clipboard history listener enabled");
            Some(guard)
        }
        Err(PlatformError::Unsupported(_)) => None,
        Err(err) => {
            warn!("failed to start clipboard listener: {err}");
            None
        }
    };

    info!(hotkey = %capture_label, "RustPin ready in system tray");

    let auto_check_update = config.auto_check_update;
    let notify_on_startup = config.notify_on_startup;

    let idle_maintenance_timer = slint::Timer::default();
    idle_maintenance_timer.start(
        slint::TimerMode::Repeated,
        IDLE_MAINTENANCE_INTERVAL,
        on_idle_maintenance_timer,
    );
    let bg_update_timer = slint::Timer::default();
    if auto_check_update {
        let delay_ms = 60_000 + (update_schedule::unix_now() % 60_001);
        bg_update_timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(delay_ms),
            on_bg_update_timer,
        );
    }

    toast::set_notification_mode(config::NotificationMode::from_key(
        &config.notification_mode,
    ));

    let mut history = HistoryStore::open_default();
    history.prune_expired(config::HistoryRetention::from_key(
        &config.history_retention,
    ));

    let controller = AppController {
        owner,
        tray,
        global_hotkeys,
        overlay: None,
        delayed_capture_at: None,
        delayed_capture_timer: slint::Timer::default(),
        clipboard_debounce_timer: slint::Timer::default(),
        _idle_maintenance_timer: idle_maintenance_timer,
        bg_update_timer,
        tray_check_timer: slint::Timer::default(),
        tray_check_active: false,
        overlay_quick_copy: false,
        overlay_persist_corner: false,
        editing_pin: None,
        config,
        history,
        quick_translate_capturing: false,
        clipboard_suppress_until: None,
        update_in_flight: false,
        update_notified_version: String::new(),
        last_tray_update_badge: false,
    };

    CONTROLLER.with(|slot| *slot.borrow_mut() = Some(controller));
    if notify_on_startup && !launch_args.relaunch {
        with_controller(|c| {
            if !c
                .tray
                .show_notification("RustPin 已启动", "RustPin 正在系统托盘运行。")
            {
                warn!("failed to send RustPin startup notification");
            }
        });
    }
    controller_bus::set_waker(|| {
        let _ = slint::invoke_from_event_loop(dispatch::drain_controller_bus);
    });
    if launch_args.open_settings {
        controller_bus::send(ControllerMsg::AppEvent(AppEvent::OpenSettings));
    }

    let run_res = settings_ui::run_event_loop();

    toast::hide_capture_feedback();
    controller_bus::clear_waker();
    CONTROLLER.with(|slot| {
        slot.borrow_mut().take();
    });
    drop(bridge);
    run_res
}
