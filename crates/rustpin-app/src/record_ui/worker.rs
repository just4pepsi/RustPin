//! 后台区域录屏采集与编码线程模块。
//!
//! 职责边界：
//! - 在独立后台线程中持有可复用 [`GdiRegionCapturer`]（含真实硬件光标合成）与编码器，
//!   消除 UI 线程阻塞、每帧 GDI 句柄重建与 240 MB/s 堆内存抖动；
//! - 使用稳定帧间隔节拍器驱动 15/24/30/60 FPS 采样，暂停/恢复无缝续接时间戳；
//! - 停止录制后在后台完成 MP4 尾帧封装或 GIF LZW 写入，通过 `WM_RECORD_FINISHED`
//!   异步通知主控制器弹出非阻塞完成卡片。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustpin_capture::gdi::GdiRegionCapturer;
use rustpin_core::{CapturedFrame, PhysicalRect};
use rustpin_platform::local_datetime_stamp;
use rustpin_recorder::{AudioSource, GifRecorder, Mp4Recorder, RecordConfig, RecordFormat};
use tracing::{error, info};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_USER};

use crate::config::AppConfig;

use super::hud_render::{draw_hud_onto_frame, HudGlyphCache};
use super::hud_state::InputHudShared;

pub const WM_RECORD_FINISHED: u32 = WM_USER + 206;

/// 录屏落盘完成后的主线程通知载荷（由 `WM_RECORD_FINISHED` 接收并释放）。
pub struct RecordFinishNotice {
    pub title: String,
    pub subtitle: String,
    pub saved_path: Option<PathBuf>,
}

pub(super) struct WorkerParams {
    pub(super) rect: PhysicalRect,
    pub(super) fps: u32,
    pub(super) delay_secs: u32,
    pub(super) format: RecordFormat,
    pub(super) audio: AudioSource,
    pub(super) scale: f32,
    pub(super) burn_hud: bool,
    pub(super) hud: Arc<InputHudShared>,
    pub(super) glyphs: Arc<HudGlyphCache>,
    pub(super) controller_hwnd: isize,
}

enum ActiveEncoder {
    Mp4 {
        recorder: Mp4Recorder,
        path: PathBuf,
    },
    Gif {
        recorder: GifRecorder,
        path: PathBuf,
    },
}

impl ActiveEncoder {
    fn frame_count(&self) -> usize {
        match self {
            Self::Mp4 { recorder, .. } => recorder.frame_count(),
            Self::Gif { recorder, .. } => recorder.frame_count(),
        }
    }

    fn set_paused(&self, paused: bool) {
        if let Self::Mp4 { recorder, .. } = self {
            recorder.set_paused(paused);
        }
    }

    fn push_frame(&mut self, frame: &CapturedFrame, delay_ms: u32) {
        match self {
            Self::Mp4 { recorder, .. } => {
                if let Err(err) = recorder.push_frame(frame, delay_ms) {
                    error!("MP4 push_frame error: {err}");
                }
            }
            Self::Gif { recorder, .. } => {
                recorder.push_frame(frame, delay_ms);
            }
        }
    }
}

/// 后台录屏线程控制句柄。
pub(super) struct RecorderWorker {
    stop: Arc<AtomicBool>,
    save_on_stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl RecorderWorker {
    pub(super) fn spawn(params: WorkerParams) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let save_on_stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));

        let stop_t = Arc::clone(&stop);
        let save_t = Arc::clone(&save_on_stop);
        let paused_t = Arc::clone(&paused);

        let join = thread::Builder::new()
            .name("rustpin-recorder".into())
            .spawn(move || run_worker_loop(params, stop_t, save_t, paused_t))
            .ok();

        Self {
            stop,
            save_on_stop,
            paused,
            join,
        }
    }

    pub(super) fn set_paused(&self, is_paused: bool) {
        self.paused.store(is_paused, Ordering::Release);
    }

    /// 请求停止并在后台保存成品；立刻返回不阻塞 UI，保存完成后由 `WM_RECORD_FINISHED` 通知主线程。
    pub(super) fn stop_and_save(mut self) {
        self.save_on_stop.store(true, Ordering::Release);
        self.stop.store(true, Ordering::Release);
        let _ = self.join.take();
    }
}

impl Drop for RecorderWorker {
    fn drop(&mut self) {
        // 默认（取消/Esc）不保存成品，直接通知后台线程退出并清理临时文件。
        self.stop.store(true, Ordering::Release);
        let _ = self.join.take();
    }
}

fn build_record_save_path(format: RecordFormat) -> PathBuf {
    let cfg = AppConfig::load();
    let prefix = if cfg.file_prefix.trim().is_empty() {
        "RustPin"
    } else {
        cfg.file_prefix.trim()
    };
    let stamp = if cfg.save_name_format == "timestamp" {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs().to_string())
            .unwrap_or_else(|_| "0".into())
    } else {
        local_datetime_stamp()
    };
    let filename = format!("{prefix}_Record_{stamp}.{}", format.extension());

    let configured_dir = PathBuf::from(&cfg.save_dir);
    if !cfg.save_dir.trim().is_empty() && std::fs::create_dir_all(&configured_dir).is_ok() {
        return configured_dir.join(filename);
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let pics = PathBuf::from(&profile).join("Pictures");
        if pics.is_dir() {
            return pics.join(filename);
        }
        return PathBuf::from(profile).join(filename);
    }
    PathBuf::from(filename)
}

fn run_worker_loop(
    params: WorkerParams,
    stop: Arc<AtomicBool>,
    save_on_stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
) {
    let mut capturer = match GdiRegionCapturer::new(params.rect) {
        Ok(c) => c,
        Err(err) => {
            error!("failed to create GDI region capturer: {err}");
            post_notice(
                params.controller_hwnd,
                RecordFinishNotice {
                    title: "录屏初始化失败".into(),
                    subtitle: format!("{err}"),
                    saved_path: None,
                },
            );
            return;
        }
    };

    let mut encoder = match params.format {
        RecordFormat::Mp4 => {
            let path = build_record_save_path(RecordFormat::Mp4);
            match Mp4Recorder::create(
                &path,
                params.rect.width,
                params.rect.height,
                params.fps,
                params.audio,
            ) {
                Ok(recorder) => ActiveEncoder::Mp4 { recorder, path },
                Err(err) => {
                    error!("MP4 recorder init failed, falling back to GIF: {err}");
                    let gif_fps = params.fps.min(24);
                    let config = RecordConfig {
                        fps: gif_fps,
                        delay_secs: params.delay_secs,
                        max_frames: (gif_fps as usize) * 60,
                    };
                    ActiveEncoder::Gif {
                        recorder: GifRecorder::new(params.rect.width, params.rect.height, config),
                        path: build_record_save_path(RecordFormat::Gif),
                    }
                }
            }
        }
        RecordFormat::Gif => {
            let config = RecordConfig {
                fps: params.fps,
                delay_secs: params.delay_secs,
                max_frames: (params.fps as usize) * 60,
            };
            ActiveEncoder::Gif {
                recorder: GifRecorder::new(params.rect.width, params.rect.height, config),
                path: build_record_save_path(RecordFormat::Gif),
            }
        }
    };

    let frame_interval = Duration::from_secs_f64(1.0 / params.fps.clamp(5, 60) as f64);
    let mut frame = CapturedFrame {
        bounds: params.rect,
        bgra: vec![0u8; (params.rect.width as usize) * (params.rect.height as usize) * 4],
    };
    let mut was_paused = false;
    let mut last_frame_at: Option<Instant> = None;
    let mut next_deadline = Instant::now();

    while !stop.load(Ordering::Acquire) {
        let now_paused = paused.load(Ordering::Acquire);
        if now_paused != was_paused {
            encoder.set_paused(now_paused);
            was_paused = now_paused;
            if !now_paused {
                let now = Instant::now();
                last_frame_at = Some(now);
                next_deadline = now;
            }
        }

        if now_paused {
            thread::sleep(Duration::from_millis(20));
            continue;
        }

        let now = Instant::now();
        if now < next_deadline {
            let remain = next_deadline - now;
            thread::sleep(remain.min(Duration::from_millis(12)));
            continue;
        }

        if capturer.capture_into(&mut frame, true).is_ok() {
            let captured_at = Instant::now();
            let delay_ms = last_frame_at
                .map(|t| captured_at.saturating_duration_since(t).as_millis() as u32)
                .unwrap_or((1000 / params.fps.max(1)).max(16));
            last_frame_at = Some(captured_at);

            if params.burn_hud && params.hud.is_enabled() {
                let snap = params.hud.snapshot(captured_at);
                draw_hud_onto_frame(&mut frame, &snap, &params.glyphs, params.scale, captured_at);
            }
            encoder.push_frame(&frame, delay_ms);
        }

        next_deadline += frame_interval;
        let after = Instant::now();
        if next_deadline + frame_interval < after {
            // 若编码偶发滞后超过 1 帧，丢弃追赶债务防止后续连续爆帧
            next_deadline = after;
        }
    }

    finalize_encoder(
        encoder,
        save_on_stop.load(Ordering::Acquire),
        params.controller_hwnd,
    );
}

fn finalize_encoder(encoder: ActiveEncoder, should_save: bool, controller_hwnd: isize) {
    let frames = encoder.frame_count();
    if !should_save || frames == 0 {
        if let ActiveEncoder::Mp4 { recorder, path } = encoder {
            drop(recorder);
            let _ = std::fs::remove_file(path);
        }
        return;
    }

    match encoder {
        ActiveEncoder::Mp4 { recorder, path } => {
            let has_audio = recorder.has_audio();
            match recorder.finish() {
                Ok(()) => {
                    info!(?path, frames, has_audio, "saved MP4 recording");
                    let audio_hint = if has_audio { "（含音频）" } else { "" };
                    let file_name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string());
                    post_notice(
                        controller_hwnd,
                        RecordFinishNotice {
                            title: format!("MP4 录屏已保存{audio_hint}"),
                            subtitle: format!("共 {frames} 帧 · 点击查看 {file_name}"),
                            saved_path: Some(path),
                        },
                    );
                }
                Err(err) => {
                    error!("failed to finalize MP4: {err}");
                    post_notice(
                        controller_hwnd,
                        RecordFinishNotice {
                            title: "MP4 录屏保存失败".into(),
                            subtitle: format!("{err}"),
                            saved_path: None,
                        },
                    );
                }
            }
        }
        ActiveEncoder::Gif { recorder, path } => match recorder.save_gif(&path) {
            Ok(()) => {
                info!(?path, frames, "saved GIF recording");
                let file_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                post_notice(
                    controller_hwnd,
                    RecordFinishNotice {
                        title: "GIF 录屏已保存".into(),
                        subtitle: format!("共 {frames} 帧 · 点击查看 {file_name}"),
                        saved_path: Some(path),
                    },
                );
            }
            Err(err) => {
                error!("failed to save GIF: {err}");
                post_notice(
                    controller_hwnd,
                    RecordFinishNotice {
                        title: "GIF 录屏保存失败".into(),
                        subtitle: format!("{err}"),
                        saved_path: None,
                    },
                );
            }
        },
    }
}

fn post_notice(controller_hwnd: isize, notice: RecordFinishNotice) {
    if controller_hwnd == 0 {
        return;
    }
    let payload = Box::into_raw(Box::new(notice));
    unsafe {
        let _ = PostMessageW(
            HWND(controller_hwnd as *mut _),
            WM_RECORD_FINISHED,
            WPARAM(0),
            LPARAM(payload as isize),
        );
    }
}
