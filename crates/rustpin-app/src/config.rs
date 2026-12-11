use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use rustpin_core::PhysicalRect;
use rustpin_ocr::{
    AiApiProtocol, AiVisionOcrConfig, LocalOcrConfig, OcrConfig, OcrProviderKind, PpOcrConfig,
    WindowsOcrConfig,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUN_REG_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "RustPin";

/// 应用全局持久化配置（零外部序列化依赖，以标准 TOML 键值落盘至 `%APPDATA%\RustPin\config.toml`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub auto_save: bool,
    pub save_dir: String,
    pub file_prefix: String,
    pub ocr_engine: String,
    pub ocr_fallback_windows: bool,
    pub local_ocr_bridge: String,
    pub local_ocr_exe: String,
    pub local_ocr_dir: String,
    pub pp_ocr_worker: String,
    pub pp_ocr_models: String,
    pub ai_ocr_protocol: String,
    pub ai_ocr_endpoint: String,
    pub ai_ocr_model: String,
    pub ai_ocr_api_key: String,
    pub auto_start: bool,
    pub show_shortcut_guide: bool,
    pub default_window_snap: bool,
    pub history_limit: usize,
    pub hotkey_capture: String,
    pub hotkey_pin: String,
    pub hotkey_toggle_pins: String,
    pub recent_colors: Vec<String>,
    pub last_selection: Option<PhysicalRect>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            auto_save: false,
            save_dir: default_save_dir().to_string_lossy().into_owned(),
            file_prefix: "RustPin".into(),
            ocr_engine: "local".into(),
            ocr_fallback_windows: true,
            local_ocr_bridge: String::new(),
            local_ocr_exe: String::new(),
            local_ocr_dir: String::new(),
            pp_ocr_worker: String::new(),
            pp_ocr_models: String::new(),
            ai_ocr_protocol: "openai".into(),
            ai_ocr_endpoint: String::new(),
            ai_ocr_model: String::new(),
            ai_ocr_api_key: String::new(),
            auto_start: false,
            show_shortcut_guide: true,
            default_window_snap: false,
            history_limit: 50,
            hotkey_capture: String::new(),
            hotkey_pin: String::new(),
            hotkey_toggle_pins: String::new(),
            recent_colors: Vec::new(),
            last_selection: None,
        }
    }
}

impl AppConfig {
    /// 获取配置与数据根目录（`%APPDATA%\RustPin`）。
    pub fn app_data_dir() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("RustPin");
        }
        PathBuf::from("RustPinData")
    }

    pub fn config_path() -> PathBuf {
        Self::app_data_dir().join("config.toml")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(content) = fs::read_to_string(path) else {
            return Self::default();
        };
        Self::from_toml_str(&content)
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::config_path();
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, self.to_toml_string())
    }

    /// 记录最近取色值（去重并置顶，最多保留 10 条）。
    pub fn push_recent_color(&mut self, color: &str) {
        let trimmed = color.trim();
        if trimmed.is_empty() {
            return;
        }
        self.recent_colors
            .retain(|c| !c.eq_ignore_ascii_case(trimmed));
        self.recent_colors.insert(0, trimmed.to_string());
        self.recent_colors.truncate(10);
    }

    /// 将应用持久化配置转换为 `rustpin-ocr` 运行时配置。
    pub fn to_ocr_config(&self) -> OcrConfig {
        let provider = match self.ocr_engine.as_str() {
            "windows" => OcrProviderKind::WindowsNative,
            "pp_ocr" => OcrProviderKind::PpOcr,
            "ai" => OcrProviderKind::AiVision,
            _ => OcrProviderKind::LocalOcr,
        };
        let opt_path = |s: &str| {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
        };
        OcrConfig {
            provider,
            fallback_to_windows: self.ocr_fallback_windows,
            local: LocalOcrConfig {
                ocr_exe_path: opt_path(&self.local_ocr_exe),
                runtime_dir: opt_path(&self.local_ocr_dir),
                bridge_exe: opt_path(&self.local_ocr_bridge),
            },
            windows: WindowsOcrConfig::default(),
            pp_ocr: PpOcrConfig {
                worker_exe: opt_path(&self.pp_ocr_worker),
                model_dir: opt_path(&self.pp_ocr_models),
                ..PpOcrConfig::default()
            },
            ai_vision: AiVisionOcrConfig {
                protocol: AiApiProtocol::from_key(&self.ai_ocr_protocol),
                endpoint: self.ai_ocr_endpoint.trim().to_string(),
                api_key: self.ai_ocr_api_key.trim().to_string(),
                model: self.ai_ocr_model.trim().to_string(),
                ..AiVisionOcrConfig::default()
            },
        }
    }

    pub fn to_toml_string(&self) -> String {
        let mut out = String::new();
        out.push_str("# RustPin 配置文件\n");
        out.push_str(&format!("auto_save = {}\n", self.auto_save));
        out.push_str(&format!("save_dir = \"{}\"\n", escape_toml(&self.save_dir)));
        out.push_str(&format!(
            "file_prefix = \"{}\"\n",
            escape_toml(&self.file_prefix)
        ));
        out.push_str(&format!(
            "ocr_engine = \"{}\"\n",
            escape_toml(&self.ocr_engine)
        ));
        out.push_str(&format!(
            "ocr_fallback_windows = {}\n",
            self.ocr_fallback_windows
        ));
        out.push_str(&format!(
            "local_ocr_bridge = \"{}\"\n",
            escape_toml(&self.local_ocr_bridge)
        ));
        out.push_str(&format!(
            "local_ocr_exe = \"{}\"\n",
            escape_toml(&self.local_ocr_exe)
        ));
        out.push_str(&format!(
            "local_ocr_dir = \"{}\"\n",
            escape_toml(&self.local_ocr_dir)
        ));
        out.push_str(&format!(
            "pp_ocr_worker = \"{}\"\n",
            escape_toml(&self.pp_ocr_worker)
        ));
        out.push_str(&format!(
            "pp_ocr_models = \"{}\"\n",
            escape_toml(&self.pp_ocr_models)
        ));
        out.push_str(&format!(
            "ai_ocr_protocol = \"{}\"\n",
            escape_toml(&self.ai_ocr_protocol)
        ));
        out.push_str(&format!(
            "ai_ocr_endpoint = \"{}\"\n",
            escape_toml(&self.ai_ocr_endpoint)
        ));
        out.push_str(&format!(
            "ai_ocr_model = \"{}\"\n",
            escape_toml(&self.ai_ocr_model)
        ));
        out.push_str(&format!(
            "ai_ocr_api_key = \"{}\"\n",
            escape_toml(&self.ai_ocr_api_key)
        ));
        out.push_str(&format!("auto_start = {}\n", self.auto_start));
        out.push_str(&format!(
            "show_shortcut_guide = {}\n",
            self.show_shortcut_guide
        ));
        out.push_str(&format!(
            "default_window_snap = {}\n",
            self.default_window_snap
        ));
        out.push_str(&format!("history_limit = {}\n", self.history_limit));
        out.push_str(&format!(
            "hotkey_capture = \"{}\"\n",
            escape_toml(&self.hotkey_capture)
        ));
        out.push_str(&format!(
            "hotkey_pin = \"{}\"\n",
            escape_toml(&self.hotkey_pin)
        ));
        out.push_str(&format!(
            "hotkey_toggle_pins = \"{}\"\n",
            escape_toml(&self.hotkey_toggle_pins)
        ));
        if !self.recent_colors.is_empty() {
            out.push_str(&format!(
                "recent_colors = \"{}\"\n",
                escape_toml(&self.recent_colors.join("|"))
            ));
        }
        if let Some(r) = self.last_selection {
            out.push_str(&format!(
                "last_selection = \"{},{},{},{}\"\n",
                r.x, r.y, r.width, r.height
            ));
        }
        out
    }

    pub fn from_toml_str(src: &str) -> Self {
        let mut cfg = Self::default();
        for raw in src.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "auto_save" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.auto_save = b;
                    }
                }
                "auto_start" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.auto_start = b;
                    }
                }
                "show_shortcut_guide" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.show_shortcut_guide = b;
                    }
                }
                "default_window_snap" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.default_window_snap = b;
                    }
                }
                "history_limit" => {
                    if let Ok(n) = val.parse::<usize>() {
                        cfg.history_limit = n.clamp(5, 500);
                    }
                }
                "save_dir" => cfg.save_dir = unescape_toml(val),
                "file_prefix" => {
                    let s = unescape_toml(val);
                    if !s.is_empty() {
                        cfg.file_prefix = s;
                    }
                }
                "ocr_engine" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "local" | "windows" | "pp_ocr" | "ai") {
                        cfg.ocr_engine = s;
                    }
                }
                "ocr_fallback_windows" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.ocr_fallback_windows = b;
                    }
                }
                "local_ocr_bridge" => cfg.local_ocr_bridge = unescape_toml(val),
                "local_ocr_exe" => cfg.local_ocr_exe = unescape_toml(val),
                "local_ocr_dir" => cfg.local_ocr_dir = unescape_toml(val),
                "pp_ocr_worker" => cfg.pp_ocr_worker = unescape_toml(val),
                "pp_ocr_models" => cfg.pp_ocr_models = unescape_toml(val),
                "ai_ocr_protocol" => {
                    let s = unescape_toml(val);
                    if matches!(s.as_str(), "openai" | "ollama" | "anthropic") {
                        cfg.ai_ocr_protocol = s;
                    }
                }
                "ai_ocr_endpoint" => cfg.ai_ocr_endpoint = unescape_toml(val),
                "ai_ocr_model" => cfg.ai_ocr_model = unescape_toml(val),
                "ai_ocr_api_key" => cfg.ai_ocr_api_key = unescape_toml(val),
                "hotkey_capture" => cfg.hotkey_capture = unescape_toml(val),
                "hotkey_pin" => cfg.hotkey_pin = unescape_toml(val),
                "hotkey_toggle_pins" => cfg.hotkey_toggle_pins = unescape_toml(val),
                "recent_colors" => {
                    let s = unescape_toml(val);
                    cfg.recent_colors = s
                        .split('|')
                        .map(str::trim)
                        .filter(|c| !c.is_empty())
                        .take(10)
                        .map(ToString::to_string)
                        .collect();
                }
                "last_selection" => {
                    let s = unescape_toml(val);
                    let parts: Vec<&str> = s.split(',').collect();
                    if parts.len() == 4 {
                        if let (Ok(x), Ok(y), Ok(w), Ok(h)) = (
                            parts[0].parse::<i32>(),
                            parts[1].parse::<i32>(),
                            parts[2].parse::<u32>(),
                            parts[3].parse::<u32>(),
                        ) {
                            if w > 0 && h > 0 {
                                cfg.last_selection = Some(PhysicalRect::new(x, y, w, h));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        cfg
    }
}

/// 同步 Windows 当前用户开机自启注册表项。
pub fn apply_auto_start(enabled: bool) -> std::io::Result<()> {
    if enabled {
        let exe = std::env::current_exe()?;
        let exe_str = format!("\"{}\"", exe.display());
        let status = Command::new("reg")
            .args([
                "add",
                RUN_REG_KEY,
                "/v",
                RUN_VALUE_NAME,
                "/t",
                "REG_SZ",
                "/d",
                &exe_str,
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status()?;
        if !status.success() {
            return Err(std::io::Error::other("reg add failed"));
        }
    } else {
        let _ = Command::new("reg")
            .args(["delete", RUN_REG_KEY, "/v", RUN_VALUE_NAME, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    Ok(())
}

fn default_save_dir() -> PathBuf {
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let pics = PathBuf::from(&profile).join("Pictures").join("RustPin");
        return pics;
    }
    PathBuf::from("RustPinCaptures")
}

fn escape_toml(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn unescape_toml(raw: &str) -> String {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed);
    inner.replace("\\\"", "\"").replace("\\\\", "\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trip_preserves_fields() {
        let cfg = AppConfig {
            auto_save: true,
            save_dir: r"C:\Users\Demo\Pictures\RustPin".into(),
            file_prefix: "Shot".into(),
            ocr_engine: "ai".into(),
            ocr_fallback_windows: false,
            local_ocr_bridge: r"C:\Tools\ocr_bridge.exe".into(),
            local_ocr_exe: r"C:\Tools\WeChatOCR.exe".into(),
            local_ocr_dir: r"C:\Tools\runtime".into(),
            pp_ocr_worker: r"C:\Tools\ppocr.exe".into(),
            pp_ocr_models: r"C:\Tools\models".into(),
            ai_ocr_protocol: "ollama".into(),
            ai_ocr_endpoint: "https://api.example.com/v1/chat/completions".into(),
            ai_ocr_model: "gpt-4o-mini".into(),
            ai_ocr_api_key: "sk-test-123".into(),
            auto_start: true,
            show_shortcut_guide: false,
            default_window_snap: true,
            history_limit: 80,
            hotkey_capture: "Ctrl+Alt+A".into(),
            hotkey_pin: "Ctrl+Alt+P".into(),
            hotkey_toggle_pins: "Ctrl+Shift+H".into(),
            recent_colors: vec!["#2589FF".into(), "rgb(255, 71, 87)".into()],
            last_selection: Some(PhysicalRect::new(100, 200, 640, 480)),
        };
        let toml = cfg.to_toml_string();
        let parsed = AppConfig::from_toml_str(&toml);
        assert_eq!(cfg, parsed);
    }

    #[test]
    fn push_recent_color_deduplicates_and_caps_at_ten() {
        let mut cfg = AppConfig::default();
        for i in 0..12 {
            cfg.push_recent_color(&format!("#0000{i:02X}"));
        }
        assert_eq!(cfg.recent_colors.len(), 10);
        assert_eq!(cfg.recent_colors[0], "#00000B");
        cfg.push_recent_color("#000005");
        assert_eq!(cfg.recent_colors.len(), 10);
        assert_eq!(cfg.recent_colors[0], "#000005");
    }
}
