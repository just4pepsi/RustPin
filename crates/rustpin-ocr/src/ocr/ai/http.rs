//! AI OCR 与多引擎翻译共用的轻量 HTTP/HTTPS 客户端与 Windows 系统代理探测。

use std::io::Read;
use std::time::Duration;

use super::AiApiProtocol;

use crate::OcrError;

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
pub(super) fn parse_windows_proxy_server(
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
pub(super) fn host_matches_proxy_override(host_lower: &str, proxy_override: &str) -> bool {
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
