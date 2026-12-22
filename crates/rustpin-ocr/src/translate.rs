//! 多引擎翻译抽象与实现模块（独立于 OCR 引擎配置）。
//!
//! 仅保留 7 类常用后端：AI 翻译、DeepL、百度、腾讯、有道、火山、微软翻译。
//! 零新增第三方依赖：统一复用 `ai_ocr` 中的 WinHTTP 与轻量 JSON 解析工具，
//! 并内置纯 Rust RFC 1321 MD5 签名以支持百度翻译 API。

use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::ai_ocr::{
    build_text_request_body, escape_json, extract_error_message, is_local_endpoint,
    normalize_endpoint, parse_ai_response_content, parse_url, winhttp_post_json,
    winhttp_post_with_headers, AiApiProtocol, JsonVal, MiniJson,
};
use crate::sha256::{bytes_to_hex, hmac_sha256, sha256_hex};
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
    /// 腾讯机器翻译 API
    Tencent,
    /// 有道文本翻译 API
    Youdao,
    /// 火山引擎机器翻译 API
    Volcano,
    /// 微软 Translator V3 API
    Microsoft,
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
    /// 腾讯机器翻译 API（Secret ID + Secret Key）
    Tencent,
    /// 有道文本翻译 API（App ID + 应用密钥）
    Youdao,
    /// 火山引擎机器翻译 API（Access Key + Secret Key）
    Volcano,
    /// 微软 Translator V3 API（Key + 可选地域）
    Microsoft,
}

impl TranslationProviderKind {
    pub fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "deepl" => Self::DeepL,
            "baidu" => Self::Baidu,
            "tencent" => Self::Tencent,
            "youdao" => Self::Youdao,
            "volcano" => Self::Volcano,
            "microsoft" => Self::Microsoft,
            _ => Self::Ai,
        }
    }

    pub fn as_key(self) -> &'static str {
        match self {
            Self::Ai => "ai",
            Self::DeepL => "deepl",
            Self::Baidu => "baidu",
            Self::Tencent => "tencent",
            Self::Youdao => "youdao",
            Self::Volcano => "volcano",
            Self::Microsoft => "microsoft",
        }
    }
}

/// 独立于 OCR 配置的运行时翻译参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationConfig {
    pub provider: TranslationProviderKind,
    /// 目标语言：`"auto"` / `"zh-CN"` / `"en"` / `"ja"` / `"ko"`
    pub target_lang: String,
    /// 接口地址（AI 翻译必填，DeepL 可选覆盖）
    pub endpoint: String,
    /// API Key（AI / DeepL）或百度翻译密钥
    pub api_key: String,
    /// 百度翻译 App ID
    pub app_id: String,
    /// AI 翻译模型名称
    pub model: String,
    /// 服务端签名密钥（腾讯 Secret Key / 火山 Secret Key）。
    pub secret_key: String,
    /// 腾讯地域或微软资源地域。
    pub region: String,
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
            secret_key: String::new(),
            region: String::new(),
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
        TranslationProviderKind::Tencent => Box::new(TencentTranslator {
            secret_id: config.app_id.trim().to_string(),
            secret_key: config.secret_key.trim().to_string(),
            region: config.region.trim().to_string(),
        }),
        TranslationProviderKind::Youdao => Box::new(YoudaoTranslator {
            app_id: config.app_id.trim().to_string(),
            secret_key: config.api_key.trim().to_string(),
        }),
        TranslationProviderKind::Volcano => Box::new(VolcanoTranslator {
            access_key: config.app_id.trim().to_string(),
            secret_key: config.secret_key.trim().to_string(),
        }),
        TranslationProviderKind::Microsoft => Box::new(MicrosoftTranslator {
            api_key: config.api_key.trim().to_string(),
            region: config.region.trim().to_string(),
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

/// 腾讯机器翻译（TC3-HMAC-SHA256 签名）。
pub struct TencentTranslator {
    pub secret_id: String,
    pub secret_key: String,
    pub region: String,
}

impl Translator for TencentTranslator {
    fn kind(&self) -> TranslatorKind {
        TranslatorKind::Tencent
    }

    fn name(&self) -> &'static str {
        "腾讯翻译"
    }

    fn is_available(&self) -> bool {
        !self.secret_id.trim().is_empty()
            && !self.secret_key.trim().is_empty()
            && !self.region.trim().is_empty()
    }

    fn translate(&self, req: &TranslateRequest) -> Result<String, TranslateError> {
        if !self.is_available() {
            return Err(TranslateError::NotConfigured(
                "请先填写腾讯翻译 Secret ID、Secret Key 与地域".into(),
            ));
        }
        if req.text.trim().is_empty() {
            return Ok(String::new());
        }
        let target = map_tencent_lang(resolve_target_lang(&req.target_lang, &req.text));
        let body = format!(
            r#"{{"SourceText":"{}","Source":"auto","Target":"{}","ProjectId":0}}"#,
            escape_json(&req.text),
            escape_json(target)
        );
        let timestamp = unix_timestamp();
        let (date, _) = utc_datetime(timestamp);
        let nonce = (SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(timestamp as u128)
            % 2_147_483_647) as u64;
        let canonical_headers =
            "content-type:application/json; charset=utf-8\nhost:tmt.tencentcloudapi.com\n";
        let canonical_request = format!(
            "POST\n/\n\n{canonical_headers}\ncontent-type;host\n{}",
            sha256_hex(body.as_bytes())
        );
        let credential_scope = format!("{date}/tmt/tc3_request");
        let string_to_sign = format!(
            "TC3-HMAC-SHA256\n{timestamp}\n{credential_scope}\n{}",
            sha256_hex(canonical_request.as_bytes())
        );
        let date_key = hmac_sha256(self.secret_key.as_bytes(), date.as_bytes());
        let service_key = hmac_sha256(&date_key, b"tmt");
        let signing_key = hmac_sha256(&service_key, b"tc3_request");
        let signature = bytes_to_hex(&hmac_sha256(&signing_key, string_to_sign.as_bytes()));
        let authorization = format!(
            "TC3-HMAC-SHA256 Credential={}/{}, SignedHeaders=content-type;host, Signature={}",
            self.secret_id.trim(),
            credential_scope,
            signature
        );
        let timestamp_header = timestamp.to_string();
        let nonce_header = nonce.to_string();
        let region = self.region.trim();
        let headers = [
            ("Content-Type", "application/json; charset=utf-8"),
            ("Host", "tmt.tencentcloudapi.com"),
            ("X-TC-Action", "TextTranslate"),
            ("X-TC-Version", "2018-03-21"),
            ("X-TC-Region", region),
            ("X-TC-Timestamp", timestamp_header.as_str()),
            ("X-TC-Nonce", nonce_header.as_str()),
            ("Authorization", authorization.as_str()),
        ];
        let (status, resp) = winhttp_post_with_headers(
            "https://tmt.tencentcloudapi.com",
            &headers,
            body.as_bytes(),
            15_000,
        )
        .map_err(|e| TranslateError::Failed(e.to_string()))?;
        if !(200..300).contains(&status) {
            return Err(TranslateError::Failed(format!(
                "腾讯翻译返回 HTTP {status}"
            )));
        }
        parse_tencent_response(&resp)
    }
}

fn map_tencent_lang(lang: &str) -> &'static str {
    match lang.trim().to_ascii_lowercase().as_str() {
        "zh-cn" | "zh" | "zh-hans" => "zh",
        "en" => "en",
        "ja" => "jp",
        "ko" => "kr",
        _ => "zh",
    }
}

fn parse_tencent_response(json: &str) -> Result<String, TranslateError> {
    let val = MiniJson::new(json)
        .parse_value()
        .ok_or_else(|| TranslateError::Failed("解析腾讯翻译响应失败".into()))?;
    if let Some(error) = val.get("Response").and_then(|r| r.get("Error")) {
        let code = error
            .get("Code")
            .and_then(JsonVal::as_str)
            .unwrap_or("未知错误");
        let message = error
            .get("Message")
            .and_then(JsonVal::as_str)
            .unwrap_or("未知错误");
        return Err(TranslateError::Failed(format!(
            "腾讯翻译错误 ({code})：{message}"
        )));
    }
    val.get("Response")
        .and_then(|r| r.get("TargetText"))
        .and_then(JsonVal::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| TranslateError::Failed("腾讯翻译未返回译文".into()))
}

/// 有道文本翻译 API。
pub struct YoudaoTranslator {
    pub app_id: String,
    pub secret_key: String,
}

impl Translator for YoudaoTranslator {
    fn kind(&self) -> TranslatorKind {
        TranslatorKind::Youdao
    }

    fn name(&self) -> &'static str {
        "有道翻译"
    }

    fn is_available(&self) -> bool {
        !self.app_id.trim().is_empty() && !self.secret_key.trim().is_empty()
    }

    fn translate(&self, req: &TranslateRequest) -> Result<String, TranslateError> {
        if !self.is_available() {
            return Err(TranslateError::NotConfigured(
                "请先填写有道翻译应用 ID 与应用密钥".into(),
            ));
        }
        if req.text.trim().is_empty() {
            return Ok(String::new());
        }
        let target = map_youdao_lang(resolve_target_lang(&req.target_lang, &req.text));
        let app_id = self.app_id.trim();
        let salt = unix_timestamp().to_string();
        let curtime = unix_timestamp().to_string();
        let sign_input = format!(
            "{app_id}{}{salt}{curtime}{secret}",
            truncate_youdao_q(&req.text),
            secret = self.secret_key.trim()
        );
        let sign = sha256_hex(sign_input.as_bytes());
        let form = format!(
            "q={}&from=auto&to={}&appKey={}&salt={}&signType=v3&curtime={}&sign={}",
            url_encode(&req.text),
            url_encode(target),
            url_encode(app_id),
            url_encode(&salt),
            url_encode(&curtime),
            url_encode(&sign)
        );
        let headers = [
            ("Content-Type", "application/x-www-form-urlencoded"),
            ("Accept", "application/json"),
        ];
        let (status, resp) = winhttp_post_with_headers(
            "https://openapi.youdao.com/api",
            &headers,
            form.as_bytes(),
            15_000,
        )
        .map_err(|e| TranslateError::Failed(e.to_string()))?;
        if !(200..300).contains(&status) {
            return Err(TranslateError::Failed(format!(
                "有道翻译返回 HTTP {status}"
            )));
        }
        parse_youdao_response(&resp)
    }
}

fn map_youdao_lang(lang: &str) -> &'static str {
    match lang.trim().to_ascii_lowercase().as_str() {
        "zh-cn" | "zh" | "zh-hans" => "zh-CHS",
        "en" => "en",
        "ja" => "ja",
        "ko" => "ko",
        _ => "zh-CHS",
    }
}

fn truncate_youdao_q(q: &str) -> String {
    let chars: Vec<char> = q.chars().collect();
    if chars.len() <= 20 {
        return q.to_string();
    }
    let first: String = chars[..10].iter().collect();
    let last: String = chars[chars.len() - 10..].iter().collect();
    format!("{first}{len}{last}", len = chars.len())
}

fn parse_youdao_response(json: &str) -> Result<String, TranslateError> {
    let val = MiniJson::new(json)
        .parse_value()
        .ok_or_else(|| TranslateError::Failed("解析有道翻译响应失败".into()))?;
    if let Some(code) = val.get("errorCode").and_then(JsonVal::as_str) {
        if code != "0" {
            return Err(TranslateError::Failed(format!("有道翻译错误 ({code})")));
        }
    }
    let items = val
        .get("translation")
        .and_then(JsonVal::as_array)
        .ok_or_else(|| TranslateError::Failed("有道翻译响应缺少 translation".into()))?;
    let parts: Vec<&str> = items.iter().filter_map(|item| item.as_str()).collect();
    if parts.is_empty() {
        Err(TranslateError::Failed("有道翻译未返回译文".into()))
    } else {
        Ok(parts.join("\n"))
    }
}

/// 火山引擎机器翻译（HMAC-SHA256 签名）。
pub struct VolcanoTranslator {
    pub access_key: String,
    pub secret_key: String,
}

impl Translator for VolcanoTranslator {
    fn kind(&self) -> TranslatorKind {
        TranslatorKind::Volcano
    }

    fn name(&self) -> &'static str {
        "火山翻译"
    }

    fn is_available(&self) -> bool {
        !self.access_key.trim().is_empty() && !self.secret_key.trim().is_empty()
    }

    fn translate(&self, req: &TranslateRequest) -> Result<String, TranslateError> {
        if !self.is_available() {
            return Err(TranslateError::NotConfigured(
                "请先填写火山翻译 Access Key 与 Secret Key".into(),
            ));
        }
        if req.text.trim().is_empty() {
            return Ok(String::new());
        }
        let target = map_volcano_lang(resolve_target_lang(&req.target_lang, &req.text));
        let body = format!(
            r#"{{"SourceLanguage":"auto","TargetLanguage":"{}","TextList":["{}"]}}"#,
            escape_json(target),
            escape_json(&req.text)
        );
        let timestamp = unix_timestamp();
        let (short_date, datetime) = utc_datetime(timestamp);
        let payload_hash = sha256_hex(body.as_bytes());
        let canonical_headers = format!(
                "content-type:application/json\nhost:translate.volcengineapi.com\nx-content-sha256:{payload_hash}\nx-date:{datetime}\n"
            );
        let canonical_request = format!(
                "POST\n/\n\n{canonical_headers}\ncontent-type;host;x-content-sha256;x-date\n{payload_hash}"
            );
        let credential_scope = format!("{short_date}/cn-north-1/translate/request");
        let string_to_sign = format!(
            "HMAC-SHA256\n{datetime}\n{credential_scope}\n{}",
            sha256_hex(canonical_request.as_bytes())
        );
        let date_key = hmac_sha256(self.secret_key.as_bytes(), short_date.as_bytes());
        let region_key = hmac_sha256(&date_key, b"cn-north-1");
        let service_key = hmac_sha256(&region_key, b"translate");
        let signing_key = hmac_sha256(&service_key, b"request");
        let signature = bytes_to_hex(&hmac_sha256(&signing_key, string_to_sign.as_bytes()));
        let authorization = format!(
                "HMAC-SHA256 Credential={}/{}, SignedHeaders=content-type;host;x-content-sha256;x-date, Signature={}",
                self.access_key.trim(),
                credential_scope,
                signature
            );
        let headers = [
            ("Content-Type", "application/json"),
            ("Host", "translate.volcengineapi.com"),
            ("X-Date", datetime.as_str()),
            ("X-Content-Sha256", payload_hash.as_str()),
            ("Authorization", authorization.as_str()),
        ];
        let (status, resp) = winhttp_post_with_headers(
            "https://translate.volcengineapi.com",
            &headers,
            body.as_bytes(),
            15_000,
        )
        .map_err(|e| TranslateError::Failed(e.to_string()))?;
        if !(200..300).contains(&status) {
            return Err(TranslateError::Failed(format!(
                "火山翻译返回 HTTP {status}"
            )));
        }
        parse_volcano_response(&resp)
    }
}

fn map_volcano_lang(lang: &str) -> &'static str {
    match lang.trim().to_ascii_lowercase().as_str() {
        "zh-cn" | "zh" | "zh-hans" => "zh",
        "en" => "en",
        "ja" => "ja",
        "ko" => "ko",
        _ => "zh",
    }
}

fn parse_volcano_response(json: &str) -> Result<String, TranslateError> {
    let val = MiniJson::new(json)
        .parse_value()
        .ok_or_else(|| TranslateError::Failed("解析火山翻译响应失败".into()))?;
    let items = val
        .get("TranslationList")
        .and_then(JsonVal::as_array)
        .ok_or_else(|| TranslateError::Failed("火山翻译响应缺少 TranslationList".into()))?;
    let parts: Vec<&str> = items
        .iter()
        .filter_map(|item| item.get("Translation").and_then(JsonVal::as_str))
        .collect();
    if parts.is_empty() {
        Err(TranslateError::Failed("火山翻译未返回译文".into()))
    } else {
        Ok(parts.join("\n"))
    }
}

/// 微软 Translator V3 文本翻译 API。
pub struct MicrosoftTranslator {
    pub api_key: String,
    pub region: String,
}

impl Translator for MicrosoftTranslator {
    fn kind(&self) -> TranslatorKind {
        TranslatorKind::Microsoft
    }

    fn name(&self) -> &'static str {
        "微软翻译"
    }

    fn is_available(&self) -> bool {
        !self.api_key.trim().is_empty()
    }

    fn translate(&self, req: &TranslateRequest) -> Result<String, TranslateError> {
        if !self.is_available() {
            return Err(TranslateError::NotConfigured(
                "请先填写微软翻译 API Key".into(),
            ));
        }
        if req.text.trim().is_empty() {
            return Ok(String::new());
        }
        let target = map_microsoft_lang(resolve_target_lang(&req.target_lang, &req.text));
        let endpoint = format!(
            "https://api.cognitive.microsofttranslator.com/translate?api-version=3.0&to={target}"
        );
        let body = format!(r#"[{{"Text":"{}"}}]"#, escape_json(&req.text));
        let mut headers = vec![
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
            ("Ocp-Apim-Subscription-Key", self.api_key.trim()),
        ];
        if !self.region.trim().is_empty() {
            headers.push(("Ocp-Apim-Subscription-Region", self.region.trim()));
        }
        let (status, resp) =
            winhttp_post_with_headers(&endpoint, &headers, body.as_bytes(), 15_000)
                .map_err(|e| TranslateError::Failed(e.to_string()))?;
        if !(200..300).contains(&status) {
            let detail = extract_error_message(&resp).unwrap_or_else(|| format!("HTTP {status}"));
            return Err(TranslateError::Failed(format!("微软翻译失败：{detail}")));
        }
        parse_microsoft_response(&resp)
    }
}

fn map_microsoft_lang(lang: &str) -> &'static str {
    match lang.trim().to_ascii_lowercase().as_str() {
        "zh-cn" | "zh" | "zh-hans" => "zh-Hans",
        "en" => "en",
        "ja" => "ja",
        "ko" => "ko",
        _ => "zh-Hans",
    }
}

fn parse_microsoft_response(json: &str) -> Result<String, TranslateError> {
    let val = MiniJson::new(json)
        .parse_value()
        .ok_or_else(|| TranslateError::Failed("解析微软翻译响应失败".into()))?;
    let items = val
        .as_array()
        .ok_or_else(|| TranslateError::Failed("微软翻译响应格式错误".into()))?;
    let parts: Vec<&str> = items
        .iter()
        .filter_map(|item| {
            item.get("translations")
                .and_then(JsonVal::as_array)?
                .first()
                .and_then(|t| t.get("text"))
                .and_then(JsonVal::as_str)
        })
        .collect();
    if parts.is_empty() {
        Err(TranslateError::Failed("微软翻译未返回译文".into()))
    } else {
        Ok(parts.join("\n"))
    }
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

fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn utc_datetime(timestamp: u64) -> (String, String) {
    let days = (timestamp / 86_400) as i64;
    let seconds = (timestamp % 86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    let hour = seconds / 3_600;
    let minute = (seconds % 3_600) / 60;
    let second = seconds % 60;
    (
        format!("{year:04}{month:02}{day:02}"),
        format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z"),
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    (year, month as u32, day as u32)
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
    fn parses_supported_provider_responses() {
        let deepl = r#"{"translations":[{"detected_source_language":"EN","text":"你好，世界"}]}"#;
        assert_eq!(parse_deepl_response(deepl).as_deref(), Some("你好，世界"));

        let baidu_ok = r#"{"from":"en","to":"zh","trans_result":[{"src":"a","dst":"甲"},{"src":"b","dst":"乙"}]}"#;
        assert_eq!(parse_baidu_response(baidu_ok).unwrap(), "甲\n乙");

        let baidu_err = r#"{"error_code":"54003","error_msg":"Invalid Access Limit"}"#;
        assert!(parse_baidu_response(baidu_err).is_err());

        let tencent = r#"{"Response":{"TargetText":"你好","RequestId":"test"}}"#;
        assert_eq!(parse_tencent_response(tencent).unwrap(), "你好");

        let youdao = r#"{"errorCode":"0","translation":["你好"]}"#;
        assert_eq!(parse_youdao_response(youdao).unwrap(), "你好");

        let volcano = r#"{"TranslationList":[{"Translation":"你好"}]}"#;
        assert_eq!(parse_volcano_response(volcano).unwrap(), "你好");

        let microsoft = r#"[{"translations":[{"text":"你好","to":"zh-Hans"}]}]"#;
        assert_eq!(parse_microsoft_response(microsoft).unwrap(), "你好");
    }

    #[test]
    fn validates_provider_availability() {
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

        let tencent_ok = TranslationConfig {
            provider: TranslationProviderKind::Tencent,
            app_id: "secret-id".into(),
            secret_key: "secret-key".into(),
            region: "ap-guangzhou".into(),
            ..TranslationConfig::default()
        };
        assert!(create_translator(&tencent_ok).is_available());

        let microsoft_ok = TranslationConfig {
            provider: TranslationProviderKind::Microsoft,
            api_key: "key".into(),
            ..TranslationConfig::default()
        };
        assert!(create_translator(&microsoft_ok).is_available());
    }

    #[test]
    fn resolves_target_lang_explicit_and_auto() {
        assert_eq!(resolve_target_lang("ja", "Hello"), "ja");
        assert_eq!(resolve_target_lang("auto", "Hello world"), "zh-CN");
        assert_eq!(resolve_target_lang("auto", "你好世界"), "en");
    }
}
