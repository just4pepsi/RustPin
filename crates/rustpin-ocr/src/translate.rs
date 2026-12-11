use thiserror::Error;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
};

use crate::ai_ocr::{
    build_text_request_body, extract_error_message, is_local_endpoint, normalize_endpoint,
    parse_ai_response_content, winhttp_post_json, AiApiProtocol,
};
use crate::{OcrError, OcrLine, OcrManager, OcrResult};
use rustpin_core::CapturedFrame;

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
    /// 目标语言（如 `"zh-CN"`、`"en"`）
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
    /// 免 Key 在线翻译（通过 Windows 原生 WinHTTP 自动走系统代理）
    FreeWeb,
    /// OpenAI 兼容大模型翻译（支持 DeepSeek / OpenAI / 本地 Ollama 等）
    AiChat,
    /// 自定义外部翻译接口
    CustomEndpoint,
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
        "AI 模型翻译"
    }

    fn is_available(&self) -> bool {
        let ep = self.config.endpoint.trim();
        let model = self.config.model.trim();
        if ep.is_empty() || model.is_empty() {
            return false;
        }
        self.config.protocol == AiApiProtocol::Ollama
            || is_local_endpoint(ep)
            || !self.config.api_key.trim().is_empty()
    }

    fn translate(&self, req: &TranslateRequest) -> Result<String, TranslateError> {
        if !self.is_available() {
            return Err(TranslateError::NotConfigured(
                "尚未配置 AI 翻译的 Endpoint / API Key / Model".into(),
            ));
        }
        if req.text.trim().is_empty() {
            return Ok(String::new());
        }
        let target = if req.target_lang.is_empty() || req.target_lang == "auto" {
            auto_target_lang(&req.text)
        } else {
            req.target_lang.as_str()
        };
        let target_desc = match target {
            "zh-CN" | "zh" => "简体中文",
            "en" => "英文",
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

/// 免 Key 在线翻译实现（基于 WinHTTP，零外部依赖并自动继承系统代理）。
#[derive(Debug, Default, Clone)]
pub struct FreeWebTranslator;

impl Translator for FreeWebTranslator {
    fn kind(&self) -> TranslatorKind {
        TranslatorKind::FreeWeb
    }

    fn name(&self) -> &'static str {
        "在线免 Key 翻译"
    }

    fn is_available(&self) -> bool {
        true
    }

    fn translate(&self, req: &TranslateRequest) -> Result<String, TranslateError> {
        if req.text.trim().is_empty() {
            return Ok(String::new());
        }
        let target = if req.target_lang.is_empty() || req.target_lang == "auto" {
            auto_target_lang(&req.text)
        } else {
            req.target_lang.as_str()
        };
        let path = format!(
            "/translate_a/single?client=gtx&sl={}&tl={}&dt=t&q={}",
            url_encode(&req.source_lang),
            url_encode(target),
            url_encode(&req.text)
        );
        let body = winhttp_get("translate.googleapis.com", &path)?;
        parse_gtx_response(&body)
            .ok_or_else(|| TranslateError::Failed("解析翻译响应格式失败".into()))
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

fn winhttp_get(host: &str, path: &str) -> Result<String, TranslateError> {
    unsafe {
        let session = WinHttpOpen(
            w!("RustPin/1.0"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err(TranslateError::Failed("初始化 WinHTTP 会话失败".into()));
        }

        let host_w = HSTRING::from(host);
        let connect = WinHttpConnect(session, &host_w, 443, 0);
        if connect.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err(TranslateError::Failed("连接翻译服务失败".into()));
        }

        let path_w = HSTRING::from(path);
        let request = WinHttpOpenRequest(
            connect,
            w!("GET"),
            &path_w,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if request.is_null() {
            let _ = WinHttpCloseHandle(connect);
            let _ = WinHttpCloseHandle(session);
            return Err(TranslateError::Failed("创建 HTTP 请求失败".into()));
        }

        let send_ok = WinHttpSendRequest(request, None, None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(request, std::ptr::null_mut()).is_ok();
        if !send_ok {
            let _ = WinHttpCloseHandle(request);
            let _ = WinHttpCloseHandle(connect);
            let _ = WinHttpCloseHandle(session);
            return Err(TranslateError::Failed(
                "网络请求失败，请检查网络连接或代理设置".into(),
            ));
        }

        let mut bytes = Vec::new();
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(request, &mut avail).is_err() || avail == 0 {
                break;
            }
            let mut buf = vec![0u8; avail as usize];
            let mut read = 0u32;
            if WinHttpReadData(request, buf.as_mut_ptr().cast(), avail, &mut read).is_err()
                || read == 0
            {
                break;
            }
            bytes.extend_from_slice(&buf[..read as usize]);
        }

        let _ = WinHttpCloseHandle(request);
        let _ = WinHttpCloseHandle(connect);
        let _ = WinHttpCloseHandle(session);

        String::from_utf8(bytes).map_err(|e| TranslateError::Failed(format!("响应编码无效: {e}")))
    }
}

/// 从 `[[["译文","原文",...],...],...]` 结构中提取所有译文分片。
fn parse_gtx_response(json: &str) -> Option<String> {
    let bytes = json.as_bytes();
    let mut i = 0;
    let skip_ws = |idx: &mut usize| {
        while *idx < bytes.len() && bytes[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
    };
    let read_json_string = |idx: &mut usize| -> Option<String> {
        skip_ws(idx);
        if bytes.get(*idx) != Some(&b'"') {
            return None;
        }
        *idx += 1;
        let mut s = String::new();
        while *idx < bytes.len() {
            let b = bytes[*idx];
            *idx += 1;
            if b == b'"' {
                return Some(s);
            }
            if b == b'\\' && *idx < bytes.len() {
                let esc = bytes[*idx];
                *idx += 1;
                match esc {
                    b'"' => s.push('"'),
                    b'\\' => s.push('\\'),
                    b'/' => s.push('/'),
                    b'n' => s.push('\n'),
                    b'r' => s.push('\r'),
                    b't' => s.push('\t'),
                    b'u' if *idx + 4 <= bytes.len() => {
                        let hex = std::str::from_utf8(&bytes[*idx..*idx + 4]).ok()?;
                        if let Ok(code) = u32::from_str_radix(hex, 16) {
                            if let Some(ch) = char::from_u32(code) {
                                s.push(ch);
                            }
                        }
                        *idx += 4;
                    }
                    other => s.push(other as char),
                }
            } else {
                let start = *idx - 1;
                let rest = std::str::from_utf8(&bytes[start..]).ok()?;
                let ch = rest.chars().next()?;
                s.push(ch);
                *idx = start + ch.len_utf8();
            }
        }
        None
    };

    skip_ws(&mut i);
    if bytes.get(i) != Some(&b'[') {
        return None;
    }
    i += 1;
    skip_ws(&mut i);
    if bytes.get(i) != Some(&b'[') {
        return None;
    }
    i += 1;

    let mut out = String::new();
    while i < bytes.len() {
        skip_ws(&mut i);
        if bytes.get(i) == Some(&b']') {
            break;
        }
        if bytes.get(i) == Some(&b',') {
            i += 1;
            continue;
        }
        if bytes.get(i) != Some(&b'[') {
            break;
        }
        i += 1;
        if let Some(seg) = read_json_string(&mut i) {
            out.push_str(&seg);
        }
        // 跳过当前分片数组的剩余元素
        let mut depth = 1usize;
        let mut in_str = false;
        while i < bytes.len() && depth > 0 {
            let b = bytes[i];
            i += 1;
            if in_str {
                if b == b'\\' {
                    i += 1;
                } else if b == b'"' {
                    in_str = false;
                }
            } else {
                match b {
                    b'"' => in_str = true,
                    b'[' => depth += 1,
                    b']' => depth -= 1,
                    _ => {}
                }
            }
        }
    }

    (!out.is_empty()).then_some(out)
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
