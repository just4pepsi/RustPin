//! 桌面悬浮贴图窗口模块（状态管理、历史归档与卡片渲染）。

mod render;
#[cfg(test)]
mod tests;

pub(crate) use render::{
    flip_frame_horizontal, flip_frame_vertical, rotate_frame_ccw, rotate_frame_cw,
};
use render::{parse_hex_color, render_color_card, render_text_card};

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect, Rgba};
use rustpin_platform::{
    pick_save_png_path, read_clipboard_content, write_image_to_clipboard, write_text_to_clipboard,
    ClipboardContent, PlatformError, WindowHandle,
};
use tracing::{error, info};

use crate::controller_bus::{self, ControllerMsg};

const MAX_HISTORY: usize = 16;
const THUMBNAIL_MAX_PX: i32 = 84;
pub(crate) const MIN_PIN_OPACITY: u8 = 20;
pub(crate) const MAX_PIN_OPACITY: u8 = 100;
pub(crate) const PIN_OPACITY_STEP: u8 = 10;

static NEXT_PIN_ID: AtomicU64 = AtomicU64::new(1);
static PINS_HIDDEN: AtomicBool = AtomicBool::new(false);
static SAVE_DIALOG_DEPTH: AtomicUsize = AtomicUsize::new(0);
static PIN_PREFS: OnceLock<Mutex<PinPrefs>> = OnceLock::new();
static ACTIVE_PIN_IDS: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new();
static ACTIVE_PIN_SAVE_DIALOGS: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new();
static CLOSED_HISTORY: OnceLock<Mutex<Vec<ArchivedPin>>> = OnceLock::new();

fn active_pin_save_dialogs() -> &'static Mutex<HashSet<u64>> {
    ACTIVE_PIN_SAVE_DIALOGS.get_or_init(|| Mutex::new(HashSet::new()))
}

pub(crate) fn save_dialog_suspend_active() -> bool {
    SAVE_DIALOG_DEPTH.load(Ordering::SeqCst) > 0
}

/// 引用计数的置顶挂起守卫：保存对话框开启期间临时让贴图退到普通窗口层，全部关闭后恢复。
pub(crate) struct SaveDialogTopmostGuard;

impl SaveDialogTopmostGuard {
    pub(crate) fn enter() -> Self {
        if SAVE_DIALOG_DEPTH.fetch_add(1, Ordering::SeqCst) == 0 {
            crate::settings_ui::set_pins_topmost_suspended(true);
        }
        Self
    }
}

impl Drop for SaveDialogTopmostGuard {
    fn drop(&mut self) {
        if SAVE_DIALOG_DEPTH.fetch_sub(1, Ordering::SeqCst) == 1 {
            crate::settings_ui::set_pins_topmost_suspended(false);
        }
    }
}

struct PinSaveDialogGuard(u64);

impl PinSaveDialogGuard {
    fn try_acquire(id: u64) -> Option<Self> {
        let mut set = active_pin_save_dialogs().lock().ok()?;
        set.insert(id).then(|| Self(id))
    }
}

impl Drop for PinSaveDialogGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = active_pin_save_dialogs().lock() {
            set.remove(&self.0);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PinDoubleClick {
    None,
    Dock,
    Copy,
    CopyAndClose,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PinTopEdgeBehavior {
    None,
    Snap,
}

/// 贴图停靠栏循环色板（绿 / 红 / 青蓝 / 琥珀 / 紫 / 粉，兼顾浅色与深色桌面辨识度）。
pub(crate) const DOCK_TAB_PALETTE: [Rgba; 6] = [
    Rgba::new(0x22, 0xC5, 0x5E, 0xFF),
    Rgba::new(0xEF, 0x44, 0x44, 0xFF),
    Rgba::new(0x0E, 0xA5, 0xE9, 0xFF),
    Rgba::new(0xF5, 0x9E, 0x0B, 0xFF),
    Rgba::new(0x8B, 0x5C, 0xF6, 0xFF),
    Rgba::new(0xEC, 0x48, 0x99, 0xFF),
];

/// 为新贴边贴图挑选颜色索引：优先分配同屏尚未占用的色槽，全部占用后选择出现次数最少者。
pub(crate) fn pick_dock_color_index(used_indices: &[usize]) -> usize {
    let mut counts = [0usize; DOCK_TAB_PALETTE.len()];
    for &idx in used_indices {
        counts[idx % DOCK_TAB_PALETTE.len()] += 1;
    }
    counts
        .iter()
        .enumerate()
        .min_by_key(|&(idx, &count)| (count, idx))
        .map(|(idx, _)| idx)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PinDockState {
    Floating,
    Docked {
        monitor_bounds: PhysicalRect,
        color_index: usize,
        restore_center: (i32, i32),
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PinPrefs {
    pub elevated_card: bool,
    pub border_color: Option<Rgba>,
    pub border_width: u8,
    pub corner_radius: u8,
    pub double_click: PinDoubleClick,
    pub top_edge_behavior: PinTopEdgeBehavior,
    pub default_topmost: bool,
}

impl Default for PinPrefs {
    fn default() -> Self {
        Self {
            elevated_card: true,
            border_color: None,
            border_width: 1,
            corner_radius: 0,
            double_click: PinDoubleClick::Close,
            top_edge_behavior: PinTopEdgeBehavior::None,
            default_topmost: true,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PinChromeMetrics {
    pub shadow_x: i32,
    pub shadow_top: i32,
    pub shadow_bottom: i32,
    pub mat_pad: i32,
    pub inner_radius: f32,
}

impl PinChromeMetrics {
    pub(crate) fn for_prefs(prefs: PinPrefs) -> Self {
        let mat_pad = i32::from(prefs.border_width.min(6));
        // 与 F1 截图圆角档位（0..=100 → 0..=200px）保持完全一致的像素换算。
        let inner_radius = f32::from(prefs.corner_radius.min(100)) * 2.0;
        if prefs.elevated_card {
            Self {
                shadow_x: 12,
                shadow_top: 12,
                shadow_bottom: 12,
                mat_pad,
                inner_radius,
            }
        } else {
            Self {
                shadow_x: 6,
                shadow_top: 6,
                shadow_bottom: 8,
                mat_pad,
                inner_radius,
            }
        }
    }

    pub(crate) const fn img_offset_x(self) -> i32 {
        self.shadow_x + self.mat_pad
    }

    pub(crate) const fn img_offset_y(self) -> i32 {
        self.shadow_top + self.mat_pad
    }

    pub(crate) const fn total_w(self, img_w: i32) -> i32 {
        img_w + (self.shadow_x + self.mat_pad) * 2
    }

    pub(crate) const fn total_h(self, img_h: i32) -> i32 {
        img_h + self.shadow_top + self.shadow_bottom + self.mat_pad * 2
    }
}

/// 已关闭贴图的 PNG 压缩归档（较未压缩 BGRA 节省 10×–30× 常驻内存）。
struct ArchivedPin {
    origin: PhysicalPoint,
    png_bytes: Vec<u8>,
}

/// 单个桌面贴图窗口的跨平台状态。
pub(crate) struct PinState {
    pub frame: CapturedFrame,
    pub scale: f32,
    pub opacity: u8,
    pub collapsed: bool,
    pub topmost: bool,
    pub prefs: PinPrefs,
    pub ctrl_held: bool,
    pub dock_state: PinDockState,
    /// 处于顶边悬停预览时的缩略图最长边上限（物理像素）；非预览态为 `None`。
    pub dock_preview_max_px: Option<u32>,
    /// 锁定内容中心（物理坐标，允许半像素），阴影和边框不参与定位。
    anchor_center: (f64, f64),
}

impl PinState {
    pub(crate) fn new(frame: CapturedFrame, prefs: PinPrefs) -> Self {
        let anchor_center = (
            f64::from(frame.bounds.x) + f64::from(frame.width().max(24)) * 0.5,
            f64::from(frame.bounds.y) + f64::from(frame.height().max(24)) * 0.5,
        );
        Self {
            frame,
            scale: 1.0,
            opacity: MAX_PIN_OPACITY,
            collapsed: false,
            topmost: prefs.default_topmost,
            prefs,
            ctrl_held: false,
            dock_state: PinDockState::Floating,
            dock_preview_max_px: None,
            anchor_center,
        }
    }

    pub(crate) fn is_docked(&self) -> bool {
        matches!(self.dock_state, PinDockState::Docked { .. })
    }

    pub(crate) fn center_point(&self) -> (i32, i32) {
        (
            self.anchor_center.0.round() as i32,
            self.anchor_center.1.round() as i32,
        )
    }

    pub(crate) fn set_center(&mut self, cx: i32, cy: i32) {
        self.anchor_center = (f64::from(cx), f64::from(cy));
    }

    /// 贴图最大允许缩放倍率：小图可放大至 5×，大图限制最长边不超过 3200px（且不低于原始尺寸 1×），
    /// 避免 1080P/4K 贴图放大后撑爆透明 DWM 交换链与显存带宽造成严重卡顿。
    pub(crate) fn max_zoom_scale(&self) -> f32 {
        const MAX_DISPLAY_EDGE: f32 = 3200.0;
        let longest = self.frame.width().max(self.frame.height()).max(1) as f32;
        (MAX_DISPLAY_EDGE / longest).clamp(1.0, 5.0)
    }

    /// winit 后端每档滚轮对应 60 个逻辑像素，触控板的小位移按比例累计。
    pub(crate) fn zoom_by(&mut self, delta_y: f32) -> bool {
        if self.collapsed || !delta_y.is_finite() || delta_y == 0.0 {
            return false;
        }
        let previous = self.display_image_size();
        self.scale = (self.scale * 1.1_f32.powf(delta_y / 60.0)).clamp(0.2, self.max_zoom_scale());
        self.display_image_size() != previous
    }

    /// 仅在用户拖动或外部改变窗口位置后重设中心，缩放过程中绝不回读取整后的窗口坐标。
    pub(crate) fn moved_to(&mut self, rect: PhysicalRect) {
        let m = self.metrics();
        self.anchor_center = (
            f64::from(rect.x) + f64::from(rect.width) * 0.5,
            f64::from(rect.y)
                + (f64::from(rect.height) + f64::from(m.shadow_top - m.shadow_bottom)) * 0.5,
        );
    }

    pub(crate) fn window_rect(&self) -> PhysicalRect {
        let (w, h) = self.display_image_size();
        let m = self.metrics();
        PhysicalRect::new(
            (self.anchor_center.0 - f64::from(w) * 0.5).round() as i32 - m.img_offset_x(),
            (self.anchor_center.1 - f64::from(h) * 0.5).round() as i32 - m.img_offset_y(),
            m.total_w(w) as u32,
            m.total_h(h) as u32,
        )
    }

    fn display_image_size(&self) -> (i32, i32) {
        let w = self.frame.width();
        let h = self.frame.height();
        let scale = if let Some(max_edge) = self.dock_preview_max_px {
            (max_edge as f32 / w.max(h).max(1) as f32)
                .min(self.scale)
                .min(1.0)
        } else if self.collapsed {
            (THUMBNAIL_MAX_PX as f32 / w.max(h) as f32).min(1.0)
        } else {
            self.scale
        };
        // 两侧对称增减整像素，避免奇偶尺寸来回切换时中心抖动半个像素。
        let dimension = |length: u32| {
            let parity = (length.max(24) % 2) as i32;
            let half = ((length as f32 * scale - parity as f32) * 0.5).round() as i32;
            half.max(12) * 2 + parity
        };
        (dimension(w), dimension(h))
    }

    pub(crate) fn metrics(&self) -> PinChromeMetrics {
        PinChromeMetrics::for_prefs(self.prefs)
    }

    pub(crate) fn effective_opacity(&self) -> f32 {
        f32::from(self.opacity) / 100.0
    }
}

fn pin_prefs_lock() -> &'static Mutex<PinPrefs> {
    PIN_PREFS.get_or_init(|| Mutex::new(PinPrefs::default()))
}

fn active_pin_ids() -> &'static Mutex<HashSet<u64>> {
    ACTIVE_PIN_IDS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn closed_history() -> &'static Mutex<Vec<ArchivedPin>> {
    CLOSED_HISTORY.get_or_init(|| Mutex::new(Vec::new()))
}

pub(crate) fn current_prefs() -> PinPrefs {
    pin_prefs_lock().lock().map(|g| *g).unwrap_or_default()
}

pub(crate) fn has_closed_history() -> bool {
    closed_history().lock().is_ok_and(|h| !h.is_empty())
}

pub(crate) fn register_active_pin(id: u64) {
    if let Ok(mut set) = active_pin_ids().lock() {
        set.insert(id);
    }
}

pub(crate) fn unregister_active_pin(id: u64) {
    let empty = if let Ok(mut set) = active_pin_ids().lock() {
        set.remove(&id);
        set.is_empty()
    } else {
        false
    };
    if empty {
        PINS_HIDDEN.store(false, Ordering::Relaxed);
    }
}

pub(crate) fn archive_closed_pin(frame: &CapturedFrame, origin: PhysicalPoint) {
    let mut copy = frame.clone();
    copy.bounds.x = origin.x;
    copy.bounds.y = origin.y;
    if let Ok(png_bytes) = copy.encode_png() {
        if let Ok(mut hist) = closed_history().lock() {
            if hist.len() >= MAX_HISTORY {
                hist.remove(0);
            }
            hist.push(ArchivedPin { origin, png_bytes });
        }
    }
}

/// 同步设置中心的贴图偏好（外观卡片、边框颜色/粗细/圆角、双击行为、顶边吸附、默认置顶），并实时刷新所有已打开的贴图外观。
pub fn apply_pin_preferences(
    card_style: &str,
    border_color: &str,
    border_width: u8,
    corner_radius: u8,
    double_click: &str,
    top_edge_dock: &str,
    default_topmost: bool,
) {
    let parsed_border = if border_color.trim().is_empty() {
        None
    } else {
        crate::config::parse_theme_color(border_color)
    };
    let next = PinPrefs {
        elevated_card: card_style != "minimal",
        border_color: parsed_border,
        border_width: border_width.min(6),
        corner_radius: corner_radius.min(100),
        double_click: match double_click {
            "none" => PinDoubleClick::None,
            "dock" => PinDoubleClick::Dock,
            "copy" => PinDoubleClick::Copy,
            "copy_and_close" => PinDoubleClick::CopyAndClose,
            _ => PinDoubleClick::Close,
        },
        top_edge_behavior: match top_edge_dock {
            "snap" => PinTopEdgeBehavior::Snap,
            _ => PinTopEdgeBehavior::None,
        },
        default_topmost,
    };
    let prev = if let Ok(mut guard) = pin_prefs_lock().lock() {
        let old = *guard;
        *guard = next;
        old
    } else {
        return;
    };
    if prev.elevated_card != next.elevated_card
        || prev.border_color != next.border_color
        || prev.border_width != next.border_width
        || prev.corner_radius != next.corner_radius
    {
        crate::settings_ui::refresh_pin_styles(next);
    }
}

/// 用二次标注后的新图像原位更新贴图；窗口已关闭时归还待显示的图像。
pub fn replace_pin_frame(pin_id: u64, new_frame: CapturedFrame) -> Result<(), CapturedFrame> {
    let alive = active_pin_ids()
        .lock()
        .is_ok_and(|set| set.contains(&pin_id));
    if !alive {
        return Err(new_frame);
    }
    crate::settings_ui::replace_pin_frame(pin_id, new_frame);
    Ok(())
}

/// 返回当前处于打开状态的贴图窗口数量（供空闲内存回收判断）。
pub fn active_pin_count() -> usize {
    active_pin_ids().lock().map(|set| set.len()).unwrap_or(0)
}

/// 创建独立 Slint 悬浮贴图窗口并返回新贴图 ID（供蒙层内原图对比置顶护航使用）。
pub fn spawn_pin_window_with_id(frame: CapturedFrame) -> Result<u64, PlatformError> {
    let id = NEXT_PIN_ID.fetch_add(1, Ordering::Relaxed);
    let prefs = current_prefs();
    register_active_pin(id);
    if let Err(err) = crate::settings_ui::spawn_pin_window(id, frame, prefs) {
        unregister_active_pin(id);
        return Err(err);
    }
    PINS_HIDDEN.store(false, Ordering::Relaxed);
    Ok(id)
}

/// 创建独立 Slint 悬浮贴图窗口。
pub fn spawn_pin_window(frame: CapturedFrame) -> Result<(), PlatformError> {
    spawn_pin_window_with_id(frame).map(|_| ())
}

/// 在鼠标所在屏幕按实际 DPI 生成文字或色卡，F3 与历史记录共用同一套尺寸。
pub(crate) fn spawn_text_pin(text: &str) -> Result<bool, PlatformError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    let (cx, cy) = cursor_position();
    let scale = crate::floating_ui::scale_factor_for_rect(PhysicalRect::new(cx, cy, 1, 1));
    let mut frame = if let Some(color) = parse_hex_color(trimmed) {
        render_color_card(color, scale)
    } else {
        render_text_card(trimmed, scale)
    };
    frame.bounds.x = cx - (frame.width() as i32) / 2;
    frame.bounds.y = cy - (frame.height() as i32) / 2;
    spawn_pin_window(frame)?;
    Ok(true)
}

/// 将剪贴板中的图片、纯文本或 HEX 颜色值一键贴图到当前鼠标位置。
pub fn pin_from_clipboard() -> Result<bool, PlatformError> {
    let content = match read_clipboard_content() {
        Ok(Some(c)) => c,
        Ok(None) => return Ok(false),
        Err(err) => {
            error!("failed to read clipboard for pin: {err}");
            return Ok(false);
        }
    };

    match content {
        ClipboardContent::Image(mut frame) => {
            let (cx, cy) = cursor_position();
            frame.bounds.x = cx - (frame.width() as i32) / 2;
            frame.bounds.y = cy - (frame.height() as i32) / 2;
            spawn_pin_window(frame)?;
        }
        ClipboardContent::Text(text) => return spawn_text_pin(&text),
    }
    Ok(true)
}

#[cfg(target_os = "windows")]
fn cursor_position() -> (i32, i32) {
    let mut pt = windows::Win32::Foundation::POINT::default();
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

#[cfg(not(target_os = "windows"))]
fn cursor_position() -> (i32, i32) {
    (320, 220)
}

/// 恢复最近一次关闭的贴图窗口。
pub fn restore_last_pin() -> Result<bool, PlatformError> {
    let last = closed_history().lock().ok().and_then(|mut h| h.pop());
    match last.and_then(|a| CapturedFrame::decode_png(a.origin, &a.png_bytes)) {
        Some(frame) => {
            spawn_pin_window(frame)?;
            Ok(true)
        }
        None => Ok(false),
    }
}

/// 当前所有活动贴图是否均处于隐藏状态。
pub fn are_pins_hidden() -> bool {
    active_pin_count() > 0 && PINS_HIDDEN.load(Ordering::Relaxed)
}

/// 一键隐藏或恢复当前所有桌面贴图窗口（任意贴图可见时全部隐藏，否则全部恢复）。
pub fn toggle_all_pins_visibility() -> bool {
    if active_pin_count() == 0 {
        return false;
    }
    let currently_hidden = PINS_HIDDEN.load(Ordering::Relaxed);
    let hide_now = !currently_hidden;
    PINS_HIDDEN.store(hide_now, Ordering::Relaxed);
    crate::settings_ui::set_all_pins_hidden(hide_now);
    hide_now
}

fn export_pin_frame(state: &PinState) -> CapturedFrame {
    let mut frame = state.frame.clone();
    let radius_px = u32::from(state.prefs.corner_radius.min(100)) * 2;
    if radius_px > 0 {
        rustpin_core::apply_corner_radius_mask(&mut frame, radius_px);
    }
    frame
}

pub(crate) fn copy_pin(state: &PinState) {
    let frame = export_pin_frame(state);
    match write_image_to_clipboard(&frame) {
        Ok(()) => {
            info!("copied pinned image to clipboard");
            crate::toast::show_pill_success("已复制贴图".into());
        }
        Err(err) => error!("clipboard write failed: {err}"),
    }
}

/// 异步弹出贴图保存对话框并与圆角裁切/PNG 编码并行执行：
/// - Windows 在独立后台线程运行 `GetSaveFileNameW`（传 `WindowHandle::NONE` 避免跨线程输入绑定死锁），
///   确保保存期间贴图拖拽、缩放与全局截图快捷键均保持即时响应，且贴图不遮挡对话框；
/// - macOS 仍需在主线程打开 AppKit 保存面板，但同样不再持有 `SLINT_CTX` 借用并后台并行编码。
pub(crate) fn save_pin_async(id: u64, mut frame: CapturedFrame, corner_radius_px: u32) {
    let Some(pin_guard) = PinSaveDialogGuard::try_acquire(id) else {
        return;
    };
    let (enc_tx, enc_rx) = std::sync::mpsc::sync_channel::<Result<Vec<u8>, String>>(1);
    let _ = std::thread::Builder::new()
        .name("rustpin-pin-save-encode".into())
        .spawn(move || {
            if corner_radius_px > 0 {
                rustpin_core::apply_corner_radius_mask(&mut frame, corner_radius_px);
            }
            let encoded = frame.encode_png().map_err(|e| e.to_string());
            let _ = enc_tx.send(encoded);
        });

    #[cfg(target_os = "windows")]
    {
        let topmost_guard = SaveDialogTopmostGuard::enter();
        let spawned = std::thread::Builder::new()
            .name("rustpin-pin-save-dialog".into())
            .spawn(move || {
                let _pin_guard = pin_guard;
                let dialog_res = pick_save_png_path(WindowHandle::NONE);
                // 对话框关闭后立刻恢复贴图置顶，不等待磁盘写入完成。
                drop(topmost_guard);
                finish_pin_save(dialog_res, enc_rx);
            });
        if let Err(err) = spawned {
            error!("failed to spawn pin save dialog thread: {err}");
            crate::toast::show_pill_error(format!("打开保存对话框失败：{err}"));
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _pin_guard = pin_guard;
        let dialog_res = pick_save_png_path(WindowHandle::NONE);
        let _ = std::thread::Builder::new()
            .name("rustpin-pin-save-write".into())
            .spawn(move || {
                finish_pin_save(dialog_res, enc_rx);
            });
    }
}

fn finish_pin_save(
    dialog_res: Result<Option<std::path::PathBuf>, PlatformError>,
    enc_rx: std::sync::mpsc::Receiver<Result<Vec<u8>, String>>,
) {
    let path = match dialog_res {
        Ok(Some(p)) => p,
        Ok(None) => return,
        Err(err) => {
            error!("failed to open pin save dialog: {err}");
            crate::toast::show_pill_error(format!("打开保存对话框失败：{err}"));
            return;
        }
    };
    let encoded = match enc_rx.recv() {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(err)) => {
            error!("failed to encode pinned image: {err}");
            crate::toast::show_pill_error(format!("保存贴图失败：{err}"));
            return;
        }
        Err(_) => {
            error!("pin save encoder channel closed unexpectedly");
            crate::toast::show_pill_error("保存贴图失败：编码中断".into());
            return;
        }
    };
    if let Err(err) = std::fs::write(&path, encoded) {
        error!(path = %path.display(), "failed to save pinned image: {err}");
        crate::toast::show_pill_error(format!("保存贴图失败：{err}"));
    } else {
        info!(path = %path.display(), "saved pinned image");
    }
}

pub(crate) fn ocr_pin(state: &PinState) {
    let app_cfg = crate::config::AppConfig::load();
    let ocr_cfg = app_cfg.to_ocr_config();
    let trans_cfg = app_cfg.to_translation_config();
    match crate::translate_ui::spawn_translate_window(
        state.frame.clone(),
        ocr_cfg,
        trans_cfg,
        false,
    ) {
        Ok(()) => info!("opened OCR window from pinned image"),
        Err(err) => error!("failed to open OCR window for pin: {err}"),
    }
}

pub(crate) fn translate_pin(state: &PinState) {
    let app_cfg = crate::config::AppConfig::load();
    let ocr_cfg = app_cfg.to_ocr_config();
    let trans_cfg = app_cfg.to_translation_config();
    match crate::translate_ui::spawn_translate_window(state.frame.clone(), ocr_cfg, trans_cfg, true)
    {
        Ok(()) => info!("opened translate window from pinned image"),
        Err(err) => error!("failed to open translate window for pin: {err}"),
    }
}

pub(crate) fn scan_pin_qr(state: &PinState) {
    let results =
        rustpin_ocr::decode_qr_bgra(&state.frame.bgra, state.frame.width(), state.frame.height());
    if results.is_empty() {
        crate::toast::show_pill_error("未检测到二维码".into());
        return;
    }
    let copied = if results.len() == 1 {
        results[0].text.clone()
    } else {
        results
            .iter()
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    if let Err(err) = write_text_to_clipboard(&copied) {
        error!("failed to copy pin QR text: {err}");
        crate::toast::show_pill_error("复制二维码内容失败".into());
        return;
    }
    let title = if results.len() == 1 {
        "已识别并复制二维码".to_string()
    } else {
        format!("已识别 {} 个二维码并复制", results.len())
    };
    crate::toast::show_pill_success(title);
    info!(
        count = results.len(),
        "decoded QR code(s) from pinned image"
    );
}

/// 通过跨平台消息总线请求主控制器打开贴图二次标注会话。
pub fn post_annotation_request(pin_id: u64, frame: CapturedFrame) -> Result<(), PlatformError> {
    controller_bus::send(ControllerMsg::PinAnnotate { pin_id, frame });
    Ok(())
}
