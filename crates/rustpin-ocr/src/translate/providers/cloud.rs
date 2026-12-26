//! DeepL、百度翻译与腾讯机器翻译后端实现。

use std::time::{SystemTime, UNIX_EPOCH};

use crate::ocr::ai::{
    escape_json, extract_error_message, http_post_with_headers, JsonVal, MiniJson,
};
use crate::sha256::{bytes_to_hex, hmac_sha256, sha256_hex};
use crate::translate::util::*;
use crate::translate::*;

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

pub(in crate::translate) fn map_deepl_target_lang(lang: &str) -> &'static str {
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

pub(in crate::translate) fn map_deepl_source_lang(lang: &str) -> Option<&'static str> {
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

pub(in crate::translate) fn map_baidu_source_lang(lang: &str) -> &'static str {
    if normalize_language_code(lang) == "auto" {
        "auto"
    } else {
        map_baidu_lang(lang)
    }
}

pub(in crate::translate) fn map_baidu_lang(lang: &str) -> &'static str {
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

pub(in crate::translate) fn map_tencent_lang(lang: &str) -> &'static str {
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
