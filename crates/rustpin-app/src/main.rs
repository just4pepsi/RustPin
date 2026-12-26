#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_events;
mod app_icon;
mod canvas;
mod color_picker;
mod config;
mod controller_bus;
mod countdown;
mod floating_ui;
mod history;
mod history_ui;
mod icons;
mod image_editor;
mod logging;
mod memory;
mod overlay;
mod pin;
mod record_result;
mod record_ui;
mod render;
mod session;
mod settings_ui;
mod sha256;
mod size_editor;
mod stitch_ui;
mod text;
mod text_engine;
mod theme;
mod toast;
mod translate_history;
mod translate_ui;
mod update_schedule;
mod updater;

use std::cell::RefCell;
use std::time::{Duration, Instant};

use rustpin_capture::capture_desktop;
use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect};
use rustpin_platform::{
    enable_per_monitor_v2, enumerate_monitors, enumerate_visible_windows, is_builtin_admin_account,
    is_process_elevated, read_clipboard_content, save_png_with_dialog, spawn_elevated,
    wait_compositor_frame, write_image_to_clipboard, write_text_to_clipboard, ClipboardContent,
    ClipboardListener, HotKeyRegistration, PlatformError, SingleInstance, TrayIcon, TrayMenuState,
    WindowHandle, HOTKEY_CAPTURE_ID, HOTKEY_CLIPBOARD_POPUP_ID, HOTKEY_DELAYED_CAPTURE_ID,
    HOTKEY_DEMO_CANVAS_ID, HOTKEY_FULLSCREEN_ID, HOTKEY_IMAGE_EDITOR_ID, HOTKEY_OPEN_HISTORY_ID,
    HOTKEY_PIN_ID, HOTKEY_QUICK_COPY_ID, HOTKEY_QUICK_TRANSLATE_ID, HOTKEY_RECORD_ID,
    HOTKEY_RESTORE_PIN_ID, HOTKEY_TOGGLE_PINS_ID,
};
use tracing::{error, info, warn};

use crate::app_events::AppEvent;
use crate::config::AppConfig;
use crate::controller_bus::ControllerMsg;
use crate::history::{HistoryCategory, HistoryStore};
use crate::overlay::{ActiveOverlay, OverlayOptions, PinViewport};
use crate::session::CaptureOutcome;
use crate::settings_ui::ActiveHotkeys;

const IDLE_MAINTENANCE_INTERVAL: Duration = Duration::from_secs(60);
const BG_UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
const DELAYED_CAPTURE_TICK: Duration = Duration::from_millis(32);
const CLIPBOARD_DEBOUNCE_DELAY: Duration = Duration::from_millis(120);

struct GlobalHotkeySet {
    regs: Vec<HotKeyRegistration>,
}

impl GlobalHotkeySet {
    fn register_all(owner: WindowHandle, cfg: &AppConfig) -> (Self, bool) {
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

    fn display_for(&self, id: i32) -> Option<String> {
        self.regs
            .iter()
            .find(|r| r.id() == id)
            .map(HotKeyRegistration::display_label)
    }
}

struct AppController {
    owner: WindowHandle,
    tray: TrayIcon,
    global_hotkeys: GlobalHotkeySet,
    overlay: Option<ActiveOverlay>,
    delayed_capture_at: Option<Instant>,
    delayed_capture_timer: slint::Timer,
    clipboard_debounce_timer: slint::Timer,
    _idle_maintenance_timer: slint::Timer,
    bg_update_timer: slint::Timer,
    overlay_quick_copy: bool,
    editing_pin: Option<u64>,
    config: AppConfig,
    history: HistoryStore,
    quick_translate_capturing: bool,
    clipboard_suppress_until: Option<Instant>,
    update_in_flight: bool,
    update_notified_version: String,
}

thread_local! {
    /// 进程主线程唯一主控制器实例（与 Slint 事件循环同线程，满足 macOS AppKit 主线程约束）。
    static CONTROLLER: RefCell<Option<AppController>> = const { RefCell::new(None) };
}

fn with_controller<R>(f: impl FnOnce(&AppController) -> R) -> Option<R> {
    CONTROLLER.with(|slot| slot.borrow().as_ref().map(f))
}

fn with_controller_mut<R>(f: impl FnOnce(&mut AppController) -> R) -> Option<R> {
    CONTROLLER.with(|slot| slot.borrow_mut().as_mut().map(f))
}

fn update_interaction_active(c: &AppController) -> bool {
    c.overlay.is_some()
        || c.editing_pin.is_some()
        || c.delayed_capture_at.is_some()
        || record_ui::is_active()
        || image_editor::active_count() > 0
        || settings_ui::is_open()
}

fn maybe_notify_cached_update() {
    let notice = with_controller_mut(|c| {
        if update_interaction_active(c) || !c.config.auto_check_update {
            return None;
        }
        let info = updater::cached_available_update()?;
        if update_schedule::should_suppress_version(&c.config.skipped_version, &info.latest)
            || c.update_notified_version == info.latest
        {
            return None;
        }
        c.update_notified_version.clone_from(&info.latest);
        Some((
            format!("RustPin 有新版本 {}", info.latest),
            format!(
                "来自 {} · 点击前往设置，右键托盘可关闭提醒",
                info.source.label()
            ),
        ))
    })
    .flatten();
    if let Some((title, subtitle)) = notice {
        toast::show_update_toast(title, subtitle);
    }
}

impl AppController {
    fn active_hotkeys(&self) -> ActiveHotkeys {
        ActiveHotkeys {
            capture: self.global_hotkeys.display_for(HOTKEY_CAPTURE_ID),
            quick_copy: self.global_hotkeys.display_for(HOTKEY_QUICK_COPY_ID),
            delayed_capture: self.global_hotkeys.display_for(HOTKEY_DELAYED_CAPTURE_ID),
            fullscreen: self.global_hotkeys.display_for(HOTKEY_FULLSCREEN_ID),
            record: self.global_hotkeys.display_for(HOTKEY_RECORD_ID),
            demo_canvas: self.global_hotkeys.display_for(HOTKEY_DEMO_CANVAS_ID),
            image_editor: self.global_hotkeys.display_for(HOTKEY_IMAGE_EDITOR_ID),
            pin: self.global_hotkeys.display_for(HOTKEY_PIN_ID),
            toggle_pins: self.global_hotkeys.display_for(HOTKEY_TOGGLE_PINS_ID),
            restore_pin: self.global_hotkeys.display_for(HOTKEY_RESTORE_PIN_ID),
            open_history: self.global_hotkeys.display_for(HOTKEY_OPEN_HISTORY_ID),
            clipboard_popup: self.global_hotkeys.display_for(HOTKEY_CLIPBOARD_POPUP_ID),
            quick_translate: self.global_hotkeys.display_for(HOTKEY_QUICK_TRANSLATE_ID),
        }
    }

    fn capture_summary_label(&self) -> String {
        self.global_hotkeys
            .display_for(HOTKEY_CAPTURE_ID)
            .unwrap_or_default()
    }

    fn visible_available_update(&self) -> Option<String> {
        if !self.config.auto_check_update {
            return None;
        }
        let info = updater::cached_available_update()?;
        if update_schedule::should_suppress_version(&self.config.skipped_version, &info.latest) {
            return None;
        }
        Some(info.latest)
    }

    fn build_tray_tooltip(&self) -> String {
        let cap = self.capture_summary_label();
        let pin = self.global_hotkeys.display_for(HOTKEY_PIN_ID);
        let base = match (cap.is_empty(), pin) {
            (false, Some(p)) => format!("RustPin ({cap} / {p})"),
            (false, None) => format!("RustPin ({cap})"),
            (true, Some(p)) => format!("RustPin ({p})"),
            (true, None) => "RustPin".to_string(),
        };
        match self.visible_available_update() {
            Some(latest) => format!("{base} · 有新版本 {latest}"),
            None => base,
        }
    }

    fn refresh_tray_tooltip(&self) {
        let tooltip = self.build_tray_tooltip();
        self.tray.update_tooltip(&tooltip);
    }

    fn schedule_bg_update_check(&self, delay: Duration) {
        self.bg_update_timer
            .start(slint::TimerMode::SingleShot, delay, on_bg_update_timer);
    }

    /// 释放旧热键并按当前配置重新注册全部全局热键，返回冲突提示（如有）。
    fn rebind_hotkeys(&mut self) -> Option<String> {
        self.global_hotkeys.regs.clear();
        let (next_set, any_conflict) = GlobalHotkeySet::register_all(self.owner, &self.config);
        self.global_hotkeys = next_set;

        let tooltip = self.build_tray_tooltip();
        self.tray.update_tooltip(&tooltip);

        any_conflict.then(|| "部分快捷键被占用，请在设置中更换".to_string())
    }

    fn apply_config(&mut self, next: AppConfig) -> (ActiveHotkeys, Option<String>) {
        let hotkeys_changed = self.config.hotkey_capture != next.hotkey_capture
            || self.config.hotkey_quick_copy != next.hotkey_quick_copy
            || self.config.hotkey_delayed_capture != next.hotkey_delayed_capture
            || self.config.hotkey_fullscreen != next.hotkey_fullscreen
            || self.config.hotkey_record != next.hotkey_record
            || self.config.hotkey_demo_canvas != next.hotkey_demo_canvas
            || self.config.hotkey_image_editor != next.hotkey_image_editor
            || self.config.hotkey_pin != next.hotkey_pin
            || self.config.hotkey_toggle_pins != next.hotkey_toggle_pins
            || self.config.hotkey_restore_pin != next.hotkey_restore_pin
            || self.config.hotkey_open_history != next.hotkey_open_history
            || self.config.hotkey_clipboard_popup != next.hotkey_clipboard_popup
            || self.config.hotkey_quick_translate != next.hotkey_quick_translate;
        let translation_changed =
            self.config.to_translation_config() != next.to_translation_config();
        let sys_shortcuts_changed = self.config.sys_shortcuts != next.sys_shortcuts;
        let auto_check_changed = self.config.update_check_interval != next.update_check_interval;
        let update_source_changed = self.config.update_source != next.update_source;
        let expected_history_dir = AppConfig::app_data_dir().join("history");
        if self.history.root() != expected_history_dir {
            self.history = HistoryStore::open(expected_history_dir);
            history_ui::refresh_if_open();
        }
        let app_icon_changed = self.config.app_icon != next.app_icon;
        pin::apply_pin_preferences(
            &next.pin_card_style,
            &next.pin_border_color,
            next.pin_border_width,
            next.pin_corner_radius,
            &next.pin_double_click,
            next.pin_default_topmost,
        );
        let theme_changed = theme::apply_appearance(
            &next.theme_mode,
            &next.theme_accent,
            &next.theme_surface,
            next.toolbar_scale,
            &next.toolbar_radius_style,
            next.toolbar_opacity,
        );
        config::sync_runtime_toolbar_layouts(
            &next.toolbar_order,
            &next.toolbar_hidden,
            &next.record_toolbar_order,
            &next.record_toolbar_hidden,
            &next.demo_toolbar_order,
            &next.demo_toolbar_hidden,
        );
        if app_icon_changed || next.app_icon == "custom" {
            app_icon::apply_tray_icon(&mut self.tray, &next.app_icon);
        }
        self.config = next;
        if let Err(err) = self.config.save() {
            warn!("failed to persist applied config: {err}");
        }
        if translation_changed {
            settings_ui::sync_quick_translate_config(&self.config.to_translation_config());
        }
        if sys_shortcuts_changed {
            config::sync_runtime_system_shortcuts(&self.config.sys_shortcuts);
            if record_ui::is_active() {
                record_ui::rebind_session_hotkeys(self.owner);
            }
        }
        if theme_changed {
            history_ui::refresh_theme_if_open();
            translate_ui::refresh_theme_if_open();
            settings_ui::refresh_theme_if_open();
        }
        if update_source_changed {
            self.config.update_etag.clear();
            updater::set_cached_available_update(None);
        }
        if !self.config.auto_check_update {
            self.bg_update_timer.stop();
            updater::set_cached_available_update(None);
        } else if auto_check_changed || update_source_changed {
            let delay_ms = 60_000 + (update_schedule::unix_now() % 60_001);
            self.schedule_bg_update_check(Duration::from_millis(delay_ms));
        }
        let warning = if hotkeys_changed {
            self.rebind_hotkeys()
        } else {
            if auto_check_changed {
                self.refresh_tray_tooltip();
            }
            None
        };
        (self.active_hotkeys(), warning)
    }

    fn remember_selection(&mut self, rect: PhysicalRect) {
        if self.config.last_selection != Some(rect) {
            self.config.last_selection = Some(rect);
            if let Err(err) = self.config.save() {
                warn!("failed to persist last selection: {err}");
            }
        }
    }

    fn remember_settings_window_pos(&mut self, pos: Option<PhysicalPoint>) {
        if self.config.settings_window_pos != pos {
            self.config.settings_window_pos = pos;
            if let Err(err) = self.config.save() {
                warn!("failed to persist settings window position: {err}");
            }
        }
    }

    fn archive_capture(
        &mut self,
        frame: &CapturedFrame,
        category: HistoryCategory,
        kind: &str,
        auto_save: bool,
    ) {
        if let Err(err) = self.history.record_frame(frame, category, kind) {
            error!("failed to record capture history: {err}");
        } else {
            history_ui::refresh_if_open();
        }
        if auto_save && self.config.auto_save {
            let dir = AppConfig::pictures_dir();
            if std::fs::create_dir_all(&dir).is_ok() {
                let path = dir.join(self.config.format_auto_save_filename());
                if let Ok(bytes) = frame.encode_png() {
                    if let Err(err) = std::fs::write(&path, bytes) {
                        error!("auto-save PNG failed: {err}");
                    } else {
                        info!(path = %path.display(), "auto-saved screenshot");
                    }
                }
            }
        }
    }

    /// 一键框选复制到剪贴板：若当前正处于截图蒙层中，直接将当前选区/悬停区域复制到剪贴板；
    /// 否则进入直拷选区蒙层，框选/点选松手后立即复制到剪贴板且不弹出工具栏。
    fn trigger_quick_copy_capture(&mut self) {
        if let Some(overlay) = &self.overlay {
            if overlay.confirm_copy() {
                self.overlay_quick_copy = true;
            }
            return;
        }
        self.start_capture_with_mode(true);
    }

    fn start_capture(&mut self) {
        self.start_capture_with_mode(false);
    }

    /// 延时结束后再采集桌面，给用户留出打开目标菜单或弹窗的时间。
    fn schedule_delayed_capture(&mut self, seconds: u32) {
        if self.overlay.is_some() {
            return;
        }
        let duration = Duration::from_secs(u64::from(seconds));
        let deadline = Instant::now() + duration;
        self.delayed_capture_at = Some(deadline);
        self.delayed_capture_timer.start(
            slint::TimerMode::Repeated,
            DELAYED_CAPTURE_TICK,
            on_delayed_capture_timer,
        );
        toast::hide_capture_feedback();
        toast::show_capture_delay(deadline, duration);
    }

    fn start_capture_with_mode(&mut self, quick_copy_mode: bool) {
        self.start_overlay_mode(quick_copy_mode, false, false);
    }

    fn start_record_select(&mut self) {
        if record_ui::is_active() {
            toast::show_pill_error("当前正在录屏，请先结束当前录制".into());
            return;
        }
        self.start_overlay_mode(false, true, false);
    }

    fn start_demo_canvas(&mut self) {
        self.start_overlay_mode(false, false, true);
    }

    /// 截取当前鼠标所在显示器（单屏直接整帧），复制到剪贴板并记录历史。
    fn capture_fullscreen(&mut self) {
        if toast::hide_capture_feedback() {
            wait_compositor_frame();
            wait_compositor_frame();
        }
        let monitors = match enumerate_monitors() {
            Ok(m) if !m.is_empty() => m,
            Ok(_) => {
                warn!("no display monitors detected");
                return;
            }
            Err(err) => {
                error!("monitor enumeration failed: {err}");
                toast::show_pill_error("截取全屏失败".into());
                return;
            }
        };
        let snapshot = match capture_desktop(&monitors) {
            Ok(frame) => frame,
            Err(err) => {
                error!("fullscreen capture failed: {err}");
                toast::show_pill_error("截取全屏失败".into());
                return;
            }
        };
        let target_bounds = {
            let cursor = current_cursor_pos_fallback(&monitors);
            monitors
                .iter()
                .find(|m| m.bounds.contains(cursor))
                .or_else(|| monitors.iter().find(|m| m.is_primary))
                .or_else(|| monitors.first())
                .map(|m| m.bounds)
                .unwrap_or(snapshot.bounds)
        };
        let frame = if snapshot.bounds == target_bounds {
            snapshot
        } else if let Some(cropped) = capture_image(snapshot, target_bounds) {
            cropped
        } else {
            return;
        };
        self.archive_capture(&frame, HistoryCategory::Screenshot, "全屏截图", true);
        match write_image_to_clipboard(&frame) {
            Ok(()) => {
                toast::show_pill_success("已截取全屏并复制到剪贴板".into());
                info!(
                    width = frame.width(),
                    height = frame.height(),
                    "captured fullscreen to clipboard"
                );
            }
            Err(err) => {
                error!("clipboard write failed: {err}");
                toast::show_pill_error("写入剪贴板失败".into());
            }
        }
    }

    fn start_overlay_mode(
        &mut self,
        quick_copy_mode: bool,
        record_select_mode: bool,
        demo_canvas_mode: bool,
    ) {
        let had_delay = self.delayed_capture_at.take().is_some();
        if had_delay {
            self.delayed_capture_timer.stop();
        }
        // Slint 内部的 33ms 倒计时定时器可能先一步把 BANNER_VISIBLE 置为 false 并调用 SW_HIDE，
        // 若这里仅看 hide_capture_feedback() 返回值会漏掉 DWM 同步等待，导致延迟弹窗仍被抓进首帧截图。
        if toast::hide_capture_feedback() || had_delay {
            wait_compositor_frame();
            wait_compositor_frame();
        }
        if self.overlay.is_some() {
            return;
        }

        let started = Instant::now();
        let t0 = Instant::now();
        let monitors = match enumerate_monitors() {
            Ok(m) if !m.is_empty() => m,
            Ok(_) => {
                warn!("no display monitors detected");
                return;
            }
            Err(err) => {
                error!("monitor enumeration failed: {err}");
                return;
            }
        };
        let monitors_ms = t0.elapsed().as_millis();

        // 在创建 Overlay 之前先采集可见窗口轮廓并冻结桌面帧，防止抢占焦点导致悬浮弹窗消失。
        let t1 = Instant::now();
        let snapshot = match capture_desktop(&monitors) {
            Ok(frame) => frame,
            Err(err) => {
                error!("desktop capture failed: {err}");
                return;
            }
        };
        let capture_ms = t1.elapsed().as_millis();

        let t2 = Instant::now();
        let snap_rects = enumerate_visible_windows(snapshot.bounds);
        let windows_ms = t2.elapsed().as_millis();

        let t3 = Instant::now();
        match ActiveOverlay::start(
            monitors,
            snapshot,
            snap_rects,
            OverlayOptions {
                show_shortcut_guide: self.config.show_shortcut_guide && !demo_canvas_mode,
                default_window_snap: self.config.default_window_snap,
                quick_copy_mode,
                record_select_mode,
                demo_canvas_mode,
                last_selection: self.config.last_selection,
                initial_selection: None,
                annotation_prefs: self.config.annotation.clone(),
                pin_viewport: None,
                ocr_config: self.config.to_ocr_config(),
                translate_config: self.config.to_translation_config(),
            },
        ) {
            Ok(overlay) => {
                self.editing_pin = None;
                self.overlay_quick_copy = quick_copy_mode;
                self.overlay = Some(overlay);
                info!(
                    monitors_ms,
                    capture_ms,
                    windows_ms,
                    overlay_ms = t3.elapsed().as_millis(),
                    total_ms = started.elapsed().as_millis(),
                    quick_copy_mode,
                    "capture overlay ready"
                );
            }
            Err(err) => error!("failed to open capture overlays: {err}"),
        }
    }

    /// 打开贴图二次标注：将原分辨率贴图合成到桌面画布并预选中该区域，复用完整矢量标注工具栏。
    fn start_pin_annotate(&mut self, pin_id: u64, pin_frame: CapturedFrame) {
        if self.overlay.is_some() {
            return;
        }
        let mut monitors = match enumerate_monitors() {
            Ok(m) if !m.is_empty() => m,
            _ => return,
        };

        let origin = PhysicalPoint::new(pin_frame.bounds.x, pin_frame.bounds.y);
        let monitor_index = monitors
            .iter()
            .position(|monitor| monitor.bounds.contains(origin))
            .or_else(|| monitors.iter().position(|monitor| monitor.is_primary))
            .unwrap_or(0);
        let bounds = monitors[monitor_index].bounds;
        let (snapshot, initial_selection, pin_viewport) = if pin_id == 0
            || pin_frame.width() > bounds.width
            || pin_frame.height() > bounds.height
        {
            monitors = vec![monitors.swap_remove(monitor_index)];
            let viewport = PinViewport::new(pin_frame, &monitors[0]);
            let snapshot = CapturedFrame {
                bounds,
                bgra: [38, 32, 30, 255].repeat(bounds.width as usize * bounds.height as usize),
            };
            (snapshot, None, Some(viewport))
        } else {
            let mut snapshot = match capture_desktop(&monitors) {
                Ok(frame) => frame,
                Err(err) => {
                    error!("desktop capture failed for pin annotate: {err}");
                    return;
                }
            };
            let placed = place_frame_onto_snapshot(&mut snapshot, &pin_frame);
            (snapshot, Some(placed), None)
        };
        match ActiveOverlay::start(
            monitors,
            snapshot,
            Vec::new(),
            OverlayOptions {
                show_shortcut_guide: false,
                default_window_snap: true,
                quick_copy_mode: false,
                record_select_mode: false,
                demo_canvas_mode: false,
                last_selection: self.config.last_selection,
                initial_selection,
                annotation_prefs: self.config.annotation.clone(),
                pin_viewport,
                ocr_config: self.config.to_ocr_config(),
                translate_config: self.config.to_translation_config(),
            },
        ) {
            Ok(overlay) => {
                self.editing_pin = Some(pin_id);
                self.overlay_quick_copy = false;
                self.overlay = Some(overlay);
                info!("opened vector annotation editor for pinned image");
            }
            Err(err) => error!("failed to open pin annotation overlay: {err}"),
        }
    }

    fn spawn_pin(&self, frame: CapturedFrame) {
        match pin::spawn_pin_window(frame) {
            Ok(()) => info!("pinned screenshot to desktop"),
            Err(err) => error!("failed to spawn pin window: {err}"),
        }
    }
}

/// 完成一次截图会话（释放 `CONTROLLER` 借用后再执行模态保存对话框，防止嵌套消息循环重入）。
fn complete_capture_on_main_thread() {
    let taken = with_controller_mut(|c| {
        let overlay = c.overlay.take()?;
        let editing_pin = c.editing_pin.take();
        let quick_copy = c.overlay_quick_copy;
        c.overlay_quick_copy = false;
        Some((overlay, editing_pin, quick_copy, c.owner))
    })
    .flatten();
    let Some((overlay, editing_pin, quick_copy, owner)) = taken else {
        return;
    };

    // 先同步隐藏所有全屏置顶 Overlay，再持久化标注样式偏好并执行剪贴板/保存/贴图动作。
    let (snapshot, outcome, next_prefs, corner_radius) = overlay.take_result();
    with_controller_mut(|c| {
        if c.config.annotation != next_prefs {
            c.config.annotation = next_prefs;
            if let Err(err) = c.config.save() {
                warn!("failed to persist annotation prefs: {err}");
            }
        }
    });

    if let Some(outcome) = outcome {
        handle_capture_outcome(
            owner,
            snapshot,
            outcome,
            editing_pin,
            quick_copy,
            corner_radius,
        );
    }
    // 切换进入录屏或长截图会话时避免立刻触发工作集驱逐，防止刚创建的悬浮工具栏与 GPU 页发生缺页掉帧。
    if !record_ui::is_active() && !stitch_ui::is_active() {
        memory::reclaim_with_overlay_state(false);
    }
}

fn drop_snapshot_async(snapshot: CapturedFrame) {
    if !snapshot.bgra.is_empty() {
        let _ = std::thread::Builder::new()
            .name("rustpin-drop-snapshot".into())
            .spawn(move || drop(snapshot));
    }
}

fn handle_capture_outcome(
    owner: WindowHandle,
    snapshot: CapturedFrame,
    outcome: CaptureOutcome,
    editing_pin: Option<u64>,
    quick_copy: bool,
    corner_radius: u32,
) {
    match outcome {
        CaptureOutcome::Cancelled => {
            drop_snapshot_async(snapshot);
            info!("capture cancelled");
        }
        CaptureOutcome::OpenHistory => {
            drop_snapshot_async(snapshot);
            if let Err(err) = history_ui::open_history_window() {
                error!("failed to open history window from overlay: {err}");
            }
        }
        CaptureOutcome::CopyColor(color) => {
            drop_snapshot_async(snapshot);
            match write_text_to_clipboard(&color) {
                Ok(()) => {
                    with_controller_mut(|c| {
                        c.config.push_recent_color(&color);
                        let _ = c.config.save();
                    });
                    info!(%color, "copied color to clipboard");
                }
                Err(err) => error!("failed to copy color: {err}"),
            }
        }
        CaptureOutcome::CopyImage(rect) => {
            if editing_pin.is_none() {
                with_controller_mut(|c| c.remember_selection(rect));
            }
            let Some(mut cropped) = capture_image(snapshot, rect) else {
                return;
            };
            rustpin_core::apply_corner_radius_mask(&mut cropped, corner_radius);
            with_controller_mut(|c| {
                c.archive_capture(&cropped, HistoryCategory::Screenshot, "截图 · 复制", true)
            });
            match write_image_to_clipboard(&cropped) {
                Ok(()) => {
                    if quick_copy {
                        toast::show_capture_copied();
                    }
                    info!(
                        width = cropped.width(),
                        height = cropped.height(),
                        quick_copy,
                        "copied screenshot to clipboard"
                    );
                }
                Err(err) => {
                    error!("clipboard write failed: {err}");
                    if quick_copy {
                        toast::show_pill_error("写入剪贴板失败".into());
                    }
                }
            }
        }
        CaptureOutcome::SaveImage(rect) => {
            if editing_pin.is_none() {
                with_controller_mut(|c| c.remember_selection(rect));
            }
            let Some(mut cropped) = capture_image(snapshot, rect) else {
                return;
            };
            rustpin_core::apply_corner_radius_mask(&mut cropped, corner_radius);
            with_controller_mut(|c| {
                c.archive_capture(&cropped, HistoryCategory::Screenshot, "截图 · 保存", false)
            });
            match save_png_with_dialog(owner, &cropped) {
                Ok(Some(path)) => info!(path = %path.display(), "saved screenshot"),
                Ok(None) => info!("save dialog dismissed"),
                Err(err) => error!("failed to save PNG: {err}"),
            }
        }
        CaptureOutcome::PinImage(rect) => {
            if editing_pin.is_none() {
                with_controller_mut(|c| c.remember_selection(rect));
            }
            let Some(mut cropped) = capture_image(snapshot, rect) else {
                return;
            };
            rustpin_core::apply_corner_radius_mask(&mut cropped, corner_radius);
            with_controller_mut(|c| {
                c.archive_capture(&cropped, HistoryCategory::Pin, "贴图", true)
            });
            if let Some(pin_id) = editing_pin {
                match pin::replace_pin_frame(pin_id, cropped) {
                    Ok(()) => {
                        info!("updated pinned image with annotations");
                        return;
                    }
                    Err(frame) => {
                        with_controller(|c| c.spawn_pin(frame));
                        return;
                    }
                }
            }
            with_controller(|c| c.spawn_pin(cropped));
        }
        CaptureOutcome::CopyText(rect) => {
            if editing_pin.is_none() {
                with_controller_mut(|c| c.remember_selection(rect));
            }
            let Some(cropped) = capture_image(snapshot, rect) else {
                return;
            };
            let Some(ocr_cfg) = with_controller(|c| c.config.to_ocr_config()) else {
                return;
            };
            toast::show_pill_loading("正在识别文字...".into());
            std::thread::spawn(move || {
                let result = rustpin_ocr::OcrManager::new(ocr_cfg)
                    .recognize_with_provider(&cropped)
                    .map(|(res, _)| res.full_text())
                    .map_err(|e| e.to_string());
                controller_bus::send(ControllerMsg::CopyTextDone(result));
            });
        }
        CaptureOutcome::TranslateImage(rect) => {
            if editing_pin.is_none() {
                with_controller_mut(|c| c.remember_selection(rect));
            }
            let Some(cropped) = capture_image(snapshot, rect) else {
                return;
            };
            let Some((ocr_cfg, trans_cfg)) =
                with_controller(|c| (c.config.to_ocr_config(), c.config.to_translation_config()))
            else {
                return;
            };
            match translate_ui::spawn_translate_window(cropped, ocr_cfg, trans_cfg) {
                Ok(()) => info!("opened screenshot translation window"),
                Err(err) => error!("failed to open translation window: {err}"),
            }
        }
        CaptureOutcome::LongScreenshot(rect) => {
            drop_snapshot_async(snapshot);
            with_controller_mut(|c| c.remember_selection(rect));
            match stitch_ui::spawn_stitch_session(owner, rect) {
                Ok(()) => info!("started long screenshot session"),
                Err(err) => error!("failed to start long screenshot: {err}"),
            }
        }
        CaptureOutcome::RecordScreen(rect) => {
            drop_snapshot_async(snapshot);
            with_controller_mut(|c| c.remember_selection(rect));
            match record_ui::spawn_record_session(owner, rect) {
                Ok(()) => info!("started screen recording session"),
                Err(err) => error!("failed to start screen recording: {err}"),
            }
        }
    }
}

fn on_delayed_capture_timer() {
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

fn on_clipboard_debounce_timer() {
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
    maybe_notify_cached_update();
}

fn on_bg_update_timer() {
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

/// Windows 平台极薄消息桥接窗口（仅用于承载 `RegisterHotKey` 与 `Shell_NotifyIconW` 句柄，
/// 由主线程 `winit` 消息循环自动派发，回调内只向 `controller_bus` 入队，彻底杜绝重入）。
#[cfg(target_os = "windows")]
mod win32_bridge {
    use rustpin_platform::{PlatformError, WindowHandle, WM_TRAY_ICON};
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, WM_CLIPBOARDUPDATE,
        WM_COMMAND, WM_HOTKEY, WM_LBUTTONUP, WM_POWERBROADCAST, WM_RBUTTONUP, WM_SETTINGCHANGE,
        WM_TIMECHANGE, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
    };

    use crate::app_events;
    use crate::controller_bus::{self, ControllerMsg};

    pub struct PlatformBridgeWindow {
        hwnd: HWND,
    }

    impl PlatformBridgeWindow {
        pub fn create() -> Result<Self, PlatformError> {
            let hinstance = unsafe { GetModuleHandleW(None)? };
            let class_name = w!("RustPin.ControllerWindow");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(bridge_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            unsafe {
                RegisterClassW(&wc);
            }
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    class_name,
                    w!("RustPin"),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    hinstance,
                    None,
                )?
            };
            Ok(Self { hwnd })
        }

        pub fn handle(&self) -> WindowHandle {
            WindowHandle::new(self.hwnd.0 as isize)
        }
    }

    impl Drop for PlatformBridgeWindow {
        fn drop(&mut self) {
            if !self.hwnd.0.is_null() {
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }

    unsafe extern "system" fn bridge_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_HOTKEY => {
                controller_bus::send(ControllerMsg::HotkeyPressed(wparam.0 as i32));
                LRESULT(0)
            }
            WM_TRAY_ICON => {
                match lparam.0 as u32 {
                    WM_LBUTTONUP => controller_bus::send(ControllerMsg::TrayLeftClick),
                    WM_RBUTTONUP => controller_bus::send(ControllerMsg::TrayRightClick),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let cmd = wparam.0 & 0xFFFF;
                if let Some(event) = app_events::tray_command_to_event(cmd) {
                    controller_bus::send(ControllerMsg::AppEvent(event));
                }
                LRESULT(0)
            }
            WM_CLIPBOARDUPDATE => {
                controller_bus::send(ControllerMsg::ClipboardUpdated);
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                controller_bus::send(ControllerMsg::SystemThemeChanged);
                LRESULT(0)
            }
            WM_TIMECHANGE | WM_POWERBROADCAST => {
                if msg == WM_TIMECHANGE || matches!(wparam.0, 7 | 18) {
                    controller_bus::send(ControllerMsg::SystemTimeOrPowerChanged);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod win32_bridge {
    use rustpin_platform::{PlatformError, WindowHandle};

    pub struct PlatformBridgeWindow;

    impl PlatformBridgeWindow {
        pub fn create() -> Result<Self, PlatformError> {
            Ok(Self)
        }

        pub fn handle(&self) -> WindowHandle {
            WindowHandle::NONE
        }
    }
}

/// 进程启动命令行选项（区分系统自启、管理员提权交接与手动启动）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct LaunchArgs {
    /// 由系统开机自启（启动文件夹 `.lnk` 或计划任务）拉起。
    auto_start: bool,
    /// 由旧实例移交启动（如 UAC 提权重启），等待旧实例释放单实例锁。
    relaunch: bool,
    /// 启动就绪后自动打开设置中心（用于提权重启后无缝回到系统设置页）。
    open_settings: bool,
    /// 提权重启接管后将 `run_as_admin` 落盘并切换至管理员自启轨。
    apply_admin: bool,
    /// 禁止再次触发自动提权，防止异常环境下的循环重启。
    no_elevate: bool,
}

impl LaunchArgs {
    fn parse<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut out = Self::default();
        for raw in args {
            match raw.as_ref() {
                "--auto-start" => out.auto_start = true,
                "--relaunch" => out.relaunch = true,
                "--open-settings" => out.open_settings = true,
                "--apply-admin" => out.apply_admin = true,
                "--no-elevate" => out.no_elevate = true,
                _ => {}
            }
        }
        out
    }

    fn build_elevation_handoff_args(&self) -> String {
        let mut parts = vec!["--relaunch", "--no-elevate"];
        if self.auto_start {
            parts.push("--auto-start");
        }
        if self.open_settings {
            parts.push("--open-settings");
        }
        parts.join(" ")
    }
}

fn acquire_single_instance(wait_for_handoff: bool) -> Result<SingleInstance, PlatformError> {
    if !wait_for_handoff {
        return SingleInstance::acquire();
    }
    for _ in 0..75 {
        match SingleInstance::acquire() {
            Ok(lock) => return Ok(lock),
            Err(PlatformError::AlreadyRunning) => {
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(err) => return Err(err),
        }
    }
    SingleInstance::acquire()
}

fn main() {
    logging::init_logging();
    enable_per_monitor_v2();

    let launch_args = LaunchArgs::parse(std::env::args().skip(1));

    let _instance = match acquire_single_instance(launch_args.relaunch) {
        Ok(lock) => lock,
        Err(PlatformError::AlreadyRunning) => {
            warn!("RustPin is already running");
            return;
        }
        Err(err) => {
            error!("single-instance lock failed: {err}");
            return;
        }
    };

    updater::cleanup_stale_update_files();

    let mut config = AppConfig::load();
    if config.run_as_admin
        && !launch_args.no_elevate
        && !is_builtin_admin_account()
        && !is_process_elevated()
    {
        let handoff = launch_args.build_elevation_handoff_args();
        match spawn_elevated(&handoff) {
            Ok(true) => {
                info!("relaunched RustPin with administrator privileges");
                // 返回后立即释放 `_instance`，由带 `--relaunch` 的高权限实例接管。
                return;
            }
            Ok(false) => {
                warn!("user cancelled UAC prompt on startup; continuing with standard privileges");
            }
            Err(err) => {
                warn!("failed to elevate on startup ({err}); continuing with standard privileges");
            }
        }
    }

    if launch_args.apply_admin && is_process_elevated() {
        config.run_as_admin = true;
        if config.auto_start {
            match config::apply_auto_start(true, true) {
                Ok(exe_path) => config.auto_start_exe = exe_path,
                Err(err) => warn!("failed to register elevated auto-start after relaunch: {err}"),
            }
        }
        if let Err(err) = config.save() {
            warn!("failed to save run_as_admin config after relaunch: {err}");
        }
    }

    config::sync_auto_start_on_launch(&mut config);

    if let Err(err) = run_app(config, launch_args) {
        error!("fatal error: {err}");
    }
}

fn run_app(config: AppConfig, launch_args: LaunchArgs) -> Result<(), PlatformError> {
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
    if config.app_icon != "default" {
        app_icon::apply_tray_icon(&mut tray, &config.app_icon);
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
        overlay_quick_copy: false,
        editing_pin: None,
        config,
        history: HistoryStore::open_default(),
        quick_translate_capturing: false,
        clipboard_suppress_until: None,
        update_in_flight: false,
        update_notified_version: String::new(),
    };
    if notify_on_startup
        && !launch_args.relaunch
        && !controller
            .tray
            .show_notification("RustPin 已启动", "RustPin 正在系统托盘运行。")
    {
        warn!("failed to send RustPin startup notification");
    }

    CONTROLLER.with(|slot| *slot.borrow_mut() = Some(controller));
    controller_bus::set_waker(|| {
        let _ = slint::invoke_from_event_loop(drain_controller_bus);
    });
    if launch_args.open_settings {
        controller_bus::send(ControllerMsg::AppEvent(AppEvent::OpenSettings));
    }

    // 工作集修剪统一交由 60s 空闲巡检执行，避免启动后立刻驱逐刚预热的字体索引与 Overlay GPU 页。

    // 在进程主线程运行常驻 Slint 事件循环（Windows 下 winit 会同时派发本线程所有 HWND 消息）。
    let run_res = settings_ui::run_event_loop();

    toast::hide_capture_feedback();
    controller_bus::clear_waker();
    CONTROLLER.with(|slot| {
        slot.borrow_mut().take();
    });
    drop(bridge);
    run_res
}

fn drain_controller_bus() {
    for msg in controller_bus::drain() {
        dispatch_controller_msg(msg);
    }
}

/// 统一处理来自 [`controller_bus`] 的强类型跨平台消息（在进程主线程执行）。
fn dispatch_controller_msg(msg: ControllerMsg) {
    match msg {
        ControllerMsg::AppEvent(event) => dispatch_app_event(event),
        ControllerMsg::TrayLeftClick => {
            with_controller_mut(AppController::start_capture);
        }
        ControllerMsg::TrayRightClick => {
            // 先释放 CONTROLLER 借用再弹出模态右键菜单，避免嵌套消息循环重入借用冲突。
            let snapshot = with_controller(|c| {
                (
                    c.owner,
                    c.capture_summary_label(),
                    c.active_hotkeys(),
                    c.config.recent_colors.clone(),
                    c.visible_available_update(),
                )
            });
            if let Some((owner, capture_summary, active, colors, available_tag)) = snapshot {
                TrayIcon::show_context_menu(
                    owner,
                    &TrayMenuState {
                        capture_hotkey: &capture_summary,
                        record_hotkey: active.record.as_deref(),
                        pin_hotkey: active.pin.as_deref(),
                        toggle_pins_hotkey: active.toggle_pins.as_deref(),
                        pins_hidden: crate::pin::are_pins_hidden(),
                        recent_colors: &colors,
                        available_update: available_tag.as_deref(),
                    },
                );
            }
        }
        ControllerMsg::HotkeyPressed(id) => {
            if settings_ui::is_recording_hotkey() {
                return;
            }
            if id == record_ui::HOTKEY_ESC_RECORD && record_ui::is_active() {
                record_ui::handle_esc_hotkey();
                return;
            }
            if record_ui::is_active() && record_ui::handle_session_hotkey(id) {
                return;
            }
            if id == stitch_ui::HOTKEY_ESC_STITCH && stitch_ui::is_active() {
                stitch_ui::handle_esc_hotkey();
                return;
            }
            if let Some(event) = app_events::hotkey_id_to_event(id) {
                dispatch_app_event(event);
            }
        }
        ControllerMsg::SystemThemeChanged => {
            if let Some(mode) = with_controller(|c| c.config.theme_mode.clone()) {
                if theme::apply_theme_mode(&mode) {
                    history_ui::refresh_theme_if_open();
                    translate_ui::refresh_theme_if_open();
                    settings_ui::refresh_theme_if_open();
                }
            }
        }
        ControllerMsg::SystemTimeOrPowerChanged => {
            with_controller(|c| {
                if c.config.auto_check_update {
                    c.schedule_bg_update_check(Duration::from_secs(60));
                }
            });
        }
        ControllerMsg::CaptureDone => complete_capture_on_main_thread(),
        ControllerMsg::PinAnnotate { pin_id, frame } => {
            with_controller_mut(|c| c.start_pin_annotate(pin_id, frame));
        }
        ControllerMsg::RecordBarEvent(event) => record_ui::handle_bar_event(event),
        ControllerMsg::StitchBarEvent(event) => stitch_ui::handle_bar_event(event),
        ControllerMsg::RecordFinished(mut notice) => {
            toast::hide_pill();
            match notice.saved_path.clone() {
                Some(mut path) => {
                    if notice.prompt_save_as {
                        // 在未持有 CONTROLLER 借用时弹出原生另存为对话框，避免嵌套消息循环重入。
                        let owner = with_controller(|c| c.owner).unwrap_or(WindowHandle::NONE);
                        match record_result::prompt_move_recording_as(owner, &path) {
                            Ok(Some(new_path)) => {
                                path = new_path;
                                toast::show_pill_success("录屏已另存为".into());
                            }
                            Ok(None) => {
                                toast::show_pill_success("已取消另存为，文件保存在默认目录".into());
                            }
                            Err(err) => {
                                error!("failed to save recording as: {err}");
                                toast::show_pill_error(format!("另存为失败：{err}"));
                            }
                        }
                    }
                    let thumb = notice.thumbnail.clone();
                    with_controller_mut(|c| {
                        if let Err(err) = c.history.record_video(
                            &path,
                            notice.duration_ms,
                            notice.bytes,
                            notice.frames,
                            thumb.as_ref(),
                        ) {
                            error!("failed to record video history: {err}");
                        } else {
                            history_ui::refresh_if_open();
                        }
                    });
                    record_result::show(record_result::RecordResult {
                        path,
                        duration_ms: notice.duration_ms,
                        bytes: notice.bytes,
                        frames: notice.frames,
                        dropped: notice.dropped,
                        thumbnail: notice.thumbnail.take(),
                    });
                }
                // 初始化或保存失败时没有可交互的成品，仍用轻提示说明原因。
                None => toast::show_toast(notice.title, notice.subtitle, None),
            }
            memory::reclaim_after_transient_close();
        }
        ControllerMsg::UpdateStateChanged => {
            with_controller(AppController::refresh_tray_tooltip);
        }
        ControllerMsg::SettingsApply => settings_ui::handle_apply_message(),
        ControllerMsg::SaveSettingsWindowPos(pos) => {
            with_controller_mut(|c| c.remember_settings_window_pos(pos));
        }
        ControllerMsg::HistoryPin(frame) => {
            if let Err(err) = pin::spawn_pin_window(frame) {
                error!("failed to pin history image: {err}");
            }
        }
        ControllerMsg::HistoryPinText(text) => {
            if let Err(err) = pin::spawn_text_pin(&text) {
                error!("failed to pin history text: {err}");
            }
        }
        ControllerMsg::ArchiveHistory {
            frame,
            category,
            kind,
        } => {
            with_controller_mut(|c| c.archive_capture(&frame, category, kind, false));
        }
        ControllerMsg::ClipboardUpdated => {
            let suppressed = with_controller_mut(|c| {
                if c.quick_translate_capturing {
                    // 划词兜底模拟 Ctrl+C 期间屏蔽剪贴板历史采集，避免临时文本与还原操作污染历史记录。
                    c.clipboard_suppress_until = Some(Instant::now() + Duration::from_millis(450));
                    return true;
                }
                if let Some(until) = c.clipboard_suppress_until {
                    if Instant::now() < until {
                        return true;
                    }
                    c.clipboard_suppress_until = None;
                }
                false
            })
            .unwrap_or(false);
            if suppressed {
                return;
            }
            with_controller(|c| {
                c.clipboard_debounce_timer.start(
                    slint::TimerMode::SingleShot,
                    CLIPBOARD_DEBOUNCE_DELAY,
                    on_clipboard_debounce_timer,
                );
            });
        }
        ControllerMsg::BgUpdateDone {
            source_key,
            started_at,
            check,
        } => {
            let outcome = with_controller_mut(|c| {
                c.update_in_flight = false;
                // 请求期间切换更新源或完成了较新的手动检查时，丢弃过期结果。
                if c.config.update_source != source_key || c.config.last_check_time > started_at {
                    return None;
                }
                c.config.record_update_check(&check, true);
                if let Err(err) = c.config.save() {
                    warn!("failed to persist update check schedule: {err}");
                }
                Some((
                    c.config.auto_check_update,
                    c.config.skipped_version.clone(),
                    c.config.clone(),
                ))
            })
            .flatten();
            let Some((enabled, ignored, config)) = outcome else {
                return;
            };
            settings_ui::sync_update_metadata(&config);
            let res = check.result;
            if !enabled {
                return;
            }
            if let updater::UpdateCheckResult::UpdateAvailable {
                ref latest, source, ..
            } = res
            {
                if update_schedule::should_suppress_version(&ignored, latest) {
                    return;
                }
                updater::sync_cached_from_check_result(&res);
                with_controller(AppController::refresh_tray_tooltip);
                settings_ui::refresh_update_badge();
                info!(latest = %latest, source = source.label(), "background update available");
                maybe_notify_cached_update();
            } else {
                updater::sync_cached_from_check_result(&res);
                with_controller(AppController::refresh_tray_tooltip);
                settings_ui::refresh_update_badge();
            }
        }
        ControllerMsg::OpenHistorySettings => {
            let Some((current, active)) =
                with_controller(|c| (c.config.clone(), c.active_hotkeys()))
            else {
                return;
            };
            if let Err(err) = settings_ui::open_settings_history(&current, active, move |next| {
                with_controller_mut(|c| c.apply_config(next)).unwrap_or_default()
            }) {
                error!("failed to open history tab in settings: {err}");
            }
        }
        ControllerMsg::OpenClipboardHistorySettings => {
            let Some((current, active)) =
                with_controller(|c| (c.config.clone(), c.active_hotkeys()))
            else {
                return;
            };
            if let Err(err) =
                settings_ui::open_settings_clipboard_history(&current, active, move |next| {
                    with_controller_mut(|c| c.apply_config(next)).unwrap_or_default()
                })
            {
                error!("failed to open clipboard history tab in settings: {err}");
            }
        }
        ControllerMsg::OpenTranslateSettings => {
            let Some((current, active)) =
                with_controller(|c| (c.config.clone(), c.active_hotkeys()))
            else {
                return;
            };
            if let Err(err) = settings_ui::open_settings_translate(&current, active, move |next| {
                with_controller_mut(|c| c.apply_config(next)).unwrap_or_default()
            }) {
                error!("failed to open translate tab in settings: {err}");
            }
        }
        ControllerMsg::OpenQuickTranslateText(text) => {
            if let Some(trans_cfg) = with_controller(|c| c.config.to_translation_config()) {
                settings_ui::open_quick_translate(trans_cfg, Some(text));
            }
        }
        ControllerMsg::QuickTranslateSelectionCaptured(selected) => {
            let trans_cfg = with_controller_mut(|c| {
                c.quick_translate_capturing = false;
                if c.clipboard_suppress_until.is_some() {
                    // 延长短暂宽限期，确保静默还原剪贴板触发的异步 WM_CLIPBOARDUPDATE 也被屏蔽。
                    c.clipboard_suppress_until = Some(Instant::now() + Duration::from_millis(350));
                }
                c.config.to_translation_config()
            });
            if let Some(trans_cfg) = trans_cfg {
                settings_ui::open_quick_translate(trans_cfg, selected);
            }
        }
        ControllerMsg::OpenUpdateSettings => {
            dispatch_app_event(AppEvent::OpenUpdateSettings);
        }
        ControllerMsg::CopyTextDone(result) => match result {
            Ok(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    toast::show_pill_error("未识别到文字".into());
                } else if write_text_to_clipboard(trimmed).is_ok() {
                    toast::show_pill_success("已复制识别文字".into());
                    info!(len = trimmed.len(), "copied OCR text to clipboard");
                } else {
                    toast::show_pill_error("写入剪贴板失败".into());
                }
            }
            Err(err) => {
                warn!("copy OCR text failed: {err}");
                toast::show_pill_error("识别文字失败".into());
            }
        },
    }
}

/// 统一处理来自热键、托盘菜单与跨平台事件源的 [`AppEvent`]。
fn dispatch_app_event(event: AppEvent) {
    match event {
        AppEvent::StartCapture => {
            with_controller_mut(AppController::start_capture);
        }
        AppEvent::QuickCopyCapture => {
            with_controller_mut(AppController::trigger_quick_copy_capture);
        }
        AppEvent::DelayedCapture(seconds) => {
            with_controller_mut(|c| c.schedule_delayed_capture(seconds));
        }
        AppEvent::CaptureFullscreen => {
            with_controller_mut(AppController::capture_fullscreen);
        }
        AppEvent::RecordScreen => {
            with_controller_mut(AppController::start_record_select);
        }
        AppEvent::DemoCanvas => {
            with_controller_mut(AppController::start_demo_canvas);
        }
        AppEvent::OpenImageEditor => {
            if let Err(err) = image_editor::open_empty_image_editor() {
                error!("failed to open image editor: {err}");
            }
        }
        AppEvent::PinClipboard => {
            if let Err(err) = crate::pin::pin_from_clipboard() {
                error!("failed to pin clipboard: {err}");
            }
        }
        AppEvent::TogglePinsVisibility => {
            let _ = crate::pin::toggle_all_pins_visibility();
        }
        AppEvent::RestoreLastPin => {
            if let Err(err) = crate::pin::restore_last_pin() {
                error!("failed to restore closed pin: {err}");
            }
        }
        AppEvent::CopyRecentColor(idx) => {
            let color = with_controller(|c| c.config.recent_colors.get(idx).cloned()).flatten();
            if let Some(color) = color {
                if let Err(err) = write_text_to_clipboard(&color) {
                    error!("failed to copy recent color: {err}");
                }
            }
        }
        AppEvent::OpenHistory => {
            if let Err(err) = history_ui::open_history_window() {
                error!("failed to open history window: {err}");
            }
        }
        AppEvent::OpenClipboardPopup => {
            settings_ui::toggle_clipboard_popup();
        }
        AppEvent::OpenQuickTranslate => {
            let started = with_controller_mut(|c| {
                if c.quick_translate_capturing {
                    return false;
                }
                c.quick_translate_capturing = true;
                true
            })
            .unwrap_or(false);
            if !started {
                return;
            }
            // 在后台线程抓取当前前台窗口划选文本（UIA 优先 + 静默 Ctrl+C 兜底），避免阻塞主事件循环。
            std::thread::spawn(|| {
                let selected = rustpin_platform::capture_selected_text();
                controller_bus::send(ControllerMsg::QuickTranslateSelectionCaptured(selected));
            });
        }
        AppEvent::OpenSaveDir => {
            let dir = with_controller(|c| record_ui::record_output_dir(&c.config))
                .unwrap_or_else(AppConfig::pictures_dir);
            open_save_directory(&dir);
        }
        AppEvent::OpenSettings => {
            let Some((current, active)) =
                with_controller(|c| (c.config.clone(), c.active_hotkeys()))
            else {
                return;
            };
            if let Err(err) = settings_ui::open_settings_window(&current, active, move |next| {
                with_controller_mut(|c| c.apply_config(next)).unwrap_or_default()
            }) {
                error!("failed to open settings window: {err}");
            }
        }
        AppEvent::OpenUpdateSettings => {
            let Some((current, active)) =
                with_controller(|c| (c.config.clone(), c.active_hotkeys()))
            else {
                return;
            };
            if let Err(err) =
                settings_ui::open_settings_about(&current, active, false, move |next| {
                    with_controller_mut(|c| c.apply_config(next)).unwrap_or_default()
                })
            {
                error!("failed to open settings for update: {err}");
            }
        }
        AppEvent::IgnoreUpdate => {
            if let Some(info) = updater::cached_available_update() {
                let external = with_controller_mut(|c| {
                    c.config.ignored_update_version = info.latest;
                    c.config.skipped_version = c.config.ignored_update_version.clone();
                    if let Err(err) = c.config.save() {
                        warn!("failed to persist ignored update version: {err}");
                    }
                    updater::set_cached_available_update(None);
                    toast::close_toast();
                    c.refresh_tray_tooltip();
                    (
                        c.config.auto_check_update,
                        c.config.ignored_update_version.clone(),
                    )
                });
                if let Some((auto_check, ignored)) = external {
                    settings_ui::sync_external_update_prefs(auto_check, &ignored);
                }
            }
        }
        AppEvent::DisableUpdateNotify => {
            let ignored = with_controller_mut(|c| {
                c.config.auto_check_update = false;
                c.config.update_check_interval = "manual".into();
                if let Err(err) = c.config.save() {
                    warn!("failed to persist auto_check_update=false: {err}");
                }
                c.bg_update_timer.stop();
                updater::set_cached_available_update(None);
                toast::close_toast();
                c.refresh_tray_tooltip();
                c.config.ignored_update_version.clone()
            });
            if let Some(ignored) = ignored {
                settings_ui::sync_external_update_prefs(false, &ignored);
            }
        }
        AppEvent::Exit => {
            if let Some(pos) = settings_ui::current_window_pos_for_persist() {
                with_controller_mut(|c| c.remember_settings_window_pos(pos));
            }
            settings_ui::quit_event_loop();
        }
    }
}

fn open_save_directory(path: &std::path::Path) {
    let _ = std::fs::create_dir_all(path);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer")
            .arg(path)
            .creation_flags(0x0800_0000)
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

fn current_cursor_pos_fallback(monitors: &[rustpin_core::MonitorInfo]) -> PhysicalPoint {
    #[cfg(target_os = "windows")]
    {
        let mut pt = windows::Win32::Foundation::POINT::default();
        if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) }.is_ok() {
            return PhysicalPoint::new(pt.x, pt.y);
        }
    }
    monitors
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| monitors.first())
        .map(|m| {
            PhysicalPoint::new(
                m.bounds.x + m.bounds.width as i32 / 2,
                m.bounds.y + m.bounds.height as i32 / 2,
            )
        })
        .unwrap_or(PhysicalPoint::new(0, 0))
}

fn capture_image(snapshot: CapturedFrame, rect: PhysicalRect) -> Option<CapturedFrame> {
    if snapshot.bounds == rect {
        Some(snapshot)
    } else {
        snapshot.crop_global(rect)
    }
}

/// 将贴图原分辨率画面贴合到桌面快照中（尽量保持原位置并限制在虚拟桌面内），返回预选区域。
fn place_frame_onto_snapshot(snapshot: &mut CapturedFrame, pin: &CapturedFrame) -> PhysicalRect {
    let sb = snapshot.bounds;
    let w = pin.width().min(sb.width);
    let h = pin.height().min(sb.height);
    let max_x = sb.right() - w as i32;
    let max_y = sb.bottom() - h as i32;
    let gx = pin.bounds.x.clamp(sb.x, max_x);
    let gy = pin.bounds.y.clamp(sb.y, max_y);

    let dst_x0 = (gx - sb.x) as usize;
    let dst_y0 = (gy - sb.y) as usize;
    let dst_w = sb.width as usize;
    let src_w = pin.width() as usize;
    let copy_bytes = w as usize * 4;

    for y in 0..h as usize {
        let src_off = y * src_w * 4;
        let dst_off = ((dst_y0 + y) * dst_w + dst_x0) * 4;
        snapshot.bgra[dst_off..dst_off + copy_bytes]
            .copy_from_slice(&pin.bgra[src_off..src_off + copy_bytes]);
    }
    PhysicalRect::new(gx, gy, w, h)
}

#[cfg(test)]
mod launch_args_tests {
    use super::LaunchArgs;

    #[test]
    fn parses_launch_flags_and_ignores_unknown_tokens() {
        let args = LaunchArgs::parse([
            "--auto-start",
            "--relaunch",
            "--open-settings",
            "--apply-admin",
            "--no-elevate",
            "--unknown",
        ]);
        assert_eq!(
            args,
            LaunchArgs {
                auto_start: true,
                relaunch: true,
                open_settings: true,
                apply_admin: true,
                no_elevate: true,
            }
        );
    }

    #[test]
    fn elevation_handoff_preserves_auto_start_and_settings_flags() {
        let args = LaunchArgs::parse(["--auto-start", "--open-settings"]);
        assert_eq!(
            args.build_elevation_handoff_args(),
            "--relaunch --no-elevate --auto-start --open-settings"
        );
        assert_eq!(
            LaunchArgs::default().build_elevation_handoff_args(),
            "--relaunch --no-elevate"
        );
    }
}
