//! 多引擎翻译抽象与实现模块（独立于 OCR 引擎配置）。
//!
//! 仅保留 4 类常用后端：AI 翻译（OpenAI 兼容接口）、DeepL、百度翻译、自定义 URL / API Key。
//! 零新增第三方依赖：统一复用 `ai_ocr` 中的 WinHTTP 与轻量 JSON 解析工具，
//! 并内置纯 Rust RFC 1321 MD5 签名以支持百度翻译 API。

use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::ai_ocr::{
    build_text_request_body, escape_json, extract_error_message, is_local_endpoint,
    normalize_endpoint, parse_ai_response_content, parse_url, winhttp_post_json,
    winhttp_post_with_headers, AiApiProtocol, JsonVal, MiniJson,
};
use crate::{OcrError, OcrLine, OcrManager, OcrResult};
use rustpin_core::CapturedFrame;

pub const DEFAULT_DEEPL_FREE_ENDPOINT: &str = "https://api-free.deepl.com/v2/translate";
pub const DEFAULT_DEEPL_PRO_ENDPOINT: &str = "https://api.deepl.com/v2/translate";
pub const DEFAULT_BAIDU_ENDPOINT: &str = "https://fanyi-api.baidu.com/api/trans/vip/translate";

#[derive(Debug, Error)]
pub enum TranslateError {
    #[error("OCR 识别失败：{0}")]
    Ocr(#[from] OcrError),
    #[error("翻译引擎尚未配置：{0}")]
    NotConfigured(String),
    #[error("翻译请求失败：{0}")]
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateRequest {
    pub text: String,
    /// 源语言（如 `"auto"`、`"en"`、`"zh-CN"`）
    pub source_lang: String,
    /// 目标语言（如 `"auto"`、`"zh-CN"`、`"en"`、`"ja"`、`"ko"`）
    pub target_lang: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateLine {
    pub original: OcrLine,
    pub translated: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranslateResult {
    pub source_text: String,
    pub translated_text: String,
    pub lines: Vec<TranslateLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranslatorKind {
    /// OpenAI 兼容大模型翻译（OpenAI / DeepSeek / 通义千问 / 硅基流动等）
    AiChat,
    /// DeepL 官方 API（自动区分 Free `:fx` 与 Pro）
    DeepL,
    /// 百度翻译开放平台 API
    Baidu,
    /// 自定义 HTTP/HTTPS 翻译接口（URL + 可选 API Key）
    CustomEndpoint,
}

/// 持久化配置中使用的独立翻译服务类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TranslationProviderKind {
    /// AI 翻译（OpenAI 兼容接口）
    #[default]
    Ai,
    /// DeepL API（自动识别 `:fx` 免费密钥）
    DeepL,
    /// 百度翻译 API（App ID + 密钥）
    Baidu,
    /// 自定义 URL / API Key 翻译接口
    Custom,
}

impl TranslationProviderKind {
    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "deepl" => Self::DeepL,
            "baidu" => Self::Baidu,
            "custom" => Self::Custom,
            _ => Self::Ai,
        }
    }

    pub fn as_key(self) -> &'static str {
        match self {
            Self::Ai => "ai",
            Self::DeepL => "deepl",
            Self::Baidu => "baidu",
            Self::Custom => "custom",
        }
    }
}

/// 独立于 OCR 配置的运行时翻译参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationConfig {
    pub provider: TranslationProviderKind,
    /// 目标语言：`"auto"` / `"zh-CN"` / `"en"` / `"ja"` / `"ko"`
    pub target_lang: String,
    /// 接口地址（AI 翻译 / 自定义接口必填，DeepL 可选覆盖）
    pub endpoint: String,
    /// API Key（AI / DeepL / 自定义接口）或百度翻译密钥
    pub api_key: String,
    /// 百度翻译 App ID
    pub app_id: String,
    /// AI 翻译模型名称
    pub model: String,
}

impl Default for TranslationConfig {
    fn default() -> Self {
        Self {
            provider: TranslationProviderKind::Ai,
            target_lang: "auto".into(),
            endpoint: String::new(),
            api_key: String::new(),
            app_id: String::new(),
            model: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AiTranslatorConfig {
    pub protocol: AiApiProtocol,
    pub endpoint: String,
    pub api_key: String,
    pub model: String,
}

impl Default for AiTranslatorConfig {
    fn default() -> Self {
        Self {
            protocol: AiApiProtocol::OpenAi,
            endpoint: String::new(),
            api_key: String::new(),
            model: String::new(),
        }
    }
}

/// 统一翻译引擎抽象接口，支持在截图翻译流程中自由替换后端。
pub trait Translator: Send + Sync {
    fn kind(&self) -> TranslatorKind;
    fn name(&self) -> &'static str;
    fn is_available(&self) -> bool;
    fn translate(&self, req: &TranslateRequest) -> Result<String, TranslateError>;
}

/// 根据独立翻译配置构建对应的翻译引擎实例。
pub fn create_translator(config: &TranslationConfig) -> Box<dyn Translator> {
    match config.provider {
        TranslationProviderKind::Ai => Box::new(AiTranslator::new(AiTranslatorConfig {
            protocol: AiApiProtocol::OpenAi,
            endpoint: config.endpoint.trim().to_string(),
            api_key: config.api_key.trim().to_string(),
            model: config.model.trim().to_string(),
        })),
        TranslationProviderKind::DeepL => Box::new(DeepLTranslator {
            endpoint: config.endpoint.trim().to_string(),
            api_key: config.api_key.trim().to_string(),
        }),
        TranslationProviderKind::Baidu => Box::new(BaiduTranslator {
            app_id: config.app_id.trim().to_string(),
            secret_key: config.api_key.trim().to_string(),
        }),
        TranslationProviderKind::Custom => Box::new(CustomTranslator {
            endpoint: config.endpoint.trim().to_string(),
            api_key: config.api_key.trim().to_string(),
        }),
    }
}

/// 按独立翻译配置执行一次翻译。
pub fn translate_with_config(
    config: &TranslationConfig,
    text: &str,
) -> Result<String, TranslateError> {
    if text.trim().is_empty() {
        return Ok(String::new());
    }
    let target = resolve_target_lang(&config.target_lang, text).to_string();
    let req = TranslateRequest {
        text: text.to_string(),
        source_lang: "auto".into(),
        target_lang: target,
    };
    create_translator(config).translate(&req)
}

/// 发送短句验证当前翻译配置是否可用，并返回示例译文。
pub fn test_translation(config: &TranslationConfig) -> Result<String, TranslateError> {
    let sample = if matches!(config.target_lang.as_str(), "en") {
        "你好，世界！"
    } else {
        "Hello, world!"
    };
    let target = resolve_target_lang(&config.target_lang, sample).to_string();
    let req = TranslateRequest {
        text: sample.to_string(),
        source_lang: "auto".into(),
        target_lang: target,
    };
    create_translator(config).translate(&req)
}

pub struct AiTranslator {
    config: AiTranslatorConfig,
}

impl AiTranslator {
    pub fn new(config: AiTranslatorConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &AiTranslatorConfig {
        &self.config
    }
}

impl Translator for AiTranslator {
    fn kind(&self) -> TranslatorKind {
        TranslatorKind::AiChat
    }

    fn name(&self) -> &'static str {
        "AI 翻译"
    }

    fn is_available(&self) -> bool {
        let ep = self.config.endpoint.trim();
        let model = self.config.model.trim();
        if ep.is_empty() || model.is_empty() {
            return false;
        }
        if parse_url(&normalize_endpoint(self.config.protocol, ep)).is_err() {
            return false;
        }
        is_local_endpoint(ep) || !self.config.api_key.trim().is_empty()
    }

    fn translate(&self, req: &TranslateRequest) -> Result<String, TranslateError> {
        if !self.is_available() {
            return Err(TranslateError::NotConfigured(
                "请先在「设置 → 翻译」填写 AI 翻译的接口地址、模型名称与 API Key".into(),
            ));
        }
        if req.text.trim().is_empty() {
            return Ok(String::new());
        }
        let target = resolve_target_lang(&req.target_lang, &req.text);
        let target_desc = match target {
            "zh-CN" | "zh" => "简体中文",
            "en" => "英文",
            "ja" => "日文",
            "ko" => "韩文",
            other => other,
        };
        let prompt = format!(
            "将以下内容准确翻译为{target_desc}，严格保持原有行数与换行结构，仅输出译文，不要解释：\n\n{}",
            req.text
        );
        let endpoint = normalize_endpoint(self.config.protocol, self.config.endpoint.trim());
        let body = build_text_request_body(
            self.config.protocol,
            self.config.model.trim(),
            &prompt,
            None,
        );
        let (status, resp) = winhttp_post_json(
            self.config.protocol,
            &endpoint,
            self.config.api_key.trim(),
            body.as_bytes(),
        )
        .map_err(|e| TranslateError::Failed(e.to_string()))?;
        if !(200..300).contains(&status) {
            let detail = extract_error_message(&resp).unwrap_or_else(|| format!("HTTP {status}"));
            return Err(TranslateError::Failed(format!("AI 翻译请求失败：{detail}")));
        }
        parse_ai_response_content(self.config.protocol, &resp)
            .ok_or_else(|| TranslateError::Failed("未能从 AI 响应中解析出译文".into()))
    }
}

/// DeepL 官方翻译 API（密钥以 `:fx` 结尾时自动走 Free 域名，亦支持自定义 Endpoint）。
pub struct DeepLTranslator {
    pub endpoint: String,
    pub api_key: String,
}

impl DeepLTranslator {
    fn resolve_endpoint(&self) -> String {
        deepl_endpoint_for_key(&self.endpoint, &self.api_key)
    }
}

fn deepl_endpoint_for_key(custom_endpoint: &str, api_key: &str) -> String {
    let trimmed = custom_endpoint.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if api_key.trim().ends_with(":fx") {
        DEFAULT_DEEPL_FREE_ENDPOINT.to_string()
    } else {
        DEFAULT_DEEPL_PRO_ENDPOINT.to_string()
    }
}

impl Translator for DeepLTranslator {
    fn kind(&self) -> TranslatorKind {
        TranslatorKind::DeepL
    }

    fn name(&self) -> &'static str {
        "DeepL"
    }

    fn is_available(&self) -> bool {
        !self.api_key.trim().is_empty()
    }

    fn translate(&self, req: &TranslateRequest) -> Result<String, TranslateError> {
        if !self.is_available() {
            return Err(TranslateError::NotConfigured(
                "请先填写 DeepL API Key".into(),
            ));
        }
        if req.text.trim().is_empty() {
            return Ok(String::new());
        }
        let target = map_deepl_lang(resolve_target_lang(&req.target_lang, &req.text));
        let body = format!(
            r#"{{"text":["{}"],"target_lang":"{target}"}}"#,
            escape_json(&req.text)
        );
        let auth = format!("DeepL-Auth-Key {}", self.api_key.trim());
        let headers = [
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
            ("Authorization", auth.as_str()),
        ];
        let (status, resp) =
            winhttp_post_with_headers(&self.resolve_endpoint(), &headers, body.as_bytes(), 15_000)
                .map_err(|e| TranslateError::Failed(e.to_string()))?;
        if !(200..300).contains(&status) {
            let detail = extract_error_message(&resp).unwrap_or_else(|| format!("HTTP {status}"));
            return Err(TranslateError::Failed(format!("DeepL 翻译失败：{detail}")));
        }
        parse_deepl_response(&resp)
            .ok_or_else(|| TranslateError::Failed("未能从 DeepL 响应中解析出译文".into()))
    }
}

fn map_deepl_lang(lang: &str) -> &'static str {
    match lang.trim().to_ascii_lowercase().as_str() {
        "zh-cn" | "zh" | "zh-hans" => "ZH-HANS",
        "en" => "EN",
        "ja" => "JA",
        "ko" => "KO",
        _ => "ZH-HANS",
    }
}

fn parse_deepl_response(json: &str) -> Option<String> {
    let val = MiniJson::new(json).parse_value()?;
    let items = val.get("translations")?.as_array()?;
    let mut parts = Vec::with_capacity(items.len());
    for item in items {
        if let Some(t) = item.get("text").and_then(JsonVal::as_str) {
            parts.push(t);
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// 百度翻译开放平台通用文本翻译 API。
pub struct BaiduTranslator {
    pub app_id: String,
    pub secret_key: String,
}

impl Translator for BaiduTranslator {
    fn kind(&self) -> TranslatorKind {
        TranslatorKind::Baidu
    }

    fn name(&self) -> &'static str {
        "百度翻译"
    }

    fn is_available(&self) -> bool {
        !self.app_id.trim().is_empty() && !self.secret_key.trim().is_empty()
    }

    fn translate(&self, req: &TranslateRequest) -> Result<String, TranslateError> {
        if !self.is_available() {
            return Err(TranslateError::NotConfigured(
                "请先填写百度翻译 App ID 与密钥".into(),
            ));
        }
        if req.text.trim().is_empty() {
            return Ok(String::new());
        }
        let target = map_baidu_lang(resolve_target_lang(&req.target_lang, &req.text));
        let salt = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(123456)
            .to_string();
        let app_id = self.app_id.trim();
        let secret = self.secret_key.trim();
        let sign = md5_hex(format!("{app_id}{}{salt}{secret}", req.text).as_bytes());
        let form = format!(
            "q={}&from=auto&to={}&appid={}&salt={}&sign={}",
            url_encode(&req.text),
            url_encode(target),
            url_encode(app_id),
            url_encode(&salt),
            url_encode(&sign)
        );
        let headers = [
            ("Content-Type", "application/x-www-form-urlencoded"),
            ("Accept", "application/json"),
        ];
        let (status, resp) =
            winhttp_post_with_headers(DEFAULT_BAIDU_ENDPOINT, &headers, form.as_bytes(), 15_000)
                .map_err(|e| TranslateError::Failed(e.to_string()))?;
        if !(200..300).contains(&status) {
            return Err(TranslateError::Failed(format!(
                "百度翻译返回 HTTP {status}"
            )));
        }
        parse_baidu_response(&resp)
    }
}

fn map_baidu_lang(lang: &str) -> &'static str {
    match lang.trim().to_ascii_lowercase().as_str() {
        "zh-cn" | "zh" | "zh-hans" => "zh",
        "en" => "en",
        "ja" => "jp",
        "ko" => "kor",
        _ => "zh",
    }
}

fn parse_baidu_response(json: &str) -> Result<String, TranslateError> {
    let val = MiniJson::new(json)
        .parse_value()
        .ok_or_else(|| TranslateError::Failed("解析百度翻译响应失败".into()))?;
    if let Some(code) = val.get("error_code").and_then(JsonVal::as_str) {
        let msg = val
            .get("error_msg")
            .and_then(JsonVal::as_str)
            .unwrap_or("未知错误");
        return Err(TranslateError::Failed(format!(
            "百度翻译错误 ({code})：{msg}"
        )));
    }
    let items = val
        .get("trans_result")
        .and_then(JsonVal::as_array)
        .ok_or_else(|| TranslateError::Failed("百度翻译响应缺少 trans_result".into()))?;
    let mut lines = Vec::with_capacity(items.len());
    for item in items {
        if let Some(dst) = item.get("dst").and_then(JsonVal::as_str) {
            lines.push(dst);
        }
    }
    if lines.is_empty() {
        Err(TranslateError::Failed("百度翻译未返回译文".into()))
    } else {
        Ok(lines.join("\n"))
    }
}

/// 自定义 URL / API Key 翻译接口。
///
/// 发送 `POST {"text":"...","source_lang":"auto","target_lang":"..."}`，
/// 若填写了 API Key 则附带 `Authorization: Bearer <key>`，并兼容常见响应 JSON 字段。
pub struct CustomTranslator {
    pub endpoint: String,
    pub api_key: String,
}

impl Translator for CustomTranslator {
    fn kind(&self) -> TranslatorKind {
        TranslatorKind::CustomEndpoint
    }

    fn name(&self) -> &'static str {
        "自定义接口"
    }

    fn is_available(&self) -> bool {
        let ep = self.endpoint.trim();
        !ep.is_empty() && parse_url(ep).is_ok()
    }

    fn translate(&self, req: &TranslateRequest) -> Result<String, TranslateError> {
        if !self.is_available() {
            return Err(TranslateError::NotConfigured(
                "请先填写有效的自定义接口 URL（以 http:// 或 https:// 开头）".into(),
            ));
        }
        if req.text.trim().is_empty() {
            return Ok(String::new());
        }
        let target = resolve_target_lang(&req.target_lang, &req.text);
        let body = format!(
            r#"{{"text":"{}","source_lang":"{}","target_lang":"{}"}}"#,
            escape_json(&req.text),
            escape_json(&req.source_lang),
            escape_json(target)
        );
        let mut headers: Vec<(&str, String)> = vec![
            ("Content-Type", "application/json".into()),
            ("Accept", "application/json".into()),
        ];
        let trimmed_key = self.api_key.trim();
        if !trimmed_key.is_empty() {
            headers.push(("Authorization", format!("Bearer {trimmed_key}")));
        }
        let header_refs: Vec<(&str, &str)> =
            headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let (status, resp) =
            winhttp_post_with_headers(self.endpoint.trim(), &header_refs, body.as_bytes(), 15_000)
                .map_err(|e| TranslateError::Failed(e.to_string()))?;
        if !(200..300).contains(&status) {
            let detail = extract_error_message(&resp).unwrap_or_else(|| format!("HTTP {status}"));
            return Err(TranslateError::Failed(format!(
                "自定义翻译接口失败：{detail}"
            )));
        }
        parse_custom_response(&resp)
            .ok_or_else(|| TranslateError::Failed("未能从自定义接口响应中解析出译文".into()))
    }
}

/// 兼容常见自建/代理翻译服务的 JSON 响应格式（亦支持纯文本响应）。
fn parse_custom_response(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(val) = MiniJson::new(trimmed).parse_value() {
        for key in [
            "translated_text",
            "translatedText",
            "translation",
            "translated",
            "result",
            "data",
            "text",
        ] {
            if let Some(s) = val.get(key).and_then(JsonVal::as_str) {
                if !s.trim().is_empty() {
                    return Some(s.to_string());
                }
            }
        }
        if let Some(items) = val.get("translations").and_then(JsonVal::as_array) {
            let parts: Vec<&str> = items
                .iter()
                .filter_map(|item| item.get("text").and_then(JsonVal::as_str))
                .collect();
            if !parts.is_empty() {
                return Some(parts.join("\n"));
            }
        }
        if let Some(s) = val
            .get("data")
            .and_then(|d| d.get("text"))
            .and_then(JsonVal::as_str)
        {
            if !s.trim().is_empty() {
                return Some(s.to_string());
            }
        }
        return parse_ai_response_content(AiApiProtocol::OpenAi, trimmed);
    }
    Some(trimmed.to_string())
}

/// 若配置为 `"auto"`（或空），根据原文中文占比自动选择英/中；否则使用指定目标语言。
pub fn resolve_target_lang<'a>(configured: &'a str, text: &str) -> &'a str {
    let trimmed = configured.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        auto_target_lang(text)
    } else {
        trimmed
    }
}

/// 根据原文语言自动决定目标语言：中文占比高则译为英文，否则译为简体中文。
pub fn auto_target_lang(text: &str) -> &'static str {
    let mut total = 0usize;
    let mut cjk = 0usize;
    for ch in text.chars() {
        if !ch.is_whitespace() {
            total += 1;
            if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
                cjk += 1;
            }
        }
    }
    if total > 0 && cjk * 4 >= total {
        "en"
    } else {
        "zh-CN"
    }
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0F) as usize] as char);
            }
        }
    }
    out
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";
const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

/// 纯 Rust 零依赖 RFC 1321 MD5（仅用于百度翻译 API 请求签名）。
fn md5_hex(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(input.len() + 72);
    msg.extend_from_slice(input);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0): (u32, u32, u32, u32) =
        (0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476);
    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, slot) in m.iter_mut().enumerate() {
            *slot = u32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let next_b = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[i])
                    .wrapping_add(m[g])
                    .rotate_left(S[i]),
            );
            a = d;
            d = c;
            c = b;
            b = next_b;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());

    let mut hex = String::with_capacity(32);
    for b in digest {
        hex.push(HEX_LOWER[(b >> 4) as usize] as char);
        hex.push(HEX_LOWER[(b & 0x0F) as usize] as char);
    }
    hex
}

/// 截图翻译流水线：先执行 OCR 提取文字与行边界，再调用翻译引擎生成译文（支持逐行原位覆盖渲染）。
pub fn ocr_and_translate(
    ocr: &OcrManager,
    translator: &dyn Translator,
    frame: &CapturedFrame,
    source_lang: &str,
    target_lang: &str,
) -> Result<TranslateResult, TranslateError> {
    let ocr_result: OcrResult = ocr.recognize(frame)?;
    let source_text = ocr_result.full_text();
    if source_text.trim().is_empty() {
        return Ok(TranslateResult::default());
    }

    let translated_text = translator.translate(&TranslateRequest {
        text: source_text.clone(),
        source_lang: source_lang.into(),
        target_lang: target_lang.into(),
    })?;

    let mut translated_lines = translated_text.lines();
    let lines = ocr_result
        .lines
        .into_iter()
        .map(|original| {
            let translated = translated_lines
                .next()
                .unwrap_or(original.text.as_str())
                .to_string();
            TranslateLine {
                original,
                translated,
            }
        })
        .collect();

    Ok(TranslateResult {
        source_text,
        translated_text,
        lines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_rfc1321_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
    }

    #[test]
    fn deepl_endpoint_switches_between_free_pro_and_custom() {
        assert_eq!(
            deepl_endpoint_for_key("", "abc123:fx"),
            DEFAULT_DEEPL_FREE_ENDPOINT
        );
        assert_eq!(
            deepl_endpoint_for_key("", "abc123"),
            DEFAULT_DEEPL_PRO_ENDPOINT
        );
        assert_eq!(
            deepl_endpoint_for_key("https://proxy.example/v2/translate", "abc123:fx"),
            "https://proxy.example/v2/translate"
        );
    }

    #[test]
    fn parses_deepl_baidu_and_custom_responses() {
        let deepl = r#"{"translations":[{"detected_source_language":"EN","text":"你好，世界"}]}"#;
        assert_eq!(parse_deepl_response(deepl).as_deref(), Some("你好，世界"));

        let baidu_ok = r#"{"from":"en","to":"zh","trans_result":[{"src":"a","dst":"甲"},{"src":"b","dst":"乙"}]}"#;
        assert_eq!(parse_baidu_response(baidu_ok).unwrap(), "甲\n乙");

        let baidu_err = r#"{"error_code":"54003","error_msg":"Invalid Access Limit"}"#;
        assert!(parse_baidu_response(baidu_err).is_err());

        assert_eq!(
            parse_custom_response(r#"{"translated_text":"こんにちは"}"#).as_deref(),
            Some("こんにちは")
        );
        assert_eq!(
            parse_custom_response(r#"{"data":{"text":"你好"}}"#).as_deref(),
            Some("你好")
        );
        assert_eq!(
            parse_custom_response("纯文本译文").as_deref(),
            Some("纯文本译文")
        );
    }

    #[test]
    fn validates_availability_for_four_providers() {
        let custom_ok = TranslationConfig {
            provider: TranslationProviderKind::Custom,
            endpoint: "https://translate.example/api".into(),
            ..TranslationConfig::default()
        };
        assert_eq!(
            create_translator(&custom_ok).kind(),
            TranslatorKind::CustomEndpoint
        );
        assert!(create_translator(&custom_ok).is_available());

        let deepl_missing = TranslationConfig {
            provider: TranslationProviderKind::DeepL,
            ..TranslationConfig::default()
        };
        assert!(!create_translator(&deepl_missing).is_available());

        let baidu_missing = TranslationConfig {
            provider: TranslationProviderKind::Baidu,
            app_id: "123".into(),
            ..TranslationConfig::default()
        };
        assert!(!create_translator(&baidu_missing).is_available());
    }

    #[test]
    fn resolves_target_lang_explicit_and_auto() {
        assert_eq!(resolve_target_lang("ja", "Hello"), "ja");
        assert_eq!(resolve_target_lang("auto", "Hello world"), "zh-CN");
        assert_eq!(resolve_target_lang("auto", "你好世界"), "en");
    }
}
