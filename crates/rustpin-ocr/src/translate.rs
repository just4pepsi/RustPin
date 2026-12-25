//! 多引擎翻译抽象与实现模块（独立于 OCR 引擎配置）。
//!
//! 仅保留 7 类常用后端：AI 翻译、DeepL、百度、腾讯、有道、火山、微软翻译。
//! 零新增第三方依赖：统一复用 `ai_ocr` 中的 WinHTTP 与轻量 JSON 解析工具，
//! 并内置纯 Rust RFC 1321 MD5 签名以支持百度翻译 API。

use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::ai_ocr::{
    build_text_request_body, escape_json, extract_error_message, http_post_json,
    http_post_with_headers, is_local_endpoint, normalize_endpoint, parse_ai_response_content,
    parse_url, AiApiProtocol, JsonVal, MiniJson,
};
use crate::sha256::{bytes_to_hex, hmac_sha256, sha256_hex};
use crate::{OcrError, OcrLine, OcrManager, OcrResult};
use rustpin_core::CapturedFrame;

pub const DEFAULT_DEEPL_FREE_ENDPOINT: &str = "https://api-free.deepl.com/v2/translate";
pub const DEFAULT_DEEPL_PRO_ENDPOINT: &str = "https://api.deepl.com/v2/translate";
pub const DEFAULT_BAIDU_ENDPOINT: &str = "https://fanyi-api.baidu.com/api/trans/vip/translate";

/// 翻译语言元信息（统一用于设置页、快捷翻译弹窗搜索筛选及多引擎代码映射）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LanguageOption {
    /// 规范语言代码（如 `"auto"` / `"zh-CN"` / `"zh-TW"` / `"en"` / `"ja"`）
    pub code: &'static str,
    /// 中文展示名称（如 `"简体中文"` / `"英语"`）
    pub name_zh: &'static str,
    /// 英文展示名称（如 `"Chinese (Simplified)"` / `"English"`）
    pub name_en: &'static str,
    /// 拼音与常用别名检索关键词（空格分隔，纯 ASCII 小写）
    pub keywords: &'static str,
}

impl LanguageOption {
    /// 目标语言选择器中的展示文本（`auto` 显式标注「自动（中英互译）」，其余显示中文名）。
    pub const fn display_label(self, for_target: bool) -> &'static str {
        if self.is_auto() {
            if for_target {
                "自动（中英互译）"
            } else {
                "自动检测"
            }
        } else {
            self.name_zh
        }
    }

    pub const fn is_auto(self) -> bool {
        self.code.len() == 4
            && self.code.as_bytes()[0] == b'a'
            && self.code.as_bytes()[1] == b'u'
            && self.code.as_bytes()[2] == b't'
            && self.code.as_bytes()[3] == b'o'
    }
}

/// 全量支持的翻译语言列表（覆盖主流亚洲、欧洲与中东语种）。
pub const TRANSLATION_LANGUAGES: &[LanguageOption] = &[
    LanguageOption {
        code: "auto",
        name_zh: "自动检测",
        name_en: "Auto Detect",
        keywords: "auto zidong zhongying huyi",
    },
    LanguageOption {
        code: "zh-CN",
        name_zh: "简体中文",
        name_en: "Chinese (Simplified)",
        keywords: "zh zh-cn zh-hans cn zhongwen jianti hanyu",
    },
    LanguageOption {
        code: "zh-TW",
        name_zh: "繁体中文",
        name_en: "Chinese (Traditional)",
        keywords: "zh-tw zh-hant cht tw hk fanti zhongwen",
    },
    LanguageOption {
        code: "en",
        name_zh: "英语",
        name_en: "English",
        keywords: "en eng english yingyu yingwen",
    },
    LanguageOption {
        code: "ja",
        name_zh: "日语",
        name_en: "Japanese",
        keywords: "ja jp jpn japanese riyu riwen",
    },
    LanguageOption {
        code: "ko",
        name_zh: "韩语",
        name_en: "Korean",
        keywords: "ko kr kor korean hanyu hanwen",
    },
    LanguageOption {
        code: "fr",
        name_zh: "法语",
        name_en: "French",
        keywords: "fr fra french fayu fawen",
    },
    LanguageOption {
        code: "de",
        name_zh: "德语",
        name_en: "German",
        keywords: "de deu german deyu dewen",
    },
    LanguageOption {
        code: "es",
        name_zh: "西班牙语",
        name_en: "Spanish",
        keywords: "es spa spanish xibanya xiyu",
    },
    LanguageOption {
        code: "ru",
        name_zh: "俄语",
        name_en: "Russian",
        keywords: "ru rus russian eyu ewen",
    },
    LanguageOption {
        code: "pt",
        name_zh: "葡萄牙语",
        name_en: "Portuguese",
        keywords: "pt por portuguese putaoya puyu",
    },
    LanguageOption {
        code: "pt-BR",
        name_zh: "葡萄牙语（巴西）",
        name_en: "Portuguese (Brazil)",
        keywords: "pt-br brazil baxi putaoya",
    },
    LanguageOption {
        code: "it",
        name_zh: "意大利语",
        name_en: "Italian",
        keywords: "it ita italian yidali yiyu",
    },
    LanguageOption {
        code: "ar",
        name_zh: "阿拉伯语",
        name_en: "Arabic",
        keywords: "ar ara arabic alabo ayu",
    },
    LanguageOption {
        code: "th",
        name_zh: "泰语",
        name_en: "Thai",
        keywords: "th tha thai taiyu taiwen",
    },
    LanguageOption {
        code: "vi",
        name_zh: "越南语",
        name_en: "Vietnamese",
        keywords: "vi vie vietnamese yuenan yueyu",
    },
    LanguageOption {
        code: "id",
        name_zh: "印尼语",
        name_en: "Indonesian",
        keywords: "id ind indonesian yinni yindunixiya",
    },
    LanguageOption {
        code: "ms",
        name_zh: "马来语",
        name_en: "Malay",
        keywords: "ms may malay malai",
    },
    LanguageOption {
        code: "nl",
        name_zh: "荷兰语",
        name_en: "Dutch",
        keywords: "nl nld dutch helan",
    },
    LanguageOption {
        code: "pl",
        name_zh: "波兰语",
        name_en: "Polish",
        keywords: "pl pol polish bolan",
    },
    LanguageOption {
        code: "tr",
        name_zh: "土耳其语",
        name_en: "Turkish",
        keywords: "tr tur turkish tuerqi",
    },
    LanguageOption {
        code: "hi",
        name_zh: "印地语",
        name_en: "Hindi",
        keywords: "hi hin hindi yindi yindu",
    },
    LanguageOption {
        code: "uk",
        name_zh: "乌克兰语",
        name_en: "Ukrainian",
        keywords: "uk ukr ukrainian wukelan",
    },
    LanguageOption {
        code: "cs",
        name_zh: "捷克语",
        name_en: "Czech",
        keywords: "cs ces czech jieke",
    },
    LanguageOption {
        code: "sv",
        name_zh: "瑞典语",
        name_en: "Swedish",
        keywords: "sv swe swedish ruidian",
    },
    LanguageOption {
        code: "da",
        name_zh: "丹麦语",
        name_en: "Danish",
        keywords: "da dan danish danmai",
    },
    LanguageOption {
        code: "fi",
        name_zh: "芬兰语",
        name_en: "Finnish",
        keywords: "fi fin finnish fenlan",
    },
    LanguageOption {
        code: "no",
        name_zh: "挪威语",
        name_en: "Norwegian",
        keywords: "no nb nor norwegian nuowei",
    },
    LanguageOption {
        code: "el",
        name_zh: "希腊语",
        name_en: "Greek",
        keywords: "el ell greek xila",
    },
    LanguageOption {
        code: "he",
        name_zh: "希伯来语",
        name_en: "Hebrew",
        keywords: "he heb iw hebrew xibolai",
    },
    LanguageOption {
        code: "ro",
        name_zh: "罗马尼亚语",
        name_en: "Romanian",
        keywords: "ro rom ron romanian luomaniya",
    },
    LanguageOption {
        code: "hu",
        name_zh: "匈牙利语",
        name_en: "Hungarian",
        keywords: "hu hun hungarian xiongyali",
    },
    LanguageOption {
        code: "bg",
        name_zh: "保加利亚语",
        name_en: "Bulgarian",
        keywords: "bg bul bulgarian baojialiya",
    },
    LanguageOption {
        code: "sk",
        name_zh: "斯洛伐克语",
        name_en: "Slovak",
        keywords: "sk slk slovak siluofake",
    },
    LanguageOption {
        code: "fil",
        name_zh: "菲律宾语",
        name_en: "Filipino",
        keywords: "fil tl tagalog filipino feilvbin",
    },
    LanguageOption {
        code: "yue",
        name_zh: "粤语",
        name_en: "Cantonese",
        keywords: "yue cantonese yueyu guangdong",
    },
];

/// 返回全部受支持的翻译语言列表。
pub fn translation_languages() -> &'static [LanguageOption] {
    TRANSLATION_LANGUAGES
}

/// 将任意大小写或旧版别名规范化为内置标准语言代码；未知代码返回 `None`。
pub fn find_language(code: &str) -> Option<&'static LanguageOption> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return Some(&TRANSLATION_LANGUAGES[0]);
    }
    let lower = trimmed.to_ascii_lowercase();
    let canonical = match lower.as_str() {
        "auto" => "auto",
        "zh" | "zh-cn" | "zh-hans" | "zh-chs" => "zh-CN",
        "zh-tw" | "zh-hant" | "zh-cht" | "cht" => "zh-TW",
        "jp" => "ja",
        "kr" | "kor" => "ko",
        "fra" => "fr",
        "spa" => "es",
        "ara" => "ar",
        "vie" => "vi",
        "may" => "ms",
        "ukr" => "uk",
        "swe" => "sv",
        "dan" => "da",
        "fin" => "fi",
        "nb" | "nor" => "no",
        "heb" | "iw" => "he",
        "rom" => "ro",
        "bul" => "bg",
        "tl" => "fil",
        _ => trimmed,
    };
    TRANSLATION_LANGUAGES
        .iter()
        .find(|opt| opt.code.eq_ignore_ascii_case(canonical))
}

/// 规范化语言代码，未知值回退到 `"auto"`。
pub fn normalize_language_code(code: &str) -> &'static str {
    find_language(code).map_or("auto", |opt| opt.code)
}

/// 获取指定语言代码面向界面的展示文案。
pub fn language_display_label(code: &str, for_target: bool) -> &'static str {
    find_language(code)
        .unwrap_or(&TRANSLATION_LANGUAGES[0])
        .display_label(for_target)
}

/// 按中文名、英文名、标准代码及拼音关键词实时筛选语言列表（空查询返回全量）。
pub fn filter_languages(query: &str, for_target: bool) -> Vec<&'static LanguageOption> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return TRANSLATION_LANGUAGES.iter().collect();
    }
    TRANSLATION_LANGUAGES
        .iter()
        .filter(|opt| {
            opt.display_label(for_target).to_lowercase().contains(&q)
                || opt.name_zh.to_lowercase().contains(&q)
                || opt.name_en.to_lowercase().contains(&q)
                || opt.code.to_lowercase().contains(&q)
                || opt.keywords.contains(&q)
        })
        .collect()
}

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
        let target = map_deepl_target_lang(resolve_target_lang(&req.target_lang, &req.text));
        let source_opt = map_deepl_source_lang(&req.source_lang);
        let body = match source_opt {
            Some(src) => format!(
                r#"{{"text":["{}"],"source_lang":"{src}","target_lang":"{target}"}}"#,
                escape_json(&req.text)
            ),
            None => format!(
                r#"{{"text":["{}"],"target_lang":"{target}"}}"#,
                escape_json(&req.text)
            ),
        };
        let auth = format!("DeepL-Auth-Key {}", self.api_key.trim());
        let headers = [
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
            ("Authorization", auth.as_str()),
        ];
        let (status, resp) =
            http_post_with_headers(&self.resolve_endpoint(), &headers, body.as_bytes(), 15_000)
                .map_err(TranslateError::Failed)?;
        if !(200..300).contains(&status) {
            let detail = extract_error_message(&resp).unwrap_or_else(|| format!("HTTP {status}"));
            return Err(TranslateError::Failed(format!("DeepL：{detail}")));
        }
        parse_deepl_response(&resp)
            .ok_or_else(|| TranslateError::Failed("未能从 DeepL 响应中解析出译文".into()))
    }
}

fn map_deepl_target_lang(lang: &str) -> &'static str {
    match normalize_language_code(lang) {
        "zh-CN" => "ZH-HANS",
        "zh-TW" | "yue" => "ZH-HANT",
        "en" => "EN",
        "ja" => "JA",
        "ko" => "KO",
        "fr" => "FR",
        "de" => "DE",
        "es" => "ES",
        "ru" => "RU",
        "pt" => "PT-PT",
        "pt-BR" => "PT-BR",
        "it" => "IT",
        "ar" => "AR",
        "th" => "TH",
        "vi" => "VI",
        "id" => "ID",
        "nl" => "NL",
        "pl" => "PL",
        "tr" => "TR",
        "uk" => "UK",
        "cs" => "CS",
        "sv" => "SV",
        "da" => "DA",
        "fi" => "FI",
        "no" => "NB",
        "el" => "EL",
        "he" => "HE",
        "ro" => "RO",
        "hu" => "HU",
        "bg" => "BG",
        "sk" => "SK",
        _ => "ZH-HANS",
    }
}

fn map_deepl_source_lang(lang: &str) -> Option<&'static str> {
    match normalize_language_code(lang) {
        "auto" => None,
        "zh-CN" | "zh-TW" | "yue" => Some("ZH"),
        "en" => Some("EN"),
        "ja" => Some("JA"),
        "ko" => Some("KO"),
        "fr" => Some("FR"),
        "de" => Some("DE"),
        "es" => Some("ES"),
        "ru" => Some("RU"),
        "pt" | "pt-BR" => Some("PT"),
        "it" => Some("IT"),
        "ar" => Some("AR"),
        "th" => Some("TH"),
        "vi" => Some("VI"),
        "id" => Some("ID"),
        "nl" => Some("NL"),
        "pl" => Some("PL"),
        "tr" => Some("TR"),
        "uk" => Some("UK"),
        "cs" => Some("CS"),
        "sv" => Some("SV"),
        "da" => Some("DA"),
        "fi" => Some("FI"),
        "no" => Some("NB"),
        "el" => Some("EL"),
        "he" => Some("HE"),
        "ro" => Some("RO"),
        "hu" => Some("HU"),
        "bg" => Some("BG"),
        "sk" => Some("SK"),
        _ => None,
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
        let source = map_baidu_source_lang(&req.source_lang);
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
            "q={}&from={}&to={}&appid={}&salt={}&sign={}",
            url_encode(&req.text),
            url_encode(source),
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
            http_post_with_headers(DEFAULT_BAIDU_ENDPOINT, &headers, form.as_bytes(), 15_000)
                .map_err(TranslateError::Failed)?;
        if !(200..300).contains(&status) {
            return Err(TranslateError::Failed(format!(
                "百度翻译返回 HTTP {status}"
            )));
        }
        parse_baidu_response(&resp)
    }
}

fn map_baidu_source_lang(lang: &str) -> &'static str {
    if normalize_language_code(lang) == "auto" {
        "auto"
    } else {
        map_baidu_lang(lang)
    }
}

fn map_baidu_lang(lang: &str) -> &'static str {
    match normalize_language_code(lang) {
        "zh-CN" => "zh",
        "zh-TW" => "cht",
        "yue" => "yue",
        "en" => "en",
        "ja" => "jp",
        "ko" => "kor",
        "fr" => "fra",
        "de" => "de",
        "es" => "spa",
        "ru" => "ru",
        "pt" | "pt-BR" => "pt",
        "it" => "it",
        "ar" => "ara",
        "th" => "th",
        "vi" => "vie",
        "id" => "id",
        "ms" => "may",
        "nl" => "nl",
        "pl" => "pl",
        "tr" => "tr",
        "hi" => "hi",
        "uk" => "ukr",
        "cs" => "cs",
        "sv" => "swe",
        "da" => "dan",
        "fi" => "fin",
        "no" => "nor",
        "el" => "el",
        "he" => "heb",
        "ro" => "rom",
        "hu" => "hu",
        "bg" => "bul",
        "sk" => "sk",
        "fil" => "fil",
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
        let source = map_tencent_source_lang(&req.source_lang);
        let target = map_tencent_lang(resolve_target_lang(&req.target_lang, &req.text));
        let body = format!(
            r#"{{"SourceText":"{}","Source":"{}","Target":"{}","ProjectId":0}}"#,
            escape_json(&req.text),
            escape_json(source),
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
        let (status, resp) = http_post_with_headers(
            "https://tmt.tencentcloudapi.com",
            &headers,
            body.as_bytes(),
            15_000,
        )
        .map_err(TranslateError::Failed)?;
        if !(200..300).contains(&status) {
            return Err(TranslateError::Failed(format!(
                "腾讯翻译返回 HTTP {status}"
            )));
        }
        parse_tencent_response(&resp)
    }
}

fn map_tencent_source_lang(lang: &str) -> &'static str {
    if normalize_language_code(lang) == "auto" {
        "auto"
    } else {
        map_tencent_lang(lang)
    }
}

fn map_tencent_lang(lang: &str) -> &'static str {
    match normalize_language_code(lang) {
        "zh-CN" => "zh",
        "zh-TW" | "yue" => "zh-TW",
        "en" => "en",
        "ja" => "ja",
        "ko" => "ko",
        "fr" => "fr",
        "de" => "de",
        "es" => "es",
        "ru" => "ru",
        "pt" | "pt-BR" => "pt",
        "it" => "it",
        "ar" => "ar",
        "th" => "th",
        "vi" => "vi",
        "id" => "id",
        "ms" => "ms",
        "nl" => "nl",
        "pl" => "pl",
        "tr" => "tr",
        "hi" => "hi",
        "uk" => "uk",
        "cs" => "cs",
        "sv" => "sv",
        "da" => "da",
        "fi" => "fi",
        "no" => "no",
        "el" => "el",
        "he" => "he",
        "ro" => "ro",
        "hu" => "hu",
        "bg" => "bg",
        "sk" => "sk",
        "fil" => "fil",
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
        let source = map_youdao_source_lang(&req.source_lang);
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
            "q={}&from={}&to={}&appKey={}&salt={}&signType=v3&curtime={}&sign={}",
            url_encode(&req.text),
            url_encode(source),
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
        let (status, resp) = http_post_with_headers(
            "https://openapi.youdao.com/api",
            &headers,
            form.as_bytes(),
            15_000,
        )
        .map_err(TranslateError::Failed)?;
        if !(200..300).contains(&status) {
            return Err(TranslateError::Failed(format!(
                "有道翻译返回 HTTP {status}"
            )));
        }
        parse_youdao_response(&resp)
    }
}

fn map_youdao_source_lang(lang: &str) -> &'static str {
    if normalize_language_code(lang) == "auto" {
        "auto"
    } else {
        map_youdao_lang(lang)
    }
}

fn map_youdao_lang(lang: &str) -> &'static str {
    match normalize_language_code(lang) {
        "zh-CN" => "zh-CHS",
        "zh-TW" => "zh-CHT",
        "yue" => "yue",
        "en" => "en",
        "ja" => "ja",
        "ko" => "ko",
        "fr" => "fr",
        "de" => "de",
        "es" => "es",
        "ru" => "ru",
        "pt" | "pt-BR" => "pt",
        "it" => "it",
        "ar" => "ar",
        "th" => "th",
        "vi" => "vi",
        "id" => "id",
        "ms" => "ms",
        "nl" => "nl",
        "pl" => "pl",
        "tr" => "tr",
        "hi" => "hi",
        "uk" => "uk",
        "cs" => "cs",
        "sv" => "sv",
        "da" => "da",
        "fi" => "fi",
        "no" => "no",
        "el" => "el",
        "he" => "he",
        "ro" => "ro",
        "hu" => "hu",
        "bg" => "bg",
        "sk" => "sk",
        "fil" => "tl",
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
        let source = map_volcano_source_lang(&req.source_lang);
        let target = map_volcano_lang(resolve_target_lang(&req.target_lang, &req.text));
        let body = format!(
            r#"{{"SourceLanguage":"{}","TargetLanguage":"{}","TextList":["{}"]}}"#,
            escape_json(source),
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
        let (status, resp) = http_post_with_headers(
            "https://translate.volcengineapi.com",
            &headers,
            body.as_bytes(),
            15_000,
        )
        .map_err(TranslateError::Failed)?;
        if !(200..300).contains(&status) {
            return Err(TranslateError::Failed(format!(
                "火山翻译返回 HTTP {status}"
            )));
        }
        parse_volcano_response(&resp)
    }
}

fn map_volcano_source_lang(lang: &str) -> &'static str {
    if normalize_language_code(lang) == "auto" {
        "auto"
    } else {
        map_volcano_lang(lang)
    }
}

fn map_volcano_lang(lang: &str) -> &'static str {
    match normalize_language_code(lang) {
        "zh-CN" => "zh",
        "zh-TW" | "yue" => "zh-Hant",
        "en" => "en",
        "ja" => "ja",
        "ko" => "ko",
        "fr" => "fr",
        "de" => "de",
        "es" => "es",
        "ru" => "ru",
        "pt" | "pt-BR" => "pt",
        "it" => "it",
        "ar" => "ar",
        "th" => "th",
        "vi" => "vi",
        "id" => "id",
        "ms" => "ms",
        "nl" => "nl",
        "pl" => "pl",
        "tr" => "tr",
        "hi" => "hi",
        "uk" => "uk",
        "cs" => "cs",
        "sv" => "sv",
        "da" => "da",
        "fi" => "fi",
        "no" => "nb",
        "el" => "el",
        "he" => "he",
        "ro" => "ro",
        "hu" => "hu",
        "bg" => "bg",
        "sk" => "sk",
        "fil" => "tl",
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
        let endpoint = if normalize_language_code(&req.source_lang) == "auto" {
            format!(
                "https://api.cognitive.microsofttranslator.com/translate?api-version=3.0&to={target}"
            )
        } else {
            let source = map_microsoft_lang(&req.source_lang);
            format!(
                "https://api.cognitive.microsofttranslator.com/translate?api-version=3.0&from={source}&to={target}"
            )
        };
        let body = format!(r#"[{{"Text":"{}"}}]"#, escape_json(&req.text));
        let mut headers = vec![
            ("Content-Type", "application/json"),
            ("Accept", "application/json"),
            ("Ocp-Apim-Subscription-Key", self.api_key.trim()),
        ];
        if !self.region.trim().is_empty() {
            headers.push(("Ocp-Apim-Subscription-Region", self.region.trim()));
        }
        let (status, resp) = http_post_with_headers(&endpoint, &headers, body.as_bytes(), 15_000)
            .map_err(TranslateError::Failed)?;
        if !(200..300).contains(&status) {
            let detail = extract_error_message(&resp).unwrap_or_else(|| format!("HTTP {status}"));
            return Err(TranslateError::Failed(format!("微软翻译：{detail}")));
        }
        parse_microsoft_response(&resp)
    }
}

fn map_microsoft_lang(lang: &str) -> &'static str {
    match normalize_language_code(lang) {
        "zh-CN" => "zh-Hans",
        "zh-TW" => "zh-Hant",
        "yue" => "yue",
        "en" => "en",
        "ja" => "ja",
        "ko" => "ko",
        "fr" => "fr",
        "de" => "de",
        "es" => "es",
        "ru" => "ru",
        "pt" => "pt-pt",
        "pt-BR" => "pt",
        "it" => "it",
        "ar" => "ar",
        "th" => "th",
        "vi" => "vi",
        "id" => "id",
        "ms" => "ms",
        "nl" => "nl",
        "pl" => "pl",
        "tr" => "tr",
        "hi" => "hi",
        "uk" => "uk",
        "cs" => "cs",
        "sv" => "sv",
        "da" => "da",
        "fi" => "fi",
        "no" => "nb",
        "el" => "el",
        "he" => "he",
        "ro" => "ro",
        "hu" => "hu",
        "bg" => "bg",
        "sk" => "sk",
        "fil" => "fil",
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
    fn language_catalog_search_and_normalization_work() {
        assert!(translation_languages().len() >= 30);
        assert_eq!(normalize_language_code("zh"), "zh-CN");
        assert_eq!(normalize_language_code("zh-hant"), "zh-TW");
        assert_eq!(normalize_language_code("JP"), "ja");
        assert_eq!(normalize_language_code("unknown-xx"), "auto");

        let by_zh = filter_languages("法语", true);
        assert!(by_zh.iter().any(|l| l.code == "fr"));

        let by_en = filter_languages("japanese", false);
        assert!(by_en.iter().any(|l| l.code == "ja"));

        let by_pinyin = filter_languages("xibanya", true);
        assert!(by_pinyin.iter().any(|l| l.code == "es"));

        assert_eq!(language_display_label("auto", true), "自动（中英互译）");
        assert_eq!(language_display_label("auto", false), "自动检测");
    }

    #[test]
    fn provider_language_mappings_cover_extended_languages() {
        assert_eq!(map_deepl_target_lang("zh-TW"), "ZH-HANT");
        assert_eq!(map_deepl_target_lang("pt-BR"), "PT-BR");
        assert_eq!(map_deepl_source_lang("auto"), None);
        assert_eq!(map_deepl_source_lang("zh-CN"), Some("ZH"));

        assert_eq!(map_baidu_lang("zh-TW"), "cht");
        assert_eq!(map_baidu_lang("fr"), "fra");
        assert_eq!(map_baidu_lang("es"), "spa");
        assert_eq!(map_baidu_source_lang("auto"), "auto");

        assert_eq!(map_tencent_lang("ja"), "ja");
        assert_eq!(map_tencent_lang("ko"), "ko");
        assert_eq!(map_tencent_lang("zh-TW"), "zh-TW");

        assert_eq!(map_youdao_lang("zh-CN"), "zh-CHS");
        assert_eq!(map_youdao_lang("zh-TW"), "zh-CHT");
        assert_eq!(map_youdao_lang("fil"), "tl");

        assert_eq!(map_volcano_lang("no"), "nb");
        assert_eq!(map_microsoft_lang("zh-TW"), "zh-Hant");
        assert_eq!(map_microsoft_lang("pt"), "pt-pt");
        assert_eq!(map_microsoft_lang("pt-BR"), "pt");
    }
}
