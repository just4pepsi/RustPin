//! 蒙层工具栏动作、内联 OCR/翻译、二维码扫描、贴图滚动与结果回收逻辑。

use std::sync::atomic::Ordering;
use std::sync::Arc;

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect};
use rustpin_platform::write_text_to_clipboard;

use crate::session::{
    CaptureOutcome, DragMode, OcrOverlayMode, StylePopover, ToolbarAction, ToolbarMenu,
};

use super::{OverlayResult, OverlayShared};

impl OverlayShared {
    pub(super) fn pin_view_offset(&self) -> PhysicalPoint {
        let Some(core) = &self.core else {
            return PhysicalPoint::default();
        };
        if let Some((viewport, visible)) = core.pin_viewport.as_ref().zip(core.session.selection) {
            PhysicalPoint::new(
                visible.x - viewport.screen_rect.x,
                visible.y - viewport.screen_rect.y,
            )
        } else {
            PhysicalPoint::default()
        }
    }

    pub(super) fn scroll_pin_view(&mut self, dx: i32, dy: i32) {
        let Some(core) = &mut self.core else {
            return;
        };
        if core.session.drag != DragMode::Idle || core.session.color_picker.is_some() {
            return;
        }
        let Some((viewport, visible)) = core.pin_viewport.as_ref().zip(core.session.selection)
        else {
            return;
        };
        let target = PhysicalRect::new(
            visible.x.saturating_add(dx),
            visible.y.saturating_add(dy),
            visible.width,
            visible.height,
        )
        .clamp_within(&viewport.frame.bounds);
        if visible == target {
            return;
        }

        // 保留画布坐标，只移动显示器的绘制原点和视口，标注在滚动前后始终指向同一原图像素。
        let (dx, dy) = (target.x - visible.x, target.y - visible.y);
        let session = &mut core.session;
        session.monitors[0].bounds = session.monitors[0].bounds.translated(dx, dy);
        session.snapshot.bounds = session.snapshot.bounds.translated(dx, dy);
        session.selection = Some(target);
        viewport.copy_visible_pixels(&mut session.snapshot, target);
        session.on_mouse_move(PhysicalPoint::new(
            session.cursor.x + dx,
            session.cursor.y + dy,
        ));
        self.mark_dirty();
    }

    pub(super) fn cancel_ocr_overlay(&mut self) {
        self.ocr_epoch = self.ocr_epoch.wrapping_add(1);
        if let Some(s) = self.session_mut() {
            s.ocr_overlay.reset();
        }
    }

    pub(super) fn start_inline_ocr(&mut self, auto_translate: bool) {
        let Some(core) = &mut self.core else {
            return;
        };
        let Some(sel) = core.session.selection else {
            return;
        };
        if sel.width < 8 || sel.height < 8 {
            return;
        }
        let Some(cropped) = core.session.snapshot.crop_global(sel) else {
            return;
        };
        core.session.canvas.active_tool = None;
        core.session.style_popover = StylePopover::None;
        core.session.toolbar_menu = ToolbarMenu::None;
        self.ocr_epoch = self.ocr_epoch.wrapping_add(1);
        let epoch = self.ocr_epoch;
        core.session.ocr_overlay.begin_ocr(sel, auto_translate);
        let ocr_cfg = self.ocr_config.clone();
        let pending = Arc::clone(&self.pending_ocr);
        let cancel = Arc::clone(&self.snap_cancel);
        let id = self.id;
        std::thread::spawn(move || {
            let result = match rustpin_ocr::OcrManager::new(ocr_cfg)
                .recognize_with_auto_refresh(&cropped)
            {
                Ok((res, _, updated)) => {
                    if let Some(detected) = updated {
                        crate::controller_bus::send(
                            crate::controller_bus::ControllerMsg::LocalOcrPathsUpdated(detected),
                        );
                    }
                    Ok(res)
                }
                Err(e) => Err(e.to_string()),
            };
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            if let Ok(mut guard) = pending.lock() {
                *guard = Some((epoch, result));
            }
            crate::settings_ui::wake_overlay(id);
        });
        self.mark_dirty();
    }

    pub(super) fn start_inline_translation(&mut self) {
        let Some(core) = &mut self.core else {
            return;
        };
        if core
            .session
            .ocr_overlay
            .source_full_text()
            .trim()
            .is_empty()
        {
            return;
        }
        if core.session.ocr_overlay.switch_to_translated_if_cached() {
            self.mark_dirty();
            return;
        }
        self.ocr_epoch = self.ocr_epoch.wrapping_add(1);
        let epoch = self.ocr_epoch;
        core.session.ocr_overlay.begin_translate();
        let trans_cfg = self.translate_config.clone();
        let full_text = core.session.ocr_overlay.source_full_text().to_string();
        let pending = Arc::clone(&self.pending_trans);
        let cancel = Arc::clone(&self.snap_cancel);
        let id = self.id;
        std::thread::spawn(move || {
            let output = crate::translate_ui::run_translation(&trans_cfg, &full_text);
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            if let Ok(mut guard) = pending.lock() {
                *guard = Some((epoch, output));
            }
            crate::settings_ui::wake_overlay(id);
        });
        self.mark_dirty();
    }

    /// 触发「文字识别（OCR）」浮层：仅识别并停留在原文划选视图，不自动翻译。
    pub(super) fn activate_inline_ocr(&mut self) {
        let Some((mode, auto_trans)) = self
            .session()
            .map(|s| (s.ocr_overlay.mode, s.ocr_overlay.auto_translate))
        else {
            return;
        };
        match mode {
            OcrOverlayMode::Hidden => self.start_inline_ocr(false),
            OcrOverlayMode::Source => {
                self.cancel_ocr_overlay();
                self.mark_dirty();
            }
            OcrOverlayMode::Translated => {
                if let Some(s) = self.session_mut() {
                    s.ocr_overlay.switch_to_source();
                }
                self.mark_dirty();
            }
            OcrOverlayMode::LoadingOcr if auto_trans => {
                if let Some(s) = self.session_mut() {
                    s.ocr_overlay.auto_translate = false;
                }
                self.mark_dirty();
            }
            OcrOverlayMode::LoadingTranslate => {
                // 丢弃正在进行的翻译请求，回退展示已识别原文。
                self.ocr_epoch = self.ocr_epoch.wrapping_add(1);
                if let Some(s) = self.session_mut() {
                    s.ocr_overlay.switch_to_source();
                }
                self.mark_dirty();
            }
            OcrOverlayMode::LoadingOcr => {}
        }
    }

    /// 触发「翻译」浮层：识别完成后自动接续翻译并直达译文视图。
    pub(super) fn activate_inline_translate(&mut self) {
        let Some((mode, auto_trans)) = self
            .session()
            .map(|s| (s.ocr_overlay.mode, s.ocr_overlay.auto_translate))
        else {
            return;
        };
        match mode {
            OcrOverlayMode::Hidden => self.start_inline_ocr(true),
            OcrOverlayMode::Source => self.start_inline_translation(),
            OcrOverlayMode::Translated => {
                self.cancel_ocr_overlay();
                self.mark_dirty();
            }
            OcrOverlayMode::LoadingOcr if !auto_trans => {
                if let Some(s) = self.session_mut() {
                    s.ocr_overlay.auto_translate = true;
                }
                self.mark_dirty();
            }
            OcrOverlayMode::LoadingOcr | OcrOverlayMode::LoadingTranslate => {}
        }
    }

    pub(super) fn copy_ocr_overlay_text(&mut self) {
        let Some((text, label)) = self.session().map(|s| {
            (
                s.ocr_overlay.selected_text(),
                s.ocr_overlay.copy_toast_label().to_string(),
            )
        }) else {
            return;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            crate::toast::show_pill_error("没有可复制的文字".into());
            return;
        }
        if write_text_to_clipboard(trimmed).is_ok() {
            crate::toast::show_pill_success(label);
            // 复制识别/译文后关闭截图蒙层。
            self.finish(CaptureOutcome::Cancelled);
        } else {
            crate::toast::show_pill_error("写入剪贴板失败".into());
        }
    }

    /// 选区定型后异步裁剪选区像素并在后台线程扫描二维码，旧请求通过 `qr_epoch` 自动丢弃。
    pub(super) fn schedule_qr_scan(&mut self) {
        self.qr_epoch = self.qr_epoch.wrapping_add(1);
        let Some(core) = &mut self.core else {
            return;
        };
        core.session.clear_qr();
        if core.session.quick_copy_mode
            || core.session.record_select_mode
            || core.pin_viewport.is_some()
        {
            return;
        }
        let Some(sel) = core.session.selection else {
            return;
        };
        if sel.width < 24 || sel.height < 24 {
            return;
        }
        let Some(cropped) = core.session.snapshot.crop_global(sel) else {
            return;
        };
        let epoch = self.qr_epoch;
        let pending = Arc::clone(&self.pending_qr);
        let cancel = Arc::clone(&self.snap_cancel);
        let id = self.id;
        std::thread::spawn(move || {
            let results =
                rustpin_ocr::decode_qr_bgra(&cropped.bgra, cropped.width(), cropped.height());
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            if let Ok(mut guard) = pending.lock() {
                *guard = Some((epoch, results));
            }
            crate::settings_ui::wake_overlay(id);
        });
    }

    /// 在当前翻译浮层正上方直接贴出原图，保持翻译页面不关闭以便上下对照。
    pub(super) fn pin_original_above_overlay(&mut self, monitor_index: usize) {
        let Some(core) = &self.core else {
            return;
        };
        let sel = core.session.ocr_overlay.selection;
        if sel.is_empty() {
            return;
        }
        let Some(mut cropped) = core.session.snapshot.crop_global(sel) else {
            return;
        };
        let (mb, scale) = core
            .session
            .monitors
            .get(monitor_index)
            .or_else(|| core.session.monitors.first())
            .map(|m| (m.bounds, m.scale_factor()))
            .unwrap_or((core.session.snapshot.bounds, 1.0));
        let target = core.session.ocr_overlay.pin_original_rect(mb, scale);
        cropped.bounds.x = target.x;
        cropped.bounds.y = target.y;
        self.pin_frame_request = Some(cropped);
        crate::toast::show_pill_success("已贴图原图".into());
    }

    pub(super) fn execute_toolbar_action(&mut self, action: ToolbarAction) {
        match action {
            ToolbarAction::Ocr => self.activate_inline_ocr(),
            ToolbarAction::Translate => self.activate_inline_translate(),
            ToolbarAction::Pin => {
                let translated_sel = self.session().and_then(|s| {
                    (s.ocr_overlay.mode == OcrOverlayMode::Translated
                        && !s.ocr_overlay.selection.is_empty())
                    .then_some(s.ocr_overlay.selection)
                });
                if let Some(sel) = translated_sel {
                    self.finish(CaptureOutcome::PinTranslatedImage(sel));
                } else if let Some(outcome) = self
                    .session_mut()
                    .and_then(|s| s.trigger_toolbar(ToolbarAction::Pin))
                {
                    self.finish(outcome);
                } else {
                    self.mark_dirty();
                }
            }
            ToolbarAction::QrCopy => {
                if let Some(session) = self.session_mut() {
                    if let Some(qr) = session.current_qr() {
                        if write_text_to_clipboard(&qr.text).is_ok() {
                            session.qr_copied = true;
                        }
                    }
                }
                self.mark_dirty();
            }
            ToolbarAction::QrOpenUrl => {
                let safe_url = self.session().and_then(|s| {
                    s.current_qr()
                        .filter(|qr| qr.is_url && rustpin_ocr::is_safe_http_url(&qr.text))
                        .map(|qr| qr.text.clone())
                });
                if let Some(url) = safe_url {
                    self.open_url_request = Some(url);
                    self.finish(CaptureOutcome::Cancelled);
                    return;
                }
                self.mark_dirty();
            }
            other => {
                let outcome = self.session_mut().and_then(|s| s.trigger_toolbar(other));
                if let Some(outcome) = outcome {
                    self.finish(outcome);
                } else {
                    self.mark_dirty();
                }
            }
        }
    }

    pub(super) fn take_result(&mut self) -> Option<OverlayResult> {
        self.snap_cancel.store(true, Ordering::Relaxed);
        let mut core = self.core.take()?;
        let outcome = self.outcome.take();
        let prefs = core.session.export_annotation_prefs();
        let corner_level = core.session.capture_corner_radius;
        let next_capture_cursor = core.session.cursor_pref_next;
        let save_quick_mode = core.session.save_mode == crate::session::SaveMode::QuickSave;
        let mut snapshot = core.pin_viewport.take().map_or_else(
            || {
                std::mem::replace(
                    &mut core.session.snapshot,
                    CapturedFrame {
                        bounds: PhysicalRect::default(),
                        bgra: Vec::new(),
                    },
                )
            },
            |view| view.frame,
        );
        if !matches!(outcome, None | Some(CaptureOutcome::Cancelled)) {
            if core.session.show_cursor {
                if let Some(cursor) = &core.session.captured_cursor {
                    cursor.composite_onto_frame(&mut snapshot);
                }
            }
            core.session.canvas.composite_onto_frame(&mut snapshot);
        }
        if let Some(CaptureOutcome::PinTranslatedImage(sel)) = outcome {
            if let Some(cropped) = snapshot.crop_global(sel) {
                if let Some(layout) = &core.session.ocr_overlay.trans_layout {
                    snapshot = layout.composite_onto_frame(
                        &cropped,
                        core.session.ocr_overlay.trans_scroll_y,
                        core.session.ocr_overlay.trans_scale,
                    );
                } else {
                    snapshot = cropped;
                }
            }
        }
        // 将多显示器压暗缓存等大块内存移至后台线程释放，避免按 Esc 退出时主线程被堆释放阻塞。
        if !core.monitors.is_empty() {
            let monitors = std::mem::take(&mut core.monitors);
            let _ = std::thread::Builder::new()
                .name("rustpin-drop-overlay".into())
                .spawn(move || drop(monitors));
        }
        Some(OverlayResult {
            snapshot,
            outcome,
            annotation_prefs: prefs,
            corner_level,
            next_capture_cursor,
            save_quick_mode,
        })
    }
}
