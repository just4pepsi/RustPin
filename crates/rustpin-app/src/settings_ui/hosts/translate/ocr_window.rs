//! Slint 文字识别与翻译窗口宿主模块。

use crate::settings_ui::bridge::*;

pub(in crate::settings_ui) fn bgra_to_slint_image(w: u32, h: u32, bgra: &[u8]) -> slint::Image {
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w == 0 || h == 0 || bgra.len() < expected {
        return slint::Image::default();
    }
    // 直接写入 Slint 像素缓冲并使用无分支 u32 位运算交换 R/B，避免中间 Vec<u8> 与二次 memcpy。
    let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    let dst = buf.make_mut_bytes();
    for (src, out) in bgra[..expected]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
    {
        let px = u32::from_le_bytes(*src);
        let rgba = (px & 0x0000_FF00)
            | ((px & 0x00FF_0000) >> 16)
            | ((px & 0x0000_00FF) << 16)
            | 0xFF00_0000;
        *out = rgba.to_le_bytes();
    }
    slint::Image::from_rgba8(buf)
}

fn frame_to_slint_image(frame: &rustpin_core::CapturedFrame) -> slint::Image {
    bgra_to_slint_image(frame.width(), frame.height(), &frame.bgra)
}

fn sync_translate_ui(win: &TranslateWindow, st: &crate::translate_ui::TranslateState) {
    let title = if st.provider.is_empty() {
        "RustPin 文字识别与翻译 · 识别中...".to_string()
    } else {
        format!("RustPin 文字识别与翻译 · {}", st.provider)
    };
    win.set_window_title(title.into());
    win.set_has_words(st.has_words());
    win.set_has_source_text(!st.source_full_text().trim().is_empty());
    win.set_has_translated_text(!st.trans_failed && !st.full_translated.trim().is_empty());
    win.set_trans_failed(st.trans_failed);
    win.set_ocr_loading(st.ocr_loading);
    win.set_trans_loading(st.trans_loading);
    win.set_show_compare_pane(st.show_compare_pane);
    win.set_show_translation_pane(st.show_translation_pane);
    win.set_trans_overlay_active(st.trans_overlay_active());
    win.set_trans_content_ratio(st.trans_content_ratio());
    win.set_source_text(st.source_display_text().into());
    win.set_translated_text(st.translated_display_text().into());
    let (status_text, is_err) = st.status_info();
    win.set_status_text(status_text.into());
    win.set_status_is_error(is_err);
    win.set_toast_text(st.toast.unwrap_or("").into());
    win.set_copy_btn_label(st.copy_button_label().into());

    let highlight_boxes: Vec<TranslateHighlightBox> = st
        .selection_highlight_rects()
        .into_iter()
        .map(|r| TranslateHighlightBox {
            nx: r.x,
            ny: r.y,
            nw: r.w,
            nh: r.h,
        })
        .collect();
    win.set_highlight_boxes(slint::ModelRc::new(slint::VecModel::from(highlight_boxes)));

    if let Some(hr) = st.hovered_line_norm_rect() {
        win.set_hover_visible(true);
        win.set_hover_nx(hr.x);
        win.set_hover_ny(hr.y);
        win.set_hover_nw(hr.w);
        win.set_hover_nh(hr.h);
    } else {
        win.set_hover_visible(false);
    }

    if let Some(cr) = st.caret_norm_rect() {
        win.set_caret_visible(true);
        win.set_caret_nx(cr.x);
        win.set_caret_ny(cr.y);
        win.set_caret_nh(cr.h);
    } else {
        win.set_caret_visible(false);
    }
}

fn ensure_translate_loading_timer() {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        let any_loading = ctx.translate_wins.values().any(|s| {
            let st = s.state.borrow();
            st.ocr_loading || st.trans_loading
        });
        if any_loading {
            if !ctx.translate_loading_timer.running() {
                ctx.translate_loading_timer.start(
                    slint::TimerMode::Repeated,
                    std::time::Duration::from_millis(160),
                    || {
                        SLINT_CTX.with(|inner| {
                            let b = inner.borrow();
                            let Some(c) = b.as_ref() else {
                                return;
                            };
                            let mut still_loading = false;
                            for slot in c.translate_wins.values() {
                                let mut st = slot.state.borrow_mut();
                                if st.ocr_loading || st.trans_loading {
                                    st.loading_frame = st.loading_frame.wrapping_add(1);
                                    still_loading = true;
                                    if let Some(w) = slot.win.upgrade() {
                                        let (txt, is_err) = st.status_info();
                                        w.set_status_text(txt.into());
                                        w.set_status_is_error(is_err);
                                    }
                                }
                            }
                            if !still_loading {
                                c.translate_loading_timer.stop();
                            }
                        });
                    },
                );
            }
        } else {
            ctx.translate_loading_timer.stop();
        }
    });
}

fn spawn_translate_worker(id: u64, st: &mut crate::translate_ui::TranslateState, force: bool) {
    if !force && !st.needs_translation() {
        return;
    }
    if st.trans_loading || st.source_full_text().trim().is_empty() {
        return;
    }
    st.trans_loading = true;
    st.trans_failed = false;
    st.full_translated.clear();
    st.line_translations.clear();
    st.trans_layout = None;
    st.translated_frame = None;
    st.trans_flow = crate::ocr_layout::OcrTextFlow::default();
    let translate_config = st.translate_config.clone();
    let full_text = st.source_full_text().to_string();
    thread::spawn(move || {
        let result = crate::translate_ui::run_translation(&translate_config, &full_text);
        send_ui_cmd(UiCmd::TranslateTextDone { id, result });
    });
}

fn close_translate_on_slint_thread(id: u64) {
    let removed = SLINT_CTX.with(|slot| {
        slot.borrow_mut()
            .as_mut()
            .and_then(|ctx| ctx.translate_wins.remove(&id))
    });
    if let Some(entry) = removed {
        if let Some(w) = entry.win.upgrade() {
            let _ = w.hide();
        }
        TRANSLATE_ACTIVE_COUNT.fetch_sub(1, Ordering::Relaxed);
        ensure_translate_loading_timer();
        crate::memory::reclaim_after_transient_close();
    }
}

pub(in crate::settings_ui) fn open_translate_on_slint_thread(req: TranslateOpenRequest) {
    let id = req.id;
    let win = match TranslateWindow::new() {
        Ok(w) => w,
        Err(err) => {
            error!("创建 TranslateWindow 失败: {err}");
            TRANSLATE_ACTIVE_COUNT.fetch_sub(1, Ordering::Relaxed);
            return;
        }
    };

    let fw = req.frame.width();
    let fh = req.frame.height();
    let frame_for_ocr = req.frame.clone();
    let img = frame_to_slint_image(&req.frame);
    let state_rc = std::rc::Rc::new(RefCell::new(crate::translate_ui::TranslateState::new(
        req.frame,
        req.translate_config,
        req.auto_translate,
    )));

    // 根据原图与主屏逻辑尺寸设置舒适的初始窗口大小
    win.set_source_image(img);
    win.set_img_src_w(fw.max(1) as f32);
    win.set_img_src_h(fh.max(1) as f32);
    win.set_dark_mode(theme::is_dark());
    sync_palette(&win.global::<Palette>());
    apply_window_dark_titlebar(win.window(), theme::is_dark());
    let (init_w, init_h) = (
        (fw as f32 + 410.0).clamp(860.0, 1320.0),
        (fh as f32 + 130.0).clamp(500.0, 840.0),
    );
    win.window()
        .set_size(slint::WindowSize::Logical(slint::LogicalSize::new(
            init_w, init_h,
        )));

    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_copy_selection(move || {
            let mut st = st_rc.borrow_mut();
            let text = st.selected_text();
            if !text.trim().is_empty() && write_text_to_clipboard(&text).is_ok() {
                st.toast = Some(st.copy_toast_label());
                if let Some(w) = weak.upgrade() {
                    w.set_toast_text(st.toast.unwrap_or("").into());
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_copy_source(move || {
            let mut st = st_rc.borrow_mut();
            if !st.source_full_text().trim().is_empty()
                && write_text_to_clipboard(st.source_full_text()).is_ok()
            {
                st.toast = Some("已复制识别原文");
                if let Some(w) = weak.upgrade() {
                    w.set_toast_text(st.toast.unwrap_or("").into());
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_copy_translated(move || {
            let mut st = st_rc.borrow_mut();
            if !st.trans_failed
                && !st.full_translated.trim().is_empty()
                && write_text_to_clipboard(&st.full_translated).is_ok()
            {
                st.toast = Some("已复制翻译结果");
                if let Some(w) = weak.upgrade() {
                    w.set_toast_text(st.toast.unwrap_or("").into());
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_toggle_translate(move || {
            let mut st = st_rc.borrow_mut();
            if !st.source_full_text().trim().is_empty() {
                st.show_translation_pane = !st.show_translation_pane;
                if st.show_translation_pane {
                    st.show_compare_pane = true;
                    spawn_translate_worker(id, &mut st, false);
                }
                st.toast = None;
                if let Some(w) = weak.upgrade() {
                    sync_translate_ui(&w, &st);
                }
            }
            drop(st);
            ensure_translate_loading_timer();
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_retry_translate(move || {
            let mut st = st_rc.borrow_mut();
            spawn_translate_worker(id, &mut st, true);
            st.toast = None;
            if let Some(w) = weak.upgrade() {
                sync_translate_ui(&w, &st);
            }
            drop(st);
            ensure_translate_loading_timer();
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_toggle_overlay(move || {
            let mut st = st_rc.borrow_mut();
            if !st.source_full_text().trim().is_empty() {
                st.show_translation_overlay = !st.show_translation_overlay;
                if st.show_translation_overlay {
                    spawn_translate_worker(id, &mut st, false);
                }
                st.toast = None;
                if let Some(w) = weak.upgrade() {
                    sync_translate_ui(&w, &st);
                }
            }
            drop(st);
            ensure_translate_loading_timer();
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_toggle_compare(move || {
            let mut st = st_rc.borrow_mut();
            st.show_compare_pane = !st.show_compare_pane;
            st.toast = None;
            if let Some(w) = weak.upgrade() {
                sync_translate_ui(&w, &st);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_pin_original(move || {
            let mut frame = st_rc.borrow().pin_original_frame();
            if let Some(w) = weak.upgrade() {
                let pos = w.window().position();
                let above_y = pos.y - frame.height() as i32 - 12;
                if above_y >= 8 {
                    frame.bounds.x = pos.x.max(8);
                    frame.bounds.y = above_y;
                }
            }
            if crate::pin::spawn_pin_window(frame).is_ok() {
                let mut st = st_rc.borrow_mut();
                st.toast = Some("已贴图原图");
                if let Some(w) = weak.upgrade() {
                    w.set_toast_text("已贴图原图".into());
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_hover_move(move |nx, ny| {
            let mut st = st_rc.borrow_mut();
            if st.hover_at(nx, ny) {
                if let Some(w) = weak.upgrade() {
                    if let Some(hr) = st.hovered_line_norm_rect() {
                        w.set_hover_visible(true);
                        w.set_hover_nx(hr.x);
                        w.set_hover_ny(hr.y);
                        w.set_hover_nw(hr.w);
                        w.set_hover_nh(hr.h);
                    } else {
                        w.set_hover_visible(false);
                    }
                }
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_drag_start(move |nx, ny| {
            let mut st = st_rc.borrow_mut();
            st.begin_drag(nx, ny);
            if let Some(w) = weak.upgrade() {
                sync_translate_ui(&w, &st);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_drag_move(move |nx, ny| {
            let mut st = st_rc.borrow_mut();
            st.move_drag(nx, ny);
            if let Some(w) = weak.upgrade() {
                sync_translate_ui(&w, &st);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_drag_end(move || {
            let mut st = st_rc.borrow_mut();
            st.end_drag();
            if let Some(w) = weak.upgrade() {
                sync_translate_ui(&w, &st);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_double_click_at(move |nx, ny| {
            let mut st = st_rc.borrow_mut();
            st.select_line_at(nx, ny);
            if let Some(w) = weak.upgrade() {
                sync_translate_ui(&w, &st);
            }
        });
    }
    {
        let weak = win.as_weak();
        let st_rc = state_rc.clone();
        win.on_select_all(move || {
            let mut st = st_rc.borrow_mut();
            st.select_all();
            if let Some(w) = weak.upgrade() {
                sync_translate_ui(&w, &st);
            }
        });
    }
    win.on_escape_pressed(move || {
        close_translate_on_slint_thread(id);
    });
    win.window().on_close_requested(move || {
        close_translate_on_slint_thread(id);
        slint::CloseRequestResponse::HideWindow
    });

    sync_translate_ui(&win, &state_rc.borrow());
    let weak = win.as_weak();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow_mut().as_mut() {
            ctx.translate_wins.insert(
                id,
                TranslateSlot {
                    win: weak,
                    state: state_rc,
                },
            );
        }
    });
    let _ = win.show();
    ensure_translate_loading_timer();

    let ocr_config = req.ocr_config;
    thread::spawn(move || {
        let ocr = rustpin_ocr::OcrManager::new(ocr_config);
        let configured_name = ocr.active_engine().name().to_string();
        let (provider, result) = match ocr.recognize_with_auto_refresh(&frame_for_ocr) {
            Ok((res, used_provider, updated)) => {
                if let Some(detected) = updated {
                    controller_bus::send(ControllerMsg::LocalOcrPathsUpdated(detected));
                }
                (used_provider, Ok(res))
            }
            Err(e) => (configured_name, Err(e.to_string())),
        };
        send_ui_cmd(UiCmd::TranslateOcrDone {
            id,
            provider,
            result,
        });
    });
}

pub(in crate::settings_ui) fn refresh_translate_theme_on_slint_thread() {
    let dark = theme::is_dark();
    SLINT_CTX.with(|slot| {
        if let Some(ctx) = slot.borrow().as_ref() {
            for entry in ctx.translate_wins.values() {
                if let Some(win) = entry.win.upgrade() {
                    win.set_dark_mode(dark);
                    sync_palette(&win.global::<Palette>());
                    apply_window_dark_titlebar(win.window(), dark);
                }
            }
        }
    });
}

pub(in crate::settings_ui) fn handle_translate_ocr_done(
    id: u64,
    provider: String,
    result: Result<rustpin_ocr::OcrResult, String>,
) {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        let Some(entry) = ctx.translate_wins.get(&id) else {
            return;
        };
        let mut st = entry.state.borrow_mut();
        st.apply_ocr_result(provider, result);
        if st.auto_translate && st.ocr_error.is_none() && !st.source_full_text().trim().is_empty() {
            st.auto_translate = false;
            st.show_translation_pane = true;
            st.show_compare_pane = true;
            spawn_translate_worker(id, &mut st, false);
        }
        if let Some(w) = entry.win.upgrade() {
            sync_translate_ui(&w, &st);
        }
    });
    ensure_translate_loading_timer();
}

pub(in crate::settings_ui) fn handle_translate_text_done(
    id: u64,
    result: Result<crate::translate_ui::TranslationOutput, String>,
) {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        let Some(entry) = ctx.translate_wins.get(&id) else {
            return;
        };
        let mut st = entry.state.borrow_mut();
        st.apply_translation_result(result);
        if let Some(w) = entry.win.upgrade() {
            if let Some(tf) = &st.translated_frame {
                w.set_translated_image(frame_to_slint_image(tf));
            } else {
                w.set_translated_image(slint::Image::default());
            }
            sync_translate_ui(&w, &st);
        }
    });
    ensure_translate_loading_timer();
}
