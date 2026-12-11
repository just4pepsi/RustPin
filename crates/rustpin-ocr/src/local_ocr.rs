use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use rustpin_core::{CapturedFrame, PhysicalRect};

use crate::mmmojo_ocr::{recognize_image_native, resolve_native_launch, NativeLaunchSpec};
use crate::{OcrEngine, OcrError, OcrLine, OcrProviderKind, OcrResult};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Default)]
pub struct LocalOcrConfig {
    /// 本地 OCR 可执行文件路径（可指向任意兼容的本地客户端 OCR 组件）
    pub ocr_exe_path: Option<PathBuf>,
    /// 本地运行库目录
    pub runtime_dir: Option<PathBuf>,
    /// 可选自定义外部桥接命令路径（输入图像路径，stdout 输出纯文本或 JSON）
    pub bridge_exe: Option<PathBuf>,
}

/// 自动探测到的本机 OCR 组件路径结果。
#[derive(Debug, Clone, Default)]
pub struct DetectedLocalOcr {
    pub bridge_exe: Option<PathBuf>,
    pub ocr_exe_path: Option<PathBuf>,
    pub runtime_dir: Option<PathBuf>,
}

/// 扫描本机常见安装目录与注册表，自动发现本地 OCR 组件、运行库目录及同目录桥接程序。
pub fn detect_local_ocr_paths() -> DetectedLocalOcr {
    DetectedLocalOcr {
        bridge_exe: detect_bridge_exe(),
        ocr_exe_path: detect_ocr_exe(),
        runtime_dir: detect_runtime_dir(),
    }
}

fn detect_bridge_exe() -> Option<PathBuf> {
    let names = [
        "local-ocr-bridge.exe",
        "ocr-bridge.exe",
        "wechat-ocr-cli.exe",
        "wcocr.exe",
    ];
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent() {
            dirs.push(p.to_path_buf());
        }
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        dirs.push(PathBuf::from(appdata).join("RustPin"));
    }
    for dir in dirs {
        for name in names {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn detect_ocr_exe() -> Option<PathBuf> {
    let targets = ["WeChatOCR.exe", "wxocr.dll"];
    let mut candidates: Vec<PathBuf> = Vec::new();

    for env_key in ["APPDATA", "LOCALAPPDATA"] {
        if let Ok(base_str) = std::env::var(env_key) {
            let base = PathBuf::from(&base_str).join("Tencent");
            // 3.x 插件目录与 4.x xwechat/radium 插件目录
            collect_matching_files(
                &base
                    .join("WeChat")
                    .join("XPlugin")
                    .join("Plugins")
                    .join("WeChatOCR"),
                &targets,
                4,
                &mut candidates,
            );
            collect_matching_files(&base.join("xwechat"), &targets, 8, &mut candidates);
        }
    }

    for root in install_root_candidates() {
        collect_matching_files(&root, &targets, 5, &mut candidates);
    }

    // 优先选择路径版本号最新（字典序最大）的组件
    candidates.sort();
    candidates.pop()
}

fn detect_runtime_dir() -> Option<PathBuf> {
    let mut matches: Vec<PathBuf> = Vec::new();
    for root in install_root_candidates() {
        if root.join("mmmojo_64.dll").is_file() || root.join("mmmojo.dll").is_file() {
            matches.push(root.clone());
        }
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir()
                    && (path.join("mmmojo_64.dll").is_file() || path.join("mmmojo.dll").is_file())
                {
                    matches.push(path);
                }
            }
        }
    }
    matches.sort();
    matches.pop()
}

fn install_root_candidates() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for key in [
        r"HKCU\Software\Tencent\WeChat",
        r"HKCU\Software\Tencent\Weixin",
    ] {
        if let Some(p) = query_reg_install_path(key, "InstallPath") {
            roots.push(p);
        }
    }
    for base in [
        r"C:\Program Files\Tencent\WeChat",
        r"C:\Program Files (x86)\Tencent\WeChat",
        r"C:\Program Files\Tencent\Weixin",
        r"D:\Program Files\Tencent\WeChat",
        r"D:\Program Files (x86)\Tencent\WeChat",
        r"D:\Program Files\Tencent\Weixin",
        r"D:\Tencent\WeChat",
    ] {
        let p = PathBuf::from(base);
        if p.is_dir() && !roots.contains(&p) {
            roots.push(p);
        }
    }
    roots
}

fn query_reg_install_path(key: &str, value: &str) -> Option<PathBuf> {
    let output = Command::new("reg")
        .args(["query", key, "/v", value])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        if let Some(idx) = line.find("REG_SZ") {
            let path_str = line[idx + "REG_SZ".len()..].trim();
            let p = PathBuf::from(path_str);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    None
}

fn collect_matching_files(dir: &Path, targets: &[&str], depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 || !dir.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| targets.iter().any(|t| n.eq_ignore_ascii_case(t)))
            {
                out.push(path);
            }
        } else if path.is_dir() {
            collect_matching_files(&path, targets, depth - 1, out);
        }
    }
}

/// 本地客户端 OCR 适配器：支持外部桥接 CLI 或直接调用兼容本地可执行组件。
pub struct LocalOcrEngine {
    config: LocalOcrConfig,
}

impl LocalOcrEngine {
    pub fn new(config: LocalOcrConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &LocalOcrConfig {
        &self.config
    }

    pub fn native_launch_spec(&self) -> Option<NativeLaunchSpec> {
        let ocr = self.config.ocr_exe_path.as_deref()?;
        let dir = self.config.runtime_dir.as_deref()?;
        resolve_native_launch(ocr, dir)
    }
}

impl OcrEngine for LocalOcrEngine {
    fn kind(&self) -> OcrProviderKind {
        OcrProviderKind::LocalOcr
    }

    fn name(&self) -> &'static str {
        "本地 OCR"
    }

    fn is_available(&self) -> bool {
        let has_bridge = self
            .config
            .bridge_exe
            .as_ref()
            .is_some_and(|p| is_runnable_cli(p));
        let has_native = self.native_launch_spec().is_some();
        let has_exe = self
            .config
            .ocr_exe_path
            .as_ref()
            .is_some_and(|p| is_runnable_cli(p));
        has_bridge || has_native || has_exe
    }

    fn recognize(&self, frame: &CapturedFrame) -> Result<OcrResult, OcrError> {
        if !self.is_available() {
            return Err(OcrError::NotConfigured(
                "尚未配置可执行的本地 OCR 桥接程序或组件/运行库路径".into(),
            ));
        }

        let temp_png = write_temp_png(frame, "local_ocr")?;
        let exec_res = if let Some(bridge) = self
            .config
            .bridge_exe
            .as_ref()
            .filter(|p| is_runnable_cli(p))
        {
            let mut cmd = Command::new(bridge);
            cmd.arg(&temp_png);
            if let Some(exe) = self
                .config
                .ocr_exe_path
                .as_ref()
                .filter(|p| !p.as_os_str().is_empty())
            {
                cmd.arg(exe);
            }
            if let Some(dir) = self
                .config
                .runtime_dir
                .as_ref()
                .filter(|p| !p.as_os_str().is_empty())
            {
                cmd.arg(dir);
            }
            run_cli_ocr(cmd, "本地 OCR 桥接器")
        } else if let Some(spec) = self.native_launch_spec() {
            recognize_image_native(&spec, &temp_png, frame.width(), frame.height())
        } else if let Some(exe) = self
            .config
            .ocr_exe_path
            .as_ref()
            .filter(|p| is_runnable_cli(p))
        {
            let mut cmd = Command::new(exe);
            cmd.arg(&temp_png);
            if let Some(dir) = self.config.runtime_dir.as_ref().filter(|p| p.is_dir()) {
                cmd.current_dir(dir);
            }
            run_cli_ocr(cmd, "本地 OCR 组件")
        } else {
            Err(OcrError::NotConfigured(
                "未找到可用的本地 OCR 直连组件或可执行文件".into(),
            ))
        };

        let _ = fs::remove_file(&temp_png);
        exec_res
    }
}

pub(crate) fn write_temp_png(frame: &CapturedFrame, prefix: &str) -> Result<PathBuf, OcrError> {
    let png_bytes = frame
        .encode_png()
        .map_err(|e| OcrError::Failed(format!("PNG 编码失败：{e}")))?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("rustpin_{prefix}_{nanos}.png"));
    fs::write(&path, png_bytes).map_err(|e| OcrError::Failed(format!("写入临时图失败：{e}")))?;
    Ok(path)
}

pub(crate) fn run_cli_ocr(mut cmd: Command, label: &str) -> Result<OcrResult, OcrError> {
    let output = cmd
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| OcrError::Failed(format!("{label} 启动失败：{e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let code = output.status.code().unwrap_or(-1);
        let detail = if stderr.is_empty() {
            format!("退出码 {code}")
        } else {
            stderr
        };
        return Err(OcrError::Failed(format!("{label} 执行失败：{detail}")));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_cli_output(&stdout))
}

pub(crate) fn parse_cli_output(stdout: &str) -> OcrResult {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return OcrResult::default();
    }

    // 优先尝试解析 JSON 中的 `"text": "..."` 字段，否则按纯文本多行直接返回
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        let extracted = extract_json_string_fields(trimmed, "text");
        if !extracted.is_empty() {
            return lines_to_result(extracted);
        }
    }

    let lines = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    lines_to_result(lines)
}

pub(crate) fn lines_to_result(lines: Vec<String>) -> OcrResult {
    OcrResult {
        lines: lines
            .into_iter()
            .map(|text| OcrLine {
                text,
                bounds: PhysicalRect::default(),
                words: Vec::new(),
            })
            .collect(),
    }
}

pub(crate) fn extract_json_string_fields(json: &str, key: &str) -> Vec<String> {
    let needle = format!("\"{key}\"");
    let mut results = Vec::new();
    let mut rest = json;
    while let Some(pos) = rest.find(&needle) {
        let after_key = &rest[pos + needle.len()..];
        let Some(colon) = after_key.find(':') else {
            break;
        };
        let after_colon = after_key[colon + 1..].trim_start();
        if let Some(after_quote) = after_colon.strip_prefix('"') {
            let (val, consumed) = unescape_json_str(after_quote);
            if !val.trim().is_empty() {
                results.push(val);
            }
            rest = &after_quote[consumed..];
        } else {
            rest = after_colon;
        }
    }
    results
}

pub(crate) fn unescape_json_str(s: &str) -> (String, usize) {
    let mut out = String::new();
    let mut chars = s.char_indices();
    while let Some((idx, ch)) = chars.next() {
        if ch == '"' {
            return (out, idx + 1);
        }
        if ch == '\\' {
            if let Some((_, esc)) = chars.next() {
                match esc {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'u' => {
                        let mut hex = String::with_capacity(4);
                        for _ in 0..4 {
                            if let Some((_, h)) = chars.next() {
                                hex.push(h);
                            }
                        }
                        if let Ok(code) = u32::from_str_radix(&hex, 16) {
                            if let Some(decoded) = char::from_u32(code) {
                                out.push(decoded);
                            }
                        }
                    }
                    other => out.push(other),
                }
            }
        } else {
            out.push(ch);
        }
    }
    (out, s.len())
}

/// 仅允许 `.exe` / `.bat` / `.cmd` 直接作为 CLI 启动，避免将 `wxocr.dll` 等动态库误当作可执行程序拉起（os error 193）。
fn is_runnable_cli(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("exe")
                || ext.eq_ignore_ascii_case("bat")
                || ext.eq_ignore_ascii_case("cmd")
        })
}
