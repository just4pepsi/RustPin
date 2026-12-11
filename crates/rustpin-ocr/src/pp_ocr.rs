use std::fs;
use std::path::PathBuf;
use std::process::Command;

use rustpin_core::CapturedFrame;

use crate::local_ocr::{run_cli_ocr, write_temp_png};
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

/// PP-OCRv4 离线高精度 OCR 实现：通过独立推理子进程执行，保持主程序体积与常驻内存最小化。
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

    fn recognize(&self, frame: &CapturedFrame) -> Result<OcrResult, OcrError> {
        if !self.is_available() {
            return Err(OcrError::NotConfigured(
                "尚未配置 PP-OCRv4 模型目录或推理子进程路径".into(),
            ));
        }

        let exe = self.config.worker_exe.as_ref().unwrap();
        let model_dir = self.config.model_dir.as_ref().unwrap();
        let temp_png = write_temp_png(frame, "pp_ocr")?;

        let mut cmd = Command::new(exe);
        cmd.arg("--image")
            .arg(&temp_png)
            .arg("--models")
            .arg(model_dir)
            .arg("--threads")
            .arg(self.config.threads.max(1).to_string());
        let res = run_cli_ocr(cmd, "PP-OCRv4 子进程");
        let _ = fs::remove_file(&temp_png);
        res
    }
}
