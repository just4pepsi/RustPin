//! 多引擎文字识别（OCR）抽象、调度与实现集合。
//!
//! 子模块按识别后端收敛：
//! - [`ai`]：多协议 AI 视觉模型 OCR（OpenAI / Ollama / Anthropic）；
//! - [`local`]：本地客户端 OCR 自动发现与桥接调度；
//! - [`mmmojo`]：本地 MMMojo 跨平台门面与 Windows 原生实现；
//! - [`pp`]：PP-OCRv6 进程内 ONNX 推理引擎；
//! - [`windows`]：Windows 10/11 系统原生 WinRT 离线 OCR。

pub mod ai;
pub mod local;
pub mod mmmojo;
pub mod pp;
pub mod windows;

use rustpin_core::{CapturedFrame, PhysicalRect};
use thiserror::Error;

pub use ai::{AiApiProtocol, AiVisionOcrConfig, AiVisionOcrEngine};
pub use local::{detect_local_ocr_paths, DetectedLocalOcr, LocalOcrConfig, LocalOcrEngine};
pub use pp::{model_download_urls, model_file_names, PpOcrConfig, PpOcrEngine};
pub use windows::{WindowsOcrConfig, WindowsOcrEngine};

#[derive(Debug, Error)]
pub enum OcrError {
    #[error("无效的图像数据：{0}")]
    InvalidImage(String),
    #[error("OCR 引擎不可用：{0}")]
    Unavailable(String),
    #[error("OCR 识别失败：{0}")]
    Failed(String),
    #[error("该引擎尚未完成本地组件配置：{0}")]
    NotConfigured(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrWord {
    pub text: String,
    pub bounds: PhysicalRect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrLine {
    pub text: String,
    pub bounds: PhysicalRect,
    pub words: Vec<OcrWord>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OcrResult {
    pub lines: Vec<OcrLine>,
}

impl OcrResult {
    /// 按行拼接全部识别文本，便于一键复制。
    pub fn full_text(&self) -> String {
        self.lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrProviderKind {
    /// 本地客户端 OCR（默认首选，可配置指向本地 OCR 组件）
    LocalOcr,
    /// Windows 10/11 系统原生离线 OCR（零体积增量）
    WindowsNative,
    /// PP-OCR 离线模型引擎（按需下载独立模型/子进程）
    PpOcr,
    /// 多模态 AI 视觉模型 OCR（支持 OpenAI 兼容接口）
    AiVision,
}

#[derive(Debug, Clone)]
pub struct OcrConfig {
    pub provider: OcrProviderKind,
    /// 首选引擎不可用时是否自动回退到 Windows 原生引擎
    pub fallback_to_windows: bool,
    pub local: LocalOcrConfig,
    pub windows: WindowsOcrConfig,
    pub pp_ocr: PpOcrConfig,
    pub ai_vision: AiVisionOcrConfig,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            provider: OcrProviderKind::LocalOcr,
            fallback_to_windows: true,
            local: LocalOcrConfig::default(),
            windows: WindowsOcrConfig::default(),
            pp_ocr: PpOcrConfig::default(),
            ai_vision: AiVisionOcrConfig::default(),
        }
    }
}

/// 统一 OCR 引擎抽象接口，便于后续在设置中心动态切换与扩展实现。
pub trait OcrEngine: Send + Sync {
    fn kind(&self) -> OcrProviderKind;
    fn name(&self) -> &'static str;
    fn is_available(&self) -> bool;
    fn recognize(&self, frame: &CapturedFrame) -> Result<OcrResult, OcrError>;
}

/// 根据配置构建对应的 OCR 引擎实例。
pub fn create_engine(config: &OcrConfig) -> Box<dyn OcrEngine> {
    match config.provider {
        OcrProviderKind::LocalOcr => Box::new(LocalOcrEngine::new(config.local.clone())),
        OcrProviderKind::WindowsNative => Box::new(WindowsOcrEngine::new(config.windows.clone())),
        OcrProviderKind::PpOcr => Box::new(PpOcrEngine::new(config.pp_ocr.clone())),
        OcrProviderKind::AiVision => Box::new(AiVisionOcrEngine::new(config.ai_vision.clone())),
    }
}

/// 运行时 OCR 管理器：持有当前配置、支持热切换引擎与自动回退。
pub struct OcrManager {
    config: OcrConfig,
    engine: Box<dyn OcrEngine>,
}

impl OcrManager {
    pub fn new(config: OcrConfig) -> Self {
        let engine = create_engine(&config);
        Self { config, engine }
    }

    pub fn config(&self) -> &OcrConfig {
        &self.config
    }

    pub fn active_engine(&self) -> &dyn OcrEngine {
        self.engine.as_ref()
    }

    pub fn update_config(&mut self, config: OcrConfig) {
        self.engine = create_engine(&config);
        self.config = config;
    }

    pub fn recognize(&self, frame: &CapturedFrame) -> Result<OcrResult, OcrError> {
        self.recognize_with_provider(frame).map(|(res, _)| res)
    }

    /// 执行 OCR 识别并返回实际生效的引擎名称（便于 UI 明确提示当前引擎或是否发生回退）。
    ///
    /// 当首选引擎为本地 OCR 且不可用/运行期失败时，会自动重新探测微信 OCR 组件路径并重试一次；
    /// 当启用 `fallback_to_windows` 时，失败后仍会平滑回退至 Windows 原生 OCR。
    pub fn recognize_with_provider(
        &self,
        frame: &CapturedFrame,
    ) -> Result<(OcrResult, String), OcrError> {
        self.recognize_with_auto_refresh(frame)
            .map(|(res, provider, _)| (res, provider))
    }

    /// 执行 OCR 识别；若首选 `LocalOcr` 失效（如微信更新导致路径变化或版本不匹配），
    /// 自动重新扫描本机组件路径并在发现新路径后立即重试一次。
    ///
    /// 仅在重扫后的新路径**识别成功**时才返回 `Some(DetectedLocalOcr)`，
    /// 便于调用方安全持久化至配置文件，避免用失效路径覆盖现有配置。
    pub fn recognize_with_auto_refresh(
        &self,
        frame: &CapturedFrame,
    ) -> Result<(OcrResult, String, Option<DetectedLocalOcr>), OcrError> {
        self.recognize_with_auto_refresh_inner(
            frame,
            detect_local_ocr_paths,
            |cfg, f| {
                let engine = LocalOcrEngine::new(cfg.clone());
                if !engine.is_available() {
                    return None;
                }
                Some((engine.name(), engine.recognize(f)))
            },
            |f| {
                let fallback = WindowsOcrEngine::new(self.config.windows.clone());
                if !fallback.is_available() {
                    return None;
                }
                Some((fallback.name(), fallback.recognize(f)))
            },
        )
    }

    fn recognize_with_auto_refresh_inner<D, L, W>(
        &self,
        frame: &CapturedFrame,
        detect_local: D,
        try_local: L,
        try_windows: W,
    ) -> Result<(OcrResult, String, Option<DetectedLocalOcr>), OcrError>
    where
        D: FnOnce() -> DetectedLocalOcr,
        L: FnOnce(
            &LocalOcrConfig,
            &CapturedFrame,
        ) -> Option<(&'static str, Result<OcrResult, OcrError>)>,
        W: FnOnce(&CapturedFrame) -> Option<(&'static str, Result<OcrResult, OcrError>)>,
    {
        if frame.width() == 0 || frame.height() == 0 || frame.bgra.is_empty() {
            return Err(OcrError::InvalidImage("图像尺寸为空".into()));
        }

        let mut primary_err = if self.engine.is_available() {
            match self.engine.recognize(frame) {
                Ok(r) => return Ok((r, self.engine.name().to_string(), None)),
                Err(err) => Some(err),
            }
        } else {
            None
        };

        // 微信更新后旧路径可能被删除或与新版宿主进程不兼容，此处仅在失败路径上触发一次重新探测，
        // 正常识别时零额外磁盘/注册表开销。
        if self.engine.kind() == OcrProviderKind::LocalOcr {
            let detected = detect_local();
            if detected.has_new_paths_compared_to(&self.config.local) {
                let mut refreshed_cfg = self.config.local.clone();
                detected.apply_to(&mut refreshed_cfg);
                if let Some((name, res)) = try_local(&refreshed_cfg, frame) {
                    match res {
                        Ok(r) => {
                            return Ok((r, format!("{name}（已自动更新路径）"), Some(detected)));
                        }
                        Err(err) => primary_err = Some(err),
                    }
                }
            }
        }

        if self.config.fallback_to_windows && self.engine.kind() != OcrProviderKind::WindowsNative {
            if let Some((fb_name, Ok(r))) = try_windows(frame) {
                return Ok((r, format!("{fb_name}（已回退）"), None));
            }
        }

        if let Some(err) = primary_err {
            return Err(err);
        }

        Err(OcrError::NotConfigured(format!(
            "{} 当前未配置或不可用，请在设置中心「文字识别」页面填写对应参数",
            self.engine.name()
        )))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rustpin_core::{CapturedFrame, PhysicalRect};

    use super::*;

    struct StubEngine {
        kind: OcrProviderKind,
        available: bool,
        fail_msg: Option<&'static str>,
    }

    impl OcrEngine for StubEngine {
        fn kind(&self) -> OcrProviderKind {
            self.kind
        }
        fn name(&self) -> &'static str {
            "本地 OCR"
        }
        fn is_available(&self) -> bool {
            self.available
        }
        fn recognize(&self, _frame: &CapturedFrame) -> Result<OcrResult, OcrError> {
            match self.fail_msg {
                Some(msg) => Err(OcrError::Failed(msg.into())),
                None => Ok(OcrResult {
                    lines: vec![OcrLine {
                        text: "ok".into(),
                        bounds: PhysicalRect::default(),
                        words: Vec::new(),
                    }],
                }),
            }
        }
    }

    fn dummy_frame() -> CapturedFrame {
        CapturedFrame::new(PhysicalRect::new(0, 0, 2, 2), vec![255; 16]).unwrap()
    }

    fn sample_cfg(fallback: bool) -> OcrConfig {
        OcrConfig {
            provider: OcrProviderKind::LocalOcr,
            fallback_to_windows: fallback,
            local: LocalOcrConfig {
                ocr_exe_path: Some(PathBuf::from(r"C:\WeChat\old\wxocr.dll")),
                runtime_dir: Some(PathBuf::from(r"C:\WeChat\old")),
                bridge_exe: None,
            },
            ..OcrConfig::default()
        }
    }

    #[test]
    fn auto_refresh_retries_and_returns_new_paths_on_local_failure() {
        let mgr = OcrManager {
            config: sample_cfg(false),
            engine: Box::new(StubEngine {
                kind: OcrProviderKind::LocalOcr,
                available: true,
                fail_msg: Some("disconnected"),
            }),
        };
        let detected = DetectedLocalOcr {
            bridge_exe: None,
            ocr_exe_path: Some(PathBuf::from(r"C:\WeChat\new\wxocr.dll")),
            runtime_dir: Some(PathBuf::from(r"C:\WeChat\new")),
        };
        let (res, provider, updated) = mgr
            .recognize_with_auto_refresh_inner(
                &dummy_frame(),
                || detected.clone(),
                |cfg, _| {
                    assert_eq!(
                        cfg.runtime_dir.as_deref(),
                        Some(std::path::Path::new(r"C:\WeChat\new"))
                    );
                    Some((
                        "本地 OCR",
                        Ok(OcrResult {
                            lines: vec![OcrLine {
                                text: "refreshed".into(),
                                bounds: PhysicalRect::default(),
                                words: Vec::new(),
                            }],
                        }),
                    ))
                },
                |_| panic!("不应回退 Windows OCR"),
            )
            .unwrap();
        assert_eq!(res.full_text(), "refreshed");
        assert!(provider.contains("已自动更新路径"));
        assert!(updated.is_some());
    }

    #[test]
    fn auto_refresh_does_not_persist_when_retry_fails_and_falls_back() {
        let mgr = OcrManager {
            config: sample_cfg(true),
            engine: Box::new(StubEngine {
                kind: OcrProviderKind::LocalOcr,
                available: false,
                fail_msg: None,
            }),
        };
        let detected = DetectedLocalOcr {
            bridge_exe: None,
            ocr_exe_path: Some(PathBuf::from(r"C:\WeChat\new\wxocr.dll")),
            runtime_dir: Some(PathBuf::from(r"C:\WeChat\new")),
        };
        let (res, provider, updated) = mgr
            .recognize_with_auto_refresh_inner(
                &dummy_frame(),
                || detected.clone(),
                |_, _| Some(("本地 OCR", Err(OcrError::Failed("still broken".into())))),
                |_| {
                    Some((
                        "Windows 原生 OCR",
                        Ok(OcrResult {
                            lines: vec![OcrLine {
                                text: "win".into(),
                                bounds: PhysicalRect::default(),
                                words: Vec::new(),
                            }],
                        }),
                    ))
                },
            )
            .unwrap();
        assert_eq!(res.full_text(), "win");
        assert!(provider.contains("已回退"));
        assert!(updated.is_none());
    }

    #[test]
    fn auto_refresh_skips_retry_when_detected_paths_unchanged() {
        let mgr = OcrManager {
            config: sample_cfg(false),
            engine: Box::new(StubEngine {
                kind: OcrProviderKind::LocalOcr,
                available: true,
                fail_msg: Some("boom"),
            }),
        };
        let same_exe = if cfg!(target_os = "windows") {
            r"c:\wechat\old\wxocr.dll"
        } else {
            r"C:\WeChat\old\wxocr.dll"
        };
        let same = DetectedLocalOcr {
            bridge_exe: None,
            ocr_exe_path: Some(PathBuf::from(same_exe)),
            runtime_dir: Some(PathBuf::from(r"C:\WeChat\old\")),
        };
        let err = mgr
            .recognize_with_auto_refresh_inner(
                &dummy_frame(),
                || same.clone(),
                |_, _| panic!("路径未变化不应重复尝试"),
                |_| None,
            )
            .unwrap_err();
        assert!(err.to_string().contains("boom"));
    }

    #[test]
    fn happy_path_skips_detection() {
        let mgr = OcrManager {
            config: sample_cfg(true),
            engine: Box::new(StubEngine {
                kind: OcrProviderKind::LocalOcr,
                available: true,
                fail_msg: None,
            }),
        };
        let (res, provider, updated) = mgr
            .recognize_with_auto_refresh_inner(
                &dummy_frame(),
                || panic!("正常识别不应触发路径重扫"),
                |_, _| panic!("正常识别不应触发重试"),
                |_| None,
            )
            .unwrap();
        assert_eq!(res.full_text(), "ok");
        assert_eq!(provider, "本地 OCR");
        assert!(updated.is_none());
    }
}
