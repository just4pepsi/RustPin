use std::path::PathBuf;

use rustpin_core::CapturedFrame;

use crate::{OcrEngine, OcrError, OcrProviderKind, OcrResult};

#[derive(Debug, Clone)]
pub struct PpOcrConfig {
    /// 独立 OCR 子进程可执行文件路径（按需下载到数据目录，避免主程序体积膨胀）
    pub worker_exe: Option<PathBuf>,
    /// PP-OCRv4 模型目录（包含 det / rec / dict 文件）
    pub model_dir: Option<PathBuf>,
    /// 推理线程数
    pub threads: usize,
    /// 子进程空闲自动退出时间（秒）
    pub idle_timeout_secs: u64,
}

impl Default for PpOcrConfig {
    fn default() -> Self {
        Self {
            worker_exe: None,
            model_dir: None,
            threads: 4,
            idle_timeout_secs: 60,
        }
    }
}

/// PP-OCRv4 离线高精度 OCR 实现（预留独立子进程 / ONNX Runtime 接入点）。
pub struct PpOcrEngine {
    config: PpOcrConfig,
}

impl PpOcrEngine {
    pub fn new(config: PpOcrConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &PpOcrConfig {
        &self.config
    }
}

impl OcrEngine for PpOcrEngine {
    fn kind(&self) -> OcrProviderKind {
        OcrProviderKind::PpOcr
    }

    fn name(&self) -> &'static str {
        "PP-OCRv4 离线引擎"
    }

    fn is_available(&self) -> bool {
        let Some(model_dir) = &self.config.model_dir else {
            return false;
        };
        if !model_dir.is_dir() {
            return false;
        }
        self.config
            .worker_exe
            .as_ref()
            .is_some_and(|exe| exe.is_file())
    }

    fn recognize(&self, _frame: &CapturedFrame) -> Result<OcrResult, OcrError> {
        if !self.is_available() {
            return Err(OcrError::NotConfigured(
                "尚未配置 PP-OCRv4 模型目录或推理子进程路径".into(),
            ));
        }

        // 后续接入独立子进程共享内存 IPC 或本地 ort 推理调用
        Err(OcrError::NotConfigured(
            "PP-OCRv4 子进程通信协议尚未接入".into(),
        ))
    }
}
