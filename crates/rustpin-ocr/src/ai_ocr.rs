use rustpin_core::CapturedFrame;

use crate::{OcrEngine, OcrError, OcrProviderKind, OcrResult};

#[derive(Debug, Clone)]
pub struct AiVisionOcrConfig {
    /// OpenAI 兼容接口地址（如 `https://api.openai.com/v1/chat/completions`）
    pub endpoint: String,
    /// API Key（为空时视为未配置）
    pub api_key: String,
    /// 支持视觉输入的模型名称（如 `gpt-4o-mini`、`qwen-vl-max`、`gemini-2.5-flash`）
    pub model: String,
    /// 识别提示词，可按需自定义排版或语言要求
    pub prompt: String,
}

impl Default for AiVisionOcrConfig {
    fn default() -> Self {
        Self {
            endpoint: "https://api.openai.com/v1/chat/completions".into(),
            api_key: String::new(),
            model: "gpt-4o-mini".into(),
            prompt: "请准确识别图片中的所有文字，保持原有换行与段落结构，仅输出识别结果。".into(),
        }
    }
}

/// 基于多模态 AI 模型的云端 OCR 引擎实现。
pub struct AiVisionOcrEngine {
    config: AiVisionOcrConfig,
}

impl AiVisionOcrEngine {
    pub fn new(config: AiVisionOcrConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &AiVisionOcrConfig {
        &self.config
    }

    /// 将截帧编码为 `data:image/png;base64,...` 载荷，供多模态接口直接发送。
    pub fn encode_frame_data_url(frame: &CapturedFrame) -> Result<String, OcrError> {
        let png_bytes = frame
            .encode_png()
            .map_err(|e| OcrError::Failed(format!("PNG 编码失败: {e}")))?;
        Ok(format!(
            "data:image/png;base64,{}",
            encode_base64(&png_bytes)
        ))
    }
}

impl OcrEngine for AiVisionOcrEngine {
    fn kind(&self) -> OcrProviderKind {
        OcrProviderKind::AiVision
    }

    fn name(&self) -> &'static str {
        "AI 视觉模型 OCR"
    }

    fn is_available(&self) -> bool {
        !self.config.endpoint.trim().is_empty()
            && !self.config.api_key.trim().is_empty()
            && !self.config.model.trim().is_empty()
    }

    fn recognize(&self, frame: &CapturedFrame) -> Result<OcrResult, OcrError> {
        if !self.is_available() {
            return Err(OcrError::NotConfigured(
                "尚未配置 AI 视觉模型的 Endpoint / API Key / Model".into(),
            ));
        }

        let _data_url = Self::encode_frame_data_url(frame)?;
        // 后续在接入网络层时直接 POST 到 `self.config.endpoint` 并解析返回文本
        Err(OcrError::NotConfigured(
            "AI 视觉模型 HTTP 客户端尚未接入".into(),
        ))
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
