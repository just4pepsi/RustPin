//! 配置与数据根目录切换及旧数据自动迁移逻辑。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use super::{AppConfig, ACTIVE_DATA_DIR, DATA_DIR_POINTER_FILE};

impl AppConfig {
    /// 切换配置与数据根目录（传入 `None` 表示恢复默认的 `%APPDATA%\RustPin`）。
    ///
    /// - 采用 `%APPDATA%\RustPin\.data_dir` 纯文本指针记录自定义路径，不再写入注册表；
    /// - 若目标目录尚无 `config.toml`，会自动迁移 `config.toml`、`error.log`、`logs/`、`history/`、`models/` 与 `pictures/`；
    /// - 若目标目录已存在 `config.toml`，则直接切换并加载目标目录配置，避免覆盖已有备份。
    pub fn change_data_dir(
        current: &Self,
        target: Option<&Path>,
    ) -> Result<DataDirSwitchOutcome, String> {
        let old_dir = Self::app_data_dir();
        let new_dir = match target {
            Some(p) => {
                let s = p.to_string_lossy().trim().to_string();
                if s.is_empty() {
                    return Err("目标目录路径不能为空".into());
                }
                PathBuf::from(s)
            }
            None => Self::default_app_data_dir(),
        };

        if normalize_dir_key(&old_dir) == normalize_dir_key(&new_dir) {
            return Ok(DataDirSwitchOutcome::Unchanged);
        }

        // 切换前确保当前内存配置至少已落盘（若目标目录尚无配置则随迁移一起带过去）
        let _ = current.save_to(&old_dir.join("config.toml"));

        let used_existing =
            migrate_data_dir_files(&old_dir, &new_dir).map_err(|e| format!("迁移目录失败：{e}"))?;

        let custom_ptr =
            if normalize_dir_key(&new_dir) == normalize_dir_key(&Self::default_app_data_dir()) {
                None
            } else {
                Some(new_dir.as_path())
            };
        write_data_dir_pointer(
            &Self::default_app_data_dir().join(DATA_DIR_POINTER_FILE),
            custom_ptr,
        )
        .map_err(|e| format!("保存数据目录指针失败：{e}"))?;

        let lock = ACTIVE_DATA_DIR.get_or_init(|| RwLock::new(new_dir.clone()));
        if let Ok(mut guard) = lock.write() {
            *guard = new_dir.clone();
        }

        if used_existing {
            Ok(DataDirSwitchOutcome::SwitchedExisting(Self::load_from(
                &new_dir.join("config.toml"),
            )))
        } else {
            if !new_dir.join("config.toml").is_file() {
                current
                    .save_to(&new_dir.join("config.toml"))
                    .map_err(|e| format!("写入新配置文件失败：{e}"))?;
            }
            Ok(DataDirSwitchOutcome::Migrated(Self::load_from(
                &new_dir.join("config.toml"),
            )))
        }
    }
}

/// 切换配置与数据目录的结果。
#[derive(Debug, Clone)]
pub enum DataDirSwitchOutcome {
    Unchanged,
    Migrated(AppConfig),
    SwitchedExisting(AppConfig),
}

fn normalize_dir_key(path: &Path) -> String {
    let s = path.to_string_lossy().trim().replace('/', "\\");
    s.trim_end_matches('\\').to_ascii_lowercase()
}

pub(super) fn resolve_initial_data_dir() -> PathBuf {
    if let Ok(env_dir) = std::env::var("RUSTPIN_DATA_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let pointer = AppConfig::default_app_data_dir().join(DATA_DIR_POINTER_FILE);
    if let Some(custom) = read_data_dir_pointer(&pointer) {
        return custom;
    }
    AppConfig::default_app_data_dir()
}

fn read_data_dir_pointer(pointer_path: &Path) -> Option<PathBuf> {
    let raw = fs::read_to_string(pointer_path).ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
}

fn write_data_dir_pointer(pointer_path: &Path, target: Option<&Path>) -> std::io::Result<()> {
    match target {
        Some(dir) => {
            if let Some(parent) = pointer_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(pointer_path, dir.to_string_lossy().as_bytes())
        }
        None => {
            if pointer_path.exists() {
                fs::remove_file(pointer_path)?;
            }
            Ok(())
        }
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path, skip_dir: &Path) -> std::io::Result<()> {
    let skip_key = normalize_dir_key(skip_dir);
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() && normalize_dir_key(&path) == skip_key {
            continue;
        }
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target, skip_dir)?;
        } else if path.is_file() {
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

/// 将 `old_dir` 下的 `config.toml`、`error.log`、`logs/`、`history/`、`models/` 与 `pictures/` 一并迁移到 `new_dir`。
///
/// 返回 `Ok(true)` 表示目标目录已存在 `config.toml`（直接切换而不覆盖原有备份）；
/// 返回 `Ok(false)` 表示已完成迁移并清理旧目录数据（保留 `.data_dir` 引导指针文件）。
fn migrate_data_dir_files(old_dir: &Path, new_dir: &Path) -> std::io::Result<bool> {
    fs::create_dir_all(new_dir)?;
    // 校验目标目录可写权限后再执行迁移，避免切换后无法保存配置与历史截图
    let probe = new_dir.join(".rustpin_write_probe");
    fs::write(&probe, b"ok")?;
    let _ = fs::remove_file(&probe);

    if new_dir.join("config.toml").is_file() {
        return Ok(true);
    }

    let old_cfg = old_dir.join("config.toml");
    if old_cfg.is_file() {
        fs::copy(&old_cfg, new_dir.join("config.toml"))?;
    }

    let old_log = old_dir.join("error.log");
    if old_log.is_file() {
        let _ = fs::copy(&old_log, new_dir.join("error.log"));
    }

    let old_hist = old_dir.join("history");
    let new_hist = new_dir.join("history");
    if old_hist.is_dir() {
        fs::create_dir_all(&new_hist)?;
        for entry in fs::read_dir(&old_hist)? {
            let entry = entry?;
            let src = entry.path();
            if src.is_file() {
                let file_name = entry.file_name();
                if file_name == "index.tsv" {
                    continue;
                }
                fs::copy(&src, new_hist.join(&file_name))?;
            }
        }
        let old_index = old_hist.join("index.tsv");
        if old_index.is_file() {
            if let Ok(content) = fs::read_to_string(&old_index) {
                let mut rewritten = String::new();
                for line in content.lines() {
                    let parts: Vec<&str> = line.split('\t').collect();
                    if parts.len() >= 6 {
                        let fname = Path::new(parts[5])
                            .file_name()
                            .map(|n| new_hist.join(n))
                            .unwrap_or_else(|| PathBuf::from(parts[5]));
                        rewritten.push_str(&format!(
                            "{}\t{}\t{}\t{}\t{}\t{}\n",
                            parts[0],
                            parts[1],
                            parts[2],
                            parts[3],
                            parts[4],
                            fname.display()
                        ));
                    }
                }
                fs::write(new_hist.join("index.tsv"), rewritten)?;
            }
        }
        let _ = fs::remove_dir_all(&old_hist);
    }

    // 一并递归迁移 logs/、models/ 与 pictures/；跳过目标目录本身避免子目录套娃递归。
    for sub in ["logs", "models", "pictures"] {
        let old_sub = old_dir.join(sub);
        let new_sub = new_dir.join(sub);
        if old_sub.is_dir() && normalize_dir_key(&old_sub) != normalize_dir_key(&new_sub) {
            copy_dir_recursive(&old_sub, &new_sub, new_dir)?;
            let new_key = normalize_dir_key(new_dir);
            let old_key = normalize_dir_key(&old_sub);
            if !new_key.starts_with(&old_key) {
                let _ = fs::remove_dir_all(&old_sub);
            }
        }
    }

    let _ = fs::remove_file(&old_cfg);
    let _ = fs::remove_file(&old_log);
    let _ = fs::remove_dir(old_dir);

    Ok(false)
}
