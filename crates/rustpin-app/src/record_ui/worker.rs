//! 后台区域录屏采集与编码线程模块。
//!
//! 职责边界：
//! - 在独立后台线程中持有可复用 [`RecordingCapturer`]（Windows 优先 DXGI Desktop Duplication，
//!   不可用或设备丢失时回落常驻 DIB GDI）与编码器，消除 UI 线程阻塞、每帧句柄重建与 DWM 卡顿；
//! - 使用 Windows 高精度等待计时器驱动 15/24/30/60 FPS 节拍，静止桌面自动跳过冗余编码，
//!   同时在键鼠 HUD 动画或实时标注变更时零阻塞复用洁净底图刷新前景；
//! - 停止录制后在后台完成 MP4 尾帧封装或 GIF LZW 写入，通过 `ControllerMsg::RecordFinished`
//!   异步通知主控制器弹出完成卡片或「另存为」系统对话框。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::canvas::AnnotationCanvas;
use crate::config::AppConfig;
use crate::controller_bus::{self, ControllerMsg};
use rustpin_capture::RecordingCapturer;
use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect};
use rustpin_platform::local_datetime_stamp;
use rustpin_recorder::{AudioSource, GifRecorder, Mp4Recorder, RecordConfig, RecordFormat};
use tracing::{error, info, warn};

use super::hud_render::{draw_hud_onto_frame, HudGlyphCache};
use super::hud_state::InputHudShared;

/// GIF 没有帧间压缩，采集/编码帧率上限（体积约束）。
const GIF_MAX_FPS: u32 = 15;

/// 跨 UI 线程与后台编码线程共享的录屏实时标注快照总线（空闲时仅单次原子读，零锁竞争）。
pub(super) struct AnnotationBurnBus {
    revision: AtomicU64,
    canvas: Mutex<AnnotationCanvas>,
}

impl AnnotationBurnBus {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            revision: AtomicU64::new(0),
            canvas: Mutex::new(AnnotationCanvas::default()),
        })
    }

    pub(super) fn update(&self, canvas: &AnnotationCanvas) {
        if let Ok(mut guard) = self.canvas.lock() {
            *guard = canvas.clone_renderables();
            self.revision.fetch_add(1, Ordering::Release);
        }
    }

    pub(super) fn clear(&self) {
        if let Ok(mut guard) = self.canvas.lock() {
            if guard.has_renderables() {
                guard.clear_annotations();
                self.revision.fetch_add(1, Ordering::Release);
            }
        }
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    fn sync_into(&self, local: &mut AnnotationCanvas, local_rev: &mut u64) {
        let rev = self.revision();
        if rev != *local_rev {
            if let Ok(guard) = self.canvas.lock() {
                *local = guard.clone_renderables();
                *local_rev = rev;
            }
        }
    }
}

/// 录屏落盘完成后的主线程通知载荷。
#[derive(Default)]
pub struct RecordFinishNotice {
    pub title: String,
    pub subtitle: String,
    pub saved_path: Option<PathBuf>,
    /// 是否在落盘完成后弹出系统「另存为」对话框让用户修改保存路径。
    pub prompt_save_as: bool,
    /// 成片时长（毫秒，按采集 pts 累计，不含暂停段）。
    pub duration_ms: u64,
    /// 成片字节数。
    pub bytes: u64,
    /// 实际写入的帧数。
    pub frames: u32,
    /// 因编码落后于采集而被丢弃的帧数。
    pub dropped: u32,
    /// 首帧缩略图（BGRA，`width x height`），供完成卡片直接显示。
    pub thumbnail: Option<(u32, u32, Vec<u8>)>,
}

pub(super) struct WorkerParams {
    pub(super) rect: PhysicalRect,
    pub(super) fps: u32,
    pub(super) delay_secs: u32,
    pub(super) format: RecordFormat,
    pub(super) audio: AudioSource,
    pub(super) scale: f32,
    pub(super) burn_hud: bool,
    pub(super) burn_annot: bool,
    pub(super) hud: Arc<InputHudShared>,
    pub(super) glyphs: Arc<HudGlyphCache>,
    pub(super) annotations: Arc<AnnotationBurnBus>,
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
    save_as_on_stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl RecorderWorker {
    pub(super) fn spawn(params: WorkerParams) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let save_on_stop = Arc::new(AtomicBool::new(false));
        let save_as_on_stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));

        let stop_t = Arc::clone(&stop);
        let save_t = Arc::clone(&save_on_stop);
        let save_as_t = Arc::clone(&save_as_on_stop);
        let paused_t = Arc::clone(&paused);

        let join = thread::Builder::new()
            .name("rustpin-recorder".into())
            .spawn(move || run_worker_loop(params, stop_t, save_t, save_as_t, paused_t))
            .ok();

        Self {
            stop,
            save_on_stop,
            save_as_on_stop,
            paused,
            join,
        }
    }

    pub(super) fn set_paused(&self, is_paused: bool) {
        self.paused.store(is_paused, Ordering::Release);
    }

    /// 请求停止并在后台保存成品到默认目录；立刻返回不阻塞 UI。
    pub(super) fn stop_and_save(mut self) {
        self.save_as_on_stop.store(false, Ordering::Release);
        self.save_on_stop.store(true, Ordering::Release);
        self.stop.store(true, Ordering::Release);
        let _ = self.join.take();
    }

    /// 请求停止、后台完成封装后通知主线程弹出「另存为」保存对话框。
    pub(super) fn stop_and_save_as(mut self) {
        self.save_as_on_stop.store(true, Ordering::Release);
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

pub(crate) fn record_output_dir(cfg: &AppConfig) -> PathBuf {
    let custom = cfg.save_dir.trim();
    if !custom.is_empty() {
        return PathBuf::from(custom);
    }
    AppConfig::pictures_dir()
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

    let preferred_dir = record_output_dir(&cfg);
    if std::fs::create_dir_all(&preferred_dir).is_ok() {
        return preferred_dir.join(filename);
    }
    let pictures_dir = AppConfig::pictures_dir();
    if std::fs::create_dir_all(&pictures_dir).is_ok() {
        return pictures_dir.join(filename);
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

/// 采集线程投递给编码线程的一帧。`bgra` 的所有权随 job 转移，编码完成后归还采集线程复用，
/// 避免每帧再复制一份 8–33 MB 的像素缓冲。
struct CaptureJob {
    bgra: Vec<u8>,
    captured_at: Instant,
    pts_ms: u32,
}

/// 帧队列容量。1080p 单帧 8.3 MB，4 帧常驻约 33 MB，上限固定以免无界堆积。
const FRAME_QUEUE_CAPACITY: usize = 4;

/// 编码线程所需参数。编码器（含 Media Foundation COM 接口）必须在创建它的线程内使用，
/// 因此这里整体 move 进编码线程。
struct EncodeParams {
    rect: PhysicalRect,
    fps: u32,
    delay_secs: u32,
    format: RecordFormat,
    audio: AudioSource,
    scale: f32,
    burn_hud: bool,
    burn_annot: bool,
    hud: Arc<InputHudShared>,
    glyphs: Arc<HudGlyphCache>,
    annotations: Arc<AnnotationBurnBus>,
}

fn build_encoder(params: &EncodeParams) -> ActiveEncoder {
    match params.format {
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
                    let gif_fps = params.fps.min(GIF_MAX_FPS);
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
    }
}

/// 编码线程：消费采集线程投递的帧，完成实时标注/马赛克与键鼠 HUD 烧录、色彩转换与封装。
///
/// 停顿只影响本线程，不会拖慢采集节奏；队列满时采集侧丢帧并计数（见 `run_worker_loop`）。
#[allow(clippy::too_many_arguments)]
fn run_encode_loop(
    params: EncodeParams,
    job_rx: Receiver<CaptureJob>,
    free_tx: Sender<Vec<u8>>,
    ready_tx: Sender<()>,
    save_on_stop: Arc<AtomicBool>,
    save_as_on_stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    dropped: Arc<AtomicU32>,
) {
    let mut encoder = build_encoder(&params);
    let _ = ready_tx.send(());

    let mut last_pts = 0u32;
    let mut frames = 0u32;
    let mut thumbnail: Option<(u32, u32, Vec<u8>)> = None;
    let mut was_paused = paused.load(Ordering::Acquire);
    let mut local_annot = AnnotationCanvas::default();
    let mut local_annot_rev = u64::MAX;
    let origin = PhysicalPoint::new(params.rect.x, params.rect.y);
    encoder.set_paused(was_paused);

    loop {
        let now_paused = paused.load(Ordering::Acquire);
        if now_paused != was_paused {
            encoder.set_paused(now_paused);
            was_paused = now_paused;
        }

        match job_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(job) => {
                let duration_ms = job.pts_ms.saturating_sub(last_pts).max(10);
                last_pts = job.pts_ms;
                let mut frame = CapturedFrame {
                    bounds: params.rect,
                    bgra: job.bgra,
                };
                if params.burn_annot {
                    params
                        .annotations
                        .sync_into(&mut local_annot, &mut local_annot_rev);
                    if local_annot.has_renderables() {
                        let w = frame.width() as usize;
                        let h = frame.height() as usize;
                        local_annot.render_onto(
                            &mut frame.bgra,
                            w,
                            h,
                            origin,
                            Some(params.rect),
                            Some(origin),
                        );
                    }
                }
                if params.burn_hud && params.hud.has_active() {
                    let snap = params.hud.snapshot(job.captured_at);
                    draw_hud_onto_frame(
                        &mut frame,
                        &snap,
                        &params.glyphs,
                        params.scale,
                        job.captured_at,
                    );
                }
                if thumbnail.is_none() {
                    thumbnail = Some((
                        THUMB_W,
                        THUMB_H,
                        downscale_bgra(
                            &frame.bgra,
                            frame.width(),
                            frame.height(),
                            THUMB_W,
                            THUMB_H,
                        ),
                    ));
                }
                encoder.push_frame(&frame, duration_ms);
                frames += 1;
                // 归还像素缓冲给采集线程复用；接收端已关闭说明录制结束，忽略即可。
                let _ = free_tx.send(frame.bgra);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    warn!(frames, "encoder thread drained");
    finalize_encoder(
        encoder,
        save_on_stop.load(Ordering::Acquire),
        save_as_on_stop.load(Ordering::Acquire),
        last_pts as u64,
        dropped.load(Ordering::Relaxed),
        thumbnail,
    );
}

/// 完成卡片缩略图尺寸（16:9），与卡片顶部的显示区域同比例。
const THUMB_W: u32 = 320;
const THUMB_H: u32 = 180;

/// 最近邻下采样首帧，生成卡片缩略图。只做一次，开销可忽略。
fn downscale_bgra(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let (sw, sh, dw, dh) = (sw as usize, sh as usize, dw as usize, dh as usize);
    let mut out = vec![0u8; dw * dh * 4];
    if sw == 0 || sh == 0 {
        return out;
    }
    for y in 0..dh {
        let sy = (y * sh / dh).min(sh - 1);
        for x in 0..dw {
            let sx = (x * sw / dw).min(sw - 1);
            let si = (sy * sw + sx) * 4;
            let di = (y * dw + x) * 4;
            if si + 4 <= src.len() {
                out[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
    }
    out
}

#[cfg(target_os = "windows")]
struct HighResWaitTimer {
    handle: Option<windows::Win32::Foundation::HANDLE>,
}

#[cfg(target_os = "windows")]
impl HighResWaitTimer {
    fn new() -> Self {
        use windows::Win32::System::Threading::{
            CreateWaitableTimerExW, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
        };
        const WAITABLE_TIMER_ACCESS: u32 = 0x0010_0002;
        let handle = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                WAITABLE_TIMER_ACCESS,
            )
            .ok()
        };
        Self { handle }
    }

    fn sleep(&self, dur: Duration) {
        use windows::Win32::System::Threading::{SetWaitableTimer, WaitForSingleObject, INFINITE};
        if dur.is_zero() {
            return;
        }
        if let Some(h) = self.handle {
            let ticks_100ns = -((dur.as_nanos() / 100) as i64).max(1_000);
            unsafe {
                if SetWaitableTimer(h, &ticks_100ns, 0, None, None, false).is_ok() {
                    let _ = WaitForSingleObject(h, INFINITE);
                    return;
                }
            }
        }
        thread::sleep(dur);
    }
}

#[cfg(target_os = "windows")]
impl Drop for HighResWaitTimer {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(h);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
struct HighResWaitTimer;

#[cfg(not(target_os = "windows"))]
impl HighResWaitTimer {
    fn new() -> Self {
        Self
    }

    fn sleep(&self, dur: Duration) {
        if !dur.is_zero() {
            thread::sleep(dur);
        }
    }
}

fn run_worker_loop(
    params: WorkerParams,
    stop: Arc<AtomicBool>,
    save_on_stop: Arc<AtomicBool>,
    save_as_on_stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
) {
    let mut capturer = match RecordingCapturer::new(params.rect) {
        Ok(c) => c,
        Err(err) => {
            error!("failed to create recording capturer: {err}");
            post_notice(RecordFinishNotice {
                title: "录屏初始化失败".into(),
                subtitle: format!("{err}"),
                saved_path: None,
                ..Default::default()
            });
            return;
        }
    };
    warn!(
        backend = capturer.backend(),
        outputs = capturer.output_count(),
        "recording capture backend selected"
    );

    let frame_bytes = params.rect.width as usize * params.rect.height as usize * 4;
    let (job_tx, job_rx) = mpsc::sync_channel::<CaptureJob>(FRAME_QUEUE_CAPACITY);
    let (free_tx, free_rx) = mpsc::channel::<Vec<u8>>();
    let (ready_tx, ready_rx) = mpsc::channel::<()>();

    let burn_hud = params.burn_hud;
    let burn_annot = params.burn_annot;
    let hud_ref = Arc::clone(&params.hud);
    let annot_ref = Arc::clone(&params.annotations);

    let encode_params = EncodeParams {
        rect: params.rect,
        fps: params.fps,
        delay_secs: params.delay_secs,
        format: params.format,
        audio: params.audio,
        scale: params.scale,
        burn_hud,
        burn_annot,
        hud: Arc::clone(&params.hud),
        glyphs: Arc::clone(&params.glyphs),
        annotations: Arc::clone(&params.annotations),
    };
    let dropped_frames = Arc::new(AtomicU32::new(0));
    let encoder_save = Arc::clone(&save_on_stop);
    let encoder_save_as = Arc::clone(&save_as_on_stop);
    let encoder_paused = Arc::clone(&paused);
    let encoder_dropped = Arc::clone(&dropped_frames);
    let encoder_thread = thread::Builder::new()
        .name("rustpin-encoder".into())
        .spawn(move || {
            run_encode_loop(
                encode_params,
                job_rx,
                free_tx,
                ready_tx,
                encoder_save,
                encoder_save_as,
                encoder_paused,
                encoder_dropped,
            );
        })
        .ok();

    // Media Foundation 初始化约百毫秒；先等编码器就绪，避免开头几帧撞进空队列后被丢弃。
    let _ = ready_rx.recv_timeout(Duration::from_secs(3));

    // GIF 没有帧间压缩：采集节拍按格式压上限，MP4 仍用用户选的帧率。
    let effective_fps = match params.format {
        RecordFormat::Gif => params.fps.clamp(5, GIF_MAX_FPS),
        RecordFormat::Mp4 => params.fps.clamp(5, 60),
    };
    let frame_interval = Duration::from_secs_f64(1.0 / effective_fps as f64);
    let wait_timer = HighResWaitTimer::new();
    let mut frame = CapturedFrame {
        bounds: params.rect,
        bgra: vec![0u8; frame_bytes],
    };
    let mut was_paused = false;
    let mut last_frame_at: Option<Instant> = None;
    let mut next_deadline = Instant::now();
    let mut stale_frames = 0u32;
    let mut sent_frames = 0u32;
    let mut pts_ms = 0u32;
    let mut last_annot_rev = annot_ref.revision();

    while !stop.load(Ordering::Acquire) {
        let now_paused = paused.load(Ordering::Acquire);
        if now_paused != was_paused {
            was_paused = now_paused;
            if !now_paused {
                let now = Instant::now();
                last_frame_at = Some(now);
                next_deadline = now;
            }
        }

        if now_paused {
            wait_timer.sleep(Duration::from_millis(20));
            continue;
        }

        let now = Instant::now();
        if now < next_deadline {
            let remain = next_deadline - now;
            wait_timer.sleep(remain.min(Duration::from_millis(12)));
            continue;
        }

        let annot_rev = annot_ref.revision();
        let annot_dirty = burn_annot && annot_rev != last_annot_rev;
        let hud_animating = burn_hud && hud_ref.has_active();

        let produced = match capturer.capture_into(&mut frame, true) {
            Ok(true) => true,
            Ok(false) => {
                if (annot_dirty || hud_animating) && capturer.copy_last_frame_into(&mut frame, true)
                {
                    true
                } else {
                    stale_frames += 1;
                    false
                }
            }
            Err(err) => {
                error!("capture failed: {err}");
                stale_frames += 1;
                false
            }
        };

        if produced {
            last_annot_rev = annot_rev;
            let captured_at = Instant::now();
            // 时间戳只在真正产出帧时推进；静默期时长由下一帧的 duration 覆盖，
            // 避免成片在静止段被压缩成等长的假帧。
            let delay_ms = last_frame_at
                .map(|t| captured_at.saturating_duration_since(t).as_millis() as u32)
                .unwrap_or((1000 / effective_fps.max(1)).max(16));
            last_frame_at = Some(captured_at);
            pts_ms = pts_ms.saturating_add(delay_ms);

            let bgra = std::mem::take(&mut frame.bgra);
            let job = CaptureJob {
                bgra,
                captured_at,
                pts_ms,
            };
            match job_tx.try_send(job) {
                Ok(()) => sent_frames += 1,
                Err(TrySendError::Full(job)) => {
                    // 编码落后于采集：丢弃当前帧并计数，绝不阻塞采集线程。
                    dropped_frames.fetch_add(1, Ordering::Relaxed);
                    frame.bgra = job.bgra;
                }
                Err(TrySendError::Disconnected(_)) => break,
            }
            if frame.bgra.is_empty() {
                frame.bgra = free_rx
                    .try_recv()
                    .unwrap_or_else(|_| vec![0u8; frame_bytes]);
            }
        }

        next_deadline += frame_interval;
        let after = Instant::now();
        if next_deadline + frame_interval < after {
            // 若采集偶发滞后超过 1 帧，丢弃追赶债务防止后续连续爆帧
            next_deadline = after;
        }
    }

    drop(job_tx);
    info!(
        sent = sent_frames,
        dropped = dropped_frames.load(Ordering::Relaxed),
        stale = stale_frames,
        backend = capturer.backend(),
        "recording capture loop stopped"
    );
    if let Some(handle) = encoder_thread {
        let _ = handle.join();
    }
}

fn finalize_encoder(
    encoder: ActiveEncoder,
    should_save: bool,
    prompt_save_as: bool,
    duration_ms: u64,
    dropped: u32,
    thumbnail: Option<(u32, u32, Vec<u8>)>,
) {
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
                    warn!(?path, frames, has_audio, "saved MP4 recording");
                    let audio_hint = if has_audio { "（含音频）" } else { "" };
                    let file_name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string());
                    let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    post_notice(RecordFinishNotice {
                        title: format!("MP4 录屏已保存{audio_hint}"),
                        subtitle: format!("共 {frames} 帧 · 点击查看 {file_name}"),
                        saved_path: Some(path),
                        prompt_save_as,
                        duration_ms,
                        bytes,
                        frames: frames as u32,
                        dropped,
                        thumbnail,
                    });
                }
                Err(err) => {
                    error!("failed to finalize MP4: {err}");
                    post_notice(RecordFinishNotice {
                        title: "MP4 录屏保存失败".into(),
                        subtitle: format!("{err}"),
                        saved_path: None,
                        ..Default::default()
                    });
                }
            }
        }
        ActiveEncoder::Gif { recorder, path } => match recorder.save_gif(&path) {
            Ok(()) => {
                warn!(?path, frames, "saved GIF recording");
                let file_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                post_notice(RecordFinishNotice {
                    title: "GIF 录屏已保存".into(),
                    subtitle: format!("共 {frames} 帧 · 点击查看 {file_name}"),
                    saved_path: Some(path),
                    prompt_save_as,
                    duration_ms,
                    bytes,
                    frames: frames as u32,
                    dropped,
                    thumbnail,
                });
            }
            Err(err) => {
                error!("failed to save GIF: {err}");
                post_notice(RecordFinishNotice {
                    title: "GIF 录屏保存失败".into(),
                    subtitle: format!("{err}"),
                    saved_path: None,
                    ..Default::default()
                });
            }
        },
    }
}

fn post_notice(notice: RecordFinishNotice) {
    controller_bus::send(ControllerMsg::RecordFinished(Box::new(notice)));
}
