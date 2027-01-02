//! `AppController` 核心业务方法：配置应用、热键重绑、截屏/录屏/演示入口与历史归档。

use std::time::{Duration, Instant};

use rustpin_capture::{capture_desktop, capture_system_cursor};
use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect};
use rustpin_platform::{
    enumerate_monitors, enumerate_visible_windows, wait_compositor_frame, write_image_to_clipboard,
    HOTKEY_CAPTURE_ID, HOTKEY_CLIPBOARD_POPUP_ID, HOTKEY_DELAYED_CAPTURE_ID, HOTKEY_DEMO_CANVAS_ID,
    HOTKEY_FULLSCREEN_ID, HOTKEY_IMAGE_EDITOR_ID, HOTKEY_OPEN_HISTORY_ID, HOTKEY_PIN_ID,
    HOTKEY_QUICK_COPY_ID, HOTKEY_QUICK_TRANSLATE_ID, HOTKEY_RECORD_ID, HOTKEY_RESTORE_PIN_ID,
    HOTKEY_TOGGLE_PINS_ID,
};
use tracing::{error, info, warn};

use super::capture::{capture_image, current_cursor_pos_fallback, place_frame_onto_snapshot};
use super::{
    on_bg_update_timer, on_delayed_capture_timer, on_tray_check_timer, AppController,
    GlobalHotkeySet, DELAYED_CAPTURE_TICK,
};
use crate::config::AppConfig;
use crate::history::{HistoryCategory, HistoryStore};
use crate::overlay::{ActiveOverlay, OverlayOptions, PinViewport};
use crate::settings_ui::ActiveHotkeys;
use crate::{
    app_icon, config, history_ui, pin, record_ui, settings_ui, theme, toast, translate_ui,
    update_schedule, updater,
};

impl AppController {
    pub(super) fn active_hotkeys(&self) -> ActiveHotkeys {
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

    pub(super) fn capture_summary_label(&self) -> String {
        self.global_hotkeys
            .display_for(HOTKEY_CAPTURE_ID)
            .unwrap_or_default()
    }

    pub(super) fn visible_available_update(&self) -> Option<String> {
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

    pub(super) fn refresh_tray_tooltip(&mut self) {
        if self.tray_check_active {
            // 正在展示托盘对勾完成态时暂不覆盖，待定时器到期恢复时统一刷新 tooltip 与更新红点。
            return;
        }
        let tooltip = self.build_tray_tooltip();
        self.tray.update_tooltip(&tooltip);
        let has_update = self.visible_available_update().is_some();
        if self.last_tray_update_badge != has_update {
            self.last_tray_update_badge = has_update;
            app_icon::apply_tray_icon_with_badge(&mut self.tray, &self.config.app_icon, has_update);
        }
    }

    /// 将系统托盘图标临时切换为「淡化原图 + 居中对勾」完成态，并在指定毫秒后自动还原。
    pub(super) fn flash_tray_check(&mut self, duration_ms: u32, tooltip_hint: Option<String>) {
        self.tray_check_active = true;
        app_icon::apply_tray_check_icon(&mut self.tray, &self.config.app_icon);
        if let Some(hint) = tooltip_hint {
            self.tray.update_tooltip(&hint);
        }
        self.tray_check_timer.start(
            slint::TimerMode::SingleShot,
            Duration::from_millis(duration_ms as u64),
            on_tray_check_timer,
        );
    }

    /// 结束托盘对勾完成态，精准恢复当前应用图标、更新红点角标与 tooltip。
    pub(super) fn restore_tray_after_check(&mut self) {
        self.tray_check_active = false;
        let tooltip = self.build_tray_tooltip();
        self.tray.update_tooltip(&tooltip);
        let has_update = self.visible_available_update().is_some();
        self.last_tray_update_badge = has_update;
        app_icon::apply_tray_icon_with_badge(&mut self.tray, &self.config.app_icon, has_update);
    }

    pub(super) fn schedule_bg_update_check(&self, delay: Duration) {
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

    pub(super) fn apply_config(&mut self, next: AppConfig) -> (ActiveHotkeys, Option<String>) {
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
        let retention_changed = self.config.history_retention != next.history_retention;
        if self.history.root() != expected_history_dir {
            self.history = HistoryStore::open(expected_history_dir);
            self.history
                .prune_expired(config::HistoryRetention::from_key(&next.history_retention));
            history_ui::refresh_if_open();
        } else if retention_changed {
            self.history.reload();
            let pruned = self
                .history
                .prune_expired(config::HistoryRetention::from_key(&next.history_retention));
            if pruned > 0 {
                history_ui::refresh_if_open();
                settings_ui::refresh_clipboard_popup_if_open();
            }
        }
        let app_icon_changed = self.config.app_icon != next.app_icon;
        pin::apply_pin_preferences(
            &next.pin_card_style,
            &next.pin_border_color,
            next.pin_border_width,
            next.pin_corner_radius,
            &next.pin_double_click,
            &next.pin_top_edge_dock,
            next.pin_default_topmost,
        );
        // 注意：设置页回调可能已提前更新全局 AppearanceState，因此需同时比对配置快照，
        // 避免 apply_appearance 返回 false 导致托盘图标与其他窗口主题/图标漏刷新。
        let theme_prefs_changed = self.config.theme_mode != next.theme_mode
            || self.config.theme_accent != next.theme_accent
            || self.config.theme_surface != next.theme_surface
            || self.config.toolbar_scale != next.toolbar_scale
            || self.config.toolbar_radius_style != next.toolbar_radius_style
            || self.config.toolbar_opacity != next.toolbar_opacity;
        let theme_changed = theme::apply_appearance(
            &next.theme_mode,
            &next.theme_accent,
            &next.theme_surface,
            next.toolbar_scale,
            &next.toolbar_radius_style,
            next.toolbar_opacity,
        ) || theme_prefs_changed;
        config::sync_runtime_toolbar_layouts(
            &next.toolbar_order,
            &next.toolbar_hidden,
            &next.record_toolbar_order,
            &next.record_toolbar_hidden,
            &next.demo_toolbar_order,
            &next.demo_toolbar_hidden,
        );
        let next_notify_mode = config::NotificationMode::from_key(&next.notification_mode);
        toast::set_notification_mode(next_notify_mode);
        let cancel_tray_check =
            self.tray_check_active && next_notify_mode != config::NotificationMode::IconCheck;
        if app_icon_changed || theme_changed || next.app_icon == "custom" || cancel_tray_check {
            self.tray_check_timer.stop();
            self.tray_check_active = false;
            let has_update = self.visible_available_update().is_some();
            self.last_tray_update_badge = has_update;
            app_icon::apply_tray_icon_with_badge(&mut self.tray, &next.app_icon, has_update);
        }
        self.config = next;
        if cancel_tray_check {
            let tooltip = self.build_tray_tooltip();
            self.tray.update_tooltip(&tooltip);
        }
        if let Err(err) = self.config.save() {
            warn!("failed to persist applied config: {err}");
        }
        if translation_changed {
            settings_ui::sync_quick_translate_config(&self.config.to_translation_config());
        }
        if hotkeys_changed {
            config::sync_runtime_pin_hotkey(&self.config.hotkey_pin);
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

    pub(super) fn remember_selection(&mut self, rect: PhysicalRect) {
        if self.config.last_selection != Some(rect) {
            self.config.last_selection = Some(rect);
            if let Err(err) = self.config.save() {
                warn!("failed to persist last selection: {err}");
            }
        }
    }

    pub(super) fn remember_settings_window_pos(&mut self, pos: Option<PhysicalPoint>) {
        if self.config.settings_window_pos != pos {
            self.config.settings_window_pos = pos;
            if let Err(err) = self.config.save() {
                warn!("failed to persist settings window position: {err}");
            }
        }
    }

    pub(super) fn archive_prepared_image(
        &mut self,
        prepared: crate::history::PreparedHistoryImage,
        category: HistoryCategory,
        kind: &str,
    ) {
        if let Err(err) = self.history.record_prepared_image(prepared, category, kind) {
            error!("failed to record capture history: {err}");
        } else {
            history_ui::refresh_if_open();
        }
    }

    pub(super) fn archive_capture(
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
            let dir = crate::record_ui::record_output_dir(&self.config);
            if let Err(err) = std::fs::create_dir_all(&dir) {
                error!(dir = %dir.display(), "failed to create auto-save dir: {err}");
            } else {
                let path =
                    crate::config::unique_png_path(&dir, &self.config.render_save_name_stem());
                match frame.encode_png() {
                    Ok(bytes) => {
                        if let Err(err) = std::fs::write(&path, bytes) {
                            error!(path = %path.display(), "auto-save PNG failed: {err}");
                        } else {
                            info!(path = %path.display(), "auto-saved screenshot");
                        }
                    }
                    Err(err) => {
                        error!(path = %path.display(), "auto-save PNG encode failed: {err}")
                    }
                }
            }
        }
    }

    /// 一键框选复制到剪贴板：若当前正处于截图蒙层中，直接将当前选区/悬停区域复制到剪贴板；
    /// 否则进入直拷选区蒙层，框选/点选松手后立即复制到剪贴板且不弹出工具栏。
    pub(super) fn trigger_quick_copy_capture(&mut self) {
        if let Some(overlay) = &self.overlay {
            if overlay.confirm_copy() {
                self.overlay_quick_copy = true;
            }
            return;
        }
        self.start_capture_with_mode(true);
    }

    pub(super) fn start_capture(&mut self) {
        self.start_capture_with_mode(false);
    }

    /// 延时结束后再采集桌面，给用户留出打开目标菜单或弹窗的时间。
    pub(super) fn schedule_delayed_capture(&mut self, seconds: u32) {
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

    pub(super) fn start_record_select(&mut self) {
        if record_ui::is_active() {
            toast::show_pill_error("当前正在录屏，请先结束当前录制".into());
            return;
        }
        self.start_overlay_mode(false, true, false);
    }

    pub(super) fn start_demo_canvas(&mut self) {
        self.start_overlay_mode(false, false, true);
    }

    /// 截取当前鼠标所在显示器（单屏直接整帧），复制到剪贴板并记录历史。
    pub(super) fn capture_fullscreen(&mut self) {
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
        let cursor = if self.config.capture_cursor {
            capture_system_cursor()
        } else {
            None
        };
        let mut snapshot = match capture_desktop(&monitors) {
            Ok(frame) => frame,
            Err(err) => {
                error!("fullscreen capture failed: {err}");
                toast::show_pill_error("截取全屏失败".into());
                return;
            }
        };
        if let Some(cur) = cursor {
            cur.composite_onto_frame(&mut snapshot);
        }
        self.capture_fullscreen_with_snapshot(monitors, snapshot);
    }

    pub(super) fn capture_fullscreen_with_snapshot(
        &mut self,
        monitors: Vec<rustpin_core::MonitorInfo>,
        snapshot: CapturedFrame,
    ) {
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

        // 仅在开启「截图时捕获鼠标光标」且非录屏/演示模式时抓取触发瞬间的系统光标快照；
        // 默认关闭时完全跳过光标抓取，零额外开销且不影响既有截图行为。
        let t1 = Instant::now();
        let captured_cursor =
            if self.config.capture_cursor && !record_select_mode && !demo_canvas_mode {
                capture_system_cursor()
            } else {
                None
            };
        let snapshot = match capture_desktop(&monitors) {
            Ok(frame) => frame,
            Err(err) => {
                error!("desktop capture failed: {err}");
                return;
            }
        };
        let capture_ms = t1.elapsed().as_millis();
        self.start_overlay_with_snapshot_timed(
            monitors,
            snapshot,
            captured_cursor,
            quick_copy_mode,
            record_select_mode,
            demo_canvas_mode,
            started,
            monitors_ms,
            capture_ms,
        );
    }

    pub(super) fn start_overlay_with_snapshot(
        &mut self,
        monitors: Vec<rustpin_core::MonitorInfo>,
        snapshot: CapturedFrame,
        quick_copy_mode: bool,
        record_select_mode: bool,
    ) {
        let had_delay = self.delayed_capture_at.take().is_some();
        if had_delay {
            self.delayed_capture_timer.stop();
        }
        if self.overlay.is_some() {
            return;
        }
        let now = Instant::now();
        let captured_cursor = if self.config.capture_cursor && !record_select_mode {
            capture_system_cursor()
        } else {
            None
        };
        self.start_overlay_with_snapshot_timed(
            monitors,
            snapshot,
            captured_cursor,
            quick_copy_mode,
            record_select_mode,
            false,
            now,
            0,
            0,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn start_overlay_with_snapshot_timed(
        &mut self,
        monitors: Vec<rustpin_core::MonitorInfo>,
        snapshot: CapturedFrame,
        captured_cursor: Option<rustpin_core::CapturedCursor>,
        quick_copy_mode: bool,
        record_select_mode: bool,
        demo_canvas_mode: bool,
        started: Instant,
        monitors_ms: u128,
        capture_ms: u128,
    ) {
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
                captured_cursor,
                show_cursor: self.config.capture_cursor && !record_select_mode && !demo_canvas_mode,
                last_selection: self.config.last_selection,
                initial_selection: None,
                initial_corner_radius: if record_select_mode || demo_canvas_mode {
                    0
                } else {
                    u32::from(self.config.pin_corner_radius.min(100))
                },
                save_quick_mode: self.config.save_quick_mode,
                annotation_prefs: self.config.annotation.clone(),
                pin_viewport: None,
                ocr_config: self.config.to_ocr_config(),
                translate_config: self.config.to_translation_config(),
            },
        ) {
            Ok(overlay) => {
                self.editing_pin = None;
                self.overlay_quick_copy = quick_copy_mode;
                self.overlay_persist_corner = !record_select_mode && !demo_canvas_mode;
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
    pub(super) fn start_pin_annotate(&mut self, pin_id: u64, pin_frame: CapturedFrame) {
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
                captured_cursor: None,
                show_cursor: false,
                last_selection: self.config.last_selection,
                initial_selection,
                initial_corner_radius: 0,
                save_quick_mode: self.config.save_quick_mode,
                annotation_prefs: self.config.annotation.clone(),
                pin_viewport,
                ocr_config: self.config.to_ocr_config(),
                translate_config: self.config.to_translation_config(),
            },
        ) {
            Ok(overlay) => {
                self.editing_pin = Some(pin_id);
                self.overlay_quick_copy = false;
                self.overlay_persist_corner = false;
                self.overlay = Some(overlay);
                info!("opened vector annotation editor for pinned image");
            }
            Err(err) => error!("failed to open pin annotation overlay: {err}"),
        }
    }

    pub(super) fn spawn_pin(&self, frame: CapturedFrame) {
        match pin::spawn_pin_window(frame) {
            Ok(()) => info!("pinned screenshot to desktop"),
            Err(err) => error!("failed to spawn pin window: {err}"),
        }
    }
}
