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

                let line_text = if words.is_empty() {
                    line.Text()
                        .map_err(|e| OcrError::Failed(format!("读取行文本失败: {e}")))?
                        .to_string()
                } else {
                    join_ocr_words(&words)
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

/// 判断字符是否属于无需词间空格分隔的中日韩表意文字或全角标点。
#[cfg(any(target_os = "windows", test))]
fn is_cjk_or_fullwidth(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F // CJK 符号和标点
        | 0x3040..=0x30FF // 平假名 / 片假名
        | 0x3400..=0x4DBF // CJK 扩展 A
        | 0x4E00..=0x9FFF // CJK 统一表意文字
        | 0xF900..=0xFAFF // CJK 兼容表意文字
        | 0xFF00..=0xFFEF // 全角标点与半角片假名
        | 0x20000..=0x2A6DF // CJK 扩展 B
    ) || matches!(ch, '—' | '…' | '·' | '“' | '”' | '‘' | '’')
}

/// 按字形边界拼接 Windows OCR 拆分的词条，消除 `OcrLine::Text()` 在每个中文单字间插入多余空格的固有缺陷。
#[cfg(any(target_os = "windows", test))]
fn join_ocr_words(words: &[crate::OcrWord]) -> String {
    let mut out = String::new();
    let mut prev_bounds: Option<rustpin_core::PhysicalRect> = None;
    for word in words {
        let part = word.text.trim();
        if part.is_empty() {
            continue;
        }
        if let Some(prev_ch) = out.chars().last() {
            let next_ch = part.chars().next().unwrap_or(' ');
            let gap = prev_bounds.map_or(0, |pb| word.bounds.x - pb.right());
            let avg_h = prev_bounds.map_or(word.bounds.height as i32, |pb| {
                ((pb.height + word.bounds.height) / 2) as i32
            });
            // 若相邻两词存在明显的列间隔（大于约 0.85 个字高），保留一个空格以维持表格/分栏结构；
            // 否则仅在双方均为非 CJK 字符且存在实际词间距时补空格，避免将紧挨的数字或标点拆出多余空格。
            let wide_gap = avg_h > 0 && gap > (avg_h * 85) / 100;
            let both_non_cjk = !is_cjk_or_fullwidth(prev_ch) && !is_cjk_or_fullwidth(next_ch);
            let min_space_gap = if prev_ch.is_ascii_digit() && next_ch.is_ascii_digit() {
                (avg_h * 25) / 100
            } else {
                (avg_h * 15) / 100
            };
            let has_space_gap = avg_h <= 0 || gap > min_space_gap;
            if wide_gap || (both_non_cjk && has_space_gap) {
                out.push(' ');
            }
        }
        out.push_str(part);
        prev_bounds = Some(word.bounds);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OcrWord;
    use rustpin_core::PhysicalRect;

    #[test]
    fn joins_cjk_without_spaces_and_preserves_latin_spaces() {
        let words = vec![
            OcrWord {
                text: "你".into(),
                bounds: PhysicalRect::new(0, 0, 16, 16),
            },
            OcrWord {
                text: "好".into(),
                bounds: PhysicalRect::new(16, 0, 16, 16),
            },
            OcrWord {
                text: "，".into(),
                bounds: PhysicalRect::new(32, 0, 16, 16),
            },
            OcrWord {
                text: "Hello".into(),
                bounds: PhysicalRect::new(48, 0, 40, 16),
            },
            OcrWord {
                text: "World".into(),
                bounds: PhysicalRect::new(94, 0, 40, 16),
            },
            OcrWord {
                text: "测".into(),
                bounds: PhysicalRect::new(136, 0, 16, 16),
            },
            OcrWord {
                text: "试".into(),
                bounds: PhysicalRect::new(152, 0, 16, 16),
            },
        ];
        assert_eq!(join_ocr_words(&words), "你好，Hello World测试");
    }

    #[test]
    fn joins_tight_digits_and_punctuation_without_extra_spaces() {
        let words = vec![
            OcrWord {
                text: "2".into(),
                bounds: PhysicalRect::new(0, 0, 10, 16),
            },
            OcrWord {
                text: "0".into(),
                bounds: PhysicalRect::new(12, 0, 10, 16),
            },
            OcrWord {
                text: "2".into(),
                bounds: PhysicalRect::new(24, 0, 10, 16),
            },
            OcrWord {
                text: "6".into(),
                bounds: PhysicalRect::new(36, 0, 10, 16),
            },
            OcrWord {
                text: ".".into(),
                bounds: PhysicalRect::new(47, 0, 4, 16),
            },
            OcrWord {
                text: "12".into(),
                bounds: PhysicalRect::new(52, 0, 20, 16),
            },
            OcrWord {
                text: "345".into(),
                bounds: PhysicalRect::new(79, 0, 30, 16),
            },
        ];
        assert_eq!(join_ocr_words(&words), "2026.12 345");
    }
}
