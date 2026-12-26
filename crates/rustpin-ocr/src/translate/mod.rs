//! 多引擎翻译抽象与实现模块（AI / DeepL / 百度 / 腾讯 / 有道 / 火山 / 微软）。

mod languages;
mod providers;
#[cfg(test)]
mod tests;
mod util;

use thiserror::Error;

use crate::ocr::ai::{
    build_text_request_body, extract_error_message, http_post_json, is_local_endpoint,
    normalize_endpoint, parse_ai_response_content, parse_url, AiApiProtocol,
};
use crate::{OcrError, OcrLine, OcrManager, OcrResult};
pub use languages::*;
pub use providers::{
    BaiduTranslator, DeepLTranslator, MicrosoftTranslator, TencentTranslator, VolcanoTranslator,
    YoudaoTranslator,
};
use rustpin_core::CapturedFrame;
pub use util::{auto_target_lang, resolve_target_lang};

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

    /// 返回面向 UI 展示的中文服务名称。
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Ai => "AI 翻译",
            Self::DeepL => "DeepL",
            Self::Baidu => "百度翻译",
            Self::Tencent => "腾讯翻译",
            Self::Youdao => "有道翻译",
            Self::Volcano => "火山翻译",
            Self::Microsoft => "微软翻译",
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

/// 按独立翻译配置执行一次翻译（源语言自动检测，目标语言使用配置中的 `target_lang`）。
pub fn translate_with_config(
    config: &TranslationConfig,
    text: &str,
) -> Result<String, TranslateError> {
    translate_text_with_langs(config, text, "auto", &config.target_lang)
}

/// 按独立翻译配置与显式指定的源/目标语言执行一次翻译（供快捷翻译弹窗与设置内快捷翻译共用）。
pub fn translate_text_with_langs(
    config: &TranslationConfig,
    text: &str,
    source_lang: &str,
    target_lang: &str,
) -> Result<String, TranslateError> {
    if text.trim().is_empty() {
        return Ok(String::new());
    }
    let source = normalize_language_code(source_lang).to_string();
    let target = resolve_target_lang(target_lang, text).to_string();
    let req = TranslateRequest {
        text: text.to_string(),
        source_lang: source,
        target_lang: target,
    };
    create_translator(config).translate(&req)
}

/// 发送短句验证当前翻译配置是否可用，并返回示例译文。
pub fn test_translation(config: &TranslationConfig) -> Result<String, TranslateError> {
    let norm_target = normalize_language_code(&config.target_lang);
    let sample = if matches!(norm_target, "zh-CN" | "zh-TW" | "yue") {
        "Hello world"
    } else {
        "你好世界"
    };
    let target = resolve_target_lang(norm_target, sample).to_string();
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
        let target_desc = find_language(target)
            .filter(|opt| !opt.is_auto())
            .map_or(target, |opt| opt.name_zh);
        let source_norm = normalize_language_code(&req.source_lang);
        let prompt = if source_norm == "auto" {
            format!(
                "将以下内容准确翻译为{target_desc}，严格保持原有行数与换行结构，仅输出译文，不要解释：\n\n{}",
                req.text
            )
        } else {
            let src_desc = find_language(source_norm).map_or(source_norm, |opt| opt.name_zh);
            format!(
                "将以下{src_desc}内容准确翻译为{target_desc}，严格保持原有行数与换行结构，仅输出译文，不要解释：\n\n{}",
                req.text
            )
        };
        let endpoint = normalize_endpoint(self.config.protocol, self.config.endpoint.trim());
        let body = build_text_request_body(
            self.config.protocol,
            self.config.model.trim(),
            &prompt,
            None,
        );
        let (status, resp) = http_post_json(
            self.config.protocol,
            &endpoint,
            self.config.api_key.trim(),
            body.as_bytes(),
        )
        .map_err(TranslateError::Failed)?;
        if !(200..300).contains(&status) {
            let detail = extract_error_message(&resp).unwrap_or_else(|| format!("HTTP {status}"));
            return Err(TranslateError::Failed(detail));
        }
        parse_ai_response_content(self.config.protocol, &resp)
            .ok_or_else(|| TranslateError::Failed("未能从 AI 响应中解析出译文".into()))
    }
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
