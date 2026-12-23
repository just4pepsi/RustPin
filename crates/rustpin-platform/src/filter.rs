//! 跨平台文件对话框过滤器解析工具（纯逻辑，零 OS 依赖）。
//!
//! 将 Windows 风格双 `\0` 结尾过滤器（例如 `"PNG (*.png)\0*.png\0所有文件 (*.*)\0*.*\0\0"`）
//! 解析为 `(显示名称, 扩展名列表)`，供 `rfd` 等跨平台对话框后端复用。

/// 解析双 `\0` 结尾的过滤器字符串为 `(label, extensions)` 列表。
///
/// 例如：`*.png;*.jpg` 会被解析为 `["png", "jpg"]`，`*.*` 会被解析为 `["*"]`。
pub fn parse_file_filter(filter: &str) -> Vec<(String, Vec<String>)> {
    let parts: Vec<&str> = filter.split('\0').collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < parts.len() {
        let label = parts[i].trim();
        let pattern = parts[i + 1].trim();
        i += 2;
        if label.is_empty() && pattern.is_empty() {
            break;
        }
        if label.is_empty() || pattern.is_empty() {
            continue;
        }
        let exts: Vec<String> = pattern
            .split(';')
            .map(str::trim)
            .filter_map(|p| {
                if p == "*.*" || p == "*" {
                    Some("*".to_string())
                } else {
                    let ext = p.strip_prefix("*.").unwrap_or(p).trim();
                    (!ext.is_empty()).then(|| ext.to_ascii_lowercase())
                }
            })
            .collect();
        if !exts.is_empty() {
            out.push((label.to_string(), exts));
        }
    }
    out
}
