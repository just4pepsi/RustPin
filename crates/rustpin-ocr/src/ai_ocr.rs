use rustpin_core::CapturedFrame;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryDataAvailable, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_FLAG_SECURE,
};

use crate::local_ocr::{extract_json_string_fields, lines_to_result};
use crate::{OcrEngine, OcrError, OcrProviderKind, OcrResult};

#[derive(Debug, Clone)]
pub struct AiVisionOcrConfig {
    /// OpenAI 兼容接口地址（如 `https://api.openai.com/v1/chat/completions` 或本地 Ollama）
    pub endpoint: String,
    /// API Key（本地接口可填任意占位符，云端接口必填）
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

/// 基于多模态 AI 模型的 OCR 引擎实现（通过 Windows 原生 WinHTTP 发送 OpenAI 兼容请求）。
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

        let data_url = Self::encode_frame_data_url(frame)?;
        let body = format!(
            r#"{{"model":"{}","messages":[{{"role":"user","content":[{{"type":"text","text":"{}"}},{{"type":"image_url","image_url":{{"url":"{}"}}}}]}}]}}"#,
            escape_json(&self.config.model),
            escape_json(&self.config.prompt),
            data_url
        );
        let resp = winhttp_post_json(
            self.config.endpoint.trim(),
            self.config.api_key.trim(),
            body.as_bytes(),
        )?;

        let contents = extract_json_string_fields(&resp, "content");
        if let Some(first) = contents.into_iter().next() {
            let lines = first
                .lines()
                .map(str::trim_end)
                .filter(|l| !l.trim().is_empty())
                .map(ToOwned::to_owned)
                .collect();
            return Ok(lines_to_result(lines));
        }

        let err_msgs = extract_json_string_fields(&resp, "message");
        if let Some(msg) = err_msgs.into_iter().next() {
            return Err(OcrError::Failed(format!("AI 接口返回错误：{msg}")));
        }
        Err(OcrError::Failed("未能从 AI 响应中解析出识别文本".into()))
    }
}

fn parse_url(url: &str) -> Result<(bool, String, u16, String), OcrError> {
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(OcrError::Failed(
            "Endpoint 必须以 http:// 或 https:// 开头".into(),
        ));
    };
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (
            h.to_string(),
            p.parse::<u16>()
                .map_err(|_| OcrError::Failed("无效端口号".into()))?,
        ),
        None => (host_port.to_string(), if https { 443 } else { 80 }),
    };
    if host.is_empty() {
        return Err(OcrError::Failed("Endpoint 缺少主机名".into()));
    }
    Ok((https, host, port, path.to_string()))
}

fn winhttp_post_json(url: &str, api_key: &str, body: &[u8]) -> Result<String, OcrError> {
    let (https, host, port, path) = parse_url(url)?;
    unsafe {
        let session = WinHttpOpen(
            w!("RustPin/1.0"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err(OcrError::Failed("WinHttpOpen 失败".into()));
        }

        let host_w = HSTRING::from(host);
        let connect = WinHttpConnect(session, &host_w, port, 0);
        if connect.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err(OcrError::Failed("WinHttpConnect 失败".into()));
        }

        let path_w = HSTRING::from(path);
        let flags = if https {
            WINHTTP_FLAG_SECURE
        } else {
            Default::default()
        };
        let request = WinHttpOpenRequest(
            connect,
            w!("POST"),
            &path_w,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if request.is_null() {
            let _ = WinHttpCloseHandle(connect);
            let _ = WinHttpCloseHandle(session);
            return Err(OcrError::Failed("WinHttpOpenRequest 失败".into()));
        }

        let headers = HSTRING::from(format!(
            "Content-Type: application/json\r\nAuthorization: Bearer {api_key}\r\n"
        ));
        let _ = WinHttpAddRequestHeaders(request, headers.as_wide(), WINHTTP_ADDREQ_FLAG_ADD);

        let sent = WinHttpSendRequest(
            request,
            None,
            Some(body.as_ptr() as *const _),
            body.len() as u32,
            body.len() as u32,
            0,
        );
        if sent.is_err() || WinHttpReceiveResponse(request, std::ptr::null_mut()).is_err() {
            let _ = WinHttpCloseHandle(request);
            let _ = WinHttpCloseHandle(connect);
            let _ = WinHttpCloseHandle(session);
            return Err(OcrError::Failed("AI 接口网络请求失败".into()));
        }

        let mut resp_bytes = Vec::new();
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(request, &mut avail).is_err() || avail == 0 {
                break;
            }
            let mut chunk = vec![0u8; avail as usize];
            let mut read = 0u32;
            if WinHttpReadData(request, chunk.as_mut_ptr() as *mut _, avail, &mut read).is_err()
                || read == 0
            {
                break;
            }
            resp_bytes.extend_from_slice(&chunk[..read as usize]);
        }

        let _ = WinHttpCloseHandle(request);
        let _ = WinHttpCloseHandle(connect);
        let _ = WinHttpCloseHandle(session);

        Ok(String::from_utf8_lossy(&resp_bytes).into_owned())
    }
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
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
