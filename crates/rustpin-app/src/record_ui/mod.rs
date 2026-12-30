//! 区域录屏会话协调模块（MP4 / GIF，含双独立音频采集、异步键鼠 HUD、实时全功能标注与另存为）。
//!
//! 分层架构：
//! - [`layout`]：工具栏与选项弹层的纯跨平台常量、枚举与文案映射；
//! - `ui/components/record_bar.slint`：无边框置顶 Slint 浮动控制条与选项弹层；
//! - [`hud`]：独立后台线程异步 Raw Input 监听、键鼠提示状态机与原生分层零拷贝 HUD 渲染；
//! - [`annot_overlay`]：Windows 原生分层实时全功能标注浮窗（支持交互绘制与鼠标穿透双态）；
//! - [`worker`]：独立后台 DXGI/GDI 采集与编码线程（含实时标注/马赛克烧录与另存为支持）；
//! - `mod.rs`：会话生命周期管理、Slint 控制条事件分发与各层协作编排。

mod annot_overlay;
mod hud;
mod layout;
mod worker;

use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustpin_core::{PhysicalPoint, PhysicalRect};
use rustpin_platform::{
    HotKeyRegistration, PlatformError, WindowHandle, HOTKEY_REC_ANNOTATE_ID, HOTKEY_REC_HUD_ID,
    HOTKEY_REC_MIC_AUDIO_ID, HOTKEY_REC_PAUSE_ID, HOTKEY_REC_SYS_AUDIO_ID, HOTKEY_REC_TOGGLE_ID,
};
use rustpin_recorder::RecordFormat;
use tracing::info;

use crate::canvas::ToolKind;
use crate::controller_bus::{self, ControllerMsg};
use crate::floating_ui::{
    compute_floating_bar_pos, scale_factor_for_rect, GlobalEscGuard, HollowFrameWindow,
};
use crate::theme::DANGER;

use self::annot_overlay::RecordAnnotOverlay;
use self::hud::{HudGlyphCache, InputHudOverlay, InputHudShared, LowLevelInputHook};
use self::layout::{
    audio_source_from_flags, format_elapsed, RecordPhase, RecordPopupKind, DELAY_LABELS,
    DELAY_PRESETS, FORMAT_SHORT_LABELS, FPS_LABELS, FPS_PRESETS,
};
use self::worker::{AnnotationBurnBus, RecorderWorker, WorkerParams};

pub(crate) use self::worker::record_output_dir;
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
    pub system_audio_enabled: bool,
    pub mic_audio_enabled: bool,
    pub audio_is_gif: bool,
    pub show_input_hud: bool,
    pub annotating: bool,
    pub active_tool: String,
    pub style_bar_open: bool,
    pub can_undo: bool,
    pub has_annotations: bool,
    pub timer_text: String,
    pub active_popup: i32,
    pub popup_title: String,
    pub popup_items: Vec<String>,
    pub popup_selected: i32,
    pub popup_card_w: f32,
    pub popup_anchor_x: f32,
    pub pos: Option<(i32, i32)>,
}

/// 由 Slint 录屏工具栏或标注浮窗发回主线程的事件。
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
    AnnotationExited,
    AnnotationStateChanged,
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
    session_hotkeys: Vec<HotKeyRegistration>,
    phase: RecordPhase,
    delay_idx: usize,
    format_idx: usize,
    fps_idx: usize,
    system_audio_enabled: bool,
    mic_audio_enabled: bool,
    show_input_hud: bool,
    hud_shared: Arc<InputHudShared>,
    hud_glyphs: Arc<HudGlyphCache>,
    _hud_hook: LowLevelInputHook,
    hud_overlay: Option<InputHudOverlay>,
    annot_burn_bus: Arc<AnnotationBurnBus>,
    annot_overlay: RecordAnnotOverlay,
    was_annotating_before_countdown: bool,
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
                    };
                    (
                        kind as i32,
                        kind.title().to_string(),
                        kind.items().iter().map(|s| (*s).to_string()).collect(),
                        sel as i32,
                        kind.card_width(),
                    )
                }
                None => (-1, String::new(), Vec::new(), 0, 116.0),
            };
        RecordBarSnapshot {
            phase: self.phase.code(),
            delay_label: DELAY_LABELS[self.delay_idx].to_string(),
            format_label: FORMAT_SHORT_LABELS[self.format_idx].to_string(),
            fps_label: FPS_LABELS[self.fps_idx].to_string(),
            system_audio_enabled: self.system_audio_enabled,
            mic_audio_enabled: self.mic_audio_enabled,
            audio_is_gif: RecordFormat::ALL[self.format_idx] == RecordFormat::Gif,
            show_input_hud: self.show_input_hud,
            annotating: self.annot_overlay.is_interactive(),
            active_tool: self.annot_overlay.active_tool_key().to_string(),
            style_bar_open: self.annot_overlay.is_style_bar_open(),
            can_undo: self.annot_overlay.can_undo(),
            has_annotations: self.annot_overlay.has_renderables(),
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

/// 启动区域录屏悬浮框、实时键鼠提示浮窗、实时标注控制器与 Slint 浮动控制条。
pub fn spawn_record_session(owner: WindowHandle, rect: PhysicalRect) -> Result<(), PlatformError> {
    close_active_record();

    let scale = scale_factor_for_rect(rect);
    let (bar_w, bar_h) = crate::theme::ToolbarTheme::for_scale(scale).record_bar_initial_size();
    let (bar_x, bar_y) = compute_floating_bar_pos(rect, bar_w, bar_h, scale);

    let esc_guard = GlobalEscGuard::register(owner, HOTKEY_ESC_RECORD);
    let need_esc_fallback = !esc_guard.is_hotkey_registered();

    let saved = crate::config::AppConfig::load();
    let saved_delay_idx = DELAY_PRESETS
        .iter()
        .position(|&d| d == saved.record_delay_secs)
        .unwrap_or(0);
    let saved_format_idx = usize::from(saved.record_format == "gif");
    let saved_fps_idx = FPS_PRESETS
        .iter()
        .position(|&f| f == saved.record_fps)
        .unwrap_or(FPS_PRESETS.len() - 1);
    let show_input_hud = saved.record_show_input_hud;
    let hud_shared = InputHudShared::new(rect, show_input_hud);
    let hud_glyphs = HudGlyphCache::new();
    let hud_hook = LowLevelInputHook::install(&hud_shared);
    let hud_overlay = InputHudOverlay::new(rect, scale);
    let annot_burn_bus = AnnotationBurnBus::new();
    let mut annot_overlay =
        RecordAnnotOverlay::new(rect, Arc::clone(&annot_burn_bus), saved.annotation);
    annot_overlay.set_bar_rect(PhysicalRect::new(bar_x, bar_y, bar_w as u32, bar_h as u32));
    // 默认开启持续绘画态（选中画笔），无需先点笔即可直接绘制，同时一体双排控制条始终保持在最顶层可随时操控。
    annot_overlay.set_interactive(true);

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

    // 工具栏冷启动时先将蓝框保持 DWM 遮蔽，待工具栏完成首帧准备后同帧齐现；热缓存态直接瞬间同步显现。
    let wait_for_bar = !crate::settings_ui::is_record_bar_warm();
    let session_hotkeys = register_record_session_hotkeys(owner);
    let mut state = RecordSessionState {
        rect,
        scale,
        frame: HollowFrameWindow::empty(),
        esc_guard,
        session_hotkeys,
        phase: RecordPhase::Idle,
        delay_idx: saved_delay_idx,
        format_idx: saved_format_idx,
        fps_idx: saved_fps_idx,
        system_audio_enabled: saved.record_system_audio,
        mic_audio_enabled: saved.record_mic_audio,
        show_input_hud,
        hud_shared,
        hud_glyphs,
        _hud_hook: hud_hook,
        hud_overlay,
        annot_burn_bus,
        annot_overlay,
        was_annotating_before_countdown: false,
        elapsed_secs: 0,
        worker: None,
        active_popup: None,
        popup_anchor_x: 0.0,
        hud_timer,
        tick_timer: slint::Timer::default(),
        esc_fallback_timer,
    };

    let init_snap = state.snapshot(Some((bar_x, bar_y)));
    state.frame = HollowFrameWindow::new_synced(rect, crate::theme::accent(), wait_for_bar);
    crate::settings_ui::show_record_bar(init_snap);
    ACTIVE_RECORD.with(|slot| *slot.borrow_mut() = Some(state));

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
    let delay_secs = DELAY_PRESETS[state.delay_idx];
    let format = if RecordFormat::ALL[state.format_idx] == RecordFormat::Gif {
        "gif"
    } else {
        "mp4"
    };
    let fps = FPS_PRESETS[state.fps_idx];
    let annot_prefs = state.annot_overlay.export_prefs();
    let mut cfg = crate::config::AppConfig::load();
    let mut dirty = false;
    if cfg.record_delay_secs != delay_secs
        || cfg.record_format != format
        || cfg.record_fps != fps
        || cfg.record_system_audio != state.system_audio_enabled
        || cfg.record_mic_audio != state.mic_audio_enabled
        || cfg.record_show_input_hud != state.show_input_hud
    {
        cfg.record_delay_secs = delay_secs;
        cfg.record_format = format.to_string();
        cfg.record_fps = fps;
        cfg.record_system_audio = state.system_audio_enabled;
        cfg.record_mic_audio = state.mic_audio_enabled;
        cfg.record_show_input_hud = state.show_input_hud;
        dirty = true;
    }
    if let Some(prefs) = annot_prefs {
        if cfg.annotation != prefs {
            cfg.annotation = prefs;
            dirty = true;
        }
    }
    if dirty {
        let _ = cfg.save();
    }
}

fn sync_bar(state: &RecordSessionState) {
    crate::settings_ui::show_record_bar(state.snapshot(None));
}

fn close_active_record() {
    crate::countdown::hide();
    // 先释放活跃会话并销毁实时标注浮窗，再隐藏录屏控制条，避免隐藏控制条时将焦点切到待销毁的标注浮窗。
    let old = ACTIVE_RECORD.with(|slot| slot.borrow_mut().take());
    if let Some(state) = old {
        if let Some(prefs) = state.annot_overlay.export_prefs() {
            let mut cfg = crate::config::AppConfig::load();
            if cfg.annotation != prefs {
                cfg.annotation = prefs;
                let _ = cfg.save();
            }
        }
        state.hud_timer.stop();
        state.tick_timer.stop();
        state.esc_fallback_timer.stop();
        drop(state);
        crate::settings_ui::hide_record_bar();
        crate::memory::reclaim_after_transient_close();
    } else {
        crate::settings_ui::hide_record_bar();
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
    let burn_annot = state.annot_overlay.should_burn_into_frames();
    let format = RecordFormat::ALL[state.format_idx];
    let audio = if format == RecordFormat::Gif {
        rustpin_recorder::AudioSource::None
    } else {
        audio_source_from_flags(state.system_audio_enabled, state.mic_audio_enabled)
    };
    let worker = RecorderWorker::spawn(WorkerParams {
        rect: state.rect,
        fps: FPS_PRESETS[state.fps_idx],
        delay_secs: DELAY_PRESETS[state.delay_idx],
        format,
        audio,
        scale: state.scale,
        burn_hud,
        burn_annot,
        hud: Arc::clone(&state.hud_shared),
        glyphs: Arc::clone(&state.hud_glyphs),
        annotations: Arc::clone(&state.annot_burn_bus),
    });

    state.worker = Some(worker);
    state.phase = RecordPhase::Recording;
    state.elapsed_secs = 0;
    state.frame.set_color(DANGER);
    if state.was_annotating_before_countdown {
        state.was_annotating_before_countdown = false;
        state.annot_overlay.set_interactive(true);
    }
    state.tick_timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(1),
        on_tick_timer,
    );
    sync_bar(state);
}

/// 由主线程 `WM_HOTKEY` 转发，处理录屏会话内的全局 Esc。
/// 若当前正处于实时标注绘制态，优先退出标注恢复穿透，避免误取消正在进行的录制。
pub fn handle_esc_hotkey() {
    let exited_annot = ACTIVE_RECORD.with(|slot| {
        let mut borrow = slot.borrow_mut();
        let Some(state) = borrow.as_mut() else {
            return false;
        };
        if state.annot_overlay.is_interactive() {
            state.annot_overlay.set_interactive(false);
            sync_bar(state);
            true
        } else {
            false
        }
    });
    if exited_annot {
        return;
    }
    if is_active() {
        close_active_record();
    }
}

fn register_record_session_hotkeys(owner: WindowHandle) -> Vec<HotKeyRegistration> {
    let sc = crate::config::current_system_shortcuts();
    let specs: [(i32, &str); 6] = [
        (HOTKEY_REC_TOGGLE_ID, &sc.rec_toggle),
        (HOTKEY_REC_PAUSE_ID, &sc.rec_pause),
        (HOTKEY_REC_SYS_AUDIO_ID, &sc.rec_system_audio),
        (HOTKEY_REC_MIC_AUDIO_ID, &sc.rec_mic_audio),
        (HOTKEY_REC_ANNOTATE_ID, &sc.rec_annotate),
        (HOTKEY_REC_HUD_ID, &sc.rec_hud),
    ];
    let mut regs = Vec::new();
    for (id, spec) in specs {
        if let Ok(Some(reg)) = HotKeyRegistration::register_optional(owner, id, spec) {
            regs.push(reg);
        }
    }
    regs
}

/// 当用户在录屏期间修改了系统录屏快捷键时，即时热重载会话级热键绑定。
pub fn rebind_session_hotkeys(owner: WindowHandle) {
    ACTIVE_RECORD.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            state.session_hotkeys.clear();
            state.session_hotkeys = register_record_session_hotkeys(owner);
        }
    });
}

/// 处理录屏会话期临时全局热键（开始/停止、暂停/继续、系统声音、麦克风、实时标注、键鼠提示）。
pub fn handle_session_hotkey(id: i32) -> bool {
    let kind = match id {
        HOTKEY_REC_TOGGLE_ID => "record",
        HOTKEY_REC_PAUSE_ID => "pause",
        HOTKEY_REC_SYS_AUDIO_ID => "audio_system",
        HOTKEY_REC_MIC_AUDIO_ID => "audio_mic",
        HOTKEY_REC_ANNOTATE_ID => "annotate",
        HOTKEY_REC_HUD_ID => "hud",
        _ => return false,
    };
    handle_bar_button(kind, 0.0);
    true
}

/// 处理来自 Slint 录屏工具栏与实时标注层的交互事件（由主控制器消息总线转发）。
pub(crate) fn handle_bar_event(event: RecordBarEvent) {
    match event {
        RecordBarEvent::Escape => handle_esc_hotkey(),
        RecordBarEvent::AnnotationExited => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if state.annot_overlay.is_interactive() {
                        state.annot_overlay.set_interactive(false);
                    }
                    sync_bar(state);
                }
            });
        }
        RecordBarEvent::AnnotationStateChanged => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow().as_ref() {
                    sync_bar(state);
                }
            });
        }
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
                if let Some(state) = slot.borrow_mut().as_mut() {
                    state.hud_shared.set_excluded_rects(bar, popup);
                    state.annot_overlay.set_bar_rect(bar);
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
                        }
                        save_record_prefs(state);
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
        "delay" => toggle_popup(RecordPopupKind::Delay, anchor_x),
        "format" => toggle_popup(RecordPopupKind::Format, anchor_x),
        "fps" => toggle_popup(RecordPopupKind::Fps, anchor_x),
        "audio_system" => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if state.phase == RecordPhase::Idle
                        && RecordFormat::ALL[state.format_idx] == RecordFormat::Mp4
                    {
                        state.active_popup = None;
                        state.system_audio_enabled = !state.system_audio_enabled;
                        save_record_prefs(state);
                        sync_bar(state);
                    }
                }
            });
        }
        "audio_mic" => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if state.phase == RecordPhase::Idle
                        && RecordFormat::ALL[state.format_idx] == RecordFormat::Mp4
                    {
                        state.active_popup = None;
                        state.mic_audio_enabled = !state.mic_audio_enabled;
                        save_record_prefs(state);
                        sync_bar(state);
                    }
                }
            });
        }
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
                    save_record_prefs(state);
                    sync_bar(state);
                }
            });
        }
        "annotate" => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !matches!(state.phase, RecordPhase::Countdown(_)) {
                        state.active_popup = None;
                        let next = !state.annot_overlay.is_interactive();
                        state.annot_overlay.set_interactive(next);
                        sync_bar(state);
                    }
                }
            });
        }
        "tool_pointer" => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !matches!(state.phase, RecordPhase::Countdown(_)) {
                        state.active_popup = None;
                        state.annot_overlay.set_interactive(false);
                        sync_bar(state);
                    }
                }
            });
        }
        "tool_pen" | "tool_shape" | "tool_arrow" | "tool_polyline" | "tool_text" | "tool_step"
        | "tool_mosaic" | "tool_eraser" => {
            let tool = match kind {
                "tool_shape" => ToolKind::Shape,
                "tool_arrow" => ToolKind::Arrow,
                "tool_polyline" => ToolKind::Polyline,
                "tool_text" => ToolKind::Text,
                "tool_step" => ToolKind::Step,
                "tool_mosaic" => ToolKind::Mosaic,
                "tool_eraser" => ToolKind::Eraser,
                _ => ToolKind::Pen,
            };
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !matches!(state.phase, RecordPhase::Countdown(_)) {
                        state.active_popup = None;
                        if state.annot_overlay.is_interactive()
                            && state.annot_overlay.active_tool() == tool
                        {
                            // 再次点击当前已激活的绘图工具时便捷切换样式条展开/收起
                            let next_open = !state.annot_overlay.is_style_bar_open();
                            state.annot_overlay.set_style_bar_open(next_open);
                        } else {
                            state.annot_overlay.select_tool(tool);
                        }
                        sync_bar(state);
                    }
                }
            });
        }
        "toggle_style_bar" => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !matches!(state.phase, RecordPhase::Countdown(_)) {
                        state.active_popup = None;
                        let next_open = if !state.annot_overlay.is_interactive() {
                            true
                        } else {
                            !state.annot_overlay.is_style_bar_open()
                        };
                        state.annot_overlay.set_style_bar_open(next_open);
                        sync_bar(state);
                    }
                }
            });
        }
        "annot_undo" => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !matches!(state.phase, RecordPhase::Countdown(_)) {
                        state.annot_overlay.undo();
                        sync_bar(state);
                    }
                }
            });
        }
        "annot_clear" => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    if !matches!(state.phase, RecordPhase::Countdown(_)) {
                        state.annot_overlay.clear();
                        sync_bar(state);
                    }
                }
            });
        }
        "record" => stop_or_toggle_record(false),
        "stop_save_as" => stop_or_toggle_record(true),
        "pause" => {
            ACTIVE_RECORD.with(|slot| {
                if let Some(state) = slot.borrow_mut().as_mut() {
                    match state.phase {
                        RecordPhase::Recording => {
                            state.phase = RecordPhase::Paused;
                            if let Some(w) = &state.worker {
                                w.set_paused(true);
                            }
                            state.frame.set_color(crate::theme::accent());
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

fn stop_or_toggle_record(save_as: bool) {
    let mut stopping_worker: Option<RecorderWorker> = None;
    let mut pending_countdown: Option<(u32, PhysicalPoint)> = None;
    ACTIVE_RECORD.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            state.active_popup = None;
            match state.phase {
                RecordPhase::Idle if !save_as => {
                    save_record_prefs(state);
                    let delay = DELAY_PRESETS[state.delay_idx];
                    if delay == 0 {
                        begin_recording_now(state);
                    } else {
                        state.was_annotating_before_countdown =
                            state.annot_overlay.is_interactive();
                        if state.was_annotating_before_countdown {
                            state.annot_overlay.set_interactive(false);
                        }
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
                RecordPhase::Countdown(_) if !save_as => {
                    state.tick_timer.stop();
                    state.phase = RecordPhase::Idle;
                    if state.was_annotating_before_countdown {
                        state.was_annotating_before_countdown = false;
                        state.annot_overlay.set_interactive(true);
                    }
                    sync_bar(state);
                }
                RecordPhase::Recording | RecordPhase::Paused => {
                    save_record_prefs(state);
                    stopping_worker = state.worker.take();
                }
                _ => {}
            }
        }
    });
    if let Some((remaining, center)) = pending_countdown {
        crate::countdown::show(remaining, center);
    }
    if let Some(worker) = stopping_worker {
        close_active_record();
        let label = if save_as {
            "正在封装录屏，随后选择保存位置…"
        } else {
            "正在保存…"
        };
        crate::toast::show_pill_loading_ms(label.into(), 15_000);
        if save_as {
            worker.stop_and_save_as();
        } else {
            worker.stop_and_save();
        }
    }
}

fn toggle_popup(kind: RecordPopupKind, anchor_x: f32) {
    ACTIVE_RECORD.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            if state.phase == RecordPhase::Idle {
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
    let should_handle = ACTIVE_RECORD.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .is_some_and(|state| state.esc_guard.poll_fallback_pressed())
    });
    if should_handle {
        handle_esc_hotkey();
    }
}

fn on_hud_timer() {
    ACTIVE_RECORD.with(|slot| {
        if let Some(state) = slot.borrow_mut().as_mut() {
            if let Some(overlay) = state.hud_overlay.as_mut() {
                if state.hud_shared.has_active() {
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
