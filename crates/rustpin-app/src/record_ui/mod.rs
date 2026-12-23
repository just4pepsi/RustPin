//! 区域录屏会话协调模块（MP4 H.264+AAC / GIF）。
//!
//! 分层架构：
//! - [`layout`]：工具栏与选项弹层的纯跨平台常量、枚举与文案映射；
//! - `ui/components/record_bar.slint`：无边框置顶 Slint 浮动控制条与选项弹层；
//! - [`hud_state`]：`WH_KEYBOARD_LL` / `WH_MOUSE_LL` 低级全局钩子与键鼠提示状态机；
//! - [`hud_render`]：实时透明点击穿透屏幕 HUD 浮窗与视频帧统一合成渲染器；
//! - [`worker`]：独立后台采集/编码线程（复用 GDI 缓冲、合成鼠标光标、无阻塞落盘）；
//! - `mod.rs`：会话生命周期管理、Slint 控制条事件分发与各层协作编排。

mod hud_render;
mod hud_state;
mod layout;
mod worker;

use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustpin_core::{PhysicalPoint, PhysicalRect};
use rustpin_platform::{PlatformError, WindowHandle};
use rustpin_recorder::{AudioSource, RecordFormat};
use tracing::info;

use crate::controller_bus::{self, ControllerMsg};
use crate::floating_ui::{
    compute_floating_bar_pos, scale_factor_for_rect, GlobalEscGuard, HollowFrameWindow,
};
use crate::theme::{ACCENT, DANGER};

use self::hud_render::{HudGlyphCache, InputHudOverlay};
use self::hud_state::{InputHudShared, LowLevelInputHook};
use self::layout::{
    format_elapsed, RecordPhase, RecordPopupKind, DELAY_LABELS, DELAY_PRESETS, FORMAT_SHORT_LABELS,
    FPS_LABELS, FPS_PRESETS,
};
use self::worker::{RecorderWorker, WorkerParams};

pub use self::worker::RecordFinishNotice;

/// 注册在主控制器窗口上的录屏 Esc 热键 ID。
pub const HOTKEY_ESC_RECORD: i32 = 0x5102;

const HUD_REFRESH_MS: u64 = 16;

/// 发送给 Slint 录屏工具栏的轻量视图快照。
#[derive(Debug, Clone)]
pub(crate) struct RecordBarSnapshot {
    pub phase: i32,
    pub delay_label: String,
    pub format_label: String,
    pub fps_label: String,
    pub audio_enabled: bool,
    pub audio_is_gif: bool,
    pub show_input_hud: bool,
    pub timer_text: String,
    pub active_popup: i32,
    pub popup_title: String,
    pub popup_items: Vec<String>,
    pub popup_selected: i32,
    pub popup_card_w: f32,
    pub popup_anchor_x: f32,
    pub pos: Option<(i32, i32)>,
}

/// 由 Slint 录屏工具栏发回主线程的事件。
#[derive(Debug, Clone)]
pub(crate) enum RecordBarEvent {
    Button {
        kind: String,
        anchor_x: f32,
    },
    SelectOption {
        index: usize,
    },
    DismissPopup,
    Escape,
    BarRectChanged {
        bar: PhysicalRect,
        popup: PhysicalRect,
    },
}

pub(crate) fn post_bar_event(event: RecordBarEvent) {
    controller_bus::send(ControllerMsg::RecordBarEvent(event));
}

struct RecordSessionState {
    rect: PhysicalRect,
    scale: f32,
    frame: HollowFrameWindow,
    esc_guard: GlobalEscGuard,
    phase: RecordPhase,
    delay_idx: usize,
    format_idx: usize,
    fps_idx: usize,
    audio_idx: usize,
    show_input_hud: bool,
    hud_shared: Arc<InputHudShared>,
    hud_glyphs: Arc<HudGlyphCache>,
    _hud_hook: LowLevelInputHook,
    hud_overlay: Option<InputHudOverlay>,
    elapsed_secs: u32,
    worker: Option<RecorderWorker>,
    active_popup: Option<RecordPopupKind>,
    popup_anchor_x: f32,
    hud_timer: slint::Timer,
    tick_timer: slint::Timer,
    esc_fallback_timer: slint::Timer,
}

impl RecordSessionState {
    fn snapshot(&self, pos: Option<(i32, i32)>) -> RecordBarSnapshot {
        let timer_text = match self.phase {
            RecordPhase::Idle => String::new(),
            RecordPhase::Countdown(s) => format!("{s}s"),
            RecordPhase::Recording | RecordPhase::Paused => format_elapsed(self.elapsed_secs),
        };
        let (active_popup, popup_title, popup_items, popup_selected, popup_card_w) =
            match self.active_popup {
                Some(kind) => {
                    let sel = match kind {
                        RecordPopupKind::Delay => self.delay_idx,
                        RecordPopupKind::Format => self.format_idx,
                        RecordPopupKind::Fps => self.fps_idx,
                        RecordPopupKind::Audio => self.audio_idx,
                    };
                    (
                        kind as i32,
                        kind.title().to_string(),
                        kind.items().iter().map(|s| (*s).to_string()).collect(),
                        sel as i32,
                        kind.card_width(),
                    )
                }
                None => (-1, String::new(), Vec::new(), 0, 120.0),
            };
        RecordBarSnapshot {
            phase: self.phase.code(),
            delay_label: DELAY_LABELS[self.delay_idx].to_string(),
            format_label: FORMAT_SHORT_LABELS[self.format_idx].to_string(),
            fps_label: FPS_LABELS[self.fps_idx].to_string(),
            audio_enabled: self.audio_idx != 0,
            audio_is_gif: RecordFormat::ALL[self.format_idx] == RecordFormat::Gif,
            show_input_hud: self.show_input_hud,
            timer_text,
            active_popup,
            popup_title,
            popup_items,
            popup_selected,
            popup_card_w,
            popup_anchor_x: self.popup_anchor_x,
            pos,
        }
    }
}

thread_local! {
    static ACTIVE_RECORD: RefCell<Option<RecordSessionState>> = const { RefCell::new(None) };
}

/// 当前是否存在正在进行的区域录屏会话。
pub fn is_active() -> bool {
    ACTIVE_RECORD.with(|slot| slot.borrow().is_some())
}

/// 启动区域录屏悬浮框、实时键鼠提示浮窗与 Slint 浮动控制条。
pub fn spawn_record_session(owner: WindowHandle, rect: PhysicalRect) -> Result<(), PlatformError> {
    close_active_record();

    let frame = HollowFrameWindow::new(rect, ACCENT);
    let scale = scale_factor_for_rect(rect);
    let bar_w = (390.0 * scale).round() as i32;
    let bar_h = (54.0 * scale).round() as i32;
    let (bar_x, bar_y) = compute_floating_bar_pos(rect, bar_w, bar_h, scale);

    let esc_guard = GlobalEscGuard::register(owner, HOTKEY_ESC_RECORD);
    let need_esc_fallback = !esc_guard.is_hotkey_registered();

    let show_input_hud = true;
    let hud_shared = InputHudShared::new(rect, show_input_hud);
    let hud_glyphs = HudGlyphCache::new();
    let hud_hook = LowLevelInputHook::install(&hud_shared);
    let hud_overlay = InputHudOverlay::new(rect, scale);

    let saved = crate::config::AppConfig::load();
    let saved_format_idx = usize::from(saved.record_format == "gif");
    let saved_fps_idx = FPS_PRESETS
        .iter()
        .position(|&f| f == saved.record_fps)
        .unwrap_or(2);

    let hud_timer = slint::Timer::default();
    hud_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(HUD_REFRESH_MS),
        on_hud_timer,
    );
    let esc_fallback_timer = slint::Timer::default();
    if need_esc_fallback {
        esc_fallback_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(80),
            on_esc_fallback_timer,
        );
    }

    let state = RecordSessionState {
        rect,
        scale,
        frame,
        esc_guard,
        phase: RecordPhase::Idle,
        delay_idx: 3, // 默认 3 秒倒计时
        format_idx: saved_format_idx,
        fps_idx: saved_fps_idx,
        audio_idx: 1, // 默认采集系统声音
        show_input_hud,
        hud_shared,
        hud_glyphs,
        _hud_hook: hud_hook,
        hud_overlay,
        elapsed_secs: 0,
        worker: None,
        active_popup: None,
        popup_anchor_x: 0.0,
        hud_timer,
        tick_timer: slint::Timer::default(),
        esc_fallback_timer,
    };

    let init_snap = state.snapshot(Some((bar_x, bar_y)));
    ACTIVE_RECORD.with(|slot| *slot.borrow_mut() = Some(state));
    crate::settings_ui::show_record_bar(init_snap);

    info!(
        width = rect.width,
        height = rect.height,
        "opened screen recorder overlay"
    );
    Ok(())
}

fn record_rect_center(state: &RecordSessionState) -> PhysicalPoint {
    PhysicalPoint::new(
        state.rect.x + state.rect.width as i32 / 2,
        state.rect.y + state.rect.height as i32 / 2,
    )
}

fn save_record_prefs(state: &RecordSessionState) {
    let format = if RecordFormat::ALL[state.format_idx] == RecordFormat::Gif {
        "gif"
    } else {
        "mp4"
    };
    let fps = FPS_PRESETS[state.fps_idx];
    let mut cfg = crate::config::AppConfig::load();
    if cfg.record_format != format || cfg.record_fps != fps {
        cfg.record_format = format.to_string();
        cfg.record_fps = fps;
        let _ = cfg.save();
    }
}

fn sync_bar(state: &RecordSessionState) {
    crate::settings_ui::show_record_bar(state.snapshot(None));
}

fn close_active_record() {
    crate::countdown::hide();
    crate::settings_ui::hide_record_bar();
    let old = ACTIVE_RECORD.with(|slot| slot.borrow_mut().take());
    if let Some(state) = old {
        state.hud_timer.stop();
        state.tick_timer.stop();
        state.esc_fallback_timer.stop();
        drop(state);
        crate::memory::reclaim_after_transient_close();
    }
}

fn begin_recording_now(state: &mut RecordSessionState) {
    state.active_popup = None;
    state.hud_shared.reset();
    if let Some(overlay) = state.hud_overlay.as_mut() {
        overlay.hide();
    }

    let burn_hud = state
        .hud_overlay
        .as_ref()
        .is_none_or(InputHudOverlay::should_burn_into_frames);
    let worker = RecorderWorker::spawn(WorkerParams {
        rect: state.rect,
        fps: FPS_PRESETS[state.fps_idx],
        delay_secs: DELAY_PRESETS[state.delay_idx],
        format: RecordFormat::ALL[state.format_idx],
        audio: AudioSource::ALL[state.audio_idx],
        scale: state.scale,
        burn_hud,
        hud: Arc::clone(&state.hud_shared),
        glyphs: Arc::clone(&state.hud_glyphs),
    });

    state.worker = Some(worker);
    state.phase = RecordPhase::Recording;
    state.elapsed_secs = 0;
    state.frame.set_color(DANGER);
    state.tick_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(1),
        on_tick_timer,
    );
    sync_bar(state);
}

/// 由主线程 `WM_HOTKEY` 转发，处理录屏会话内的全局 Esc 取消。
pub fn handle_esc_hotkey() {
    if is_active() {
        close_active_record();
    }
}

/// 处理来自 Slint 录屏工具栏的交互事件（由主控制器消息总线转发）。
pub(crate) fn handle_bar_event(event: RecordBarEvent) {
    match event {
        RecordBarEvent::Escape => close_active_record(),
        RecordBarEvent::DismissPopup => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if state.active_popup.take().is_some() {
                        sync_bar(state);
                    }
                }
            });
        }
        RecordBarEvent::BarRectChanged { bar, popup } => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow().as_ref() {
                    state.hud_shared.set_excluded_rects(bar, popup);
                }
            });
        }
        RecordBarEvent::SelectOption { index } => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if let Some(kind) = state.active_popup.take() {
                        let clamped = index.min(kind.items().len().saturating_sub(1));
                        match kind {
                            RecordPopupKind::Delay => state.delay_idx = clamped,
                            RecordPopupKind::Format => {
                                state.format_idx = clamped;
                                if RecordFormat::ALL[clamped] == RecordFormat::Gif
                                    && state.fps_idx > 1
                                {
                                    state.fps_idx = 0; // GIF 默认回落至 15FPS 控体积
                                }
                            }
                            RecordPopupKind::Fps => state.fps_idx = clamped,
                            RecordPopupKind::Audio => state.audio_idx = clamped,
                        }
                        sync_bar(state);
                    }
                }
            });
        }
        RecordBarEvent::Button { kind, anchor_x } => {
            handle_bar_button(&kind, anchor_x);
        }
    }
}

fn handle_bar_button(kind: &str, anchor_x: f32) {
    match kind {
        "delay" => toggle_popup(RecordPopupKind::Delay, true, anchor_x),
        "format" => toggle_popup(RecordPopupKind::Format, true, anchor_x),
        "fps" => toggle_popup(RecordPopupKind::Fps, true, anchor_x),
        "audio" => toggle_popup(RecordPopupKind::Audio, false, anchor_x),
        "hud" => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.show_input_hud = !state.show_input_hud;
                    state.hud_shared.set_enabled(state.show_input_hud);
                    if !state.show_input_hud {
                        if let Some(overlay) = state.hud_overlay.as_mut() {
                            overlay.hide();
                        }
                    }
                    sync_bar(state);
                }
            });
        }
        "record" => {
            let mut stopping_worker: Option<RecorderWorker> = None;
            let mut pending_countdown: Option<(u32, PhysicalPoint)> = None;
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.active_popup = None;
                    match state.phase {
                        RecordPhase::Idle => {
                            save_record_prefs(state);
                            let delay = DELAY_PRESETS[state.delay_idx];
                            if delay == 0 {
                                begin_recording_now(state);
                            } else {
                                state.phase = RecordPhase::Countdown(delay);
                                pending_countdown = Some((delay, record_rect_center(state)));
                                state.tick_timer.start(
                                    slint::TimerMode::Repeated,
                                    Duration::from_secs(1),
                                    on_tick_timer,
                                );
                                sync_bar(state);
                            }
                        }
                        RecordPhase::Countdown(_) => {
                            state.tick_timer.stop();
                            state.phase = RecordPhase::Idle;
                            sync_bar(state);
                        }
                        RecordPhase::Recording | RecordPhase::Paused => {
                            stopping_worker = state.worker.take();
                        }
                    }
                }
            });
            if let Some((remaining, center)) = pending_countdown {
                crate::countdown::show(remaining, center);
            }
            if let Some(worker) = stopping_worker {
                close_active_record();
                crate::toast::show_pill_toast_ms("正在保存…".into(), 15_000);
                worker.stop_and_save();
            }
        }
        "pause" => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    match state.phase {
                        RecordPhase::Recording => {
                            state.phase = RecordPhase::Paused;
                            if let Some(w) = &state.worker {
                                w.set_paused(true);
                            }
                            state.frame.set_color(ACCENT);
                            sync_bar(state);
                        }
                        RecordPhase::Paused => {
                            state.phase = RecordPhase::Recording;
                            if let Some(w) = &state.worker {
                                w.set_paused(false);
                            }
                            state.frame.set_color(DANGER);
                            sync_bar(state);
                        }
                        _ => {}
                    }
                }
            });
        }
        "cancel" => close_active_record(),
        _ => {}
    }
}

fn toggle_popup(kind: RecordPopupKind, allow_gif: bool, anchor_x: f32) {
    ACTIVE_RECORD.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            let fmt_ok = allow_gif || RecordFormat::ALL[state.format_idx] == RecordFormat::Mp4;
            if state.phase == RecordPhase::Idle && fmt_ok {
                state.active_popup = if state.active_popup == Some(kind) {
                    None
                } else {
                    state.popup_anchor_x = anchor_x;
                    Some(kind)
                };
                sync_bar(state);
            }
        }
    });
}

fn on_esc_fallback_timer() {
    let should_close = ACTIVE_RECORD.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .is_some_and(|state| state.esc_guard.poll_fallback_pressed())
    });
    if should_close {
        close_active_record();
    }
}

fn on_hud_timer() {
    ACTIVE_RECORD.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            if let Some(overlay) = state.hud_overlay.as_mut() {
                if state.show_input_hud {
                    let now = Instant::now();
                    let snap = state.hud_shared.snapshot(now);
                    overlay.sync(&snap, &state.hud_glyphs, now);
                } else {
                    overlay.hide();
                }
            }
        }
    });
}

fn on_tick_timer() {
    let mut pending_countdown: Option<(u32, PhysicalPoint)> = None;
    let mut hide_countdown = false;
    ACTIVE_RECORD.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            match state.phase {
                RecordPhase::Countdown(sec) if sec > 1 => {
                    state.phase = RecordPhase::Countdown(sec - 1);
                    pending_countdown = Some((sec - 1, record_rect_center(state)));
                    sync_bar(state);
                }
                RecordPhase::Countdown(_) => {
                    hide_countdown = true;
                    state.tick_timer.stop();
                    begin_recording_now(state);
                }
                RecordPhase::Recording => {
                    state.elapsed_secs += 1;
                    sync_bar(state);
                }
                _ => {}
            }
        }
    });
    if hide_countdown {
        crate::countdown::hide();
    } else if let Some((remaining, center)) = pending_countdown {
        crate::countdown::show(remaining, center);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_popup_kind_metadata_and_elapsed_format() {
        assert_eq!(RecordPopupKind::Delay.items().len(), DELAY_PRESETS.len());
        assert_eq!(RecordPopupKind::Fps.items().len(), FPS_PRESETS.len());
        assert_eq!(RecordPopupKind::Format.title(), "导出格式");
        assert_eq!(RecordPopupKind::Audio.items().len(), 4);
        assert_eq!(format_elapsed(75), "01:15");
    }
}
