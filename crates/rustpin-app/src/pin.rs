//! 桌面悬浮贴图窗口模块（已迁移至 Slint 跨平台声明式 UI）。
//!
//! 视图与事件循环由 `ui/pin_window.slint`、`ui/pin_menu.slint` 与 `settings_ui` 常驻 Slint 线程驱动；
//! 本模块保留纯跨平台的贴图卡片光晕合成、旋转/翻转、剪贴板读取、压缩历史归档与对外接口。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect, Rgba};
use rustpin_platform::{
    read_clipboard_content, save_png_with_dialog, write_image_to_clipboard,
    write_text_to_clipboard, ClipboardContent, PlatformError, WindowHandle,
};
use tracing::{error, info};

use crate::controller_bus::{self, ControllerMsg};
use crate::theme::{FLOATING_BG, TEXT_HINT, TEXT_SECONDARY, TOOLBAR_ICON};

const MAX_HISTORY: usize = 16;
const THUMBNAIL_MAX_PX: i32 = 84;
pub(crate) const MIN_PIN_OPACITY: u8 = 20;
pub(crate) const MAX_PIN_OPACITY: u8 = 100;
pub(crate) const PIN_OPACITY_STEP: u8 = 10;

static NEXT_PIN_ID: AtomicU64 = AtomicU64::new(1);
static PINS_HIDDEN: AtomicBool = AtomicBool::new(false);
static PIN_PREFS: OnceLock<Mutex<PinPrefs>> = OnceLock::new();
static ACTIVE_PIN_IDS: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new();
static CLOSED_HISTORY: OnceLock<Mutex<Vec<ArchivedPin>>> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PinDoubleClick {
    Close,
    Reset,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PinPrefs {
    pub elevated_card: bool,
    pub border_color: Option<Rgba>,
    pub border_width: u8,
    pub corner_radius: u8,
    pub double_click: PinDoubleClick,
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
    pub card_radius: f32,
}

impl PinChromeMetrics {
    pub(crate) fn for_prefs(prefs: PinPrefs) -> Self {
        let mat_pad = i32::from(prefs.border_width.min(6));
        let inner_radius = f32::from(prefs.corner_radius.min(24));
        let card_radius = if inner_radius > 0.0 {
            inner_radius + mat_pad as f32
        } else if prefs.elevated_card {
            1.0
        } else {
            0.5
        };
        if prefs.elevated_card {
            Self {
                shadow_x: 12,
                shadow_top: 12,
                shadow_bottom: 12,
                mat_pad,
                inner_radius,
                card_radius,
            }
        } else {
            Self {
                shadow_x: 6,
                shadow_top: 6,
                shadow_bottom: 8,
                mat_pad,
                inner_radius,
                card_radius,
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
    pub hovered: bool,
    pub ctrl_held: bool,
}

impl PinState {
    pub(crate) fn new(frame: CapturedFrame, prefs: PinPrefs) -> Self {
        Self {
            frame,
            scale: 1.0,
            opacity: MAX_PIN_OPACITY,
            collapsed: false,
            topmost: prefs.default_topmost,
            prefs,
            hovered: false,
            ctrl_held: false,
        }
    }

    pub(crate) fn display_image_size(&self) -> (i32, i32) {
        if self.collapsed {
            let fw = self.frame.width() as f32;
            let fh = self.frame.height() as f32;
            let ratio = (THUMBNAIL_MAX_PX as f32 / fw.max(fh)).min(1.0);
            (
                ((fw * ratio).round() as i32).max(24),
                ((fh * ratio).round() as i32).max(24),
            )
        } else {
            (
                ((self.frame.width() as f32 * self.scale).round() as i32).max(24),
                ((self.frame.height() as f32 * self.scale).round() as i32).max(24),
            )
        }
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

/// 同步设置中心的贴图偏好（外观卡片、边框颜色/粗细/圆角、双击行为、默认置顶），并实时刷新所有已打开的贴图外观。
pub fn apply_pin_preferences(
    card_style: &str,
    border_color: &str,
    border_width: u8,
    corner_radius: u8,
    double_click: &str,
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
        corner_radius: corner_radius.min(24),
        double_click: match double_click {
            "reset" => PinDoubleClick::Reset,
            "none" => PinDoubleClick::None,
            _ => PinDoubleClick::Close,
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

/// 创建独立 Slint 悬浮贴图窗口。
pub fn spawn_pin_window(frame: CapturedFrame) -> Result<(), PlatformError> {
    let id = NEXT_PIN_ID.fetch_add(1, Ordering::Relaxed);
    let prefs = current_prefs();
    register_active_pin(id);
    if let Err(err) = crate::settings_ui::spawn_pin_window(id, frame, prefs) {
        unregister_active_pin(id);
        return Err(err);
    }
    PINS_HIDDEN.store(false, Ordering::Relaxed);
    Ok(())
}

/// 将任意纯文本渲染为贴图卡片并悬浮置顶到当前鼠标位置（供历史记录剪贴板文本使用）。
pub(crate) fn spawn_text_pin(text: &str) -> Result<(), PlatformError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let mut frame = if let Some(color) = parse_hex_color(trimmed) {
        render_color_card(color)
    } else {
        render_text_card(trimmed)
    };
    let (cx, cy) = cursor_position();
    frame.bounds.x = cx - (frame.width() as i32) / 2;
    frame.bounds.y = cy - (frame.height() as i32) / 2;
    spawn_pin_window(frame)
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

    let mut frame = match content {
        ClipboardContent::Image(f) => f,
        ClipboardContent::Text(text) => {
            if let Some(color) = parse_hex_color(text.trim()) {
                render_color_card(color)
            } else {
                render_text_card(text.trim())
            }
        }
    };

    let (cx, cy) = cursor_position();
    frame.bounds.x = cx - (frame.width() as i32) / 2;
    frame.bounds.y = cy - (frame.height() as i32) / 2;
    spawn_pin_window(frame)?;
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

pub(crate) fn copy_pin(state: &PinState) {
    match write_image_to_clipboard(&state.frame) {
        Ok(()) => {
            info!("copied pinned image to clipboard");
            crate::toast::show_pill_success("已复制贴图".into());
        }
        Err(err) => error!("clipboard write failed: {err}"),
    }
}

pub(crate) fn save_pin(state: &PinState) {
    match save_png_with_dialog(WindowHandle::NONE, &state.frame) {
        Ok(Some(path)) => info!(path = %path.display(), "saved pinned image"),
        Ok(None) => {}
        Err(err) => error!("failed to save pinned image: {err}"),
    }
}

pub(crate) fn ocr_pin(state: &PinState) {
    let app_cfg = crate::config::AppConfig::load();
    let ocr_cfg = app_cfg.to_ocr_config();
    let trans_cfg = app_cfg.to_translation_config();
    match crate::translate_ui::spawn_translate_window(state.frame.clone(), ocr_cfg, trans_cfg) {
        Ok(()) => info!("opened OCR window from pinned image"),
        Err(err) => error!("failed to open OCR window for pin: {err}"),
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
    let preview: String = copied
        .replace(['\r', '\n', '\t'], " ")
        .chars()
        .take(48)
        .collect();
    let title = if results.len() == 1 {
        "已识别并复制二维码".to_string()
    } else {
        format!("已识别 {} 个二维码并复制", results.len())
    };
    crate::toast::show_toast(title, preview, None);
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

pub(crate) fn rotate_frame_cw(frame: &CapturedFrame) -> Option<CapturedFrame> {
    let w = frame.width() as usize;
    let h = frame.height() as usize;
    let mut rotated = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let src = (y * w + x) * 4;
            let dst_x = h - 1 - y;
            let dst_y = x;
            let dst = (dst_y * h + dst_x) * 4;
            rotated[dst..dst + 4].copy_from_slice(&frame.bgra[src..src + 4]);
        }
    }
    let bounds = PhysicalRect::new(frame.bounds.x, frame.bounds.y, h as u32, w as u32);
    CapturedFrame::new(bounds, rotated).ok()
}

pub(crate) fn rotate_frame_ccw(frame: &CapturedFrame) -> Option<CapturedFrame> {
    let w = frame.width() as usize;
    let h = frame.height() as usize;
    let mut rotated = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let src = (y * w + x) * 4;
            let dst_x = y;
            let dst_y = w - 1 - x;
            let dst = (dst_y * h + dst_x) * 4;
            rotated[dst..dst + 4].copy_from_slice(&frame.bgra[src..src + 4]);
        }
    }
    let bounds = PhysicalRect::new(frame.bounds.x, frame.bounds.y, h as u32, w as u32);
    CapturedFrame::new(bounds, rotated).ok()
}

pub(crate) fn flip_frame_horizontal(frame: &mut CapturedFrame) {
    let w = frame.width() as usize;
    let h = frame.height() as usize;
    for y in 0..h {
        let row = &mut frame.bgra[y * w * 4..(y + 1) * w * 4];
        let pixels = row.as_chunks_mut::<4>().0;
        pixels.reverse();
    }
}

pub(crate) fn flip_frame_vertical(frame: &mut CapturedFrame) {
    let stride = frame.width() as usize * 4;
    let h = frame.height() as usize;
    for y in 0..(h / 2) {
        let top = y * stride;
        let bot = (h - 1 - y) * stride;
        let (head, tail) = frame.bgra.split_at_mut(bot);
        head[top..top + stride].swap_with_slice(&mut tail[..stride]);
    }
}

/// 合成贴图边框、圆角和光晕的预乘 BGRA 图像。
pub(crate) fn compose_pin_card_premul(
    frame: &CapturedFrame,
    img_w: i32,
    img_h: i32,
    prefs: PinPrefs,
    topmost: bool,
    hovered: bool,
) -> (i32, i32, Vec<u8>) {
    let m = PinChromeMetrics::for_prefs(prefs);
    let win_w = m.total_w(img_w);
    let win_h = m.total_h(img_h);
    let w_usize = win_w as usize;
    let h_usize = win_h as usize;
    let mut buf = vec![0u8; w_usize * h_usize * 4];

    let inner_r = m.inner_radius.min((img_w.min(img_h) as f32 * 0.5).max(0.0));
    let card_r = if inner_r > 0.0 {
        inner_r + m.mat_pad as f32
    } else {
        m.card_radius
    };

    let card_x = m.shadow_x;
    let card_y = m.shadow_top;
    let card_w = img_w + m.mat_pad * 2;
    let card_h = img_h + m.mat_pad * 2;
    let card_cx = card_x as f32 + card_w as f32 * 0.5;
    let card_cy = card_y as f32 + card_h as f32 * 0.5;
    let card_hx = (card_w as f32 * 0.5 - card_r).max(0.0);
    let card_hy = (card_h as f32 * 0.5 - card_r).max(0.0);

    let img_x = m.img_offset_x();
    let img_y = m.img_offset_y();

    let accent_color = prefs.border_color.unwrap_or_else(crate::theme::accent);
    let hover_color = Rgba::new(
        accent_color.r.saturating_add(24),
        accent_color.g.saturating_add(24),
        accent_color.b.saturating_add(24),
        255,
    );
    let has_border = m.mat_pad > 0;
    let use_accent_glow = prefs.elevated_card && topmost;
    let (border, border_alpha) = if !has_border {
        (accent_color, 0.0f32)
    } else if hovered {
        (hover_color, 0.98)
    } else if use_accent_glow || prefs.border_color.is_some() {
        (accent_color, 0.96)
    } else if topmost {
        (TEXT_HINT, 0.80)
    } else {
        (TEXT_SECONDARY, 0.72)
    };

    let (glow, glow_peak, glow_sigma) = if use_accent_glow {
        if hovered {
            (hover_color, 0.58, 5.1)
        } else {
            (accent_color, 0.45, 4.7)
        }
    } else if prefs.elevated_card {
        (FLOATING_BG, 0.28, 4.8)
    } else {
        (TOOLBAR_ICON, 0.20, 3.4)
    };
    let dark_ambient_peak = if use_accent_glow { 0.14f32 } else { 0.0f32 };
    let skip_pad = inner_r.ceil() as i32 + 1;

    for py in 0..win_h {
        let fy = py as f32 + 0.5;
        let dy_card = (fy - card_cy).abs() - card_hy;
        let dy_amb = (fy - (card_cy + 1.5)).abs() - card_hy;
        let row_off = py as usize * w_usize;
        let in_img_y = py >= img_y && py < img_y + img_h;
        let in_core_y = inner_r <= 0.0 || (py >= img_y + skip_pad && py < img_y + img_h - skip_pad);

        for px in 0..win_w {
            if in_img_y && px >= img_x && px < img_x + img_w {
                let in_core_x =
                    inner_r <= 0.0 || (px >= img_x + skip_pad && px < img_x + img_w - skip_pad);
                if in_core_y || in_core_x {
                    continue;
                }
            }
            let fx = px as f32 + 0.5;
            let dx_card = (fx - card_cx).abs() - card_hx;
            let d_card = sd_rounded_box(dx_card, dy_card, card_r);
            let card_cov = (0.5 - d_card).clamp(0.0, 1.0);

            let mut dst_r = 0.0f32;
            let mut dst_g = 0.0f32;
            let mut dst_b = 0.0f32;
            let mut dst_a = 0.0f32;

            if card_cov < 1.0 {
                let d_out = d_card.max(0.0);
                if dark_ambient_peak > 0.0 {
                    let d_amb = sd_rounded_box(dx_card, dy_amb, card_r).max(0.0);
                    let aa = dark_ambient_peak * (-(d_amb / 4.2).powf(1.6)).exp();
                    if aa > 0.002 {
                        dst_r = f32::from(FLOATING_BG.r) * aa;
                        dst_g = f32::from(FLOATING_BG.g) * aa;
                        dst_b = f32::from(FLOATING_BG.b) * aa;
                        dst_a = aa;
                    }
                }
                let ga = glow_peak * (-(d_out / glow_sigma).powf(1.55)).exp();
                if ga > 0.002 {
                    let inv = 1.0 - ga;
                    dst_r = f32::from(glow.r) * ga + dst_r * inv;
                    dst_g = f32::from(glow.g) * ga + dst_g * inv;
                    dst_b = f32::from(glow.b) * ga + dst_b * inv;
                    dst_a = ga + dst_a * inv;
                }
            }

            if card_cov > 0.0 && border_alpha > 0.0 {
                let ba = border_alpha * card_cov;
                let inv_b = 1.0 - ba;
                dst_r = f32::from(border.r) * ba + dst_r * inv_b;
                dst_g = f32::from(border.g) * ba + dst_g * inv_b;
                dst_b = f32::from(border.b) * ba + dst_b * inv_b;
                dst_a = ba + dst_a * inv_b;
            }

            if dst_a > 0.001 {
                let idx = (row_off + px as usize) * 4;
                let a_u8 = (dst_a * 255.0).round().clamp(0.0, 255.0) as u8;
                buf[idx] = dst_b.round().clamp(0.0, a_u8 as f32) as u8;
                buf[idx + 1] = dst_g.round().clamp(0.0, a_u8 as f32) as u8;
                buf[idx + 2] = dst_r.round().clamp(0.0, a_u8 as f32) as u8;
                buf[idx + 3] = a_u8;
            }
        }
    }

    let src_w = frame.width() as usize;
    let src_h = frame.height() as usize;
    let is_identity = src_w as i32 == img_w && src_h as i32 == img_h;
    let scale_x = src_w as f32 / img_w.max(1) as f32;
    let scale_y = src_h as f32 / img_h.max(1) as f32;
    let img_cx = img_w as f32 * 0.5;
    let img_cy = img_h as f32 * 0.5;
    let img_hx = (img_cx - inner_r).max(0.0);
    let img_hy = (img_cy - inner_r).max(0.0);

    for iy in 0..img_h {
        let py = img_y + iy;
        let row_dst = py as usize * w_usize;
        let dy_img = (iy as f32 + 0.5 - img_cy).abs() - img_hy;
        let row_in_corner = inner_r > 0.0 && dy_img > -1.0;

        if is_identity && !row_in_corner {
            let src_row = &frame.bgra[iy as usize * src_w * 4..(iy as usize + 1) * src_w * 4];
            let dst_start = (row_dst + img_x as usize) * 4;
            let dst_row = &mut buf[dst_start..dst_start + src_w * 4];
            for (s, d) in src_row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
            {
                let a = s[3];
                if a == 255 {
                    *d = [s[0], s[1], s[2], 255];
                } else if a == 0 {
                    *d = [0, 0, 0, 0];
                } else {
                    let af = u32::from(a);
                    *d = [
                        ((u32::from(s[0]) * af + 127) / 255) as u8,
                        ((u32::from(s[1]) * af + 127) / 255) as u8,
                        ((u32::from(s[2]) * af + 127) / 255) as u8,
                        a,
                    ];
                }
            }
        } else {
            for ix in 0..img_w {
                let cov = if row_in_corner {
                    let dx_img = (ix as f32 + 0.5 - img_cx).abs() - img_hx;
                    if dx_img > -1.0 {
                        (0.5 - sd_rounded_box(dx_img, dy_img, inner_r)).clamp(0.0, 1.0)
                    } else {
                        1.0
                    }
                } else {
                    1.0
                };
                if cov <= 0.0 {
                    continue;
                }
                let (sb, sg, sr, sa) = if is_identity {
                    let sidx = (iy as usize * src_w + ix as usize) * 4;
                    (
                        frame.bgra[sidx],
                        frame.bgra[sidx + 1],
                        frame.bgra[sidx + 2],
                        frame.bgra[sidx + 3],
                    )
                } else {
                    let (b, g, r) =
                        sample_bilinear_bgra(&frame.bgra, src_w, src_h, ix, iy, scale_x, scale_y);
                    (b, g, r, 255)
                };
                let idx = (row_dst + (img_x + ix) as usize) * 4;
                let eff_a = (f32::from(sa) / 255.0) * cov;
                if eff_a >= 0.999 {
                    buf[idx] = sb;
                    buf[idx + 1] = sg;
                    buf[idx + 2] = sr;
                    buf[idx + 3] = 255;
                } else if eff_a > 0.001 {
                    let inv = 1.0 - eff_a;
                    let out_b = f32::from(sb) * eff_a + f32::from(buf[idx]) * inv;
                    let out_g = f32::from(sg) * eff_a + f32::from(buf[idx + 1]) * inv;
                    let out_r = f32::from(sr) * eff_a + f32::from(buf[idx + 2]) * inv;
                    let out_a = eff_a * 255.0 + f32::from(buf[idx + 3]) * inv;
                    let a_u8 = out_a.round().clamp(0.0, 255.0) as u8;
                    buf[idx] = out_b.round().clamp(0.0, a_u8 as f32) as u8;
                    buf[idx + 1] = out_g.round().clamp(0.0, a_u8 as f32) as u8;
                    buf[idx + 2] = out_r.round().clamp(0.0, a_u8 as f32) as u8;
                    buf[idx + 3] = a_u8;
                }
            }
        }
    }

    (win_w, win_h, buf)
}

#[inline]
fn sd_rounded_box(dx: f32, dy: f32, radius: f32) -> f32 {
    let ox = dx.max(0.0);
    let oy = dy.max(0.0);
    let outside = (ox * ox + oy * oy).sqrt();
    let inside = dx.max(dy).min(0.0);
    outside + inside - radius
}

#[inline]
fn sample_bilinear_bgra(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    dx: i32,
    dy: i32,
    scale_x: f32,
    scale_y: f32,
) -> (u8, u8, u8) {
    let fx = ((dx as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (src_w - 1) as f32);
    let fy = ((dy as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (src_h - 1) as f32);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(src_w - 1);
    let y1 = (y0 + 1).min(src_h - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;

    let i00 = (y0 * src_w + x0) * 4;
    let i10 = (y0 * src_w + x1) * 4;
    let i01 = (y1 * src_w + x0) * 4;
    let i11 = (y1 * src_w + x1) * 4;

    let b = src[i00] as f32 * w00
        + src[i10] as f32 * w10
        + src[i01] as f32 * w01
        + src[i11] as f32 * w11;
    let g = src[i00 + 1] as f32 * w00
        + src[i10 + 1] as f32 * w10
        + src[i01 + 1] as f32 * w01
        + src[i11 + 1] as f32 * w11;
    let r = src[i00 + 2] as f32 * w00
        + src[i10 + 2] as f32 * w10
        + src[i01 + 2] as f32 * w01
        + src[i11 + 2] as f32 * w11;
    (
        b.round().clamp(0.0, 255.0) as u8,
        g.round().clamp(0.0, 255.0) as u8,
        r.round().clamp(0.0, 255.0) as u8,
    )
}

fn parse_hex_color(s: &str) -> Option<Rgba> {
    let hex = s.strip_prefix('#')?;
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Rgba::new(r, g, b, 255))
        }
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some(Rgba::new(r, g, b, 255))
        }
        _ => None,
    }
}

fn render_color_card(color: Rgba) -> CapturedFrame {
    let label = format!("{}\n{}", color.to_hex(), color.to_rgb_string());
    render_card_bitmap(240, 112, Some(color), &label)
}

fn render_text_card(text: &str) -> CapturedFrame {
    let clipped: String = text.chars().take(600).collect();
    let max_w = 420i32;
    let pad = 16i32;
    let (tw, th) =
        crate::text_engine::measure_multiline_text(&clipped, (max_w - pad * 2) as f32, 15.0, false);
    let w = (tw + pad * 2).clamp(160, max_w);
    let h = (th + pad * 2).clamp(56, 360);
    render_card_bitmap(w, h, None, &clipped)
}

fn render_card_bitmap(w: i32, h: i32, swatch: Option<Rgba>, text: &str) -> CapturedFrame {
    let mut bgra = vec![255u8; (w as usize) * (h as usize) * 4];
    let text_left = if let Some(c) = swatch {
        for y in 14..(h - 14).max(14) {
            for x in 14..88.min(w) {
                let idx = (y as usize * w as usize + x as usize) * 4;
                bgra[idx] = c.b;
                bgra[idx + 1] = c.g;
                bgra[idx + 2] = c.r;
                bgra[idx + 3] = 255;
            }
        }
        104
    } else {
        16
    };

    let text_top = if swatch.is_some() { 32 } else { 14 };
    let text_rect = PhysicalRect::new(
        text_left,
        text_top,
        (w - 14 - text_left).max(0) as u32,
        (h - 14 - text_top).max(0) as u32,
    );
    crate::text_engine::draw_multiline_text_bgra(
        &mut bgra,
        w as usize,
        h as usize,
        text_rect,
        text,
        if swatch.is_some() { 14.5 } else { 15.0 },
        swatch.is_some(),
        Rgba::new(0x1F, 0x23, 0x29, 0xFF),
    );

    CapturedFrame::new(PhysicalRect::new(0, 0, w as u32, h as u32), bgra)
        .expect("card dimensions are valid")
}
