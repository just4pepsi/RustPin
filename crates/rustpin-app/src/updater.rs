//! 在线更新：多源版本检测（CNB / GitHub）+ 应用内一键热更新（下载 → SHA-256 校验 → 原子替换 → 自动重启）。

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::sha256::{parse_sha256_text, Sha256};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// 热更新后新进程的启动参数：等待旧进程释放单实例锁后再接管。
pub const AFTER_UPDATE_ARG: &str = "--after-update";

const CNB_HOST: &str = "cnb.cool";
const CNB_API_HOST: &str = "api.cnb.cool";
const CNB_REPO: &str = "rustpin.cnb/RustPin";

const GITHUB_HOST: &str = "github.com";
const GITHUB_API_HOST: &str = "api.github.com";
const GITHUB_REPO: &str = "just4pepsi/RustPin";

#[cfg(target_os = "windows")]
const ASSET_NAME: &str = "rustpin.exe";
#[cfg(target_os = "windows")]
const CHECKSUM_ASSET_NAME: &str = "rustpin.exe.sha256";
#[cfg(target_os = "macos")]
const ASSET_NAME: &str = if cfg!(target_arch = "aarch64") {
    "rustpin-macos-arm64"
} else {
    "rustpin-macos-x64"
};
#[cfg(target_os = "macos")]
const CHECKSUM_ASSET_NAME: &str = if cfg!(target_arch = "aarch64") {
    "rustpin-macos-arm64.sha256"
} else {
    "rustpin-macos-x64.sha256"
};
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const ASSET_NAME: &str = "rustpin-linux-x64";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const CHECKSUM_ASSET_NAME: &str = "rustpin-linux-x64.sha256";
const MIN_EXE_SIZE: u64 = 64 * 1024;
const MAX_EXE_SIZE: u64 = 256 * 1024 * 1024;

static INSTALL_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
static CACHED_UPDATE: Mutex<Option<AvailableUpdate>> = Mutex::new(None);

/// 已检测到但尚未安装的线上新版本信息（供托盘入口、桌面提示和设置“关于”红点共享）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableUpdate {
    pub latest: String,
    pub url: String,
    pub source: UpdateSource,
}

pub fn cached_available_update() -> Option<AvailableUpdate> {
    CACHED_UPDATE.lock().ok().and_then(|g| g.clone())
}

pub fn set_cached_available_update(update: Option<AvailableUpdate>) {
    if let Ok(mut guard) = CACHED_UPDATE.lock() {
        *guard = update;
    }
}

/// 根据一次更新检查结果同步全局新版本缓存；网络失败时保留已有缓存，避免误消红点。
pub fn sync_cached_from_check_result(res: &UpdateCheckResult) {
    match res {
        UpdateCheckResult::UpdateAvailable {
            latest,
            url,
            source,
            ..
        } => set_cached_available_update(Some(AvailableUpdate {
            latest: latest.clone(),
            url: url.clone(),
            source: *source,
        })),
        UpdateCheckResult::UpToDate { .. } | UpdateCheckResult::NoReleasePublished { .. } => {
            set_cached_available_update(None);
        }
        UpdateCheckResult::Failed(_) | UpdateCheckResult::NotModified => {}
    }
}

/// 单个更新源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateSource {
    Cnb,
    GitHub,
}

impl UpdateSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Cnb => "CNB 国内源",
            Self::GitHub => "GitHub",
        }
    }

    fn release_page_url(self, tag: &str) -> String {
        match self {
            Self::Cnb => format!("https://{CNB_HOST}/{CNB_REPO}/-/releases/tag/{tag}"),
            Self::GitHub => format!("https://{GITHUB_HOST}/{GITHUB_REPO}/releases/tag/{tag}"),
        }
    }

    fn asset_url(self, tag: &str, name: &str) -> String {
        match self {
            Self::Cnb => format!("https://{CNB_HOST}/{CNB_REPO}/-/releases/download/{tag}/{name}"),
            Self::GitHub => {
                format!("https://{GITHUB_HOST}/{GITHUB_REPO}/releases/download/{tag}/{name}")
            }
        }
    }
}

/// 用户在设置中选择的更新源策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateSourcePref {
    Cnb,
    GitHub,
}

impl UpdateSourcePref {
    pub fn from_key(key: &str) -> Self {
        match key {
            "cnb" => Self::Cnb,
            "github" => Self::GitHub,
            _ => Self::Cnb,
        }
    }

    fn sources(self) -> &'static [UpdateSource] {
        match self {
            Self::Cnb => &[UpdateSource::Cnb],
            Self::GitHub => &[UpdateSource::GitHub],
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum UpdateCheckResult {
    UpToDate {
        current: String,
        source: UpdateSource,
    },
    UpdateAvailable {
        current: String,
        latest: String,
        url: String,
        source: UpdateSource,
    },
    NoReleasePublished {
        current: String,
    },
    /// 条件请求成功，保留已有的新版本缓存。
    NotModified,
    Failed(String),
}

/// 下载进度（字节）。
#[derive(Debug, Clone, Copy)]
pub struct DownloadProgress {
    pub received: u64,
    pub total: Option<u64>,
}

/// 一次检查结果及该更新源对应的缓存标识；仅在主线程合并进配置。
#[derive(Debug)]
pub struct ReleaseCheck {
    pub result: UpdateCheckResult,
    pub etag: Option<String>,
}

struct HttpResponse {
    status: u32,
    body: String,
}

// ---------------------------------------------------------------------------
// 版本号与文本解析工具
// ---------------------------------------------------------------------------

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

/// 从重定向 `Location` 头中提取 `/releases/tag/<tag>` 对应的版本标签。
#[cfg(test)]
pub fn extract_tag_from_redirect_location(location: &str) -> Option<String> {
    let marker = "/releases/tag/";
    let idx = location.find(marker)?;
    let rest = &location[idx + marker.len()..];
    let raw = rest.split(['?', '#', '/']).next()?.trim();
    if raw.is_empty() {
        return None;
    }
    Some(percent_decode_basic(raw))
}

#[cfg(test)]
fn percent_decode_basic(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
fn location_points_to_releases_list(location: &str) -> bool {
    let clean = location
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    clean.ends_with("/releases")
}

/// 版本标签只允许安全字符，防止被拼接进 URL / 路径时注入。
fn is_safe_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 64
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

/// 从 JSON 对象顶层提取指定字符串字段（零外部依赖，忽略嵌套对象中的同名键）。
pub fn extract_json_string(json: &str, key: &str) -> Option<String> {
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
                            if j < bytes.len() && bytes[j] == b'"' {
                                let (val, _) = parse_json_string_at(json, j)?;
                                return Some(val);
                            }
                            return None;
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
fn parse_https_url(url: &str) -> Option<(String, u16, String)> {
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

/// 手动检查不发送缓存标识，以便随时重新发现已跳过的版本。
pub fn check_latest_release(pref: UpdateSourcePref) -> ReleaseCheck {
    check_latest_release_cached(pref, "")
}

/// 在后台线程发起跨平台 HTTPS 请求；检查只读取 Release 清单，不触发下载安装。
pub fn check_latest_release_cached(pref: UpdateSourcePref, etag: &str) -> ReleaseCheck {
    let source = pref.sources()[0];
    let (host, path, accept) = match source {
        UpdateSource::Cnb => (
            CNB_API_HOST,
            format!("/{CNB_REPO}/-/releases/latest"),
            "application/vnd.cnb.api+json",
        ),
        UpdateSource::GitHub => (
            GITHUB_API_HOST,
            format!("/repos/{GITHUB_REPO}/releases/latest"),
            "application/vnd.github+json",
        ),
    };
    let mut headers = vec![("Accept", accept)];
    if valid_etag(etag) {
        headers.push(("If-None-Match", etag));
    }
    let response = get_release_manifest(host, &path, &headers);
    match response {
        Ok((status, body, received_etag)) => {
            let result = match status {
                304 if valid_etag(etag) => UpdateCheckResult::NotModified,
                200 => match extract_json_string(&body, "tag_name") {
                    Some(tag) if is_safe_tag(&tag) && parse_semver(&tag).is_some() => {
                        if is_newer_version(CURRENT_VERSION, &tag) {
                            UpdateCheckResult::UpdateAvailable {
                                current: CURRENT_VERSION.into(),
                                url: source.release_page_url(&tag),
                                latest: tag,
                                source,
                            }
                        } else {
                            UpdateCheckResult::UpToDate {
                                current: CURRENT_VERSION.into(),
                                source,
                            }
                        }
                    }
                    _ => {
                        UpdateCheckResult::Failed(format!("{} 返回的版本格式异常", source.label()))
                    }
                },
                404 => UpdateCheckResult::NoReleasePublished {
                    current: CURRENT_VERSION.into(),
                },
                403 | 429 => UpdateCheckResult::Failed(format!(
                    "{} 请求被限流或拒绝 (HTTP {status})，请稍后重试",
                    source.label()
                )),
                _ => UpdateCheckResult::Failed(format!("{} 返回 HTTP {status}", source.label())),
            };
            // 失败不污染缓存；200 未提供 ETag 时必须清除旧值。
            let etag = if matches!(result, UpdateCheckResult::Failed(_)) {
                None
            } else if status == 304 {
                Some(received_etag.unwrap_or_else(|| etag.into()))
            } else {
                Some(received_etag.unwrap_or_default())
            };
            ReleaseCheck { result, etag }
        }
        Err(error) => ReleaseCheck {
            result: UpdateCheckResult::Failed(format!("{}：{error}", source.label())),
            etag: None,
        },
    }
}

fn valid_etag(value: &str) -> bool {
    !value.is_empty() && value.len() <= 1024 && !value.contains(['\r', '\n'])
}

/// 各同步阶段共享 15 秒截止时间；连接最多 5 秒，响应体有大小和剩余时间限制。
fn get_release_manifest(
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> Result<(u32, String, Option<String>), String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    let url = format!("https://{host}{path}");
    let agent = build_agent(Duration::from_secs(5), Duration::from_secs(15), false);
    let mut req = agent.get(&url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = req
        .call()
        .map_err(|e| format!("接收响应失败，请检查网络或代理 ({e})"))?;
    let status = u32::from(resp.status().as_u16());
    let etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .filter(|value| valid_etag(value));
    if status != 200 {
        return Ok((status, String::new(), etag));
    }
    let mut body = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut reader = resp.into_body().into_reader();
    loop {
        if Instant::now() >= deadline {
            return Err("检查更新超时（15 秒）".into());
        }
        let count = reader
            .read(&mut chunk)
            .map_err(|error| format!("读取更新清单失败 ({error})"))?;
        if count == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..count]);
        if body.len() > 512 * 1024 {
            return Err("更新清单超过大小限制".into());
        }
    }
    let body = String::from_utf8(body).map_err(|_| "更新清单编码异常")?;
    Ok((status, body, etag))
}

// ---------------------------------------------------------------------------
// 一键热更新：下载 → SHA-256 校验 → 原子替换 → 重启
// ---------------------------------------------------------------------------

/// 下载并校验指定版本，启动替换脚本。调用方需尽快退出当前进程，
/// 脚本等待单实例句柄释放后替换文件并重启。
///
/// `primary` 为检测到新版本的源。
pub fn download_and_install(
    tag: &str,
    primary: UpdateSource,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), String> {
    if !is_safe_tag(tag) {
        return Err("版本标签格式非法".into());
    }
    if INSTALL_IN_PROGRESS.swap(true, Ordering::SeqCst) {
        return Err("已有更新任务正在进行".into());
    }
    let result = download_and_install_inner(tag, primary, progress);
    if result.is_err() {
        INSTALL_IN_PROGRESS.store(false, Ordering::SeqCst);
    }
    result
}

fn download_and_install_inner(
    tag: &str,
    primary: UpdateSource,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法定位当前程序路径 ({e})"))?;
    let staged = sibling_path(&exe, "new")?;

    if let Err(err) = download_verified(primary, tag, &staged, progress) {
        let _ = fs::remove_file(&staged);
        return Err(format!("{}: {err}", primary.label()));
    }

    install_staged(&exe, &staged)
}

/// 从指定源下载安装包到 `dest`，并以发布方提供的 `.sha256` 校验完整性。
fn download_verified(
    source: UpdateSource,
    tag: &str,
    dest: &Path,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), String> {
    // 1. 先取校验文件（体积极小），缺失则拒绝更新，杜绝未校验的二进制落盘替换
    let sum_url = source.asset_url(tag, CHECKSUM_ASSET_NAME);
    let expected = {
        let resp = https_get_url(&sum_url, 10_000)?;
        match resp.status {
            200 => parse_sha256_text(&resp.body).ok_or("校验文件格式异常")?,
            404 => return Err("该版本未提供 SHA-256 校验文件".into()),
            code => return Err(format!("获取校验文件失败 HTTP {code}")),
        }
    };

    // 2. 流式下载并边下边算 SHA-256
    let exe_url = source.asset_url(tag, ASSET_NAME);
    let actual = download_to_file(&exe_url, dest, progress)?;

    // 3. 摘要比对（防运营商劫持、CDN 脏缓存、断流残包）
    if actual != expected {
        return Err("SHA-256 校验失败，安装包可能被篡改或下载不完整".into());
    }
    Ok(())
}

fn sibling_path(exe: &Path, tag: &str) -> Result<PathBuf, String> {
    let dir = exe.parent().ok_or("无法定位程序所在目录")?;
    let stem = exe
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "rustpin".into());
    #[cfg(target_os = "windows")]
    {
        Ok(dir.join(format!("{stem}.{tag}.exe")))
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(dir.join(format!("{stem}.{tag}")))
    }
}

/// 通过同目录短脚本等待旧进程退出，再替换可执行文件并启动新版本。
#[cfg(target_os = "windows")]
fn install_staged(exe: &Path, staged: &Path) -> Result<(), String> {
    let mut old = sibling_path(exe, "old")?;
    if old.exists() && fs::remove_file(&old).is_err() {
        old = sibling_path(exe, &format!("old-{}", std::process::id()))?;
    }

    let script = exe.with_extension("update.ps1");
    let script_text = format!(
        r#"$ErrorActionPreference = 'Stop'
$exe = '{}'
$staged = '{}'
$old = '{}'
$parentProcess = Get-Process -Id {} -ErrorAction SilentlyContinue
if ($parentProcess -and -not $parentProcess.WaitForExit(30000)) {{ throw 'RustPin did not exit in time' }}
$backedUp = $false
try {{
  if (Test-Path -LiteralPath $exe) {{ Move-Item -LiteralPath $exe -Destination $old -Force; $backedUp = $true }}
  Move-Item -LiteralPath $staged -Destination $exe -Force
  Start-Process -FilePath $exe -ArgumentList '{}' -WorkingDirectory (Split-Path -Parent $exe) -WindowStyle Hidden
  Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue
}} catch {{
  if ($backedUp) {{
    Remove-Item -LiteralPath $exe -Force -ErrorAction SilentlyContinue
    Move-Item -LiteralPath $old -Destination $exe -Force
    Start-Process -FilePath $exe -WorkingDirectory (Split-Path -Parent $exe) -WindowStyle Hidden
  }}
  throw
}} finally {{ Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue }}
"#,
        exe.to_string_lossy().replace('\'', "''"),
        staged.to_string_lossy().replace('\'', "''"),
        old.to_string_lossy().replace('\'', "''"),
        std::process::id(),
        AFTER_UPDATE_ARG
    );
    fs::write(&script, format!("\u{feff}{script_text}"))
        .map_err(|e| format!("无法创建更新脚本 ({e})"))?;
    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script);
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000).spawn().map_err(|e| {
        let _ = fs::remove_file(&script);
        format!("无法启动更新替换程序 ({e})")
    })?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn install_staged(exe: &Path, staged: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(staged)
        .map_err(|e| format!("读取更新文件权限失败 ({e})"))?
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(staged, perms).map_err(|e| format!("设置更新文件可执行权限失败 ({e})"))?;

    let mut old = sibling_path(exe, "old")?;
    if old.exists() && fs::remove_file(&old).is_err() {
        old = sibling_path(exe, &format!("old-{}", std::process::id()))?;
    }
    let script = exe.with_extension("update.sh");
    let pid = std::process::id();
    let script_text = format!(
        r#"#!/bin/sh
set -e
EXE='{exe}'
STAGED='{staged}'
OLD='{old}'
PID='{pid}'
i=0
while kill -0 "$PID" 2>/dev/null && [ "$i" -lt 60 ]; do
  sleep 0.5
  i=$((i + 1))
done
if [ -e "$EXE" ]; then mv -f "$EXE" "$OLD"; fi
mv -f "$STAGED" "$EXE"
chmod +x "$EXE"
nohup "$EXE" '{arg}' >/dev/null 2>&1 &
rm -f "$OLD" "$0"
"#,
        exe = exe.to_string_lossy().replace('\'', "'\"'\"'"),
        staged = staged.to_string_lossy().replace('\'', "'\"'\"'"),
        old = old.to_string_lossy().replace('\'', "'\"'\"'"),
        arg = AFTER_UPDATE_ARG,
    );
    fs::write(&script, script_text).map_err(|e| format!("无法创建更新脚本 ({e})"))?;
    Command::new("/bin/sh").arg(&script).spawn().map_err(|e| {
        let _ = fs::remove_file(&script);
        format!("无法启动更新替换程序 ({e})")
    })?;
    Ok(())
}

/// 启动时清理上次热更新残留的旧版本备份文件（文件可能仍被占用，后台短暂重试）。
pub fn cleanup_stale_update_files() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent().map(Path::to_path_buf) else {
        return;
    };
    let stem = exe
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| "rustpin".into());

    std::thread::spawn(move || {
        let old_prefix = format!("{stem}.old");
        let suffix = if cfg!(target_os = "windows") {
            ".exe"
        } else {
            ""
        };
        for _ in 0..20 {
            let Ok(entries) = fs::read_dir(&dir) else {
                return;
            };
            let mut pending = false;
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                let stale = name == format!("{old_prefix}{suffix}")
                    || (name
                        .strip_prefix(&format!("{old_prefix}-"))
                        .and_then(|s| s.strip_suffix(suffix))
                        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())));
                if stale && fs::remove_file(entry.path()).is_err() {
                    pending = true;
                }
            }
            if !pending {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
}

// ---------------------------------------------------------------------------
// 跨平台 HTTPS 客户端封装（`ureq` + 系统原生 TLS）
// ---------------------------------------------------------------------------

fn build_agent(
    connect_timeout: Duration,
    global_timeout: Duration,
    follow_redirects: bool,
) -> ureq::Agent {
    let max_redirects = if follow_redirects { 10 } else { 0 };
    ureq::Agent::config_builder()
        .timeout_connect(Some(connect_timeout))
        .timeout_global(Some(global_timeout))
        .max_redirects(max_redirects)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .user_agent(format!("RustPin/{CURRENT_VERSION}"))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

fn is_valid_binary_header(header: &[u8]) -> bool {
    #[cfg(target_os = "windows")]
    {
        header.len() >= 2 && &header[..2] == b"MZ"
    }
    #[cfg(target_os = "macos")]
    {
        header.len() >= 4
            && matches!(
                [header[0], header[1], header[2], header[3]],
                [0xFE, 0xED, 0xFA, 0xCF]
                    | [0xCF, 0xFA, 0xED, 0xFE]
                    | [0xFE, 0xED, 0xFA, 0xCE]
                    | [0xCE, 0xFA, 0xED, 0xFE]
                    | [0xCA, 0xFE, 0xBA, 0xBE]
            )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        header.len() >= 4 && &header[..4] == b"\x7FELF"
    }
}

fn https_get_url(url: &str, timeout_ms: i32) -> Result<HttpResponse, String> {
    let _ = parse_https_url(url).ok_or("非法的下载地址")?;
    let timeout = Duration::from_millis(timeout_ms.max(1_000) as u64);
    let agent = build_agent(
        timeout,
        timeout.saturating_add(Duration::from_secs(5)),
        true,
    );
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("接收响应失败，请检查网络或代理 ({e})"))?;
    let status = u32::from(resp.status().as_u16());
    let mut body = Vec::new();
    let mut reader = resp.into_body().into_reader().take(512 * 1024);
    reader
        .read_to_end(&mut body)
        .map_err(|e| format!("读取响应失败 ({e})"))?;
    Ok(HttpResponse {
        status,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

/// 流式下载到文件并同步计算 SHA-256，返回小写十六进制摘要。
fn download_to_file(
    url: &str,
    dest: &Path,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<String, String> {
    let _ = parse_https_url(url).ok_or("非法的下载地址")?;
    let agent = build_agent(Duration::from_secs(30), Duration::from_secs(600), true);
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("接收响应失败，请检查网络或代理 ({e})"))?;
    let status = u32::from(resp.status().as_u16());
    match status {
        200 => {}
        404 => return Err(format!("该版本未提供 {ASSET_NAME} 安装包")),
        code => return Err(format!("下载失败 HTTP {code}")),
    }

    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&n| n > 0);
    if let Some(n) = total {
        if n > MAX_EXE_SIZE {
            return Err("安装包体积异常".into());
        }
    }

    let mut file =
        File::create(dest).map_err(|e| format!("无法写入程序目录，可能无写入权限 ({e})"))?;
    let mut hasher = Sha256::new();
    let mut received: u64 = 0;
    let mut header = [0u8; 4];
    let mut header_len = 0usize;
    let mut buf = vec![0u8; 64 * 1024];
    let mut reader = resp.into_body().into_reader();

    progress(DownloadProgress { received, total });
    loop {
        let read = reader
            .read(&mut buf)
            .map_err(|_| "下载中断，请检查网络后重试".to_string())?;
        if read == 0 {
            break;
        }
        let chunk = &buf[..read];
        let take = (header.len() - header_len).min(chunk.len());
        header[header_len..header_len + take].copy_from_slice(&chunk[..take]);
        header_len += take;
        hasher.update(chunk);
        file.write_all(chunk)
            .map_err(|e| format!("写入安装包失败 ({e})"))?;
        received += read as u64;
        if received > MAX_EXE_SIZE {
            return Err("安装包体积异常".into());
        }
        progress(DownloadProgress { received, total });
    }

    file.flush().map_err(|e| format!("写入安装包失败 ({e})"))?;
    file.sync_all()
        .map_err(|e| format!("保存安装包失败 ({e})"))?;
    drop(file);

    if let Some(n) = total {
        if received != n {
            return Err(format!("下载不完整（{received}/{n} 字节）"));
        }
    }
    if received < MIN_EXE_SIZE || !is_valid_binary_header(&header[..header_len]) {
        return Err("下载内容不是有效的可执行程序".into());
    }
    Ok(hasher.finalize_hex())
}

/// 通过跨平台 HTTPS 通道流式下载模型文件，并把进度回传给设置中心。
///
/// 模型下载不要求可执行文件签名，但仍限制单文件大小，并由调用方在完成后执行
/// SHA-256 或文件结构校验，再将临时文件原子改名到最终路径。
#[allow(dead_code)]
pub fn download_url_to_file(
    url: &str,
    dest: &Path,
    max_size: u64,
    progress: &mut dyn FnMut(DownloadProgress),
) -> Result<(), String> {
    let _ = parse_https_url(url).ok_or("非法的模型下载地址")?;
    let agent = build_agent(Duration::from_secs(30), Duration::from_secs(600), true);
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("接收响应失败，请检查网络或代理 ({e})"))?;
    let status = u32::from(resp.status().as_u16());
    match status {
        200 => {}
        404 => return Err("ModelScope 文件不存在".into()),
        code => return Err(format!("模型下载失败 HTTP {code}")),
    }
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&n| n > 0);
    if total.is_some_and(|n| n > max_size) {
        return Err("模型文件体积超过限制".into());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建模型目录失败：{e}"))?;
    }
    let mut file = File::create(dest).map_err(|e| format!("创建模型临时文件失败：{e}"))?;
    let mut received = 0u64;
    let mut buf = vec![0u8; 128 * 1024];
    let mut reader = resp.into_body().into_reader();
    progress(DownloadProgress { received, total });
    loop {
        let read = reader
            .read(&mut buf)
            .map_err(|_| "模型下载中断".to_string())?;
        if read == 0 {
            break;
        }
        received = received.saturating_add(read as u64);
        if received > max_size {
            return Err("模型文件体积超过限制".into());
        }
        file.write_all(&buf[..read])
            .map_err(|e| format!("写入模型文件失败：{e}"))?;
        progress(DownloadProgress { received, total });
    }
    file.flush()
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("保存模型文件失败：{e}"))?;
    if total.is_some_and(|n| n != received) {
        return Err(format!("模型下载不完整（{received}/{:?} 字节）", total));
    }
    Ok(())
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
    fn extracts_top_level_json_fields_ignoring_nested_objects() {
        let json = r#"{
            "author": {"html_url": "https://github.com/someone", "tag_name": "wrong"},
            "tag_name": "v0.2.1",
            "html_url": "https:\/\/cnb.cool\/rustpin.cnb\/RustPin\/-\/releases\/tag\/v0.2.1",
            "assets": [{"name": "rustpin.exe", "html_url": "https://wrong.example"}]
        }"#;
        assert_eq!(
            extract_json_string(json, "tag_name").as_deref(),
            Some("v0.2.1")
        );
        assert_eq!(
            extract_json_string(json, "html_url").as_deref(),
            Some("https://cnb.cool/rustpin.cnb/RustPin/-/releases/tag/v0.2.1")
        );
    }

    #[test]
    fn extracts_tag_from_cnb_and_github_redirects() {
        assert_eq!(
            extract_tag_from_redirect_location(
                "https://cnb.cool/rustpin.cnb/RustPin/-/releases/tag/v0.2.1"
            )
            .as_deref(),
            Some("v0.2.1")
        );
        assert_eq!(
            extract_tag_from_redirect_location("/just4pepsi/RustPin/releases/tag/v0.3.0?ref=main")
                .as_deref(),
            Some("v0.3.0")
        );
        assert_eq!(
            extract_tag_from_redirect_location(
                "https://github.com/just4pepsi/RustPin/releases/tag/v0.2.1%2Bbuild1"
            )
            .as_deref(),
            Some("v0.2.1+build1")
        );
        assert_eq!(
            extract_tag_from_redirect_location("https://github.com/just4pepsi/RustPin/releases"),
            None
        );
        assert!(location_points_to_releases_list(
            "https://cnb.cool/rustpin.cnb/RustPin/-/releases"
        ));
        assert!(location_points_to_releases_list(
            "https://github.com/just4pepsi/RustPin/releases/"
        ));
    }

    #[test]
    fn rejects_unsafe_tags() {
        assert!(is_safe_tag("v0.2.1"));
        assert!(is_safe_tag("v1.0.0-rc.1+build_5"));
        assert!(!is_safe_tag(""));
        assert!(!is_safe_tag("../../evil"));
        assert!(!is_safe_tag("v1 0"));
        assert!(!is_safe_tag("v1?x=1"));
    }

    #[test]
    fn builds_asset_urls_and_parses_them() {
        assert_eq!(
            UpdateSource::Cnb.asset_url("v0.3.0", ASSET_NAME),
            "https://cnb.cool/rustpin.cnb/RustPin/-/releases/download/v0.3.0/rustpin.exe"
        );
        assert_eq!(
            UpdateSource::GitHub.asset_url("v0.3.0", CHECKSUM_ASSET_NAME),
            "https://github.com/just4pepsi/RustPin/releases/download/v0.3.0/rustpin.exe.sha256"
        );
        assert_eq!(
            parse_https_url("https://cnb.cool/a/b/-/releases/download/v1/rustpin.exe"),
            Some((
                "cnb.cool".to_string(),
                443,
                "/a/b/-/releases/download/v1/rustpin.exe".to_string()
            ))
        );
        assert_eq!(
            parse_https_url("https://example.com:8443"),
            Some(("example.com".to_string(), 8443, "/".to_string()))
        );
        assert_eq!(parse_https_url("http://example.com/x"), None);
    }

    #[test]
    fn source_pref_ordering() {
        assert_eq!(UpdateSourcePref::from_key("auto"), UpdateSourcePref::Cnb);
        assert_eq!(
            UpdateSourcePref::from_key("github").sources(),
            &[UpdateSource::GitHub]
        );
        assert_eq!(
            UpdateSourcePref::from_key("cnb").sources(),
            &[UpdateSource::Cnb]
        );
        assert_eq!(UpdateSourcePref::from_key("bogus"), UpdateSourcePref::Cnb);
    }

    #[test]
    fn sibling_paths_follow_exe_name() {
        let exe = Path::new(r"D:\Tools\RustPin\rustpin.exe");
        assert_eq!(
            sibling_path(exe, "new").unwrap(),
            PathBuf::from(r"D:\Tools\RustPin\rustpin.new.exe")
        );
        assert_eq!(
            sibling_path(exe, "old").unwrap(),
            PathBuf::from(r"D:\Tools\RustPin\rustpin.old.exe")
        );
    }

    #[test]
    fn cached_update_sync_preserves_on_failure_and_clears_on_up_to_date() {
        set_cached_available_update(None);
        sync_cached_from_check_result(&UpdateCheckResult::UpdateAvailable {
            current: "0.3.0".into(),
            latest: "v0.4.0".into(),
            url: "https://cnb.cool/rustpin.cnb/RustPin/-/releases/tag/v0.4.0".into(),
            source: UpdateSource::Cnb,
        });
        assert_eq!(
            cached_available_update().map(|u| u.latest),
            Some("v0.4.0".to_string())
        );

        // 临时网络失败不应抹除已发现的新版本提示
        sync_cached_from_check_result(&UpdateCheckResult::Failed("timeout".into()));
        assert_eq!(
            cached_available_update().map(|u| u.latest),
            Some("v0.4.0".to_string())
        );

        sync_cached_from_check_result(&UpdateCheckResult::UpToDate {
            current: "0.4.0".into(),
            source: UpdateSource::Cnb,
        });
        assert_eq!(cached_available_update(), None);
    }
}
