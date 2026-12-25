use std::io::Read;
use std::time::Duration;

use rustpin_core::CapturedFrame;

use crate::local_ocr::lines_to_result;
use crate::{OcrEngine, OcrError, OcrProviderKind, OcrResult};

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

pub(crate) fn parse_url(url: &str) -> Result<(bool, String, u16, String), OcrError> {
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
    let (host, port) = if host_port.starts_with('[') {
        if let Some(end_bracket) = host_port.find(']') {
            let h = &host_port[..=end_bracket];
            let rem = &host_port[end_bracket + 1..];
            if let Some(p) = rem.strip_prefix(':') {
                (
                    h.to_string(),
                    p.parse::<u16>()
                        .map_err(|_| OcrError::Failed("无效端口号".into()))?,
                )
            } else {
                (h.to_string(), if https { 443 } else { 80 })
            }
        } else {
            return Err(OcrError::Failed("无效的 IPv6 主机地址".into()));
        }
    } else {
        match host_port.rsplit_once(':') {
            Some((h, p)) => (
                h.to_string(),
                p.parse::<u16>()
                    .map_err(|_| OcrError::Failed("无效端口号".into()))?,
            ),
            None => (host_port.to_string(), if https { 443 } else { 80 }),
        }
    };
    if host.is_empty() {
        return Err(OcrError::Failed("Endpoint 缺少主机名".into()));
    }
    Ok((https, host, port, path.to_string()))
}

pub(crate) fn winhttp_post_json(
    protocol: AiApiProtocol,
    url: &str,
    api_key: &str,
    body: &[u8],
) -> Result<(u32, String), OcrError> {
    http_post_json(protocol, url, api_key, body).map_err(OcrError::Failed)
}

/// 发送 AI 协议 JSON POST 请求，返回纯错误文案（供翻译模块复用，避免误带 OCR 错误前缀）。
pub(crate) fn http_post_json(
    protocol: AiApiProtocol,
    url: &str,
    api_key: &str,
    body: &[u8],
) -> Result<(u32, String), String> {
    let trimmed_key = api_key.trim();
    let mut headers: Vec<(&str, String)> = vec![
        ("Content-Type", "application/json".into()),
        ("Accept", "application/json".into()),
    ];
    match protocol {
        AiApiProtocol::Anthropic => {
            headers.push(("anthropic-version", "2023-06-01".into()));
            if !trimmed_key.is_empty() {
                headers.push(("x-api-key", trimmed_key.to_string()));
            }
        }
        AiApiProtocol::OpenAi | AiApiProtocol::Ollama => {
            if !trimmed_key.is_empty() {
                headers.push(("Authorization", format!("Bearer {trimmed_key}")));
            }
        }
    }
    let header_refs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    http_post_with_headers(url, &header_refs, body, 60_000)
}

/// 发送带自定义请求头的跨平台 HTTP/HTTPS POST 请求（支持环境变量与 Windows 系统代理），
/// 返回纯错误文案，供 OCR 与独立翻译引擎各自包装为领域错误。
pub(crate) fn http_post_with_headers(
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    recv_timeout_ms: i32,
) -> Result<(u32, String), String> {
    let (https, host, _, _) = parse_url(url).map_err(|e| match e {
        OcrError::Failed(msg)
        | OcrError::InvalidImage(msg)
        | OcrError::Unavailable(msg)
        | OcrError::NotConfigured(msg) => msg,
    })?;
    let recv_ms = recv_timeout_ms.max(1_000) as u64;
    let mut builder = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_send_body(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_millis(recv_ms)))
        .timeout_recv_body(Some(Duration::from_millis(recv_ms)))
        .http_status_as_error(false)
        .user_agent("RustPin/1.0")
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        );
    // 优先沿用环境变量代理；未配置环境变量时在 Windows 上自动读取系统代理（兼容 Clash/v2ray 等）。
    if let Some(proxy) = resolve_http_proxy(https, &host) {
        builder = builder.proxy(Some(proxy));
    }
    let agent: ureq::Agent = builder.build().into();

    let mut req = agent.post(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }

    let resp = req
        .send(body)
        .map_err(|e| format!("网络请求失败（主机 {host}：{e}），请检查接口地址、网络或系统代理"))?;
    let status = u32::from(resp.status().as_u16());

    let mut bytes = Vec::new();
    const MAX_RESP_BYTES: usize = 8 * 1024 * 1024;
    let mut reader = resp
        .into_body()
        .into_reader()
        .take((MAX_RESP_BYTES + 1) as u64);
    reader
        .read_to_end(&mut bytes)
        .map_err(|e| format!("读取响应体失败：{e}"))?;
    if bytes.len() > MAX_RESP_BYTES {
        bytes.truncate(MAX_RESP_BYTES);
    }

    Ok((status, String::from_utf8_lossy(&bytes).into_owned()))
}

fn resolve_http_proxy(target_https: bool, target_host: &str) -> Option<ureq::Proxy> {
    if let Some(env_proxy) = ureq::Proxy::try_from_env() {
        return Some(env_proxy);
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(uri) = read_windows_system_proxy(target_https, target_host) {
            return ureq::Proxy::new(&uri).ok();
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (target_https, target_host);
    }
    None
}

/// 从 Windows 注册表 `Internet Settings` 中解析当前用户系统 HTTP/HTTPS 代理地址。
#[cfg(target_os = "windows")]
fn read_windows_system_proxy(target_https: bool, target_host: &str) -> Option<String> {
    use windows::core::w;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
        REG_SZ, REG_VALUE_TYPE,
    };

    struct RegKeyGuard(HKEY);
    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }
    }

    let mut hkey = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings"),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if status.is_err() {
        return None;
    }
    let _guard = RegKeyGuard(hkey);

    let mut enabled: u32 = 0;
    let mut enabled_len = std::mem::size_of::<u32>() as u32;
    let mut enabled_type = REG_VALUE_TYPE::default();
    let ok_enable = unsafe {
        RegQueryValueExW(
            hkey,
            w!("ProxyEnable"),
            None,
            Some(&mut enabled_type),
            Some((&mut enabled as *mut u32).cast()),
            Some(&mut enabled_len),
        )
    };
    if ok_enable.is_err() || enabled_type != REG_DWORD || enabled == 0 {
        return None;
    }

    let read_reg_sz = |name: windows::core::PCWSTR| -> Option<String> {
        let mut bytes_len: u32 = 0;
        let mut val_type = REG_VALUE_TYPE::default();
        if unsafe {
            RegQueryValueExW(
                hkey,
                name,
                None,
                Some(&mut val_type),
                None,
                Some(&mut bytes_len),
            )
        }
        .is_err()
            || val_type != REG_SZ
            || bytes_len < 2
        {
            return None;
        }
        let mut buf = vec![0u16; (bytes_len as usize).div_ceil(2)];
        let mut actual_len = bytes_len;
        if unsafe {
            RegQueryValueExW(
                hkey,
                name,
                None,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut actual_len),
            )
        }
        .is_err()
        {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    };

    let server = read_reg_sz(w!("ProxyServer"))?;
    let override_list = read_reg_sz(w!("ProxyOverride")).unwrap_or_default();
    parse_windows_proxy_server(&server, &override_list, target_https, target_host)
}

/// 纯逻辑解析 Windows `ProxyServer` 与 `ProxyOverride` 绕过规则，返回 `http://host:port`。
#[cfg(any(target_os = "windows", test))]
fn parse_windows_proxy_server(
    proxy_server: &str,
    proxy_override: &str,
    target_https: bool,
    target_host: &str,
) -> Option<String> {
    let host_lower = target_host
        .trim()
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    if host_lower.is_empty()
        || host_lower == "localhost"
        || host_lower == "127.0.0.1"
        || host_lower == "::1"
        || host_lower == "0.0.0.0"
    {
        return None;
    }
    if host_matches_proxy_override(&host_lower, proxy_override) {
        return None;
    }

    let trimmed = proxy_server.trim();
    if trimmed.is_empty() {
        return None;
    }
    let chosen = if trimmed.contains('=') {
        let mut https_val = None;
        let mut http_val = None;
        for part in trimmed.split(';') {
            let Some((scheme, addr)) = part.trim().split_once('=') else {
                continue;
            };
            let addr = addr.trim();
            if addr.is_empty() {
                continue;
            }
            match scheme.trim().to_ascii_lowercase().as_str() {
                "https" => https_val = Some(addr),
                "http" => http_val = Some(addr),
                _ => {}
            }
        }
        if target_https {
            https_val.or(http_val)?
        } else {
            http_val.or(https_val)?
        }
    } else {
        trimmed
    };

    let lower = chosen.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Some(chosen.to_string())
    } else if lower.contains("://") {
        // 暂不将未启用特性支持的 socks:// 协议直接传给 ureq::Proxy::new。
        None
    } else {
        Some(format!("http://{chosen}"))
    }
}

#[cfg(any(target_os = "windows", test))]
fn host_matches_proxy_override(host_lower: &str, proxy_override: &str) -> bool {
    for raw in proxy_override.split([';', ',']) {
        let pat = raw.trim().to_ascii_lowercase();
        if pat.is_empty() {
            continue;
        }
        if pat == "<local>" {
            if !host_lower.contains('.') {
                return true;
            }
            continue;
        }
        let pat_host = pat
            .strip_prefix("http://")
            .or_else(|| pat.strip_prefix("https://"))
            .unwrap_or(&pat);
        if wildcard_match(pat_host, host_lower) {
            return true;
        }
    }
    false
}

#[cfg(any(target_os = "windows", test))]
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// 统一解析 OpenAI / Ollama / Anthropic 三种协议的文本响应体。
pub(crate) fn parse_ai_response_content(protocol: AiApiProtocol, json: &str) -> Option<String> {
    let mut parser = MiniJson::new(json);
    let val = parser.parse_value()?;
    match protocol {
        AiApiProtocol::Anthropic => {
            if let Some(content) = val.get("content") {
                if let Some(text) = extract_content_value(content) {
                    return Some(text);
                }
            }
        }
        AiApiProtocol::Ollama => {
            if let Some(content) = val.get("message").and_then(|m| m.get("content")) {
                if let Some(text) = extract_content_value(content) {
                    return Some(text);
                }
            }
            if let Some(text) = val.get("response").and_then(JsonVal::as_str) {
                if !text.trim().is_empty() {
                    return Some(text.to_string());
                }
            }
        }
        AiApiProtocol::OpenAi => {}
    }

    if let Some(choices) = val.get("choices").and_then(JsonVal::as_array) {
        if let Some(first) = choices.first() {
            if let Some(content) = first.get("message").and_then(|m| m.get("content")) {
                if let Some(text) = extract_content_value(content) {
                    return Some(text);
                }
            }
            if let Some(text) = first.get("text").and_then(JsonVal::as_str) {
                if !text.trim().is_empty() {
                    return Some(text.to_string());
                }
            }
        }
    }
    if let Some(content) = val.get("message").and_then(|m| m.get("content")) {
        if let Some(text) = extract_content_value(content) {
            return Some(text);
        }
    }
    if let Some(text) = val.get("output_text").and_then(JsonVal::as_str) {
        if !text.trim().is_empty() {
            return Some(text.to_string());
        }
    }
    None
}

pub(crate) fn extract_error_message(json: &str) -> Option<String> {
    let mut parser = MiniJson::new(json);
    let val = parser.parse_value()?;
    if let Some(err) = val.get("error") {
        if let Some(s) = err.as_str() {
            return Some(s.to_string());
        }
        if let Some(s) = err.get("message").and_then(JsonVal::as_str) {
            return Some(s.to_string());
        }
    }
    val.get("message")
        .and_then(JsonVal::as_str)
        .map(ToOwned::to_owned)
}

fn extract_content_value(val: &JsonVal) -> Option<String> {
    match val {
        JsonVal::Str(s) => (!s.trim().is_empty()).then(|| s.clone()),
        JsonVal::Array(items) => {
            let mut joined = String::new();
            for item in items {
                if let Some(t) = item.get("text").and_then(JsonVal::as_str) {
                    if !joined.is_empty() {
                        joined.push('\n');
                    }
                    joined.push_str(t);
                }
            }
            (!joined.trim().is_empty()).then_some(joined)
        }
        _ => None,
    }
}

fn strip_markdown_fence(text: &str) -> String {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        if let Some(first_nl) = rest.find('\n') {
            let body = &rest[first_nl + 1..];
            if let Some(end) = body.rfind("```") {
                return body[..end].trim().to_string();
            }
        }
    }
    trimmed.to_string()
}

pub(crate) fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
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

// ---------- 轻量零依赖 JSON 解析器（仅用于解析 AI API 响应） ----------

pub(crate) enum JsonVal {
    Null,
    Bool,
    Number,
    Str(String),
    Array(Vec<JsonVal>),
    Object(Vec<(String, JsonVal)>),
}

impl JsonVal {
    pub(crate) fn get(&self, key: &str) -> Option<&JsonVal> {
        let JsonVal::Object(entries) = self else {
            return None;
        };
        entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            JsonVal::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub(crate) fn as_array(&self) -> Option<&[JsonVal]> {
        match self {
            JsonVal::Array(arr) => Some(arr.as_slice()),
            _ => None,
        }
    }
}

pub(crate) struct MiniJson<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> MiniJson<'a> {
    pub(crate) fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    pub(crate) fn parse_value(&mut self) -> Option<JsonVal> {
        match self.peek()? {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(JsonVal::Str),
            b't' => self.consume_lit(b"true").then_some(JsonVal::Bool),
            b'f' => self.consume_lit(b"false").then_some(JsonVal::Bool),
            b'n' => self.consume_lit(b"null").then_some(JsonVal::Null),
            b'-' | b'0'..=b'9' => {
                self.consume_number();
                Some(JsonVal::Number)
            }
            _ => None,
        }
    }

    fn parse_object(&mut self) -> Option<JsonVal> {
        self.pos += 1; // '{'
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Some(JsonVal::Object(entries));
        }
        loop {
            if self.peek() != Some(b'"') {
                return None;
            }
            let key = self.parse_string()?;
            if self.peek() != Some(b':') {
                return None;
            }
            self.pos += 1;
            let val = self.parse_value()?;
            entries.push((key, val));
            match self.peek()? {
                b',' => self.pos += 1,
                b'}' => {
                    self.pos += 1;
                    return Some(JsonVal::Object(entries));
                }
                _ => return None,
            }
        }
    }

    fn parse_array(&mut self) -> Option<JsonVal> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Some(JsonVal::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            match self.peek()? {
                b',' => self.pos += 1,
                b']' => {
                    self.pos += 1;
                    return Some(JsonVal::Array(items));
                }
                _ => return None,
            }
        }
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return None;
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Some(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self.bytes.get(self.pos)?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.read_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code)
                            && self.bytes.get(self.pos..self.pos + 2) == Some(b"\\u")
                        {
                            self.pos += 2;
                            let low = self.read_hex4()?;
                            if (0xDC00..=0xDFFF).contains(&low) {
                                let cp = 0x10000
                                    + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                if let Some(ch) = char::from_u32(cp) {
                                    out.push(ch);
                                }
                            }
                        } else if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        }
                    }
                    other => out.push(other as char),
                }
            } else {
                let rest = std::str::from_utf8(&self.bytes[self.pos..]).ok()?;
                let ch = rest.chars().next()?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        None
    }

    fn read_hex4(&mut self) -> Option<u16> {
        let slice = self.bytes.get(self.pos..self.pos + 4)?;
        let s = std::str::from_utf8(slice).ok()?;
        let val = u16::from_str_radix(s, 16).ok()?;
        self.pos += 4;
        Some(val)
    }

    fn consume_lit(&mut self, lit: &[u8]) -> bool {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            true
        } else {
            false
        }
    }

    fn consume_number(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(
                self.bytes[self.pos],
                b'-' | b'+' | b'0'..=b'9' | b'.' | b'e' | b'E'
            )
        {
            self.pos += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_proxy_parser_handles_plain_per_scheme_and_override() {
        assert_eq!(
            parse_windows_proxy_server("127.0.0.1:7890", "", true, "api.deepseek.com"),
            Some("http://127.0.0.1:7890".to_string())
        );
        assert_eq!(
            parse_windows_proxy_server(
                "http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:7892",
                "localhost;127.*;*.local;<local>",
                true,
                "api.openai.com"
            ),
            Some("http://127.0.0.1:7891".to_string())
        );
        // 本机与绕过列表内的地址不走代理
        assert_eq!(
            parse_windows_proxy_server("127.0.0.1:7890", "", false, "localhost"),
            None
        );
        assert_eq!(
            parse_windows_proxy_server(
                "127.0.0.1:7890",
                "*.internal.lan;<local>",
                true,
                "ollama.internal.lan"
            ),
            None
        );
        assert_eq!(
            parse_windows_proxy_server("127.0.0.1:7890", "<local>", false, "intranet"),
            None
        );
    }
}
