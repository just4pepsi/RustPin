//! 设置中心文字识别（OCR）与翻译配置回调绑定。

use std::cell::RefCell;
use std::rc::Rc;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::thread;

use rustpin_ocr::{
    detect_local_ocr_paths, language_display_label, model_download_urls, normalize_language_code,
    test_translation, AiApiProtocol, AiVisionOcrConfig, AiVisionOcrEngine,
};
use rustpin_platform::{pick_file_dialog, pick_folder_dialog, WindowHandle};
use slint::ComponentHandle;

use crate::config::AppConfig;

use crate::settings_ui::bridge::{
    controller_bus, request_save, send_ui_cmd, ControllerMsg, SettingsWindow, UiCmd,
    DETECT_OCR_BUSY, PP_OCR_DOWNLOADING,
};
use crate::settings_ui::hosts::translate::quick::{
    bind_settings_quick_translate_callbacks, sync_settings_target_lang,
};
use crate::settings_ui::settings::settings_helpers::{
    apply_config_to_ui, build_lang_options_model, format_bytes_mb, open_folder,
};

pub(in crate::settings_ui::settings) fn bind_ocr_and_translate_callbacks(
    win: &SettingsWindow,
    state: &Rc<RefCell<AppConfig>>,
) {
    // OCR 自动检测路径 & 路径管理
    {
        let win_weak = win.as_weak();
        win.on_detect_local_ocr(move || {
            if DETECT_OCR_BUSY.swap(true, Ordering::SeqCst) {
                return;
            }
            if let Some(w) = win_weak.upgrade() {
                w.set_local_ocr_detecting(true);
            }
            thread::spawn(move || {
                let detected = detect_local_ocr_paths();
                send_ui_cmd(UiCmd::LocalOcrDetected(detected));
            });
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_browse_ocr_path(move |kind| {
            let picked = match kind.as_str() {
                "dir" => pick_folder_dialog(WindowHandle::NONE, "选择本地 OCR 模型目录", None),
                _ => pick_file_dialog(
                    WindowHandle::NONE,
                    "选择 OCR 可执行文件",
                    "可执行文件 (*.exe)\0*.exe\0所有文件 (*.*)\0*.*\0\0",
                    None,
                ),
            };
            if let Some(path) = picked {
                let val = path.to_string_lossy().into_owned();
                let mut cfg = st.borrow_mut();
                match kind.as_str() {
                    "dir" => cfg.local_ocr_dir = val,
                    _ => cfg.local_ocr_exe = val,
                }
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned.clone());
                if let Some(w) = win_weak.upgrade() {
                    apply_config_to_ui(&w, &cloned);
                }
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_open_ocr_dir(move || {
            let raw = st.borrow().local_ocr_dir.trim().to_string();
            if raw.is_empty() {
                return;
            }
            let dir = PathBuf::from(raw);
            if dir.is_dir() {
                open_folder(&dir);
            } else if let Some(w) = win_weak.upgrade() {
                w.set_notice_text("目录不存在".into());
                w.set_notice_is_error(true);
            }
        });
    }

    // 离线 OCR 模型目录与下载
    {
        let st = state.clone();
        win.on_open_pp_ocr_models_dir(move || {
            let size = st.borrow().pp_ocr_model_size.clone();
            let dir = AppConfig::pp_ocr_models_dir(&size);
            open_folder(&dir);
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_download_pp_ocr(move || {
            if PP_OCR_DOWNLOADING.swap(true, Ordering::SeqCst) {
                return;
            }
            let size = if st.borrow().pp_ocr_model_size == "small" {
                "small".to_string()
            } else {
                "tiny".to_string()
            };
            let model_dir = AppConfig::pp_ocr_models_dir(&size);
            {
                let mut cfg = st.borrow_mut();
                cfg.pp_ocr_models = model_dir.to_string_lossy().into_owned();
                let cloned = cfg.clone();
                drop(cfg);
                request_save(cloned);
            }
            if let Some(w) = win_weak.upgrade() {
                w.set_pp_ocr_downloading(true);
                w.set_pp_ocr_ready(false);
                w.set_pp_ocr_models_dir(model_dir.to_string_lossy().into_owned().into());
                w.set_pp_ocr_status(format!("正在下载离线 OCR ({size}) 模型…").into());
            }
            thread::spawn(move || {
                let result = (|| -> Result<String, String> {
                    let parent = model_dir
                        .parent()
                        .ok_or_else(|| "模型目录没有有效的父目录".to_string())?
                        .to_path_buf();
                    std::fs::create_dir_all(&parent)
                        .map_err(|e| format!("创建模型目录失败：{e}"))?;
                    let stage = parent.join(format!(".ppocr-{}-download", std::process::id()));
                    if stage.exists() {
                        let _ = std::fs::remove_dir_all(&stage);
                    }
                    std::fs::create_dir_all(&stage)
                        .map_err(|e| format!("创建临时目录失败：{e}"))?;
                    for (name, url) in model_download_urls(&size) {
                        let temp = stage.join(format!("{name}.part"));
                        send_ui_cmd(UiCmd::PpOcrProgress(format!("正在下载 {name}…")));
                        crate::updater::download_url_to_file(
                            &url,
                            &temp,
                            512 * 1024 * 1024,
                            &mut |progress| {
                                let label = match progress.total {
                                    Some(total) => format!(
                                        "正在下载 {name}：{}%",
                                        (progress.received.saturating_mul(100) / total.max(1))
                                            .min(100)
                                    ),
                                    None => format!(
                                        "正在下载 {name}：{}",
                                        format_bytes_mb(progress.received)
                                    ),
                                };
                                send_ui_cmd(UiCmd::PpOcrProgress(label));
                            },
                        )?;
                        let final_name = stage.join(name);
                        std::fs::rename(&temp, &final_name)
                            .map_err(|e| format!("保存模型文件 {name} 失败：{e}"))?;
                    }
                    let backup = parent.join(format!(".ppocr-{}-old", std::process::id()));
                    if backup.exists() {
                        let _ = std::fs::remove_dir_all(&backup);
                    }
                    if model_dir.exists() {
                        std::fs::rename(&model_dir, &backup)
                            .map_err(|e| format!("替换旧模型失败：{e}"))?;
                    }
                    std::fs::rename(&stage, &model_dir)
                        .map_err(|e| format!("安装新模型失败：{e}"))?;
                    let _ = std::fs::remove_dir_all(&backup);
                    Ok(model_dir.to_string_lossy().into_owned())
                })();
                send_ui_cmd(UiCmd::PpOcrDone(result));
            });
        });
    }

    // AI OCR 连接测试
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_test_ai_ocr(move || {
            let ai_cfg = {
                let c = st.borrow();
                AiVisionOcrConfig {
                    protocol: AiApiProtocol::from_key(&c.ai_ocr_protocol),
                    endpoint: c.ai_ocr_endpoint.trim().to_string(),
                    api_key: c.ai_ocr_api_key.trim().to_string(),
                    model: c.ai_ocr_model.trim().to_string(),
                    ..AiVisionOcrConfig::default()
                }
            };
            if let Some(w) = win_weak.upgrade() {
                w.set_ai_test_busy(true);
                w.set_ai_test_status("正在测试连接…".into());
            }
            thread::spawn(move || {
                let engine = AiVisionOcrEngine::new(ai_cfg);
                let res = engine
                    .test_connection()
                    .map(|_| "连接成功".to_string())
                    .map_err(|e| format!("失败: {e}"));
                send_ui_cmd(UiCmd::AiTestDone(res));
            });
        });
    }

    // 翻译默认目标语言可搜索下拉
    {
        let win_weak = win.as_weak();
        win.on_trans_target_lang_search_changed(move |query| {
            if let Some(w) = win_weak.upgrade() {
                w.set_trans_target_lang_options(build_lang_options_model(query.as_str(), true));
            }
        });
    }
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_trans_target_lang_selected(move |code| {
            let norm = normalize_language_code(code.as_str());
            let mut cfg = st.borrow_mut();
            cfg.translation_target_lang = norm.to_string();
            let cloned = cfg.clone();
            drop(cfg);
            request_save(cloned);
            sync_settings_target_lang(norm);
            if let Some(w) = win_weak.upgrade() {
                let label = language_display_label(norm, true);
                w.set_trans_target_lang_code(norm.into());
                w.set_trans_target_lang_label(label.into());
                w.set_qt_target_lang_code(norm.into());
                w.set_qt_target_lang_label(label.into());
            }
        });
    }

    // 翻译试译测试
    {
        let win_weak = win.as_weak();
        let st = state.clone();
        win.on_test_translation(move || {
            let trans_cfg = st.borrow().to_translation_config();
            if let Some(w) = win_weak.upgrade() {
                w.set_trans_test_busy(true);
                w.set_trans_test_ok(false);
                w.set_trans_test_status("正在测试翻译…".into());
            }
            thread::spawn(move || {
                let sample = if matches!(
                    normalize_language_code(&trans_cfg.target_lang),
                    "zh-CN" | "zh-TW" | "yue"
                ) {
                    "Hello world"
                } else {
                    "你好世界"
                };
                let res = test_translation(&trans_cfg)
                    .map(|translated| format!("{sample} → {translated}"))
                    .map_err(|e| format!("失败：{e}"));
                send_ui_cmd(UiCmd::TransTestDone(res));
            });
        });
    }

    // 从设置翻译页打开独立快捷翻译悬浮窗
    {
        let win_weak = win.as_weak();
        win.on_open_quick_translate_popup(move || {
            let prefill = win_weak
                .upgrade()
                .map(|w| w.get_qt_draft_text().to_string())
                .filter(|s| !s.trim().is_empty());
            if let Some(text) = prefill {
                controller_bus::send(ControllerMsg::OpenQuickTranslateText(text));
            } else {
                controller_bus::send(ControllerMsg::AppEvent(
                    crate::app_events::AppEvent::OpenQuickTranslate,
                ));
            }
        });
    }

    // 设置内对话式快捷翻译工作台（复用当前翻译服务配置与共享本地翻译历史）
    bind_settings_quick_translate_callbacks(win, state.clone());
}
