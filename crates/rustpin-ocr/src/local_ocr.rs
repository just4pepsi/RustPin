use std::path::PathBuf;

use rustpin_core::CapturedFrame;

use crate::{OcrEngine, OcrError, OcrProviderKind, OcrResult};

#[derive(Debug, Clone, Default)]
pub struct LocalOcrConfig {
    /// 本地 OCR 可执行文件路径（可指向任意兼容的本地客户端 OCR 组件）
    pub ocr_exe_path: Option<PathBuf>,
    /// 本地运行库目录
    pub runtime_dir: Option<PathBuf>,
    /// 可选自定义外部桥接命令路径（输入图像路径，输出 JSON 识别结果）
    pub bridge_exe: Option<PathBuf>,
}

/// 本地客户端 OCR 适配器（默认首选槽位，未配置时由 OcrManager 自动回退到 Windows 原生 OCR）。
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
}

impl OcrEngine for LocalOcrEngine {
    fn kind(&self) -> OcrProviderKind {
        OcrProviderKind::LocalOcr
    }

    fn name(&self) -> &'static str {
        "本地 OCR"
    }

    fn is_available(&self) -> bool {
        let has_exe = self
            .config
            .ocr_exe_path
            .as_ref()
            .is_some_and(|p| p.is_file());
        let has_dir = self.config.runtime_dir.as_ref().is_some_and(|p| p.is_dir());
        has_exe && has_dir
    }

    fn recognize(&self, _frame: &CapturedFrame) -> Result<OcrResult, OcrError> {
        if !self.is_available() {
            return Err(OcrError::NotConfigured(
                "尚未配置本地 OCR 组件路径与运行库目录".into(),
            ));
        }

        Err(OcrError::NotConfigured(
            "本地 OCR 外部桥接器尚未接入".into(),
        ))
    }
}
