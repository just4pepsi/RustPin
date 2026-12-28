//! 有道智云、火山翻译与微软必应翻译后端实现。

use crate::ocr::ai::{
    escape_json, extract_error_message, http_post_with_headers, JsonVal, MiniJson,
};
use crate::sha256::{bytes_to_hex, hmac_sha256, sha256_hex};
use crate::translate::util::*;
use crate::translate::*;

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

pub(in crate::translate) fn map_youdao_lang(lang: &str) -> &'static str {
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

pub(in crate::translate) fn map_volcano_lang(lang: &str) -> &'static str {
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

pub(in crate::translate) fn map_microsoft_lang(lang: &str) -> &'static str {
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
