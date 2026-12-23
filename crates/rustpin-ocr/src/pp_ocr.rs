//! PP-OCRv6 的进程内 ONNX 推理实现。
//!
//! 模型只负责提供检测和识别网络，推理由 ONNX Runtime 完成。运行时在首次识别时
//! 按需加载，避免 RustPin 启动时初始化网络或占用较大的模型内存。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::Tensor;
use rustpin_core::{CapturedFrame, PhysicalRect};

use crate::{OcrEngine, OcrError, OcrLine, OcrProviderKind, OcrResult};

pub const MODELSCOPE_MODEL_BASE: &str = "https://www.modelscope.cn/models/PaddlePaddle";
pub const MODELSCOPE_TINY_MODEL: &str = "PP-OCRv6_tiny";
pub const MODELSCOPE_SMALL_MODEL: &str = "PP-OCRv6_small";

const DET_INPUT_SIZE: usize = 960;
const REC_HEIGHT: usize = 48;
const REC_WIDTH: usize = 320;
const DET_THRESHOLD: f32 = 0.30;

static ORT_INIT: OnceLock<Result<(), String>> = OnceLock::new();

pub fn model_scope_model_name(size: &str) -> &'static str {
    if size.eq_ignore_ascii_case("small") || size.eq_ignore_ascii_case("middle") {
        MODELSCOPE_SMALL_MODEL
    } else {
        MODELSCOPE_TINY_MODEL
    }
}

pub fn model_scope_model_url(size: &str) -> String {
    format!("{MODELSCOPE_MODEL_BASE}/{}", model_scope_model_name(size))
}

/// ModelScope 上的 ONNX 文件下载地址。检测、识别网络分别下载，字典与识别模型共用。
/// 仅提供 `tiny`（轻量）与 `small`（完整/平衡档），避开体积过大的 `medium`。
pub fn model_download_urls(size: &str) -> Vec<(&'static str, String)> {
    let suffix = if size.eq_ignore_ascii_case("small") || size.eq_ignore_ascii_case("middle") {
        "small"
    } else {
        "tiny"
    };
    let det_repo = format!("PP-OCRv6_{suffix}_det_onnx");
    let rec_repo = format!("PP-OCRv6_{suffix}_rec_onnx");
    vec![
        (
            "det.onnx",
            format!("{MODELSCOPE_MODEL_BASE}/{det_repo}/resolve/master/inference.onnx"),
        ),
        (
            "rec.onnx",
            format!("{MODELSCOPE_MODEL_BASE}/{rec_repo}/resolve/master/inference.onnx"),
        ),
        (
            "ppocrv6_dict.txt",
            format!("{MODELSCOPE_MODEL_BASE}/{rec_repo}/resolve/master/inference.yml"),
        ),
    ]
}

pub fn model_file_names() -> [&'static str; 3] {
    ["det.onnx", "rec.onnx", "ppocrv6_dict.txt"]
}

#[derive(Debug, Clone)]
pub struct PpOcrConfig {
    pub model_dir: Option<PathBuf>,
    pub threads: usize,
    pub model_size: String,
    pub runtime_dll: Option<PathBuf>,
}

impl Default for PpOcrConfig {
    fn default() -> Self {
        Self {
            model_dir: None,
            threads: 4,
            model_size: "tiny".into(),
            runtime_dll: None,
        }
    }
}

pub struct PpOcrEngine {
    config: PpOcrConfig,
    runtime: Arc<Mutex<Option<PpOcrRuntime>>>,
}

struct PpOcrRuntime {
    det: Session,
    rec: Session,
    dictionary: Vec<String>,
}

impl PpOcrEngine {
    pub fn new(config: PpOcrConfig) -> Self {
        Self {
            config,
            runtime: Arc::new(Mutex::new(None)),
        }
    }

    pub fn config(&self) -> &PpOcrConfig {
        &self.config
    }

    fn ensure_runtime(&self) -> Result<std::sync::MutexGuard<'_, Option<PpOcrRuntime>>, OcrError> {
        let mut guard = self
            .runtime
            .lock()
            .map_err(|_| OcrError::Failed("PP-OCR 模型锁已损坏".into()))?;
        if guard.is_none() {
            *guard = Some(load_runtime(&self.config)?);
        }
        Ok(guard)
    }
}

impl OcrEngine for PpOcrEngine {
    fn kind(&self) -> OcrProviderKind {
        OcrProviderKind::PpOcr
    }

    fn name(&self) -> &'static str {
        "PP-OCR"
    }

    fn is_available(&self) -> bool {
        self.config
            .model_dir
            .as_deref()
            .is_some_and(models_are_ready)
            && self
                .config
                .runtime_dll
                .as_deref()
                .map_or_else(|| find_runtime_dll().is_some(), Path::is_file)
    }

    fn recognize(&self, frame: &CapturedFrame) -> Result<OcrResult, OcrError> {
        if frame.width() == 0 || frame.height() == 0 || frame.bgra.is_empty() {
            return Err(OcrError::InvalidImage("图像尺寸为空".into()));
        }
        let mut runtime = self.ensure_runtime()?;
        let runtime = runtime
            .as_mut()
            .ok_or_else(|| OcrError::Unavailable("PP-OCR Runtime 未初始化".into()))?;
        let detections = run_detection(&mut runtime.det, frame)?;
        let mut lines = Vec::with_capacity(detections.len());
        for rect in detections {
            let crop = crop_rect(frame, rect);
            if crop.width() < 2 || crop.height() < 2 {
                continue;
            }
            let text = run_recognition(&mut runtime.rec, &runtime.dictionary, &crop)?;
            if text.trim().is_empty() {
                continue;
            }
            lines.push(OcrLine {
                text,
                bounds: rect,
                words: Vec::new(),
            });
        }
        lines.sort_by_key(|line| (line.bounds.y, line.bounds.x));
        Ok(OcrResult { lines })
    }
}

fn load_runtime(config: &PpOcrConfig) -> Result<PpOcrRuntime, OcrError> {
    let model_dir = config
        .model_dir
        .as_deref()
        .ok_or_else(|| OcrError::NotConfigured("尚未设置 PP-OCR 模型目录".into()))?;
    let (det_path, rec_path, dict_path) = locate_model_files(model_dir)
        .ok_or_else(|| OcrError::NotConfigured("PP-OCR 模型文件不完整，请先下载模型".into()))?;
    let dll = config
        .runtime_dll
        .clone()
        .or_else(find_runtime_dll)
        .ok_or_else(|| {
            OcrError::Unavailable(format!(
                "找不到 {}，请将运行库放到 RustPin 目录或数据目录",
                platform_ort_lib_name()
            ))
        })?;

    ORT_INIT
        .get_or_init(|| {
            ort::init_from(dll.to_string_lossy().as_ref())
                .with_name("RustPin PP-OCR")
                .commit()
                .map(|_| ())
                .map_err(|e| format!("初始化 ONNX Runtime 失败：{e}"))
        })
        .as_ref()
        .map_err(|e| OcrError::Unavailable(e.clone()))?;

    let threads = config.threads.clamp(1, 16);
    let det = Session::builder()
        .map_err(ort_error)?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(ort_error)?
        .with_intra_threads(threads)
        .map_err(ort_error)?
        .commit_from_file(det_path)
        .map_err(ort_error)?;
    let rec = Session::builder()
        .map_err(ort_error)?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(ort_error)?
        .with_intra_threads(threads)
        .map_err(ort_error)?
        .commit_from_file(rec_path)
        .map_err(ort_error)?;
    let dictionary = load_dictionary(&dict_path)?;
    if det.inputs.is_empty() || rec.inputs.is_empty() {
        return Err(OcrError::Failed("PP-OCR 模型缺少输入节点".into()));
    }
    Ok(PpOcrRuntime {
        det,
        rec,
        dictionary,
    })
}

fn ort_error(error: ort::Error) -> OcrError {
    OcrError::Failed(format!("ONNX Runtime：{error}"))
}

fn models_are_ready(dir: &Path) -> bool {
    locate_model_files(dir).is_some()
}

fn locate_model_files(dir: &Path) -> Option<(PathBuf, PathBuf, PathBuf)> {
    if !dir.is_dir() {
        return None;
    }
    let mut files = Vec::new();
    collect_files(dir, &mut files, 0);
    let det = files.iter().find(|p| {
        let n = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        n.ends_with(".onnx") && n.to_ascii_lowercase().contains("det")
    })?;
    let rec = files.iter().find(|p| {
        let n = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        n.ends_with(".onnx") && n.to_ascii_lowercase().contains("rec")
    })?;
    let dict = files.iter().find(|p| {
        let n = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let n = n.to_ascii_lowercase();
        n.contains("dict") && (n.ends_with(".txt") || n.ends_with(".json"))
    })?;
    Some((det.clone(), rec.clone(), dict.clone()))
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>, depth: u8) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out, depth + 1);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

fn load_dictionary(path: &Path) -> Result<Vec<String>, OcrError> {
    let content = fs::read_to_string(path)
        .map_err(|e| OcrError::Failed(format!("读取 PP-OCR 字典失败：{e}")))?;
    parse_dictionary(&content)
}

fn parse_dictionary(content: &str) -> Result<Vec<String>, OcrError> {
    let mut dict = vec![String::new()];
    if content.lines().any(|line| line.trim() == "character_dict:") {
        let mut active = false;
        for line in content.lines() {
            if line.trim() == "character_dict:" {
                active = true;
                continue;
            }
            if !active {
                continue;
            }
            let trimmed = line.trim();
            if !trimmed.starts_with('-') {
                if !trimmed.is_empty() && !line.starts_with(' ') {
                    break;
                }
                continue;
            }
            let value = trimmed[1..].trim().trim_matches(['\'', '"']);
            if !value.is_empty() {
                dict.push(value.to_string());
            }
        }
    } else {
        for line in content
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            dict.push(line.to_string());
        }
    }
    if dict.len() < 2 {
        return Err(OcrError::Failed("PP-OCR 字典为空".into()));
    }
    Ok(dict)
}

fn platform_ort_lib_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "onnxruntime.dll"
    } else if cfg!(target_os = "macos") {
        "libonnxruntime.dylib"
    } else {
        "libonnxruntime.so"
    }
}

fn ort_runtime_candidates(
    exe_dir: Option<&Path>,
    home_or_appdata: Option<&Path>,
    target_os: &str,
) -> Vec<PathBuf> {
    let lib_name = match target_os {
        "windows" => "onnxruntime.dll",
        "macos" => "libonnxruntime.dylib",
        _ => "libonnxruntime.so",
    };
    let mut candidates = Vec::new();
    if let Some(dir) = exe_dir {
        candidates.push(dir.join(lib_name));
        candidates.push(dir.join("runtime").join(lib_name));
        candidates.push(
            dir.join("models")
                .join("ppocr")
                .join("runtime")
                .join(lib_name),
        );
        // macOS .app Bundle 标准动态库目录：Contents/MacOS/../Frameworks/
        if target_os == "macos" {
            if let Some(contents_dir) = dir.parent() {
                candidates.push(contents_dir.join("Frameworks").join(lib_name));
            }
        }
    }
    if let Some(root) = home_or_appdata {
        match target_os {
            "windows" => {
                candidates.push(root.join("RustPin").join("runtime").join(lib_name));
            }
            "macos" => {
                candidates.push(
                    root.join("Library")
                        .join("Application Support")
                        .join("RustPin")
                        .join("runtime")
                        .join(lib_name),
                );
            }
            _ => {
                candidates.push(
                    root.join(".config")
                        .join("rustpin")
                        .join("runtime")
                        .join(lib_name),
                );
            }
        }
    }
    if target_os == "macos" {
        candidates.push(PathBuf::from("/opt/homebrew/lib").join(lib_name));
        candidates.push(PathBuf::from("/usr/local/lib").join(lib_name));
    } else if target_os != "windows" {
        candidates.push(PathBuf::from("/usr/local/lib").join(lib_name));
        candidates.push(PathBuf::from("/usr/lib").join(lib_name));
    }
    candidates
}

fn find_runtime_dll() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("RUSTPIN_ORT_DLL").map(PathBuf::from) {
        if path.is_file() {
            return Some(path);
        }
    }
    let exe_path = std::env::current_exe().ok();
    let exe_dir = exe_path.as_deref().and_then(Path::parent);
    #[cfg(target_os = "windows")]
    let root = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(target_os = "windows"))]
    let root = std::env::var_os("HOME").map(PathBuf::from);
    ort_runtime_candidates(exe_dir, root.as_deref(), std::env::consts::OS)
        .into_iter()
        .find(|path| path.is_file())
}

fn run_detection(
    session: &mut Session,
    frame: &CapturedFrame,
) -> Result<Vec<PhysicalRect>, OcrError> {
    let input = detector_tensor(frame)?;
    let outputs = session.run(ort::inputs![input]).map_err(ort_error)?;
    let (_, values) = outputs[0].try_extract_tensor::<f32>().map_err(ort_error)?;
    decode_detection(values, frame.width(), frame.height())
}

fn detector_tensor(frame: &CapturedFrame) -> Result<Tensor<f32>, OcrError> {
    let mut data = vec![0.0f32; 3 * DET_INPUT_SIZE * DET_INPUT_SIZE];
    for y in 0..DET_INPUT_SIZE {
        for x in 0..DET_INPUT_SIZE {
            let sx = x * frame.width() as usize / DET_INPUT_SIZE;
            let sy = y * frame.height() as usize / DET_INPUT_SIZE;
            let i = (sy * frame.width() as usize + sx) * 4;
            let dst = y * DET_INPUT_SIZE + x;
            let b = frame.bgra[i] as f32 / 255.0;
            let g = frame.bgra[i + 1] as f32 / 255.0;
            let r = frame.bgra[i + 2] as f32 / 255.0;
            data[dst] = (r - 0.485) / 0.229;
            data[DET_INPUT_SIZE * DET_INPUT_SIZE + dst] = (g - 0.456) / 0.224;
            data[2 * DET_INPUT_SIZE * DET_INPUT_SIZE + dst] = (b - 0.406) / 0.225;
        }
    }
    Tensor::from_array(([1, 3, DET_INPUT_SIZE, DET_INPUT_SIZE], data)).map_err(ort_error)
}

fn decode_detection(
    values: &[f32],
    width: u32,
    height: u32,
) -> Result<Vec<PhysicalRect>, OcrError> {
    let side = (values.len() as f64).sqrt() as usize;
    if side < 2 || side * side != values.len() {
        return Err(OcrError::Failed("PP-OCR 检测输出格式不支持".into()));
    }
    let mut seen = vec![false; values.len()];
    let mut boxes = Vec::new();
    for y in 0..side {
        for x in 0..side {
            let idx = y * side + x;
            let score = score_value(values[idx]);
            if score < DET_THRESHOLD || seen[idx] {
                continue;
            }
            let mut stack = vec![(x, y)];
            seen[idx] = true;
            let (mut min_x, mut max_x, mut min_y, mut max_y) = (x, x, y, y);
            let mut count = 0usize;
            while let Some((cx, cy)) = stack.pop() {
                count += 1;
                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);
                for (nx, ny) in neighbors(cx, cy, side) {
                    let ni = ny * side + nx;
                    if !seen[ni] && score_value(values[ni]) >= DET_THRESHOLD {
                        seen[ni] = true;
                        stack.push((nx, ny));
                    }
                }
            }
            if count < 4 {
                continue;
            }
            let x0 = (min_x as u32 * width / side as u32).min(width.saturating_sub(1));
            let y0 = (min_y as u32 * height / side as u32).min(height.saturating_sub(1));
            let x1 = (((max_x + 1) as u32 * width / side as u32).max(x0 + 1)).min(width);
            let y1 = (((max_y + 1) as u32 * height / side as u32).max(y0 + 1)).min(height);
            if x1.saturating_sub(x0) >= 4 && y1.saturating_sub(y0) >= 4 {
                boxes.push(PhysicalRect::new(x0 as i32, y0 as i32, x1 - x0, y1 - y0));
            }
        }
    }
    boxes.sort_by_key(|rect| (rect.y, rect.x));
    Ok(merge_detection_boxes(boxes))
}

fn score_value(value: f32) -> f32 {
    if (0.0..=1.0).contains(&value) {
        value
    } else {
        1.0 / (1.0 + (-value).exp())
    }
}

fn neighbors(x: usize, y: usize, side: usize) -> impl Iterator<Item = (usize, usize)> {
    [
        (x.wrapping_sub(1), y),
        (x + 1, y),
        (x, y.wrapping_sub(1)),
        (x, y + 1),
    ]
    .into_iter()
    .filter(move |&(nx, ny)| nx < side && ny < side)
}

fn merge_detection_boxes(mut boxes: Vec<PhysicalRect>) -> Vec<PhysicalRect> {
    let mut merged = Vec::new();
    while let Some(current) = boxes.pop() {
        if let Some(existing) = merged.iter_mut().find(|rect: &&mut PhysicalRect| {
            let vertical_gap = (rect.y - current.bottom())
                .abs()
                .min((current.y - rect.bottom()).abs());
            let horizontal_overlap = rect.x < current.right() && current.x < rect.right();
            vertical_gap <= (current.height.max(rect.height) as i32 / 3).max(4)
                && horizontal_overlap
        }) {
            let x = existing.x.min(current.x);
            let y = existing.y.min(current.y);
            *existing = PhysicalRect::new(
                x,
                y,
                (existing.right().max(current.right()) - x).max(1) as u32,
                (existing.bottom().max(current.bottom()) - y).max(1) as u32,
            );
        } else {
            merged.push(current);
        }
    }
    merged.sort_by_key(|rect| (rect.y, rect.x));
    merged
}

fn crop_rect(frame: &CapturedFrame, rect: PhysicalRect) -> CapturedFrame {
    frame.crop_global(rect).unwrap_or_else(|| frame.clone())
}

fn run_recognition(
    session: &mut Session,
    dictionary: &[String],
    frame: &CapturedFrame,
) -> Result<String, OcrError> {
    let input = recognizer_tensor(frame)?;
    let outputs = session.run(ort::inputs![input]).map_err(ort_error)?;
    let (shape, values) = outputs[0].try_extract_tensor::<f32>().map_err(ort_error)?;
    decode_recognition(shape, values, dictionary)
}

fn recognizer_tensor(frame: &CapturedFrame) -> Result<Tensor<f32>, OcrError> {
    let mut data = vec![1.0f32; 3 * REC_HEIGHT * REC_WIDTH];
    let scale = (REC_HEIGHT as f32 / frame.height() as f32)
        .min(REC_WIDTH as f32 / frame.width() as f32)
        .max(0.01);
    let dst_w = ((frame.width() as f32 * scale).round() as usize).clamp(1, REC_WIDTH);
    let dst_h = ((frame.height() as f32 * scale).round() as usize).clamp(1, REC_HEIGHT);
    for y in 0..dst_h {
        for x in 0..dst_w {
            let sx = x * frame.width() as usize / dst_w;
            let sy = y * frame.height() as usize / dst_h;
            let i = (sy * frame.width() as usize + sx) * 4;
            let dst = y * REC_WIDTH + x;
            let b = frame.bgra[i] as f32 / 255.0;
            let g = frame.bgra[i + 1] as f32 / 255.0;
            let r = frame.bgra[i + 2] as f32 / 255.0;
            data[dst] = (r - 0.5) / 0.5;
            data[REC_HEIGHT * REC_WIDTH + dst] = (g - 0.5) / 0.5;
            data[2 * REC_HEIGHT * REC_WIDTH + dst] = (b - 0.5) / 0.5;
        }
    }
    Tensor::from_array(([1, 3, REC_HEIGHT, REC_WIDTH], data)).map_err(ort_error)
}

fn decode_recognition(
    shape: &ort::tensor::Shape,
    values: &[f32],
    dictionary: &[String],
) -> Result<String, OcrError> {
    let dims: Vec<usize> = shape.iter().map(|n| (*n).max(1) as usize).collect();
    if dims.len() < 2 || values.is_empty() {
        return Ok(String::new());
    }
    let class_count = *dims.last().unwrap_or(&0);
    if class_count == 0 || !values.len().is_multiple_of(class_count) {
        return Err(OcrError::Failed("PP-OCR 识别输出格式不支持".into()));
    }
    let steps = values.len() / class_count;
    let mut out = String::new();
    let mut previous = 0usize;
    for step in 0..steps {
        let offset = step * class_count;
        let (mut best, mut score) = (0usize, f32::MIN);
        for class in 0..class_count {
            if values[offset + class] > score {
                score = values[offset + class];
                best = class;
            }
        }
        if best != 0 && best != previous {
            if let Some(ch) = dictionary.get(best) {
                out.push_str(ch);
            }
        }
        previous = best;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_model_sizes_to_official_modelscope_repositories() {
        assert_eq!(model_scope_model_name("tiny"), MODELSCOPE_TINY_MODEL);
        assert_eq!(model_scope_model_name("small"), MODELSCOPE_SMALL_MODEL);
        assert_eq!(model_scope_model_name("unknown"), MODELSCOPE_TINY_MODEL);
        assert!(model_scope_model_url("small").ends_with("/PP-OCRv6_small"));
        assert!(model_download_urls("tiny")[0]
            .1
            .contains("PP-OCRv6_tiny_det_onnx"));
        assert!(model_download_urls("small")[1]
            .1
            .contains("PP-OCRv6_small_rec_onnx"));
    }

    #[test]
    fn decodes_ctc_output_with_blank_and_repeated_tokens() {
        let shape = ort::tensor::Shape::from(vec![1usize, 4, 3]);
        let values = [0.1, 0.8, 0.1, 0.1, 0.9, 0.0, 0.9, 0.0, 0.1, 0.1, 0.1, 0.9];
        let dict = vec![String::new(), "甲".into(), "乙".into()];
        assert_eq!(decode_recognition(&shape, &values, &dict).unwrap(), "甲乙");
    }

    #[test]
    fn parses_modelscope_character_dictionary_from_yaml() {
        let dict =
            parse_dictionary("PostProcess:\n  character_dict:\n    - a\n    - '中'\n").unwrap();
        assert_eq!(dict, vec!["", "a", "中"]);
    }

    #[test]
    fn ort_runtime_candidates_cover_windows_macos_and_linux() {
        let win = ort_runtime_candidates(
            Some(Path::new("C:/RustPin")),
            Some(Path::new("C:/AppData")),
            "windows",
        );
        assert!(win.iter().any(|p| p.ends_with("onnxruntime.dll")));
        assert!(win
            .iter()
            .any(|p| p.ends_with("RustPin/runtime/onnxruntime.dll")));

        let mac = ort_runtime_candidates(
            Some(Path::new("/Applications/RustPin.app/Contents/MacOS")),
            Some(Path::new("/Users/demo")),
            "macos",
        );
        assert!(mac.iter().any(|p| p
            == Path::new("/Applications/RustPin.app/Contents/Frameworks/libonnxruntime.dylib")));
        assert!(mac
            .iter()
            .any(|p| p == Path::new("/opt/homebrew/lib/libonnxruntime.dylib")));
        assert!(mac.iter().any(|p| p
            == Path::new(
                "/Users/demo/Library/Application Support/RustPin/runtime/libonnxruntime.dylib"
            )));

        let linux = ort_runtime_candidates(
            Some(Path::new("/usr/bin")),
            Some(Path::new("/home/demo")),
            "linux",
        );
        assert!(linux
            .iter()
            .any(|p| p == Path::new("/home/demo/.config/rustpin/runtime/libonnxruntime.so")));
        assert!(linux
            .iter()
            .any(|p| p == Path::new("/usr/lib/libonnxruntime.so")));
    }
}
