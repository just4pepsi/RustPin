//! 截屏会话结束后的结果派发与图像裁剪/定位辅助。

use std::path::PathBuf;
use std::sync::mpsc;

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect};
use rustpin_platform::{
    pick_save_png_path, write_image_to_clipboard, write_text_to_clipboard, WindowHandle,
};
use tracing::{error, info, warn};

use super::{with_controller, with_controller_mut};
use crate::controller_bus::{self, ControllerMsg};
use crate::history::{HistoryCategory, PreparedHistoryImage};
use crate::session::CaptureOutcome;
use crate::{memory, pin, record_ui, settings_ui, stitch_ui, toast, translate_ui};

/// 完成一次截图会话（释放 `CONTROLLER` 借用后再执行模态保存对话框，防止嵌套消息循环重入）。
pub(super) fn complete_capture_on_main_thread() {
    let taken = with_controller_mut(|c| {
        let overlay = c.overlay.take()?;
        let editing_pin = c.editing_pin.take();
        let quick_copy = c.overlay_quick_copy;
        let persist_corner = c.overlay_persist_corner;
        c.overlay_quick_copy = false;
        c.overlay_persist_corner = false;
        Some((overlay, editing_pin, quick_copy, persist_corner, c.owner))
    })
    .flatten();
    let Some((overlay, editing_pin, quick_copy, persist_corner, owner)) = taken else {
        return;
    };

    // 先同步隐藏所有全屏置顶 Overlay，再持久化标注样式、圆角与鼠标光标偏好并执行剪贴板/保存/贴图动作。
    let result = overlay.take_result();
    let (snapshot, outcome, next_prefs, corner_level, next_capture_cursor, save_quick_mode) = (
        result.snapshot,
        result.outcome,
        result.annotation_prefs,
        result.corner_level,
        result.next_capture_cursor,
        result.save_quick_mode,
    );
    let corner_radius_px = corner_level.min(100) * 2;
    with_controller_mut(|c| {
        let mut dirty = false;
        let mut sync_ui = false;
        if c.config.annotation != next_prefs {
            c.config.annotation = next_prefs;
            dirty = true;
        }
        if c.config.save_quick_mode != save_quick_mode {
            c.config.save_quick_mode = save_quick_mode;
            dirty = true;
        }
        if let Some(enabled) = next_capture_cursor {
            if c.config.capture_cursor != enabled {
                c.config.capture_cursor = enabled;
                dirty = true;
                sync_ui = true;
            }
        }
        let next_corner_u8 = corner_level.min(100) as u8;
        let mut corner_changed = false;
        if persist_corner && editing_pin.is_none() && c.config.pin_corner_radius != next_corner_u8 {
            c.config.pin_corner_radius = next_corner_u8;
            dirty = true;
            corner_changed = true;
            sync_ui = true;
        }
        if corner_changed {
            pin::apply_pin_preferences(
                &c.config.pin_card_style,
                &c.config.pin_border_color,
                c.config.pin_border_width,
                c.config.pin_corner_radius,
                &c.config.pin_double_click,
                &c.config.pin_top_edge_dock,
                c.config.pin_default_topmost,
            );
        }
        if sync_ui {
            settings_ui::sync_config(&c.config);
        }
        if dirty {
            if let Err(err) = c.config.save() {
                warn!("failed to persist capture prefs: {err}");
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
            corner_radius_px,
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

/// 在后台线程执行裁剪、圆角裁切与一次性 PNG/缩略图编码，随后等待保存对话框路径并落盘与归档。
fn spawn_save_image_worker(
    snapshot: CapturedFrame,
    rect: PhysicalRect,
    corner_radius: u32,
    path_rx: mpsc::Receiver<Option<PathBuf>>,
) {
    let spawned = std::thread::Builder::new()
        .name("rustpin-save-image".into())
        .spawn(move || {
            let prepared = prepare_save_image(snapshot, rect, corner_radius);
            let target_path = path_rx.recv().ok().flatten();
            match prepared {
                Ok(Some(prepared)) => {
                    if let Some(path) = target_path {
                        if let Err(err) = std::fs::write(&path, &prepared.png_bytes) {
                            error!(path = %path.display(), "failed to save PNG: {err}");
                            controller_bus::send(ControllerMsg::SaveImageFailed(format!(
                                "保存截图失败：{err}"
                            )));
                        } else {
                            info!(path = %path.display(), "saved screenshot");
                        }
                    } else {
                        info!("save dialog dismissed");
                    }
                    controller_bus::send(ControllerMsg::ArchivePreparedImage {
                        prepared,
                        category: HistoryCategory::Screenshot,
                        kind: "截图 · 保存",
                    });
                }
                Ok(None) => {
                    if target_path.is_some() {
                        error!("failed to crop screenshot for saving");
                        controller_bus::send(ControllerMsg::SaveImageFailed(
                            "保存截图失败：选区无效".into(),
                        ));
                    }
                }
                Err(err) => {
                    error!("failed to encode screenshot PNG: {err}");
                    if target_path.is_some() {
                        controller_bus::send(ControllerMsg::SaveImageFailed(format!(
                            "保存截图失败：{err}"
                        )));
                    }
                }
            }
        });
    if let Err(err) = spawned {
        error!("failed to spawn save image worker thread: {err}");
    }
}

fn prepare_save_image(
    snapshot: CapturedFrame,
    rect: PhysicalRect,
    corner_radius: u32,
) -> std::io::Result<Option<PreparedHistoryImage>> {
    let Some(mut cropped) = capture_image(snapshot, rect) else {
        return Ok(None);
    };
    rustpin_core::apply_corner_radius_mask(&mut cropped, corner_radius);
    PreparedHistoryImage::from_frame(&cropped).map(Some)
}

/// 在后台线程执行裁剪、圆角裁切、单次 PNG/缩略图编码，并直接写入配置目录（重名自动追加序号）与归档。
fn spawn_quick_save_image_worker(
    snapshot: CapturedFrame,
    rect: PhysicalRect,
    corner_radius: u32,
    save_dir: PathBuf,
    stem: String,
) {
    let spawned = std::thread::Builder::new()
        .name("rustpin-quick-save".into())
        .spawn(move || {
            let prepared = match prepare_save_image(snapshot, rect, corner_radius) {
                Ok(Some(prepared)) => prepared,
                Ok(None) => {
                    error!("failed to crop screenshot for quick saving");
                    controller_bus::send(ControllerMsg::SaveImageFailed(
                        "快速保存失败：选区无效".into(),
                    ));
                    return;
                }
                Err(err) => {
                    error!("failed to encode screenshot PNG for quick save: {err}");
                    controller_bus::send(ControllerMsg::SaveImageFailed(format!(
                        "快速保存失败：{err}"
                    )));
                    return;
                }
            };

            if let Err(err) = std::fs::create_dir_all(&save_dir) {
                error!(dir = %save_dir.display(), "failed to create quick-save dir: {err}");
                controller_bus::send(ControllerMsg::SaveImageFailed(format!(
                    "快速保存失败：无法创建目录（{err}）"
                )));
                controller_bus::send(ControllerMsg::ArchivePreparedImage {
                    prepared,
                    category: HistoryCategory::Screenshot,
                    kind: "截图 · 快速保存",
                });
                return;
            }

            let target_path = crate::config::unique_png_path(&save_dir, &stem);
            match std::fs::write(&target_path, &prepared.png_bytes) {
                Ok(()) => {
                    info!(path = %target_path.display(), "quick-saved screenshot");
                    controller_bus::send(ControllerMsg::QuickSaveCompleted { path: target_path });
                }
                Err(err) => {
                    error!(path = %target_path.display(), "failed to quick-save PNG: {err}");
                    controller_bus::send(ControllerMsg::SaveImageFailed(format!(
                        "快速保存失败：{err}"
                    )));
                }
            }
            controller_bus::send(ControllerMsg::ArchivePreparedImage {
                prepared,
                category: HistoryCategory::Screenshot,
                kind: "截图 · 快速保存",
            });
        });
    if let Err(err) = spawned {
        error!("failed to spawn quick save worker thread: {err}");
        controller_bus::send(ControllerMsg::SaveImageFailed(format!(
            "快速保存失败：{err}"
        )));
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
            if let Err(err) = crate::history_ui::open_history_window() {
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
                    toast::show_capture_copied();
                    info!(
                        width = cropped.width(),
                        height = cropped.height(),
                        quick_copy,
                        "copied screenshot to clipboard"
                    );
                }
                Err(err) => {
                    error!("clipboard write failed: {err}");
                    toast::show_pill_error("写入剪贴板失败".into());
                }
            }
        }
        CaptureOutcome::SaveImage(rect) => {
            // 立即弹出系统保存对话框，避免弹窗前被裁剪、圆角裁切、PNG 编码或历史落盘阻塞；
            // 后台线程与对话框并行完成图像准备与单次 PNG 编码，待用户点击保存后直接复用字节落盘与归档。
            let (path_tx, path_rx) = mpsc::sync_channel::<Option<PathBuf>>(1);
            spawn_save_image_worker(snapshot, rect, corner_radius, path_rx);

            #[cfg(target_os = "windows")]
            {
                let _ = owner;
                let topmost_guard = crate::pin::SaveDialogTopmostGuard::enter();
                let spawned = std::thread::Builder::new()
                    .name("rustpin-capture-save-dialog".into())
                    .spawn(move || {
                        let selected_path = match pick_save_png_path(WindowHandle::NONE) {
                            Ok(path) => path,
                            Err(err) => {
                                error!("failed to open save PNG dialog: {err}");
                                toast::show_pill_error(format!("打开保存对话框失败：{err}"));
                                None
                            }
                        };
                        drop(topmost_guard);
                        let _ = path_tx.send(selected_path);
                    });
                if let Err(err) = spawned {
                    error!("failed to spawn capture save dialog thread: {err}");
                    toast::show_pill_error(format!("打开保存对话框失败：{err}"));
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                let selected_path = match pick_save_png_path(owner) {
                    Ok(path) => path,
                    Err(err) => {
                        error!("failed to open save PNG dialog: {err}");
                        toast::show_pill_error(format!("打开保存对话框失败：{err}"));
                        None
                    }
                };
                let _ = path_tx.send(selected_path);
            }

            if editing_pin.is_none() {
                with_controller_mut(|c| c.remember_selection(rect));
            }
        }
        CaptureOutcome::QuickSaveImage(rect) => {
            let save_params = with_controller_mut(|c| {
                if editing_pin.is_none() {
                    c.remember_selection(rect);
                }
                (
                    crate::record_ui::record_output_dir(&c.config),
                    c.config.render_save_name_stem(),
                )
            });
            if let Some((save_dir, stem)) = save_params {
                spawn_quick_save_image_worker(snapshot, rect, corner_radius, save_dir, stem);
            } else {
                drop_snapshot_async(snapshot);
            }
        }
        CaptureOutcome::PinImage(rect) => {
            if editing_pin.is_none() {
                with_controller_mut(|c| c.remember_selection(rect));
            }
            let Some(cropped) = capture_image(snapshot, rect) else {
                return;
            };
            // 历史缩略图按当前圆角归档，而桌面贴图本体保持原始未裁切像素，
            // 由 PinWindow 按统一的 pin_corner_radius 实时渲染圆角与边框（支持后续随时增减或归零）。
            if corner_radius > 0 {
                let mut archived = cropped.clone();
                rustpin_core::apply_corner_radius_mask(&mut archived, corner_radius);
                with_controller_mut(|c| {
                    c.archive_capture(&archived, HistoryCategory::Pin, "贴图", true)
                });
            } else {
                with_controller_mut(|c| {
                    c.archive_capture(&cropped, HistoryCategory::Pin, "贴图", true)
                });
            }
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
        CaptureOutcome::PinTranslatedImage(rect) => {
            let Some(cropped) = capture_image(snapshot, rect) else {
                return;
            };
            with_controller_mut(|c| {
                c.archive_capture(&cropped, HistoryCategory::Pin, "贴图 · 译文", true)
            });
            with_controller(|c| c.spawn_pin(cropped));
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
            match translate_ui::spawn_translate_window(cropped, ocr_cfg, trans_cfg, true) {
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

pub(super) fn open_save_directory(path: &std::path::Path) {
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

pub(super) fn current_cursor_pos_fallback(monitors: &[rustpin_core::MonitorInfo]) -> PhysicalPoint {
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

pub(super) fn capture_image(snapshot: CapturedFrame, rect: PhysicalRect) -> Option<CapturedFrame> {
    if snapshot.bounds == rect {
        Some(snapshot)
    } else {
        snapshot.crop_global(rect)
    }
}

/// 将贴图原分辨率画面贴合到桌面快照中（尽量保持原位置并限制在虚拟桌面内），返回预选区域。
pub(super) fn place_frame_onto_snapshot(
    snapshot: &mut CapturedFrame,
    pin: &CapturedFrame,
) -> PhysicalRect {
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
mod tests {
    use super::*;
    use crate::history::HistoryStore;

    #[test]
    fn prepare_save_image_crops_masks_and_archives_without_reencoding() {
        let w = 16u32;
        let h = 16u32;
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for px in bgra.as_chunks_mut::<4>().0 {
            *px = [20, 120, 220, 255];
        }
        let snapshot = CapturedFrame::new(PhysicalRect::new(0, 0, w, h), bgra).unwrap();
        let rect = PhysicalRect::new(2, 2, 12, 10);

        let prepared = prepare_save_image(snapshot, rect, 4)
            .expect("prepare should succeed")
            .expect("crop rect should be valid");
        assert_eq!(prepared.width, 12);
        assert_eq!(prepared.height, 10);
        assert!(!prepared.png_bytes.is_empty());
        assert!(prepared.thumb_png.is_some());

        let decoded = CapturedFrame::decode_png(PhysicalPoint::new(0, 0), &prepared.png_bytes)
            .expect("prepared PNG should decode");
        assert_eq!(decoded.width(), 12);
        assert_eq!(decoded.height(), 10);
        // 圆角裁切后最外侧角点应变为透明，中心像素保持不透明。
        assert_eq!(decoded.bgra[3], 0);
        let center_off = ((5 * 12) + 6) * 4;
        assert_eq!(decoded.bgra[center_off + 3], 255);

        let temp_dir = std::env::temp_dir().join(format!(
            "rustpin_save_prepare_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let mut store = HistoryStore::open(temp_dir.clone());
        let entry = store
            .record_prepared_image(prepared, HistoryCategory::Screenshot, "截图 · 保存")
            .expect("prepared archive should persist");
        assert_eq!(entry.width, 12);
        assert_eq!(entry.height, 10);
        assert!(entry.path.is_file());
        assert!(entry.thumb_path.as_ref().is_some_and(|p| p.is_file()));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
