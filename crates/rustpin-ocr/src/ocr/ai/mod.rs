//! 多协议 AI 视觉 OCR 引擎（OpenAI / Ollama / Anthropic / Gemini）。

mod http;
mod json;
#[cfg(test)]
mod tests;

use rustpin_core::CapturedFrame;

use crate::ocr::local::lines_to_result;
use crate::{OcrEngine, OcrError, OcrProviderKind, OcrResult};
pub(crate) use http::{http_post_json, http_post_with_headers, parse_url, winhttp_post_json};
use json::{encode_base64, strip_markdown_fence};
pub(crate) use json::{
    escape_json, extract_error_message, parse_ai_response_content, JsonVal, MiniJson,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AiApiProtocol {
    /// OpenAI Chat Completions 兼容协议（`/v1/chat/completions`）
    #[default]
    OpenAi,
    /// Ollama 原生对话协议（`/api/chat`）
    Ollama,
    /// Anthropic Messages 协议（`/v1/messages`）
    Anthropic,
}

impl AiApiProtocol {
    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "ollama" => Self::Ollama,
            "anthropic" | "claude" => Self::Anthropic,
            _ => Self::OpenAi,
        }
    }

    pub fn as_key(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Ollama => "ollama",
            Self::Anthropic => "anthropic",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AiVisionOcrConfig {
    /// 接口协议类型（OpenAI 兼容 / Ollama 原生 / Anthropic）
    pub protocol: AiApiProtocol,
    /// API 接口地址（由用户自行填写完整地址或基础路径）
    pub endpoint: String,
    /// API Key（本机 Ollama 等无需鉴权时可留空）
    pub api_key: String,
    /// 视觉模型名称（由用户自行填写）
    pub model: String,
    /// 识别提示词，可按需自定义排版或语言要求
    pub prompt: String,
}

impl Default for AiVisionOcrConfig {
    fn default() -> Self {
        Self {
            protocol: AiApiProtocol::OpenAi,
            endpoint: String::new(),
            api_key: String::new(),
            model: String::new(),
            prompt: "请准确识别图片中的所有文字，保持原有换行与段落结构，仅输出识别到的纯文本，不要添加任何解释或 Markdown 代码块标记。".into(),
        }
    }
}

/// 基于多模态 AI 模型的 OCR 引擎实现（通过 Windows 原生 WinHTTP 发送多协议请求）。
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
        let b64 = Self::encode_frame_base64(frame)?;
        Ok(format!("data:image/png;base64,{b64}"))
    }

    fn encode_frame_base64(frame: &CapturedFrame) -> Result<String, OcrError> {
        let png_bytes = frame
            .encode_png()
            .map_err(|e| OcrError::Failed(format!("PNG 编码失败: {e}")))?;
        Ok(encode_base64(&png_bytes))
    }

    /// 发送轻量文本握手请求，验证当前协议、Endpoint、模型名与 API Key 是否可用。
    pub fn test_connection(&self) -> Result<String, OcrError> {
        if !self.is_available() {
            return Err(OcrError::NotConfigured(
                "请先填写 API Endpoint、模型名称与 API Key（本地/Ollama 接口可留空 Key）".into(),
            ));
        }
        let endpoint = normalize_endpoint(self.config.protocol, self.config.endpoint.trim());
        let body = build_text_request_body(
            self.config.protocol,
            self.config.model.trim(),
            "Reply OK",
            Some(16),
        );
        let (status, resp) = winhttp_post_json(
            self.config.protocol,
            &endpoint,
            self.config.api_key.trim(),
            body.as_bytes(),
        )?;
        if !(200..300).contains(&status) {
            return Err(OcrError::Failed(format_http_error(status, &resp)));
        }
        let reply = parse_ai_response_content(self.config.protocol, &resp)
            .ok_or_else(|| OcrError::Failed("接口已响应，但未解析到模型回复内容".into()))?;
        Ok(reply.trim().to_string())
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
        let endpoint = self.config.endpoint.trim();
        let model = self.config.model.trim();
        if endpoint.is_empty() || model.is_empty() {
            return false;
        }
        if parse_url(&normalize_endpoint(self.config.protocol, endpoint)).is_err() {
            return false;
        }
        self.config.protocol == AiApiProtocol::Ollama
            || is_local_endpoint(endpoint)
            || !self.config.api_key.trim().is_empty()
    }

    fn recognize(&self, frame: &CapturedFrame) -> Result<OcrResult, OcrError> {
        if !self.is_available() {
            return Err(OcrError::NotConfigured(
                "尚未配置 AI 视觉模型的 Endpoint / API Key / Model".into(),
            ));
        }

        let endpoint = normalize_endpoint(self.config.protocol, self.config.endpoint.trim());
        let b64 = Self::encode_frame_base64(frame)?;
        let body = build_vision_request_body(
            self.config.protocol,
            self.config.model.trim(),
            self.config.prompt.trim(),
            &b64,
        );
        let (status, resp) = winhttp_post_json(
            self.config.protocol,
            &endpoint,
            self.config.api_key.trim(),
            body.as_bytes(),
        )?;
        if !(200..300).contains(&status) {
            return Err(OcrError::Failed(format_http_error(status, &resp)));
        }

        if let Some(content) = parse_ai_response_content(self.config.protocol, &resp) {
            let cleaned = strip_markdown_fence(&content);
            let lines = cleaned
                .lines()
                .map(str::trim_end)
                .filter(|l| !l.trim().is_empty())
                .map(ToOwned::to_owned)
                .collect();
            return Ok(lines_to_result(lines));
        }

        if let Some(msg) = extract_error_message(&resp) {
            return Err(OcrError::Failed(format!("AI 接口返回错误：{msg}")));
        }
        Err(OcrError::Failed("未能从 AI 响应中解析出识别文本".into()))
    }
}

fn build_vision_request_body(
    protocol: AiApiProtocol,
    model: &str,
    prompt: &str,
    png_b64: &str,
) -> String {
    match protocol {
        AiApiProtocol::OpenAi => format!(
            r#"{{"model":"{}","temperature":0,"messages":[{{"role":"user","content":[{{"type":"text","text":"{}"}},{{"type":"image_url","image_url":{{"url":"data:image/png;base64,{}"}}}}]}}]}}"#,
            escape_json(model),
            escape_json(prompt),
            png_b64
        ),
        AiApiProtocol::Ollama => format!(
            r#"{{"model":"{}","stream":false,"messages":[{{"role":"user","content":"{}","images":["{}"]}}]}}"#,
            escape_json(model),
            escape_json(prompt),
            png_b64
        ),
        AiApiProtocol::Anthropic => format!(
            r#"{{"model":"{}","max_tokens":4096,"messages":[{{"role":"user","content":[{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{}"}}}},{{"type":"text","text":"{}"}}]}}]}}"#,
            escape_json(model),
            png_b64,
            escape_json(prompt)
        ),
    }
}

pub(crate) fn build_text_request_body(
    protocol: AiApiProtocol,
    model: &str,
    prompt: &str,
    max_tokens: Option<u32>,
) -> String {
    match protocol {
        AiApiProtocol::OpenAi => {
            if let Some(mt) = max_tokens {
                format!(
                    r#"{{"model":"{}","max_tokens":{mt},"temperature":0.1,"messages":[{{"role":"user","content":"{}"}}]}}"#,
                    escape_json(model),
                    escape_json(prompt)
                )
            } else {
                format!(
                    r#"{{"model":"{}","temperature":0.1,"messages":[{{"role":"user","content":"{}"}}]}}"#,
                    escape_json(model),
                    escape_json(prompt)
                )
            }
        }
        AiApiProtocol::Ollama => format!(
            r#"{{"model":"{}","stream":false,"messages":[{{"role":"user","content":"{}"}}]}}"#,
            escape_json(model),
            escape_json(prompt)
        ),
        AiApiProtocol::Anthropic => {
            let mt = max_tokens.unwrap_or(4096);
            format!(
                r#"{{"model":"{}","max_tokens":{mt},"messages":[{{"role":"user","content":"{}"}}]}}"#,
                escape_json(model),
                escape_json(prompt)
            )
        }
    }
}

/// 按所选协议自动补全基础 URL 的默认路径（若用户已填写完整端点路径则原样保留）。
pub(crate) fn normalize_endpoint(protocol: AiApiProtocol, raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    match protocol {
        AiApiProtocol::OpenAi => {
            if lower.ends_with("/chat/completions")
                || lower.ends_with("/completions")
                || lower.ends_with("/responses")
            {
                trimmed.to_string()
            } else {
                format!("{trimmed}/chat/completions")
            }
        }
        AiApiProtocol::Ollama => {
            if lower.ends_with("/api/chat") || lower.ends_with("/api/generate") {
                trimmed.to_string()
            } else {
                format!("{trimmed}/api/chat")
            }
        }
        AiApiProtocol::Anthropic => {
            if lower.ends_with("/messages") {
                trimmed.to_string()
            } else if lower.ends_with("/v1") {
                format!("{trimmed}/messages")
            } else {
                format!("{trimmed}/v1/messages")
            }
        }
    }
}

pub(crate) fn is_local_endpoint(url: &str) -> bool {
    let Ok((_, host, _, _)) = parse_url(url.trim()) else {
        return false;
    };
    let h = host.trim_matches(['[', ']']).to_ascii_lowercase();
    h == "localhost" || h == "127.0.0.1" || h == "::1" || h == "0.0.0.0"
}

fn format_http_error(status: u32, resp: &str) -> String {
    if let Some(msg) = extract_error_message(resp) {
        return format!("HTTP {status}：{msg}");
    }
    let snippet: String = resp.trim().chars().take(160).collect();
    if snippet.is_empty() {
        format!("AI 接口返回 HTTP {status}")
    } else {
        format!("HTTP {status}：{snippet}")
    }
}
