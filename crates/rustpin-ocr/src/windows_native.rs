use rustpin_core::CapturedFrame;
#[cfg(target_os = "windows")]
use rustpin_core::PhysicalRect;
#[cfg(target_os = "windows")]
use windows::core::HSTRING;
#[cfg(target_os = "windows")]
use windows::Globalization::Language;
#[cfg(target_os = "windows")]
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
#[cfg(target_os = "windows")]
use windows::Media::Ocr::OcrEngine as WinRtOcrEngine;
#[cfg(target_os = "windows")]
use windows::Storage::Streams::DataWriter;

use crate::{OcrEngine, OcrError, OcrProviderKind, OcrResult};
#[cfg(target_os = "windows")]
use crate::{OcrLine, OcrWord};

#[derive(Debug, Clone, Default)]
pub struct WindowsOcrConfig {
    /// 可选 BCP-47 语言标签（如 `"zh-Hans-CN"`、`"en-US"`）；为 `None` 时自动使用系统用户语言。
    pub language_tag: Option<String>,
}

/// Windows 10/11 系统原生离线 OCR 实现（基于 WinRT `Windows.Media.Ocr`）。
pub struct WindowsOcrEngine {
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    config: WindowsOcrConfig,
}

impl WindowsOcrEngine {
    pub fn new(config: WindowsOcrConfig) -> Self {
        Self { config }
    }

    #[cfg(target_os = "windows")]
    fn build_winrt_engine(&self) -> Result<WinRtOcrEngine, OcrError> {
        if let Some(tag) = &self.config.language_tag {
            let lang = Language::CreateLanguage(&HSTRING::from(tag.as_str()))
                .map_err(|e| OcrError::Unavailable(format!("创建语言 {tag} 失败: {e}")))?;
            WinRtOcrEngine::TryCreateFromLanguage(&lang)
                .map_err(|e| OcrError::Unavailable(format!("系统未安装 {tag} OCR 语言包: {e}")))
        } else {
            WinRtOcrEngine::TryCreateFromUserProfileLanguages()
                .map_err(|e| OcrError::Unavailable(format!("无法初始化系统原生 OCR: {e}")))
        }
    }
}

impl OcrEngine for WindowsOcrEngine {
    fn kind(&self) -> OcrProviderKind {
        OcrProviderKind::WindowsNative
    }

    fn name(&self) -> &'static str {
        "Windows 原生离线 OCR"
    }

    fn is_available(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            self.build_winrt_engine().is_ok()
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    fn recognize(&self, frame: &CapturedFrame) -> Result<OcrResult, OcrError> {
        #[cfg(target_os = "windows")]
        {
            let engine = self.build_winrt_engine()?;

            let writer = DataWriter::new()
                .map_err(|e| OcrError::Failed(format!("创建像素缓冲区失败: {e}")))?;
            writer
                .WriteBytes(&frame.bgra)
                .map_err(|e| OcrError::Failed(format!("写入像素数据失败: {e}")))?;
            let buffer = writer
                .DetachBuffer()
                .map_err(|e| OcrError::Failed(format!("提取像素缓冲失败: {e}")))?;

            let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
                &buffer,
                BitmapPixelFormat::Bgra8,
                frame.width() as i32,
                frame.height() as i32,
                BitmapAlphaMode::Premultiplied,
            )
            .map_err(|e| OcrError::Failed(format!("构建 SoftwareBitmap 失败: {e}")))?;

            let async_op = engine
                .RecognizeAsync(&bitmap)
                .map_err(|e| OcrError::Failed(format!("启动识别任务失败: {e}")))?;
            let win_result = async_op
                .get()
                .map_err(|e| OcrError::Failed(format!("等待识别结果失败: {e}")))?;

            let win_lines = win_result
                .Lines()
                .map_err(|e| OcrError::Failed(format!("读取识别行失败: {e}")))?;

            let mut lines = Vec::new();
            for line in win_lines {
                let line_text = line
                    .Text()
                    .map_err(|e| OcrError::Failed(format!("读取行文本失败: {e}")))?
                    .to_string();
                let win_words = line
                    .Words()
                    .map_err(|e| OcrError::Failed(format!("读取词列表失败: {e}")))?;

                let mut words = Vec::new();
                let mut min_x = i32::MAX;
                let mut min_y = i32::MAX;
                let mut max_r = i32::MIN;
                let mut max_b = i32::MIN;

                for word in win_words {
                    let text = word
                        .Text()
                        .map_err(|e| OcrError::Failed(format!("读取词文本失败: {e}")))?
                        .to_string();
                    let rc = word
                        .BoundingRect()
                        .map_err(|e| OcrError::Failed(format!("读取词边界失败: {e}")))?;

                    let x = rc.X.floor() as i32;
                    let y = rc.Y.floor() as i32;
                    let w = rc.Width.ceil().max(1.0) as u32;
                    let h = rc.Height.ceil().max(1.0) as u32;
                    let bounds = PhysicalRect::new(x, y, w, h);

                    min_x = min_x.min(bounds.x);
                    min_y = min_y.min(bounds.y);
                    max_r = max_r.max(bounds.right());
                    max_b = max_b.max(bounds.bottom());

                    words.push(OcrWord { text, bounds });
                }

                let line_bounds = if words.is_empty() {
                    PhysicalRect::default()
                } else {
                    PhysicalRect::new(
                        min_x,
                        min_y,
                        (max_r - min_x).max(1) as u32,
                        (max_b - min_y).max(1) as u32,
                    )
                };

                lines.push(OcrLine {
                    text: line_text,
                    bounds: line_bounds,
                    words,
                });
            }

            Ok(OcrResult { lines })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = frame;
            Err(OcrError::Unavailable(
                "Windows 原生 OCR 仅在 Windows 平台可用".into(),
            ))
        }
    }
}
