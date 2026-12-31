//! 在线更新：多源版本检测（CNB / GitHub）+ 应用内一键热更新。

mod download;
mod json;
pub(crate) mod schedule;

use download::build_agent;
pub use download::{cleanup_stale_update_files, download_and_install, download_url_to_file};
pub use json::{is_newer_version, parse_semver};
use json::{parse_atomgit_latest_release, parse_latest_manifest};

use std::io::Read;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// 热更新后新进程的启动参数：等待旧进程释放单实例锁后再接管。
pub const AFTER_UPDATE_ARG: &str = "--after-update";

const CNB_HOST: &str = "cnb.cool";
const CNB_REPO: &str = "rustpin.cnb/RustPin";

const GITHUB_HOST: &str = "github.com";
const GITHUB_REPO: &str = "just4pepsi/RustPin";

const ATOMGIT_WEB_HOST: &str = "atomgit.com";
const ATOMGIT_API_HOST: &str = "api.atomgit.com";
const ATOMGIT_REPO: &str = "Just4Pepsi/RustPin";

#[cfg(target_os = "windows")]
const PLATFORM_KEY: &str = "windows-x64";
#[cfg(target_os = "windows")]
const ASSET_NAME: &str = "rustpin-windows-x64.exe";
#[cfg(target_os = "windows")]
const CHECKSUM_ASSET_NAME: &str = "rustpin-windows-x64.exe.sha256";
#[cfg(target_os = "macos")]
const PLATFORM_KEY: &str = if cfg!(target_arch = "aarch64") {
    "macos-arm64"
} else {
    "macos-x64"
};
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
const PLATFORM_KEY: &str = "linux-x64";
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
    /// 来自 `latest.json` 且已校验域名与产物名的直链（缺失时回退默认 Release 地址）。
    pub download_url: Option<String>,
    /// 来自 `latest.json` 且与 `download_url` 匹配的 SHA-256 摘要（缺失时回退 `.sha256` 文件）。
    pub sha256: Option<String>,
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
            download_url,
            sha256,
            ..
        } => set_cached_available_update(Some(AvailableUpdate {
            latest: latest.clone(),
            url: url.clone(),
            source: *source,
            download_url: download_url.clone(),
            sha256: sha256.clone(),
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
    AtomGit,
}

impl UpdateSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Cnb => "CNB 国内源",
            Self::GitHub => "GitHub",
            Self::AtomGit => "CNB 国内源（备用）",
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Cnb => "cnb",
            Self::GitHub => "github",
            Self::AtomGit => "atomgit",
        }
    }

    fn release_page_url(self, tag: &str) -> String {
        match self {
            Self::Cnb => format!("https://{CNB_HOST}/{CNB_REPO}/-/releases/tag/{tag}"),
            Self::GitHub => format!("https://{GITHUB_HOST}/{GITHUB_REPO}/releases/tag/{tag}"),
            Self::AtomGit => {
                format!("https://{ATOMGIT_WEB_HOST}/{ATOMGIT_REPO}/releases/tag/{tag}")
            }
        }
    }

    fn asset_url(self, tag: &str, name: &str) -> String {
        match self {
            Self::Cnb => format!("https://{CNB_HOST}/{CNB_REPO}/-/releases/download/{tag}/{name}"),
            Self::GitHub => {
                format!("https://{GITHUB_HOST}/{GITHUB_REPO}/releases/download/{tag}/{name}")
            }
            Self::AtomGit => {
                format!("https://{ATOMGIT_API_HOST}/api/v5/repos/{ATOMGIT_REPO}/releases/{tag}/attach_files/{name}/download")
            }
        }
    }

    const fn download_host(self) -> &'static str {
        match self {
            Self::Cnb => CNB_HOST,
            Self::GitHub => GITHUB_HOST,
            Self::AtomGit => ATOMGIT_API_HOST,
        }
    }
}

/// 用户在设置中选择的更新源策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateSourcePref {
    Cnb,
    GitHub,
    AtomGit,
}

impl UpdateSourcePref {
    pub fn from_key(key: &str) -> Self {
        match key {
            "cnb" => Self::Cnb,
            "github" => Self::GitHub,
            "atomgit" => Self::AtomGit,
            _ => Self::Cnb,
        }
    }

    fn sources(self) -> &'static [UpdateSource] {
        match self {
            Self::Cnb => &[UpdateSource::Cnb],
            Self::GitHub => &[UpdateSource::GitHub],
            Self::AtomGit => &[UpdateSource::AtomGit],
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
        download_url: Option<String>,
        sha256: Option<String>,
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

pub(super) struct HttpResponse {
    status: u32,
    body: String,
}

// ---------------------------------------------------------------------------
// 版本号与文本解析工具
// ---------------------------------------------------------------------------

pub fn check_latest_release(pref: UpdateSourcePref) -> ReleaseCheck {
    check_latest_release_cached(pref, "")
}

/// 在后台线程发起跨平台 HTTPS 请求；检查只读取 Release 清单，不触发下载安装。
pub fn check_latest_release_cached(pref: UpdateSourcePref, etag: &str) -> ReleaseCheck {
    let source = pref.sources()[0];
    // AtomGit 的网页路径不提供 releases/latest/download 重定向，需走 REST API v5。
    if source == UpdateSource::AtomGit {
        return check_atomgit_release_cached(etag);
    }
    // 统一读取最新正式版 Release 的 `latest.json` 附件（GitHub 与 CNB 均支持免登录 302 重定向且不耗 API 配额）。
    let (host, path) = match source {
        UpdateSource::Cnb => (
            CNB_HOST,
            format!("/{CNB_REPO}/-/releases/latest/download/latest.json"),
        ),
        UpdateSource::GitHub => (
            GITHUB_HOST,
            format!("/{GITHUB_REPO}/releases/latest/download/latest.json"),
        ),
        UpdateSource::AtomGit => unreachable!(),
    };
    let mut headers = vec![("Accept", "application/json")];
    if valid_etag(etag) {
        headers.push(("If-None-Match", etag));
    }
    let response = get_release_manifest(host, &path, &headers);
    match response {
        Ok((status, body, received_etag)) => {
            let result = match status {
                304 if valid_etag(etag) => UpdateCheckResult::NotModified,
                200 => match parse_latest_manifest(&body, PLATFORM_KEY) {
                    Some(manifest) => {
                        if is_newer_version(CURRENT_VERSION, &manifest.tag) {
                            let (download_url, sha256) = manifest.download_override(
                                source.key(),
                                source.download_host(),
                                ASSET_NAME,
                            );
                            UpdateCheckResult::UpdateAvailable {
                                current: CURRENT_VERSION.into(),
                                url: source.release_page_url(&manifest.tag),
                                latest: manifest.tag,
                                source,
                                download_url,
                                sha256,
                            }
                        } else {
                            UpdateCheckResult::UpToDate {
                                current: CURRENT_VERSION.into(),
                                source,
                            }
                        }
                    }
                    None => {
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

/// 通过 AtomGit API v5 检查最新正式版，发现新版本后再读取对应 tag 的 `latest.json` 附件。
fn check_atomgit_release_cached(etag: &str) -> ReleaseCheck {
    let source = UpdateSource::AtomGit;
    let path = format!("/api/v5/repos/{ATOMGIT_REPO}/releases/latest");
    let mut headers = vec![("Accept", "application/json")];
    if valid_etag(etag) {
        headers.push(("If-None-Match", etag));
    }
    match get_release_manifest(ATOMGIT_API_HOST, &path, &headers) {
        Ok((status, body, received_etag)) => {
            let result = match status {
                304 if valid_etag(etag) => UpdateCheckResult::NotModified,
                200 => match parse_atomgit_latest_release(&body) {
                    Some(tag) => {
                        if is_newer_version(CURRENT_VERSION, &tag) {
                            let (download_url, sha256) = fetch_atomgit_manifest_override(&tag);
                            UpdateCheckResult::UpdateAvailable {
                                current: CURRENT_VERSION.into(),
                                url: source.release_page_url(&tag),
                                latest: tag,
                                source,
                                download_url,
                                sha256,
                            }
                        } else {
                            UpdateCheckResult::UpToDate {
                                current: CURRENT_VERSION.into(),
                                source,
                            }
                        }
                    }
                    None => {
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

/// 尝试读取 AtomGit 指定 Release 的 `latest.json` 附件以复用 SHA-256 与下载地址。
fn fetch_atomgit_manifest_override(tag: &str) -> (Option<String>, Option<String>) {
    let source = UpdateSource::AtomGit;
    let path =
        format!("/api/v5/repos/{ATOMGIT_REPO}/releases/{tag}/attach_files/latest.json/download");
    let headers = [("Accept", "application/json")];
    let Ok((200, body, _)) = get_release_manifest(ATOMGIT_API_HOST, &path, &headers) else {
        return (None, None);
    };
    let Some(manifest) = parse_latest_manifest(&body, PLATFORM_KEY) else {
        return (None, None);
    };
    manifest.download_override(source.key(), source.download_host(), ASSET_NAME)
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
    // `releases/latest/download/latest.json` 会 302 重定向至对应版本附件/对象存储，需开启跳转跟随。
    let agent = build_agent(Duration::from_secs(5), Duration::from_secs(15), true);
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
