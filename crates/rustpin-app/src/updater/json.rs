//! 版本号比较、零依赖 JSON 字段提取与 HTTPS URL 解析。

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

/// 版本标签只允许安全字符，防止被拼接进 URL / 路径时注入。
pub(super) fn is_safe_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 64
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

/// 从 JSON 对象顶层定位指定键的值起始下标（零外部依赖，忽略嵌套对象中的同名键）。
fn find_json_value_start(json: &str, key: &str) -> Option<usize> {
    let bytes = json.as_bytes();
    let mut i = 0usize;
    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;

    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                brace_depth += 1;
                i += 1;
            }
            b'}' => {
                brace_depth = brace_depth.saturating_sub(1);
                i += 1;
            }
            b'[' => {
                bracket_depth += 1;
                i += 1;
            }
            b']' => {
                bracket_depth = bracket_depth.saturating_sub(1);
                i += 1;
            }
            b'"' => {
                let (parsed, next_idx) = parse_json_string_at(json, i)?;
                i = next_idx;

                if brace_depth == 1 && bracket_depth == 0 {
                    let mut j = i;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b':' {
                        j += 1;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if parsed == key {
                            return Some(j);
                        }
                        i = j;
                    }
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}

/// 从 JSON 对象顶层提取指定字符串字段（零外部依赖，忽略嵌套对象中的同名键）。
fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let idx = find_json_value_start(json, key)?;
    if json.as_bytes().get(idx) == Some(&b'"') {
        let (val, _) = parse_json_string_at(json, idx)?;
        return Some(val);
    }
    None
}

/// 从 JSON 对象顶层提取指定子对象切片（零外部依赖，安全跳过字符串字面量）。
fn extract_json_object<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let start = find_json_value_start(json, key)?;
    let bytes = json.as_bytes();
    if bytes.get(start) != Some(&b'{') {
        return None;
    }
    let mut i = start + 1;
    let mut brace_depth = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let (_, next_idx) = parse_json_string_at(json, i)?;
                i = next_idx;
            }
            b'{' => {
                brace_depth += 1;
                i += 1;
            }
            b'}' => {
                brace_depth -= 1;
                i += 1;
                if brace_depth == 0 {
                    return Some(&json[start..i]);
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}

fn parse_json_string_at(json: &str, start_quote: usize) -> Option<(String, usize)> {
    let rest = json.get(start_quote + 1..)?;
    let mut out = String::new();
    let mut chars = rest.char_indices();
    while let Some((rel_idx, ch)) = chars.next() {
        match ch {
            '"' => return Some((out, start_quote + 1 + rel_idx + 1)),
            '\\' => {
                let (_, esc) = chars.next()?;
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    other => out.push(other),
                }
            }
            other => out.push(other),
        }
    }
    None
}

/// 统一更新清单 `latest.json` 的解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LatestManifest {
    /// 规范化后的发布标签（形如 `v1.0.0`）。
    pub tag: String,
    #[allow(dead_code)]
    pub pub_date: Option<String>,
    #[allow(dead_code)]
    pub notes: Option<String>,
    pub sha256: Option<String>,
    pub cnb_url: Option<String>,
    pub github_url: Option<String>,
}

impl LatestManifest {
    /// 仅当清单中指定源的 URL 为合法 HTTPS、域名在白名单内且文件名匹配当前平台产物时才采用。
    pub fn download_override(
        &self,
        is_cnb: bool,
        allowed_host: &str,
        asset_name: &str,
    ) -> (Option<String>, Option<String>) {
        let raw_url = if is_cnb {
            self.cnb_url.as_deref()
        } else {
            self.github_url.as_deref()
        };
        let valid_url = raw_url.and_then(|url| {
            let (host, _, path) = parse_https_url(url)?;
            let path_no_query = path.split('?').next().unwrap_or(&path);
            let file_name = path_no_query.rsplit('/').next().unwrap_or("");
            if host.eq_ignore_ascii_case(allowed_host) && file_name == asset_name {
                Some(url.to_string())
            } else {
                None
            }
        });
        // 仅当下载地址与当前平台产物匹配时才复用清单中的 sha256，防止跨平台误校验。
        let valid_sha = if valid_url.is_some() {
            self.sha256.clone()
        } else {
            None
        };
        (valid_url, valid_sha)
    }
}

/// 解析仓库根目录 `latest.json`（零外部依赖，过滤预发布与非法标签）。
pub(super) fn parse_latest_manifest(json: &str) -> Option<LatestManifest> {
    let raw_version = extract_json_string(json, "version")?;
    let trimmed = raw_version.trim();
    if !is_safe_tag(trimmed) || trimmed.contains('-') || parse_semver(trimmed).is_none() {
        return None;
    }
    let tag = if trimmed.starts_with(['v', 'V']) {
        trimmed.to_string()
    } else {
        format!("v{trimmed}")
    };
    let pub_date = extract_json_string(json, "pub_date").filter(|s| !s.trim().is_empty());
    let notes = extract_json_string(json, "notes").filter(|s| !s.trim().is_empty());
    let sha256 =
        extract_json_string(json, "sha256").and_then(|s| crate::sha256::parse_sha256_text(&s));
    let urls = extract_json_object(json, "urls");
    let cnb_url = urls.and_then(|u| extract_json_string(u, "cnb"));
    let github_url = urls.and_then(|u| extract_json_string(u, "github"));
    Some(LatestManifest {
        tag,
        pub_date,
        notes,
        sha256,
        cnb_url,
        github_url,
    })
}

/// 解析 `https://host[:port]/path` 形式的 URL。
pub(super) fn parse_https_url(url: &str) -> Option<(String, u16, String)> {
    let rest = url.strip_prefix("https://")?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok()?),
        None => (authority, 443),
    };
    Some((host.to_string(), port, path.to_string()))
}

// ---------------------------------------------------------------------------
// 版本检测
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::parse_latest_manifest;

    #[test]
    fn parses_latest_manifest_and_validates_download_override() {
        let json = r#"{
            "version": "1.2.0",
            "pub_date": "2026-12-28",
            "notes": "1. 修复高分屏截图偏移\n2. 优化启动速度",
            "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "urls": {
                "cnb": "https://cnb.cool/rustpin.cnb/RustPin/-/releases/download/v1.2.0/rustpin.exe",
                "github": "https://github.com/just4pepsi/RustPin/releases/download/v1.2.0/rustpin.exe"
            }
        }"#;
        let manifest = parse_latest_manifest(json).expect("manifest should parse");
        assert_eq!(manifest.tag, "v1.2.0");
        assert_eq!(manifest.pub_date.as_deref(), Some("2026-12-28"));
        assert_eq!(
            manifest.notes.as_deref(),
            Some("1. 修复高分屏截图偏移\n2. 优化启动速度")
        );
        let (cnb_url, cnb_sha) = manifest.download_override(true, "cnb.cool", "rustpin.exe");
        assert_eq!(
            cnb_url.as_deref(),
            Some("https://cnb.cool/rustpin.cnb/RustPin/-/releases/download/v1.2.0/rustpin.exe")
        );
        assert_eq!(
            cnb_sha.as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        // 平台产物名不匹配或域名不在白名单时必须丢弃覆盖地址与 sha256。
        assert_eq!(
            manifest.download_override(true, "cnb.cool", "rustpin-macos-arm64"),
            (None, None)
        );
        assert_eq!(
            manifest.download_override(true, "evil.example", "rustpin.exe"),
            (None, None)
        );
    }

    #[test]
    fn rejects_invalid_or_prerelease_manifest_versions() {
        assert_eq!(
            parse_latest_manifest(r#"{"version":"v1.0.0"}"#).map(|m| m.tag),
            Some("v1.0.0".into())
        );
        assert!(parse_latest_manifest(r#"{"version":"1.2.0-beta.1"}"#).is_none());
        assert!(parse_latest_manifest(r#"{"version":"../1.2.0"}"#).is_none());
        assert!(parse_latest_manifest(r#"{"version":"invalid"}"#).is_none());
        assert!(parse_latest_manifest(r#"{"pub_date":"2026-12-28"}"#).is_none());
    }
}
