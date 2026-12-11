use std::ffi::c_void;

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES_PAGE_URL: &str = "https://github.com/just4pepsi/RustPin/releases";

#[derive(Debug, Clone)]
pub enum UpdateCheckResult {
    UpToDate {
        current: String,
    },
    UpdateAvailable {
        current: String,
        latest: String,
        url: String,
    },
    NoReleasePublished {
        current: String,
    },
    Failed(String),
}

/// 解析形如 `v0.2.1` 或 `0.2.1-beta` 的语义化版本号。
pub fn parse_semver(tag: &str) -> Option<(u32, u32, u32)> {
    let cleaned = tag.trim().trim_start_matches(['v', 'V']);
    let core = cleaned.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

/// 从 GitHub Releases JSON 响应中提取指定字符串字段（零外部依赖）。
pub fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = json.find(&needle)? + needle.len();
    let rest = json[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;

    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

/// 查询 GitHub Releases 最新版本（原生 WinHTTP HTTPS，无外部依赖）。
pub fn check_github_latest_release() -> UpdateCheckResult {
    match fetch_latest_release_json() {
        Ok((200, body)) => {
            let Some(tag) = extract_json_string(&body, "tag_name") else {
                return UpdateCheckResult::Failed("响应格式异常，缺少版本标签".into());
            };
            let url = extract_json_string(&body, "html_url")
                .unwrap_or_else(|| RELEASES_PAGE_URL.to_string());
            if is_newer_version(CURRENT_VERSION, &tag) {
                UpdateCheckResult::UpdateAvailable {
                    current: CURRENT_VERSION.to_string(),
                    latest: tag,
                    url,
                }
            } else {
                UpdateCheckResult::UpToDate {
                    current: CURRENT_VERSION.to_string(),
                }
            }
        }
        Ok((404, _)) => UpdateCheckResult::NoReleasePublished {
            current: CURRENT_VERSION.to_string(),
        },
        Ok((code, _)) => UpdateCheckResult::Failed(format!("GitHub API 返回状态码 HTTP {code}")),
        Err(err) => UpdateCheckResult::Failed(err),
    }
}

fn fetch_latest_release_json() -> Result<(u32, String), String> {
    unsafe {
        let ua = HSTRING::from(format!("RustPin/{CURRENT_VERSION}"));
        let session = WinHttpOpen(
            &ua,
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("初始化 WinHTTP 会话失败".into());
        }
        let _ = WinHttpSetTimeouts(session, 8_000, 8_000, 8_000, 10_000);

        let host = HSTRING::from("api.github.com");
        let conn = WinHttpConnect(session, &host, 443, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("无法连接 api.github.com".into());
        }

        let verb = HSTRING::from("GET");
        let path = HSTRING::from("/repos/just4pepsi/RustPin/releases/latest");
        let req = WinHttpOpenRequest(
            conn,
            &verb,
            &path,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("创建 HTTPS 请求失败".into());
        }

        let headers = HSTRING::from("Accept: application/vnd.github+json\r\n");
        let sent = WinHttpSendRequest(req, Some(headers.as_wide()), None, 0, 0, 0);
        let result = if sent.is_ok() && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok() {
            let mut status: u32 = 0;
            let mut status_len = std::mem::size_of::<u32>() as u32;
            let _ = WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut c_void),
                &mut status_len,
                std::ptr::null_mut(),
            );

            let mut body = Vec::new();
            loop {
                let mut avail: u32 = 0;
                if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                    break;
                }
                let mut chunk = vec![0u8; avail as usize];
                let mut read: u32 = 0;
                if WinHttpReadData(req, chunk.as_mut_ptr() as *mut c_void, avail, &mut read)
                    .is_err()
                    || read == 0
                {
                    break;
                }
                body.extend_from_slice(&chunk[..read as usize]);
                if body.len() > 256 * 1024 {
                    break;
                }
            }
            Ok((status, String::from_utf8_lossy(&body).into_owned()))
        } else {
            Err("网络请求超时或无法访问 GitHub".into())
        };

        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_prefixes_and_prerelease() {
        assert_eq!(parse_semver("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_semver("0.2.0-rc1"), Some((0, 2, 0)));
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.1.0", "v0.2.0"));
        assert!(!is_newer_version("0.1.0", "v0.1.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
    }

    #[test]
    fn extracts_github_release_fields() {
        let json = r#"{"tag_name":"v0.2.0","html_url":"https:\/\/github.com\/just4pepsi\/RustPin\/releases\/tag\/v0.2.0"}"#;
        assert_eq!(
            extract_json_string(json, "tag_name").as_deref(),
            Some("v0.2.0")
        );
        assert_eq!(
            extract_json_string(json, "html_url").as_deref(),
            Some("https://github.com/just4pepsi/RustPin/releases/tag/v0.2.0")
        );
    }
}
