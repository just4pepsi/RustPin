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
pub fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let idx = find_json_value_start(json, key)?;
    if json.as_bytes().get(idx) == Some(&b'"') {
        let (val, _) = parse_json_string_at(json, idx)?;
        return Some(val);
    }
    None
}

/// 从 JSON 对象顶层提取指定布尔字段。
pub(super) fn extract_json_bool(json: &str, key: &str) -> Option<bool> {
    let rest = json.get(find_json_value_start(json, key)?..)?;
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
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
