//! 截图文字识别与翻译窗口模块（Slint 跨平台声明式 UI）。
//!
//! 视图与事件循环由 `ui/windows/translate_window.slint` 与 `settings_ui` 常驻 Slint 线程驱动；
//! 本模块复用 [`crate::ocr_layout`] 的流式逐字划选与无边框可滚动译文画布引擎，保留纯跨平台状态管理与对外接口。

use std::sync::atomic::{AtomicU64, Ordering};

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect};
use rustpin_ocr::{translate_with_config, OcrConfig, OcrResult, TranslationConfig};
use rustpin_platform::PlatformError;

use crate::ocr_layout::{OcrTextFlow, TransCanvasLayout};

static NEXT_TRANSLATE_ID: AtomicU64 = AtomicU64::new(1);

/// 归一化矩形（相对原图宽高，纵向在长译文滚动内容中可大于 `1.0`），确保在任意缩放比例下精确对齐。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct NormRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub(crate) struct TranslationOutput {
    pub full_translated: String,
    pub line_translations: Vec<String>,
}

/// 单个识别/翻译窗口的纯跨平台业务状态（零 Win32 / Slint 依赖）。
pub(crate) struct TranslateState {
    pub original_frame: CapturedFrame,
    pub frame_w: u32,
    pub frame_h: u32,
    pub translate_config: TranslationConfig,
    pub provider: String,
    pub ocr_loading: bool,
    pub trans_loading: bool,
    pub trans_failed: bool,
    pub auto_translate: bool,
    pub loading_frame: u8,
    pub ocr_error: Option<String>,
    /// 原文流式逐字划选状态机（坐标空间为图片局部像素 `0..frame_w, 0..frame_h`）。
    pub flow: OcrTextFlow,
    /// 严格受限于原图宽度的无边框可滚动译文布局。
    pub trans_layout: Option<TransCanvasLayout>,
    /// 预渲染的完整高度无边框译文帧（供 Slint 窗口 `ScrollView` 内 1:1 像素对齐展示与划选）。
    pub translated_frame: Option<CapturedFrame>,
    /// 译文模式下的流式逐字划选状态机（与原文 OCR 保持一致的逐字选择复制体验）。
    pub trans_flow: OcrTextFlow,
    pub show_compare_pane: bool,
    pub show_translation_pane: bool,
    pub show_translation_overlay: bool,
    pub full_translated: String,
    pub line_translations: Vec<String>,
    pub toast: Option<&'static str>,
}

impl TranslateState {
    pub(crate) fn new(
        frame: CapturedFrame,
        translate_config: TranslationConfig,
        auto_translate: bool,
    ) -> Self {
        let frame_w = frame.width().max(1);
        let frame_h = frame.height().max(1);
        Self {
            original_frame: frame,
            frame_w,
            frame_h,
            translate_config,
            provider: String::new(),
            ocr_loading: true,
            trans_loading: false,
            trans_failed: false,
            auto_translate,
            loading_frame: 0,
            ocr_error: None,
            flow: OcrTextFlow::default(),
            trans_layout: None,
            translated_frame: None,
            trans_flow: OcrTextFlow::default(),
            show_compare_pane: true,
            show_translation_pane: false,
            show_translation_overlay: false,
            full_translated: String::new(),
            line_translations: Vec::new(),
            toast: None,
        }
    }

    pub(crate) fn source_full_text(&self) -> &str {
        &self.flow.full_text
    }

    fn local_frame_view(&self) -> CapturedFrame {
        CapturedFrame {
            bounds: PhysicalRect::new(0, 0, self.frame_w, self.frame_h),
            bgra: self.original_frame.bgra.clone(),
        }
    }

    pub(crate) fn norm_rect(&self, r: PhysicalRect) -> NormRect {
        let fw = self.frame_w.max(1) as f32;
        let fh = self.frame_h.max(1) as f32;
        NormRect {
            x: (r.x as f32 / fw).max(0.0),
            y: (r.y as f32 / fh).max(0.0),
            w: (r.width as f32 / fw).max(0.0),
            h: (r.height as f32 / fh).max(0.0),
        }
    }

    fn pixel_point_from_norm(&self, nx: f32, ny: f32) -> PhysicalPoint {
        PhysicalPoint::new(
            (nx * self.frame_w.max(1) as f32).round() as i32,
            (ny * self.frame_h.max(1) as f32).round() as i32,
        )
    }

    pub(crate) fn apply_ocr_result(&mut self, provider: String, result: Result<OcrResult, String>) {
        self.ocr_loading = false;
        self.provider = provider;
        match result {
            Ok(res) => {
                self.flow = OcrTextFlow::from_ocr_result(&res, PhysicalPoint::default());
                self.ocr_error = None;
            }
            Err(err) => {
                self.ocr_error = Some(err);
            }
        }
    }

    pub(crate) fn apply_translation_result(&mut self, result: Result<TranslationOutput, String>) {
        self.trans_loading = false;
        match result {
            Ok(out) => {
                self.trans_failed = false;
                self.full_translated = out.full_translated;
                self.line_translations = out.line_translations;
                let line_bounds: Vec<PhysicalRect> =
                    self.flow.lines.iter().map(|l| l.bounds).collect();
                let local_frame = self.local_frame_view();
                let img_rect = PhysicalRect::new(0, 0, self.frame_w, self.frame_h);
                let layout = TransCanvasLayout::build(
                    img_rect,
                    &line_bounds,
                    &self.line_translations,
                    &self.full_translated,
                    Some(&local_frame),
                    1.0,
                );
                self.translated_frame = layout.as_ref().map(|l| l.render_full_image(&local_frame));
                self.trans_flow = layout
                    .as_ref()
                    .map(OcrTextFlow::from_trans_canvas)
                    .unwrap_or_default();
                self.trans_layout = layout;
            }
            Err(err) => {
                self.trans_failed = true;
                self.full_translated = format!("翻译失败：{err}");
                self.line_translations.clear();
                self.trans_layout = None;
                self.translated_frame = None;
                self.trans_flow = OcrTextFlow::default();
            }
        }
    }

    pub(crate) fn needs_translation(&self) -> bool {
        !self.trans_loading
            && self.full_translated.is_empty()
            && !self.flow.full_text.trim().is_empty()
    }

    pub(crate) fn has_words(&self) -> bool {
        self.flow.has_positioned_lines() || !self.flow.full_text.trim().is_empty()
    }

    pub(crate) fn trans_overlay_active(&self) -> bool {
        self.show_translation_overlay
            && !self.trans_failed
            && !self.full_translated.trim().is_empty()
            && self.translated_frame.is_some()
    }

    /// 译文内容相对原图高度的比例（`>= 1.0`），供 Slint 在原图框内部的 `ScrollView` 中滚动查看。
    pub(crate) fn trans_content_ratio(&self) -> f32 {
        self.translated_frame.as_ref().map_or(1.0, |f| {
            (f.height() as f32 / self.frame_h.max(1) as f32).max(1.0)
        })
    }

    fn active_flow(&self) -> &OcrTextFlow {
        if self.trans_overlay_active() {
            &self.trans_flow
        } else {
            &self.flow
        }
    }

    fn active_flow_mut(&mut self) -> &mut OcrTextFlow {
        if self.trans_overlay_active() {
            &mut self.trans_flow
        } else {
            &mut self.flow
        }
    }

    pub(crate) fn selection_highlight_rects(&self) -> Vec<NormRect> {
        self.active_flow()
            .selection_rects()
            .into_iter()
            .map(|r| self.norm_rect(r))
            .collect()
    }

    pub(crate) fn caret_norm_rect(&self) -> Option<NormRect> {
        self.active_flow().caret_rect().map(|r| self.norm_rect(r))
    }

    pub(crate) fn hovered_line_norm_rect(&self) -> Option<NormRect> {
        let flow = self.active_flow();
        if flow.dragging {
            return None;
        }
        let line = flow.lines.get(flow.hovered_line?)?;
        (line.bounds.width > 0 && line.bounds.height > 0).then(|| self.norm_rect(line.bounds))
    }

    pub(crate) fn has_selection(&self) -> bool {
        self.active_flow().has_selection()
    }

    pub(crate) fn selected_text(&self) -> String {
        self.active_flow().selected_text()
    }

    pub(crate) fn copy_toast_label(&self) -> &'static str {
        if self.trans_overlay_active() {
            if self.has_selection() {
                "已复制选中译文"
            } else {
                "已复制全部译文"
            }
        } else if self.has_selection() {
            "已复制选中文字"
        } else {
            "已复制全部原文"
        }
    }

    pub(crate) fn copy_button_label(&self) -> &'static str {
        if self.has_selection() {
            "复制选中"
        } else if self.trans_overlay_active() {
            "复制译文"
        } else {
            "复制全文"
        }
    }

    pub(crate) fn hover_at(&mut self, nx: f32, ny: f32) -> bool {
        let pt = self.pixel_point_from_norm(nx, ny);
        self.active_flow_mut().update_hover(pt)
    }

    pub(crate) fn begin_drag(&mut self, nx: f32, ny: f32) {
        self.toast = None;
        let pt = self.pixel_point_from_norm(nx, ny);
        self.active_flow_mut().begin_drag(pt);
    }

    pub(crate) fn move_drag(&mut self, nx: f32, ny: f32) {
        let pt = self.pixel_point_from_norm(nx, ny);
        self.active_flow_mut().update_drag(pt);
    }

    pub(crate) fn end_drag(&mut self) {
        self.active_flow_mut().end_drag();
    }

    pub(crate) fn select_line_at(&mut self, nx: f32, ny: f32) {
        let pt = self.pixel_point_from_norm(nx, ny);
        if self.active_flow_mut().double_click(pt) {
            self.toast = None;
        }
    }

    pub(crate) fn select_all(&mut self) {
        self.active_flow_mut().select_all();
    }

    /// 导出可贴图的原始截图帧。
    pub(crate) fn pin_original_frame(&self) -> CapturedFrame {
        self.original_frame.clone()
    }

    pub(crate) fn source_display_text(&self) -> String {
        if self.ocr_loading {
            "正在识别图中文字...".to_string()
        } else if let Some(err) = &self.ocr_error {
            format!(
                "识别失败：{err}\n\n排查建议：\n1. 打开托盘「设置中心 → 文字识别」\n2. 勾选「自动回退至 Windows 原生 OCR」或切换为其他 OCR 引擎"
            )
        } else if self.flow.full_text.trim().is_empty() {
            "未在选区内识别到文字。".to_string()
        } else {
            self.flow.full_text.clone()
        }
    }

    pub(crate) fn translated_display_text(&self) -> String {
        if self.trans_loading {
            "正在翻译...".to_string()
        } else if !self.full_translated.is_empty() {
            self.full_translated.clone()
        } else if self.ocr_error.is_some() {
            String::new()
        } else if !self.ocr_loading && self.flow.full_text.trim().is_empty() {
            "请尝试放大选区或选择更清晰的文字区域。".to_string()
        } else {
            "等待翻译...".to_string()
        }
    }

    pub(crate) fn status_info(&self) -> (String, bool) {
        if self.ocr_loading {
            (
                format!(
                    "正在识别图中文字{}",
                    "·".repeat((self.loading_frame % 4 + 1) as usize)
                ),
                false,
            )
        } else if self.trans_loading {
            (
                format!(
                    "正在翻译{}",
                    "·".repeat((self.loading_frame % 4 + 1) as usize)
                ),
                false,
            )
        } else if let Some(err) = &self.ocr_error {
            (format!("识别失败：{err}"), true)
        } else if self.flow.lines.is_empty() {
            ("未在截图中识别到文字".to_string(), false)
        } else if self.trans_overlay_active() {
            (
                "译文已就绪 · 逐字划选即可复制，超出部分可在框内滚动".to_string(),
                false,
            )
        } else {
            (
                format!(
                    "已识别 {} 行 · 像文档一样逐字划选即可复制",
                    self.flow.lines.len()
                ),
                false,
            )
        }
    }
}

/// 当主题模式或系统深浅色切换时，同步刷新所有已打开的文字识别/翻译窗口。
pub fn refresh_theme_if_open() {
    crate::settings_ui::refresh_translate_theme_if_open();
}

/// 返回当前处于打开状态的文字识别/翻译窗口数量。
pub fn active_count() -> usize {
    crate::settings_ui::translate_active_count()
}

/// 打开「左：原图流式划选 / 译文覆盖；右：原文与译文对照栏」Slint 交互窗口。
pub fn spawn_translate_window(
    frame: CapturedFrame,
    ocr_config: OcrConfig,
    translate_config: TranslationConfig,
    auto_translate: bool,
) -> Result<(), PlatformError> {
    let id = NEXT_TRANSLATE_ID.fetch_add(1, Ordering::Relaxed);
    crate::settings_ui::open_translate_window(crate::settings_ui::TranslateOpenRequest {
        id,
        frame,
        ocr_config,
        translate_config,
        auto_translate,
    })
}

/// 共用翻译执行器：供截图原图贴字覆盖层与翻译窗口复用。
/// 使用独立于 OCR 引擎的 [`TranslationConfig`]，失败时返回明确错误文本避免误缓存。
pub(crate) fn run_translation(
    translate_config: &TranslationConfig,
    full_text: &str,
) -> Result<TranslationOutput, String> {
    let full_translated =
        translate_with_config(translate_config, full_text).map_err(|e| e.to_string())?;
    let line_translations: Vec<String> = full_translated.lines().map(ToOwned::to_owned).collect();
    Ok(TranslationOutput {
        full_translated,
        line_translations,
    })
}
